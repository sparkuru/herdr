//! Only checked rows in the current listing participate in actions. A collapsed
//! subtree or an unread page can carry intent, never an actionable file.
use super::*;
use std::collections::{HashMap, HashSet};

type Marks = HashMap<String, bool>;

#[derive(Clone, Eq, Hash, PartialEq)]
struct Owner {
    workspace: String,
    pane: String,
}

#[derive(Default)]
struct Remembered {
    marks: Marks,
    anchor: Option<Item>,
}

#[derive(Default)]
pub(super) struct Selection {
    connection: Option<(u64, String)>,
    snapshot: Option<u64>,
    owner: Option<Owner>,
    saved: HashMap<Owner, (String, Remembered)>,
    deferred: Remembered,
    press: Option<Press>,
    batch: Option<Vec<PathSelection>>,
    copied_paths: Option<CopiedPaths>,
    text_drop: Option<TextDrop>,
}

struct CopiedPaths {
    connection: (u64, String),
    owner: Owner,
    root: String,
    text: String,
}

struct TextDrop {
    connection: (u64, String),
    owner: Owner,
    token: u64,
    root: String,
    local: bool,
    items: Vec<Item>,
    text: String,
}

struct Press {
    index: usize,
    item: Item,
    origin: (u16, u16),
    moved: bool,
}

fn source_paths(root: &str, items: &[Item]) -> Result<String, &'static str> {
    let bytes = root.as_bytes();
    let windows = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
        || root.starts_with("\\\\");
    if (!root.starts_with('/') && !windows) || root.chars().any(char::is_control) {
        return Err("File source path unavailable");
    }
    if items.is_empty()
        || items.len() > 128
        || items
            .iter()
            .any(|item| !crate::remote_files::valid(&item.path))
    {
        return Err("Select up to 128 valid files or folders");
    }
    let separator = if windows && root.contains('\\') {
        '\\'
    } else {
        '/'
    };
    let mut text = String::new();
    for item in items {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(root);
        if !root.ends_with(['/', '\\']) {
            text.push(separator);
        }
        if separator == '\\' {
            text.push_str(&item.path.replace('/', "\\"));
        } else {
            text.push_str(&item.path);
        }
        if text.len() > 64 * 1024 {
            return Err("Selected paths are too long");
        }
    }
    Ok(text)
}

impl RemoteBrowser {
    pub(super) fn document_origin(&self, path: &str) -> Option<BrowserOrigin> {
        let (generation, boot) = self.selection.connection.as_ref()?;
        let owner = self.selection.owner.as_ref()?;
        Some(BrowserOrigin {
            generation: *generation,
            boot: boot.clone(),
            workspace: owner.workspace.clone(),
            pane: owner.pane.clone(),
            local: self.local,
            root: self.root.clone(),
            path: path.to_owned(),
        })
    }

    pub(super) fn selection_context(&mut self, shell: &ClientShellState, files: bool) {
        let Some((generation, snapshot)) =
            shell.files_generation().zip(shell.remote_dock_snapshot())
        else {
            self.cancel_tree_press();
            self.selection = Selection::default();
            self.download_marks.clear();
            return;
        };
        // A temporarily unavailable surface can suppress Files without ending
        // the connection. Keep parked selections keyed to the original boot.
        self.bind_selection(generation, snapshot);
        if !files {
            self.cancel_tree_press();
            self.discard_path_batch();
            self.discard_text_drop();
        }
    }

    fn bind_selection(&mut self, generation: u64, snapshot: &ClientShellSnapshot) {
        if self
            .selection
            .connection
            .as_ref()
            .is_none_or(|(id, boot)| *id != generation || *boot != snapshot.boot_id)
        {
            self.cancel_tree_press();
            self.selection = Selection {
                connection: Some((generation, snapshot.boot_id.clone())),
                ..Default::default()
            };
            self.download_marks.clear();
        }
        if self.selection.snapshot == Some(snapshot.revision) {
            return;
        }
        self.selection.snapshot = Some(snapshot.revision);
        let owner = snapshot
            .focused_workspace_id
            .as_ref()
            .zip(snapshot.focused_pane_id.as_ref())
            .map(|(workspace, pane)| Owner {
                workspace: workspace.clone(),
                pane: pane.clone(),
            });
        if self.selection.owner != owner {
            self.save_selection();
            self.selection.owner = owner;
        }
        if !self.selection.saved.is_empty() {
            let live: HashSet<_> = snapshot
                .panes
                .iter()
                .map(|p| (&p.workspace_id, &p.pane_id))
                .collect();
            self.selection
                .saved
                .retain(|key, _| live.contains(&(&key.workspace, &key.pane)));
        }
    }

    pub(super) fn save_selection(&mut self) {
        self.cancel_tree_press();
        self.selection.batch = None;
        self.discard_text_drop();
        self.editor_batch = None;
        self.defer_marks();
        let state = std::mem::take(&mut self.selection.deferred);
        // A transient empty root (cwd probe before focus reset) must
        // not overwrite the last confirmed source.
        let Some(owner) = self
            .selection
            .owner
            .as_ref()
            .filter(|_| !self.root.is_empty())
        else {
            return;
        };
        if state.marks.is_empty() && state.anchor.is_none() {
            self.selection.saved.remove(owner);
        } else {
            self.selection
                .saved
                .insert(owner.clone(), (self.root.clone(), state));
        }
    }

    pub(super) fn selection_root(&mut self, root: &str) {
        self.path_action = None;
        self.save_selection();
        if root.is_empty() {
            return;
        }
        // A real change consumes the previous root permanently.
        if let Some(owner) = &self.selection.owner {
            self.selection.deferred = self
                .selection
                .saved
                .remove(owner)
                .filter(|(old, _)| old == root)
                .map(|(_, state)| state)
                .unwrap_or_default();
        }
    }

    pub(super) fn defer_marks(&mut self) {
        self.selection
            .deferred
            .marks
            .extend(self.download_marks.drain());
    }

    pub(super) fn clear_selection(&mut self) {
        self.download_marks.clear();
        self.selection.deferred = Remembered::default();
        self.dirty = true;
    }

    pub(super) fn has_selection(&self) -> bool {
        !self.download_marks.is_empty() || !self.selection.deferred.marks.is_empty()
    }

    // A complete listing proves absence only for its direct children. A
    // missing directory or a replacement file also invalidates its subtree.
    pub(super) fn restore_marks(&mut self, parent: &str, more: bool) {
        // A background listing can arrive while a file is held. Keep the
        // gesture only when its source still occupies the same row. Release
        // also checks the scroll origin, selection and active connection.
        if self.selection.press.as_ref().is_some_and(|press| {
            !matches!(self.rows.get(press.index), Some(Row::File(item)) if item == &press.item)
        }) {
            self.cancel_tree_press();
        }
        if !self.has_selection() && self.selection.deferred.anchor.is_none() {
            return;
        }
        self.defer_marks();
        let visible: HashMap<_, _> = self
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::File(item) => Some((item.path.as_str(), item.dir)),
                _ => None,
            })
            .collect();
        let valid = |path: &str, dir: bool| {
            let relative = if parent.is_empty() {
                path
            } else if let Some(child) = path.strip_prefix(parent).and_then(|p| p.strip_prefix('/'))
            {
                child
            } else {
                return true;
            };
            let (child, expected) = match relative.find('/') {
                Some(index) => (&path[..path.len() - relative.len() + index], true),
                None => (path, dir),
            };
            visible.get(child).map_or(more, |kind| *kind == expected)
        };
        let deferred = &mut self.selection.deferred;
        if deferred
            .anchor
            .as_ref()
            .is_some_and(|a| !valid(&a.path, a.dir))
        {
            deferred.anchor = None;
        }
        deferred.marks.retain(|path, dir| valid(path, *dir));
        for (path, dir) in visible {
            if deferred.marks.get(path) == Some(&dir) {
                if let Some((key, value)) = deferred.marks.remove_entry(path) {
                    self.download_marks.insert(key, value);
                }
            }
        }
    }

    pub(super) fn toggle_download_mark(&mut self, index: usize) {
        let Some(Row::File(item)) = self.rows.get(index) else {
            return;
        };
        self.selection.deferred.anchor = Some(item.clone());
        self.selected = index;
        if self.download_marks.remove(&item.path).is_none() {
            self.download_marks.insert(item.path.clone(), item.dir);
        }
        self.dirty = true;
    }

    fn extend_marks(&mut self, index: usize) {
        let Some(Row::File(item)) = self.rows.get(index) else {
            return;
        };
        let anchor = self
            .selection
            .deferred
            .anchor
            .as_ref()
            .and_then(|a| {
                self.rows
                    .iter()
                    .position(|r| matches!(r, Row::File(i) if i == a))
            })
            .unwrap_or_else(|| {
                self.selection.deferred.anchor = Some(item.clone());
                index
            });
        for row in &self.rows[anchor.min(index)..=anchor.max(index)] {
            if let Row::File(item) = row {
                self.download_marks.insert(item.path.clone(), item.dir);
            }
        }
        self.selected = index;
        self.dirty = true;
    }

    pub(super) fn marked_items(&self) -> Vec<Item> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::File(item) if self.download_marks.get(&item.path) == Some(&item.dir) => {
                    Some(item.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn copy_selection_paths(&mut self) {
        self.selection.copied_paths = None;
        let Some((connection, owner)) = self
            .selection
            .connection
            .clone()
            .zip(self.selection.owner.clone())
            .filter(|_| self.copy_token.is_some())
        else {
            return self.path_notice("File source unavailable");
        };
        let items = if self.download_marks.is_empty() {
            match self.rows.get(self.selected) {
                Some(Row::File(item)) => vec![item.clone()],
                _ => Vec::new(),
            }
        } else {
            self.marked_items()
        };
        let text = match source_paths(&self.root, &items) {
            Ok(text) => text,
            Err(notice) => return self.path_notice(notice),
        };
        self.selection.copied_paths = Some(CopiedPaths {
            connection,
            owner,
            root: self.root.clone(),
            text,
        });
    }

    fn queue_text_drop(&mut self, item: Item) {
        self.discard_text_drop();
        let Some(((connection, owner), token)) = self
            .selection
            .connection
            .clone()
            .zip(self.selection.owner.clone())
            .zip(self.copy_token)
        else {
            return self.path_notice("File source unavailable");
        };
        let items = if self.download_marks.get(&item.path) == Some(&item.dir) {
            self.marked_items()
        } else {
            vec![item]
        };
        let text = match source_paths(&self.root, &items) {
            Ok(text) => text,
            Err(notice) => return self.path_notice(notice),
        };
        self.selection.text_drop = Some(TextDrop {
            connection,
            owner,
            token,
            root: self.root.clone(),
            local: self.local,
            items,
            text,
        });
    }

    pub(super) fn discard_text_drop(&mut self) {
        self.selection.text_drop = None;
    }

    pub(super) fn send_text_drop(
        &mut self,
        shell: &mut ClientShellState,
        outcome: &mut ClientShellInput,
    ) {
        let Some(drop) = self.selection.text_drop.take() else {
            return;
        };
        let valid = self.visible()
            && self.mode == Mode::Files
            && shell.dock_is_focused()
            && self.copy_token == Some(drop.token)
            && self.root == drop.root
            && self.local == drop.local
            && self.selection.connection.as_ref() == Some(&drop.connection)
            && self.selection.owner.as_ref() == Some(&drop.owner)
            && shell.files_generation() == Some(drop.connection.0)
            && shell.remote_dock_snapshot().is_some_and(|snapshot| {
                snapshot.boot_id == drop.connection.1
                    && snapshot.focused_workspace_id.as_deref()
                        == Some(drop.owner.workspace.as_str())
                    && snapshot.focused_pane_id.as_deref() == Some(drop.owner.pane.as_str())
                    && snapshot.panes.iter().any(|pane| {
                        pane.workspace_id == drop.owner.workspace && pane.pane_id == drop.owner.pane
                    })
            })
            && drop.items.iter().all(|item| {
                self.rows
                    .iter()
                    .any(|row| matches!(row, Row::File(current) if current == item))
            });
        if !valid {
            self.path_notice("File source changed");
        } else if shell.accept_text_drop(&drop.text) {
            shell.set_dock_focused(false, outcome);
            outcome.repaint = true;
        } else {
            self.path_notice("Text target unavailable");
        }
    }

    pub(super) fn send_copied_paths(&mut self, shell: &mut ClientShellState) {
        let Some(copied) = self.selection.copied_paths.take() else {
            return;
        };
        let valid = self.copy_token.is_some()
            && self.root == copied.root
            && self.selection.connection.as_ref() == Some(&copied.connection)
            && shell.files_generation() == Some(copied.connection.0)
            && shell.remote_dock_snapshot().is_some_and(|snapshot| {
                snapshot.boot_id == copied.connection.1
                    && snapshot.panes.iter().any(|pane| {
                        pane.workspace_id == copied.owner.workspace
                            && pane.pane_id == copied.owner.pane
                    })
            });
        if valid {
            #[cfg(not(test))]
            let sent = crate::selection::write_osc52_bytes(copied.text.as_bytes());
            #[cfg(test)]
            let sent = true;
            shell.remember_copied_file_paths(copied.text, copied.connection.0, copied.connection.1);
            self.path_notice(if sent {
                "Path copy sent"
            } else {
                "Clipboard unavailable · Ctrl+V in Notes"
            });
        } else {
            self.path_notice("File source changed");
        }
    }

    pub(super) fn cancel_tree_press(&mut self) {
        self.selection.press = None;
        self.dirty |= self.file_drag.take().is_some();
    }

    pub(super) fn tree_rows(&self) -> std::ops::Range<u16> {
        let Some(size) = self.size else { return 0..0 };
        if !self.files
            || self.mode != Mode::Files
            || self.actions.open()
            || self.menu_open()
            || self.pin_prompt.is_some()
            || self.transfers.editing()
            || self.transfers.reviewing()
            || (self.transfers.panel_open() && self.divider().is_none())
        {
            return 0..0;
        }
        self.body(size)
    }

    // Transfers owns the drag decoration and its own release hit test.
    // A pane release is consumed here before it can reach that handler.
    pub(super) fn tree_gesture(&mut self, event: &Event) -> bool {
        use ClientMouseButton::Left;
        use ClientMouseKind::{Down, Drag, Up};
        let Event::Mouse {
            kind,
            position,
            modifiers,
            ..
        } = event
        else {
            let pressed = self.selection.press.take().is_some();
            return self.file_gesture(event)
                || (pressed && matches!(event, Event::Key { code: Key::Esc, .. }));
        };
        let (ClientMousePosition::Cell { column: x, row: y }
        | ClientMousePosition::Pixels {
            column: x, row: y, ..
        }) = *position;
        match kind {
            Down(Left) => {
                self.cancel_tree_press();
                let rows = self.tree_rows();
                if !rows.contains(&y) || self.size.is_none_or(|s| x >= s.cols) {
                    return false;
                }
                let index = self.top + usize::from(y - rows.start);
                let keys = KeyModifiers::from_bits_truncate(*modifiers);
                if keys.intersects(KeyModifiers::CONTROL | KeyModifiers::SHIFT) {
                    self.split.focus_files();
                    if keys.contains(KeyModifiers::SHIFT) {
                        self.extend_marks(index);
                    } else {
                        self.toggle_download_mark(index);
                    }
                    return true;
                }
                if *modifiers != 0 || x == 0 || self.mark_at(x, y).is_some() {
                    return false;
                }
                let Some(Row::File(item)) = self.rows.get(index) else {
                    return false;
                };
                let press = Press {
                    index,
                    item: item.clone(),
                    origin: (x, y),
                    moved: false,
                };
                let transfer = self.file_gesture(event);
                if transfer || self.files {
                    self.selection.press = Some(press);
                    self.split.focus_files();
                    self.selected = index;
                    self.dirty = true;
                    return true;
                }
                false
            }
            Drag(Left) if self.selection.press.is_some() => {
                if *modifiers != 0 {
                    self.cancel_tree_press();
                    return true;
                }
                if let Some(press) = &mut self.selection.press {
                    press.moved |= press.origin != (x, y);
                }
                self.file_gesture(event);
                true
            }
            Up(Left) if self.selection.press.is_some() => {
                let Some(press) = self.selection.press.take() else {
                    return true;
                };
                let rows = self.tree_rows();
                let valid = *modifiers == 0
                    && self.selected == press.index
                    && rows.contains(&press.origin.1)
                    && self.top + usize::from(press.origin.1 - rows.start) == press.index
                    && matches!(self.rows.get(press.index), Some(Row::File(i)) if i == &press.item);
                if !valid || (!press.moved && press.origin != (x, y)) {
                    self.cancel_tree_press();
                } else if *position == ClientShellState::FILES_EDITOR_DROP {
                    self.cancel_tree_press();
                    if press.moved {
                        self.queue_editor_files(press.item);
                    }
                } else if *position == ClientShellState::FILES_TEXT_DROP {
                    self.cancel_tree_press();
                    if press.moved {
                        self.queue_text_drop(press.item);
                    }
                } else if *position == ClientShellState::FILES_PANE_DROP {
                    self.cancel_tree_press();
                    self.insert_dragged(press.item);
                } else if !press.moved && !press.item.dir {
                    self.cancel_tree_press();
                    let now = std::time::Instant::now();
                    let double = self.last_file_click.as_ref().is_some_and(|(path, time)| {
                        *path == press.item.path
                            && now.duration_since(*time) < std::time::Duration::from_millis(400)
                    });
                    if double {
                        self.pin_clicked = true;
                        self.last_file_click = None;
                    } else {
                        self.activate();
                        self.last_file_click = Some((press.item.path, now));
                    }
                } else if self.file_drag.is_some() {
                    self.file_gesture(event);
                } else if !press.moved {
                    self.activate();
                }
                true
            }
            ClientMouseKind::Moved => self.file_gesture(event),
            _ => {
                self.selection.press = None;
                self.file_gesture(event)
            }
        }
    }

    pub(super) fn dragged_file_count(&self) -> usize {
        let Some(press) = self.selection.press.as_ref().filter(|p| p.moved) else {
            return 0;
        };
        if self.download_marks.get(&press.item.path) == Some(&press.item.dir) {
            self.download_marks.values().filter(|dir| !**dir).count()
        } else {
            usize::from(!press.item.dir)
        }
    }

    fn insert_dragged(&mut self, item: Item) {
        self.path_action = None;
        self.selection.batch = None;
        if !self.paths
            || self.root.is_empty()
            || self.root.chars().any(char::is_control)
            || self
                .selection
                .owner
                .as_ref()
                .is_none_or(|owner| self.command_pane.as_ref() != Some(&owner.pane))
        {
            return self.path_notice("Path insertion unavailable");
        }
        let items = if self.download_marks.get(&item.path) == Some(&item.dir) {
            self.marked_items()
        } else {
            vec![item]
        };
        if items.is_empty() || items.iter().any(|i| !crate::remote_files::valid(&i.path)) {
            return self.path_notice("Invalid file path");
        }
        let mut paths: Vec<_> = items
            .into_iter()
            .map(|item| PathSelection {
                path: item.path,
                absolute: true,
                insert: true,
            })
            .collect();
        if paths.len() == 1 {
            self.path_action = paths.pop();
        } else {
            self.selection.batch = Some(paths);
        }
    }

    // Consume on the same focused reconcile as take_path_action. The connection
    // must bind one token to the entire request and never loop over Action::Path.
    pub(in crate::client) fn take_path_batch(&mut self) -> Option<Vec<PathSelection>> {
        self.selection.batch.take()
    }

    pub(super) fn discard_path_batch(&mut self) {
        self.selection.batch = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ClientMouseButton::Left;
    use ClientMouseKind::{Down, Drag, Up};

    fn item(path: &str, dir: bool) -> Item {
        Item {
            path: path.into(),
            dir,
        }
    }

    fn browser() -> RemoteBrowser {
        let mut b = RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 32, rows: 16 }),
            files: true,
            read: true,
            local: true,
            root: "/repo".into(),
            paths: true,
            ..Default::default()
        };
        b.command_support(false, Some("a"));
        b.selection.owner = Some(Owner {
            workspace: "space".into(),
            pane: "a".into(),
        });
        b
    }

    fn mouse(kind: ClientMouseKind, row: u16, keys: KeyModifiers) -> (String, Event) {
        let position = if row == u16::MAX {
            ClientShellState::FILES_PANE_DROP
        } else {
            ClientMousePosition::Cell { column: 5, row }
        };
        (
            INSTANCE.into(),
            Event::Mouse {
                kind,
                position,
                geometry: None,
                modifiers: keys.bits(),
                lines: 1,
            },
        )
    }

    fn drag(b: &mut RemoteBrowser, row: u16) {
        b.input(vec![
            mouse(Down(Left), row, KeyModifiers::empty()),
            mouse(Drag(Left), 10, KeyModifiers::empty()),
            mouse(Up(Left), u16::MAX, KeyModifiers::empty()),
        ]);
    }

    fn drag_to_text(b: &mut RemoteBrowser, row: u16) {
        b.input(vec![
            mouse(Down(Left), row, KeyModifiers::empty()),
            mouse(Drag(Left), 10, KeyModifiers::empty()),
            (
                INSTANCE.into(),
                Event::Mouse {
                    kind: Up(Left),
                    position: ClientShellState::FILES_TEXT_DROP,
                    geometry: None,
                    modifiers: 0,
                    lines: 1,
                },
            ),
        ]);
    }

    #[test]
    fn files_text_drop_preserves_source_paths_and_selection_order() {
        let mut b = browser();
        b.selection.connection = Some((7, "boot".into()));
        b.copy_token = Some(42);
        b.insert_page(
            String::new(),
            0,
            vec![
                item("中 文 '$(x)'", false),
                item("folder/name.md", false),
                item("alone", false),
            ],
            false,
        );
        b.toggle_download_mark(1);
        b.toggle_download_mark(0);
        drag_to_text(&mut b, 3);
        assert_eq!(
            b.selection.text_drop.take().map(|drop| drop.text),
            Some("/repo/中 文 '$(x)'\n/repo/folder/name.md".into())
        );
        drag_to_text(&mut b, 4);
        assert_eq!(
            b.selection.text_drop.take().map(|drop| drop.text),
            Some("/repo/alone".into())
        );
        b.root = "C:\\work".into();
        drag_to_text(&mut b, 3);
        assert_eq!(
            b.selection.text_drop.take().map(|drop| drop.text),
            Some("C:\\work\\中 文 '$(x)'\nC:\\work\\folder\\name.md".into())
        );
        assert!(b.pending.is_none());
        assert!(b.take_path_action().is_none() && b.take_path_batch().is_none());
        assert!(b.take_transfer_action().is_none() && b.transfers.pending_downloads.is_empty());
    }

    #[test]
    fn files_text_drop_rejects_invalid_source_and_cannot_replay_after_context_change() {
        let mut b = browser();
        b.selection.connection = Some((7, "boot".into()));
        b.copy_token = Some(42);
        b.insert_page(String::new(), 0, vec![item("good", false)], false);
        drag_to_text(&mut b, 2);
        assert!(b.selection.text_drop.is_some());
        b.set_root("/other".into());
        assert!(b.selection.text_drop.is_none());

        b.root = "/repo".into();
        drag_to_text(&mut b, 2);
        assert!(b.selection.text_drop.is_some());
        b.input(vec![mouse(
            ClientMouseKind::Moved,
            6,
            KeyModifiers::empty(),
        )]);
        assert!(b.selection.text_drop.is_some());
        b.input(vec![mouse(Down(Left), 2, KeyModifiers::empty())]);
        assert!(b.selection.text_drop.is_none());
        b.cancel_tree_press();

        b.copy_token = None;
        drag_to_text(&mut b, 2);
        assert!(b.selection.text_drop.is_none());
        b.copy_token = Some(42);
        b.root = "relative".into();
        drag_to_text(&mut b, 2);
        assert!(b.selection.text_drop.is_none());
        b.root = "/repo".into();
        b.rows[0] = Row::File(item("bad\nname", false));
        drag_to_text(&mut b, 2);
        assert!(b.selection.text_drop.is_none());
        assert!(b.take_path_action().is_none() && b.take_path_batch().is_none());
        assert!(b.take_transfer_action().is_none());
    }

    #[test]
    fn files_copy_key_uses_ordered_source_paths_and_rejects_invalid_selection() {
        let mut b = browser();
        b.copy_token = Some(42);
        b.selection.connection = Some((7, "boot".into()));
        b.insert_page(
            String::new(),
            0,
            vec![item("a b", false), item("folder", true)],
            false,
        );
        b.toggle_download_mark(0);
        b.toggle_download_mark(1);
        let copy = || {
            (
                INSTANCE.into(),
                Event::from_terminal_key(crate::input::TerminalKey::new(
                    crossterm::event::KeyCode::Char('c'),
                    KeyModifiers::CONTROL,
                ))
                .unwrap(),
            )
        };
        b.input(vec![copy()]);
        assert_eq!(
            b.selection
                .copied_paths
                .as_ref()
                .map(|copy| copy.text.as_str()),
            Some("/repo/a b\n/repo/folder")
        );
        assert!(b.take_transfer_action().is_none() && b.take_path_action().is_none());

        b.root = "C:\\work".into();
        b.input(vec![copy()]);
        assert_eq!(
            b.selection
                .copied_paths
                .as_ref()
                .map(|copy| copy.text.as_str()),
            Some("C:\\work\\a b\nC:\\work\\folder")
        );
        b.root = "relative".into();
        b.input(vec![copy()]);
        assert!(b.selection.copied_paths.is_none());
        assert!(b.take_transfer_action().is_none());
    }

    #[test]
    fn workspace_files_selection_local_reverse_range_skips_more_and_uses_scrolled_anchor() {
        let mut b = browser();
        let dir = item("dir", true);
        let inner = item("dir/child", false);
        let last = item("z", false);
        b.insert_page(String::new(), 0, vec![dir.clone(), last.clone()], false);
        b.insert_page("dir".into(), 0, vec![inner.clone()], true);
        let mut buf = Buffer::empty(Rect::new(0, 0, 32, 16));
        b.draw(&mut buf, &Palette::catppuccin(), Style::default());
        assert_eq!(buf[(0, 2)].symbol(), "□");
        b.top = 1;
        b.input(vec![
            mouse(Down(Left), 4, KeyModifiers::CONTROL),
            mouse(Down(Left), 2, KeyModifiers::SHIFT),
        ]);
        assert_eq!(b.marked_items(), [inner.clone(), last.clone()]);
        b.top = 0;
        b.input(vec![
            mouse(Down(Left), 2, KeyModifiers::CONTROL),
            mouse(Down(Left), 5, KeyModifiers::SHIFT),
            mouse(Down(Left), 3, KeyModifiers::CONTROL),
        ]);
        assert_eq!(b.marked_items(), [dir, last]);
        assert!(b.pending.is_none() && b.file_drag.is_none());
        assert!(b.take_transfer_action().is_none());
        b.clear_selection();
        b.input(vec![mouse(Down(Left), 3, KeyModifiers::SHIFT)]);
        assert_eq!(b.marked_items(), [inner]);
    }

    #[test]
    fn workspace_files_selection_reloads_pages_and_forgets_deleted_or_replaced_children() {
        let mut b = browser();
        let folder = item("d", true);
        let child = item("d/a", false);
        let tail = item("tail", false);
        b.insert_page(String::new(), 0, vec![folder.clone(), tail.clone()], false);
        b.insert_page("d".into(), 0, vec![child.clone()], false);
        b.click(0, 4);
        b.click(0, 3);
        b.selected = 0;
        b.activate();
        assert_eq!(b.marked_items(), std::slice::from_ref(&tail));
        b.insert_page("d".into(), 0, vec![child.clone()], false);
        assert_eq!(b.marked_items(), [child.clone(), tail.clone()]);
        b.reload();
        b.insert_page(String::new(), 0, vec![folder.clone()], true);
        assert!(b.marked_items().is_empty());
        b.insert_page(String::new(), 1, vec![tail.clone()], false);
        assert_eq!(b.marked_items(), [tail]);
        b.insert_page("d".into(), 0, vec![item("d/a", true)], false);
        b.reload();
        b.insert_page(String::new(), 0, vec![folder], false);
        b.insert_page("d".into(), 0, vec![child], false);
        assert!(!b.has_selection());
        b.extend_marks(0);
        assert_eq!(b.marked_items(), [item("d", true)]);
    }

    #[test]
    fn remote_workspace_drag_paths_are_atomic_ordered_and_never_transfers() {
        let mut b = browser();
        let first = "中 文 '$(echo x)'";
        b.insert_page(
            String::new(),
            0,
            vec![item(first, false), item("b", false)],
            false,
        );
        b.toggle_download_mark(1);
        drag(&mut b, 2);
        assert_eq!(
            b.take_path_action(),
            Some(PathSelection {
                path: first.into(),
                absolute: true,
                insert: true,
            })
        );
        b.toggle_download_mark(0);
        drag(&mut b, 3);
        assert!(b.take_path_action().is_none());
        let batch = b.take_path_batch().unwrap();
        assert!(batch.iter().all(|p| p.absolute && p.insert));
        assert_eq!(
            batch.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(),
            [first, "b"]
        );
        assert!(b.take_path_batch().is_none());
        assert!(b.take_transfer_action().is_none() && b.transfers.pending_downloads.is_empty());
        b.input(vec![
            mouse(Down(Left), 2, KeyModifiers::empty()),
            mouse(Up(Left), 2, KeyModifiers::empty()),
        ]);
        assert_eq!(b.next_query(), Some(Query::Read { path: first.into() }));
    }

    #[test]
    fn held_tree_drag_survives_refresh_only_for_the_same_source() {
        for path in ["original", "replacement"] {
            let mut b = browser();
            b.insert_page(String::new(), 0, vec![item("original", false)], false);
            b.input(vec![
                mouse(Down(Left), 2, KeyModifiers::empty()),
                mouse(Drag(Left), 8, KeyModifiers::empty()),
            ]);
            assert_eq!(b.dragged_file_count(), 1);
            b.rows[0] = Row::File(item(path, false));
            b.restore_marks("", false);
            assert!(b.take_path_action().is_none());
            b.input(vec![mouse(Up(Left), u16::MAX, KeyModifiers::empty())]);
            assert_eq!(
                b.take_path_action().map(|a| a.path),
                (path == "original").then(|| path.to_owned())
            );
        }
    }

    #[test]
    fn remote_workspace_drag_rejects_stale_invalid_or_incomplete_gestures() {
        let mut b = browser();
        b.insert_page(
            String::new(),
            0,
            vec![item("a", false), item("bad\nname", false)],
            false,
        );
        b.toggle_download_mark(0);
        b.toggle_download_mark(1);
        drag(&mut b, 2);
        assert!(b.take_path_batch().is_none() && b.take_path_action().is_none());
        b.clear_selection();
        b.input(vec![
            mouse(Down(Left), 2, KeyModifiers::empty()),
            mouse(Up(Left), u16::MAX, KeyModifiers::empty()),
        ]);
        assert!(b.take_path_action().is_none());
        b.command_support(false, Some("other"));
        drag(&mut b, 2);
        assert!(b.take_path_action().is_none());
        b.command_support(false, Some("a"));
        b.input(vec![
            mouse(Down(Left), 2, KeyModifiers::empty()),
            mouse(Drag(Left), 8, KeyModifiers::empty()),
        ]);
        b.set_root("/other".into());
        b.input(vec![mouse(Up(Left), u16::MAX, KeyModifiers::empty())]);
        assert!(b.take_path_action().is_none() && b.pending.is_none());
        b.set_paths_available(false);
        drag(&mut b, 2);
        assert!(b.take_path_action().is_none() && b.take_transfer_action().is_none());
    }

    #[test]
    fn remote_workspace_drag_modifiers_never_queue_or_preview_in_split_view() {
        let mut b = browser();
        b.local = false;
        b.set_transfer_support(true, true);
        b.set_manifest_support(true);
        b.size = Some(ClientSurfaceSize { cols: 32, rows: 36 });
        b.insert_page(
            String::new(),
            0,
            vec![item("a", false), item("b", false)],
            false,
        );
        b.transfer_shortcut('t');
        let target = b.download_drop_area().unwrap().y;
        for (row, key) in [(2, KeyModifiers::CONTROL), (3, KeyModifiers::SHIFT)] {
            b.input(vec![
                mouse(Down(Left), row, key),
                mouse(Drag(Left), target, KeyModifiers::empty()),
                mouse(Up(Left), target, KeyModifiers::empty()),
            ]);
        }
        assert_eq!(b.marked_items(), [item("a", false), item("b", false)]);
        assert!(b.transfers.pending_downloads.is_empty() && b.pending.is_none());
        drag(&mut b, 3);
        assert_eq!(b.take_path_batch().unwrap().len(), 2);
        assert!(b.transfers.pending_downloads.is_empty());
        let target = b.download_drop_area().unwrap().y;
        b.input(vec![
            mouse(Down(Left), 2, KeyModifiers::empty()),
            mouse(Drag(Left), target, KeyModifiers::empty()),
            mouse(Up(Left), target, KeyModifiers::empty()),
        ]);
        assert_eq!(b.transfers.pending_downloads.len(), 2);
        assert!(b.take_path_action().is_none() && b.take_transfer_action().is_none());
    }

    #[test]
    fn remote_workspace_download_approved_batch_survives_selection_and_refresh() {
        let mut b = browser();
        b.local = false;
        b.set_transfer_support(true, true);
        b.set_manifest_support(true);
        b.insert_page(
            String::new(),
            0,
            vec![item("a", false), item("b", false)],
            false,
        );
        b.toggle_download_mark(0);
        b.transfer_shortcut('d');
        let query = b.next_query().unwrap();
        b.receive(
            query,
            Ok(Data::DownloadManifest {
                items: vec![crate::protocol::files::DownloadItem {
                    path: "a".into(),
                    dir: false,
                    size: 7,
                }],
            }),
        );
        b.transfer_key(Key::Enter, 0, None);
        let approved = b.transfers.queue.clone();
        assert!(!approved.is_empty());
        b.toggle_download_mark(1);
        b.request_refresh();
        let query = b.next_upload_refresh().unwrap();
        b.receive(
            query,
            Ok(Data::List {
                items: vec![item("b", true)],
                more: false,
            }),
        );
        assert!(b.marked_items().is_empty());
        assert_eq!(b.transfers.queue, approved);
    }
}
