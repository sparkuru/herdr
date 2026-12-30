//! Private, no-follow filesystem access for the local ports rule store.
use std::ffi::{CStr, CString, OsStr};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Component, Path, PathBuf};

const DIRECTORY: &CStr = c"ports-manager-data";
const RULES: &CStr = c"rules.json";

fn private_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "ports rules directory is not private",
    )
}

fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "ports rules changed outside the manager",
    )
}

fn uid() -> libc::uid_t {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

fn open_at(parent: &File, name: &CStr, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
    // SAFETY: parent and name remain valid, and openat returns a new descriptor.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags, mode) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor was just returned by openat and is owned here.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(target_os = "linux")]
const WALK_MODE: libc::c_int = libc::O_PATH;
#[cfg(target_os = "macos")]
const WALK_MODE: libc::c_int = libc::O_SEARCH;
// Other Unix clients cannot authenticate the manager transport today.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const WALK_MODE: libc::c_int = libc::O_RDONLY;

fn descend(parent: &File, name: &OsStr) -> io::Result<File> {
    let name = CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid ports directory"))?;
    open_at(
        parent,
        &name,
        WALK_MODE | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0,
    )
}

fn walk(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ports directory must be absolute",
        ));
    }
    // SAFETY: '/' is a constant C string. The descriptor is owned below.
    let fd = unsafe {
        libc::open(
            c"/".as_ptr(),
            WALK_MODE | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: open returned a new descriptor.
    let mut directory = unsafe { File::from_raw_fd(fd) };
    let mut first = true;
    for component in path.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(name) => {
                // Only these standard Darwin aliases are translated; arbitrary
                // user-supplied symbolic links remain forbidden.
                #[cfg(target_os = "macos")]
                if first && (name == "tmp" || name == "var" || name == "etc") {
                    directory = descend(&directory, OsStr::new("private"))?;
                }
                directory = descend(&directory, name)?;
                first = false;
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid ports directory",
                ))
            }
        }
    }
    let _ = first;
    Ok(directory)
}

pub(crate) struct Directory {
    parent: Option<File>,
    base: Option<PathBuf>,
    dir: File,
}

impl Directory {
    pub(crate) fn open(base: &Path, create: bool) -> io::Result<Self> {
        let parent = walk(base)?;
        let parent_meta = parent.metadata()?;
        // A user-owned run directory may be group-writable. The child must
        // still be private and its identity is checked around each operation.
        if !parent_meta.is_dir() || parent_meta.uid() != uid() || parent_meta.mode() & 0o002 != 0 {
            return Err(private_error());
        }
        if create {
            // SAFETY: parent is a pinned directory and DIRECTORY is a constant C string.
            if unsafe { libc::mkdirat(parent.as_raw_fd(), DIRECTORY.as_ptr(), 0o700) } != 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
            }
        }
        let dir = open_at(
            &parent,
            DIRECTORY,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )?;
        let metadata = dir.metadata()?;
        if !metadata.is_dir() || metadata.uid() != uid() || metadata.mode() & 0o077 != 0 {
            return Err(private_error());
        }
        let result = Self {
            parent: Some(parent),
            base: Some(base.to_path_buf()),
            dir,
        };
        result.verify()?;
        Ok(result)
    }

    #[cfg(test)]
    pub(crate) fn from_test_dir(dir: File) -> Self {
        Self {
            parent: None,
            base: None,
            dir,
        }
    }

    // libc's device and inode integer widths vary across Unix platforms.
    #[allow(clippy::unnecessary_cast)]
    fn verify(&self) -> io::Result<()> {
        let Some(parent) = &self.parent else {
            return Ok(());
        };
        let parent_meta = parent.metadata()?;
        if parent_meta.uid() != uid() || parent_meta.mode() & 0o002 != 0 {
            return Err(private_error());
        }
        if let Some(base) = &self.base {
            let current = walk(base)?.metadata()?;
            if current.dev() != parent_meta.dev() || current.ino() != parent_meta.ino() {
                return Err(private_error());
            }
        }
        let mut entry = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: parent and DIRECTORY are valid; fstatat initializes entry on success.
        if unsafe {
            libc::fstatat(
                parent.as_raw_fd(),
                DIRECTORY.as_ptr(),
                entry.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the preceding fstatat succeeded.
        let entry = unsafe { entry.assume_init() };
        let expected = self.dir.metadata()?;
        if entry.st_mode & libc::S_IFMT != libc::S_IFDIR
            || entry.st_dev as u64 != expected.dev()
            || entry.st_ino as u64 != expected.ino()
            || entry.st_uid != uid()
            || entry.st_mode & 0o077 != 0
        {
            return Err(private_error());
        }
        Ok(())
    }

    pub(crate) fn read(&self, limit: u64) -> io::Result<Option<Vec<u8>>> {
        self.verify()?;
        let file = match open_at(
            &self.dir,
            RULES,
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            0,
        ) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.verify()?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != uid()
            || meta.mode() & 0o077 != 0
            || meta.len() > limit
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid ports rules file",
            ));
        }
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ports rules file too large",
            ));
        }
        self.verify()?;
        Ok(Some(bytes))
    }

    pub(crate) fn replace(
        &self,
        baseline: Option<&[u8]>,
        bytes: &[u8],
        limit: u64,
        nonce: u64,
    ) -> io::Result<()> {
        self.replace_with_after_commit(baseline, bytes, limit, nonce, || {})
    }

    fn replace_with_after_commit(
        &self,
        baseline: Option<&[u8]>,
        bytes: &[u8],
        limit: u64,
        nonce: u64,
        after_commit: impl FnOnce(),
    ) -> io::Result<()> {
        if self.read(limit)?.as_deref() != baseline {
            return Err(changed());
        }
        let name =
            CString::new(format!("rules-{}-{nonce:x}.tmp", std::process::id())).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid ports temporary file")
            })?;
        let mut file = open_at(
            &self.dir,
            &name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )?;
        let mut published = false;
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            if self.read(limit)?.as_deref() != baseline {
                return Err(changed());
            }
            self.verify()?;
            // SAFETY: both names are relative to the pinned private directory.
            if unsafe {
                libc::renameat(
                    self.dir.as_raw_fd(),
                    name.as_ptr(),
                    self.dir.as_raw_fd(),
                    RULES.as_ptr(),
                )
            } != 0
            {
                return Err(io::Error::last_os_error());
            }
            published = true;
            after_commit();
            // Rename commits the update, even if its directory is moved before
            // this check. Subsequent operations will reject the changed path.
            if self.verify().is_err() {
                tracing::warn!("could not verify ports rules path after commit");
            }
            Ok(())
        })();
        if !published {
            // This name was created exclusively by this operation.
            unsafe {
                libc::unlinkat(self.dir.as_raw_fd(), name.as_ptr(), 0);
            }
        } else {
            // Rename commits the change; a later sync failure is ambiguous.
            let _ = self.dir.sync_all();
        }
        result
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(1);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = PathBuf::from("/tmp").join(format!(
                "herdr-ports-store-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        fn run(&self, mode: u32) -> PathBuf {
            let run = self.0.join("run");
            fs::create_dir(&run).unwrap();
            fs::set_permissions(&run, fs::Permissions::from_mode(mode)).unwrap();
            run
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::set_permissions(
                self.0.join("search-only"),
                fs::Permissions::from_mode(0o700),
            );
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn search_only_ancestor_can_open_private_store() {
        // Root bypasses directory DAC, so it cannot demonstrate the regression.
        if uid() == 0 {
            return;
        }
        let fixture = Fixture::new();
        let ancestor = fixture.0.join("search-only");
        let base = ancestor.join("run");
        fs::DirBuilder::new().mode(0o700).create(&ancestor).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o111)).unwrap();

        let dir = Directory::open(&base, true).unwrap();
        assert_eq!(dir.read(1024).unwrap(), None);
        dir.replace(None, b"saved", 1024, 1).unwrap();
        assert_eq!(
            dir.read(1024).unwrap().as_deref(),
            Some(b"saved".as_slice())
        );
    }

    #[test]
    fn ancestor_symlink_is_rejected() {
        let fixture = Fixture::new();
        let base = fixture.0.join("run");
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        let link = fixture.0.join("link");
        std::os::unix::fs::symlink(&base, &link).unwrap();
        assert!(Directory::open(&link, true).is_err());
        assert!(!base.join("ports-manager-data").exists());
    }

    #[test]
    fn other_writable_run_is_rejected_on_open_and_after_permission_change() {
        let fixture = Fixture::new();
        let run = fixture.run(0o777);
        assert!(matches!(
            Directory::open(&run, true),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied
        ));
        assert!(!run.join("ports-manager-data").exists());

        fs::set_permissions(&run, fs::Permissions::from_mode(0o775)).unwrap();
        let dir = Directory::open(&run, true).unwrap();
        fs::set_permissions(&run, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(
            dir.read(1024).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            dir.replace(None, b"saved", 1024, 3).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(!run.join("ports-manager-data/rules.json").exists());
    }

    #[test]
    fn run_directory_owned_by_another_user_is_rejected() {
        // The filesystem root belongs to root; a root test cannot use it to
        // demonstrate the ownership boundary without changing ownership.
        if uid() == 0 {
            return;
        }
        assert_ne!(fs::metadata("/").unwrap().uid(), uid());
        assert!(matches!(
            Directory::open(Path::new("/"), false),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied
        ));
    }

    #[test]
    fn nonprivate_child_is_rejected_before_and_after_opening() {
        let fixture = Fixture::new();
        let run = fixture.run(0o775);
        let child = run.join("ports-manager-data");
        fs::create_dir(&child).unwrap();
        fs::set_permissions(&child, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(matches!(
            Directory::open(&run, false),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied
        ));

        fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
        let dir = Directory::open(&run, false).unwrap();
        dir.replace(None, b"saved", 1024, 4).unwrap();
        fs::set_permissions(&child, fs::Permissions::from_mode(0o770)).unwrap();
        assert_eq!(
            dir.read(1024).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            dir.replace(Some(b"saved"), b"new", 1024, 5)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read(child.join("rules.json")).unwrap(), b"saved");
    }

    #[test]
    fn replacing_run_or_private_child_is_rejected_without_changing_either_store() {
        for replace_parent in [false, true] {
            let fixture = Fixture::new();
            let run = fixture.run(0o775);
            let child = run.join("ports-manager-data");
            let dir = Directory::open(&run, true).unwrap();
            dir.replace(None, b"original", 1024, 6).unwrap();
            let old_rules = if replace_parent {
                let old_run = fixture.0.join("old-run");
                fs::rename(&run, &old_run).unwrap();
                fs::create_dir(&run).unwrap();
                fs::set_permissions(&run, fs::Permissions::from_mode(0o775)).unwrap();
                fs::create_dir(&child).unwrap();
                old_run.join("ports-manager-data/rules.json")
            } else {
                let old_child = fixture.0.join("old-child");
                fs::rename(&child, &old_child).unwrap();
                fs::create_dir(&child).unwrap();
                old_child.join("rules.json")
            };
            fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
            let replacement = child.join("rules.json");
            fs::write(&replacement, b"replacement").unwrap();
            fs::set_permissions(&replacement, fs::Permissions::from_mode(0o600)).unwrap();

            assert!(dir.read(1024).is_err());
            assert!(dir.replace(Some(b"original"), b"new", 1024, 7).is_err());
            assert_eq!(fs::read(old_rules).unwrap(), b"original");
            assert_eq!(fs::read(replacement).unwrap(), b"replacement");
        }
    }

    #[test]
    fn committed_write_succeeds_if_private_child_is_replaced_after_rename() {
        let fixture = Fixture::new();
        let run = fixture.run(0o775);
        let child = run.join("ports-manager-data");
        let moved = fixture.0.join("moved-child");
        let replacement = child.join("rules.json");
        let dir = Directory::open(&run, true).unwrap();
        dir.replace(None, b"original", 1024, 12).unwrap();

        dir.replace_with_after_commit(Some(b"original"), b"saved", 1024, 13, || {
            fs::rename(&child, &moved).unwrap();
            fs::DirBuilder::new().mode(0o700).create(&child).unwrap();
            fs::write(&replacement, b"replacement").unwrap();
            fs::set_permissions(&replacement, fs::Permissions::from_mode(0o600)).unwrap();
        })
        .unwrap();

        assert_eq!(fs::read(moved.join("rules.json")).unwrap(), b"saved");
        assert!(dir.read(1024).is_err());
        assert!(dir.replace(Some(b"saved"), b"later", 1024, 14).is_err());
        assert_eq!(fs::read(moved.join("rules.json")).unwrap(), b"saved");
        assert_eq!(fs::read(replacement).unwrap(), b"replacement");
    }

    #[test]
    fn linked_child_and_rules_file_are_rejected_without_touching_targets() {
        let fixture = Fixture::new();
        let run = fixture.run(0o775);
        let target = fixture.0.join("target");
        fs::create_dir(&target).unwrap();
        let sentinel = target.join("keep");
        fs::write(&sentinel, b"keep").unwrap();
        let child = run.join("ports-manager-data");
        std::os::unix::fs::symlink(&target, &child).unwrap();
        assert!(Directory::open(&run, true).is_err());
        assert_eq!(fs::read(&sentinel).unwrap(), b"keep");
        fs::remove_file(&child).unwrap();

        let dir = Directory::open(&run, true).unwrap();
        std::os::unix::fs::symlink(&sentinel, child.join("rules.json")).unwrap();
        assert!(dir.read(1024).is_err());
        assert!(dir.replace(None, b"new", 1024, 8).is_err());
        assert_eq!(fs::read(&sentinel).unwrap(), b"keep");
    }

    #[test]
    fn changed_or_nonprivate_rules_are_never_overwritten() {
        let fixture = Fixture::new();
        let run = fixture.run(0o775);
        let dir = Directory::open(&run, true).unwrap();
        dir.replace(None, b"original", 1024, 9).unwrap();
        let rules = run.join("ports-manager-data/rules.json");
        let replacement = run.join("ports-manager-data/replacement");
        fs::write(&replacement, b"changed").unwrap();
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o600)).unwrap();
        fs::rename(&replacement, &rules).unwrap();
        assert_eq!(
            dir.replace(Some(b"original"), b"new", 1024, 10)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&rules).unwrap(), b"changed");
        fs::set_permissions(&rules, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(dir.read(1024).is_err());
        assert!(dir.replace(Some(b"changed"), b"new", 1024, 11).is_err());
        assert_eq!(fs::read(&rules).unwrap(), b"changed");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn system_tmp_alias_and_real_path_open_same_store() {
        let fixture = Fixture::new();
        let base = fixture.0.join("run");
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        let alias = Directory::open(&base, true).unwrap();
        alias.replace(None, b"saved", 1024, 2).unwrap();
        let real = Path::new("/private").join(base.strip_prefix("/").unwrap());
        assert_eq!(
            Directory::open(&real, false)
                .unwrap()
                .read(1024)
                .unwrap()
                .as_deref(),
            Some(b"saved".as_slice())
        );
    }
}
