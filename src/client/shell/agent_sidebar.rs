use std::collections::HashMap;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
    widgets::{Paragraph, Widget},
};

use super::*;

pub(super) struct AgentRow {
    pub(super) pane_id: String,
    pub(super) status: crate::api::schema::AgentStatus,
    pub(super) indicator_status: crate::api::schema::AgentStatus,
    pub(super) focused: bool,
    pub(super) space_color_index: Option<usize>,
    pub(super) rows: Vec<Vec<crate::ui::ResolvedToken>>,
}

pub(super) fn ordered_agent_pane_ids(
    snapshot: &ClientShellSnapshot,
    sort: crate::config::AgentPanelSortConfig,
) -> Vec<String> {
    if snapshot.agent_view_label.is_some() {
        return snapshot
            .agent_order
            .iter()
            .filter(|pane_id| {
                snapshot
                    .agents
                    .iter()
                    .any(|agent| agent.pane_id == pane_id.as_str())
            })
            .cloned()
            .collect();
    }
    let mut agents = snapshot.agents.iter().collect::<Vec<_>>();
    if sort == crate::config::AgentPanelSortConfig::Priority {
        agents.sort_by_key(|agent| {
            (
                std::cmp::Reverse(status_priority(agent.agent_status)),
                std::cmp::Reverse(agent.state_change_seq),
            )
        });
    }
    agents
        .into_iter()
        .map(|agent| agent.pane_id.clone())
        .collect()
}

pub(super) fn render_agent_panel(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    endpoint: &ClientEndpointId,
    presentation: Option<&endpoint_agent_state::EndpointAgentPresentation>,
    agent_scroll: &mut usize,
    sections: &sections::Sections,
    hits: &mut ShellHitMap,
) {
    let label = snapshot.agent_view_label.as_deref();
    let count = if label.is_some() {
        snapshot.agent_order.len()
    } else {
        snapshot.agents.len()
    };
    sections::agent_title(buffer, label, count, config, hits);
    if area.is_empty() {
        return;
    }
    let rows = agent_rows(
        snapshot,
        config,
        None,
        endpoint,
        presentation,
        &sections.prefs,
    );
    render_agent_list(
        buffer,
        area,
        &rows,
        snapshot
            .agent_view_label
            .as_ref()
            .map(|_| " no matching agents"),
        config,
        agent_scroll,
        hits,
        |row| row.rows.len(),
        |buffer, rect, row, hits| {
            hits.agents.push((rect, row.pane_id.clone()));
            let used = render_agent_row(buffer, rect, row, config);
            super::agent_motion::record(hits, endpoint, row, rect, used);
        },
    );
}

pub(super) fn render_agent_list<T>(
    buffer: &mut Buffer,
    area: Rect,
    rows: &[T],
    empty_message: Option<&str>,
    config: &ClientShellConfig,
    agent_scroll: &mut usize,
    hits: &mut ShellHitMap,
    row_lines: impl Fn(&T) -> usize,
    mut render_row: impl FnMut(&mut Buffer, Rect, &T, &mut ShellHitMap),
) {
    let body = area;
    hits.agent_body = body;
    if body.is_empty() || rows.is_empty() {
        *agent_scroll = 0;
        if let Some(message) = empty_message.filter(|_| !body.is_empty()) {
            put_text(
                buffer,
                body.x,
                body.y,
                body.width,
                message,
                Style::default()
                    .fg(config.palette.overlay0)
                    .add_modifier(Modifier::DIM),
            );
        }
        return;
    }

    let row_heights = rows
        .iter()
        .map(|row| row_lines(row).max(1).min(u16::MAX as usize) as u16)
        .collect::<Vec<_>>();
    let gaps = rows
        .iter()
        .enumerate()
        .map(|(index, _)| {
            if index + 1 < rows.len() {
                config.agents.row_gap
            } else {
                0
            }
        })
        .collect::<Vec<_>>();
    let metrics =
        super::scroll::list_scroll_metrics(&row_heights, &gaps, body.height, *agent_scroll);
    hits.agent_max_scroll = metrics.max_offset_from_bottom;
    hits.agent_scroll_metrics = Some(metrics);
    *agent_scroll = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    let show_scrollbar = metrics.max_offset_from_bottom > 0 && body.width > 1;
    let content_width = body.width.saturating_sub(u16::from(show_scrollbar));
    let mut y = body.y;
    for (index, row) in rows.iter().enumerate().skip(*agent_scroll) {
        let height = row_heights[index].min(body.height);
        if y.saturating_add(height) > body.bottom() {
            break;
        }
        let rect = Rect::new(body.x, y, content_width, height);
        render_row(buffer, rect, row, hits);
        y = y
            .saturating_add(height)
            .saturating_add(if index + 1 < rows.len() {
                config.agents.row_gap
            } else {
                0
            });
    }

    if show_scrollbar {
        let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
        hits.agent_scrollbar = track;
        super::scroll::render_list_scrollbar(buffer, track, metrics, &config.palette);
    }
}

pub(super) fn agent_rows(
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    machine: Option<&str>,
    endpoint: &ClientEndpointId,
    presentation: Option<&endpoint_agent_state::EndpointAgentPresentation>,
    prefs: &sections::Preferences,
) -> Vec<AgentRow> {
    ordered_agent_pane_ids(snapshot, config.agent_panel_sort)
        .into_iter()
        .filter_map(|pane_id| {
            agent_row(
                snapshot,
                &pane_id,
                config,
                machine,
                endpoint,
                presentation.is_some_and(|p| p.has_pending_question(&pane_id)),
                prefs,
            )
        })
        .collect()
}

pub(super) fn agent_row(
    snapshot: &ClientShellSnapshot,
    pane_id: &str,
    config: &ClientShellConfig,
    machine: Option<&str>,
    endpoint: &ClientEndpointId,
    pending_question: bool,
    prefs: &sections::Preferences,
) -> Option<AgentRow> {
    let agent = snapshot
        .agents
        .iter()
        .find(|agent| agent.pane_id == pane_id)?;
    if !prefs.visible_agent(endpoint, &agent.workspace_id, pane_id) {
        return None;
    }
    projected_agent_row(snapshot, agent, config, machine, endpoint, pending_question)
}

pub(super) fn display_name(agent: &crate::protocol::ClientShellAgent) -> Option<&str> {
    agent
        .display_agent
        .as_deref()
        .or(agent.name.as_deref())
        .or(agent.agent.as_deref())
        .or(agent.title.as_deref())
}

pub(super) fn projected_agent_row(
    snapshot: &ClientShellSnapshot,
    agent: &crate::protocol::ClientShellAgent,
    config: &ClientShellConfig,
    machine: Option<&str>,
    endpoint: &ClientEndpointId,
    pending_question: bool,
) -> Option<AgentRow> {
    let workspace = snapshot
        .workspaces
        .iter()
        .find(|workspace| workspace.workspace_id == agent.workspace_id)?;
    let tab = snapshot.tabs.iter().find(|tab| tab.tab_id == agent.tab_id);
    let pane = snapshot
        .panes
        .iter()
        .find(|pane| pane.pane_id == agent.pane_id);
    let tab_count = snapshot
        .tabs
        .iter()
        .filter(|candidate| candidate.workspace_id == agent.workspace_id)
        .count();
    let tab_label = tab
        .filter(|tab| tab_count > 1 || tab.custom_label)
        .map(|tab| tab.label.as_str());
    let agent_label = display_name(agent);
    let labels = agent
        .state_labels
        .iter()
        .cloned()
        .collect::<HashMap<_, _>>();
    let tokens = agent.tokens.iter().cloned().collect::<HashMap<_, _>>();
    let state_text = labels
        .get(status_text(agent.agent_status))
        .map(String::as_str)
        .unwrap_or_else(|| sidebar_status_text(agent.agent_status));
    let canonical_agent = agent
        .agent
        .as_deref()
        .and_then(crate::detect::parse_agent_label);
    let rows = crate::ui::sidebar_agent_rows(
        &config.agents,
        crate::ui::AgentTokenContext {
            machine,
            workspace: &workspace.label,
            tab: tab_label,
            pane: agent
                .title
                .as_deref()
                .or_else(|| pane.and_then(|pane| pane.label.as_deref())),
            agent_label,
            terminal_title: agent.terminal_title.as_deref(),
            terminal_title_stripped: agent.terminal_title_stripped.as_deref(),
            canonical_agent,
            tokens: &tokens,
        },
        state_text,
    );
    let indicator_status = question_indicator_status(agent.agent_status, pending_question);
    Some(AgentRow {
        pane_id: agent.pane_id.clone(),
        status: agent.agent_status,
        indicator_status,
        focused: agent.focused,
        space_color_index: config
            .auto_space_colors
            .then(|| config.space_accent(endpoint, &agent.workspace_id)),
        rows,
    })
}

pub(super) fn agent_icon(
    status: crate::api::schema::AgentStatus,
    style: crate::config::StatusIndicatorStyle,
) -> &'static str {
    if status == crate::api::schema::AgentStatus::Done {
        "✓"
    } else {
        status_icon(status, style)
    }
}

pub(super) fn question_indicator_status(
    status: crate::api::schema::AgentStatus,
    pending_question: bool,
) -> crate::api::schema::AgentStatus {
    if pending_question && status == crate::api::schema::AgentStatus::Working {
        crate::api::schema::AgentStatus::Blocked
    } else {
        status
    }
}

pub(super) fn render_agent_row(
    buffer: &mut Buffer,
    rect: Rect,
    row: &AgentRow,
    config: &ClientShellConfig,
) -> [u16; 2] {
    let mut used = [rect.width; 2];
    let palette = &config.palette;
    let automatic_background = row.space_color_index.and_then(|index| {
        super::space_colors::background_for_index(
            index,
            palette,
            config.space_color_host,
            row.focused,
        )
    });
    let row_style = if let Some(background) = automatic_background {
        Style::default().bg(background)
    } else if row.focused {
        Style::default().bg(palette.active_row_bg)
    } else {
        Style::default()
    };
    let name_fg = if row.focused {
        palette.text
    } else {
        palette.subtext0
    };
    let name_style = Style::default()
        .fg(super::space_colors::protect_foreground(
            name_fg,
            automatic_background,
            4.5,
        ))
        .add_modifier(Modifier::BOLD);
    let status_fg = super::space_colors::protect_foreground(
        status_color(row.status, palette),
        automatic_background,
        3.0,
    );
    let status_style = Style::default().fg(status_fg);
    let mut secondary_fg =
        super::space_colors::protect_foreground(palette.overlay0, automatic_background, 4.5);
    if let Some(base) = automatic_background {
        if row.status == crate::api::schema::AgentStatus::Working {
            // agent_motion tints working rows up to 5% with status color.
            if let Some(worst) =
                super::space_colors::tint(base, status_color(row.status, palette), 5)
            {
                secondary_fg =
                    super::space_colors::protect_foreground(secondary_fg, Some(worst), 4.5);
                secondary_fg =
                    super::space_colors::protect_foreground(secondary_fg, Some(base), 4.5);
            }
        }
    }
    let secondary = Style::default().fg(secondary_fg);
    let icon_fg = super::space_colors::protect_foreground(
        status_color(row.indicator_status, palette),
        automatic_background,
        3.0,
    );
    let icon = (
        match (config.status_indicators, row.indicator_status) {
            (
                crate::config::StatusIndicatorStyle::Dots,
                crate::api::schema::AgentStatus::Blocked,
            ) => "?",
            _ => agent_icon(row.indicator_status, config.status_indicators),
        },
        Style::default().fg(icon_fg),
    );
    let rows = if row.rows.is_empty() {
        vec![vec![crate::ui::ResolvedToken {
            kind: crate::ui::ResolvedTokenKind::StateIcon,
            style: Default::default(),
        }]]
    } else {
        row.rows.clone()
    };
    for (index, tokens) in rows.iter().take(rect.height as usize).enumerate() {
        let indent = if index == 0 { 1 } else { 3 };
        let mut spans = vec![ratatui::text::Span::raw(" ".repeat(indent))];
        spans.extend(crate::ui::resolved_token_spans(
            tokens,
            icon,
            status_style,
            name_style,
            secondary,
            secondary,
            palette,
            rect.width.saturating_sub(indent as u16) as usize,
        ));
        let line = Line::from(spans);
        if let Some(width) = used.get_mut(index) {
            *width = line.width().min(usize::from(rect.width)) as u16;
        }
        Paragraph::new(line).style(row_style).render(
            Rect::new(rect.x, rect.y + index as u16, rect.width, 1),
            buffer,
        );
    }
    if row.focused && automatic_background.is_some() {
        if let Some(index) = row.space_color_index {
            super::space_colors::draw_marker(buffer, rect, index);
        }
    }
    used
}

fn put_text(buffer: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) {
    for (offset, character) in text.chars().take(width as usize).enumerate() {
        if let Some(cell) = buffer.cell_mut((x + offset as u16, y)) {
            cell.set_char(character).set_style(style);
        }
    }
}

fn sidebar_status_text(status: crate::api::schema::AgentStatus) -> &'static str {
    use crate::api::schema::AgentStatus;
    match status {
        AgentStatus::Blocked => "blocked",
        AgentStatus::Done => "done",
        AgentStatus::Working => "working",
        AgentStatus::Idle | AgentStatus::Unknown => "idle",
    }
}
