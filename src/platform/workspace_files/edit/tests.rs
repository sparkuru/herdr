use super::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Fixture(pub(super) PathBuf);

impl Fixture {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "herdr-edit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("doc"), b"base").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(root.join("doc"), fs::Permissions::from_mode(0o600)).unwrap();
        }
        Self(root)
    }

    fn read(&self) -> Snapshot {
        open(&self.0, Path::new("doc")).unwrap()
    }

    fn write(&self, expected: &Version, bytes: &[u8]) -> io::Result<Snapshot> {
        save(&self.0, Path::new("doc"), expected, bytes)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn complete_bytes_round_trip_and_stale_replay() {
    let root = Fixture::new();
    let mut version = root.read().version;
    for bytes in [
        "\u{feff}中文🙂\r\n\tA\u{301}\n".as_bytes(),
        b"\xff\xfea\0\r\0\n\0",
        b"\xfe\xff\0x",
        b"",
    ] {
        let wire = serde_json::to_vec(&version).unwrap();
        let saved = root
            .write(&serde_json::from_slice(&wire).unwrap(), bytes)
            .unwrap();
        assert_eq!(saved.bytes, bytes);
        assert!(root.write(&version, b"replay").is_err());
        let current = root.read();
        assert_eq!(current.bytes, bytes);
        assert_eq!(current.version, saved.version);
        version = saved.version;
    }
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
}

#[test]
fn rejects_partial_binary_and_oversized_data_on_both_paths() {
    let root = Fixture::new();
    let exact = vec![b'x'; LIMIT];
    root.write(&root.read().version, &exact).unwrap();
    assert_eq!(root.read().bytes, exact);
    let path = root.0.join("doc");
    for invalid in [
        vec![b'a'; LIMIT + 1],
        vec![0],
        vec![0xff, 0xfe, 1],
        vec![0xfe, 0xff, 0xd8, 0],
        vec![0x1b],
        vec![0xc2],
    ] {
        assert_eq!(
            root.write(&root.read().version, &invalid)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path).unwrap(), exact);
        fs::write(&path, &invalid).unwrap();
        assert!(open(&root.0, Path::new("doc")).is_err());
        fs::write(&path, &exact).unwrap();
    }
}

#[test]
fn conflicts_include_in_place_changes_replacement_and_deletion() {
    let root = Fixture::new();
    let path = root.0.join("doc");
    let version = root.read().version;
    fs::write(&path, b"peer").unwrap();
    assert!(root.write(&version, b"mine").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"peer");
    let version = root.read().version;
    fs::rename(&path, root.0.join("moved")).unwrap();
    assert!(root.write(&version, b"mine").is_err());
    assert!(!path.exists());
    fs::write(&path, b"peer").unwrap();
    assert!(root.write(&version, b"mine").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"peer");
    assert_eq!(fs::read(root.0.join("moved")).unwrap(), b"peer");
}

#[test]
fn rejects_traversal() {
    let root = Fixture::new();
    let path = root.0.join("doc");
    let version = root.read().version;
    for bad in [Path::new(""), Path::new("../doc"), path.as_path()] {
        assert!(open(&root.0, bad).is_err());
        assert!(save(&root.0, bad, &version, b"bad").is_err());
    }
    assert_eq!(fs::read(path).unwrap(), b"base");
}

#[cfg(windows)]
#[test]
fn rejects_hard_links_and_read_only_files() {
    let root = Fixture::new();
    let path = root.0.join("doc");
    let version = root.read().version;
    let alias = root.0.join("alias");
    fs::hard_link(&path, &alias).unwrap();
    assert!(open(&root.0, Path::new("doc")).is_err());
    assert!(root.write(&version, b"bad").is_err());
    fs::remove_file(alias).unwrap();
    let original = path.metadata().unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    assert!(open(&root.0, Path::new("doc")).is_err());
    assert!(root.write(&version, b"bad").is_err());
    fs::set_permissions(&path, original).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"base");
}

#[test]
fn only_one_concurrent_save_can_use_a_baseline() {
    let root = Fixture::new();
    let version = root.read().version;
    let barrier = std::sync::Barrier::new(2);
    let run = |bytes: &[u8]| {
        barrier.wait();
        root.write(&version, bytes)
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(|| run(b"first"));
        let second = run(b"second");
        let first = first.join().unwrap();
        assert_ne!(first.is_ok(), second.is_ok());
        assert_eq!(root.read().bytes, first.or(second).unwrap().bytes);
    });
}

#[cfg(unix)]
#[test]
fn owner_mode_preserved_and_replaced_ancestors_refused() {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    let root = Fixture::new();
    let path = root.0.join("doc");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
    let saved = root.write(&root.read().version, b"edited").unwrap();
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o750);
    fs::rename(&path, root.0.join("other")).unwrap();
    symlink("other", &path).unwrap();
    assert!(root.write(&saved.version, b"wrong").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"edited");
    let nested = root.0.join("nested");
    fs::create_dir(&nested).unwrap();
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(nested.join("doc"), b"original").unwrap();
    fs::set_permissions(nested.join("doc"), fs::Permissions::from_mode(0o600)).unwrap();
    let relative = Path::new("nested/doc");
    let version = open(&root.0, relative).unwrap().version;
    fs::rename(&nested, root.0.join("moved")).unwrap();
    symlink("moved", &nested).unwrap();
    assert!(open(&root.0, relative).is_err());
    assert!(save(&root.0, relative, &version, b"wrong").is_err());
    assert_eq!(fs::read(nested.join("doc")).unwrap(), b"original");
}

#[cfg(windows)]
#[test]
fn streams_are_never_edit_targets_and_survive_transaction() {
    let root = Fixture::new();
    let stream = Path::new("doc:other");
    fs::write(root.0.join(stream), b"keep").unwrap();
    assert!(open(&root.0, stream).is_err());
    root.write(&root.read().version, b"new").unwrap();
    assert_eq!(fs::read(root.0.join(stream)).unwrap(), b"keep");
}

#[test]
fn changing_the_authorized_root_invalidates_the_same_file() {
    let root = Fixture::new();
    let parent = root.0.parent().unwrap();
    let relative = root.0.file_name().unwrap();
    let through_parent = Path::new(relative).join("doc");
    let version = open(parent, &through_parent).unwrap().version;
    assert!(root.write(&version, b"wrong context").is_err());
    assert_eq!(root.read().bytes, b"base");
}

#[cfg(target_os = "linux")]
#[test]
fn preserves_extended_metadata_on_the_original_inode() {
    use std::os::fd::AsRawFd;
    let root = Fixture::new();
    let version = root.read().version;
    let file = File::open(root.0.join("doc")).unwrap();
    // SAFETY: constant name and one byte of attribute data.
    let rc = unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            c"user.herdr-test".as_ptr(),
            b"x".as_ptr().cast(),
            1,
            0,
        )
    };
    if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENOTSUP) {
        return;
    }
    assert_eq!(rc, 0);
    // Make the stale version deterministic even on coarse timestamp filesystems.
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o664))
        .unwrap();
    assert!(root.write(&version, b"bad").is_err());
    assert_eq!(fs::read(root.0.join("doc")).unwrap(), b"base");
    root.write(&root.read().version, b"edited").unwrap();
    let mut value = [0u8; 1];
    // SAFETY: constant name and one writable byte.
    let size = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            c"user.herdr-test".as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
        )
    };
    assert_eq!(size, 1);
    assert_eq!(&value, b"x");
    assert_eq!(io::read_to_string(file).unwrap(), "edited");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn shared_files_keep_identity_mode_and_all_aliases_without_directory_writes() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let root = Fixture::new();
    let path = root.0.join("doc");
    let alias = root.0.join("alias");
    fs::hard_link(&path, &alias).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
    let before = path.metadata().unwrap();
    for mode in [0o775, 0o555, 0o111] {
        fs::set_permissions(&root.0, fs::Permissions::from_mode(mode)).unwrap();
        let version = root.read().version;
        root.write(&version, "中文".as_bytes()).unwrap();
        assert_eq!(fs::read(&alias).unwrap(), "中文".as_bytes());
        let name = Path::new("alias");
        let peer = open(&root.0, name).unwrap();
        assert!(root.write(&peer.version, b"wrong path").is_err());
        save(&root.0, name, &peer.version, b"x").unwrap();
        for link in [&path, &alias] {
            assert_eq!(fs::read(link).unwrap(), b"x");
            let after = link.metadata().unwrap();
            assert_eq!(after.dev(), before.dev());
            assert_eq!(after.ino(), before.ino());
            assert_eq!(after.uid(), before.uid());
            assert_eq!(after.gid(), before.gid());
            assert_eq!(after.mode(), before.mode());
            assert_eq!(after.nlink(), 2);
        }
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn revocation_follows_kernel_access_even_in_a_writable_directory() {
    use std::os::unix::fs::PermissionsExt;
    let root = Fixture::new();
    let path = root.0.join("doc");
    let version = root.read().version;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"base");
    match File::options().read(true).write(true).open(&path) {
        Err(system) => {
            for error in [
                open(&root.0, Path::new("doc")).unwrap_err(),
                root.write(&version, b"bad").unwrap_err(),
            ] {
                assert_eq!(error.kind(), system.kind());
                assert!(error.to_string().contains("Open file"));
                assert!(error.to_string().contains(&system.to_string()));
            }
            assert_eq!(fs::read(&path).unwrap(), b"base");
        }
        Ok(_) => {
            // A privileged runner may legitimately bypass mode bits.
            assert!(root.write(&version, b"stale").is_err());
            root.write(&root.read().version, b"allowed").unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"allowed");
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn access_acl_survives_save_through_hard_link() {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    let root = Fixture::new();
    let path = root.0.join("doc");
    let alias = root.0.join("alias");
    fs::hard_link(&path, &alias).unwrap();
    let file = File::open(&path).unwrap();
    // Linux posix_acl_xattr_header and five posix_acl_xattr_entry values.
    // A named user entry prevents normalization to just the mode bits.
    let mut acl = 2u32.to_le_bytes().to_vec();
    let other = if file.metadata().unwrap().uid() == 1 {
        2
    } else {
        1
    };
    for (tag, permissions, id) in [
        (1u16, 6u16, u32::MAX),
        (2, 6, other),
        (4, 0, u32::MAX),
        (16, 6, u32::MAX),
        (32, 0, u32::MAX),
    ] {
        acl.extend(tag.to_le_bytes());
        acl.extend(permissions.to_le_bytes());
        acl.extend(id.to_le_bytes());
    }
    let name = c"system.posix_acl_access";
    // SAFETY: the descriptor, name and sized ACL bytes remain live.
    let rc = unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            acl.as_ptr().cast(),
            acl.len(),
            0,
        )
    };
    if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENOTSUP) {
        return;
    }
    assert_eq!(rc, 0, "{}", io::Error::last_os_error());
    let relative = Path::new("alias");
    let version = open(&root.0, relative).unwrap().version;
    save(&root.0, relative, &version, b"edited").unwrap();
    let mut after = vec![0u8; acl.len()];
    // SAFETY: the output buffer is writable up to its stated length.
    let size = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            after.as_mut_ptr().cast(),
            after.len(),
        )
    };
    assert_eq!(size, acl.len() as isize);
    assert_eq!(after, acl);
    assert_eq!(fs::read(path).unwrap(), b"edited");
    assert_eq!(fs::read(alias).unwrap(), b"edited");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn replacing_a_directory_cannot_rebind_a_hard_link_to_the_same_inode() {
    let root = Fixture::new();
    let nested = root.0.join("nested");
    let replacement = root.0.join("replacement");
    for dir in [&nested, &replacement] {
        fs::create_dir(dir).unwrap();
        fs::hard_link(root.0.join("doc"), dir.join("doc")).unwrap();
    }
    let relative = Path::new("nested/doc");
    let version = open(&root.0, relative).unwrap().version;
    fs::rename(&nested, root.0.join("moved")).unwrap();
    fs::rename(&replacement, &nested).unwrap();
    let error = save(&root.0, relative, &version, b"wrong").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(nested.join("doc")).unwrap(), b"base");
    assert_eq!(root.read().bytes, b"base");
}
