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
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o111 != 0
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
    for part in relative {
        handle = open(&path.join(part))?;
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
