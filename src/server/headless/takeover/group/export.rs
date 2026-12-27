use super::*;
use std::sync::mpsc::Sender;

struct Selected {
    id: TerminalId,
    bound: Option<PaneTarget>,
    event: PaneId,
}

impl HeadlessServer {
    fn group_selection(&self, params: &GroupTakeoverParams) -> io::Result<Vec<Selected>> {
        let mut ids = Vec::new();
        match (
            &params.source_workspace_id,
            &params.tab_id,
            &params.terminal_id,
        ) {
            (None, None, Some(id)) => {
                let terminal = self
                    .app
                    .state
                    .terminals
                    .get(id.as_str())
                    .ok_or(io::ErrorKind::NotFound)?;
                ids.push(terminal.id.clone());
            }
            (Some(_), None, None) | (None, Some(_), None) => {
                for (w, ws) in self.app.state.workspaces.iter().enumerate() {
                    for (t, tab) in ws.tabs.iter().enumerate() {
                        let selected = match &params.tab_id {
                            Some(id) => self.app.public_tab_id(w, t).as_ref() == Some(id),
                            None => params.source_workspace_id.as_ref() == Some(&ws.id),
                        };
                        if !selected {
                            continue;
                        }
                        if (params.tab_id.is_none() || ws.tabs.len() == 1)
                            && self.app.state.workspace_close_would_close_worktree_group(w)
                        {
                            return Err(io::Error::other("source has dependent worktrees"));
                        }
                        for pane in tab.layout.pane_ids() {
                            ids.push(
                                tab.terminal_id(pane)
                                    .ok_or(io::ErrorKind::InvalidData)?
                                    .clone(),
                            );
                        }
                    }
                }
            }
            _ => return Err(io::Error::other("select one workspace, tab or terminal")),
        }
        if ids.is_empty() {
            return Err(io::Error::other("source group not found"));
        }
        let bindings = self.app.state.terminal_bindings();
        ids.into_iter()
            .map(|id| {
                // export_candidate accepts an unbound terminal only when it is
                // still in the pool. Never fall back to detaching a newer mount.
                let (bound, event) = self.export_candidate(&id, &bindings)?;
                if params.require_pooled && (params.terminal_id.is_none() || bound.is_some()) {
                    return Err(io::Error::other("source terminal is no longer pooled"));
                }
                Ok(Selected { id, bound, event })
            })
            .collect()
    }

    pub(in crate::server::headless::takeover) fn export_group(
        &mut self,
        exchange: &Exchange,
        reply: &Sender<String>,
        id: &str,
    ) -> io::Result<String> {
        let request: GroupRequest = journal::read(&exchange.file("group"))?;
        let target = socket(&request.target)?;
        if socket(&request.params.from)? != api::socket_path()
            || target == api::socket_path()
            || request.boot != batch::boot_id()?
            || request.transaction != exchange.0
        {
            return Err(io::Error::other("invalid group reservation"));
        }
        // The coordinator is held and the actor cannot dispatch another
        // request. The OS boot is shared by same-name server replacements.
        if request.params.expected_source_server != self.client_shell_boot_id {
            return Err(io::Error::other("source server changed during selection"));
        }
        journal::reconcile_takeover(&target)?;
        let selected = self.group_selection(&request.params)?;
        let result = self.offer_group(request, exchange, &selected, reply, id).inspect_err(|error| {
            tracing::warn!(kind = ?error.kind(), os = ?error.raw_os_error(), "group takeover source failed");
        });
        if !matches!(result, Ok(true)) {
            for member in &selected {
                if let Some(runtime) = self.app.terminal_runtimes.get(&member.id) {
                    runtime.set_handoff_reader_paused(false);
                }
            }
            result?;
            return Ok(String::new());
        }
        // The journal has already retired the entire source checkpoint.
        // Do not permit a shutdown save of a partially retired layout.
        for member in selected {
            if let Some(target) = member.bound {
                self.app.background_agent(String::new(), target);
            }
            self.shutdown_terminal_stream_clients(
                member.id.as_str(),
                "terminal transferred".into(),
            );
            if let Some(runtime) = self.app.terminal_runtimes.remove(&member.id) {
                runtime.preserve_for_handoff();
            }
            if !self.app.retire_pool_runtime(member.event) {
                self.suspend_takeover();
                return Err(io::Error::other("source group retirement failed"));
            }
        }
        Ok(String::new())
    }

    fn offer_group(
        &mut self,
        request: GroupRequest,
        exchange: &Exchange,
        selected: &[Selected],
        reply: &Sender<String>,
        id: &str,
    ) -> io::Result<bool> {
        for member in selected {
            self.app
                .terminal_runtimes
                .get(&member.id)
                .ok_or(io::ErrorKind::NotFound)?
                .pause_handoff_reader(Duration::from_secs(2))?;
        }
        let mut source = self.takeover_checkpoint()?;
        let mut offer = GroupOffer::shape(&source, &request.params)?;
        let mut owners = Vec::new();
        for member in selected {
            let item = layout::extract_member(&mut source, &member.id)?;
            #[cfg(unix)]
            let item = {
                let mut item = item;
                item.state.initial_history_ansi = self
                    .app
                    .terminal_runtimes
                    .get(&member.id)
                    .ok_or(io::ErrorKind::NotFound)?
                    .handoff_history_ansi();
                item
            };
            let status = item.ticket.inspect()?;
            if status.owner.is_none()
                || status.exit.is_some()
                || status.generation != item.ticket.generation
                || !(status.retained..=status.end).contains(&item.ticket.cursor)
            {
                return Err(io::Error::other("source group member changed"));
            }
            owners.push(status.owner);
            offer.members.push(item);
        }
        if !source.supervisors.is_empty() {
            reattach::validate_mapping(&source)?;
        }
        if request.params.terminal_id.is_some() {
            let raw = offer
                .members
                .first()
                .ok_or(io::ErrorKind::InvalidData)?
                .state
                .pane_id;
            let custom_name = offer.tabs.pop().and_then(|tab| tab.custom_name);
            offer.tabs.push(TabSnapshot {
                custom_name,
                layout: LayoutSnapshot::Pane(raw),
                panes: HashMap::new(),
                focused: Some(raw),
                root_pane: Some(raw),
                zoomed: false,
            });
        }
        journal::write(&exchange.file("offer"), &offer)?;
        reply
            .send(ok(id.to_owned())?)
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        let ready: Ready = self.wait_for_ready(exchange, "group")?;
        if ready.connections.len() != selected.len()
            || request
                .params
                .workspace_id
                .as_ref()
                .is_some_and(|id| *id != ready.workspace)
        {
            return Err(io::Error::other("group reservation changed"));
        }
        let mut members = selected
            .iter()
            .zip(&offer.members)
            .zip(&ready.connections)
            .map(|((item, offer), connection)| journal::Member {
                terminal: item.id.clone(),
                ticket: offer.ticket.clone(),
                connection: *connection,
            });
        let first = members.next().ok_or(io::ErrorKind::InvalidData)?;
        let mut decision = journal::Decision {
            progress: Default::default(),
            request: Reservation {
                boot: request.boot,
                transaction: request.transaction,
                source: request.params.from,
                target: request.target,
                workspace: ready.workspace,
                terminal: first.terminal,
            },
            source,
            target: ready.manifest,
            ticket: first.ticket,
            connection: journal::Connections::Group {
                first: first.connection,
                rest: members.collect(),
            },
        };
        if let Err(error) = decision.prepare() {
            if decision.published() {
                self.suspend_takeover();
            }
            return Err(error);
        }
        fault("takeover_before_transfer", 85);
        for (member, connection) in selected.iter().zip(ready.connections) {
            let transfer = self
                .app
                .terminal_runtimes
                .get(&member.id)
                .and_then(TerminalRuntime::supervisor)
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))
                .and_then(|link| link.transfer(connection));
            if let Err(error) = transfer {
                tracing::warn!(kind = ?error.kind(), "group takeover needs host reconciliation");
                break;
            }
            fault("group_after_first_transfer", 89);
        }
        fault("takeover_after_transfer", 86);
        let committed = decision
            .committed()
            .inspect_err(|_| self.suspend_takeover())?;
        decision
            .finish(committed)
            .inspect_err(|_| self.suspend_takeover())?;
        if !committed
            && !offer.members.iter().zip(owners).all(|(item, owner)| {
                item.ticket.inspect().is_ok_and(|s| {
                    s.owner == owner && s.generation == item.ticket.generation && s.exit.is_none()
                })
            })
        {
            self.suspend_takeover();
        }
        Ok(committed)
    }
}

impl GroupOffer {
    fn shape(source: &HandoffManifest, params: &GroupTakeoverParams) -> io::Result<Self> {
        let mut offer = Self {
            name: None,
            identity_cwd: None,
            active: 0,
            tabs: Vec::new(),
            members: Vec::new(),
        };
        for ws in &source.snapshot.workspaces {
            let Some(id) = &ws.id else { continue };
            let whole = params.source_workspace_id.as_ref() == Some(id);
            for (number, tab) in ws.public_tab_numbers.iter().zip(&ws.tabs) {
                let selected = match (&params.terminal_id, &params.tab_id) {
                    (Some(tid), _) => tab.panes.values().any(|pane| {
                        pane.terminal_id
                            .as_ref()
                            .is_some_and(|id| id.as_str() == tid)
                    }),
                    (_, Some(tab_id)) => {
                        *tab_id == crate::workspace::public_tab_id_for_number(id, *number)
                    }
                    _ => whole,
                };
                if !selected {
                    continue;
                }
                if whole {
                    offer.name = ws.custom_name.clone();
                    offer.identity_cwd = Some(ws.identity_cwd.clone());
                    offer.active = ws.active_tab;
                }
                offer.tabs.push(TabSnapshot {
                    layout: serde_json::from_value(serde_json::to_value(&tab.layout)?)?,
                    panes: HashMap::new(),
                    custom_name: tab.custom_name.clone(),
                    focused: tab.focused,
                    root_pane: tab.root_pane,
                    zoomed: tab.zoomed,
                });
            }
        }
        Ok(offer)
    }
}
