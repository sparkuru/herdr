//! Only a worker may open local sockets. One outstanding operation per shell.
//! Cancelling a lookup discards its reply. A submitted move is never replayed.
use super::*;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub(super) enum Work {
    Sessions(bool),
    Browse(String, bool),
    Move(Option<String>, Option<String>),
    Import(String),
}

enum Reply {
    Sessions(Vec<String>, bool),
    Workspaces(String, String, Vec<crate::api::schema::WorkspaceInfo>),
    Members(String, String, Vec<PoolMember>),
    Moved(String, String),
}

struct Pending {
    ticket: u64,
    deadline: Instant,
    receiver: Receiver<Result<Reply, String>>,
    scope: Menu,
    mutation: bool,
}

#[derive(Default)]
pub(in crate::client::shell) struct Jobs {
    next: u64,
    pending: Option<Pending>,
}

impl Jobs {
    pub(super) fn ticket(&mut self) -> u64 {
        self.next = self.next.wrapping_add(1);
        self.next
    }
}

impl Menu {
    pub(super) fn wait(&mut self, ticket: u64, action: Action) {
        self.clear();
        self.waiting = Some((ticket, action));
        self.row("Loading… · Cancel", Action::Dismiss);
    }

    fn move_source(&self) -> Result<cli::Source, String> {
        Ok(match &self.source {
            Source::Workspace => cli::Source::Workspace(self.workspace.clone()),
            Source::Tab(id) => cli::Source::Tab(id.clone()),
            Source::Pane(..) => {
                cli::Source::Terminal(self.terminal.clone().ok_or("Missing terminal ID")?)
            }
            Source::Background(member) => cli::Source::Background(member.terminal_id.clone()),
        })
    }

    fn run(&self, work: Work, deadline: Instant) -> Result<Reply, String> {
        let active = self.local.as_deref().ok_or("Local session required")?;
        if local_session(&self.endpoint).as_deref() != Some(active)
            || cli::boot_id(active)? != self.boot
        {
            return Err("Active session changed".into());
        }
        if let Some((name, boot)) = &self.peer {
            if cli::boot_id(name)? != *boot {
                return Err(format!("Session {name} restarted"));
            }
        }
        if Instant::now() >= deadline {
            return Err("Session lookup timed out".into());
        }
        match work {
            Work::Sessions(import) => Ok(Reply::Sessions(cli::sessions(active)?, import)),
            Work::Browse(name, import) => {
                let boot = cli::boot_id(&name)?;
                let reply = if import {
                    let members = cli::pool(&name)?;
                    Reply::Members(name.clone(), boot.clone(), members)
                } else {
                    let workspaces = cli::workspaces(&name)?;
                    Reply::Workspaces(name.clone(), boot.clone(), workspaces)
                };
                if cli::boot_id(&name)? != boot {
                    return Err(format!("Session {name} changed while listing"));
                }
                Ok(reply)
            }
            Work::Move(ws, create) => {
                let target = create
                    .as_ref()
                    .or_else(|| self.peer.as_ref().map(|p| &p.0))
                    .ok_or("Missing target session")?;
                let pane = cli::move_to(active, self.move_source()?, target, create.is_some(), ws)?;
                Ok(Reply::Moved(target.clone(), pane.workspace_id))
            }
            Work::Import(id) => {
                let (from, _) = self.peer.as_ref().ok_or("Missing source session")?;
                let pane = cli::import_background(active, from, id, Some(self.workspace.clone()))?;
                Ok(Reply::Moved(active.into(), pane.workspace_id))
            }
        }
    }
}

impl ClientShellState {
    pub(super) fn organization_error(&mut self, message: impl Into<String>) {
        self.push_endpoint_notice(
            ClientEndpointNoticeKind::Rejected,
            "organization",
            "Workspace organization",
            message,
        );
    }

    pub(in crate::client::shell) fn create_session_move(&mut self, menu: Menu, name: &str) {
        if !menu.current(self) {
            return;
        }
        if !matches!(crate::session::parse_target_name(name), Ok(Some(_))) {
            self.organization_error("Enter a valid new session name.");
            return;
        }
        self.start_organization(menu, Work::Move(None, Some(name.into())));
    }

    pub(super) fn start_organization(&mut self, mut menu: Menu, work: Work) {
        if self.organization.pending.is_some() {
            self.organization_error("A session operation is still running.");
            return;
        }
        if menu.local.is_none()
            || local_session(&self.active_endpoint_id) != menu.local
            || !menu.current(self)
        {
            self.organization_error("Select a standard local session.");
            return;
        }
        let mutation = matches!(work, Work::Move(..) | Work::Import(_));
        let ticket = self.organization.ticket();
        let deadline = Instant::now() + Duration::from_secs(if mutation { 120 } else { 25 });
        menu.wait(ticket, Action::Dismiss);
        if mutation {
            menu.rows.clear();
            menu.row("Moving… · Hide progress", Action::Dismiss);
        }
        let scope = menu.clone();
        let job = menu.clone();
        let (tx, receiver) = mpsc::sync_channel(1);
        if let Err(error) = crate::thread_spawn::spawn_named("herdr-session-menu", move || {
            let _ = tx.send(job.run(work, deadline));
        }) {
            self.organization_error(error.to_string());
            return;
        }
        self.organization.pending = Some(Pending {
            ticket,
            deadline,
            receiver,
            scope,
            mutation,
        });
        self.show_picker(menu);
    }

    pub(in crate::client) fn poll_organization(&mut self, now: Instant) -> bool {
        let Some(pending) = &self.organization.pending else {
            return false;
        };
        let reply = match pending.receiver.try_recv() {
            Err(TryRecvError::Empty) if now < pending.deadline => return false,
            Ok(result) if now < pending.deadline => result,
            _ => Err("Session operation interrupted or timed out".into()),
        };
        let Some(job) = self.organization.pending.take() else {
            return false;
        };
        let menu = self.take_session_menu(job.ticket);
        if !job.scope.connected(self) || (menu.is_none() && !job.mutation) {
            return true;
        }
        let mut menu = job.scope;
        menu.clear();
        match reply {
            Ok(Reply::Moved(target, ws)) => {
                self.sections.refresh = true;
                let message = if menu.local.as_ref() == Some(&target) {
                    format!("Attached to {ws}")
                } else {
                    format!("Moved to {ws}. Open a new terminal and run herdr --session={target}")
                };
                self.push_endpoint_notice(
                    ClientEndpointNoticeKind::Success,
                    "session_move",
                    "Move complete",
                    message,
                );
                return true;
            }
            Err(error) => {
                let message = if job.mutation {
                    self.sections.refresh = true;
                    format!("Check both sessions before retrying. {error}")
                } else {
                    error
                };
                self.organization_error(message);
                return true;
            }
            Ok(Reply::Sessions(names, import)) => {
                if !import && !menu.copy_command {
                    menu.row("+ New session...", Action::NewSession);
                }
                for name in names {
                    if crate::session::validate_name(&name).is_ok()
                        && menu.local.as_ref() != Some(&name)
                    {
                        let verb = if import {
                            "From"
                        } else if menu.copy_command {
                            "Copy for"
                        } else {
                            "To"
                        };
                        menu.choice(format!("{verb} · {name}"), Choice::Session(name, import));
                    }
                }
                if menu.rows.is_empty() {
                    menu.row("No other running sessions", Action::Dismiss);
                }
                menu.row("Cancel", Action::Dismiss);
            }
            Ok(Reply::Workspaces(name, boot, spaces)) => {
                if !menu.copy_command {
                    menu.choice(
                        format!("+ New workspace · {name}"),
                        Choice::Destination(None),
                    );
                }
                for ws in spaces {
                    menu.choice(
                        format!("{} · {} · {name}", ws.workspace_id, ws.label),
                        Choice::Destination(Some(ws.workspace_id)),
                    );
                }
                if menu.rows.is_empty() {
                    menu.row("No workspace in destination", Action::Dismiss);
                }
                menu.peer = Some((name, boot));
                menu.row("Cancel", Action::Dismiss);
            }
            Ok(Reply::Members(name, boot, members)) => {
                menu.peer = Some((name, boot));
                menu.members(members, true);
            }
        }
        self.show_picker(menu);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(mutation: bool) -> (ClientShellState, mpsc::SyncSender<Result<Reply, String>>) {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        shell.set_snapshot(Box::new(crate::client::shell::tests::snapshot()));
        let mut scope = *shell.workspace_menu("ws_1", 2, 3).unwrap();
        let ticket = shell.organization.ticket();
        scope.local = Some("default".into());
        scope.wait(ticket, Action::Dismiss);
        let (tx, receiver) = mpsc::sync_channel(1);
        shell.organization.pending = Some(Pending {
            ticket,
            deadline: Instant::now() + Duration::from_secs(25),
            receiver,
            scope: scope.clone(),
            mutation,
        });
        shell.show_picker(scope);
        (shell, tx)
    }

    #[test]
    fn context_menu_workspace_pool_keeps_background_selection_for_session_move() {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        shell.set_snapshot(Box::new(crate::client::shell::tests::snapshot()));
        shell.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
        let mut menu = *shell.workspace_menu("ws_1", 2, 3).unwrap();
        let id = "term_12345678abcdef";
        menu.members(
            vec![PoolMember {
                terminal_id: id.into(),
                agent: None,
                agent_status: crate::api::schema::AgentStatus::Working,
                status_source: "hook".into(),
                observed_at_ms: None,
                origin_workspace: None,
                origin_tab: None,
                cwd: None,
            }],
            false,
        );
        shell.show_picker(menu);
        shell.activate_context_menu_item(0, &mut ClientShellInput::default());
        let Some(ClientShellOverlay::ContextMenu(root)) = &shell.overlay else {
            panic!("missing member menu");
        };
        let mut selected = root.organization_menu().unwrap().clone();
        selected.wait(1, Action::Sessions);
        assert_eq!(
            selected.move_source().unwrap(),
            cli::Source::Background(id.into())
        );
    }

    #[test]
    fn context_menu_session_reply_does_not_replace_new_menu_or_survive_reconnect() {
        let (mut shell, tx) = pending(false);
        shell.open_tab_context_menu("tab_1".into(), 1, 2);
        tx.send(Ok(Reply::Sessions(vec!["review".into()], false)))
            .unwrap();
        shell.poll_organization(Instant::now());
        assert!(matches!(
            shell.overlay,
            Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
                target: Target::Tab { .. },
                ..
            }))
        ));

        let (mut shell, tx) = pending(true);
        shell.active_snapshot_generation = Some(2);
        tx.send(Ok(Reply::Moved("review".into(), "w2".into())))
            .unwrap();
        shell.poll_organization(Instant::now());
        assert!(shell.visible_endpoint_notice.is_none());
        assert!(shell.organization.pending.is_none());
    }

    #[test]
    fn context_menu_session_timeout_retires_ticket_and_late_success() {
        let (mut shell, tx) = pending(true);
        assert!(!shell.poll_organization(Instant::now()));
        assert!(shell.poll_organization(Instant::now() + Duration::from_secs(30)));
        assert!(shell.overlay.is_none());
        assert!(tx
            .send(Ok(Reply::Moved("review".into(), "w2".into())))
            .is_err());
        assert!(shell
            .visible_endpoint_notice
            .as_ref()
            .unwrap()
            .body
            .contains("Check both sessions"));
    }

    #[test]
    fn context_menu_move_receipt_guides_to_actual_session_without_focusing_local_id() {
        let (mut shell, tx) = pending(true);
        tx.send(Ok(Reply::Moved("review".into(), "ws_1".into())))
            .unwrap();
        assert!(shell.poll_organization(Instant::now()));
        assert!(shell
            .visible_endpoint_notice
            .as_ref()
            .unwrap()
            .body
            .contains("herdr --session=review"));
        assert!(shell.pending_requests.is_empty());
    }
}
