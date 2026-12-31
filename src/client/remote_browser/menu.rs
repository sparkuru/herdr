//! Native workspace popup. Keep the menu target independent of row activation.
use super::*;
use crate::client::shell::{native_menu_rect, render_native_context_menu, NativeContextMenuRow};

#[derive(Debug)]
pub(super) struct Popup {
    rect: Rect,
    screen: Rect,
    anchor: (u16, u16),
    title: Option<String>,
    pub(super) labels: Vec<&'static str>,
    rows: Vec<Option<usize>>,
    first_row: usize,
    pub(super) highlighted: usize,
}

impl Popup {
    pub(super) fn new(
        x: u16,
        y: u16,
        labels: Vec<&'static str>,
        size: ClientSurfaceSize,
        separators_before: &[usize],
    ) -> Option<Self> {
        if labels.is_empty() || size.cols < 3 || size.rows < 3 {
            return None;
        }
        let mut rows = Vec::new();
        for index in 0..labels.len() {
            if index > 0 && separators_before.contains(&index) {
                rows.push(None);
            }
            rows.push(Some(index));
        }
        let screen = Rect::new(0, 0, size.cols, size.rows);
        let mut popup = Self {
            rect: Rect::default(),
            screen,
            anchor: (x, y),
            labels,
            rows,
            first_row: 0,
            title: None,
            highlighted: 0,
        };
        popup.rect = native_menu_rect(
            popup.screen,
            popup.anchor,
            0,
            popup.rows.len(),
            &popup.native_rows(),
        );
        Some(popup)
    }

    fn native_rows(&self) -> Vec<NativeContextMenuRow<'_>> {
        self.rows
            .iter()
            .map(|index| match index {
                Some(index) => NativeContextMenuRow::Item {
                    label: self.labels[*index],
                    index: Some(*index),
                },
                None => NativeContextMenuRow::Separator,
            })
            .collect()
    }

    pub(super) fn contains(&self, x: u16, y: u16) -> bool {
        self.rect.contains((x, y).into())
    }

    pub(super) fn hit(&self, x: u16, y: u16) -> Option<usize> {
        let a = self.rect;
        if x <= a.x || x >= a.right() - 1 || y <= a.y || y >= a.bottom() - 1 {
            return None;
        }
        self.rows
            .get(self.first_row + usize::from(y - a.y - 1))
            .copied()
            .flatten()
    }

    pub(super) fn move_by(&mut self, delta: isize) {
        self.select(self.highlighted.saturating_add_signed(delta));
    }

    pub(super) fn select(&mut self, index: usize) {
        self.highlighted = index.min(self.labels.len() - 1);
        let Some(row) = self
            .rows
            .iter()
            .position(|entry| *entry == Some(self.highlighted))
        else {
            return;
        };
        let height = usize::from(self.rect.height.saturating_sub(2));
        if row < self.first_row {
            self.first_row = row;
        } else if row >= self.first_row + height {
            self.first_row = row + 1 - height;
        }
    }

    pub(super) fn page_size(&self) -> isize {
        isize::try_from(self.rect.height.saturating_sub(2).max(1)).unwrap_or(isize::MAX)
    }

    pub(super) fn draw(&self, buffer: &mut Buffer, palette: &Palette) {
        let rows = self.native_rows();
        if render_native_context_menu(
            buffer,
            self.screen,
            self.anchor,
            0,
            rows.len(),
            self.first_row,
            &rows,
            self.highlighted,
            palette,
            |buffer, area, label, _, _, style| {
                buffer.set_stringn(area.x, area.y, label, usize::from(area.width), style);
            },
        )
        .is_none()
        {
            return;
        }
        if let Some(title) = &self.title {
            let offset = u16::from(self.first_row > 0) * 2;
            let width = self.rect.width.saturating_sub(2 + offset);
            if width > 0 {
                buffer.set_stringn(
                    self.rect.x + 1 + offset,
                    self.rect.y,
                    title,
                    usize::from(width),
                    Style::default().fg(palette.accent).bg(palette.panel_bg),
                );
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Copy,
    Paste(bool),
    Path(usize),
    Paths,
    Transfer(char),
    Commands,
    Panel,
    Pin,
    SetRoot,
    Collapse,
}

impl Action {
    fn group(self) -> u8 {
        match self {
            Self::Panel => 0,
            Self::Copy | Self::Paste(_) => 1,
            Self::Transfer(_) => 2,
            Self::Commands => 3,
            Self::Pin | Self::SetRoot | Self::Collapse => 4,
            Self::Paths => 5,
            Self::Path(0 | 1) => 6,
            Self::Path(_) => 7,
        }
    }
}

pub(super) struct Menu {
    pub(super) popup: Popup,
    actions: Vec<Action>,
    target: Option<Item>,
    pane: Option<String>,
    parent: Option<Box<Menu>>,
}

impl RemoteBrowser {
    pub(in crate::client) fn menu_open(&self) -> bool {
        self.menu.is_some() || self.transfers.popup_open()
    }

    pub(in crate::client) fn dismiss_menu(&mut self) -> bool {
        let open = self.menu_open();
        self.menu = None;
        self.transfers.close_popup();
        self.dirty |= open;
        open
    }

    pub(super) fn open_menu(&mut self, x: u16, y: u16, paths_only: bool) {
        let Some(size) = self.size else { return };
        if self.mode != Mode::Files || x >= size.cols || y >= size.rows {
            return;
        }
        let body = self.body(size);
        let index = if paths_only {
            Some(self.selected)
        } else if body.contains(&y) {
            let row = self.top + usize::from(y - body.start);
            (row < self.rows.len()).then_some(row)
        } else if y == 1 && size.rows >= 4 {
            None
        } else {
            return;
        };
        let mut entries = Vec::new();
        let idle = !self.local && self.transfers.status.is_none();
        let target = if let Some(index) = index {
            let Some(Row::File(item)) = self.rows.get(index) else {
                return;
            };
            if !paths_only && self.read && !item.dir {
                entries.push(("Open to the right", Action::Panel));
            }
            if !paths_only && self.local && self.copy.available() {
                if !item.dir {
                    entries.push(("Copy", Action::Copy));
                } else if self.copy.can_paste() {
                    entries.push(("Paste", Action::Paste(true)));
                }
            }
            if !paths_only && idle {
                if item.dir && self.transfers.upload {
                    entries.push(("Upload here", Action::Transfer('u')));
                }
                if self.transfers.download && (!item.dir || self.transfers.manifest) {
                    entries.push(("Download", Action::Transfer('d')));
                }
            }
            if self.paths {
                for (i, label) in PATH_ACTIONS.into_iter().enumerate() {
                    entries.push((label, Action::Path(i)));
                }
            }
            if entries.is_empty() {
                return;
            }
            self.selected = index;
            Some(item.clone())
        } else {
            if self.local && self.copy.can_paste() {
                entries.push(("Paste", Action::Paste(false)));
            }
            if idle && self.transfers.upload {
                entries.push(("Upload to root", Action::Transfer('U')));
            }
            if !self.local && self.transfers.footer() {
                entries.push(("Transfers", Action::Transfer('t')));
            }
            if self.actions.enabled {
                entries.push(("Actions", Action::Commands));
            }
            if self.local {
                entries.push(("Set folder", Action::SetRoot));
            }
            entries.push((
                if self.pinned {
                    "Follow pane"
                } else {
                    "Pin folder"
                },
                Action::Pin,
            ));
            entries.push(("Collapse all", Action::Collapse));
            // Empty space opens root actions. Never execute a file action until
            // the user explicitly opens the selected item's Paths submenu.
            match self.rows.get(self.selected) {
                Some(Row::File(item)) if self.paths => {
                    entries.push(("Paths ›", Action::Paths));
                    Some(item.clone())
                }
                _ => None,
            }
        };
        let separators_before: Vec<_> = entries
            .windows(2)
            .enumerate()
            .filter_map(|(index, pair)| {
                (pair[0].1.group() != pair[1].1.group()).then_some(index + 1)
            })
            .collect();
        let (labels, actions) = entries.into_iter().unzip();
        let Some(mut popup) = Popup::new(x, y, labels, size, &separators_before) else {
            return self.path_notice("Resize workspace");
        };
        if paths_only {
            if let Some(item) = &target {
                let name = item.path.rsplit('/').next().unwrap_or(&item.path);
                popup.title = Some(crate::ui::truncate_end(
                    &clean(name),
                    usize::from(popup.rect.width - 2),
                ));
            }
        }
        self.hover = None;
        self.menu = Some(Menu {
            popup,
            actions,
            target,
            pane: self.command_pane.clone(),
            parent: None,
        });
        self.dirty = true;
    }

    fn choose_menu(&mut self, index: usize) {
        let Some(menu) = self.menu.take() else { return };
        self.dirty = true;
        let action = menu.actions[index];
        let needs_item = matches!(
            action,
            Action::Copy
                | Action::Paste(true)
                | Action::Path(_)
                | Action::Paths
                | Action::Transfer('d' | 'u')
                | Action::Panel
        );
        if menu.pane != self.command_pane
            || (needs_item
                && !matches!(
                    (&menu.target, self.rows.get(self.selected)),
                    (Some(target), Some(Row::File(current))) if current == target
                ))
        {
            return self.path_notice("Target changed");
        }
        match action {
            Action::Copy => self.copy_selected(),
            Action::Paste(folder) => self.local_paste(folder),
            Action::Paths if self.paths => {
                self.open_menu(menu.popup.rect.x, menu.popup.rect.y, true);
                if let Some(child) = &mut self.menu {
                    child.parent = Some(Box::new(menu));
                }
            }
            Action::Path(i) if self.paths => self.choose_path(i),
            Action::Path(_) | Action::Paths => self.path_notice("Path unavailable"),
            Action::Transfer(key) => {
                if key == 'd'
                    && menu
                        .target
                        .as_ref()
                        .is_some_and(|item| self.download_marks.get(&item.path) != Some(&item.dir))
                {
                    self.download_marks.clear();
                }
                if key == 'd' && self.transfers.manifest {
                    self.review_download(false);
                } else {
                    self.transfer_shortcut(key);
                }
            }
            Action::Commands => self.open_actions(),
            Action::Panel => self.open_selected_in_panel(),
            Action::Pin => self.toggle_pin(),
            Action::SetRoot => self.open_pin_prompt(),
            Action::Collapse => self.reload(),
        }
    }

    pub(super) fn menu_click(&mut self, x: u16, y: u16) {
        if let Some(i) = self.menu.as_ref().and_then(|m| m.popup.hit(x, y)) {
            self.choose_menu(i);
        } else if self.menu.as_ref().is_some_and(|m| !m.popup.contains(x, y)) {
            self.dismiss_menu();
        }
    }

    pub(super) fn menu_text(&mut self, text: &str) {
        if let Some(i) = self.menu.as_ref().and_then(|m| {
            m.actions
                .iter()
                .position(|a| matches!(a, Action::Path(n) if ["1","2","3","4"][*n] == text))
        }) {
            self.choose_menu(i);
        }
    }

    pub(super) fn menu_input(&mut self, event: Event) {
        let Some(menu) = &mut self.menu else { return };
        let popup = &mut menu.popup;
        match event {
            Event::Key {
                kind: ClientKeyKind::Release,
                ..
            } => {}
            Event::Key { code, .. } => match code {
                Key::Esc | Key::Left if menu.parent.is_some() => {
                    self.menu = menu.parent.take().map(|parent| *parent);
                    self.dirty = true;
                }
                Key::Esc => {
                    self.dismiss_menu();
                }
                Key::Right if matches!(menu.actions[popup.highlighted], Action::Paths) => {
                    let index = popup.highlighted;
                    self.choose_menu(index);
                }
                Key::Down | Key::Up => {
                    popup.move_by(if code == Key::Down { 1 } else { -1 });
                    self.dirty = true;
                }
                Key::PageDown | Key::PageUp => {
                    let page = popup.page_size();
                    popup.move_by(if code == Key::PageDown { page } else { -page });
                    self.dirty = true;
                }
                Key::Home | Key::End => {
                    popup.select(if code == Key::Home { 0 } else { usize::MAX });
                    self.dirty = true;
                }
                Key::Enter => {
                    let i = popup.highlighted;
                    self.choose_menu(i);
                }
                Key::Char(c) => self.menu_text(&c.to_string()),
                _ => {}
            },
            Event::TextCommit(text) => self.menu_text(&text),
            Event::Mouse { kind, position, .. } => {
                let (ClientMousePosition::Cell { column, row }
                | ClientMousePosition::Pixels { column, row, .. }) = position;
                match kind {
                    ClientMouseKind::Down(ClientMouseButton::Left) => self.menu_click(column, row),
                    ClientMouseKind::Down(_) => {
                        self.dismiss_menu();
                    }
                    ClientMouseKind::Moved => {
                        if let Some(i) = popup.hit(column, row) {
                            self.dirty |= popup.highlighted != i;
                            popup.highlighted = i;
                        }
                    }
                    ClientMouseKind::ScrollUp | ClientMouseKind::ScrollDown => {
                        popup.move_by(if kind == ClientMouseKind::ScrollDown {
                            3
                        } else {
                            -3
                        });
                        self.dirty = true;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_context_menu_scrolls_grouped_rows_and_matches_hit_testing() {
        let labels = PATH_ACTIONS.to_vec();
        let size = ClientSurfaceSize { cols: 18, rows: 5 };
        let mut popup = Popup::new(17, 4, labels, size, &[2]).expect("popup");
        assert_eq!(popup.hit(1, 1), Some(0));
        assert_eq!(popup.hit(1, 3), None);
        assert!(popup.contains(1, 3));
        popup.move_by(-1);
        assert_eq!(popup.highlighted, 0);
        popup.move_by(2);
        assert_eq!(popup.hit(1, 1), Some(1));
        assert_eq!(popup.hit(1, 2), None);
        assert_eq!(popup.hit(1, 3), Some(2));
        popup.move_by(10);
        assert_eq!(popup.highlighted, 3);
        assert_eq!(popup.hit(1, 3), Some(3));
        popup.title = Some("file".into());
        let mut buffer = Buffer::empty(Rect::new(0, 0, size.cols, size.rows));
        popup.draw(&mut buffer, &Palette::catppuccin());
        assert_eq!(buffer[(1, 0)].symbol(), "▲");
        assert_eq!(buffer[(3, 0)].symbol(), "f");
        assert_eq!(buffer[(1, 3)].symbol(), "I");
    }

    #[test]
    fn remote_workspace_context_menu_separator_cannot_activate_path() {
        let mut b = RemoteBrowser {
            files: true,
            paths: true,
            size: Some(ClientSurfaceSize { cols: 18, rows: 5 }),
            ..Default::default()
        };
        b.rows.push(Row::File(Item {
            path: "file".into(),
            dir: false,
        }));
        b.open_menu(17, 4, true);
        b.menu_click(1, 3);
        assert!(b.menu_open());
        assert!(b.take_path_action().is_none());
        b.menu.as_mut().unwrap().popup.move_by(2);
        b.menu_click(1, 3);
        let action = b.take_path_action().expect("insert absolute path");
        assert!(action.insert && action.absolute);
        assert_eq!(action.path, "file");
    }

    #[test]
    fn remote_workspace_download_menu_distinguishes_marked_and_unmarked_targets() {
        let mut b = RemoteBrowser {
            files: true,
            size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
            ..Default::default()
        };
        b.set_transfer_support(true, false);
        b.transfers.manifest = true;
        for path in ["a", "b", "dir"] {
            b.rows.push(Row::File(Item {
                path: path.into(),
                dir: path == "dir",
            }));
        }
        b.toggle_download_mark(0);
        b.toggle_download_mark(1);
        b.open_menu(3, 2, false);
        b.choose_menu(0);
        assert_eq!(b.download_selection().len(), 2);
        b.open_menu(3, 4, false);
        assert_eq!(b.menu.as_ref().unwrap().popup.labels[0], "Download");
        b.choose_menu(0);
        assert_eq!(
            b.download_selection(),
            vec![Item {
                path: "dir".into(),
                dir: true
            }]
        );
    }

    #[test]
    fn remote_workspace_context_menu_blank_paths_require_explicit_selection_and_stable_target() {
        let mut b = RemoteBrowser {
            files: true,
            paths: true,
            size: Some(ClientSurfaceSize { cols: 18, rows: 12 }),
            ..Default::default()
        };
        b.open_menu(5, 7, false);
        assert!(!b.menu.as_ref().unwrap().popup.labels.contains(&"Paths ›"));
        b.dismiss_menu();
        b.rows.push(Row::File(Item {
            path: "folder/中文".into(),
            dir: false,
        }));
        for y in [1, 7] {
            b.open_menu(17, y, false);
            let menu = b.menu.as_ref().unwrap();
            let i = menu
                .popup
                .labels
                .iter()
                .position(|label| *label == "Paths ›")
                .unwrap();
            b.choose_menu(i);
            assert!(b.take_path_action().is_none());
            let popup = &b.menu.as_ref().unwrap().popup;
            assert_eq!(popup.title.as_deref(), Some("中文"));
            if y == 7 {
                b.rows.clear();
            }
            b.menu_text("4");
            assert_eq!(b.take_path_action().is_some(), y == 1);
        }
    }
}
