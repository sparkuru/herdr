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
            return hits.headings[section];
        }
        let list = hits.lists[section];
        if !list.is_empty() {
            return hits.drawers[section];
        }
        if !header.is_empty() && header.width != hits.headings[section].width {
            return header;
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
            let first = occupied.saturating_add(2).min(body.bottom());
            if end <= first {
                // A full list has no spare space above the fixed add button.
                return hits.headings[SPACES];
            }
            let height = end.saturating_sub(first).min(7);
            return Rect::new(body.x, end - height, body.width, height);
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
            return Rect::new(body.x, end - height, body.width, height);
        }
        let mut title = hits.headings[AGENTS];
        if title.width == body.width {
            title.height = body.y.saturating_sub(title.y).clamp(1, 2);
        }
        title
    }

    fn last_agent_bottom(&self) -> u16 {
        self.agents
            .last()
            .map(|r| r.0.bottom())
            .or_else(|| self.endpoint_agents.last().map(|r| r.0.bottom()))
            .unwrap_or(self.agent_body.y)
    }

    pub(in crate::client::shell) fn background_zone(&self) -> Rect {
        let mut zone = self.sections.headings[BACKGROUND];
        if zone.is_empty() {
            zone = self.sections.background_anchor;
        }
        if zone.is_empty() {
            return zone;
        }
        let list = self.sections.lists[BACKGROUND];
        let end = if list.is_empty() {
            zone.bottom()
        } else {
            list.bottom()
        };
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
                && self.hits.sections.headings[BACKGROUND].is_empty()
                && pane.bounds == self.hits.sidebar_divider
                && self.overlay.is_none()
                && self.outer_focused != Some(false)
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
    let normal = Style::default().fg(palette.accent).bg(if over {
        palette.active_row_bg
    } else {
        palette.sidebar_bg
    });
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            buffer[(x, y)].reset();
            buffer[(x, y)].set_style(normal);
        }
    }
    let hint_style = if over {
        normal
            .bg(palette.accent)
            .fg(palette.accent_foreground())
            .add_modifier(Modifier::BOLD)
    } else {
        normal
    };
    if area.height >= 3 {
        let title = if hint == "Release to hide" {
            " hidden "
        } else {
            " background "
        };
        put_text(
            buffer,
            area.x,
            area.y,
            area.width,
            &"─".repeat(area.width.into()),
            normal.fg(if over {
                palette.accent
            } else {
                palette.overlay0
            }),
        );
        let inset = area.width.saturating_sub(display_width(title)).min(2);
        put_text(
            buffer,
            area.x + inset,
            area.y,
            area.width - inset,
            title,
            normal.add_modifier(Modifier::BOLD),
        );
    }
    let center = area.y + (area.height - 1) / 2;
    let centered = |text: &str| area.x + area.width.saturating_sub(display_width(text)) / 2;
    let hint = if area.width >= display_width(hint) {
        hint
    } else {
        hint.trim_start_matches("Release to ")
    };
    put_text(buffer, centered(hint), center, area.width, hint, hint_style);
    if area.height > 1 {
        let label = format!("↓ {name}");
        put_text(
            buffer,
            centered(&label),
            center + 1,
            area.width,
            &label,
            normal,
        );
    }
}
