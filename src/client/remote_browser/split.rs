//! The file tree and Transfers share one native surface. Mouse events arrive in
//! surface cells, while the history view uses coordinates local to its panel.
use super::*;

#[derive(Default)]
pub(super) struct Split {
    rows: Option<u16>,
    pub(super) hovered: bool,
    files_focus: bool,
    resizing: bool,
    over_panel: bool,
}

impl Split {
    pub(super) fn focus_files(&mut self) {
        self.cancel_pointer();
        self.files_focus = true;
        self.hovered = false;
    }
    pub(super) fn cancel_pointer(&mut self) {
        self.resizing = false;
        self.over_panel = false;
    }

    pub(super) fn reset_focus(&mut self) {
        self.cancel_pointer();
        self.files_focus = false;
        self.hovered = false;
    }
}

impl RemoteBrowser {
    pub(super) fn divider(&self) -> Option<u16> {
        let size = self.size?;
        // The draggable header is the first transfer row. Keep at least one file visible.
        if self.transfers.editing() {
            let y = size.rows.saturating_sub(self.prompt_height());
            return (y >= 3).then_some(y);
        }
        if !self.transfers.panel_open() || size.cols < 12 || size.rows < 9 {
            return None;
        }
        Some(size.rows - self.split_rows(size))
    }

    pub(super) fn split_rows(&self, size: ClientSurfaceSize) -> u16 {
        self.split
            .rows
            .unwrap_or((size.rows / 3).max(if size.cols < 30 { 8 } else { 7 }))
            .clamp(6, size.rows.saturating_sub(3).max(6))
    }

    pub(super) fn panel_size(&self) -> Option<ClientSurfaceSize> {
        let mut size = self.size?;
        if let Some(y) = self.divider() {
            size.rows -= y;
        }
        Some(size)
    }

    pub(super) fn draggable_divider(&self) -> Option<u16> {
        self.divider().filter(|_| {
            !self.menu_open() && !self.transfers.reviewing() && !self.transfers.editing()
        })
    }

    pub(super) fn draw_split(&self, buffer: &mut Buffer, y: u16, palette: &Palette, normal: Style) {
        let w = buffer.area.width;
        let h = buffer.area.height - y;
        if h == 0 {
            return;
        }
        let mut lower = Buffer::empty(Rect::new(0, 0, w, h));
        lower.set_style(lower.area, normal);
        self.draw_transfers(&mut lower, palette, normal);
        let start = usize::from(y) * usize::from(w);
        buffer.content[start..start + lower.content.len()].swap_with_slice(&mut lower.content);
    }

    pub(super) fn route_panel(&mut self, event: &mut Event) -> bool {
        if self.transfers.editing() {
            if let Event::Mouse {
                kind: ClientMouseKind::Moved,
                position:
                    ClientMousePosition::Cell { column, row }
                    | ClientMousePosition::Pixels { column, row, .. },
                ..
            } = event
            {
                self.button_hover(*column, *row);
            }
            return false;
        }
        let open = self.transfers.panel_open();
        let reviewing = self.transfers.reviewing();
        let popup = self.transfers.popup_open();
        let divider = self.divider();
        let Event::Mouse { kind, position, .. } = event else {
            // Terminal file drops arrive as paste with no coordinates. Prefer
            // a reported pointer over Transfers, otherwise use keyboard focus.
            let over = std::mem::take(&mut self.split.over_panel);
            let upload = matches!(event, Event::Paste(_))
                && (over
                    || !matches!(self.rows.get(self.selected), Some(Row::File(item)) if item.dir));
            return open
                && (upload
                    || popup
                    || reviewing
                    || divider.is_none()
                    || !self.split.files_focus
                    || matches!(event, Event::Key { code: Key::Esc, .. }));
        };
        let (ClientMousePosition::Cell { column, row }
        | ClientMousePosition::Pixels { column, row, .. }) = position;
        self.split.over_panel = *kind == ClientMouseKind::Moved
            && divider.is_some_and(|y| *row > y)
            && self.size.is_some_and(|s| *column < s.cols && *row < s.rows);
        if *kind == ClientMouseKind::Moved {
            let hover = self.draggable_divider() == Some(*row);
            self.hover_dirty |= self.split.hovered != hover;
            self.split.hovered = hover;
        }
        if let Some(y) = divider {
            if !popup && !reviewing {
                if matches!(kind, ClientMouseKind::Down(_)) {
                    self.split.resizing =
                        *row == y && *kind == ClientMouseKind::Down(ClientMouseButton::Left);
                }
                if matches!(kind, ClientMouseKind::Up(_)) {
                    self.split.resizing = false;
                }
                if matches!(kind, ClientMouseKind::Drag(ClientMouseButton::Left)) {
                    if !self.split.resizing {
                        return false;
                    }
                    if let Some(size) = self.size {
                        self.split.rows =
                            Some(size.rows.saturating_sub(*row).clamp(6, size.rows - 3));
                        self.dirty |= self.divider() != Some(y);
                    }
                    return false;
                }
                if matches!(kind, ClientMouseKind::Down(_)) {
                    self.split.files_focus = *row < y;
                }
                if *row <= y {
                    if *kind == ClientMouseKind::Moved {
                        self.button_hover(u16::MAX, u16::MAX);
                    }
                    return false;
                }
            }
            *row = row.checked_sub(y).unwrap_or(u16::MAX);
        }
        if *kind == ClientMouseKind::Moved {
            self.button_hover(*column, *row);
            if open || self.actions.open() || self.transfers.editing() {
                self.toolbar_hover(u16::MAX, u16::MAX);
            }
        }
        open
    }
}
