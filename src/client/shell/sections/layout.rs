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
    folded: bool,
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
    if index == BACKGROUND {
        put_text(
            buffer,
            x,
            row.y,
            width,
            title,
            Style::default().fg(palette.overlay1),
        );
    } else {
        render::section_title(buffer, row, title, palette);
    }
    if folded && (index != BACKGROUND || count > 0) {
        if x > row.x {
            put_text(
                buffer,
                row.x,
                row.y,
                1,
                "▸",
                Style::default().fg(palette.overlay1),
            );
        }
        draw_total(buffer, hits, index, palette);
    }
}

fn draw_total(buffer: &mut Buffer, hits: &Hits, index: usize, palette: &Palette) {
    let row = hits.headings[index];
    let title = hits.title_bounds[index];
    let count = hits.totals[index];
    if index == BACKGROUND && (count == 0 || hits.refresh.is_empty()) {
        return;
    }
    let text = format!("({count})");
    let width = display_width(&text);
    // Keep the sort switch on the right and the disclosure on the left.
    let x = if index == AGENTS {
        row.x + 2
    } else {
        title.right().saturating_add(1)
    };
    let end = match index {
        AGENTS => title.x.saturating_sub(1),
        BACKGROUND => hits.refresh.x,
        _ => row.right(),
    };
    if x.saturating_add(width) <= end {
        put_text(
            buffer,
            x,
            row.y,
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
    let limit = if hits.compact {
        (area.height / 2).max(1)
    } else {
        area.height.div_ceil(2)
    };
    // In a two-line body the expanded list must still expose a restore target.
    let limit = if open && area.height >= 2 {
        limit.max(2)
    } else {
        limit
    };
    let budget = if open { limit - 1 } else { 0 };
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
    let mut list = bottom(area, 1 + height);
    let header = take(&mut list, 1);
    hits.hidden[index] = header;
    if index == AGENTS && list.is_empty() && area.height >= 2 {
        area.height -= 1;
    }
    let arrow = if open { " " } else { "▸" };
    let working = rows.iter().any(|r| r.working);
    let ask = rows.iter().any(|r| r.ask);
    let text = format!(
        " {arrow} hidden ({}){}{} ",
        rows.len(),
        if working { " ●" } else { "" },
        if ask { " ?" } else { "" }
    );
    let ink = if ask {
        palette.red
    } else if working {
        palette.yellow
    } else {
        palette.accent
    };
    put_text(
        buffer,
        header.x,
        header.y,
        header.width,
        &"─".repeat(header.width.into()),
        Style::default().fg(palette.overlay0),
    );
    let offset = if header.width >= display_width(&text) + 2 {
        2
    } else {
        0
    };
    if open && header.width > offset + 1 {
        hits.hidden_arrow[index] = Rect::new(header.x + offset + 1, header.y, 1, 1);
    }
    put_text(
        buffer,
        header.x + offset,
        header.y,
        header.width - offset,
        &text,
        Style::default().fg(ink).add_modifier(Modifier::BOLD),
    );
    if ask && header.width < display_width(&text).saturating_sub(1) {
        put_text(
            buffer,
            header.right() - 1,
            header.y,
            1,
            "?",
            Style::default().fg(palette.red),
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

fn compact_title(
    buffer: &mut Buffer,
    row: Rect,
    section: usize,
    count: usize,
    state: &Sections,
    palette: &Palette,
) {
    if row.is_empty() {
        return;
    }
    let label = ["s", "a", "b"][section];
    let open = if section == BACKGROUND {
        state.background_open()
    } else {
        !state.prefs.folded[section]
    };
    let selected = state.compact == section && open;
    let style = if selected {
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.overlay1)
    };
    let title = ["spaces", "agents", "background"][section];
    let label = if row.width >= display_width(title) {
        title
    } else {
        label
    };
    let mut text = label.to_owned();
    if !selected && label == title && (section != BACKGROUND || count > 0) {
        let total = format!(" ({count})");
        if display_width(label) + display_width(&total) <= row.width {
            text.push_str(&total);
        }
    }
    let x = row.x + row.width.saturating_sub(display_width(&text)) / 2;
    put_text(buffer, x, row.y, row.right() - x, &text, style);
}

fn draw_background_heading(
    buffer: &mut Buffer,
    header: Rect,
    sections: &Sections,
    hits: &mut Hits,
    capable: bool,
    open: bool,
    palette: &Palette,
) {
    hits.headings[BACKGROUND] = header;
    if capable && header.width >= 12 {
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
        heading(buffer, hits, BACKGROUND, "background", true, count, palette);
        return;
    }

    let wide = header.width >= 18;
    let text = if wide { " background " } else { "background" };
    let x = header.x + if wide { 2 } else { header.width.min(1) };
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
    let mut folded = prefs.folded;
    folded[BACKGROUND] = !sections.background_open();
    let h = area.height;
    let mut rest = Rect::new(area.x, area.y, area.width.saturating_sub(1), h);
    let ws_total: usize = state
        .endpoints
        .iter()
        .filter_map(|e| e.snapshot.as_ref())
        .map(|s| s.workspaces.len())
        .sum();
    if h < 9 {
        let hits = &mut hits.sections;
        hits.compact = true;
        let bar = take(&mut rest, 1);
        // Reserve separators before deciding which labels and totals fit.
        let available = bar.width.saturating_sub(2);
        let column = match available {
            22.. => (available - 4) / 3,
            13.. => 6,
            _ => available / 3,
        };
        for (i, rect) in hits.headings.iter_mut().enumerate() {
            let x = bar.x + ((column + 1) * i as u16).min(bar.width);
            let width = if i == BACKGROUND {
                bar.right() - x
            } else {
                column
            };
            *rect = Rect::new(x, bar.y, width, bar.height);
        }
        compact_title(
            buffer,
            hits.headings[SPACES],
            SPACES,
            ws_total,
            sections,
            palette,
        );
        compact_title(
            buffer,
            hits.headings[BACKGROUND],
            BACKGROUND,
            sections.pool.len(),
            sections,
            palette,
        );
        let mut bodies = [Rect::default(); 2];
        let footer = if rest.height >= 2 {
            bottom(&mut rest, 1)
        } else {
            rest.height = 0;
            Rect::default()
        };
        let index = sections.compact;
        if !folded[index] {
            if index == BACKGROUND {
                if let Some(active) = active.filter(|_| capable) {
                    hits.lists[index] = rest;
                    sections.draw_pool(buffer, rest, active, hits, palette);
                } else if !rest.is_empty() {
                    put_text(
                        buffer,
                        rest.x,
                        rest.y,
                        rest.width,
                        " Unavailable",
                        Style::default().fg(palette.overlay1),
                    );
                }
            } else {
                draw_hidden(
                    buffer,
                    &mut rest,
                    index,
                    &hidden[index],
                    state,
                    hits,
                    config,
                );
                bodies[index] = rest;
            }
        }
        return (bodies[SPACES], bodies[AGENTS], footer);
    }
    let lower = capable && !folded[BACKGROUND];
    let separators = h >= 11 || !lower;
    let bottom_min = if lower { 2 } else { 1 };
    let agent_min = if folded[AGENTS] { 1 } else { 3 };
    let top_min = if folded[SPACES] { 2 } else { 4 };
    let top_line = separators && !folded[SPACES] && !folded[AGENTS];
    let minimum = top_min + agent_min + u16::from(top_line);
    let desired = if let Some(ratio) = prefs.background_split.filter(|r| r.is_finite()) {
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
    let bottom_start = if lower {
        desired.max(minimum).min(h.saturating_sub(bottom_min))
    } else {
        h - 1
    };
    let available = bottom_start.saturating_sub(agent_min + u16::from(top_line));
    let (normal, _) = crate::ui::expanded_sidebar_sections(area, state.sidebar_section_split);
    let split = if folded[SPACES] {
        top_min
    } else if folded[AGENTS] {
        available
    } else {
        normal.height
    };
    let split = split
        .max(top_min)
        .min(available)
        .max(1)
        .min(h.saturating_sub(2));
    let mut spaces = take(&mut rest, split);
    let mut agents = take(&mut rest, bottom_start.saturating_sub(split));
    // Above an empty pool the header has no divider. Keep a line of breathing
    // room for the drop label even when the agent list is full.
    if !lower && agents.height >= 11 {
        agents.height -= 1;
    }
    if top_line {
        let line = divider(buffer, &mut agents, palette);
        hits.sidebar_section_divider = line;
    }
    let hits = &mut hits.sections;
    let footer = bottom(&mut spaces, 1);
    for (index, body) in [(SPACES, &mut spaces), (AGENTS, &mut agents)] {
        hits.headings[index] = take(body, 1);
        if folded[index] {
            body.height = 0;
        } else {
            if body.height >= 3 {
                take(body, 1);
            }
            draw_hidden(buffer, body, index, &hidden[index], state, hits, config);
        }
    }
    heading(
        buffer,
        hits,
        SPACES,
        "spaces",
        folded[SPACES],
        ws_total,
        palette,
    );
    let header = take(&mut rest, 1);
    draw_background_heading(buffer, header, sections, hits, capable, lower, palette);
    if !capable || sections.pool_failed {
        buffer.set_style(header, Style::default().add_modifier(Modifier::DIM));
        if sections.pool_failed && header.width >= 20 {
            put_text(
                buffer,
                header.x + 1,
                header.y,
                1,
                "!",
                Style::default().fg(palette.red),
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
    sections: &Sections,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) {
    let row = hits.sections.headings[AGENTS];
    if hits.sections.compact {
        compact_title(buffer, row, AGENTS, count, sections, &config.palette);
        return;
    }
    heading(
        buffer,
        &mut hits.sections,
        AGENTS,
        label.unwrap_or("agents"),
        sections.prefs.folded[AGENTS],
        count,
        &config.palette,
    );
    if label.is_none() && config.mouse_capture && row.width >= 12 && !row.is_empty() {
        let width = (row.right() - hits.sections.title_bounds[AGENTS].right()).min(8);
        hits.agent_sort_toggle = Rect::new(row.right() - width, row.y, width, row.height);
    }
}

impl ClientShellState {
    pub(in crate::client::shell) fn draw_section_hover(&self, buffer: &mut Buffer, rect: Rect) {
        let hits = &self.hits.sections;
        if let Some(index) = hits.headings.iter().position(|r| *r == rect) {
            self.draw_heading_hover(buffer, index);
            return;
        }
        let palette = &self.config.palette;
        if let Some(index) = hits.hidden.iter().position(|r| *r == rect) {
            let arrow = hits.hidden_arrow[index];
            if !arrow.is_empty() {
                put_text(
                    buffer,
                    arrow.x,
                    arrow.y,
                    1,
                    "▾",
                    Style::default().fg(palette.accent),
                );
            }
        }
        buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
    }

    pub(in crate::client::shell) fn draw_heading_hover(&self, buffer: &mut Buffer, index: usize) {
        let hits = &self.hits.sections;
        let row = hits.headings[index];
        let palette = &self.config.palette;
        if row.is_empty() {
            return;
        }
        buffer.set_style(row, Style::default().fg(palette.accent));
        if hits.compact {
            return;
        }
        let style = Style::default().fg(palette.accent);
        if index != BACKGROUND
            && !self.sections.prefs.folded[index]
            && hits.title_bounds[index].x > row.x
        {
            put_text(buffer, row.x, row.y, 1, "▾", style);
        }
        draw_total(buffer, hits, index, palette);
        if index == BACKGROUND && !hits.refresh.is_empty() {
            put_text(
                buffer,
                hits.refresh.x,
                row.y,
                hits.refresh.width,
                if hits.refresh.width == 1 {
                    "↻"
                } else {
                    " ↻"
                },
                style.remove_modifier(Modifier::DIM),
            );
        }
    }
}
