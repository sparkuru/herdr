use super::*;

pub(super) const MIN_WIDTH: u16 = 4;
pub(super) const MAX_WIDTH: u16 = 7;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SearchActivity {
    Unavailable,
    Available,
    Selected,
}

/// Reserve one row per enabled control before expanding names in priority order.
fn buttons(area: Rect, search: SearchActivity) -> [(Rect, &'static str); 4] {
    let has_search = search != SearchActivity::Unavailable;
    let count = 3 + u16::from(has_search);
    let mut extra = area.height.saturating_sub(count);
    let mut labels = ["▦", "▤", if has_search { "⌕" } else { "" }, "..."];
    for (label, name) in labels.iter_mut().zip(["HERDR", "WORKSPACE", "SEARCH"]) {
        let cost = name.len() as u16 - 1;
        if label.is_empty() || extra < cost {
            break;
        }
        *label = name;
        extra -= cost;
    }
    let gap = u16::from(extra >= count - 1);
    let padding = u16::from(extra >= 3 * count - 1);
    let mut y = area.y;
    std::array::from_fn(|index| {
        let label = labels[index];
        if label.is_empty() {
            return (Rect::default(), label);
        }
        let rows = if index == 3 {
            1
        } else {
            label.chars().count() as u16
        };
        let height = rows + padding * 2;
        if index == 3 {
            y = area.bottom() - height;
        }
        let rect = Rect::new(area.x, y, area.width - 1, height);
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
}

pub(super) fn render_activity(
    buffer: &mut Buffer,
    layout: ClientShellLayout,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
    snapshot: Option<&ClientShellSnapshot>,
    search: SearchActivity,
    hover: Option<usize>,
) {
    if layout.content != buffer.area {
        render_frame(buffer, layout, Style::default().fg(config.palette.overlay0));
    }
    let area = layout.activity;
    if area.is_empty() {
        return;
    }
    hits.activity = area;
    let palette = &config.palette;
    render::render_sidebar_background(buffer, area, palette);
    let native = !layout.sidebar.is_empty();
    let dock = !layout.dock_surface.is_empty();
    let active = [
        native,
        dock && search != SearchActivity::Selected,
        dock && search == SearchActivity::Selected,
        snapshot.is_some_and(global_menu::global_menu_attention),
    ];
    for (index, (rect, label)) in buttons(area, search).into_iter().enumerate() {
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
            Style::default().fg(palette.overlay1)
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
    pub(crate) fn set_search_available(&mut self, available: bool, outcome: &mut ClientShellInput) {
        if available == (self.search_activity != SearchActivity::Unavailable) {
            return;
        }
        self.search_activity = if available {
            SearchActivity::Available
        } else {
            SearchActivity::Unavailable
        };
        outcome.repaint = true;
    }

    pub(crate) fn dock_search_selected(&self) -> bool {
        self.search_activity == SearchActivity::Selected
    }

    pub(crate) fn toggle_dock_activity(&mut self, search: bool, outcome: &mut ClientShellInput) {
        if search == self.dock_search_selected() {
            self.set_dock_visible(!self.dock_visible, outcome);
        } else if self.search_activity != SearchActivity::Unavailable {
            self.search_activity = if search {
                SearchActivity::Selected
            } else {
                SearchActivity::Available
            };
            // Release input to the previous instance before the host closes it.
            self.set_dock_instance(None, outcome);
            self.set_dock_notice(None);
            self.set_dock_visible(true, outcome);
            self.dock_focus_when_ready = true;
            outcome.repaint = true;
        }
    }

    pub(super) fn activity_at(&self, point: (u16, u16)) -> Option<usize> {
        let area = self.hits.activity;
        if !contains(area, point) {
            return None;
        }
        buttons(area, self.search_activity)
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
            1 | 2 => self.toggle_dock_activity(button == 2, outcome),
            3 => {
                self.toggle_global_menu();
                outcome.repaint = true;
            }
            _ => {}
        }
        true
    }
}
