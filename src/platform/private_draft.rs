//! Local editor recovery. Never follow a replaced directory or publish over a file.
use super::workspace_files::{self, upload};
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

pub(crate) fn create(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let parent = upload::directory(dir)?;
    #[cfg(unix)]
    {
        use std::os::fd::{AsRawFd, FromRawFd};
        check(&parent, true)?;
        if name.contains('/') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let leaf = std::ffi::CString::new(name)?;
        // SAFETY: pinned directory and single NUL-terminated component.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                leaf.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful openat returned a new owned descriptor.
        let mut file = unsafe { File::from_raw_fd(fd) };
        check(&file, false)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        parent.sync_all()
    }
    #[cfg(not(unix))]
    {
        // The Windows handle-relative writer supplies a protected owner ACL.
        let mut pending = upload::with_parent(upload::identity(&parent)?, || {
            workspace_files::PendingFile::create(dir, Path::new(name))
        })?;
        pending.file.write_all(bytes)?;
        pending.commit()
    }
}

#[cfg(unix)]
fn check(file: &File, directory: bool) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    // SAFETY: geteuid takes no arguments.
    if meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || if directory {
            !meta.is_dir()
        } else {
            !meta.is_file() || meta.nlink() != 1
        }
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(crate) fn read(dir: &Path, name: &str) -> io::Result<File> {
    let parent = upload::directory(dir)?;
    #[cfg(unix)]
    check(&parent, true)?;
    let file = workspace_files::read(dir, Path::new(name))?;
    #[cfg(unix)]
    check(&file, false)?;
    if upload::identity(&parent)? != upload::identity(&upload::directory(dir)?)? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    #[test]
    fn document_draft_is_exclusive_private_and_rejects_substitution() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-private-draft-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        crate::platform::create_remote_private_dir(&dir).unwrap();
        create(&dir, "text", b"private").unwrap();
        let path = dir.join("text");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o077, 0);
        assert!(create(&dir, "text", b"overwrite").is_err());
        symlink(&path, dir.join("alias")).unwrap();
        assert!(read(&dir, "alias").is_err());
        assert!(create(&dir, "alias", b"overwrite").is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read(&dir, "text").is_err());
        assert_eq!(fs::read(path).unwrap(), b"private");
        fs::remove_dir_all(dir).unwrap();
    }
}
