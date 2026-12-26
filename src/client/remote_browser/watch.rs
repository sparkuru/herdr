//! Track the visible Files tree independently of preview and search revisions.
use super::*;
use crate::protocol::files::WATCH_LIMIT;

impl RemoteBrowser {
    pub(super) fn tree_changed(&mut self) {
        self.tree_version = self.tree_version.wrapping_add(1);
        if !self.empty_folders.is_empty() {
            let dirs: std::collections::HashSet<_> = self
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::File(item) if item.dir => Some(item.path.as_str()),
                    _ => None,
                })
                .collect();
            self.empty_folders.retain(|p| {
                if p.is_empty() {
                    self.rows.is_empty()
                } else {
                    dirs.contains(p.as_str())
                }
            });
        }
    }

    pub(in crate::client) fn watch_tree(&self) -> Option<u64> {
        (self.visible()
            && self.mode == Mode::Files
            && !self.root.is_empty()
            && !(self.transfers.panel_open() && self.divider().is_none())
            && (!self.rows.is_empty() || self.empty_folders.contains("")))
        .then_some(self.tree_version)
    }

    pub(in crate::client) fn watch_paths(&self) -> Vec<String> {
        let mut paths = vec![String::new()];
        // Reserve the request envelope. Valid relative names contain no
        // controls or backslashes, so only quotes need extra JSON bytes.
        let mut remaining = crate::protocol::files::REQUEST_LIMIT - 1024;
        for (index, row) in self.rows.iter().enumerate() {
            if let Row::File(item) = row {
                if item.dir && self.expanded(index) {
                    let bytes = item.path.len() + item.path.matches('"').count() + 3;
                    if bytes > remaining {
                        break;
                    }
                    remaining -= bytes;
                    paths.push(item.path.clone());
                    if paths.len() == WATCH_LIMIT {
                        break;
                    }
                }
            }
        }
        paths
    }

    pub(super) fn directory_open(&self, path: &str) -> bool {
        path.is_empty() || self.rows.iter().enumerate().any(|(i, row)| {
            matches!(row, Row::File(item) if item.dir && item.path == path && self.expanded(i))
        })
    }

    pub(in crate::client) fn invalidate_directories(&mut self, paths: &[String], scope: &[String]) {
        if paths.is_empty() {
            return;
        }
        // Only enqueue names from the original subscription, in tree order.
        for path in scope {
            if paths.contains(path) && !self.uploads.invalidated.contains(path) {
                self.uploads.invalidated.push_back(path.clone());
            }
        }
    }

    pub(in crate::client) fn clear_invalidations(&mut self) {
        self.uploads.invalidated.clear();
    }

    pub(in crate::client) fn watching_page(&self) -> bool {
        self.uploads.watched.is_some()
    }

    pub(in crate::client) fn watch_queued(&self) -> bool {
        self.watching_page() || !self.uploads.invalidated.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, dir: bool) -> Item {
        Item {
            path: path.into(),
            dir,
        }
    }

    fn tree() -> RemoteBrowser {
        let mut b = RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 40, rows: 24 }),
            files: true,
            watch_supported: true,
            pinned: true,
            root: "/project".into(),
            ..Default::default()
        };
        b.insert_page(
            String::new(),
            0,
            vec![item("a", true), item("b", true)],
            false,
        );
        b.insert_page("a".into(), 0, Vec::new(), false);
        b.insert_page("b".into(), 0, Vec::new(), false);
        b
    }

    #[test]
    fn workspace_files_watch_empty_children_collapse_hide_and_resume() {
        let mut b = tree();
        assert_eq!(b.watch_paths(), ["", "a", "b"]);
        b.invalidate_directories(&["a".into()], &b.watch_paths());
        b.activate();
        assert_eq!(b.watch_paths(), ["", "b"]);
        assert!(b.next_upload_refresh().is_none());
        b.toggle_download_mark(1);
        b.size = None;
        b.hide_workspace();
        assert!(b.watch_tree().is_none());
        b.size = Some(ClientSurfaceSize { cols: 40, rows: 24 });
        b.resume_root(true, "/project".into(), false);
        assert_eq!(b.watch_paths(), ["", "b"]);
        assert_eq!(b.marked_items(), [item("b", true)]);
        b.select_mode(Mode::Search);
        assert!(b.watch_tree().is_none());
        b.select_mode(Mode::Files);
        assert_eq!(b.watch_paths(), ["", "b"]);
        b.resume_root(false, "/other".into(), true);
        assert!(b.marked_items().is_empty());
        assert_eq!(b.watch_paths(), [""]);
    }

    #[test]
    fn workspace_files_watch_merges_batches_and_keeps_loaded_pages_atomic() {
        let mut b = tree();
        b.insert_page(
            "a".into(),
            0,
            vec![item("a/x", false), item("a/y", false)],
            true,
        );
        b.toggle_download_mark(2);
        b.top = 1;
        let scope = b.watch_paths();
        let dirty = ["a".into(), "unrelated".into(), "a".into()];
        b.invalidate_directories(&dirty, &scope);
        b.invalidate_directories(&dirty, &scope);
        let first = b.next_query().unwrap();
        assert_eq!(
            first,
            Query::List {
                path: "a".into(),
                offset: 0
            }
        );
        b.receive(
            first,
            Ok(Data::List {
                items: vec![item("a/new", false)],
                more: true,
            }),
        );
        assert_eq!(b.marked_items(), [item("a/y", false)]);
        let second = b.next_query().unwrap();
        assert_eq!(
            second,
            Query::List {
                path: "a".into(),
                offset: 1
            }
        );
        b.invalidate_directories(&dirty, &scope);
        b.receive(second, Err("interrupted".into()));
        assert_eq!(b.marked_items(), [item("a/y", false)]);
        let retry = b.next_query().unwrap();
        assert_eq!(
            retry,
            Query::List {
                path: "a".into(),
                offset: 0
            }
        );
        b.receive(
            retry,
            Ok(Data::List {
                items: vec![item("a/new", false), item("a/x", false), item("a/y", false)],
                more: false,
            }),
        );
        assert_eq!((b.top, b.selected), (2, 3));
        assert_eq!(b.marked_items(), [item("a/y", false)]);
        assert!(b.pinned() && b.next_query().is_none());
    }
}
