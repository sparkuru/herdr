use super::*;
use render::{display_width, put_right_text, put_text, ShellRenderState};

struct HiddenRow<'a> {
    endpoint: &'a ClientShellEndpoint,
    id: &'a str,
    label: &'a str,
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
        for w in &s.workspaces {
            if sets[SPACES].contains(&w.workspace_id) {
                spaces.insert(w.workspace_id.as_str(), rows[SPACES].len());
                rows[SPACES].push(HiddenRow {
                    endpoint,
                    id: &w.workspace_id,
                    label: &w.label,
                    working: w.agent_status == AgentStatus::Working,
                    ask: w.agent_status == AgentStatus::Blocked,
                });
            }
        }
        for a in &s.agents {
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
                    label: a
                        .display_agent
                        .as_deref()
                        .or(a.name.as_deref())
                        .or(a.agent.as_deref())
                        .unwrap_or(&a.pane_id),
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
    let marker = if folded { "▸" } else { "▾" };
    let prefix = format!("{marker} {count}");
    let width = display_width(&prefix).min(row.width);
    put_text(
        buffer,
        row.x,
        row.y,
        width,
        &prefix,
        Style::default().fg(palette.text),
    );
    let start = ((row.width.saturating_sub(display_width(title))) / 2)
        .max(width + 1)
        .min(row.width);
    let width = display_width(title).min(row.width - start);
    render::section_title(
        buffer,
        Rect::new(row.x + start, row.y, width, 1),
        title,
        palette,
    );
}

fn divider(buffer: &mut Buffer, area: &mut Rect, palette: &Palette) -> Rect {
    let row = take(area, 1);
    if !row.is_empty() {
        put_text(
            buffer,
            row.x,
            row.y,
            row.width,
            &"━".repeat(row.width.into()),
            Style::default().fg(palette.overlay1),
        );
    }
    row
}

fn draw_hidden(
    buffer: &mut Buffer,
    area: &mut Rect,
    index: usize,
    rows: &[HiddenRow<'_>],
    sections: &Sections,
    hits: &mut Hits,
    palette: &Palette,
) {
    let open = sections.prefs.expanded_hidden[index];
    if area.height < 2 && rows.is_empty() {
        return;
    }
    let header = take(area, 1);
    if header.is_empty() {
        return;
    }
    hits.hidden[index] = header;
    let arrow = if open { "▾" } else { "▸" };
    let working = rows.iter().any(|r| r.working);
    let ask = rows.iter().any(|r| r.ask);
    let text = format!(
        " {arrow} Hidden {}{}{}",
        rows.len(),
        if working { " ●" } else { "" },
        if ask { " ?" } else { "" }
    );
    let ink = if ask {
        palette.red
    } else if working {
        palette.yellow
    } else {
        palette.overlay1
    };
    put_text(
        buffer,
        header.x,
        header.y,
        header.width,
        &text,
        Style::default().fg(ink),
    );
    if !open || rows.is_empty() {
        return;
    }
    let n = area
        .height
        .div_ceil(2)
        .min(rows.len().min(u16::MAX as usize) as u16);
    let list = take(area, n);
    hits.lists[index] = list;
    hits.max_scroll[index] = rows.len().saturating_sub(n as usize);
    let skip = sections.scroll[index].min(hits.max_scroll[index]);
    for (offset, r) in rows.iter().skip(skip).take(n as usize).enumerate() {
        let rect = Rect::new(list.x, list.y + offset as u16, list.width, 1);
        let icon = if r.ask {
            "?"
        } else if r.working {
            "●"
        } else {
            "·"
        };
        let label = format!(" {icon} {} · {}", r.label, r.endpoint.label);
        let color = if r.ask {
            palette.red
        } else if r.working {
            palette.yellow
        } else {
            palette.text
        };
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width,
            &label,
            Style::default().fg(color),
        );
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
    let spaces_count = ws_total.saturating_sub(hidden[SPACES].len());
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
            spaces_count,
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
            rest.height -= 1;
            Rect::new(rest.x, rest.bottom(), rest.width, 1)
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
                    sections,
                    hits,
                    palette,
                );
                bodies[index] = rest;
            }
        }
        return (bodies[SPACES], bodies[AGENTS], footer);
    }
    let lower = capable && !folded[BACKGROUND];
    let separators = h >= 11 || !lower;
    let bottom_min = if lower { 2 + u16::from(separators) } else { 1 };
    let agent_min = if folded[AGENTS] { 1 } else { 3 };
    let top_min = if folded[SPACES] { 2 } else { 4 };
    let top_line = separators && !folded[SPACES] && !folded[AGENTS];
    let desired = if let Some(ratio) = prefs.background_split.filter(|r| r.is_finite()) {
        (h as f32 * ratio.clamp(0.1, 0.9)).round() as u16
    } else if sections.pool.is_empty() {
        h.saturating_sub(bottom_min)
    } else {
        h.saturating_sub((h / 4).max(bottom_min))
    };
    let bottom_start = if lower && folded[AGENTS] && folded[SPACES] {
        top_min + agent_min + u16::from(top_line)
    } else if lower {
        desired
            .max(top_min + agent_min + u16::from(top_line))
            .min(h.saturating_sub(bottom_min))
    } else {
        h.saturating_sub(1)
    }
    .min(h.saturating_sub(1));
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
    if top_line {
        let line = divider(buffer, &mut agents, palette);
        hits.sidebar_section_divider = line;
    }
    let hits = &mut hits.sections;
    if lower && separators && (!folded[SPACES] || !folded[AGENTS]) {
        hits.background_divider = divider(buffer, &mut rest, palette);
    }
    let title = if state.endpoints.len() > 1 {
        "machines"
    } else {
        "spaces"
    };
    hits.headings[SPACES] = take(&mut spaces, 1);
    heading(
        buffer,
        hits.headings[SPACES],
        title,
        folded[SPACES],
        spaces_count,
        palette,
    );
    let footer = if spaces.height > 1 || folded[SPACES] {
        let footer = Rect::new(
            spaces.x,
            spaces.bottom().saturating_sub(1),
            spaces.width,
            spaces.height.min(1),
        );
        spaces.height -= footer.height;
        footer
    } else {
        Rect::default()
    };
    hits.headings[AGENTS] = take(&mut agents, 1);
    for (index, body) in [(SPACES, &mut spaces), (AGENTS, &mut agents)] {
        if folded[index] {
            body.height = 0;
        } else {
            draw_hidden(buffer, body, index, &hidden[index], sections, hits, palette);
        }
    }
    hits.headings[BACKGROUND] = take(&mut rest, 1);
    let mut header = hits.headings[BACKGROUND];
    if rest.is_empty() {
        header.width = header.width.saturating_sub(1);
    }
    if capable && header.width >= 17 {
        header.width -= 2;
        hits.refresh = Rect::new(header.right(), header.y, 2, header.height);
        if !header.is_empty() {
            put_text(
                buffer,
                header.right(),
                header.y,
                2,
                " ↻",
                Style::default().fg(palette.accent),
            );
        }
    }
    if capable {
        heading(
            buffer,
            header,
            "Background",
            folded[BACKGROUND],
            sections.pool.len(),
            palette,
        );
    } else if !header.is_empty() {
        render::section_title(buffer, header, "Background –", palette);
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
        put_right_text(
            buffer,
            hits.agent_sort_toggle,
            row.y,
            "⇅ ",
            Style::default().fg(config.palette.overlay1),
        );
    }
}
