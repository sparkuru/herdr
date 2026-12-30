use super::*;

pub(super) const MIN_WIDTH: u16 = 4;
pub(super) const MAX_WIDTH: u16 = 7;

/// Reserve one row per enabled control before expanding names in priority order.
fn buttons(area: Rect) -> [(Rect, &'static str); 4] {
    let count = 4;
    let mut extra = area.height.saturating_sub(count);
    let mut labels = ["▦", "▤", "↔", "..."];
    for (label, name) in labels.iter_mut().zip(["HERDR", "WORKSPACE", "PORTS"]) {
        let cost = name.len() as u16 - 1;
        if extra < cost {
            break;
        }
        *label = name;
        extra -= cost;
    }
    let gap = u16::from(area.height >= count && extra >= count - 1);
    let padding = u16::from(area.height >= count && extra >= 3 * count - 1);
    let mut y = area.y;
    std::array::from_fn(|index| {
        let label = labels[index];
        let rows = if index == 3 {
            1
        } else {
            label.chars().count() as u16
        };
        let height = rows + padding * 2;
        if index == 3 {
            y = area.bottom().saturating_sub(height);
        } else if y.saturating_add(height) > area.bottom().saturating_sub(1) {
            return (Rect::default(), label);
        }
        let rect = Rect::new(
            area.x,
            y,
            area.width.saturating_sub(1),
            height.min(area.height),
        );
        y = y.saturating_add(height + gap);
        (rect, label)
    })
}

// A full-screen Block also styles every interior cell. Only touch the
// perimeter on shell repaints and leave the pane patch path unchanged.
fn render_frame(buffer: &mut Buffer, layout: ClientShellLayout, style: Style) {
    let right = layout.content.right();
    let bottom = layout.content.bottom();
    for x in 1..right {
        buffer[(x, 0)].set_char('─').set_style(style);
        buffer[(x, bottom)].set_char('─').set_style(style);
    }
    for y in 1..bottom {
        buffer[(0, y)].set_char('│').set_style(style);
        buffer[(right, y)].set_char('│').set_style(style);
    }
    for (x, top, base) in [(0, '╭', '╰'), (right, '╮', '╯')] {
        buffer[(x, 0)].set_char(top).set_style(style);
        buffer[(x, bottom)].set_char(base).set_style(style);
    }
    for section in [layout.activity, layout.sidebar, layout.dock_divider] {
        if !section.is_empty() {
            let x = section.right() - 1;
            buffer[(x, 0)].set_char('┬').set_style(style);
            buffer[(x, bottom)].set_char('┴').set_style(style);
        }
    }
    if !layout.ports_divider.is_empty() {
        let x = layout.ports_divider.x + layout.ports_divider.width / 2;
        buffer[(x, 0)].set_char('┬').set_style(style);
        buffer[(x, bottom)].set_char('┴').set_style(style);
    }
}

pub(super) fn render_activity(
    buffer: &mut Buffer,
    layout: ClientShellLayout,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
    snapshot: Option<&ClientShellSnapshot>,
    hover: Option<usize>,
    ports_open: bool,
) {
    let palette = &config.palette;
    let chrome_bg =
        super::space_colors::resolved_sidebar_bg_color(palette, config.space_color_host);
    let frame_fg = super::space_colors::protect_foreground(palette.overlay0, chrome_bg, 3.0);
    let inactive_fg = super::space_colors::protect_foreground(palette.overlay1, chrome_bg, 3.0);
    if layout.content != buffer.area {
        render_frame(buffer, layout, Style::default().fg(frame_fg));
    }
    let area = layout.activity;
    if area.is_empty() {
        return;
    }
    hits.activity = area;
    render::render_sidebar_background(buffer, area, palette);
    let native = !layout.sidebar.is_empty();
    let dock = !layout.dock_surface.is_empty();
    let active = [
        native,
        dock,
        ports_open,
        snapshot.is_some_and(global_menu::global_menu_attention),
    ];
    for (index, (rect, label)) in buttons(area).into_iter().enumerate() {
        if rect.is_empty() {
            continue;
        }
        let rect = if index == 3 {
            hits.global_launcher = rect;
            Rect::new(
                rect.x + rect.width.saturating_sub(3) / 2,
                rect.y + rect.height / 2,
                rect.width.min(3),
                1,
            )
        } else {
            rect
        };
        let style = if active[index] {
            let style = Style::default()
                .bg(palette.accent)
                .fg(palette.accent_foreground())
                .add_modifier(Modifier::BOLD);
            buffer.set_style(rect, style);
            style
        } else if hover == Some(index) {
            let style = Style::default().bg(palette.active_row_bg).fg(palette.text);
            buffer.set_style(rect, style);
            style
        } else {
            Style::default().bg(palette.sidebar_bg).fg(inactive_fg)
        };
        let style = if hover == Some(index) && active[index] {
            style.add_modifier(Modifier::UNDERLINED)
        } else {
            style
        };
        let x = rect.x + rect.width / 2;
        if index == 3 {
            // U+2630 occupies one or two cells depending on the terminal.
            render::put_text(buffer, rect.x, rect.y, rect.width, label, style);
        } else if label.is_ascii() {
            let top = rect.y + (rect.height - label.len() as u16) / 2;
            for (offset, letter) in label.chars().enumerate() {
                buffer[(x, top + offset as u16)]
                    .set_char(letter)
                    .set_style(style);
            }
        } else {
            render::put_text(buffer, x, rect.y + rect.height / 2, 2, label, style);
        }
    }
}

impl ClientShellState {
    pub(super) fn activity_at(&self, point: (u16, u16)) -> Option<usize> {
        let area = self.hits.activity;
        if !contains(area, point) {
            return None;
        }
        buttons(area)
            .iter()
            .position(|(rect, _)| contains(*rect, point))
    }

    pub(super) fn handle_activity_click(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let area = self.hits.activity;
        if !self.config.mouse_capture || !contains(area, point) {
            return false;
        }
        if point.0 == area.right() - 1 {
            self.chrome_drag = Some(ClientChromeDrag::ActivityWidth);
            return true;
        }
        let Some(button) = self.activity_at(point) else {
            return true;
        };
        if button < 3 && self.mode != ClientShellMode::Terminal {
            self.exit_copy_mode(false, outcome);
            self.navigate_workspace_id = None;
            self.mode = ClientShellMode::Terminal;
            outcome.repaint = true;
        }
        match button {
            0 => {
                self.record_binding(
                    crate::input::KeybindMatch::Action(crate::input::KeybindAction::ToggleSidebar),
                    outcome,
                );
                if self.sidebar_collapsed {
                    // Keep the workspace visible without stealing the next console input.
                    self.dock_focus_when_ready = false;
                    self.set_dock_focused(false, outcome);
                }
            }
            1 => self.set_dock_visible(!self.dock_visible, outcome),
            2 => self.open_ports(outcome),
            3 => {
                self.toggle_global_menu();
                outcome.repaint = true;
            }
            _ => {}
        }
        true
    }
}
