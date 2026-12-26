//! Re-list changed directories on the existing file request lane. A background
//! refresh must not dismiss the transfer panel or supersede an explicit read.
use super::*;
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
pub(super) struct Uploads {
    pub(super) invalidated: VecDeque<String>,
    pub(super) watched: Option<String>,
    pending: VecDeque<String>,
    manual: VecDeque<String>,
    partial: Vec<Item>,
    pub(super) active: Option<String>,
}

impl Uploads {
    pub(super) fn interrupt(&mut self) {
        if let Some(path) = self.watched.take() {
            if !self.invalidated.contains(&path) {
                self.invalidated.push_front(path);
            }
        }
        self.partial.clear();
        self.manual.clear();
        self.active = None;
    }
}

impl RemoteBrowser {
    pub(super) fn refreshing(&self) -> bool {
        !self.uploads.manual.is_empty()
    }

    pub(super) fn request_refresh(&mut self) {
        if self.local
            || self.mode != Mode::Files
            || self.refreshing()
            || !self.uploads.partial.is_empty()
            || self.uploads.active.is_some()
        {
            return;
        }
        if self.message.as_deref() == Some("Refresh failed") {
            self.message = None;
        }
        self.uploads.manual.push_back(String::new());
        for (index, row) in self.rows.iter().enumerate() {
            if let Row::File(item) = row {
                if item.dir && self.expanded(index) {
                    self.uploads.manual.push_back(item.path.clone());
                }
            }
        }
        // A work tree may have been initialized or removed in place.
        self.check_tools |= self.tools_known();
        self.dirty = true;
    }

    pub(in crate::client) fn upload_saved(&mut self) {
        if let Some(TransferAction::Upload { directory, .. }) = &self.transfers.current {
            if !self.uploads.pending.contains(directory) {
                self.uploads.pending.push_back(directory.clone());
            }
        }
    }

    pub(super) fn next_upload_refresh(&mut self) -> Option<Query> {
        if self.mode != Mode::Files
            || self.uploads.active.is_some()
            || self.file_drag.is_some()
            || self.menu_open()
            || self.transfers.editing()
            || self.transfers.reviewing()
            || self.actions.open()
            || self.pin_prompt.is_some()
        {
            return None;
        }
        // Parents arrive first. Skip folders removed by a parent refresh.
        while self.uploads.manual.front().is_some_and(|path| {
            !path.is_empty()
                && !self
                    .rows
                    .iter()
                    .any(|row| matches!(row,Row::File(item) if item.dir && item.path==*path))
        }) {
            self.uploads.manual.pop_front();
            self.dirty = true;
        }
        let busy = self.transfers.current.is_some() || !self.transfers.queue.is_empty();
        // Finish all loaded pages from one source before mixing in another.
        // A second event during a read stays queued for a trailing pass.
        if self.uploads.watched.is_none()
            && self.uploads.partial.is_empty()
            && !self.refreshing()
            && (busy || self.uploads.pending.is_empty())
        {
            while let Some(path) = self.uploads.invalidated.pop_front() {
                if self.directory_open(&path) {
                    self.uploads.watched = Some(path);
                    break;
                }
            }
        }
        let path = if let Some(path) = &self.uploads.watched {
            path.clone()
        } else if let Some(path) = self.uploads.manual.front() {
            path.clone()
        } else if !busy {
            let path = self.uploads.pending.front()?.clone();
            if self.uploads.partial.is_empty() {
                self.uploads.invalidated.retain(|p| *p != path);
            }
            path
        } else {
            return None;
        };
        self.uploads.active = Some(path.clone());
        Some(Query::List {
            path,
            offset: self.uploads.partial.len(),
        })
    }

    pub(super) fn receive_upload_refresh(&mut self, result: Result<Data, String>) {
        let Some(path) = self.uploads.active.take() else {
            return;
        };
        self.dirty = true;
        let manual = self.refreshing();
        let Ok(Data::List { items, more }) = result else {
            if self.uploads.watched.take().is_some() {
                self.uploads.partial.clear();
                return;
            }
            if !manual {
                self.uploads.pending.pop_front();
            }
            self.uploads.interrupt();
            self.path_notice("Refresh failed");
            return;
        };
        // Re-read the pages already visible in this directory before swapping
        // any rows. A failed later page must leave the old tree intact.
        let has_items = !items.is_empty();
        self.uploads.partial.extend(items);
        if more && has_items && self.uploads.partial.len() < MAX_ROWS {
            let consumed=self.rows.iter().filter(|row|matches!(row,Row::File(item) if item.path.rsplit_once('/').map_or("",|(parent,_)|parent)==path)).count();
            if consumed > self.uploads.partial.len() {
                return;
            }
        }
        let items = std::mem::take(&mut self.uploads.partial);
        let watched = self.uploads.watched.take().is_some();
        if watched {
            if self.menu_open()
                || self.file_drag.is_some()
                || self.actions.open()
                || self.transfers.editing()
                || self.transfers.reviewing()
                || self.pin_prompt.is_some()
            {
                if !self.uploads.invalidated.contains(&path) {
                    self.uploads.invalidated.push_back(path);
                }
                return;
            }
        } else if manual {
            self.uploads.manual.pop_front();
        } else {
            self.uploads.pending.pop_front();
        }
        let (start, end) = if path.is_empty() {
            (0, self.rows.len())
        } else {
            let Some(parent) = self
                .rows
                .iter()
                .position(|row| matches!(row,Row::File(item) if item.dir && item.path == path))
            else {
                return;
            };
            let start = parent + 1;
            let depth = self.rows[parent].depth();
            (
                start,
                start
                    + self.rows[start..]
                        .iter()
                        .take_while(|r| r.depth() > depth)
                        .count(),
            )
        };
        // Retain expanded subtrees under siblings that survived the re-list.
        // Use the first visible path as a scroll anchor across insertions.
        let anchor = self.rows.get(self.top).and_then(|row| match row {
            Row::File(item) => Some(item.path.clone()),
            _ => None,
        });
        let selected = self.rows.get(self.selected).and_then(|row| match row {
            Row::File(item) => Some(item.path.clone()),
            _ => None,
        });
        let depth = if path.is_empty() {
            0
        } else {
            path.matches('/').count() + 1
        };
        // A background update may not silently collapse surviving children
        // to make room. Keep the previous pages until the user frees space.
        if watched && self.rows.len() + items.len() + usize::from(more) > MAX_ROWS {
            let direct = self.rows[start..end]
                .iter()
                .filter(|row| row.depth() == depth)
                .count();
            if self.rows.len() - direct + items.len() + usize::from(more) > MAX_ROWS {
                self.path_notice("Tree full · collapse a folder");
                return;
            }
        }
        if self.rows.len() - (end - start) + items.len() + usize::from(more) > MAX_ROWS {
            self.path_notice("Tree full · collapse a folder");
            return;
        }
        let mut children = HashMap::new();
        let mut subtree = None;
        for row in self.rows.drain(start..end) {
            if row.depth() == depth {
                subtree = match row {
                    Row::File(item) if item.dir => Some(item.path),
                    _ => None,
                };
            } else if let Some(name) = &subtree {
                children
                    .entry(name.clone())
                    .or_insert_with(Vec::new)
                    .push(row);
            }
        }
        let count = items.len();
        let mut replacement = Vec::new();
        for item in items {
            let child = if item.dir {
                children.remove(&item.path)
            } else {
                None
            };
            replacement.push(Row::File(item));
            if let Some(rows) = child {
                replacement.extend(rows);
            }
        }
        if count == 0 {
            self.empty_folders.insert(path.clone());
        } else {
            self.empty_folders.remove(&path);
        }
        if more && count > 0 {
            replacement.push(Row::More {
                path: path.clone(),
                offset: count,
            });
        }
        if self.rows.len() + replacement.len() > MAX_ROWS {
            replacement.retain(|row| row.depth() == depth);
        }
        self.rows.splice(start..start, replacement);
        self.tree_changed();
        self.restore_marks(&path, more);
        if let Some(index) = selected.and_then(|p| {
            self.rows
                .iter()
                .position(|row| matches!(row,Row::File(item) if item.path==p))
        }) {
            self.selected = index;
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        if self.top > 0 {
            if let Some(index) = anchor.and_then(|p| {
                self.rows
                    .iter()
                    .position(|row| matches!(row,Row::File(item) if item.path==p))
            }) {
                self.top = index;
            }
            self.top = self.top.min(self.selected);
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_transfer_manual_refresh_survives_errors_and_active_uploads() {
        let mut b = RemoteBrowser {
            files: true,
            size: Some(ClientSurfaceSize { cols: 30, rows: 20 }),
            ..Default::default()
        };
        let item = |path: &str, dir| Item {
            path: path.into(),
            dir,
        };
        b.insert_page(
            String::new(),
            0,
            vec![item("a", true), item("z", false)],
            false,
        );
        b.insert_page("a".into(), 0, vec![item("a/b", false)], false);
        b.selected = 1;
        b.transfers.current = Some(TransferAction::Upload {
            directory: String::new(),
            local: "/tmp/c".into(),
        });
        b.request_refresh();
        let request = b.next_query().expect("manual refresh during transfer");
        b.request_refresh();
        assert!(b.refreshing() && b.next_query().is_none());
        b.receive(
            request,
            Ok(Data::List {
                items: vec![item("a", true)],
                more: true,
            }),
        );
        assert_eq!(b.rows.len(), 3);
        let page = b.next_query().expect("keep loaded pages");
        assert_eq!(
            page,
            Query::List {
                path: String::new(),
                offset: 1
            }
        );
        b.receive(page, Err("unavailable".into()));
        assert_eq!(b.rows.len(), 3);
        assert!(!b.refreshing());
        assert_eq!(b.message.as_deref(), Some("Refresh failed"));
        b.request_refresh();
        let root = b.next_query().expect("retry");
        b.receive(
            root,
            Ok(Data::List {
                items: vec![item("a", true), item("z", false)],
                more: false,
            }),
        );
        let child = b.next_query().expect("expanded folder");
        assert_eq!(
            child,
            Query::List {
                path: "a".into(),
                offset: 0
            }
        );
        b.receive(
            child,
            Ok(Data::List {
                items: vec![],
                more: false,
            }),
        );
        assert!(matches!(&b.rows[b.selected], Row::File(item) if item.path=="z"));
        assert!(b.transfers.current.is_some() && !b.refreshing());
        assert_eq!(b.next_query(), None);
    }

    #[test]
    fn remote_workspace_transfer_refresh_preserves_selection_and_expansion() {
        let mut b = RemoteBrowser {
            files: true,
            size: Some(ClientSurfaceSize { cols: 32, rows: 20 }),
            ..Default::default()
        };
        let file = |name: &str, dir| Item {
            path: name.into(),
            dir,
        };
        b.insert_page(
            String::new(),
            0,
            vec![file("src", true), file("z", false)],
            false,
        );
        b.insert_page("src".into(), 0, vec![file("src/lib", false)], false);
        b.toggle_download_mark(2);
        b.toggle_download_mark(1);
        b.transfers.panel = true;
        b.transfers.current = Some(TransferAction::Upload {
            directory: String::new(),
            local: "/tmp/readme".into(),
        });
        b.upload_saved();
        b.upload_saved();
        assert_eq!(b.next_query(), None);
        b.transfers.current = None;
        let query = b.next_query().expect("refresh after batch");
        b.receive(
            query,
            Ok(Data::List {
                items: vec![file("docs", true), file("src", true), file("readme", false)],
                more: false,
            }),
        );
        assert!(matches!(&b.rows[b.selected],Row::File(item) if item.path=="src/lib"));
        assert_eq!(b.marked_items(), [file("src/lib", false)]);
        assert_eq!(b.rows.len(), 4);
        assert!(b.transfers.panel);
        assert_eq!(b.next_query(), None);
    }
}
