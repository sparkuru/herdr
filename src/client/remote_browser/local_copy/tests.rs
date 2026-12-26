use super::*;
use std::{fs as disk, time::Duration};

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "herdr-copy-{}-{}",
            std::process::id(),
            crate::client::file_connection::next_id()
        ));
        disk::create_dir(&base).unwrap();
        let tree = Self(base.canonicalize().unwrap());
        disk::create_dir(tree.0.join("out")).unwrap();
        tree
    }

    fn scope(&self) -> Scope {
        Scope {
            generation: 1,
            boot: "boot".into(),
            workspace: "w1".into(),
            pane: "p1".into(),
            token: 42,
            pinned: false,
            root: self.0.clone(),
        }
    }

    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        disk::write(&path, data).unwrap();
        path
    }

    fn review(&self, paths: Vec<PathBuf>) -> Review {
        wait(Review::dropped(self.scope(), paths, "out".into()).unwrap()).unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        disk::remove_dir_all(&self.0).unwrap();
    }
}

fn wait<T>(job: Job<T>) -> io::Result<T> {
    job.result.recv_timeout(Duration::from_secs(10)).unwrap()
}

#[test]
fn workspace_local_copy_reviews_binary_and_empty_files_before_publishing() {
    let tree = Tree::new();
    let bytes = vec![0xff; 131073];
    let first = tree.file("中文 file", &bytes);
    let empty = tree.file("empty", b"");
    let scope = tree.scope();
    let paths = vec!["中文 file".into(), "empty".into()];
    let sources = wait(Sources::copy(scope.clone(), paths).unwrap()).unwrap();
    let review = wait(sources.paste(&scope, "out".into()).unwrap()).unwrap();
    let out = tree.0.join("out");
    assert_eq!(review.destination(), out);
    assert_eq!(review.total(), bytes.len() as u64);
    assert_eq!(review.items().len(), 2);
    assert_eq!(disk::read_dir(&out).unwrap().count(), 0);
    let report = wait(review.confirm(&scope, "out").unwrap()).unwrap();
    assert!(report.stopped.is_none());
    assert!(report.scope == scope);
    assert_eq!(report.directory, "out");
    assert_eq!(report.completed, ["中文 file", "empty"]);
    assert_eq!(disk::read(first).unwrap(), bytes);
    assert_eq!(disk::read(out.join("中文 file")).unwrap(), bytes);
    assert_eq!(
        disk::read(empty).unwrap(),
        disk::read(out.join("empty")).unwrap()
    );
}

#[test]
fn workspace_local_copy_rejects_stale_owner_directory_and_token() {
    let tree = Tree::new();
    let path = tree.file("one", b"one");
    let scope = tree.scope();
    let sources = wait(Sources::copy(scope.clone(), vec!["one".into()]).unwrap()).unwrap();
    let mut other = scope.clone();
    other.workspace = "w2".into();
    assert!(sources.paste(&other, "out".into()).is_err());
    let review = || tree.review(vec![path.clone()]);
    assert!(review().confirm(&other, "out").is_err());
    other = scope.clone();
    other.pane = "p2".into();
    assert!(review().confirm(&other, "out").is_err());
    other = scope.clone();
    other.token += 1;
    assert!(review().confirm(&other, "out").is_err());
    assert!(review().confirm(&scope, "").is_err());
    assert_eq!(disk::read_dir(tree.0.join("out")).unwrap().count(), 0);
}

#[test]
fn workspace_local_copy_rejects_traversal_directories_duplicates_and_self() {
    let tree = Tree::new();
    let path = tree.file("one", b"kept");
    let scope = tree.scope();
    let prepare =
        |paths, dir: &str| wait(Review::dropped(scope.clone(), paths, dir.into()).unwrap());
    assert!(prepare(vec![path.clone()], "../").is_err());
    // PathBuf::join on a verbatim Windows root can erase the parent component
    // before the drop reaches the validator. Preserve the exact input bytes.
    let traversal = |tail: &str| {
        let mut raw = tree.0.as_os_str().to_owned();
        raw.push(std::path::MAIN_SEPARATOR_STR);
        raw.push(tail);
        let error = prepare(vec![PathBuf::from(raw)], "out")
            .err()
            .expect("parent component accepted");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    };
    traversal("out/../one");
    #[cfg(windows)]
    traversal(r"out\..\one");
    assert!(prepare(vec![tree.0.join("out")], "").is_err());
    assert!(prepare(vec![path.clone(), path.clone()], "out").is_err());
    assert!(wait(Sources::copy(scope.clone(), vec!["../one".into()]).unwrap()).is_err());
    let review = prepare(vec![path.clone()], "").unwrap();
    let report = wait(review.confirm(&scope, "").unwrap()).unwrap();
    assert!(report.completed.is_empty());
    assert_eq!(
        report.stopped.unwrap().1.kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(disk::read(path).unwrap(), b"kept");
}

#[test]
fn workspace_local_copy_late_conflict_keeps_published_prefix_and_existing_content() {
    let tree = Tree::new();
    let review = tree.review(vec![
        tree.file("one", b"first"),
        tree.file("two", b"second"),
        tree.file("three", b"third"),
    ]);
    let existing = tree.file("out/two", b"user");
    let report = wait(review.confirm(&tree.scope(), "out").unwrap()).unwrap();
    assert_eq!(report.completed, ["one"]);
    assert_eq!(report.stopped.unwrap().0, "two");
    assert_eq!(disk::read(existing).unwrap(), b"user");
    assert_eq!(disk::read(tree.0.join("out/one")).unwrap(), b"first");
    assert!(!tree.0.join("out/three").exists());
}

#[test]
fn workspace_local_copy_cancel_keeps_only_completed_items() {
    let tree = Tree::new();
    let review = tree.review(vec![tree.file("a", b"a"), tree.file("b", b"b")]);
    let progress = Progress::default();
    let report = review.run(&progress, |_| {
        progress.cancelled.store(true, Ordering::Release);
    });
    assert_eq!(report.completed, ["a"]);
    assert_eq!(report.stopped.unwrap().0, "b");
    assert_eq!(disk::read_dir(tree.0.join("out")).unwrap().count(), 1);
    assert_eq!(disk::read(tree.0.join("out/a")).unwrap(), b"a");
}

#[test]
fn workspace_local_copy_rejects_replaced_source_with_identical_bytes() {
    let tree = Tree::new();
    let path = tree.file("source", b"data");
    let review = tree.review(vec![path.clone()]);
    let original = &review.sources.items[0];
    let old = tree.0.join("old");
    match disk::rename(&path, &old) {
        Ok(()) => {
            tree.file("source", b"data");
            // Match size and modification time so only identity distinguishes
            // the replacement from the reviewed file.
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(original.modified)
                .unwrap();
            let replacement = open(&path).unwrap();
            assert_eq!(
                replacement.metadata().unwrap().modified().unwrap(),
                original.modified
            );
            assert_ne!(upload::identity(&replacement).unwrap(), original.id);
            let report = wait(review.confirm(&tree.scope(), "out").unwrap()).unwrap();
            assert!(report.completed.is_empty());
            let (name, error) = report.stopped.expect("replacement accepted");
            assert_eq!(name, "source");
            assert_eq!(error.to_string(), "Copy source changed");
            assert_eq!(disk::read(old).unwrap(), b"data");
            assert_eq!(disk::read(path).unwrap(), b"data");
        }
        #[cfg(windows)]
        Err(error) if error.raw_os_error() == Some(32) => {
            // ERROR_SHARING_VIOLATION: prove the original is still pinned and
            // the same rename succeeds only after releasing the review.
            assert!(!old.try_exists().unwrap());
            assert_eq!(
                upload::identity(&original.verify().unwrap()).unwrap(),
                original.id
            );
            assert_eq!(disk::read(&path).unwrap(), b"data");
            drop(review);
            disk::rename(&path, &old).unwrap();
            assert_eq!(disk::read(old).unwrap(), b"data");
        }
        Err(error) => panic!("unexpected source rename failure: {error}"),
    }
    assert!(!tree.0.join("out/source").exists());
}

#[cfg(unix)]
#[test]
fn workspace_local_copy_rejects_replaced_parent_and_linked_paths() {
    use std::os::unix::fs::symlink;
    let tree = Tree::new();
    let path = tree.file("source", b"data");
    let out = tree.0.join("out");
    let old = tree.0.join("old");
    let review = tree.review(vec![path.clone()]);
    disk::rename(&out, &old).unwrap();
    disk::create_dir(&out).unwrap();
    let report = wait(review.confirm(&tree.scope(), "out").unwrap()).unwrap();
    assert!(report.stopped.is_some());
    let review = tree.review(vec![path.clone()]);
    disk::remove_dir(&out).unwrap();
    symlink(&old, &out).unwrap();
    let report = wait(review.confirm(&tree.scope(), "out").unwrap()).unwrap();
    assert!(report.stopped.is_some());
    assert_eq!(disk::read_dir(old).unwrap().count(), 0);
    let link = tree.0.join("link");
    symlink(path, &link).unwrap();
    assert!(wait(Review::dropped(tree.scope(), vec![link], String::new()).unwrap()).is_err());
}

#[cfg(unix)]
#[test]
fn workspace_local_copy_refuses_source_link_even_if_it_resolves_to_reviewed_file() {
    use std::os::unix::fs::symlink;
    let tree = Tree::new();
    let path = tree.file("one", b"data");
    let review = tree.review(vec![path.clone()]);
    let moved = tree.0.join("moved");
    disk::rename(&path, &moved).unwrap();
    symlink(moved, path).unwrap();
    let report = wait(review.confirm(&tree.scope(), "out").unwrap()).unwrap();
    assert!(report.stopped.is_some());
    assert_eq!(disk::read_dir(tree.0.join("out")).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn workspace_local_copy_rejects_new_root_even_if_destination_is_moved_back() {
    let tree = Tree::new();
    let root = tree.0.join("workspace");
    disk::create_dir(&root).unwrap();
    disk::create_dir(root.join("target")).unwrap();
    let mut scope = tree.scope();
    scope.root = root.clone();
    let paths = vec![tree.file("external", b"data")];
    let review = wait(Review::dropped(scope.clone(), paths, "target".into()).unwrap()).unwrap();
    let old = tree.0.join("old");
    disk::rename(&root, &old).unwrap();
    disk::create_dir(&root).unwrap();
    disk::rename(old.join("target"), root.join("target")).unwrap();
    let report = wait(review.confirm(&scope, "target").unwrap()).unwrap();
    assert!(report.stopped.is_some());
    assert!(!root.join("target/external").exists());
}

mod ui {
    use super::{Scope, Tree};
    use crate::client::remote_browser::*;
    use std::time::{Duration, Instant};

    fn browser(tree: &Tree) -> RemoteBrowser {
        let mut b = RemoteBrowser {
            files: true,
            paths: true,
            local: true,
            root: tree.0.to_str().unwrap().to_owned(),
            size: Some(ClientSurfaceSize { cols: 40, rows: 16 }),
            ..Default::default()
        };
        for name in ["a", "b", "out"] {
            b.rows.push(Row::File(Item {
                path: name.into(),
                dir: name == "out",
            }));
        }
        b.poll_copy(Some(tree.scope()), true, Instant::now());
        b
    }

    fn mouse(button: ClientMouseButton, column: u16, row: u16) -> (String, Event) {
        (
            INSTANCE.into(),
            Event::Mouse {
                kind: ClientMouseKind::Down(button),
                position: ClientMousePosition::Cell { column, row },
                geometry: None,
                modifiers: 0,
                lines: 1,
            },
        )
    }

    fn poll(b: &mut RemoteBrowser, scope: &Scope, done: impl Fn(&RemoteBrowser) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            b.poll_copy(Some(scope.clone()), true, Instant::now());
            let mut buf = Buffer::empty(Rect::new(0, 0, 40, 16));
            b.draw(&mut buf, &Palette::catppuccin(), Style::default());
            if done(b) {
                return;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    #[test]
    fn workspace_local_copy_menu_batch_rechecks_context_and_merges_watch_events() {
        use ClientMouseButton::{Left, Right};
        let tree = Tree::new();
        tree.file("a", b"one");
        tree.file("b", b"two");
        let mut b = browser(&tree);
        b.toggle_download_mark(0);
        b.toggle_download_mark(1);
        b.input(vec![mouse(Right, 3, 2), mouse(Left, 4, 3)]);
        poll(&mut b, &tree.scope(), |b| b.copy.can_paste());
        b.input(vec![mouse(Right, 3, 4), mouse(Left, 4, 5)]);
        poll(&mut b, &tree.scope(), |b| b.copy.ready);
        let out = tree.0.join("out");
        b.input(vec![mouse(Left, 9, 15)]);
        assert!(b.copy_needs_context());
        b.copy_context_sent(Some(77));
        b.copy_context_reply(76, 42, tree.0.to_str().unwrap(), false);
        b.poll_copy(Some(tree.scope()), true, Instant::now());
        assert!(!b.copy_needs_context());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
        b.empty_folders.insert("out".into());
        b.watch_supported = true;
        b.invalidate_directories(&["out".into()], &["out".into()]);
        b.copy_context_reply(77, 42, tree.0.to_str().unwrap(), false);
        poll(&mut b, &tree.scope(), |b| {
            !b.copy_due(Instant::now() + Duration::from_secs(1))
        });
        assert_eq!(std::fs::read(out.join("a")).unwrap(), b"one");
        assert_eq!(std::fs::read(out.join("b")).unwrap(), b"two");
        assert_eq!(b.uploads.invalidated.len(), 1);
        assert_eq!(b.marked_items().len(), 2);
        assert_eq!(b.selected, 2);
    }

    #[test]
    fn workspace_local_copy_drop_requires_local_review_and_fresh_pane() {
        use ClientMouseButton::Left;
        let tree = Tree::new();
        let path = tree.file("中文 file", b"data");
        let paste = || (INSTANCE.into(), Event::Paste(path.display().to_string()));
        let mut b = browser(&tree);
        b.selected = 2;
        b.local = false;
        b.input(vec![paste()]);
        assert!(!b.copy.open());
        b.local = true;
        b.input(vec![(INSTANCE.into(), Event::Paste("echo hello\n".into()))]);
        assert!(!b.copy.open());
        b.input(vec![paste(), mouse(Left, 1, 15)]);
        assert!(!b.copy_needs_context());
        b.input(vec![paste()]);
        poll(&mut b, &tree.scope(), |b| b.copy.ready);
        b.input(vec![mouse(Left, 9, 15)]);
        b.copy_context_sent(Some(8));
        b.copy_context_reply(8, 42, tree.0.to_str().unwrap(), false);
        let mut other = tree.scope();
        other.pane = "p2".into();
        b.poll_copy(Some(other), true, Instant::now());
        assert!(!b.copy.open());
        assert!(!tree.0.join("out/中文 file").exists());
    }

    #[test]
    fn workspace_local_copy_drop_refreshes_without_watch() {
        let tree = Tree::new();
        let path = tree.file("中文 file", b"content");
        let mut b = browser(&tree);
        b.selected = 2;
        b.empty_folders.insert("out".into());
        b.input(vec![(
            INSTANCE.into(),
            Event::Paste(format!("'{}' ", path.display())),
        )]);
        poll(&mut b, &tree.scope(), |b| b.copy.ready);
        b.input(vec![mouse(ClientMouseButton::Left, 9, 15)]);
        b.copy_context_sent(Some(9));
        b.copy_context_reply(9, 42, tree.0.to_str().unwrap(), false);
        poll(&mut b, &tree.scope(), |b| b.watch_queued());
        assert_eq!(
            std::fs::read(tree.0.join("out/中文 file")).unwrap(),
            b"content"
        );
        assert!(
            matches!(b.next_upload_refresh(), Some(Query::List { path, offset: 0 }) if path == "out")
        );
    }
}

#[cfg(unix)]
#[test]
fn workspace_local_copy_reports_destination_permission_loss_after_review() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let tree = Tree::new();
    let out = tree.0.join("out");
    let metadata = out.metadata().unwrap();
    // Root can bypass the permission bits in a disposable fixture.
    if metadata.uid() == 0 {
        return;
    }
    let source = tree.file("original", b"keep");
    let review = tree.review(vec![source.clone()]);
    disk::set_permissions(&out, disk::Permissions::from_mode(0o500)).unwrap();
    let result = wait(review.confirm(&tree.scope(), "out").unwrap());
    disk::set_permissions(&out, metadata.permissions()).unwrap();
    let report = result.unwrap();
    assert_eq!(
        report.stopped.unwrap().1.kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(report.completed.is_empty());
    assert_eq!(disk::read(source).unwrap(), b"keep");
    assert_eq!(disk::read_dir(out).unwrap().count(), 0);
}
