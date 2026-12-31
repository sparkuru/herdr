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
    hits.title_labels[index] = match title {
        "spaces" => Cow::Borrowed("spaces"),
        "agents" => Cow::Borrowed("agents"),
        "s" => Cow::Borrowed("s"),
        "a" => Cow::Borrowed("a"),
        _ => Cow::Owned(title.to_owned()),
    };
    render::section_title(buffer, row, title, palette);
}

fn total_width(count: usize) -> u16 {
    count.checked_ilog10().unwrap_or(0) as u16 + 3
}

struct HoverHeading {
    title: Rect,
    total: Rect,
    sort: Rect,
}

fn hover_heading(row: Rect, title_width: u16, count: usize, sort_width: u16) -> HoverHeading {
    let total_width = total_width(count).min(row.width);
    let sort_gap = u16::from(sort_width > 0);
    let title_width = title_width.min(
        row.width
            .saturating_sub(total_width)
            .saturating_sub(sort_width + sort_gap)
            .saturating_sub(1),
    );
    let title_gap = u16::from(title_width > 0);
    let used = title_width + title_gap + total_width + sort_gap + sort_width;
    let x = row.x + row.width.saturating_sub(used) / 2;
    let title = Rect::new(x, row.y, title_width, 1);
    let total = Rect::new(title.right() + title_gap, row.y, total_width, 1);
    let sort = if sort_width > 0 {
        Rect::new(total.right() + sort_gap, row.y, sort_width, 1)
    } else {
        Rect::default()
    };
    HoverHeading { title, total, sort }
}

fn draw_total(buffer: &mut Buffer, title: Rect, count: usize, end: u16, palette: &Palette) -> bool {
    let text = format!("({count})");
    let width = display_width(&text);
    let x = title.right().saturating_add(1);
    if x.saturating_add(width) <= end {
        let bg = buffer.cell((x, title.y)).map(|cell| cell.bg);
        let fg = super::super::space_colors::protect_foreground(palette.overlay1, bg, 4.5);
        put_text(buffer, x, title.y, width, &text, Style::default().fg(fg));
        true
    } else {
        false
    }
}

fn draw_hover_heading(
    buffer: &mut Buffer,
    source: Rect,
    title: &str,
    layout: &HoverHeading,
    count: usize,
    style: Style,
    palette: &Palette,
) {
    for x in source.x..source.right() {
        if let Some(cell) = buffer.cell_mut((x, source.y)) {
            cell.set_symbol(" ");
        }
    }
    put_text(
        buffer,
        layout.title.x,
        layout.title.y,
        layout.title.width,
        title,
        style.add_modifier(Modifier::BOLD),
    );
    let bg = buffer
        .cell((layout.total.x, layout.total.y))
        .map(|cell| cell.bg);
    let fg = super::super::space_colors::protect_foreground(palette.overlay1, bg, 4.5);
    put_text(
        buffer,
        layout.total.x,
        layout.total.y,
        layout.total.width,
        &format!("({count})"),
        Style::default().fg(fg),
    );
}

fn bottom(area: &mut Rect, n: u16) -> Rect {
    let count = n.min(area.height);
    area.height -= count;
    Rect::new(area.x, area.bottom(), area.width, count)
}

fn divider(buffer: &mut Buffer, area: &mut Rect, palette: &Palette) -> Rect {
    let row = take(area, 1);
    if !row.is_empty() {
        let bg = buffer.cell((row.x, row.y)).map(|cell| cell.bg);
        let fg = super::super::space_colors::protect_foreground(palette.surface_dim, bg, 3.0);
        put_text(
            buffer,
            row.x,
            row.y,
            row.width,
            &"─".repeat(row.width.into()),
            Style::default().fg(fg),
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
                let chrome_bg = super::super::space_colors::resolved_sidebar_bg_color(
                    palette,
                    config.space_color_host,
                );
                let machine_fg = super::super::space_colors::protect_foreground(
                    palette.overlay1,
                    background.or(chrome_bg),
                    4.5,
                );
                put_text(
                    buffer,
                    content.right(),
                    rect.y,
                    width,
                    name,
                    Style::default().fg(machine_fg),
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
            let chrome_bg = super::super::space_colors::resolved_sidebar_bg_color(
                palette,
                config.space_color_host,
            );
            let ask_fg =
                super::super::space_colors::protect_foreground(palette.red, chrome_bg, 3.0);
            let ask = Style::default().fg(ask_fg).remove_modifier(Modifier::DIM);
            put_text(buffer, rect.x, rect.y, 1, "?", ask);
        }
    }
}

pub(super) fn inset(mut rect: Rect) -> Rect {
    if rect.width >= 5 {
        rect.x += 1;
        rect.width -= 2;
    }
    rect
}

// A one-row frame keeps both top corners. In two rows preserve a usable
// content row on short screens before spending a row on the bottom border.
pub(super) fn frame(buffer: &mut Buffer, rect: Rect, style: Style) -> Rect {
    if rect.is_empty() || rect.width < 3 {
        return Rect::default();
    }
    let rule = "─".repeat(usize::from(rect.width - 2));
    let edge = |buffer: &mut Buffer, y, left, right| {
        put_text(buffer, rect.x, y, 1, left, style);
        put_text(buffer, rect.x + 1, y, rect.width - 2, &rule, style);
        put_text(buffer, rect.right() - 1, y, 1, right, style);
    };
    edge(buffer, rect.y, "╭", "╮");
    let mut body = Rect::new(rect.x + 1, rect.y + 1, rect.width - 2, rect.height - 1);
    if rect.height >= 3 {
        body.height -= 1;
        edge(buffer, body.bottom(), "╰", "╯");
    }
    for y in body.y..body.bottom() {
        for x in [rect.x, rect.right() - 1] {
            put_text(buffer, x, y, 1, "│", style);
        }
    }
    body
}

fn drawer_title(
    buffer: &mut Buffer,
    rect: Rect,
    index: usize,
    label: &str,
    signals: &str,
    hits: &mut Hits,
    palette: &Palette,
    config: &ClientShellConfig,
) -> Rect {
    let chrome_bg =
        super::super::space_colors::resolved_sidebar_bg_color(palette, config.space_color_host);
    let rule_fg = super::super::space_colors::protect_foreground(palette.overlay0, chrome_bg, 3.0);
    let title_fg = super::super::space_colors::protect_foreground(palette.overlay1, chrome_bg, 4.5);
    let ask_fg = super::super::space_colors::protect_foreground(palette.red, chrome_bg, 3.0);
    let work_fg = super::super::space_colors::protect_foreground(palette.yellow, chrome_bg, 3.0);
    let rule = Style::default().fg(rule_fg);
    let body = frame(buffer, rect, rule);
    let header = Rect::new(rect.x, rect.y, rect.width, 1);
    hits.drawers[index] = rect;
    let pool = index == BACKGROUND;
    if pool {
        hits.headings[index] = header;
    } else {
        hits.hidden[index] = header;
    }
    if rect.width < 3 {
        return body;
    }
    let left = header.x + 1;
    let mut end = header.right() - 1;
    if pool && rect.width >= 5 {
        end -= 1;
        hits.refresh = Rect::new(end, rect.y, 1, 1);
        put_text(buffer, end, rect.y, 1, "↻", Style::default().fg(title_fg));
    }
    let length = display_width(label) + display_width(signals);
    let x = left + (end - left).saturating_sub(length).min(2);
    let mut cursor = x;
    if x > left {
        put_text(buffer, x - 1, rect.y, 1, " ", rule);
    }
    let (signal, signal_color) = if signals.contains('?') {
        ("?", ask_fg)
    } else {
        ("●", work_fg)
    };
    for (part, color) in [(label, title_fg), (signals, signal_color), (" ", rule_fg)] {
        let width = display_width(part).min(end - cursor);
        put_text(
            buffer,
            cursor,
            rect.y,
            width,
            part,
            Style::default().fg(color),
        );
        cursor += width;
    }
    if !signals.is_empty() && length > end - left {
        put_text(
            buffer,
            end - 1,
            rect.y,
            1,
            signal,
            Style::default().fg(signal_color),
        );
    }
    if pool && rect.height > 1 {
        hits.background_dividers = [
            Rect::new(left, rect.y, (x - left).saturating_sub(1), 1),
            Rect::new(cursor, rect.y, end - cursor, 1),
        ];
    }
    body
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
    let showing = open || sections.slides[index].is_some();
    // Keep one creation row above Hidden, even when the list fills its viewport.
    let reserved = u16::from(index == SPACES && area.height >= 2);
    let available = area.height - reserved;
    // The gap is stationary across toggles. Very short lists need a restore row.
    let gap = u16::from(available >= 4);
    area.height -= gap;
    let room = available - gap;
    let framed = showing && room >= 3;
    let budget = if showing {
        (room / 2).min(room - 1 - u16::from(framed)).min(12)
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
    let target = if open {
        1 + height + u16::from(framed)
    } else {
        1
    };
    let drawer = inset(bottom(
        area,
        sections.drawer_height(index, target).min(room),
    ));
    let working = rows.iter().any(|r| r.working);
    let ask = rows.iter().any(|r| r.ask);
    let arrow = if open { "▾" } else { "▸" };
    let count = rows.len();
    let signals = match (working, ask) {
        (true, true) => " ● ?",
        (true, false) => " ●",
        (false, true) => " ?",
        _ => "",
    };
    let mut list = drawer_title(
        buffer,
        drawer,
        index,
        &format!("{arrow} hidden ({count})"),
        signals,
        hits,
        palette,
        config,
    );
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
        if list.is_empty() {
            break;
        }
        let rect = take(&mut list, height);
        r.draw(buffer, rect, content, config, multi);
        if let Some(item) = Item::new(r.endpoint, index, r.id, true) {
            hits.rows.push((rect, item));
        }
    }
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
    let bottom_min = if lower && h >= 9 {
        3
    } else if lower && h >= 6 {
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
            rows.saturating_mul(2).saturating_add(2)
        };
        h.saturating_sub(height.min((h / 3).max(bottom_min)))
    };
    let target = h - desired.max(minimum).min(h - bottom_min);
    let height = if capable {
        sections
            .drawer_height(BACKGROUND, target)
            .min(h.saturating_sub(3))
    } else {
        0
    };
    let bottom_start = h - height;
    let compact = h < 9 || bottom_start < 8;
    let mut upper = take(&mut rest, bottom_start);
    let (normal, _) = crate::ui::expanded_sidebar_sections(area, state.sidebar_section_split);
    let (mut spaces, mut agents) = if compact {
        let bar = take(&mut upper, 1);
        let width = if capable && (8..=11).contains(&bar.width) {
            // Reserve six cells for the abbreviated title and sort label.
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
        } else if upper.height == 4 && !hidden[SPACES].is_empty() {
            // Keep +, the disclosure and one restore row together.
            3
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
    let reserve_add = spaces.height >= 2;
    if capable && rest.is_empty() && !agents.is_empty() {
        hits.background_anchor = Rect::new(agents.x, agents.bottom() - 1, agents.width, 1);
    }
    for (index, body) in [(SPACES, &mut spaces), (AGENTS, &mut agents)] {
        if !compact {
            hits.headings[index] = take(body, 1);
            if body.height >= 3 + u16::from(index == SPACES && reserve_add) {
                take(body, 1);
            }
        }
        draw_hidden(buffer, body, index, &hidden[index], state, hits, config);
    }
    let footer = if reserve_add {
        bottom(&mut spaces, 1)
    } else {
        Rect::default()
    };
    let spaces_title = if hits.headings[SPACES].width < 6 {
        "s"
    } else {
        "spaces"
    };
    heading(buffer, hits, SPACES, spaces_title, ws_total, palette);
    if rest.is_empty() {
        return (spaces, agents, footer);
    }
    let drawer = inset(rest);
    let count = sections.pool.len();
    let arrow = if lower { "▾" } else { "▸" };
    let suffix = if count > 0 {
        format!(" ({count})")
    } else {
        String::new()
    };
    let label = if sections.pool_failed {
        (if drawer.width >= 17 {
            "Refresh failed"
        } else {
            "Retry"
        })
        .to_owned()
    } else if drawer.width >= 15 + display_width(&suffix) {
        format!("{arrow} background{suffix}")
    } else if drawer.width >= 7 + display_width(&suffix) {
        format!("{arrow} bg{suffix}")
    } else if count > 0 && drawer.width >= 8 {
        format!("bg({count})")
    } else {
        format!("{arrow} bg")
    };
    let body = drawer_title(
        buffer, drawer, BACKGROUND, &label, "", hits, palette, config,
    );
    if sections.pool_failed && !hits.refresh.is_empty() {
        let chrome_bg =
            super::super::space_colors::resolved_sidebar_bg_color(palette, config.space_color_host);
        let fg = super::super::space_colors::protect_foreground(palette.red, chrome_bg, 3.0);
        buffer.set_style(hits.refresh, Style::default().fg(fg));
    }
    if !body.is_empty() {
        hits.lists[BACKGROUND] = body;
        if let Some(active) = active {
            sections.draw_pool(buffer, body, active, hits, palette, config);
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
    let title = label.unwrap_or(if row.width < 11 { "a" } else { "agents" });
    heading(
        buffer,
        &mut hits.sections,
        AGENTS,
        title,
        count,
        &config.palette,
    );
    if config.mouse_capture && label.is_none() && !row.is_empty() {
        let title_width = hits.sections.title_bounds[AGENTS].width;
        let spare = row
            .width
            .saturating_sub(title_width + 1 + total_width(count));
        let (full, short) = match config.agent_panel_sort {
            crate::config::AgentPanelSortConfig::Spaces => ("grouped", "grp"),
            crate::config::AgentPanelSortConfig::Priority => ("priority", "pri"),
        };
        let order = if spare > display_width(full) {
            Some(full)
        } else if spare > display_width(short) {
            Some(short)
        } else {
            None
        };
        if let Some(order) = order {
            hits.sections.sort_label = order;
            hits.agent_sort_toggle =
                hover_heading(row, title_width, count, display_width(order)).sort;
        }
    }
}

impl ClientShellState {
    pub(in crate::client::shell) fn draw_section_hover(&self, buffer: &mut Buffer, rect: Rect) {
        let hits = &self.hits.sections;
        let palette = &self.config.palette;
        let chrome_bg = super::super::space_colors::resolved_sidebar_bg_color(
            palette,
            self.config.space_color_host,
        );
        let accent = super::super::space_colors::protect_foreground(palette.accent, chrome_bg, 3.0);
        let style = Style::default().fg(accent);
        if let Some(drawer) = hits
            .drawers
            .iter()
            .find(|d| d.x == rect.x && d.y == rect.y && d.width == rect.width)
        {
            let style = style.add_modifier(Modifier::BOLD);
            buffer.set_style(rect, style);
            if drawer.height >= 3 {
                buffer.set_style(
                    Rect::new(drawer.x, drawer.bottom() - 1, drawer.width, 1),
                    style,
                );
            }
            for x in [drawer.x, drawer.right() - 1] {
                buffer.set_style(Rect::new(x, drawer.y, 1, drawer.height), style);
            }
            return;
        }
        let Some(index) = hits.headings.iter().position(|r| *r == rect) else {
            buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
            return;
        };
        buffer.set_style(rect, style);
        let title = hits.title_bounds[index];
        let button = self.hits.agent_sort_toggle;
        if index == AGENTS {
            let layout = hover_heading(rect, title.width, hits.totals[index], button.width);
            draw_hover_heading(
                buffer,
                title,
                &hits.title_labels[index],
                &layout,
                hits.totals[index],
                style,
                palette,
            );
            if button.is_empty() {
                return;
            }
            put_text(
                buffer,
                button.x,
                rect.y,
                button.width,
                hits.sort_label,
                style,
            );
            if self
                .control_pointer
                .is_some_and(|(_, point)| contains(button, point))
            {
                buffer.set_style(button, style.bg(palette.active_row_bg));
            }
        } else if !draw_total(buffer, title, hits.totals[index], rect.right(), palette) {
            let layout = hover_heading(rect, title.width, hits.totals[index], 0);
            draw_hover_heading(
                buffer,
                title,
                &hits.title_labels[index],
                &layout,
                hits.totals[index],
                style,
                palette,
            );
        }
    }
}
