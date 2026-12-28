use super::*;
use crate::terminal::TerminalId;

impl Sections {
    pub(in crate::client::shell) fn new(prefs: Preferences) -> Self {
        Self {
            prefs,
            refresh: true,
            ..Default::default()
        }
    }

    // An empty drawer starts closed independently of the saved populated view.
    pub(super) fn background_open(&self) -> bool {
        if self.pool.is_empty() {
            self.empty_open
        } else {
            !self.prefs.folded[BACKGROUND]
        }
    }

    pub(in crate::client::shell) fn reset_pool(&mut self) {
        self.refresh = true;
        self.pool_failed = false;
        self.pool_was_empty = false;
        self.empty_open = false;
        self.slides[BACKGROUND] = None;
        self.pool.clear();
        self.scroll[BACKGROUND] = 0;
    }

    pub(in crate::client::shell) fn receive_pool(
        &mut self,
        members: Option<Vec<PoolMember>>,
    ) -> bool {
        self.pool_failed = members.is_none();
        if let Some(members) = members {
            if members.is_empty() != self.pool.is_empty() {
                self.slides[BACKGROUND] = None;
            }
            if self.pool_was_empty && !members.is_empty() {
                self.prefs.folded[BACKGROUND] = false;
            }
            if !members.is_empty() || !self.pool.is_empty() {
                self.empty_open = false;
            }
            if members.is_empty() {
                self.scroll[BACKGROUND] = 0;
            }
            self.pool_was_empty = members.is_empty();
            self.pool = members;
        }
        // On failure retain the last confirmed size and fold state. Only a
        // successful reply can establish an empty pool or restore row actions.
        true
    }

    pub(super) fn draw_pool(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        endpoint: &ClientShellEndpoint,
        hits: &mut Hits,
        palette: &Palette,
        config: &ClientShellConfig,
    ) {
        if area.is_empty() {
            return;
        }
        let chrome_bg =
            super::super::space_colors::resolved_sidebar_bg_color(palette, config.space_color_host);
        let muted = Style::default().fg(super::super::space_colors::protect_foreground(
            palette.overlay1,
            chrome_bg,
            4.5,
        ));
        if self.pool_failed || self.pool.is_empty() {
            let hints = if self.pool_failed {
                &["Refresh failed"][..]
            } else if !self.pool_was_empty {
                &["Loading…"][..]
            } else if endpoint
                .methods
                .as_ref()
                .is_some_and(|m| m.contains("agent.background.v1"))
            {
                if area.width < 10 && area.height >= 3 {
                    &["Drag an", "agent", "here"][..]
                } else if area.width < 18 && area.height >= 2 {
                    &["Drag an", "agent here"][..]
                } else {
                    &["Drag an agent here", "Right-click a pane"][..]
                }
            } else {
                &["No background agents"][..]
            };
            for (y, hint) in (area.y..area.bottom()).zip(hints) {
                let inset = u16::from(area.width > render::display_width(hint));
                render::put_text(buffer, area.x + inset, y, area.width - inset, hint, muted);
            }
            return;
        }
        let height = area.height.min(2);
        let count = usize::from(area.height / height);
        hits.max_scroll[BACKGROUND] = self.pool.len().saturating_sub(count);
        let start = self.scroll[BACKGROUND].min(hits.max_scroll[BACKGROUND]);
        for (i, member) in self.pool.iter().skip(start).take(count).enumerate() {
            let row = Rect::new(area.x, area.y + i as u16 * height, area.width, height);
            let id = TerminalId::short(&member.terminal_id);
            let name = member.agent.as_deref().unwrap_or("Terminal");
            let source = member.origin_workspace.as_deref().unwrap_or("—");
            let tab = member.origin_tab.as_deref().unwrap_or("?");
            let status = status_text(member.agent_status);
            let label = if height == 1 {
                format!(" {name} · {status} · {source}")
            } else {
                format!(" {name}")
            };
            let status_fg = super::super::space_colors::protect_foreground(
                status_color(member.agent_status, palette),
                chrome_bg,
                3.0,
            );
            render::put_text(
                buffer,
                row.x,
                row.y,
                row.width,
                &label,
                Style::default().fg(status_fg),
            );
            if height > 1 {
                let offset = render::display_width(&label);
                render::put_text(
                    buffer,
                    row.x.saturating_add(offset),
                    row.y,
                    row.width.saturating_sub(offset),
                    &format!(" · {id}"),
                    muted,
                );
                render::put_text(
                    buffer,
                    row.x,
                    row.y + 1,
                    row.width,
                    &format!(" {status} · {source} · {tab}"),
                    muted,
                );
            }
            if let Some(item) = Item::new(endpoint, BACKGROUND, &member.terminal_id, false) {
                hits.rows.push((row, item));
            }
        }
    }
}

impl ClientShellState {
    // The timer only drains an invalidation. No periodic API polling or frame work.
    pub(crate) fn request_sidebar_pool(&mut self, outcome: &mut ClientShellInput) {
        if !self.sections.refresh
            || self.sidebar_collapsed
            || self.hits.sections.headings[AGENTS].is_empty()
            || !self.endpoint_is_online(&self.active_endpoint_id)
            || self
                .pending_requests
                .values()
                .any(|p| matches!(p.kind, PendingEndpointKind::SidebarPool { .. }))
        {
            return;
        }
        self.sections.refresh = false;
        if !self.advertises_pool_method("agent.pool.v1") {
            return;
        }
        self.push_endpoint_method_with_kind(
            crate::api::schema::Method::AgentPool(Default::default()),
            PendingEndpointKind::SidebarPool {
                endpoint: self.active_endpoint_id.clone(),
                generation: self.active_snapshot_generation,
            },
            outcome,
        );
    }

    pub(super) fn pool_details(&mut self, item: &Item, point: (u16, u16)) {
        let Some(member) = self.sections.pool.iter().find(|m| m.terminal_id == item.id) else {
            return;
        };
        let workspace = self
            .snapshot
            .as_ref()
            .and_then(|s| s.focused_workspace_id.clone());
        let name = format!(
            "{} · {}",
            member.agent.as_deref().unwrap_or("Terminal"),
            TerminalId::short(&item.id)
        );
        let status = format!(
            "{} · {}",
            status_text(member.agent_status),
            member.status_source
        );
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            x: point.0,
            y: point.1,
            highlighted: 0,
            target: ClientContextMenuTarget::Pool {
                endpoint: item.endpoint.clone(),
                boot: item.boot.clone(),
                can_attach: workspace.is_some() && self.advertises_pool_method("agent.attach.v1"),
                can_terminate: self.advertises_pool_method("agent.terminate.v1"),
                workspace_id: workspace.unwrap_or_default(),
                entries: vec![(member.terminal_id.clone(), name, status)],
                selected: 0,
                confirming: false,
            },
        }));
    }
}
