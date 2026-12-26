//! Editing an existing file requires access to that inode, independent of
//! directory write access. Never create, rename, chmod or unlink on save.
use super::*;
use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};

#[cfg(target_os = "linux")]
const SEARCH: i32 = libc::O_PATH | libc::O_DIRECTORY;
#[cfg(target_os = "macos")]
const SEARCH: i32 = libc::O_SEARCH;

fn operation(label: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{label}: {error}"))
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn child(parent: &File, name: &CStr, flags: i32) -> io::Result<File> {
    // SAFETY: live descriptor and single NUL-terminated component.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY,
        )
    };
    check(fd)?;
    // SAFETY: openat returned a new descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

struct Target {
    parent: File,
    name: CString,
    location: Hash,
}

impl Target {
    fn walk(root: &Path, relative: &Path) -> io::Result<Self> {
        let mut hash = location(root, relative);
        let mut parent = File::options().read(true).custom_flags(SEARCH).open("/")?;
        let base = root
            .strip_prefix("/")
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let tail = relative.parent().ok_or(io::ErrorKind::InvalidInput)?;
        for part in base.components().chain(tail.components()) {
            let Component::Normal(part) = part else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            let name = CString::new(part.as_bytes())?;
            parent = child(&parent, &name, SEARCH)?;
            let meta = parent.metadata()?;
            hash.update(meta.dev().to_le_bytes());
            hash.update(meta.ino().to_le_bytes());
        }
        let leaf = relative.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        Ok(Self {
            parent,
            name: CString::new(leaf.as_bytes())?,
            location: hash.finalize().into(),
        })
    }

    fn leaf(&self) -> io::Result<(u64, u64)> {
        let mut stat = std::mem::MaybeUninit::uninit();
        // SAFETY: fstatat fills stat on success without following the leaf.
        let stat = unsafe {
            check(libc::fstatat(
                self.parent.as_raw_fd(),
                self.name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            ))?;
            stat.assume_init()
        };
        if stat.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Err(denied("Editing requires a regular file without symlinks"));
        }
        #[cfg(target_os = "linux")]
        let device = stat.st_dev;
        #[cfg(target_os = "macos")]
        let device = stat.st_dev as u64;
        Ok((device, stat.st_ino))
    }

    fn verify(&self, root: &Path, relative: &Path, file: &File) -> io::Result<()> {
        let current = Self::walk(root, relative)?;
        let meta = file.metadata()?;
        if current.location != self.location || current.leaf()? != (meta.dev(), meta.ino()) {
            return Err(conflict());
        }
        Ok(())
    }

    fn verify_snapshot(
        &self,
        root: &Path,
        relative: &Path,
        file: &File,
        snapshot: &Snapshot,
    ) -> io::Result<()> {
        self.verify(root, relative, file)?;
        let latest = stamp(file)?;
        if latest.identity != snapshot.version.identity
            || latest.change != snapshot.version.change
            || latest.len != snapshot.bytes.len() as u64
        {
            return Err(conflict());
        }
        Ok(())
    }

    fn acquire(root: &Path, relative: &Path, lock: i32) -> io::Result<(Self, File)> {
        let target = Self::walk(root, relative).map_err(|e| operation("Traverse folder", e))?;
        let id = target.leaf().map_err(|e| operation("Inspect file", e))?;
        let file = child(&target.parent, &target.name, libc::O_RDWR)
            .map_err(|e| operation("Open file for reading and writing", e))?;
        let meta = file.metadata().map_err(|e| operation("Inspect file", e))?;
        if !meta.is_file() || id != (meta.dev(), meta.ino()) {
            return Err(conflict());
        }
        // SAFETY: the descriptor remains live through final verification.
        check(unsafe { libc::flock(file.as_raw_fd(), lock | libc::LOCK_NB) })
            .map_err(|e| operation("Lock file", e))?;
        Ok((target, file))
    }
}

fn stamp(file: &File) -> io::Result<Stamp> {
    let meta = file.metadata()?;
    let mut hash = Sha256::new();
    hash.update(meta.dev().to_le_bytes());
    hash.update(meta.ino().to_le_bytes());
    hash.update(meta.uid().to_le_bytes());
    hash.update(meta.gid().to_le_bytes());
    hash.update(meta.mode().to_le_bytes());
    hash.update(meta.mtime().to_le_bytes());
    hash.update(meta.mtime_nsec().to_le_bytes());
    Ok(Stamp {
        identity: hash.finalize().into(),
        change: [meta.ctime(), meta.ctime_nsec()],
        len: meta.len(),
    })
}

pub(super) fn open(root: &Path, relative: &Path) -> io::Result<Snapshot> {
    let (target, file) = Target::acquire(root, relative, libc::LOCK_SH)?;
    let result = snapshot(&file, target.location, stamp).map_err(|e| operation("Read file", e))?;
    target
        .verify_snapshot(root, relative, &file, &result)
        .map_err(|e| operation("Verify file path", e))?;
    Ok(result)
}

pub(super) fn save(
    root: &Path,
    relative: &Path,
    expected: &Version,
    bytes: &[u8],
) -> io::Result<Snapshot> {
    save_with(root, relative, expected, bytes, |file, data| {
        file.write_all_at(data, 0)
    })
}

// Advisory locking serializes cooperating writers only. A non-cooperating
// writer can still race a syscall. Never restore a stale copy over its work.
fn save_with(
    root: &Path,
    relative: &Path,
    expected: &Version,
    bytes: &[u8],
    write: impl FnOnce(&File, &[u8]) -> io::Result<()>,
) -> io::Result<Snapshot> {
    let (target, file) = Target::acquire(root, relative, libc::LOCK_EX)?;
    if target.location != expected.location {
        return Err(conflict());
    }
    let original =
        snapshot(&file, target.location, stamp).map_err(|e| operation("Read original file", e))?;
    if original.version != *expected {
        return Err(conflict());
    }
    target
        .verify_snapshot(root, relative, &file, &original)
        .map_err(|e| operation("Verify file path", e))?;

    let uncertain = |stage: &str, error: io::Error| {
        io::Error::new(
            error.kind(),
            format!("{stage}: {error}. File may be partially saved. Compare before retrying"),
        )
    };
    write(&file, bytes).map_err(|e| uncertain("Write file", e))?;
    if bytes.len() < original.bytes.len() {
        // The intermediate suffix can split a UTF-8 or UTF-16 character.
        // Compare raw bytes and the binding again before discarding it.
        let check_suffix = || -> io::Result<()> {
            let before = stamp(&file)?;
            let mut current = vec![0; original.bytes.len()];
            file.read_exact_at(&mut current, 0)?;
            let (prefix, suffix) = current.split_at(bytes.len());
            target.verify(root, relative, &file)?;
            if before.len != current.len() as u64
                || prefix != bytes
                || suffix != &original.bytes[bytes.len()..]
                || before != stamp(&file)?
            {
                return Err(conflict());
            }
            Ok(())
        };
        check_suffix().map_err(|e| uncertain("Verify before shortening", e))?;
        file.set_len(bytes.len() as u64)
            .map_err(|e| uncertain("Shorten file", e))?;
    }
    file.sync_all().map_err(|e| uncertain("Sync file", e))?;
    let result =
        snapshot(&file, target.location, stamp).map_err(|e| uncertain("Read saved file", e))?;
    target
        .verify_snapshot(root, relative, &file, &result)
        .map_err(|e| uncertain("Verify saved path", e))?;
    if result.bytes != bytes {
        return Err(uncertain("Verify saved content", conflict()));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::workspace_files::edit::tests::Fixture;
    use std::fs;

    #[test]
    fn partial_write_reports_space_error_and_never_replays_or_truncates() {
        let root = Fixture::new();
        let name = Path::new("doc");
        let version = open(&root.0, name).unwrap().version;
        let error = save_with(&root.0, name, &version, b"abc", |file, data| {
            file.write_all_at(&data[..2], 0)?;
            Err(io::Error::from_raw_os_error(libc::ENOSPC))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        let message = error.to_string();
        assert!(message.contains("Write file"));
        assert!(message.contains(&io::Error::from_raw_os_error(libc::ENOSPC).to_string()));
        assert!(message.contains("Compare before retrying"));
        assert!(save(&root.0, name, &version, b"abc").is_err());
        assert_eq!(fs::read(root.0.join(name)).unwrap(), b"abse");
    }

    #[test]
    fn competing_creator_wins_before_truncate_without_rollback() {
        let root = Fixture::new();
        let name = Path::new("doc");
        let version = open(&root.0, name).unwrap().version;
        let path = root.0.join(name);
        let moved = root.0.join("moved");
        let error = save_with(&root.0, name, &version, b"x", |file, data| {
            file.write_all_at(data, 0)?;
            fs::rename(&path, &moved)?;
            fs::write(&path, b"winner")
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(path).unwrap(), b"winner");
        assert_eq!(fs::read(moved).unwrap(), b"xase");
    }

    #[test]
    fn external_tail_change_prevents_truncate_and_false_success() {
        let root = Fixture::new();
        let name = Path::new("doc");
        let version = open(&root.0, name).unwrap().version;
        let path = root.0.join(name);
        let error = save_with(&root.0, name, &version, b"x", |file, data| {
            file.write_all_at(data, 0)?;
            File::options()
                .write(true)
                .open(&path)?
                .write_all_at(b"!", 3)
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(path).unwrap(), b"xas!");
    }
}
