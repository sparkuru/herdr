use crate::api::schema::{
    AgentAttachParams, AgentTerminateParams, EventData, EventEnvelope, EventKind, PaneTarget,
    PoolMember, ResponseResult,
};
use crate::app::{state::PoolRoute, App, Mode};
use crate::layout::PaneId;
use crate::terminal::TerminalId;
use std::time::{SystemTime, UNIX_EPOCH};

use super::responses::{encode_error, encode_success};

impl App {
    // The actor keeps its event source for its lifetime. It has no public
    // address while pooled. Plugin hosts and popups have separate owners.
    pub(super) fn event_terminal_id(&self, source: PaneId) -> Option<&TerminalId> {
        self.state
            .pool_routes
            .get(&source)
            .map(|r| &r.terminal_id)
            .or_else(|| {
                self.find_pane(source)
                    .map(|(_, pane)| &pane.attached_terminal_id)
            })
    }

    pub(crate) fn is_pool_terminal(&self, id: &TerminalId) -> bool {
        self.pool_route(id).is_some()
    }

    pub(crate) fn pool_route(&self, id: &TerminalId) -> Option<&PoolRoute> {
        let source = self.terminal_runtimes.get(id)?.event_source();
        self.state
            .pool_routes
            .get(&source)
            .filter(|route| route.terminal_id == *id)
    }

    // Integration events can follow a terminal without granting input,
    // focus, close, or read access to its former pane.
    pub(crate) fn integration_event_source(&self, target: &str) -> Option<PaneId> {
        if let Some((_, source)) = self.parse_pane_id(target) {
            return Some(source);
        }
        if let Some(terminal) = self.state.terminals.get(target) {
            let source = self.terminal_runtimes.get(&terminal.id)?.event_source();
            return (self.event_terminal_id(source) == Some(&terminal.id)).then_some(source);
        }
        let mut matches = self
            .state
            .pool_routes
            .iter()
            .filter(|(_, route)| route.aliases.iter().any(|alias| alias == target));
        let (&source, _) = matches.next()?;
        matches.next().is_none().then_some(source)
    }

    pub(crate) fn register_pool_runtime(
        &mut self,
        id: &TerminalId,
        saved: Option<&crate::persist::snapshot::PoolSnapshot>,
    ) -> std::io::Result<()> {
        let runtime = self
            .terminal_runtimes
            .get(id)
            .ok_or(std::io::ErrorKind::InvalidData)?;
        let source = runtime.event_source();
        if self.find_pane(source).is_some()
            || !self.state.terminals.contains_key(id)
            || self.state.pool_routes.contains_key(&source)
            || self
                .state
                .workspaces
                .iter()
                .flat_map(|ws| &ws.tabs)
                .any(|tab| {
                    tab.panes
                        .values()
                        .any(|pane| &pane.attached_terminal_id == id)
                })
            || self
                .state
                .popup_pane
                .as_ref()
                .is_some_and(|popup| &popup.terminal_id == id)
        {
            return Err(std::io::Error::other("invalid pool event source"));
        }
        self.state.pool_routes.insert(
            source,
            PoolRoute {
                terminal_id: id.clone(),
                origin_workspace: saved.and_then(|entry| entry.origin_workspace.clone()),
                origin_tab: saved.and_then(|entry| entry.origin_tab.clone()),
                aliases: Vec::new(),
                raw_aliases: Vec::new(),
                right_click_passthrough: false,
            },
        );
        Ok(())
    }

    pub(crate) fn background_candidate(
        &self,
        target: &PaneTarget,
    ) -> Result<(usize, PaneId, TerminalId), (&'static str, &'static str)> {
        let Some((ws, source)) = self.parse_current_public_pane_id(&target.pane_id) else {
            return Err(("pane_not_found", "expected a current pane ID"));
        };
        let Some(terminal_id) = self.state.terminal_id_for_pane(ws, source) else {
            return Err(("pane_not_found", "pane not found"));
        };
        if self
            .terminal_runtimes
            .get(&terminal_id)
            .is_none_or(|r| r.event_source() != source)
            || self
                .state
                .terminals
                .get(&terminal_id)
                .is_none_or(|terminal| terminal.managed_agent_launch_pending())
            || self.state.direct_attach_resize_locks.contains(&terminal_id)
            || self.state.plugin_panes.contains_key(&source)
            || self.overlay_panes.contains_key(&source)
            || self
                .pending_worktree_remove_runtime_exits
                .contains_key(&source)
            || self
                .pending_worktree_remove_runtime_restores
                .contains_key(&source)
        {
            return Err(("pane_unavailable", "pane is not an available live terminal"));
        }
        if self.state.close_pane_would_close_workspace(ws, source)
            && self.state.workspace_close_indices(ws).len() > 1
        {
            return Err((
                "group_in_use",
                "move the pane out of its worktree group first",
            ));
        }
        Ok((ws, source, terminal_id))
    }

    pub(crate) fn background_agent(&mut self, id: String, target: PaneTarget) -> String {
        let (ws, source, terminal_id) = match self.background_candidate(&target) {
            Ok(candidate) => candidate,
            Err((code, reason)) => return encode_error(id, code, reason),
        };
        let workspace_id = self.public_workspace_id(ws);
        // Removing the last pane can destroy both labels or renumber the tabs.
        let workspace = &self.state.workspaces[ws];
        let tab = workspace.find_tab_index_for_pane(source);
        let tab_id = tab.and_then(|idx| self.public_tab_id(ws, idx));
        let origin_workspace =
            workspace.display_name_from(&self.state.terminals, &self.terminal_runtimes);
        let origin_tab = tab.and_then(|idx| workspace.tab_display_name(idx));
        let layout = self.layout_update_target_after_pane_removal(ws, source);
        if self.last_focus == Some((ws, source)) {
            self.send_pane_focus_event(ws, source, crate::ghostty::FocusEvent::Lost);
            self.last_focus = None;
        }
        let Some(taken) = self.state.workspaces[ws].take_pane_for_move(source) else {
            return encode_error(id, "pane_not_found", "pane disappeared");
        };
        self.state.workspaces[ws].unregister_moved_pane(source);
        let mut aliases = vec![target.pane_id.clone()];
        self.state.public_pane_id_aliases.retain(|key, pane| {
            if *pane == source {
                aliases.push(key.clone());
            }
            *pane != source
        });
        aliases.sort_unstable();
        aliases.dedup();
        let mut raw_aliases = Vec::new();
        self.state.pane_id_aliases.retain(|key, pane| {
            if *pane == source {
                raw_aliases.push(*key);
            }
            *pane != source
        });
        self.state.pool_routes.insert(
            source,
            PoolRoute {
                terminal_id: terminal_id.clone(),
                origin_workspace: Some(origin_workspace),
                origin_tab,
                aliases,
                raw_aliases,
                right_click_passthrough: taken.moved.pane_state.right_click_passthrough,
            },
        );
        self.state.remove_plugin_pane_records([source]);
        self.state.pending_agent_notifications.remove(&source);
        if self
            .state
            .toast
            .as_ref()
            .and_then(|toast| toast.target.as_ref())
            .is_some_and(|target| target.pane_id == source)
        {
            self.state.toast = None;
        }
        if taken.workspace_empty {
            self.state.close_workspaces(vec![ws]);
            if self.state.active.is_none() {
                self.state.mode = Mode::Navigate;
            }
        }
        self.state.mark_session_dirty();
        self.schedule_session_save();
        self.emit_event(EventEnvelope {
            event: EventKind::PaneClosed,
            data: EventData::PaneClosed {
                pane_id: target.pane_id,
                workspace_id: workspace_id.clone(),
            },
        });
        if let Some(tab_id) = tab_id.filter(|_| taken.removed_tab_idx.is_some()) {
            self.emit_event(EventEnvelope {
                event: EventKind::TabClosed,
                data: EventData::TabClosed {
                    tab_id,
                    workspace_id: workspace_id.clone(),
                },
            });
        }
        if taken.workspace_empty {
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceClosed,
                data: EventData::WorkspaceClosed {
                    workspace_id,
                    workspace: None,
                },
            });
        } else if let Some((ws, tab)) = layout {
            self.emit_layout_updated_event(ws, tab);
        }
        encode_success(
            id,
            ResponseResult::AgentBackground {
                terminal_id: terminal_id.to_string(),
            },
        )
    }

    pub(super) fn agent_pool(&self, id: String) -> String {
        let mut terminals = Vec::new();
        for (&event_source, route) in &self.state.pool_routes {
            let Some(terminal) = self.state.terminals.get(&route.terminal_id) else {
                continue;
            };
            let Some(runtime) = self.terminal_runtimes.get(&terminal.id) else {
                continue;
            };
            if runtime.event_source() != event_source {
                continue;
            }
            let (source, observed) = terminal.pool_observation();
            let observed_at_ms = observed
                .and_then(|at| SystemTime::now().checked_sub(at.elapsed()))
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as u64);
            terminals.push(PoolMember {
                terminal_id: terminal.id.to_string(),
                origin_workspace: route.origin_workspace.clone(),
                origin_tab: route.origin_tab.clone(),
                cwd: runtime
                    .cwd()
                    .filter(|path| path.is_absolute())
                    .or_else(|| terminal.cwd.is_absolute().then(|| terminal.cwd.clone()))
                    .map(|path| path.display().to_string()),
                agent: terminal
                    .agent_name
                    .clone()
                    .or_else(|| terminal.effective_agent_label().map(str::to_owned)),
                agent_status: super::pane_agent_status(terminal.state, true),
                status_source: source.to_owned(),
                observed_at_ms,
            });
        }
        terminals.sort_by(|a, b| a.terminal_id.cmp(&b.terminal_id));
        encode_success(id, ResponseResult::AgentPool { terminals })
    }

    fn pool_source(&self, target: &str) -> Option<PaneId> {
        let terminal = self.state.terminals.get(target)?;
        if !self.is_pool_terminal(&terminal.id)
            || self.state.direct_attach_resize_locks.contains(&terminal.id)
        {
            return None;
        }
        Some(self.terminal_runtimes.get(&terminal.id)?.event_source())
    }

    pub(crate) fn retire_pool_runtime(&mut self, source: PaneId) -> bool {
        let Some(route) = self.state.pool_routes.remove(&source) else {
            return false;
        };
        self.state
            .remove_unattached_terminal_ids([route.terminal_id]);
        self.shutdown_detached_terminal_runtimes();
        self.state.mark_session_dirty();
        self.schedule_session_save();
        true
    }

    pub(super) fn terminate_agent(&mut self, id: String, params: AgentTerminateParams) -> String {
        let Some(source) = self.pool_source(&params.terminal_id) else {
            return encode_error(id, "terminal_not_pooled", "background terminal unavailable");
        };
        // Keep the route, aliases and controller reachable until the owner
        // confirms stop. Dropping the runtime only provides best-effort cleanup.
        let terminal_id = &self.state.pool_routes[&source].terminal_id;
        let Some(runtime) = self.terminal_runtimes.get_mut(terminal_id) else {
            return encode_error(id, "terminal_not_pooled", "background terminal unavailable");
        };
        if let Err(error) = runtime.stop_pool_member() {
            tracing::warn!(%terminal_id, %error, "background terminal stop unconfirmed");
            return encode_error(
                id,
                "terminal_stop_unconfirmed",
                "terminal stop was not confirmed; check the pool and retry",
            );
        }
        self.retire_pool_runtime(source);
        encode_success(id, ResponseResult::Ok {})
    }

    pub(crate) fn attach_agent(&mut self, id: String, params: AgentAttachParams) -> String {
        let Some(source) = self.pool_source(&params.terminal_id) else {
            return encode_error(id, "terminal_not_pooled", "background terminal unavailable");
        };
        #[cfg(herdr_pty_supervisor)]
        if self
            .terminal_runtimes
            .get(&self.state.pool_routes[&source].terminal_id)
            .and_then(|runtime| runtime.supervisor())
            .is_some_and(|link| link.stop_pending())
        {
            return encode_error(
                id,
                "terminal_stopping",
                "retry termination to confirm cleanup",
            );
        }
        // Do not resolve positional aliases after a workspace has disappeared.
        let Some(ws) = self
            .state
            .workspaces
            .iter()
            .position(|ws| ws.id == params.workspace_id)
        else {
            return encode_error(id, "workspace_not_found", "target workspace disappeared");
        };
        let previous = self.state.current_pane_focus_target();
        // No await or fallible operation between consuming the route and
        // installing the new tab. This path never starts a replacement PTY.
        let Some(route) = self.state.pool_routes.remove(&source) else {
            return encode_error(id, "terminal_not_pooled", "background terminal unavailable");
        };
        if let (Some(terminal), Some(runtime)) = (
            self.state.terminals.get_mut(&route.terminal_id),
            self.terminal_runtimes.get(&route.terminal_id),
        ) {
            terminal.set_terminal_title(runtime.terminal_title());
        }
        let mut pane_state = crate::pane::PaneState::new(route.terminal_id);
        pane_state.right_click_passthrough = route.right_click_passthrough;
        let tab = self.state.workspaces[ws].create_tab_from_existing_pane(
            crate::workspace::MovedPane {
                pane_id: source,
                pane_state,
            },
            None,
            self.event_tx.clone(),
            self.render_notify.clone(),
            self.render_dirty.clone(),
        );
        self.state.remove_alias_shadowed_by_new_pane(source);
        for alias in route.aliases {
            if self.parse_pane_id(&alias).is_none() {
                self.state.public_pane_id_aliases.insert(alias, source);
            }
        }
        for raw in route.raw_aliases {
            if self.find_pane(PaneId::from_raw(raw)).is_none() {
                self.state.pane_id_aliases.entry(raw).or_insert(source);
            }
        }
        self.state.switch_workspace_tab(ws, tab);
        self.state.record_pane_focus_change(previous, ws, source);
        self.state.mode = Mode::Terminal;
        self.state.mark_session_dirty();
        self.schedule_session_save();
        if let Some(tab) = self.tab_info(ws, tab) {
            self.emit_event(EventEnvelope {
                event: EventKind::TabCreated,
                data: EventData::TabCreated { tab },
            });
        }
        let Some(pane) = self.pane_info(ws, source) else {
            return encode_error(id, "pane_unavailable", "attached pane metadata unavailable");
        };
        self.emit_event(EventEnvelope {
            event: EventKind::PaneCreated,
            data: EventData::PaneCreated { pane: pane.clone() },
        });
        self.emit_layout_updated_event(ws, tab);
        encode_success(id, ResponseResult::PaneInfo { pane })
    }
}

#[cfg(test)]
mod tests {
    use super::ResponseResult;

    #[test]
    fn agent_pool_accepts_legacy_members_without_origin() {
        let legacy = serde_json::json!({
            "type": "agent_pool",
            "terminals": [{
                "terminal_id": "term_1",
                "agent": "review",
                "agent_status": "working",
                "status_source": "hook",
                "observed_at_ms": 123
            }]
        });
        let result: ResponseResult = serde_json::from_value(legacy.clone()).unwrap();
        let ResponseResult::AgentPool { terminals } = &result else {
            panic!("expected agent pool");
        };
        assert_eq!(terminals[0].origin_workspace, None);
        assert_eq!(terminals[0].origin_tab, None);
        assert_eq!(terminals[0].cwd, None);
        assert_eq!(serde_json::to_value(result).unwrap(), legacy);
    }
}
