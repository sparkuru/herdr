use super::*;
use render::{display_width, put_text};

impl ShellHitMap {
    // Use the already painted layout. A drag must not change scroll offsets,
    // the position of a workspace or the identity of the row under the mouse.
    pub(in crate::client::shell) fn hide_zone(&self, section: usize) -> Rect {
        let hits = &self.sections;
        let header = hits.hidden[section];
        // With no room for a gap, the temporary pool cue occupies the last
        // drawer row. Move the hide cue to the title so releases stay distinct.
        if section == AGENTS
            && !hits.background_anchor.is_empty()
            && hits.drawers[section].bottom() > hits.background_anchor.y
        {
            return layout::inset(hits.headings[section]);
        }
        let list = hits.lists[section];
        if !list.is_empty() {
            return hits.drawers[section];
        }
        if section == SPACES {
            let body = self.workspace_body;
            let end = if !header.is_empty() {
                header.bottom()
            } else {
                body.bottom()
            };
            // Keep machine rows and the append slot immediately below the last
            // workspace available, even with a scrolled multi-machine list.
            let occupied = self
                .workspaces
                .last()
                .map_or(body.y, |w| w.rect.bottom())
                .max(self.machines.last().map_or(body.y, |m| m.rect.bottom()));
            let first = occupied
                .saturating_add(2)
                .min(body.bottom())
                .max(self.new_workspace.bottom());
            if end <= first {
                // A full list has no spare space above the fixed add button.
                return if header.is_empty() {
                    layout::inset(hits.headings[SPACES])
                } else {
                    header
                };
            }
            let height = end.saturating_sub(first).min(7);
            return layout::inset(Rect::new(body.x, end - height, body.width, height));
        }
        let body = self.agent_body;
        let pool = self.background_zone();
        let start = self.last_agent_bottom();
        let pool_start = if pool.is_empty() {
            body.bottom()
        } else {
            pool.y
        };
        let end = if header.is_empty() {
            let gap = u16::from(pool_start.saturating_sub(start) >= 5);
            body.bottom().min(pool_start.saturating_sub(gap))
        } else {
            header.bottom()
        };
        let height = end.saturating_sub(start).min(7);
        if height >= 2 || !header.is_empty() {
            return layout::inset(Rect::new(body.x, end - height, body.width, height));
        }
        let mut title = hits.headings[AGENTS];
        if title.width == body.width {
            title.height = body.y.saturating_sub(title.y).clamp(1, 2);
        }
        layout::inset(title)
    }

    fn last_agent_bottom(&self) -> u16 {
        self.agents
            .last()
            .map(|r| r.0.bottom())
            .or_else(|| self.endpoint_agents.last().map(|r| r.0.bottom()))
            .unwrap_or(self.agent_body.y)
    }

    pub(in crate::client::shell) fn background_zone(&self) -> Rect {
        let mut zone = self.sections.drawers[BACKGROUND];
        if zone.is_empty() {
            zone = layout::inset(self.sections.background_anchor);
        }
        if zone.is_empty() {
            return zone;
        }
        let end = zone.bottom();
        let occupied = self
            .last_agent_bottom()
            .max(self.sections.drawers[AGENTS].bottom());
        // Split unused rows between the two targets, leaving a neutral gap.
        let spare = end.saturating_sub(occupied);
        let height = (spare / 2).clamp(2, 7).min(spare);
        zone.y = zone.y.min(end - height);
        zone.height = end - zone.y;
        zone
    }
}

impl ClientShellState {
    pub(in crate::client::shell) fn draw_sidebar_drag(&self, buffer: &mut Buffer) {
        if let Some(pane) = &self.sections.pane_press {
            if pane.dragged
                && pane.bounds == self.hits.sidebar_divider
                && self.overlay.is_none()
                && self.outer_focused != Some(false)
                && self.advertises_pool_method("agent.pool.v1")
                && self.advertises_pool_method("agent.background.v1")
            {
                let zone = self.hits.background_zone();
                draw_zone(
                    buffer,
                    zone,
                    "Release to background",
                    &pane.pane_id,
                    self.movement_highlight() == Some(zone),
                    &self.config.palette,
                );
            }
            return;
        }
        let Some(press) = &self.sections.press else {
            return;
        };
        let item = &press.item;
        if !press.dragged
            || item.hidden
            || item.section == BACKGROUND
            || press.bounds != self.hits.sidebar_divider
            || self.overlay.is_some()
            || self.outer_focused == Some(false)
            || !self.sidebar_item_current(item)
        {
            return;
        }
        let Some(snapshot) = self
            .endpoints
            .iter()
            .find(|e| e.endpoint_id == item.endpoint)
            .and_then(|e| e.snapshot.as_deref())
        else {
            return;
        };
        let name = if item.section == SPACES {
            snapshot
                .workspaces
                .iter()
                .find(|w| w.workspace_id == item.id)
                .map(|w| w.label.as_str())
        } else {
            snapshot
                .agents
                .iter()
                .find(|a| a.pane_id == item.id)
                .and_then(agent_sidebar::display_name)
        }
        .unwrap_or(&item.id);
        let zone = self.hits.hide_zone(item.section);
        let palette = &self.config.palette;
        draw_zone(
            buffer,
            zone,
            "Release to hide",
            name,
            press.over == Some(zone),
            palette,
        );
        if item.section == AGENTS {
            let zone = self.hits.background_zone();
            if !zone.is_empty() && self.sidebar_drop_target(item, (zone.x, zone.y)).is_some() {
                draw_zone(
                    buffer,
                    zone,
                    "Release to background",
                    name,
                    self.movement_highlight() == Some(zone),
                    palette,
                );
            }
        }
    }
}

fn draw_zone(
    buffer: &mut Buffer,
    area: Rect,
    hint: &str,
    name: &str,
    over: bool,
    palette: &Palette,
) {
    if area.is_empty() {
        return;
    }
    let normal = Style::default().fg(palette.overlay1).bg(palette.sidebar_bg);
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            buffer[(x, y)].reset();
            buffer[(x, y)].set_style(normal);
        }
    }
    let edge = if over {
        normal.fg(palette.accent).add_modifier(Modifier::BOLD)
    } else {
        normal.fg(palette.overlay0)
    };
    let mut body = layout::frame(buffer, area, edge);
    if area.height == 1 {
        body = Rect::new(area.x + 1, area.y, area.width.saturating_sub(2), 1);
    } else if area.width >= 3 {
        let title = if hint == "Release to hide" {
            " hidden "
        } else {
            " background "
        };
        let inset = area.width.saturating_sub(2 + display_width(title)).min(1);
        put_text(
            buffer,
            area.x + 1 + inset,
            area.y,
            area.width - 2 - inset,
            title,
            edge,
        );
    }
    if body.is_empty() {
        return;
    }
    let hint_style = if over {
        normal
            .bg(palette.accent)
            .fg(palette.accent_foreground())
            .add_modifier(Modifier::BOLD)
    } else {
        normal
    };
    let center = body.y + body.height.saturating_sub(2) / 2;
    let centered = |text: &str| body.x + body.width.saturating_sub(display_width(text)) / 2;
    let hint = if body.width >= display_width(hint) {
        hint
    } else {
        hint.trim_start_matches("Release to ")
    };
    put_text(buffer, centered(hint), center, body.width, hint, hint_style);
    if body.height > 1 {
        let label = format!("↓ {name}");
        put_text(
            buffer,
            centered(&label),
            center + 1,
            body.width,
            &label,
            normal,
        );
    }
}
