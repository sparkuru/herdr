//! Client-local geometry and focus for the independent Ports sidebar.
use super::*;

impl ClientShellState {
    pub(super) fn layout_ports(&self, layout: &mut ClientShellLayout) {
        if !self.ports.open || !layout.mobile_header.is_empty() || layout.pane_surface.is_empty() {
            return;
        }
        let available = layout.pane_surface.width;
        let maximum = available.saturating_sub(MIN_DOCK_MAIN_WIDTH + PORTS_DIVIDER_WIDTH);
        if maximum < MIN_PORTS_WIDTH || layout.content.height < 2 {
            return;
        }
        let width = self
            .ports_width
            .clamp(MIN_PORTS_WIDTH, MAX_PORTS_WIDTH)
            .min(maximum);
        let x = layout.pane_surface.x;
        layout.ports = Rect::new(x, layout.content.y, width, layout.content.height);
        layout.ports_divider = Rect::new(
            layout.ports.right(),
            layout.content.y,
            PORTS_DIVIDER_WIDTH,
            layout.content.height,
        );
        let reserved = width + PORTS_DIVIDER_WIDTH;
        layout.pane_surface.x += reserved;
        layout.pane_surface.width -= reserved;
        if !layout.tab_bar.is_empty() {
            layout.tab_bar.x += reserved;
            layout.tab_bar.width -= reserved;
        }
    }

    // Compact mode is explicitly requested. It covers the current content
    // without resizing the terminal or changing the saved sidebar width.
    pub(super) fn layout_compact_ports(&self, layout: &mut ClientShellLayout) {
        if !self.ports.open
            || (!self.ports_allow_compact && !self.ports.form_active())
            || !layout.ports.is_empty()
        {
            return;
        }
        let area = if !layout.pane_surface.is_empty() {
            layout.pane_surface
        } else if !layout.notes.is_empty() {
            layout.notes
        } else {
            layout.content
        };
        if area.is_empty() {
            return;
        }
        layout.ports = Rect::new(
            area.x,
            area.y,
            self.ports_width.min(area.width),
            area.height,
        );
        layout.ports_overlay = true;
    }

    pub(super) fn ports_overlay_visible(&self, layout: ClientShellLayout) -> bool {
        layout.ports_overlay
            && !layout.ports.is_empty()
            && !(self.overlay.is_some()
                || self.popup_pending
                || self.popup_terminal_id.is_some()
                || self.notes.visible && self.note_modal_active()
                || !layout.mobile_header.is_empty() && self.mode == ClientShellMode::Navigate)
    }

    pub(super) fn compact_ports_visible(&self) -> bool {
        self.ports.open
            && self.ports_allow_compact
            && self
                .dock_layout_size
                .or(self.last_composed_size)
                .is_some_and(|(cols, rows)| self.ports_overlay_visible(self.layout(cols, rows)))
    }

    pub(super) fn ports_sidebar_present(&self) -> bool {
        self.ports.open
            && self
                .dock_layout_size
                .or(self.last_composed_size)
                .is_some_and(|(cols, rows)| !self.layout(cols, rows).ports.is_empty())
    }

    pub(super) fn ports_sidebar_input_focused(&self) -> bool {
        if !self.ports.focused
            || self.overlay.is_some()
            || self.popup_pending
            || self.popup_terminal_id.is_some()
        {
            return false;
        }
        self.dock_layout_size
            .or(self.last_composed_size)
            .is_some_and(|(cols, rows)| {
                let layout = self.layout(cols, rows);
                !layout.ports.is_empty()
                    && (!layout.ports_overlay || self.ports_overlay_visible(layout))
            })
    }

    pub(super) fn focus_ports_sidebar(&mut self, outcome: &mut ClientShellInput) {
        if self.notes.visible && self.note_modal_active() {
            return;
        }
        if self.dock_is_focused() {
            self.set_dock_focused(false, outcome);
        }
        self.dock_focus_when_ready = false;
        self.notes.focused = false;
        self.ports.focused = self.ports_sidebar_present();
        outcome.repaint = true;
    }

    pub(super) fn toggle_ports_sidebar(&mut self, outcome: &mut ClientShellInput) {
        let size = self.dock_layout_size.or(self.last_composed_size);
        let previous = size.map(|(cols, rows)| self.layout(cols, rows));
        let shown = previous.is_some_and(|layout| !layout.ports.is_empty());
        if !self.ports.open || !shown {
            self.ports.open = true;
            self.ports_allow_compact = false;
            self.ports_allow_compact =
                size.is_none_or(|(cols, rows)| self.layout(cols, rows).ports.is_empty());
            if self.mode == ClientShellMode::Navigate
                && size
                    .is_some_and(|(cols, rows)| !self.layout(cols, rows).mobile_header.is_empty())
            {
                self.mode = self.copy_or_terminal_mode();
                self.navigate_workspace_id = None;
            }
            self.focus_ports_sidebar(outcome);
        } else {
            self.ports.open = false;
            self.ports_allow_compact = false;
            self.ports.focused = false;
        }
        self.hits.ports_sidebar = ports::Hits::default();
        self.hits.ports_divider = Rect::default();
        let next = size.map(|(cols, rows)| self.layout(cols, rows));
        if previous.is_some_and(|layout| layout.ports_overlay)
            || next.is_some_and(|layout| layout.ports_overlay)
        {
            self.dock_transition_pending = true;
        }
        let geometry_changed = previous
            .is_none_or(|old| next.is_some_and(|layout| old.pane_surface != layout.pane_surface));
        if geometry_changed {
            self.dock_transition_pending = true;
            self.invalidate_pane_surface();
            outcome.resize = true;
        }
        outcome.repaint = true;
    }

    pub(super) fn set_ports_width_from_column(
        &mut self,
        column: u16,
        grab_offset: u16,
        outcome: &mut ClientShellInput,
    ) {
        let Some((cols, rows)) = self.dock_layout_size.or(self.last_composed_size) else {
            return;
        };
        let layout = self.layout(cols, rows);
        if layout.ports.is_empty() {
            return;
        }
        let maximum = layout
            .ports
            .width
            .saturating_add(layout.pane_surface.width)
            .saturating_add(layout.notes.width)
            .saturating_add(layout.notes_divider.width)
            .saturating_sub(MIN_DOCK_MAIN_WIDTH);
        let width = column
            .saturating_sub(grab_offset)
            .saturating_sub(layout.ports.x)
            .clamp(MIN_PORTS_WIDTH, MAX_PORTS_WIDTH)
            .min(maximum.max(MIN_PORTS_WIDTH));
        if self.ports_width != width {
            self.ports_width = width;
            self.dock_transition_pending = true;
            self.invalidate_pane_surface();
            outcome.repaint = true;
            outcome.resize = true;
        }
    }
}

pub(super) fn render_sidebar(
    buffer: &mut Buffer,
    layout: ClientShellLayout,
    ports: &ports::Ports,
    hits: &mut ShellHitMap,
    config: &ClientShellConfig,
    pointer: Option<(HoverControl, (u16, u16))>,
    drag: Option<&ClientChromeDrag>,
) {
    if layout.ports.is_empty() {
        return;
    }
    if layout.ports_overlay {
        ratatui::widgets::Widget::render(ratatui::widgets::Clear, layout.ports, buffer);
    }
    hits.ports_sidebar = ports::render_sidebar(buffer, layout.ports, ports, &config.palette);
    if layout.ports_overlay && layout.ports.width < 5 {
        render::put_text(
            buffer,
            layout.ports.x,
            layout.ports.y,
            layout.ports.width,
            "Ports",
            Style::default()
                .fg(config.palette.text)
                .bg(config.palette.sidebar_bg),
        );
    }
    if config.mouse_capture {
        hits.ports_divider = layout.ports_divider;
    }
    let active = pointer.is_some_and(|(control, point)| {
        control == HoverControl::Divider(hits.ports_divider) && contains(hits.ports_divider, point)
    }) || matches!(drag, Some(ClientChromeDrag::PortsWidth { .. }));
    render::paint_vertical_divider(
        buffer,
        layout.ports_divider,
        &config.palette,
        config.space_color_host,
        active,
    );
}
