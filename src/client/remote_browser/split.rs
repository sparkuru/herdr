//! The file tree and Transfers share one native surface. Mouse events arrive in
//! surface cells, while the history view uses coordinates local to its panel.
use super::*;

#[derive(Default)]
pub(super) struct Split {
    rows: Option<u16>,
    pub(super) hovered: bool,
    files_focus: bool,
}

impl Split {
    pub(super) fn reset_focus(&mut self) {
        self.files_focus = false;
        self.hovered = false;
    }
}

impl RemoteBrowser {
    pub(super) fn divider(&self) -> Option<u16> {
        let size = self.size?;
        // The draggable header is the first transfer row. Keep at least one file visible.
        if !self.transfers.panel_open() || size.cols < 12 {
            return None;
        }
        let available = size.rows.saturating_sub(self.prompt_height());
        let min = if self.transfers.editing() { 3 } else { 6 };
        if available < min + 3 {
            return None;
        }
        let rows = self
            .split
            .rows
            .unwrap_or((size.rows / 3).max(if size.cols < 30 { 8 } else { 7 }))
            .clamp(6, size.rows.saturating_sub(3).max(6));
        Some(available - rows.min(available - 3).max(min))
    }

    pub(super) fn panel_size(&self) -> Option<ClientSurfaceSize> {
        let mut size = self.size?;
        size.rows = size.rows.saturating_sub(self.prompt_height());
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
        let h = buffer.area.height - y - self.prompt_height();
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
            return open
                && (popup
                    || reviewing
                    || divider.is_none()
                    || !self.split.files_focus
                    || matches!(event, Event::Key { code: Key::Esc, .. }));
        };
        let (ClientMousePosition::Cell { column, row }
        | ClientMousePosition::Pixels { column, row, .. }) = position;
        if *kind == ClientMouseKind::Moved {
            let hover = self.draggable_divider() == Some(*row);
            self.hover_dirty |= self.split.hovered != hover;
            self.split.hovered = hover;
        }
        if let Some(y) = divider {
            if !popup && !reviewing {
                if matches!(kind, ClientMouseKind::Drag(ClientMouseButton::Left)) {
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
