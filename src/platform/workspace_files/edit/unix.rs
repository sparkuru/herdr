//! There is no portable compare-and-rename by inode. Reserve the old entry
//! in a private directory, verify what actually moved, then publish ONLY to
//! a vacant name. A competing creator wins, even over recovery.
use super::*;
use std::ffi::{CStr, CString};
use std::fs::{Metadata, Permissions};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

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
            0o600 as libc::c_int,
        )
    };
    check(fd)?;
    // SAFETY: openat returned a new descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn matches(parent: &File, name: &CStr, file: &File) -> io::Result<()> {
    let mut stat = std::mem::MaybeUninit::uninit();
    // SAFETY: fstatat fills stat on success without following the leaf.
    let stat = unsafe {
        check(libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        ))?;
        stat.assume_init()
    };
    let meta = file.metadata()?;
    #[cfg(target_os = "linux")]
    let device = stat.st_dev;
    #[cfg(target_os = "macos")]
    let device = stat.st_dev as u64;
    if (device, stat.st_ino) != (meta.dev(), meta.ino()) {
        return Err(conflict());
    }
    Ok(())
}

fn move_exclusive(from: &File, source: &CStr, to: &File, target: &CStr) -> io::Result<()> {
    let (a, b) = (from.as_raw_fd(), to.as_raw_fd());
    // SAFETY: both parent descriptors and component strings remain live.
    unsafe {
        #[cfg(target_os = "linux")]
        let rc = libc::syscall(
            libc::SYS_renameat2,
            a,
            source.as_ptr(),
            b,
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        ) as i32;
        #[cfg(target_os = "macos")]
        let rc = libc::renameatx_np(a, source.as_ptr(), b, target.as_ptr(), libc::RENAME_EXCL);
        check(rc)
    }
}

fn owner(meta: &Metadata) -> bool {
    // SAFETY: geteuid takes no arguments.
    meta.uid() == unsafe { libc::geteuid() }
}

struct Target {
    parent: File,
    name: CString,
    location: Hash,
}

impl Target {
    fn walk(root: &Path, relative: &Path) -> io::Result<Self> {
        let mut hash = location(root, relative);
        let mut parent = File::open("/")?;
        let base = root
            .strip_prefix("/")
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let tail = relative.parent().ok_or(io::ErrorKind::InvalidInput)?;
        for part in base.components().chain(tail.components()) {
            let Component::Normal(part) = part else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            let name = CString::new(part.as_bytes())?;
            parent = child(&parent, &name, libc::O_RDONLY | libc::O_DIRECTORY)?;
            let meta = parent.metadata()?;
            hash.update(meta.dev().to_le_bytes());
            hash.update(meta.ino().to_le_bytes());
        }
        let meta = parent.metadata()?;
        if !owner(&meta) || meta.mode() & 0o722 != 0o700 {
            return Err(denied(
                "Editing requires an owner-controlled writable directory",
            ));
        }
        metadata_supported(&parent)?;
        let leaf = relative.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        Ok(Self {
            parent,
            name: CString::new(leaf.as_bytes())?,
            location: hash.finalize().into(),
        })
    }

    fn verify(&self, root: &Path, relative: &Path) -> io::Result<()> {
        if Self::walk(root, relative)?.location != self.location {
            return Err(conflict());
        }
        Ok(())
    }

    fn read(&self) -> io::Result<File> {
        let file = child(&self.parent, &self.name, libc::O_RDONLY)?;
        stamp(&file)?;
        // Require actual write access, without ever truncating the original.
        let writable = child(&self.parent, &self.name, libc::O_RDWR)?;
        if stamp(&writable)? != stamp(&file)? {
            return Err(conflict());
        }
        matches(&self.parent, &self.name, &file)?;
        Ok(writable)
    }
}

#[cfg(target_os = "linux")]
fn metadata_supported(file: &File) -> io::Result<()> {
    let mut flags: libc::c_long = 0;
    // SAFETY: zero size requests the list length. FS_IOC_GETFLAGS writes
    // a flags word into aligned storage. Reject unknown filesystem flags.
    unsafe {
        if libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0) != 0 {
            return Err(denied("Cannot preserve extended attributes or ACLs"));
        }
        check(libc::ioctl(
            file.as_raw_fd(),
            libc::FS_IOC_GETFLAGS,
            &mut flags,
        ))?;
    }
    // Directory index and extents are filesystem-managed layout details.
    if flags & !(0x1000 | 0x80000) != 0 {
        return Err(denied("Cannot preserve filesystem flags"));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn metadata_supported(file: &File) -> io::Result<()> {
    use std::os::macos::fs::MetadataExt as DarwinMetadata;
    unsafe extern "C" {
        fn acl_get_fd(fd: i32) -> *mut libc::c_void;
        fn acl_free(acl: *mut libc::c_void) -> i32;
    }
    // SAFETY: length query has no output buffer. Free the returned ACL once.
    unsafe {
        if DarwinMetadata::st_flags(&file.metadata()?) != 0
            || libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0, 0) != 0
        {
            return Err(denied("Cannot preserve file flags or extended attributes"));
        }
        let acl = acl_get_fd(file.as_raw_fd());
        if !acl.is_null() {
            acl_free(acl);
            return Err(denied("Cannot preserve extended ACLs"));
        }
        if io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT) {
            return Err(denied("Cannot inspect extended ACLs"));
        }
    }
    Ok(())
}

fn stamp(file: &File) -> io::Result<Stamp> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || !owner(&meta) || meta.mode() & 0o7622 != 0o600 {
        return Err(denied("Editing requires a singly linked, owner-writable regular file without special or shared write permissions"));
    }
    metadata_supported(file)?;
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
    let target = Target::walk(root, relative)?;
    let file = target.read()?;
    let result = snapshot(&file, target.location, stamp)?;
    target.verify(root, relative)?;
    matches(&target.parent, &target.name, &file)?;
    Ok(result)
}

struct Stage<'a> {
    target: &'a Target,
    name: CString,
    dir: File,
    pending: Option<File>,
}

impl<'a> Stage<'a> {
    fn create(target: &'a Target) -> io::Result<Self> {
        let mut random = [0u8; 16];
        #[cfg(target_os = "linux")]
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        #[cfg(target_os = "macos")]
        // SAFETY: random is writable for its entire length.
        unsafe {
            libc::arc4random_buf(random.as_mut_ptr().cast(), random.len());
        }
        let name = CString::new(format!(".herdr-edit-{:032x}", u128::from_ne_bytes(random)))?;
        // SAFETY: single fresh component under the pinned directory.
        check(unsafe { libc::mkdirat(target.parent.as_raw_fd(), name.as_ptr(), 0o700) })?;
        let dir = child(&target.parent, &name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let meta = dir.metadata()?;
        if !owner(&meta) || meta.mode() & 0o777 != 0o700 {
            return Err(denied("Unsafe edit staging directory"));
        }
        let mut stage = Self {
            target,
            name,
            dir,
            pending: None,
        };
        metadata_supported(&stage.dir)?;
        stage.pending = Some(child(
            &stage.dir,
            c"new",
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
        )?);
        Ok(stage)
    }

    fn restore(&self, failure: io::Error) -> io::Error {
        match move_exclusive(&self.dir, c"old", &self.target.parent, &self.target.name) {
            Ok(()) => failure,
            Err(error) => io::Error::other(format!(
                "{failure}. Restore blocked ({error}). Original retained at {}/old beside target",
                self.name.to_string_lossy()
            )),
        }
    }
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        if let Some(file) = &self.pending {
            if matches(&self.dir, c"new", file).is_ok() {
                // SAFETY: remove only our unpublished scratch file.
                unsafe { libc::unlinkat(self.dir.as_raw_fd(), c"new".as_ptr(), 0) };
            }
        }
        if matches(&self.target.parent, &self.name, &self.dir).is_ok() {
            // SAFETY: rmdir cannot remove a retained recovery file.
            unsafe {
                libc::unlinkat(
                    self.target.parent.as_raw_fd(),
                    self.name.as_ptr(),
                    libc::AT_REMOVEDIR,
                );
            }
        }
    }
}

fn after_move(file: &File, expected: &Version) -> io::Result<Snapshot> {
    let result = snapshot(file, expected.location, stamp)?;
    // A rename changes ctime. Still require the original device, inode,
    // mtime, permissions, ownership and full digest.
    if result.version.identity != expected.identity || result.version.digest != expected.digest {
        return Err(conflict());
    }
    Ok(result)
}

pub(super) fn save(
    root: &Path,
    relative: &Path,
    expected: &Version,
    bytes: &[u8],
) -> io::Result<Snapshot> {
    let target = Target::walk(root, relative)?;
    let old = target.read()?;
    // SAFETY: keep the descriptor live through publication and cleanup.
    check(unsafe { libc::flock(old.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) })?;
    if snapshot(&old, target.location, stamp)?.version != *expected {
        return Err(conflict());
    }
    let stage = Stage::create(&target)?;
    let mut new = stage.pending.as_ref().ok_or(io::ErrorKind::NotFound)?;
    // SAFETY: prevent another cooperative save until confirmation finishes.
    check(unsafe { libc::flock(new.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) })?;
    let original = old.metadata()?;
    if new.metadata()?.gid() != original.gid() {
        return Err(denied("Cannot preserve file group"));
    }
    new.write_all(bytes)?;
    new.set_permissions(Permissions::from_mode(original.mode() & 0o777))?;
    new.sync_all()?;
    stage.dir.sync_all()?;
    target.parent.sync_all()?;
    let prepared = snapshot(new, target.location, stamp)?;
    if prepared.bytes != bytes || new.metadata()?.mode() != original.mode() {
        return Err(conflict());
    }
    target.verify(root, relative)?;
    matches(&target.parent, &stage.name, &stage.dir)?;
    if snapshot(&old, target.location, stamp)?.version != *expected {
        return Err(conflict());
    }
    matches(&target.parent, &target.name, &old)?;
    move_exclusive(&target.parent, &target.name, &stage.dir, c"old")?;
    let publish = || -> io::Result<()> {
        matches(&stage.dir, c"old", &old)?;
        stage.dir.sync_all()?;
        if snapshot(new, target.location, stamp)?.version != prepared.version {
            return Err(conflict());
        }
        target.verify(root, relative)?;
        after_move(&old, expected)?;
        matches(&stage.dir, c"new", new)?;
        move_exclusive(&stage.dir, c"new", &target.parent, &target.name)
    };
    publish().map_err(|error| stage.restore(error))?;

    // Once published, never retry or undo by pathname. Preserve the displaced
    // file if an uncooperative writer changed it or verification failed.
    let confirm = || -> io::Result<Snapshot> {
        let result = after_move(new, &prepared.version)?;
        target.verify(root, relative)?;
        matches(&target.parent, &target.name, new)?;
        target.parent.sync_all()?;
        after_move(&old, expected)?;
        matches(&stage.dir, c"old", &old)?;
        // SAFETY: verified original inside the private directory.
        check(unsafe { libc::unlinkat(stage.dir.as_raw_fd(), c"old".as_ptr(), 0) })?;
        Ok(result)
    };
    confirm().map_err(|error| io::Error::other(format!(
        "Save published but verification failed ({error}). Compare {}/old beside target before retrying",
        stage.name.to_string_lossy()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::workspace_files::edit::tests::Fixture;
    use std::fs;

    #[test]
    fn rollback_never_clobbers_competing_creator() {
        let root = Fixture::new();
        let target = Target::walk(&root.0, Path::new("doc")).unwrap();
        let stage = Stage::create(&target).unwrap();
        let recovery = root.0.join(stage.name.to_str().unwrap()).join("old");
        move_exclusive(&target.parent, &target.name, &stage.dir, c"old").unwrap();
        fs::write(root.0.join("doc"), b"winner").unwrap();
        let error = move_exclusive(&stage.dir, c"new", &target.parent, &target.name).unwrap_err();
        let notice = stage.restore(error);
        assert!(notice.to_string().contains(stage.name.to_str().unwrap()));
        drop(stage);
        assert_eq!(fs::read(root.0.join("doc")).unwrap(), b"winner");
        assert_eq!(fs::read(recovery).unwrap(), b"base");
    }
}
