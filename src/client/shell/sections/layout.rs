use super::*;
use render::{display_width, put_text, ShellRenderState};

struct HiddenRow<'a> {
    endpoint: &'a ClientShellEndpoint,
    id: &'a str,
    index: usize,
    working: bool,
    ask: bool,
}

fn hidden_rows<'a>(
    endpoints: &'a [ClientShellEndpoint],
    prefs: &Preferences,
) -> [Vec<HiddenRow<'a>>; 2] {
    let mut rows: [Vec<HiddenRow<'_>>; 2] = [Vec::new(), Vec::new()];
    if prefs.hidden.is_empty() {
        return rows;
    }
    for endpoint in endpoints {
        let Some(s) = endpoint.snapshot.as_deref() else {
            continue;
        };
        let Some(sets) = prefs.hidden.get(key(&endpoint.endpoint_id)) else {
            continue;
        };
        let mut spaces = HashMap::new();
        for (index, w) in s.workspaces.iter().enumerate() {
            if sets[SPACES].contains(&w.workspace_id) {
                spaces.insert(w.workspace_id.as_str(), rows[SPACES].len());
                rows[SPACES].push(HiddenRow {
                    endpoint,
                    id: &w.workspace_id,
                    index,
                    working: w.agent_status == AgentStatus::Working,
                    ask: w.agent_status == AgentStatus::Blocked,
                });
            }
        }
        for (index, a) in s.agents.iter().enumerate() {
            let working = a.agent_status == AgentStatus::Working;
            let ask = a.agent_status == AgentStatus::Blocked
                || (working && endpoint.agent_presentation.has_pending_question(&a.pane_id));
            if let Some(index) = spaces.get(a.workspace_id.as_str()) {
                rows[SPACES][*index].working |= working;
                rows[SPACES][*index].ask |= ask;
            } else if sets[AGENTS].contains(&a.pane_id) {
                rows[AGENTS].push(HiddenRow {
                    endpoint,
                    id: &a.pane_id,
                    index,
                    working,
                    ask,
                });
            }
        }
    }
    rows
}

fn take(area: &mut Rect, n: u16) -> Rect {
    let n = area.height.min(n);
    let row = Rect::new(area.x, area.y, area.width, n);
    area.y = row.bottom();
    area.height -= n;
    row
}

fn heading(
    buffer: &mut Buffer,
    hits: &mut Hits,
    index: usize,
    title: &str,
    count: usize,
    palette: &Palette,
) {
    let row = hits.headings[index];
    if row.is_empty() {
        return;
    }
    hits.totals[index] = count;
    let width = display_width(title).min(row.width);
    let x = row.x + (row.width - width) / 2;
    hits.title_bounds[index] = Rect::new(x, row.y, width, 1);
    render::section_title(buffer, row, title, palette);
}

fn draw_total(buffer: &mut Buffer, title: Rect, count: usize, end: u16, palette: &Palette) {
    let text = format!("({count})");
    let width = display_width(&text);
    let x = title.right().saturating_add(1);
    if x.saturating_add(width) <= end {
        put_text(
            buffer,
            x,
            title.y,
            width,
            &text,
            Style::default().fg(palette.overlay1),
        );
    }
}

fn bottom(area: &mut Rect, n: u16) -> Rect {
    let count = n.min(area.height);
    area.height -= count;
    Rect::new(area.x, area.bottom(), area.width, count)
}

fn divider(buffer: &mut Buffer, area: &mut Rect, palette: &Palette) -> Rect {
    let row = take(area, 1);
    if !row.is_empty() {
        put_text(
            buffer,
            row.x,
            row.y,
            row.width,
            &"─".repeat(row.width.into()),
            Style::default().fg(palette.surface_dim),
        );
    }
    row
}

enum HiddenContent {
    Space(Vec<Vec<crate::ui::ResolvedToken>>),
    Agent(agent_sidebar::AgentRow),
}

impl HiddenRow<'_> {
    fn project(
        &self,
        section: usize,
        config: &ClientShellConfig,
        multi: bool,
    ) -> Option<HiddenContent> {
        let snapshot = self.endpoint.snapshot.as_deref()?;
        if section == SPACES {
            let workspace = &snapshot.workspaces[self.index];
            Some(HiddenContent::Space(sidebar::workspace_rows(
                workspace,
                workspace.agent_status,
                false,
                &config.spaces,
            )))
        } else {
            agent_sidebar::projected_agent_row(
                snapshot,
                &snapshot.agents[self.index],
                config,
                multi.then_some(self.endpoint.label.as_str()),
                &self.endpoint.endpoint_id,
                self.ask,
            )
            .map(HiddenContent::Agent)
        }
    }

    fn draw(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        projected: HiddenContent,
        config: &ClientShellConfig,
        multi: bool,
    ) {
        let Some(snapshot) = self.endpoint.snapshot.as_deref() else {
            return;
        };
        let endpoint = &self.endpoint.endpoint_id;
        let palette = &config.palette;
        let machine = multi.then_some(self.endpoint.label.as_str());
        if let HiddenContent::Space(rows) = projected {
            let workspace = &snapshot.workspaces[self.index];
            let status = workspace.agent_status;
            let background = config
                .auto_space_colors
                .then(|| {
                    space_colors::background_for_index(
                        config.space_accent(endpoint, self.id),
                        palette,
                        config.space_color_host,
                        false,
                    )
                })
                .flatten();
            let mut content = rect;
            if let Some(name) = machine {
                let width = display_width(name).min(rect.width / 3);
                content.width -= width;
                put_text(
                    buffer,
                    content.right(),
                    rect.y,
                    width,
                    name,
                    Style::default().fg(palette.overlay1),
                );
                if let Some(bg) = background {
                    buffer.set_style(rect, Style::default().bg(bg));
                }
            }
            sidebar::render_workspace_rows(
                buffer,
                content,
                status,
                config.status_indicators,
                &WorkspaceEntry {
                    index: self.index,
                    indented: false,
                    last_child: false,
                },
                rows,
                sidebar::WorkspaceRowState {
                    focused: false,
                    selected: false,
                    navigating: false,
                    dragged: false,
                    automatic_background: background,
                },
                palette,
            );
        } else if let HiddenContent::Agent(mut row) = projected {
            row.focused = false;
            agent_sidebar::render_agent_row(buffer, rect, &row, config);
        }
        let mut style = Style::default().add_modifier(Modifier::DIM);
        if self.endpoint.status != ClientEndpointStatus::Online {
            style = style.fg(palette.overlay0);
        }
        buffer.set_style(rect, style);
        if self.ask {
            let ask = Style::default()
                .fg(palette.red)
                .remove_modifier(Modifier::DIM);
            put_text(buffer, rect.x, rect.y, 1, "?", ask);
        }
    }
}

fn draw_hidden(
    buffer: &mut Buffer,
    area: &mut Rect,
    index: usize,
    rows: &[HiddenRow<'_>],
    state: &ShellRenderState<'_>,
    hits: &mut Hits,
    config: &ClientShellConfig,
) {
    if rows.is_empty() || area.is_empty() {
        return;
    }
    let palette = &config.palette;
    let sections = state.sections;
    let open = sections.prefs.expanded_hidden[index];
    // Preserve a restore row before spending scarce rows on the gap and frame.
    let minimum = if open { 4 } else { 3 };
    area.height -= u16::from(area.height >= minimum);
    let framed = open && area.height >= 3 && area.width >= 8;
    let budget = if open {
        (area.height / 2)
            .min(area.height - 1 - u16::from(framed))
            .min(12)
    } else {
        0
    };
    let multi = state.endpoints.len() > 1;
    // At most one viewport of projected rows. Near the end include enough
    // preceding entries to clamp a stale offset after a restore or resize.
    let offset = sections.scroll[index];
    let last_window = rows.len().saturating_sub(usize::from(budget));
    let start = offset.min(last_window);
    let window = rows
        .iter()
        .skip(start)
        .take(usize::from(budget))
        .filter_map(|r| Some((r, r.project(index, config, multi)?)))
        .collect::<Vec<_>>();
    let heights = window
        .iter()
        .map(|(_, content)| {
            let n = match content {
                HiddenContent::Space(rows) => rows.len(),
                HiddenContent::Agent(row) => row.rows.len(),
            };
            n.max(1).min(usize::from(budget)) as u16
        })
        .collect::<Vec<_>>();
    let metrics = scroll::list_scroll_metrics(&heights, &[], budget, offset - start);
    let skip = metrics.max_offset_from_bottom - metrics.offset_from_bottom;
    // A tall next entry may not fit. Keep the scroll viewport stationary
    // while still shrinking a list that fits in its entirety.
    let height = if metrics.viewport_rows < rows.len() {
        budget
    } else {
        heights.iter().sum()
    };
    let mut list = bottom(area, 1 + height + u16::from(framed));
    let rule = Style::default().fg(palette.overlay0);
    if framed {
        use ratatui::widgets::{Block, BorderType, Widget};
        let inset = list.width.saturating_sub(14).min(4) / 2;
        list.x += inset;
        list.width -= inset * 2;
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(rule)
            .render(list, buffer);
    } else {
        put_text(
            buffer,
            list.x,
            list.y,
            list.width,
            &"─".repeat(list.width.into()),
            rule,
        );
    }
    hits.drawers[index] = list;
    let header = take(&mut list, 1);
    hits.hidden[index] = header;
    if framed {
        list.x += 1;
        list.width -= 2;
        list.height -= 1;
    }
    let working = rows.iter().any(|r| r.working);
    let ask = rows.iter().any(|r| r.ask);
    let arrow = if open { "▾" } else { "▸" };
    let count = format!(" ({})", rows.len());
    let signals = match (working, ask) {
        (true, true) => " ● ?",
        (true, false) => " ●",
        (false, true) => " ?",
        _ => "",
    };
    let length = 8 + display_width(&count) + display_width(signals);
    let edge = u16::from(framed);
    let inset = header.width.saturating_sub(length + edge).min(3).max(edge);
    let mut x = header.x + inset;
    let end = header.right() - edge;
    if inset > edge {
        put_text(buffer, x - 1, header.y, 1, " ", rule);
    }
    for (part, color) in [
        (arrow, palette.overlay1),
        (" hidden", palette.overlay1),
        (count.as_str(), palette.overlay0),
        (signals, if ask { palette.red } else { palette.yellow }),
        (" ", palette.overlay0),
    ] {
        let width = display_width(part).min(end.saturating_sub(x));
        put_text(buffer, x, header.y, width, part, Style::default().fg(color));
        x += width;
    }
    if (ask || working) && length > header.width - edge * 2 {
        put_text(
            buffer,
            end - 1,
            header.y,
            1,
            if ask { "?" } else { "●" },
            Style::default().fg(if ask { palette.red } else { palette.yellow }),
        );
    }
    if list.is_empty() {
        return;
    }
    hits.lists[index] = list;
    // Beyond this point the final window supplies the exact scroll limit.
    hits.max_scroll[index] = if start < last_window {
        last_window
    } else {
        start + metrics.max_offset_from_bottom
    };
    for ((r, content), height) in window
        .into_iter()
        .zip(heights)
        .skip(skip)
        .take(metrics.viewport_rows)
    {
        let rect = take(&mut list, height);
        r.draw(buffer, rect, content, config, multi);
        if let Some(item) = Item::new(r.endpoint, index, r.id, true) {
            hits.rows.push((rect, item));
        }
    }
}

fn draw_background_heading(
    buffer: &mut Buffer,
    header: Rect,
    sections: &Sections,
    hits: &mut Hits,
    open: bool,
    palette: &Palette,
) {
    hits.headings[BACKGROUND] = header;
    if header.width >= 3 {
        // The sidebar toggle can own the bottom-right cell when folded.
        hits.refresh = if !open && header.width < 14 {
            Rect::new(header.x, header.y, 1, 1)
        } else {
            let end = header.right() - u16::from(!open);
            let width = if !open && header.width >= 16 { 2 } else { 1 };
            Rect::new(end - width, header.y, width, 1)
        };
    }
    let count = sections.pool.len();
    if !open {
        let left = header.x + u16::from(hits.refresh.x == header.x && !hits.refresh.is_empty());
        let end = if hits.refresh.x > header.x {
            hits.refresh.x
        } else {
            header.right().saturating_sub(1)
        };
        let available = end.saturating_sub(left);
        let mut label = if sections.pool_failed {
            "Refresh failed".to_owned()
        } else {
            format!("▸ background ({count})")
        };
        if sections.pool_failed && display_width(&label) > available {
            label = "Retry".to_owned();
        } else if display_width(&label) > available {
            label = format!("background ({count})");
            if display_width(&label) > available {
                label = format!("bg ({count})");
            }
        }
        let width = display_width(&label).min(available);
        let x = left + (available - width) / 2;
        put_text(
            buffer,
            x,
            header.y,
            width,
            &label,
            Style::default().fg(palette.overlay1),
        );
        return;
    }

    // Leave at least one trailing resize cell between the title and refresh.
    let populated =
        (count > 0 && !sections.pool_failed).then(|| format!(" ▾ background ({count}) "));
    let (inset, text) = match populated.as_deref() {
        Some(label) if display_width(label) + 4 <= header.width => (2, label),
        _ if header.width >= 18 => (2, " background "),
        _ if header.width >= 12 => (1, "background"),
        _ if header.width == 11 => (0, "background"),
        _ => (0, "bg"),
    };
    let x = header.x + inset;
    let end = header.right() - hits.refresh.width;
    let width = display_width(text).min(end.saturating_sub(x));
    let title = Rect::new(x, header.y, width, 1);
    hits.title_bounds[BACKGROUND] = title;
    hits.totals[BACKGROUND] = count;
    hits.background_dividers = [
        Rect::new(header.x, header.y, x - header.x, 1),
        Rect::new(title.right(), header.y, end - title.right(), 1),
    ];
    let rule = Style::default().fg(palette.overlay0);
    for line in hits.background_dividers {
        put_text(
            buffer,
            line.x,
            line.y,
            line.width,
            &"─".repeat(line.width.into()),
            rule,
        );
    }
    if !hits.refresh.is_empty() {
        put_text(buffer, hits.refresh.x, header.y, 1, "↻", rule);
    }
    put_text(
        buffer,
        x,
        header.y,
        width,
        text,
        Style::default()
            .fg(palette.accent)
            .add_modifier(Modifier::BOLD),
    );
}

// The lower split is a position in the original sidebar, so dragging one
// divider never moves the other until a minimum height is reached.
pub(in crate::client::shell) fn draw(
    buffer: &mut Buffer,
    area: Rect,
    state: &ShellRenderState<'_>,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) -> (Rect, Rect, Rect) {
    let palette = &config.palette;
    let sections = state.sections;
    let prefs = &sections.prefs;
    let hidden = hidden_rows(state.endpoints, prefs);
    let active = state
        .endpoints
        .iter()
        .find(|e| &e.endpoint_id == state.active_endpoint_id);
    let capable = active.is_some_and(|e| {
        e.status == ClientEndpointStatus::Online
            && e.methods
                .as_ref()
                .is_some_and(|m| m.contains("agent.pool.v1"))
    });
    hits.sections.pool_capable = capable;
    let lower = capable && sections.background_open();
    let visible = capable && (lower || sections.pool_failed || !sections.pool.is_empty());
    let h = area.height;
    let mut rest = Rect::new(area.x, area.y, area.width.saturating_sub(1), h);
    let ws_total: usize = state
        .endpoints
        .iter()
        .filter_map(|e| e.snapshot.as_ref())
        .map(|s| s.workspaces.len())
        .sum();
    // Short windows share a title row. Neither list needs a selection or fold state.
    let bottom_min = if lower && h >= 6 {
        2
    } else {
        u16::from(visible && h >= 4)
    };
    let compact = h < 9 || h - bottom_min < 8;
    // Reserve a drawer header and one restore row in each list where possible.
    let minimum = if compact { 6 } else { 8 };
    let desired = if !lower {
        h - bottom_min
    } else if let Some(ratio) = prefs.background_split.filter(|r| r.is_finite()) {
        (h as f32 * ratio.clamp(0.1, 0.9)).round() as u16
    } else {
        let rows = sections.pool.len().min(usize::from(h)) as u16;
        let height = if rows == 0 {
            6
        } else {
            rows.saturating_mul(2).saturating_add(1)
        };
        h.saturating_sub(height.min((h / 3).max(bottom_min)))
    };
    let bottom_start = desired.max(minimum).min(h - bottom_min);
    let mut upper = take(&mut rest, bottom_start);
    let (normal, _) = crate::ui::expanded_sidebar_sections(area, state.sidebar_section_split);
    let (mut spaces, mut agents) = if compact {
        let bar = take(&mut upper, 1);
        let width = if capable && (8..=11).contains(&bar.width) {
            // The abbreviated agent title needs six cells including both controls.
            bar.width - 7
        } else if bar.width >= 18 {
            ((bar.width - 1) / 2).min(bar.width - 12)
        } else {
            bar.width.saturating_sub(1) / 2
        };
        let x = (bar.x + width).saturating_add(1).min(bar.right());
        hits.sections.headings[SPACES] = Rect::new(bar.x, bar.y, width, bar.height);
        hits.sections.headings[AGENTS] = Rect::new(x, bar.y, bar.right() - x, bar.height);
        // Give Spaces the extra footer row when both lists still fit.
        let split = if upper.height < 2 {
            // A lone row cannot show both lists. Keep a pending focus reveal
            // until there is a real workspace viewport.
            0
        } else if upper.height >= 6 {
            upper.height - 2
        } else {
            upper.height.div_ceil(2)
        };
        (take(&mut upper, split), upper)
    } else {
        let split = normal.height.max(4).min(bottom_start.saturating_sub(4));
        let spaces = take(&mut upper, split);
        hits.sidebar_section_divider = divider(buffer, &mut upper, palette);
        (spaces, upper)
    };
    let hits = &mut hits.sections;
    let footer = if spaces.height >= 2 {
        bottom(&mut spaces, 1)
    } else {
        Rect::default()
    };
    if capable && !visible && !agents.is_empty() {
        hits.background_anchor = Rect::new(agents.x, agents.bottom() - 1, agents.width, 1);
    }
    for (index, body) in [(SPACES, &mut spaces), (AGENTS, &mut agents)] {
        if !compact {
            hits.headings[index] = take(body, 1);
            if body.height >= 3 {
                let gap = take(body, 1);
                if index == AGENTS {
                    hits.agent_hint = gap;
                }
            }
        }
        draw_hidden(buffer, body, index, &hidden[index], state, hits, config);
    }
    let spaces_title = if hits.headings[SPACES].width < 6 {
        "s"
    } else {
        "spaces"
    };
    heading(buffer, hits, SPACES, spaces_title, ws_total, palette);
    if rest.is_empty() {
        return (spaces, agents, footer);
    }
    let header = take(&mut rest, 1);
    draw_background_heading(buffer, header, sections, hits, lower, palette);
    if sections.pool_failed {
        buffer.set_style(header, Style::default().add_modifier(Modifier::DIM));
        if !hits.refresh.is_empty() {
            put_text(
                buffer,
                hits.refresh.right() - 1,
                header.y,
                1,
                "↻",
                Style::default()
                    .fg(palette.red)
                    .remove_modifier(Modifier::DIM),
            );
        }
    }
    if lower {
        hits.lists[BACKGROUND] = rest;
        if let Some(active) = active {
            sections.draw_pool(buffer, rest, active, hits, palette);
        }
    }
    (spaces, agents, footer)
}

pub(in crate::client::shell) fn agent_title(
    buffer: &mut Buffer,
    label: Option<&str>,
    count: usize,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) {
    let row = hits.sections.headings[AGENTS];
    let title = label.unwrap_or(if row.width < 11 && hits.sections.pool_capable {
        "a"
    } else {
        "agents"
    });
    heading(
        buffer,
        &mut hits.sections,
        AGENTS,
        title,
        count,
        &config.palette,
    );
    if config.mouse_capture && !row.is_empty() {
        let spare = row
            .right()
            .saturating_sub(hits.sections.title_bounds[AGENTS].right());
        if label.is_none() && spare >= 1 {
            hits.agent_sort_toggle = Rect::new(row.right() - 1, row.y, 1, 1);
        }
        if hits.sections.pool_capable && spare >= 3 {
            hits.sections.background_toggle = Rect::new(row.right() - 3, row.y, 1, 1);
        }
    }
}

impl ClientShellState {
    pub(in crate::client::shell) fn draw_section_hover(&self, buffer: &mut Buffer, rect: Rect) {
        let hits = &self.hits.sections;
        let palette = &self.config.palette;
        let style = Style::default().fg(palette.accent);
        let Some(index) = hits.headings.iter().position(|r| *r == rect) else {
            if hits.hidden.contains(&rect) {
                buffer.set_style(rect, style.add_modifier(Modifier::BOLD));
            } else {
                buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
            }
            return;
        };
        buffer.set_style(rect, style);
        if index == BACKGROUND {
            if !hits.refresh.is_empty() {
                put_text(
                    buffer,
                    hits.refresh.x,
                    rect.y,
                    hits.refresh.width,
                    if hits.refresh.width == 1 {
                        "↻"
                    } else {
                        " ↻"
                    },
                    style.remove_modifier(Modifier::DIM),
                );
            }
            return;
        }

        let title = hits.title_bounds[index];
        let mut end = rect.right();
        if index == AGENTS {
            for (button, glyph) in [
                (hits.background_toggle, "⇩"),
                (self.hits.agent_sort_toggle, "⇅"),
            ] {
                if button.is_empty() {
                    continue;
                }
                end = end.min(button.x.saturating_sub(1));
                put_text(buffer, button.x, rect.y, 1, glyph, style);
                if self
                    .control_pointer
                    .is_some_and(|(_, point)| contains(button, point))
                {
                    let (hint, short) = if button == hits.background_toggle {
                        (if rect.width < 18 { "bg" } else { "background" }, "bg")
                    } else {
                        match self.config.agent_panel_sort {
                            crate::config::AgentPanelSortConfig::Spaces => ("grouped", "grp"),
                            crate::config::AgentPanelSortConfig::Priority => ("priority", "pri"),
                        }
                    };
                    let room = title.x.saturating_sub(rect.x + 1);
                    let width = display_width(hint);
                    if width <= room {
                        put_text(buffer, rect.x, rect.y, room, hint, style);
                    } else if width <= hits.agent_hint.width {
                        let gap = hits.agent_hint;
                        put_text(buffer, gap.right() - width, gap.y, width, hint, style);
                    } else {
                        put_text(buffer, rect.x, rect.y, room, short, style);
                    }
                    buffer.set_style(button, style.bg(palette.active_row_bg));
                }
            }
        }
        draw_total(buffer, title, hits.totals[index], end, palette);
    }
}
