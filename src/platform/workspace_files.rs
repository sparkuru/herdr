//! Keep workspace path handling on the machine that owns the directory.
use std::fs::{self, File, ReadDir};
use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn executable(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let program = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&program))
        .find(|path| {
            let Ok(meta) = path.metadata() else {
                return false;
            };
            if !meta.is_file() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
                    return false;
                };
                // SAFETY: name is a live, NUL-terminated path for the call.
                // A mode bit for another user does not grant us execution.
                unsafe { libc::access(name.as_ptr(), libc::X_OK) == 0 }
            }
            #[cfg(not(unix))]
            {
                true
            }
        })
}

// Linux exposes an open directory through procfs. Keep the parent descriptor
// alive until the next open, so replacing an ancestor with a link cannot
// redirect an already approved request.
#[cfg(target_os = "linux")]
fn directory(root: &Path, relative: &Path) -> io::Result<(PathBuf, File)> {
    walk_directory(root, relative, usize::MAX)
}

// Create only beneath an existing, user-selected download root. Each mkdir
// uses the same pinned parent as the subsequent no-follow open.
#[cfg(target_os = "linux")]
fn walk_directory(root: &Path, relative: &Path, create_from: usize) -> io::Result<(PathBuf, File)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let open = |path: &Path| {
        File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
    };
    let mut handle = open(root)?;
    let mut path = PathBuf::from(format!("/proc/self/fd/{}", handle.as_raw_fd()));
    for (index, part) in relative.iter().enumerate() {
        let child = path.join(part);
        handle = match open(&child) {
            Err(err) if index >= create_from && err.kind() == io::ErrorKind::NotFound => {
                if let Err(err) = staging_directory(&child) {
                    if err.kind() != io::ErrorKind::AlreadyExists {
                        return Err(err);
                    }
                }
                open(&child)?
            }
            Err(err) if index >= create_from && err.kind() == io::ErrorKind::NotADirectory => {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            result => result?,
        };
        path = PathBuf::from(format!("/proc/self/fd/{}", handle.as_raw_fd()));
    }
    Ok((path, handle))
}

#[cfg(not(target_os = "linux"))]
fn directory(root: &Path, relative: &Path) -> io::Result<(PathBuf, ())> {
    let mut path = root.to_owned();
    for part in relative {
        path.push(part);
        if !path.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("Expected a directory without links"));
        }
    }
    if !path.canonicalize()?.starts_with(root) {
        return Err(io::Error::other("Outside workspace"));
    }
    Ok((path, ()))
}

#[cfg(target_os = "linux")]
pub(crate) fn download_directory(root: &Path, relative: &Path) -> io::Result<()> {
    let base = root
        .strip_prefix("/")
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    if !base
        .components()
        .chain(relative.components())
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    walk_directory(Path::new("/"), &base.join(relative), base.iter().count())?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn download_directory(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn list(root: &Path, relative: &Path) -> io::Result<ReadDir> {
    let (path, _guard) = directory(root, relative)?;
    fs::read_dir(path)
}

pub(crate) fn read(root: &Path, relative: &Path) -> io::Result<File> {
    let name = relative.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let (parent, _guard) = directory(root, relative.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let path = parent.join(name);
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular file without links"));
    }
    let file = super::open_preview_file(&path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    Ok(file)
}

/// Anonymous Linux temporary files are discarded on close, including when
/// either participant disappears before committing a transfer.
pub(crate) struct PendingFile {
    pub(crate) file: File,
    #[cfg(target_os = "linux")]
    parent: File,
    #[cfg(target_os = "linux")]
    name: std::ffi::CString,
}

pub(crate) const CAN_RECEIVE: bool = cfg!(target_os = "linux");

impl PendingFile {
    #[cfg(target_os = "linux")]
    pub(crate) fn create(root: &Path, relative: &Path) -> io::Result<Self> {
        use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
        if !relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name = relative.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let (dir, parent) = directory(root, relative.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        match dir.join(name).symlink_metadata() {
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let file = File::options()
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_TMPFILE)
            .open(dir)?;
        Ok(Self {
            file,
            parent,
            name: std::ffi::CString::new(name.as_bytes())?,
        })
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn commit(self) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        self.file.sync_all()?;
        let src = std::ffi::CString::new(format!("/proc/self/fd/{}", self.file.as_raw_fd()))?;
        // SAFETY: both descriptors and NUL-terminated paths live across linkat.
        // A competing destination always fails with EEXIST, never replaces.
        let rc = unsafe {
            libc::linkat(
                libc::AT_FDCWD,
                src.as_ptr(),
                self.parent.as_raw_fd(),
                self.name.as_ptr(),
                libc::AT_SYMLINK_FOLLOW,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn create(_: &Path, _: &Path) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn commit(self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

pub(crate) fn staging_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

/// A removed staging path may have been replaced by the user.
pub(crate) fn same_staged_file(original: &File, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (Ok(a), Ok(b)) = (original.metadata(), path.symlink_metadata()) else {
            return false;
        };
        b.is_file() && a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_OPEN_REPARSE_POINT,
        };
        fn identity(file: &File) -> Option<(u32, u32, u32)> {
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: the borrowed file keeps the handle valid and info is writable.
            let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
            (ok != 0 && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0).then_some((
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            ))
        }
        let Ok(current) = File::options()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        else {
            return false;
        };
        identity(original).is_some_and(|id| Some(id) == identity(&current))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (original, path);
        false
    }
}
