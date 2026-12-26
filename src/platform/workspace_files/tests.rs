use super::*;
use std::fs;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "herdr-native-receive-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        create_stage_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn native_receive_round_trip_and_stage_identity() {
    let root = Fixture::new();
    let directory = Path::new("中文 space/empty");
    download_directory(&root.0, directory).unwrap();
    let canonical = root.0.canonicalize().unwrap();
    assert!(list(&canonical, directory).unwrap().next().is_none());
    let path = directory.join("文 件.bin");
    let mut pending = PendingFile::create(&root.0, &path).unwrap();
    let identity = pending.file.try_clone().unwrap();
    pending.file.write_all(b"\0payload\xff").unwrap();
    assert!(!root.0.join(&path).exists());
    pending.commit().unwrap();
    assert!(same_staged_file(&identity, &root.0.join(&path)));
    let mut bytes = Vec::new();
    read(&canonical, &path)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes.as_slice(), b"\0payload\xff");
    drop(identity);
    assert_eq!(
        PendingFile::create(&canonical, &path).err().unwrap().kind(),
        io::ErrorKind::AlreadyExists
    );
}

#[test]
fn native_receive_cancel_and_lost_publish_race_leave_no_temporary_entries() {
    let root = Fixture::new();
    let target = Path::new("race");
    let mut first = PendingFile::create(&root.0, target).unwrap();
    first.file.write_all(b"incomplete").unwrap();
    drop(first);
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
    let loser = PendingFile::create(&root.0, target).unwrap();
    let mut winner = PendingFile::create(&root.0, target).unwrap();
    winner.file.write_all(b"keep").unwrap();
    winner.commit().unwrap();
    assert!(loser.commit().is_err());
    assert_eq!(fs::read(root.0.join(target)).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
}

#[test]
fn native_receive_rejects_traversal_missing_root_and_absolute_tail() {
    let root = Fixture::new();
    let outside = Fixture::new();
    for path in [Path::new("../escape"), outside.0.as_path()] {
        assert!(download_directory(&root.0, path).is_err());
        assert!(PendingFile::create(&root.0, path).is_err());
        assert!(read(&root.0, path).is_err());
        assert!(list(&root.0, path).is_err());
    }
    assert!(download_directory(&root.0.join("missing"), Path::new("dir")).is_err());
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
}

#[test]
fn native_receive_rejects_linked_directory_and_root() {
    let root = Fixture::new();
    let target = root.0.join("outside");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("source"), b"outside").unwrap();
    #[cfg(target_os = "macos")]
    std::os::unix::fs::symlink(&target, root.0.join("link")).unwrap();
    #[cfg(windows)]
    {
        // A junction needs no symbolic-link privilege. Keep user paths out of cmd.
        assert!(std::process::Command::new("cmd.exe")
            .current_dir(&root.0)
            .args(["/d", "/c", "mklink", "/J", "link", "outside"])
            .status()
            .unwrap()
            .success());
    }
    assert!(list(&root.0, Path::new("link")).is_err());
    assert!(read(&root.0, Path::new("link/source")).is_err());
    assert!(download_directory(&root.0, Path::new("link/sub")).is_err());
    assert!(PendingFile::create(&root.0, Path::new("link/out")).is_err());
    assert!(PendingFile::create(&root.0.join("link"), Path::new("out")).is_err());
    assert_eq!(fs::read_dir(target).unwrap().count(), 1);
}

#[test]
fn native_receive_parent_swap_cannot_redirect_publication() {
    let root = Fixture::new();
    let parent = root.0.join("parent");
    fs::create_dir(&parent).unwrap();
    let pending = PendingFile::create(&root.0, Path::new("parent/data")).unwrap();
    let moved = root.0.join("moved");
    #[cfg(windows)]
    {
        assert!(fs::rename(&parent, &moved).is_err());
        pending.commit().unwrap();
        assert_eq!(fs::metadata(parent.join("data")).unwrap().len(), 0);
    }
    #[cfg(target_os = "macos")]
    {
        fs::rename(&parent, &moved).unwrap();
        fs::create_dir(&parent).unwrap();
        assert!(pending.commit().is_err());
        assert_eq!(fs::read_dir(moved).unwrap().count(), 0);
        assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
    }
}

#[cfg(windows)]
#[test]
fn native_receive_cannot_move_pending_source_to_redirect_publication() {
    let root = Fixture::new();
    let outside = Fixture::new();
    let mut pending = PendingFile::create(&root.0, Path::new("result")).unwrap();
    pending.file.write_all(b"payload").unwrap();
    let temp = fs::read_dir(&root.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(fs::rename(&temp, outside.0.join("moved")).is_err());
    pending.commit().unwrap();
    assert_eq!(fs::read(root.0.join("result")).unwrap(), b"payload");
    assert!(!temp.exists());
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
fn native_receive_rejects_windows_aliases_streams_and_namespace_changes() {
    let root = Fixture::new();
    for name in [
        "nul.txt",
        "prn",
        "CoN .txt",
        "COM1",
        "LPT².txt",
        "CONOUT$",
        "file:stream",
        "trailing.",
        "trailing ",
        "wild*",
        "a?b",
        r"C:relative",
        r"\rooted",
        r"\\host\share\file",
        r"\\?\UNC\host\share\file",
        r"\\.\PhysicalDrive0",
    ] {
        let path = Path::new(name);
        assert!(PendingFile::create(&root.0, path).is_err(), "{name}");
        assert!(download_directory(&root.0, path).is_err(), "{name}");
    }
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
}

#[cfg(target_os = "macos")]
#[test]
fn native_receive_does_not_publish_or_clean_up_a_substituted_source() {
    let root = Fixture::new();
    let pending = PendingFile::create(&root.0, Path::new("output")).unwrap();
    let dir = fs::read_dir(&root.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let source = dir.join("data");
    fs::rename(&source, dir.join("moved")).unwrap();
    fs::write(&source, b"replacement").unwrap();
    assert!(pending.commit().is_err());
    assert!(!root.0.join("output").exists());
    assert_eq!(fs::read(source).unwrap(), b"replacement");
}
