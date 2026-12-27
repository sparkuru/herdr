use super::*;
use crate::layout::{Node, TileLayout};
use crate::pane::PaneState;
use crate::persist::{DirectionSnapshot, WorkspaceSnapshot};
use crate::terminal::TerminalState;
use ratatui::layout::Direction;

struct Standby {
    ticket: Ticket,
    connection: u64,
    state: TerminalState,
    runtime: TerminalRuntime,
}

struct Destination {
    index: usize,
    active: usize,
    workspace: Option<Workspace>,
    tabs: Vec<Tab>,
    members: Vec<Standby>,
}

impl HeadlessServer {
    pub(in crate::server::headless::takeover) fn import_group(
        &mut self,
        id: String,
        params: GroupTakeoverParams,
    ) -> io::Result<String> {
        let source = socket(&params.from)?;
        if source == api::socket_path() {
            return Err(io::Error::other("source and destination must differ"));
        }
        let index = params
            .workspace_id
            .as_ref()
            .map(|name| {
                self.app
                    .state
                    .workspaces
                    .iter()
                    .position(|ws| ws.id == *name)
                    .ok_or_else(|| io::Error::other("target workspace not found"))
            })
            .transpose()?;
        let client = ApiClient::for_target(ConnectionTarget::SocketPath(source));
        call(&client, Method::AgentTakeoverProbe(EmptyParams::default()))?;
        let mut manifest = self.takeover_checkpoint()?;
        let wait = batch::takeover_waiter()?;
        let exchange = Exchange::new(TerminalId::alloc().to_string())?;
        let request = GroupRequest {
            boot: batch::boot_id()?,
            transaction: exchange.0.clone(),
            target: session::active_name().unwrap_or_else(|| session::DEFAULT_SESSION_NAME.into()),
            params,
        };
        // No legacy request file exists. Older export handlers fail closed
        // before selecting or pausing a single terminal.
        journal::write(&exchange.file("group"), &request)?;
        call(
            &client,
            Method::AgentExport(AgentExportParams {
                transaction: exchange.0.clone(),
            }),
        )?;
        let offer: GroupOffer = journal::read(&exchange.file("offer"))?;
        let staged = self.stage_group(&mut manifest, offer, index)?;
        self.takeover_available()?;
        let ready = Ready {
            workspace: manifest.snapshot.workspaces[staged.index]
                .id
                .clone()
                .ok_or(io::ErrorKind::InvalidData)?,
            connections: staged
                .members
                .iter()
                .map(|member| member.connection)
                .collect(),
            manifest,
        };
        journal::ready(&exchange, &ready)?;
        fault("takeover_after_ready", 88);
        let _guard = wait().inspect_err(|_| self.suspend_takeover())?;
        // Reconciliation may have retired an exited standby. Decide from
        // the fenced checkpoint before contacting any potentially dead host.
        if !staged
            .published()
            .inspect_err(|_| self.suspend_takeover())?
        {
            // Disconnect any promoted standby before releasing the lock to
            // a restarting source that will claim the repaired generation.
            drop(staged);
            return Err(io::Error::other("group transfer rolled back to source"));
        }
        fault("takeover_before_claim", 87);
        self.publish_group(staged, id)
            .inspect_err(|_| self.suspend_takeover())
    }

    fn stage_group(
        &self,
        manifest: &mut HandoffManifest,
        mut offer: GroupOffer,
        index: Option<usize>,
    ) -> io::Result<Destination> {
        if offer.active >= offer.tabs.len() || offer.members.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut members = Vec::new();
        let mut ids = HashMap::new();
        let mut panes = HashMap::new();
        for mut item in offer.members {
            #[cfg(debug_assertions)]
            if members.len() == 1
                && std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref()
                    == Ok("group_second_standby")
            {
                return Err(io::Error::other("injected second group standby failure"));
            }
            let tid = item
                .pane
                .terminal_id
                .clone()
                .ok_or(io::ErrorKind::InvalidData)?;
            if self.app.state.terminals.contains_key(&tid)
                || self.app.terminal_runtimes.get(&tid).is_some()
            {
                return Err(io::Error::other("duplicate terminal in destination"));
            }
            let old = item.state.pane_id;
            let (state, runtime, connection) = self.stage_offer(&mut item, &tid)?;
            let raw = item.state.pane_id;
            if ids.insert(old, raw).is_some() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            members.push(Standby {
                ticket: item.ticket.clone(),
                connection,
                state,
                runtime,
            });
            panes.insert(raw, layout::bind(manifest, &tid, item)?);
        }
        let mut tabs = Vec::new();
        for tab in &mut offer.tabs {
            let layout = remap(&mut tab.layout, &ids)?;
            let resolve = |old: Option<u32>| {
                old.and_then(|id| ids.get(&id).copied())
                    .ok_or(io::ErrorKind::InvalidData)
            };
            let focus = resolve(tab.focused)?;
            let root = resolve(tab.root_pane)?;
            tab.focused = Some(focus);
            tab.root_pane = Some(root);
            let layout = TileLayout::from_saved(layout, PaneId::from_raw(focus));
            let mut live = HashMap::new();
            for pane in layout.pane_ids() {
                let saved = panes
                    .remove(&pane.raw())
                    .ok_or(io::ErrorKind::InvalidData)?;
                let tid = saved
                    .terminal_id
                    .clone()
                    .ok_or(io::ErrorKind::InvalidData)?;
                live.insert(pane, PaneState::new(tid));
                tab.panes.insert(pane.raw(), saved);
            }
            if !tab.panes.contains_key(&root) || !tab.panes.contains_key(&focus) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            tabs.push(Tab {
                custom_name: tab.custom_name.clone(),
                number: 0,
                root_pane: PaneId::from_raw(root),
                layout,
                panes: live,
                #[cfg(test)]
                runtimes: HashMap::new(),
                zoomed: tab.zoomed,
                events: self.app.event_tx.clone(),
                render_notify: self.app.render_notify.clone(),
                render_dirty: self.app.render_dirty.clone(),
            });
        }
        if !panes.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }

        let snapshot = &mut manifest.snapshot;
        let mut workspace = None;
        let index = match index {
            Some(index) => index,
            None => {
                let first = tabs.remove(0);
                let cwd = offer
                    .identity_cwd
                    .unwrap_or_else(|| offer.tabs[0].panes[&first.root_pane.raw()].cwd.clone());
                let ws = Workspace::from_existing_tab(offer.name, cwd, first);
                let index = snapshot.workspaces.len();
                snapshot.workspaces.push(WorkspaceSnapshot {
                    id: Some(ws.id.clone()),
                    state_nonce: Some(ws.state_identity.nonce),
                    custom_name: ws.custom_name.clone(),
                    identity_cwd: ws.identity_cwd.clone(),
                    worktree_space: None,
                    public_pane_numbers: HashMap::new(),
                    next_public_pane_number: 1,
                    public_tab_numbers: Vec::new(),
                    next_public_tab_number: 1,
                    tabs: Vec::new(),
                    active_tab: 0,
                });
                workspace = Some(ws);
                index
            }
        };
        let saved = snapshot
            .workspaces
            .get_mut(index)
            .ok_or(io::ErrorKind::InvalidData)?;
        saved.active_tab = saved.tabs.len() + offer.active;
        let live = workspace.iter().flat_map(|ws| &ws.tabs).chain(&tabs);
        for (tab, tree) in offer.tabs.into_iter().zip(live) {
            for pane in tree.layout.pane_ids() {
                saved
                    .public_pane_numbers
                    .insert(pane.raw(), saved.next_public_pane_number);
                saved.next_public_pane_number = saved
                    .next_public_pane_number
                    .checked_add(1)
                    .ok_or(io::ErrorKind::InvalidData)?;
            }
            saved.public_tab_numbers.push(saved.next_public_tab_number);
            saved.next_public_tab_number = saved
                .next_public_tab_number
                .checked_add(1)
                .ok_or(io::ErrorKind::InvalidData)?;
            saved.tabs.push(tab);
        }
        let active = saved.active_tab;
        snapshot.active = Some(index);
        snapshot.selected = index;
        reattach::validate_mapping(manifest)?;
        Ok(Destination {
            index,
            active,
            workspace,
            tabs,
            members,
        })
    }

    fn publish_group(&mut self, staged: Destination, id: String) -> io::Result<String> {
        for member in &staged.members {
            let link = member
                .runtime
                .supervisor()
                .ok_or(io::ErrorKind::NotConnected)?;
            link.claim()?;
            fault("group_after_first_claim", 90);
        }
        let app = &mut self.app;
        let w = staged.index;
        let t = staged.active;
        let created = staged.workspace.is_some();
        if let Some(ws) = staged.workspace {
            app.state.workspaces.push(ws);
        }
        let first_appended = app.state.workspaces[w].tabs.len();
        for tab in staged.tabs {
            app.state.workspaces[w].append_existing_tab(tab);
        }
        // Register every owned link before any fallible operation. On
        // failure suspend_takeover can then preserve them all together.
        let mut attached = Vec::with_capacity(staged.members.len());
        for mut member in staged.members {
            let tid = member.state.id.clone();
            app.state
                .remove_alias_shadowed_by_new_pane(member.runtime.event_source());
            member.runtime.assume_handoff_ownership();
            member
                .state
                .set_terminal_title(member.runtime.terminal_title());
            app.state.terminals.insert(tid.clone(), member.state);
            app.terminal_runtimes.insert(tid.clone(), member.runtime);
            attached.push(tid);
        }
        for tid in &attached {
            app.terminal_runtimes
                .get(tid)
                .and_then(TerminalRuntime::supervisor)
                .ok_or(io::ErrorKind::NotConnected)?
                .bind_callbacks()?;
        }
        for tid in attached {
            app.terminal_runtimes
                .get(&tid)
                .ok_or(io::ErrorKind::NotConnected)?
                .set_handoff_reader_paused(false);
        }
        app.state.switch_workspace_tab(w, t);
        app.state.mode = app::Mode::Terminal;
        app.sync_agent_metadata_deadline();
        let focused = app.state.workspaces[w].tabs[t].layout.focused();
        let pane_id = app
            .public_pane_id(w, focused)
            .ok_or(io::ErrorKind::InvalidData)?;
        self.takeover_checkpoint()?;
        if created {
            self.app.emit_workspace_open_events(w);
        }
        for tab in first_appended..self.app.state.workspaces[w].tabs.len() {
            self.app.emit_tab_created_events(w, tab);
        }
        Ok(self
            .app
            .handle_api_request_after_internal_events_drained(Request {
                id,
                method: Method::PaneGet(PaneTarget { pane_id }),
            }))
    }
}

fn remap(tree: &mut LayoutSnapshot, ids: &HashMap<u32, u32>) -> io::Result<Node> {
    Ok(match tree {
        LayoutSnapshot::Pane(raw) => {
            *raw = *ids.get(raw).ok_or(io::ErrorKind::InvalidData)?;
            Node::Pane(PaneId::from_raw(*raw))
        }
        LayoutSnapshot::Split {
            direction,
            ratio,
            first,
            second,
        } => Node::Split {
            direction: match direction {
                DirectionSnapshot::Horizontal => Direction::Horizontal,
                DirectionSnapshot::Vertical => Direction::Vertical,
            },
            ratio: *ratio,
            first: Box::new(remap(first, ids)?),
            second: Box::new(remap(second, ids)?),
        },
    })
}

impl Destination {
    fn published(&self) -> io::Result<bool> {
        let Some(bytes) = runtime::read_checkpoint(&api::socket_path())? else {
            return Ok(false);
        };
        let saved: HandoffManifest = serde_json::from_slice(&bytes)?;
        let recovery = saved.recovery.as_ref().ok_or(io::ErrorKind::InvalidData)?;
        let count = self
            .members
            .iter()
            .filter(|m| recovery.bindings.contains_key(&m.state.id))
            .count();
        if count == 0 {
            return Ok(false);
        }
        if count != self.members.len() {
            return Err(io::Error::other("incomplete group checkpoint"));
        }
        for member in &self.members {
            let raw = member.runtime.event_source().raw();
            let ticket = saved
                .supervisors
                .get(&raw)
                .ok_or(io::ErrorKind::InvalidData)?;
            let status = member.ticket.inspect()?;
            if recovery.bindings.get(&member.state.id) != Some(&Some(raw))
                || !ticket.same_host(&member.ticket)
                || ticket.generation != status.generation
                || status.owner != Some(member.connection)
                || member.ticket.generation.checked_add(1) != Some(status.generation)
                || status.exit.is_some()
            {
                return Err(io::Error::other("group standby ownership uncertain"));
            }
        }
        Ok(true)
    }
}
