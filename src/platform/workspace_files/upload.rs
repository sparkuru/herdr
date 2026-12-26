//! Native identities and exclusive, single-component creation for reviewed uploads.
use std::fs::{File, ReadDir};
use std::io;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Identity {
    volume: u64,
    index: u64,
    // Supplement the native ID on filesystems that recycle deleted IDs.
    // Unlike mtime/ctime, birth time is unaffected by adding children.
    birth: Option<std::time::SystemTime>,
}

// Slot::step is synchronous and also serves legacy uploads and Stage. Limit the
// extra check to the current reviewed open, including on error or unwinding.
// Never carry this guard across an await or into a different blocking worker.
thread_local! {
    static EXPECTED_PARENT: std::cell::Cell<Option<Identity>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn with_parent<T>(expected: Identity, open: impl FnOnce() -> T) -> T {
    struct Restore(Option<Identity>);
    impl Drop for Restore {
        fn drop(&mut self) {
            EXPECTED_PARENT.set(self.0);
        }
    }
    let _restore = Restore(EXPECTED_PARENT.replace(Some(expected)));
    open()
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(super) fn expected_parent() -> Option<Identity> {
    EXPECTED_PARENT.get()
}

#[cfg(unix)]
pub(crate) fn identity(file: &File) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if meta.ino() == 0 || !(meta.is_dir() || meta.is_file()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Identity {
        volume: meta.dev(),
        index: meta.ino(),
        birth: meta.created().ok(),
    })
}

#[cfg(windows)]
pub(crate) fn identity(file: &File) -> io::Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the borrowed handle and info is a live output buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if index == 0 || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Identity {
        volume: u64::from(info.dwVolumeSerialNumber),
        index,
        birth: file.metadata()?.created().ok(),
    })
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn identity(_: &File) -> io::Result<Identity> {
    Err(io::ErrorKind::Unsupported.into())
}

impl Identity {
    pub(super) fn verify(self, file: &File) -> io::Result<()> {
        if identity(file)? != self {
            return Err(io::Error::other("Upload directory replaced"));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn open(path: &Path) -> io::Result<File> {
    let tail = path
        .strip_prefix("/")
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    if !tail
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(super::directory(Path::new("/"), tail)?.1)
}

#[cfg(target_os = "macos")]
fn open(path: &Path) -> io::Result<File> {
    super::macos::walk(path, Path::new(""), false)
}

#[cfg(windows)]
fn open(path: &Path) -> io::Result<File> {
    super::windows::upload_directory(path)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn open(_: &Path) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn directory(path: &Path) -> io::Result<File> {
    open(path)
}

pub(crate) fn list(path: &Path) -> io::Result<(File, ReadDir)> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let dir = open(path)?;
        let entries = std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))?;
        Ok((dir, entries))
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        super::native::upload_list(path)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

pub(crate) fn create_directory(path: &Path, expected: Identity) -> io::Result<Identity> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let leaf = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    if !path
        .as_os_str()
        .as_encoded_bytes()
        .ends_with(leaf.as_encoded_bytes())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let created = create_leaf(parent, leaf, expected)?;
    expected.verify(&open(parent)?)?;
    let id = identity(&created)?;
    id.verify(&open(path)?)?;
    Ok(id)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn create_leaf(parent: &Path, name: &std::ffi::OsStr, expected: Identity) -> io::Result<File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    let parent = open(parent)?;
    expected.verify(&parent)?;
    let name = std::ffi::CString::new(name.as_bytes())?;
    // SAFETY: parent remains pinned and name is a single NUL-terminated component.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: same live descriptor and name. Never open a replacement link.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_RDONLY,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful openat transferred a fresh descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(windows)]
use super::windows::create_upload_leaf as create_leaf;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn create_leaf(_: &Path, _: &std::ffi::OsStr, _: Identity) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn workspace_files_upload_tree_exclusive_leaf_and_pinned_parent() {
        let root = std::env::temp_dir().join(format!("herdr-leaf-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let parent = root.join("目录");
        fs::create_dir(&parent).unwrap();
        let expected = identity(&directory(&parent).unwrap()).unwrap();
        let leaf = parent.join("empty");
        let results = std::thread::scope(|scope| {
            let other = scope.spawn(|| create_directory(&leaf, expected));
            [create_directory(&leaf, expected), other.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        let winner = results.into_iter().find_map(Result::ok).unwrap();
        assert_eq!(identity(&directory(&leaf).unwrap()).unwrap(), winner);
        assert!(create_directory(&leaf, expected).is_err());
        assert!(create_directory(&parent.join("missing/child"), expected).is_err());
        assert!(!parent.join("missing").exists());
        fs::rename(&parent, root.join("old")).unwrap();
        fs::create_dir(&parent).unwrap();
        assert!(create_directory(&leaf, expected).is_err());
        assert!(!leaf.exists());
        // The final open must reject a substituted directory even when its
        // caller already checked the original path. A failed open cannot
        // leak the expected identity into another transfer on this worker.
        let pending = || super::super::PendingFile::create(&parent, Path::new("file"));
        assert!(with_parent(expected, pending).is_err());
        assert!(expected_parent().is_none());
        let current = identity(&directory(&parent).unwrap()).unwrap();
        with_parent(current, pending).unwrap().commit().unwrap();
        assert!(parent.join("file").is_file());
        assert!(pending().is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn workspace_files_upload_tree_rejects_link_above_parent_even_with_matching_id() {
        let root = std::env::temp_dir().join(format!("herdr-link-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let real = root.join("real");
        fs::create_dir(&real).unwrap();
        fs::create_dir(real.join("parent")).unwrap();
        let id = identity(&directory(&real.join("parent")).unwrap()).unwrap();
        std::os::unix::fs::symlink(&real, root.join("alias")).unwrap();
        assert!(create_directory(&root.join("alias/parent/leaf"), id).is_err());
        assert!(list(&root.join("alias/parent")).is_err());
        assert!(with_parent(id, || super::super::PendingFile::create(
            &root.join("alias/parent"),
            Path::new("file"),
        ))
        .is_err());
        assert!(!real.join("parent/leaf").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_files_upload_tree_file_identity_survives_rename_not_replacement() {
        let root = std::env::temp_dir().join(format!("herdr-id-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("a");
        let moved = root.join("b");
        fs::write(&file, b"same").unwrap();
        let before = identity(&File::open(&file).unwrap()).unwrap();
        fs::rename(&file, &moved).unwrap();
        fs::write(&file, b"same").unwrap();
        assert_eq!(identity(&File::open(&moved).unwrap()).unwrap(), before);
        assert_ne!(identity(&File::open(&file).unwrap()).unwrap(), before);
        fs::remove_dir_all(root).unwrap();
    }
}
