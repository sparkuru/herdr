use super::*;
use unicode_segmentation::UnicodeSegmentation;

impl Menu {
    pub(super) fn member_actions(&mut self, shell: &ClientShellState) {
        let Source::Background(member) = &self.source else {
            return;
        };
        let label = member_label(member);
        self.clear();
        self.row(label, Action::Details);
        if shell.advertises_pool_method("agent.attach.v1") {
            if shell.has_workspace(&self.workspace) {
                self.row(
                    format!("Attach here · {}", self.workspace),
                    Action::PoolAttach,
                );
            }
            self.row("Attach to workspace...", Action::LocalMove);
        }
        self.move_session();
        self.row("Terminal details...", Action::Details);
        self.terminal_actions();
        if shell.advertises_pool_method("agent.terminate.v1") {
            self.row("Terminate...", Action::PoolTerminate);
        }
        self.row("Cancel", Action::Dismiss);
    }

    pub(super) fn members(&mut self, members: Vec<PoolMember>, import: bool) {
        self.clear();
        for member in members {
            let label = member_label(&member);
            if import {
                self.choice(
                    format!("Attach {label}"),
                    Choice::Import(member.terminal_id),
                );
            } else {
                self.choice(label, Choice::Member(member));
            }
        }
        if self.rows.is_empty() {
            self.row("Background pool is empty", Action::Dismiss);
        }
        self.row("Cancel", Action::Dismiss);
    }

    fn local_targets(&mut self, state: &ClientShellState) {
        self.clear();
        let attaching = matches!(self.source, Source::Background(_));
        if !attaching {
            self.choice("+ New workspace".into(), Choice::Local("new".into()));
        }
        if let Some(s) = &state.snapshot {
            for ws in &s.workspaces {
                if !attaching && ws.workspace_id == self.workspace {
                    continue;
                }
                self.choice(
                    format!("{} · {}", ws.workspace_id, ws.label),
                    Choice::Local(ws.workspace_id.clone()),
                );
            }
        }
        self.row("Cancel", Action::Dismiss);
    }

    fn detail(&mut self, text: String, width: usize) {
        let mut row = String::new();
        let mut cells = 0;
        for g in text.graphemes(true) {
            if cells + g.width() > width && !row.is_empty() {
                self.row(std::mem::take(&mut row), Action::Dismiss);
                cells = 0;
            }
            row.push_str(g);
            cells += g.width();
        }
        self.row(row, Action::Dismiss);
    }

    fn details(&mut self, state: &ClientShellState, pane: Option<&crate::api::schema::PaneInfo>) {
        let width = usize::from(
            state
                .last_composed_size
                .unwrap_or((80, 24))
                .0
                .saturating_sub(6)
                .clamp(8, 80),
        );
        self.clear();
        let (cwd, origin, status) = if let Some(p) = pane {
            let ws = state.snapshot.as_ref().and_then(|s| {
                s.workspaces
                    .iter()
                    .find(|w| w.workspace_id == p.workspace_id)
            });
            let tab = state
                .snapshot
                .as_ref()
                .and_then(|s| s.tabs.iter().find(|t| t.tab_id == p.tab_id));
            (
                p.foreground_cwd.clone().or_else(|| p.cwd.clone()),
                format!(
                    "{} · {} · {}",
                    ws.map_or("?", |w| &w.label),
                    tab.map_or("?", |t| &t.label),
                    p.pane_id
                ),
                format!(
                    "{} · {:?}",
                    p.agent.as_deref().unwrap_or("Terminal"),
                    p.agent_status
                ),
            )
        } else if let Source::Background(m) = &self.source {
            (
                m.cwd.clone(),
                format!(
                    "{} · {}",
                    m.origin_workspace.as_deref().unwrap_or("?"),
                    m.origin_tab.as_deref().unwrap_or("?")
                ),
                format!(
                    "{} · {:?} · {}",
                    m.agent.as_deref().unwrap_or("Terminal"),
                    m.agent_status,
                    m.status_source
                ),
            )
        } else {
            return;
        };
        self.detail(status, width);
        self.detail(origin, width);
        let path = cwd.as_deref().unwrap_or("unknown");
        let project = path
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(path);
        if let Some(name) = pane.and_then(|p| p.tokens.get("project")) {
            self.detail(format!("Project · {name}"), width);
        } else {
            self.detail(format!("Project (CWD) · {project}"), width);
        }
        if let Some(repo) = pane.and_then(|p| {
            state
                .snapshot
                .as_ref()?
                .workspaces
                .iter()
                .find(|w| w.workspace_id == p.workspace_id)?
                .worktree
                .as_ref()
        }) {
            self.detail(format!("Workspace repo · {}", repo.label), width);
        }
        self.detail(format!("CWD · {path}"), width);
        self.detail(
            format!("ID · {}", self.terminal.as_deref().unwrap_or("?")),
            width,
        );
        self.terminal_actions();
        self.row("Close", Action::Dismiss);
    }
}

fn member_label(m: &PoolMember) -> String {
    format!(
        "{} · {} · {} · {} · {:?}",
        TerminalId::short(&m.terminal_id),
        m.agent.as_deref().unwrap_or("Terminal"),
        m.origin_workspace.as_deref().unwrap_or("?"),
        m.origin_tab.as_deref().unwrap_or("?"),
        m.agent_status
    )
}

impl ClientShellState {
    pub(in crate::client::shell) fn show_picker(&mut self, menu: Menu) {
        self.hits.context_menu_rows.clear();
        self.hits.context_menu_separators.clear();
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            x: menu.point.0,
            y: menu.point.1,
            highlighted: 0,
            target: Target::Picker(Box::new(menu)),
        }));
    }

    fn waiting_menu(&mut self, ticket: u64) -> Option<(Menu, Action)> {
        let Some(ClientShellOverlay::ContextMenu(root)) = self.overlay.as_ref() else {
            return None;
        };
        let menu = root.organization_menu()?;
        let (pending, action) = menu.waiting?;
        if pending != ticket {
            return None;
        }
        let current = menu.current(self);
        let Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: Target::Picker(menu),
            ..
        })) = self.overlay.take()
        else {
            return None;
        };
        current.then_some((*menu, action))
    }

    pub(super) fn take_session_menu(&mut self, ticket: u64) -> Option<Menu> {
        self.waiting_menu(ticket).map(|(menu, _)| menu)
    }

    pub(in crate::client::shell) fn complete_organization(
        &mut self,
        ticket: u64,
        result: Option<ResponseResult>,
        outcome: &mut ClientShellInput,
    ) {
        let Some((mut menu, action)) = self.waiting_menu(ticket) else {
            return;
        };
        menu.clear();
        match result {
            Some(ResponseResult::AgentPool { terminals })
                if action == Action::ShowPool && self.advertises_pool_method("agent.pool.v1") =>
            {
                menu.members(terminals, false);
                self.show_picker(menu);
            }
            Some(ResponseResult::PaneInfo { pane })
                if self.advertises_pool_method("pane.get")
                    && matches!(&menu.source, Source::Pane(id, tab) if *id == pane.pane_id && *tab == pane.tab_id)
                    && pane.workspace_id == menu.workspace
                    && TerminalId::valid_str(&pane.terminal_id) =>
            {
                menu.terminal = Some(pane.terminal_id.clone());
                if action == Action::Details {
                    menu.details(self, Some(&pane));
                    self.show_picker(menu);
                } else {
                    self.choose_organization(menu, action, outcome);
                }
            }
            None => {}
            _ => self.organization_error("The selected terminal changed."),
        }
    }

    fn lookup(
        &mut self,
        mut menu: Menu,
        action: Action,
        method: Method,
        outcome: &mut ClientShellInput,
    ) {
        if !self.advertises_pool_method(crate::api::api_method_name(&method)) {
            return;
        }
        let ticket = self.organization.ticket();
        if self.push_endpoint_method_with_kind(
            method,
            PendingEndpointKind::Organization(ticket),
            outcome,
        ) {
            menu.wait(ticket, action);
            self.show_picker(menu);
        }
    }

    pub(in crate::client::shell) fn choose_organization(
        &mut self,
        mut menu: Menu,
        action: Action,
        outcome: &mut ClientShellInput,
    ) {
        if matches!(
            action,
            Action::CopyId | Action::CopyCommand | Action::Sessions | Action::Details
        ) && menu.terminal.is_none()
        {
            if let Source::Pane(id, _) = &menu.source {
                let method = Method::PaneGet(PaneTarget {
                    pane_id: id.clone(),
                });
                self.lookup(menu, action, method, outcome);
                return;
            }
        }
        match action {
            Action::Hide | Action::Unhide | Action::UnhideAll => {
                if let Some(item) = &menu.sidebar {
                    if action == Action::UnhideAll {
                        self.unhide_all(item.section, outcome);
                    } else {
                        self.set_sidebar_hidden(item, action == Action::Hide, outcome);
                    }
                }
            }
            Action::Background if self.advertises_pool_method("agent.background.v1") => {
                if let Source::Pane(pane_id, _) = menu.source {
                    self.push_endpoint_method(
                        Method::AgentBackground(PaneTarget { pane_id }),
                        outcome,
                    );
                }
            }
            Action::LocalMove => {
                menu.local_targets(self);
                self.show_picker(menu);
            }
            Action::ShowPool => {
                self.lookup(menu, action, Method::AgentPool(Default::default()), outcome)
            }
            Action::PoolAttach => {
                if let Some(id) = menu.terminal {
                    if self.attach_background(&id, &menu.workspace, outcome) {
                        self.focus_organized_terminal(outcome);
                    }
                }
            }
            Action::PoolTerminate => {
                if let Source::Background(member) = &menu.source {
                    let label = member_label(member);
                    menu.clear();
                    menu.row("Cancel", Action::Dismiss);
                    menu.row(label, Action::Dismiss);
                    menu.row("Confirm termination", Action::PoolConfirm);
                    self.show_picker(menu);
                }
            }
            Action::PoolConfirm if self.advertises_pool_method("agent.terminate.v1") => {
                if let Some(terminal_id) = menu.terminal {
                    self.push_endpoint_method(
                        Method::AgentTerminate(AgentTerminateParams { terminal_id }),
                        outcome,
                    );
                }
            }
            Action::Details => {
                menu.details(self, None);
                self.show_picker(menu);
            }
            Action::CopyId => {
                if let Some(id) = menu.terminal {
                    outcome
                        .actions
                        .push(ClientShellAction::ClipboardWrite(id.into_bytes()));
                }
            }
            Action::Sessions | Action::Import | Action::CopyCommand => {
                menu.copy_command = action == Action::CopyCommand;
                self.start_organization(menu, Work::Sessions(action == Action::Import));
            }
            Action::NewSession => {
                menu.clear();
                self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                    title: "Move to new session",
                    input: TextEditor::new("", false),
                    target: ClientRenameTarget::NewSession(Box::new(menu)),
                }));
            }
            Action::Choose(index) if index < menu.choices.len() => {
                let choice = menu.choices.swap_remove(index);
                menu.clear();
                self.pick_target(menu, choice, outcome);
            }
            _ => {}
        }
    }

    fn focus_organized_terminal(&mut self, outcome: &mut ClientShellInput) {
        self.pending_agent_reveal = None;
        self.dock_focus_when_ready = false;
        self.set_dock_focused(false, outcome);
    }

    fn pick_target(&mut self, mut menu: Menu, choice: Choice, outcome: &mut ClientShellInput) {
        match choice {
            Choice::Member(member) => {
                menu.terminal = Some(member.terminal_id.clone());
                menu.source = Source::Background(member);
                menu.member_actions(self);
                self.show_picker(menu);
            }
            Choice::Local(ws) => {
                let queued = match &menu.source {
                    Source::Pane(id, _) => self.relocate_pane(id, &ws, outcome),
                    Source::Tab(id) => self.relocate_tab(id, &ws, outcome),
                    Source::Background(member) => {
                        self.attach_background(&member.terminal_id, &ws, outcome)
                    }
                    Source::Workspace => false,
                };
                if queued {
                    self.focus_organized_terminal(outcome);
                }
            }
            Choice::Session(name, import) => {
                self.start_organization(menu, Work::Browse(name, import))
            }
            Choice::Destination(ws) if menu.copy_command => {
                if let (Some((target, _)), Some(active), Some(id), Some(ws)) =
                    (menu.peer, menu.local, menu.terminal, ws)
                {
                    if crate::session::validate_name(&ws).is_ok() && TerminalId::valid_str(&id) {
                        let cmd = format!("herdr --session={target} agent takeover {id} --from={active} --workspace={ws}");
                        outcome
                            .actions
                            .push(ClientShellAction::ClipboardWrite(cmd.into_bytes()));
                    }
                }
            }
            Choice::Destination(ws) => self.start_organization(menu, Work::Move(ws, None)),
            Choice::Import(id) => self.start_organization(menu, Work::Import(id)),
        }
    }
}
