use super::responses::{encode_error, encode_success};
use crate::api::schema::{
    EventData, EventEnvelope, EventKind, PaneRelocateParams, ResponseResult, TabMoveV1Params,
};
use crate::app::{App, Mode};
use crate::layout::PaneId;
use crate::workspace::{Tab, Workspace};

struct Source {
    workspace_id: String,
    tab_id: String,
    members: Vec<(PaneId, String)>,
    closed_tab: bool,
    closed_workspace: bool,
}

impl App {
    pub(super) fn relocate_tab(&mut self, id: String, params: TabMoveV1Params) -> String {
        let Some((ws, tab)) = self
            .parse_tab_id(&params.tab_id)
            .filter(|&(ws, tab)| self.public_tab_id(ws, tab).as_ref() == Some(&params.tab_id))
        else {
            return encode_error(id, "tab_not_found", "source tab not found");
        };
        self.relocate(id, ws, tab, None, params.workspace_id)
    }

    pub(super) fn relocate_pane(&mut self, id: String, params: PaneRelocateParams) -> String {
        let Some((ws, pane)) = self.parse_current_public_pane_id(&params.pane_id) else {
            return encode_error(id, "pane_not_found", "source pane not found");
        };
        let Some(tab) = self.state.workspaces[ws].find_tab_index_for_pane(pane) else {
            return encode_error(id, "tab_not_found", "source tab not found");
        };
        self.relocate(id, ws, tab, Some(pane), params.workspace_id)
    }

    fn relocate(
        &mut self,
        id: String,
        ws: usize,
        index: usize,
        single: Option<PaneId>,
        destination: String,
    ) -> String {
        let target = if destination == "new" {
            None
        } else {
            let Some(target) = self
                .state
                .workspaces
                .iter()
                .position(|w| w.id == destination)
            else {
                return encode_error(id, "workspace_not_found", "target workspace not found");
            };
            Some(target)
        };
        let source = &self.state.workspaces[ws];
        let tab = &source.tabs[index];
        let focused = single.unwrap_or_else(|| tab.layout.focused());
        let Some(tab_id) = self.public_tab_id(ws, index) else {
            return encode_error(id, "tab_not_found", "source tab not found");
        };
        let Some(pane_id) = self.public_pane_id(ws, focused) else {
            return encode_error(id, "pane_not_found", "source pane not found");
        };
        if target == Some(ws) {
            return encode_success(
                id,
                ResponseResult::Relocated {
                    pane_ids: Default::default(),
                    changed: false,
                    workspace_id: destination,
                    tab_id,
                    pane_id,
                },
            );
        }

        // Validate every binding before changing either layout. No runtime is
        // taken out of the registry and no terminal input is generated.
        let panes = tab.layout.pane_ids();
        if panes.len() != tab.panes.len()
            || !panes.contains(&tab.root_pane)
            || !panes.contains(&focused)
        {
            return encode_error(id, "relocation_failed", "invalid source layout");
        }
        let mut members = Vec::new();
        for pane in panes {
            let Some(terminal) = tab.terminal_id(pane) else {
                return encode_error(id, "relocation_failed", "missing pane binding");
            };
            if single.is_some() && pane != focused {
                continue;
            }
            if self
                .state
                .terminals
                .get(terminal)
                .is_none_or(|state| state.managed_agent_launch_pending())
                || self
                    .pending_worktree_remove_runtime_exits
                    .contains_key(&pane)
                || self
                    .pending_worktree_remove_runtime_restores
                    .contains_key(&pane)
                || self.overlay_panes.contains_key(&pane)
            {
                return encode_error(id, "relocation_failed", "terminal unavailable or busy");
            }
            let Some(public) = self.public_pane_id(ws, pane) else {
                return encode_error(id, "relocation_failed", "missing public pane ID");
            };
            members.push((pane, public));
        }
        let closed_tab = members.len() == tab.panes.len();
        let source = Source {
            workspace_id: source.id.clone(),
            tab_id,
            members,
            closed_tab,
            closed_workspace: closed_tab && source.tabs.len() == 1,
        };
        let previous = self.state.current_pane_focus_target();
        let history = self.state.previous_pane_focus.clone();
        let moved = if closed_tab {
            self.state.workspaces[ws].take_tab_for_move(index)
        } else {
            let label = tab.custom_name.clone();
            let Some(taken) = self.state.workspaces[ws].take_pane_for_move(focused) else {
                return encode_error(id, "relocation_failed", "unable to detach pane");
            };
            self.state.workspaces[ws].unregister_moved_pane(focused);
            Tab::from_existing_pane(
                1,
                label,
                taken.moved,
                self.event_tx.clone(),
                self.render_notify.clone(),
                self.render_dirty.clone(),
            )
        };

        // Append before removing an empty source so target indices stay valid.
        let (mut to, appended) = if let Some(to) = target {
            (to, self.state.workspaces[to].append_existing_tab(moved))
        } else {
            let cwd = moved
                .cwd_for_pane(
                    moved.root_pane,
                    &self.state.terminals,
                    &self.terminal_runtimes,
                )
                .unwrap_or_else(|| self.state.workspaces[ws].identity_cwd.clone());
            let workspace = Workspace::from_existing_tab(None, cwd, moved);
            self.state.workspaces.push(workspace);
            (self.state.workspaces.len() - 1, 0)
        };
        if source.closed_workspace {
            self.state.workspaces.remove(ws);
            if to > ws {
                to -= 1;
            }
            self.state.active = None;
        }
        self.state.switch_workspace_tab(to, appended);
        self.state.mode = Mode::Terminal;
        self.state.previous_pane_focus = previous
            .filter(|p| p.pane_id != focused)
            .or(history.filter(|p| p.pane_id != focused));
        let workspace_id = self.public_workspace_id(to);
        for (pane, old_id) in &source.members {
            self.state
                .public_pane_id_aliases
                .insert(old_id.clone(), *pane);
            if let Some(pending) = self.state.pending_agent_notifications.get_mut(pane) {
                pending.workspace_id.clone_from(&workspace_id);
            }
            if let Some(focus) = &mut self.state.previous_pane_focus {
                if focus.pane_id == *pane {
                    focus.workspace_id.clone_from(&workspace_id);
                }
            }
            if let Some(target) = self.state.toast.as_mut().and_then(|t| t.target.as_mut()) {
                if target.pane_id == *pane {
                    target.workspace_id.clone_from(&workspace_id);
                }
            }
        }
        self.schedule_session_save();
        let pane_ids = self.emit_relocation(source, ws, index, to, appended, target.is_none());
        encode_success(
            id,
            ResponseResult::Relocated {
                pane_ids,
                changed: true,
                workspace_id,
                tab_id: self.public_tab_id(to, appended).expect("appended tab"),
                pane_id: self.public_pane_id(to, focused).expect("registered pane"),
            },
        )
    }

    fn emit_relocation(
        &mut self,
        source: Source,
        ws: usize,
        index: usize,
        to: usize,
        appended: usize,
        created: bool,
    ) -> std::collections::BTreeMap<String, String> {
        let closed_tab_id = source.closed_tab.then(|| source.tab_id.clone());
        let closed_workspace_id = source.closed_workspace.then(|| source.workspace_id.clone());
        if source.closed_tab {
            self.emit_event(EventEnvelope {
                event: EventKind::TabClosed,
                data: EventData::TabClosed {
                    tab_id: source.tab_id.clone(),
                    workspace_id: source.workspace_id.clone(),
                },
            });
        }
        if source.closed_workspace {
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceClosed,
                data: EventData::WorkspaceClosed {
                    workspace_id: source.workspace_id.clone(),
                    workspace: None,
                },
            });
        }
        let created_workspace = created.then(|| self.workspace_info(to));
        if let Some(workspace) = &created_workspace {
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceCreated,
                data: EventData::WorkspaceCreated {
                    workspace: workspace.clone(),
                },
            });
        }
        let tab = self.tab_info(to, appended).expect("appended tab");
        self.emit_event(EventEnvelope {
            event: EventKind::TabCreated,
            data: EventData::TabCreated { tab: tab.clone() },
        });
        // Pair public IDs using the same internal PaneId as the move event.
        // Consumers need no second snapshot, even for an inactive split.
        let mut pane_ids = std::collections::BTreeMap::new();
        for (pane, previous_pane_id) in source.members {
            let pane = self.pane_info(to, pane).expect("validated moved pane");
            pane_ids.insert(previous_pane_id.clone(), pane.pane_id.clone());
            self.emit_event(EventEnvelope {
                event: EventKind::PaneMoved,
                data: EventData::PaneMoved {
                    previous_pane_id,
                    previous_workspace_id: source.workspace_id.clone(),
                    previous_tab_id: source.tab_id.clone(),
                    pane: Box::new(pane),
                    created_workspace: created_workspace.clone(),
                    created_tab: Some(tab.clone()),
                    closed_workspace_id: closed_workspace_id.clone(),
                    closed_tab_id: closed_tab_id.clone(),
                },
            });
        }
        if !source.closed_tab {
            self.emit_layout_updated_event(ws, index);
        }
        self.emit_layout_updated_event(to, appended);
        pane_ids
    }
}
