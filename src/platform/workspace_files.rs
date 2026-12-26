//! Keep workspace path handling on the machine that owns the directory.
pub(crate) mod edit;
pub(crate) mod resume;
pub(crate) mod upload;
pub(crate) mod watch;

pub(crate) const CAN_EDIT: bool = cfg!(any(target_os = "linux", target_os = "macos", windows));
pub(crate) const CAN_WATCH: bool = cfg!(any(target_os = "linux", target_os = "macos", windows));

use std::fs::File;
#[cfg(not(any(target_os = "macos", windows)))]
use std::fs::{self, ReadDir};
use std::io;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
use self::windows as native;
#[cfg(target_os = "macos")]
use macos as native;

#[cfg(any(target_os = "macos", windows))]
pub(crate) use native::{download_directory, list, read, PendingFile};

#[cfg(all(test, any(target_os = "macos", windows)))]
mod tests;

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
                if let Err(err) = private_directory(&child) {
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

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn download_directory(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn list(root: &Path, relative: &Path) -> io::Result<ReadDir> {
    let (path, _guard) = directory(root, relative)?;
    fs::read_dir(path)
}

#[cfg(not(any(target_os = "macos", windows)))]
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

#[cfg(not(any(target_os = "macos", windows)))]
/// Anonymous Linux temporary files are discarded on close, including when
/// either participant disappears before committing a transfer.
pub(crate) struct PendingFile {
    pub(crate) file: File,
    #[cfg(target_os = "linux")]
    parent: File,
    #[cfg(target_os = "linux")]
    name: std::ffi::CString,
}

pub(crate) const CAN_RECEIVE: bool = cfg!(any(target_os = "linux", target_os = "macos", windows));

#[cfg(not(any(target_os = "macos", windows)))]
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
        let path = relative.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let (dir, parent) = if let Some(expected) = upload::expected_parent() {
            use std::os::fd::AsRawFd;
            let parent = upload::directory(&root.join(path))?;
            expected.verify(&parent)?;
            (
                PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd())),
                parent,
            )
        } else {
            directory(root, path)?
        };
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

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    pub(crate) fn create(_: &Path, _: &Path) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    pub(crate) fn commit(self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(target_os = "linux")]
fn private_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

// Entry retains the file handle, but a cancelled reservation can still have
// an empty directory. Pin that identity independently until Entry::drop.
static STAGE_DIRS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<PathBuf, File>>> =
    std::sync::LazyLock::new(Default::default);

pub(crate) fn staging_directory(path: &Path) -> io::Result<()> {
    let dir = create_stage_dir(path)?;
    STAGE_DIRS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(path.to_owned(), dir);
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
use native::create_stage_dir;

#[cfg(target_os = "linux")]
fn create_stage_dir(path: &Path) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let (parent, name) = stage_parent(path)?;
    // SAFETY: parent and the single name remain live during mkdirat.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let child = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd()))
        .join(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(child)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn create_stage_dir(_: &Path) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn remove_stage(path: &Path, original: Option<File>) {
    let Some(dir) = path.parent() else { return };
    let pin = STAGE_DIRS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(dir);
    let Some(pin) = pin else { return };
    #[cfg(windows)]
    let result = native::cleanup(path, original, pin);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let result = cleanup(path, original, pin);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let result: io::Result<()> = {
        drop((original, pin));
        Err(io::ErrorKind::Unsupported.into())
    };
    if let Err(error) = result {
        tracing::warn!(%error, "Could not safely clean up staged transfer");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn stage_parent(path: &Path) -> io::Result<(File, std::ffi::CString)> {
    use std::os::unix::ffi::OsStrExt;
    let base = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    #[cfg(target_os = "linux")]
    let parent = {
        let root = Path::new("/");
        let relative = base
            .strip_prefix(root)
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        if !relative
            .components()
            .all(|p| matches!(p, std::path::Component::Normal(_)))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        directory(root, relative)?.1
    };
    #[cfg(target_os = "macos")]
    let parent = native::walk(base, Path::new(""), false)?;
    Ok((parent, std::ffi::CString::new(name.as_bytes())?))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn cleanup(path: &Path, original: Option<File>, pin: File) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let (parent, name) = stage_parent(dir)?;
    if !stage_matches(&parent, &name, &pin)? {
        return Ok(());
    }
    if let Some(file) = original {
        let leaf = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let leaf = std::ffi::CString::new(leaf.as_bytes())?;
        remove_owned(&pin, &leaf, &file, 0)?;
    }
    remove_owned(&parent, &name, &pin, libc::AT_REMOVEDIR)
}

/// A removed staging path may have been replaced by the user.
pub(crate) fn same_staged_file(original: &File, path: &Path) -> bool {
    #[cfg(any(target_os = "macos", windows))]
    let current = {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return false;
        };
        let Ok(file) = read(parent, Path::new(name)) else {
            return false;
        };
        file
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        #[cfg(target_os = "macos")]
        let metadata = current.metadata();
        #[cfg(not(target_os = "macos"))]
        let metadata = path.symlink_metadata();
        let (Ok(a), Ok(b)) = (original.metadata(), metadata) else {
            return false;
        };
        b.is_file() && a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(windows)]
    {
        native::same_file(original, &current)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (original, path);
        false
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn stage_matches(parent: &File, name: &std::ffi::CStr, original: &File) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstatat writes the entire stat on success. Never follow a replacement.
    let entry = unsafe {
        if libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        stat.assume_init()
    };
    let expected = original.metadata()?;
    #[cfg(target_os = "macos")]
    let dev = entry.st_dev as u64;
    #[cfg(target_os = "linux")]
    let dev = entry.st_dev;
    Ok(dev == expected.dev() && entry.st_ino == expected.ino())
}

// POSIX unlinkat has no compare-and-delete. Claim the entry under a fresh
// private name, verify what actually moved, and never unlink the public name.
// Restore an unexpected entry only if its old name is still vacant.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn remove_owned(
    parent: &File,
    name: &std::ffi::CStr,
    original: &File,
    flags: libc::c_int,
) -> io::Result<()> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    match stage_matches(parent, name, original) {
        Ok(true) => {}
        Ok(false) => return Err(io::Error::other("Staged entry replaced")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    }
    let fd = parent.as_raw_fd();
    let rename = |from: &std::ffi::CStr, to: &std::ffi::CStr| {
        // SAFETY: both names are single components in the same pinned directory.
        let rc = unsafe {
            #[cfg(target_os = "linux")]
            {
                libc::syscall(
                    libc::SYS_renameat2,
                    fd,
                    from.as_ptr(),
                    fd,
                    to.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            }
            #[cfg(target_os = "macos")]
            {
                libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_EXCL)
            }
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    let mut random = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let slot = format!(".herdr-clean-{:032x}", u128::from_ne_bytes(random));
    let private = std::ffi::CString::new(slot.as_bytes())?;
    rename(name, &private)?;
    let result = stage_matches(parent, &private, original).and_then(|owned| {
        if !owned {
            return Err(io::Error::other("Staged entry changed during cleanup"));
        }
        // SAFETY: pinned parent and private component live across unlinkat.
        if unsafe { libc::unlinkat(fd, private.as_ptr(), flags) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    });
    if result.is_err() {
        if let Err(error) = rename(&private, name) {
            tracing::warn!(%error, %slot, "Preserved displaced staging entry");
        }
    }
    result
}
