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
    row: Rect,
    title: &str,
    folded: bool,
    count: usize,
    palette: &Palette,
) {
    if row.is_empty() {
        return;
    }
    let suffix = format!(" ({count})");
    let title_width = display_width(title);
    let suffix_width = display_width(&suffix);
    let start = row.x
        + row
            .width
            .saturating_sub(title_width.saturating_add(suffix_width))
            / 2;
    let x = start.max(row.x + u16::from(folded));
    let width = title_width.min(row.right().saturating_sub(x).saturating_sub(suffix_width));
    render::section_title(buffer, Rect::new(x, row.y, width, 1), title, palette);
    put_text(
        buffer,
        x + width,
        row.y,
        row.right().saturating_sub(x + width),
        &suffix,
        Style::default()
            .fg(palette.overlay0)
            .add_modifier(Modifier::DIM),
    );
    if folded {
        put_text(
            buffer,
            row.x,
            row.y,
            1,
            "▸",
            Style::default().fg(palette.overlay1),
        );
    }
}

fn heading_row(area: &mut Rect, minimum_body: u16) -> Rect {
    let padded = area.height >= minimum_body + 3;
    take(area, u16::from(padded));
    let title = take(area, 1);
    take(area, u16::from(padded));
    title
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
            Style::default().fg(palette.overlay0),
        );
    }
    row
}

impl HiddenRow<'_> {
    fn draw(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        section: usize,
        config: &ClientShellConfig,
        multi: bool,
    ) {
        let Some(snapshot) = self.endpoint.snapshot.as_deref() else {
            return;
        };
        let endpoint = &self.endpoint.endpoint_id;
        let palette = &config.palette;
        let machine = multi.then_some(self.endpoint.label.as_str());
        if section == SPACES {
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
                sidebar::workspace_rows(workspace, status, false, &config.spaces),
                sidebar::WorkspaceRowState {
                    focused: false,
                    selected: false,
                    navigating: false,
                    dragged: false,
                    automatic_background: background,
                },
                palette,
            );
        } else if let Some(mut row) = agent_sidebar::projected_agent_row(
            snapshot,
            &snapshot.agents[self.index],
            config,
            machine,
            endpoint,
            self.ask,
        ) {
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
    let height = if limit >= 3 { 2 } else { 1 };
    let n = if open {
        ((limit - 1) / height).min(rows.len().min(u16::MAX as usize) as u16)
    } else {
        0
    };
    let mut list = bottom(area, 1 + n * height);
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
    hits.max_scroll[index] = rows.len().saturating_sub(n as usize);
    let skip = sections.scroll[index].min(hits.max_scroll[index]);
    for r in rows.iter().skip(skip).take(n as usize) {
        let rect = take(&mut list, height);
        r.draw(buffer, rect, index, config, state.endpoints.len() > 1);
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
    let label = ["S", "A", "B"][section];
    let selected = state.compact == section && !state.prefs.folded[section];
    let style = if selected {
        Style::default()
            .fg(palette.text)
            .bg(palette.active_row_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.overlay1)
    };
    buffer.set_style(row, style);
    put_text(
        buffer,
        row.x,
        row.y,
        row.width,
        &format!(" {label} {count}"),
        style,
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
    let folded = prefs.folded;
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
        for (i, rect) in hits.headings.iter_mut().enumerate() {
            let x = bar.x + bar.width / 3 * i as u16;
            let width = if i == BACKGROUND {
                bar.right() - x
            } else {
                bar.width / 3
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
        let mut footer = if rest.height >= 2 {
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
                if index == SPACES {
                    rest.height += footer.height;
                }
                draw_hidden(
                    buffer,
                    &mut rest,
                    index,
                    &hidden[index],
                    state,
                    hits,
                    config,
                );
                if index == SPACES {
                    footer = bottom(&mut rest, 1);
                }
                bodies[index] = rest;
            }
        }
        return (bodies[SPACES], bodies[AGENTS], footer);
    }
    let lower = capable && !folded[BACKGROUND] && !sections.pool.is_empty();
    let separators = h >= 11 || !lower;
    let bottom_min = if lower { 2 + u16::from(separators) } else { 1 };
    let agent_min = if folded[AGENTS] { 1 } else { 3 };
    let top_min = if folded[SPACES] { 2 } else { 4 };
    let top_line = separators && !folded[SPACES] && !folded[AGENTS];
    let minimum = top_min + agent_min + u16::from(top_line);
    let desired = if let Some(ratio) = prefs.background_split.filter(|r| r.is_finite()) {
        (h as f32 * ratio.clamp(0.1, 0.9)).round() as u16
    } else {
        let rows = sections.pool.len().min(usize::from(h)) as u16;
        let padding = if h >= 20 { 2 } else { 0 };
        let height = rows.saturating_mul(2).saturating_add(2 + padding);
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
    if lower && separators {
        hits.background_divider = divider(buffer, &mut rest, palette);
    }
    for (index, body) in [(SPACES, &mut spaces), (AGENTS, &mut agents)] {
        let footer = u16::from(index == SPACES);
        let minimum_body = footer + if index == SPACES || h < 22 { 7 } else { 4 };
        hits.headings[index] = if folded[index] {
            take(body, 1)
        } else {
            heading_row(body, minimum_body)
        };
        if folded[index] {
            body.height = footer.min(body.height);
        } else {
            draw_hidden(buffer, body, index, &hidden[index], state, hits, config);
        }
    }
    heading(
        buffer,
        hits.headings[SPACES],
        "spaces",
        folded[SPACES],
        ws_total,
        palette,
    );
    let footer = bottom(&mut spaces, 1);
    let header = heading_row(&mut rest, 2);
    hits.headings[BACKGROUND] = header;
    if capable && header.width >= 12 {
        hits.refresh = Rect::new(header.right() - 3, header.y, 2, header.height);
    }
    heading(
        buffer,
        header,
        "background",
        folded[BACKGROUND],
        sections.pool.len(),
        palette,
    );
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
        row,
        label.unwrap_or("agents"),
        sections.prefs.folded[AGENTS],
        count,
        &config.palette,
    );
    if label.is_none() && config.mouse_capture && row.width >= 12 && !row.is_empty() {
        let width = (row.width.saturating_sub(6) / 2).min(8);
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
        buffer.set_style(row, Style::default().bg(palette.active_row_bg));
        if hits.compact || row.is_empty() {
            return;
        }
        let style = Style::default().fg(palette.accent);
        if !self.sections.prefs.folded[index] && buffer[(row.x, row.y)].symbol() == " " {
            put_text(buffer, row.x, row.y, 1, "▾", style);
        }
        if index == BACKGROUND && !hits.refresh.is_empty() {
            if row.width < 21 {
                for x in row.x + 1..hits.refresh.x {
                    buffer[(x, row.y)]
                        .set_char(' ')
                        .set_style(Style::default().remove_modifier(Modifier::DIM));
                }
                heading(
                    buffer,
                    Rect::new(row.x + 1, row.y, row.width - 4, 1),
                    if row.width >= 18 { "background" } else { "bg" },
                    false,
                    self.sections.pool.len(),
                    palette,
                );
            }
            put_text(
                buffer,
                hits.refresh.x,
                row.y,
                2,
                " ↻",
                style.remove_modifier(Modifier::DIM),
            );
        }
    }
}
