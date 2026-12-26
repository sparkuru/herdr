use super::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "herdr-watch-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn changes(watch: &mut Watch) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let paths = watch.poll().unwrap();
        if !paths.is_empty() {
            return paths;
        }
        assert!(
            Instant::now() < deadline,
            "directory notification timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn workspace_files_watch_merges_bursts_without_postponing_delivery() {
    let start = Instant::now();
    let paths = [String::new(), "a".into(), "b".into()];
    let mut pending = Pending::default();
    for tick in 0..300 {
        let now = start + Duration::from_millis(tick);
        pending.mark(2, now);
        pending.mark(0, now);
        assert!(pending.take(&paths, now).is_empty());
    }
    pending.mark(2, start + WINDOW);
    assert_eq!(pending.take(&paths, start + WINDOW), ["", "b"]);
    assert!(pending.take(&paths, start + WINDOW).is_empty());
    pending.mark(1, start + WINDOW);
    assert_eq!(pending.take(&paths, start + WINDOW * 2), ["a"]);
}

#[test]
fn workspace_files_watch_overflow_supersedes_partial_batch_and_requires_rebuild() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("a")).unwrap();
    let mut watch = Watch::new(&root.0, &["a".into()]).unwrap();
    watch.pending.mark(1, Instant::now());
    watch.pending.lost = true;
    assert_eq!(watch.pending.take(&watch.paths, Instant::now()), ["", "a"]);
    assert_eq!(watch.poll().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
}

#[test]
fn workspace_files_watch_observes_visible_directories_only() {
    let root = Fixture::new();
    let expanded = root.0.join("展开");
    let collapsed = root.0.join("closed");
    fs::create_dir(&expanded).unwrap();
    fs::create_dir(&collapsed).unwrap();
    let mut watch = Watch::new(&root.0, &["".into(), "展开".into(), "展开".into()]).unwrap();
    assert!(watch.poll().unwrap().is_empty());
    fs::write(collapsed.join("hidden"), b"x").unwrap();
    fs::write(expanded.join("one"), b"x").unwrap();
    assert_eq!(changes(&mut watch), ["展开"]);
    fs::rename(expanded.join("one"), root.0.join("two")).unwrap();
    let mut paths = changes(&mut watch);
    if paths.len() == 1 {
        paths.extend(changes(&mut watch));
        paths.sort();
        paths.dedup();
    }
    assert_eq!(paths, ["", "展开"]);
    fs::remove_file(root.0.join("two")).unwrap();
    assert_eq!(changes(&mut watch), [""]);
    drop(watch);
    fs::remove_dir(expanded).unwrap();
}

#[test]
fn workspace_files_watch_rejects_untrusted_paths_and_excess_subscriptions() {
    let root = Fixture::new();
    assert!(Watch::new(Path::new("."), &[]).is_err());
    for path in [
        "..", "/tmp", "a/../b", "a//b", "a/.", "a\\b", "a\0b", "a\nb",
    ] {
        assert_eq!(
            Watch::new(&root.0, &[path.into()]).err().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert!(Watch::new(&root.0, &vec![String::new(); LIMIT + 1]).is_err());
}

#[cfg(unix)]
#[test]
fn workspace_files_watch_rejects_links_and_invalidates_replaced_directories() {
    use std::os::unix::fs::symlink;

    let root = Fixture::new();
    let outside = Fixture::new();
    fs::create_dir(outside.0.join("child")).unwrap();
    let dir = root.0.join("expanded");
    fs::create_dir(&dir).unwrap();
    let mut watch = Watch::new(&root.0, &["expanded".into()]).unwrap();
    fs::rename(&dir, root.0.join("moved")).unwrap();
    symlink(&outside.0, &dir).unwrap();
    assert_eq!(changes(&mut watch), ["", "expanded"]);
    assert_eq!(watch.poll().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    assert!(Watch::new(&dir, &[]).is_err());
    assert!(Watch::new(&dir.join("child"), &[]).is_err());
    assert!(Watch::new(&root.0, &["expanded/child".into()]).is_err());
}
