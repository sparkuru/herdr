use super::render::{display_width, put_text};
use super::*;

pub(super) fn render_collapsed(
    buffer: &mut Buffer,
    area: Rect,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    config: &ClientShellConfig,
    prefs: &sections::Preferences,
    hits: &mut ShellHitMap,
) {
    let rows = agent_rows(endpoints, active_endpoint_id, config, prefs);
    for (index, row) in rows.into_iter().take(area.height as usize).enumerate() {
        let rect = Rect::new(area.x, area.y + index as u16, area.width, 1);
        let automatic_background = row.agent.space_color_index.and_then(|index| {
            super::space_colors::background_for_index(
                index,
                &config.palette,
                config.space_color_host,
                row.agent.focused,
            )
        });
        if let Some(background) = automatic_background {
            buffer.set_style(rect, Style::default().bg(background));
        } else if row.agent.focused {
            buffer.set_style(rect, Style::default().bg(config.palette.active_row_bg));
        }
        let mut initial_bytes = [0; 4];
        let initial = row
            .machine_label
            .chars()
            .next()
            .unwrap_or('?')
            .encode_utf8(&mut initial_bytes);
        let initial_width = display_width(initial);
        let modifier = if row.stale {
            Modifier::DIM
        } else {
            Modifier::empty()
        };
        let foreground = if row.stale {
            config.palette.overlay0
        } else {
            status_color(row.agent.status, &config.palette)
        };
        let indicator_foreground = if row.stale {
            config.palette.overlay0
        } else {
            status_color(row.agent.indicator_status, &config.palette)
        };
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width,
            initial,
            Style::default().fg(foreground).add_modifier(modifier),
        );
        put_text(
            buffer,
            rect.x.saturating_add(initial_width),
            rect.y,
            rect.width.saturating_sub(initial_width),
            super::agent_sidebar::agent_icon(row.agent.indicator_status, config.status_indicators),
            Style::default()
                .fg(indicator_foreground)
                .add_modifier(modifier),
        );
        if row.agent.focused && automatic_background.is_some() {
            if let Some(index) = row.agent.space_color_index {
                super::space_colors::draw_marker(buffer, rect, index);
            }
        }
        hits.endpoint_agents
            .push((rect, row.endpoint_id, row.agent.pane_id));
    }
}

pub(super) fn render_expanded(
    buffer: &mut Buffer,
    area: Rect,
    agent_view_label: Option<&str>,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    config: &ClientShellConfig,
    agent_scroll: &mut usize,
    sections: &sections::Sections,
    hits: &mut ShellHitMap,
) {
    if area.is_empty() {
        let count = super::aggregate_navigation::aggregate_agent_rows(
            endpoints,
            active_endpoint_id,
            config.agent_panel_sort,
        )
        .iter()
        .filter(|row| {
            sections.prefs.visible_agent(
                row.endpoint.endpoint_id,
                &row.agent.workspace_id,
                &row.agent.pane_id,
            )
        })
        .count();
        sections::agent_title(buffer, agent_view_label, count, sections, config, hits);
        return;
    }
    let rows = agent_rows(endpoints, active_endpoint_id, config, &sections.prefs);
    sections::agent_title(buffer, agent_view_label, rows.len(), sections, config, hits);
    super::agent_sidebar::render_agent_list(
        buffer,
        area,
        &rows,
        agent_view_label.map(|_| " no matching agents"),
        config,
        agent_scroll,
        hits,
        |row| row.agent.rows.len(),
        |buffer, rect, row, hits| {
            let used = super::agent_sidebar::render_agent_row(buffer, rect, &row.agent, config);
            if !row.stale {
                super::agent_motion::record(hits, &row.endpoint_id, &row.agent, rect, used);
            }
            if row.stale {
                buffer.set_style(
                    rect,
                    Style::default()
                        .fg(config.palette.overlay0)
                        .add_modifier(Modifier::DIM),
                );
            }
            hits.endpoint_agents
                .push((rect, row.endpoint_id.clone(), row.agent.pane_id.clone()));
        },
    );
}

impl ClientShellState {
    pub(super) fn reveal_endpoint_agent(
        &mut self,
        endpoint_id: &ClientEndpointId,
        pane_id: &str,
        body_height: u16,
    ) {
        if body_height == 0 {
            return;
        }
        let rows = agent_rows(
            &self.endpoints,
            &self.active_endpoint_id,
            &self.config,
            &self.sections.prefs,
        );
        let Some(target) = rows
            .iter()
            .position(|row| &row.endpoint_id == endpoint_id && row.agent.pane_id == pane_id)
        else {
            return;
        };
        let heights = rows
            .iter()
            .map(|row| row.agent.rows.len().max(1).min(u16::MAX as usize) as u16)
            .collect::<Vec<_>>();
        let mut gaps = vec![self.config.agents.row_gap; rows.len()];
        if let Some(last) = gaps.last_mut() {
            *last = 0;
        }
        self.agent_scroll = super::scroll::list_scroll_start_to_reveal(
            &heights,
            &gaps,
            body_height,
            self.agent_scroll,
            target,
        );
    }
}

struct EndpointAgentRow {
    endpoint_id: ClientEndpointId,
    machine_label: String,
    stale: bool,
    agent: super::agent_sidebar::AgentRow,
}

fn agent_rows(
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    config: &ClientShellConfig,
    prefs: &sections::Preferences,
) -> Vec<EndpointAgentRow> {
    let mut rendered_rows = endpoints
        .iter()
        .filter_map(|endpoint| {
            endpoint.snapshot.as_deref().map(|snapshot| {
                snapshot
                    .agents
                    .iter()
                    .filter_map(|agent| {
                        super::agent_sidebar::agent_row(
                            snapshot,
                            &agent.pane_id,
                            config,
                            Some(&endpoint.label),
                            &endpoint.endpoint_id,
                            endpoint
                                .agent_presentation
                                .has_pending_question(&agent.pane_id),
                            prefs,
                        )
                    })
                    .map(|agent| ((endpoint.endpoint_id.clone(), agent.pane_id.clone()), agent))
                    .collect::<Vec<_>>()
            })
        })
        .flatten()
        .collect::<HashMap<_, _>>();

    super::aggregate_navigation::aggregate_agent_rows(
        endpoints,
        active_endpoint_id,
        config.agent_panel_sort,
    )
    .into_iter()
    .filter_map(|row| {
        let key = (row.endpoint.endpoint_id.clone(), row.agent.pane_id.clone());
        let mut agent = rendered_rows.remove(&key)?;
        agent.focused &= row.endpoint.endpoint_id == active_endpoint_id;
        Some(EndpointAgentRow {
            endpoint_id: row.endpoint.endpoint_id.clone(),
            machine_label: row.endpoint.label.to_owned(),
            stale: row.endpoint.stale(),
            agent,
        })
    })
    .collect()
}
