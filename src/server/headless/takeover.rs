//! Cross-session handoff. Both event loops reserve their layouts until the
//! source releases the home coordinator. Only private files carry PTY data.
use super::*;
use crate::api::client::{parse_response_value, ApiClient, ConnectionTarget};
use crate::api::schema::{
    AgentAttachParams, AgentExportParams, AgentTakeoverParams, EmptyParams, ErrorBody,
    ErrorResponse, Method, PaneTarget, Request, ResponseResult, SuccessResponse,
};
use crate::handoff_runtime::{HandoffRuntimeState, ImportedHandoffRuntime};
use crate::persist::snapshot::PaneSnapshot;
use crate::platform::pty_supervisor::runtime::{self, Ticket};
use crate::server::{batch, handoff::HandoffManifest, registration};
use crate::session;
use crate::terminal::{TerminalId, TerminalRuntime};
use serde::{Deserialize, Serialize};

mod group;
mod journal;
mod layout;
mod source;
pub(in crate::server) use journal::reconcile_takeover;

#[derive(Clone, Serialize, Deserialize)]
struct Reservation {
    boot: String,
    transaction: String,
    source: String,
    target: String,
    terminal: TerminalId,
    workspace: String,
}

impl Reservation {
    fn source_api(&self) -> io::Result<PathBuf> {
        socket(&self.source)
    }

    fn target_api(&self) -> io::Result<PathBuf> {
        socket(&self.target)
    }
}

fn socket(name: &str) -> io::Result<PathBuf> {
    let session = session::parse_target_name(name).map_err(io::Error::other)?;
    crate::cli::stop_all::raw_session_paths(session.as_deref())
        .map(|(api, _)| api)
        .map_err(io::Error::other)
}

#[derive(Serialize, Deserialize)]
struct Offer {
    ticket: Ticket,
    pane: PaneSnapshot,
    state: HandoffRuntimeState,
}

// No request-controlled path components. A source never accepts a ticket
// or a destination connection number supplied on the JSON socket.
struct Exchange(String);

impl Exchange {
    fn new(token: String) -> io::Result<Self> {
        if token.len() != 53
            || !token
                .strip_prefix("term_")
                .is_some_and(|value| value.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self(token))
    }

    fn file(&self, kind: &str) -> String {
        format!("takeover-{}-{kind}", self.0)
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        for name in ["request", "group", "offer", "ready"] {
            let _ = journal::remove(&self.file(name));
        }
    }
}

fn ok(id: String) -> io::Result<String> {
    Ok(serde_json::to_string(&SuccessResponse {
        id,
        result: ResponseResult::Ok {},
    })?)
}

fn call(client: &ApiClient, method: Method) -> io::Result<()> {
    let request = Request {
        id: "takeover".into(),
        method,
    };
    // Named pipes may not implement a receive timeout. In particular,
    // opposing takeovers must never make the two event loops wait forever.
    let client = client.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let timeout = Duration::from_secs(10);
    crate::thread_spawn::spawn_named("herdr-takeover", move || {
        let _ = tx.send(client.request_value_with_timeout(&request, timeout));
    })?;
    let response = rx
        .recv_timeout(timeout)
        .map_err(|_| io::ErrorKind::TimedOut)?
        .and_then(parse_response_value)
        .map_err(io::Error::other)?;
    if response.id != "takeover" || !matches!(response.result, ResponseResult::Ok {}) {
        return Err(io::Error::other("incompatible takeover peer"));
    }
    Ok(())
}

impl HeadlessServer {
    pub(super) fn handle_takeover(&mut self, msg: api::ApiRequestMessage) -> bool {
        let id = msg.request.id;
        let probe = matches!(&msg.request.method, Method::AgentTakeoverProbe(_));
        let result = self.server_stop.reserve().and_then(|()| {
            let result = self
                .takeover_available()
                .and_then(|()| match msg.request.method {
                    Method::AgentTakeoverProbe(_) => ok(id.clone()),
                    Method::AgentTakeover(params) => self.import_terminal(id.clone(), params),
                    Method::GroupTakeover(params) => self.import_group(id.clone(), params),
                    Method::AgentExport(params) => {
                        self.export_terminal(params, &msg.respond_to, &id)
                    }
                    _ => Err(io::ErrorKind::Unsupported.into()),
                });
            self.server_stop.cancel_reservation();
            result
        });
        let response = result.unwrap_or_else(|err| {
            serde_json::to_string(&ErrorResponse {
                id,
                error: ErrorBody {
                    code: "takeover_failed".into(),
                    message: err.to_string(),
                },
            })
            .unwrap_or_default()
        });
        if !response.is_empty() {
            let _ = msg.respond_to.send(response);
        }
        !probe
    }

    // An ambiguous post-commit failure must not let an ordinary shutdown
    // overwrite the journal or terminate any surviving child.
    fn suspend_takeover(&mut self) {
        self.handoff_in_progress = true;
        for (_, runtime) in self.app.terminal_runtimes.drain_for_handoff() {
            runtime.preserve_for_handoff();
        }
        self.finish_live_handoff_shutdown();
        self.should_quit.store(true, Ordering::Release);
    }

    fn takeover_available(&self) -> io::Result<()> {
        let name = session::active_name();
        if !runtime::enabled()
            || api::socket_path() != session::api_socket_path_for(name.as_deref())
            || client_socket_path() != session::client_socket_path_for(name.as_deref())
            || self.handoff_in_progress
            || self.app.state.should_quit
            || self.server_stop.is_requested()
            || self.host_shutdown_requested()
        {
            return Err(io::Error::other(
                "takeover requires a running supervised session with standard sockets",
            ));
        }
        Ok(())
    }

    fn takeover_checkpoint(&mut self) -> io::Result<HandoffManifest> {
        let dir = session::data_dir();
        std::fs::create_dir_all(&dir)?;
        crate::platform::workspace_files::upload::directory(&dir)?;
        let path = dir.join("session.json");
        if std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
            return Err(io::Error::other("takeover requires a regular session file"));
        }
        let manifest = match self.write_supervisors(self.recovered_batch.clone(), false)? {
            Some(manifest) => manifest,
            None => {
                // The target workspace may contain only dormant panes.
                let mut empty = crate::server::handoff::manifest_for(
                    self.app.capture_session_snapshot(),
                    Vec::new(),
                    None,
                    None,
                    self.api_window_title.clone(),
                    self.host_shutdown_intent.get(),
                );
                empty.version = reattach::VERSION;
                empty.recovery = Some(self.recovery_mapping(self.recovered_batch.clone(), false)?);
                empty
            }
        };
        self.app.save_for_handoff(&manifest.snapshot)?;
        Ok(manifest)
    }

    fn import_terminal(&mut self, id: String, params: AgentTakeoverParams) -> io::Result<String> {
        let source = socket(&params.from)?;
        if source == api::socket_path()
            || self
                .app
                .state
                .terminals
                .contains_key(params.terminal_id.as_str())
            || !self
                .app
                .state
                .workspaces
                .iter()
                .any(|ws| ws.id == params.workspace_id)
        {
            return Err(io::Error::other(
                "invalid source, duplicate terminal or missing target workspace",
            ));
        }
        let terminal: TerminalId =
            serde_json::from_value(serde_json::Value::String(params.terminal_id))?;
        if !terminal.valid() {
            return Err(io::Error::other("expected a terminal ID"));
        }
        let client = ApiClient::for_target(ConnectionTarget::SocketPath(source));
        call(&client, Method::AgentTakeoverProbe(EmptyParams::default()))
            .map_err(|e| io::Error::other(format!("source takeover v1 unavailable: {e}")))?;
        let mut manifest = self.takeover_checkpoint()?;
        let wait_for_source = batch::takeover_waiter()?;
        let exchange = Exchange::new(TerminalId::alloc().to_string())?;
        let request = Reservation {
            boot: batch::boot_id()?,
            transaction: exchange.0.clone(),
            source: params.from,
            target: session::active_name().unwrap_or_else(|| session::DEFAULT_SESSION_NAME.into()),
            terminal,
            workspace: params.workspace_id,
        };
        journal::write(&exchange.file("request"), &request)?;
        call(
            &client,
            Method::AgentExport(AgentExportParams {
                transaction: exchange.0.clone(),
            }),
        )?;
        let mut offer: Offer = journal::read(&exchange.file("offer"))?;
        let tid = request.terminal;
        let (state, mut imported, connection) = self.stage_offer(&mut offer, &tid)?;
        let ticket = offer.ticket.clone();
        let link = imported.supervisor().ok_or(io::ErrorKind::NotConnected)?;
        layout::mount(&mut manifest, &request.workspace, &tid, offer)?;
        self.takeover_available()?;
        journal::ready(&exchange, &(connection, manifest))?;
        #[cfg(debug_assertions)]
        if std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("takeover_after_ready")
        {
            std::process::exit(88);
        }
        // The source holds this lock from before the offer through transfer.
        // If it was killed, acquiring the lock first reconciles the journal.
        let _guard = wait_for_source().inspect_err(|_| self.suspend_takeover())?;
        let status = ticket.inspect().inspect_err(|_| self.suspend_takeover())?;
        if status.owner != Some(connection)
            || ticket.generation.checked_add(1) != Some(status.generation)
        {
            if status.generation != ticket.generation {
                self.suspend_takeover();
            }
            return Err(io::Error::other(format!(
                "source did not confirm this standby connection (generation {} -> {}, controller {})",
                ticket.generation,
                status.generation,
                match status.owner {
                    None => "disconnected",
                    Some(peer) if peer == connection => "standby",
                    Some(_) => "other",
                }
            )));
        }
        #[cfg(debug_assertions)]
        if std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("takeover_before_claim")
        {
            std::process::exit(87);
        }
        link.claim().inspect_err(|_| self.suspend_takeover())?;
        imported.assume_handoff_ownership();
        self.app.state.terminals.insert(tid.clone(), state);
        self.app.terminal_runtimes.insert(tid.clone(), imported);
        // As in group import, install the owned link before a fallible bind
        // so a failed callback cannot drop the newly committed child.
        let callbacks = self
            .app
            .terminal_runtimes
            .get(&tid)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))
            .and_then(|runtime| {
                runtime
                    .supervisor()
                    .ok_or(io::ErrorKind::NotConnected)?
                    .bind_callbacks()?;
                runtime.set_handoff_reader_paused(false);
                Ok(())
            });
        if let Err(error) = callbacks {
            self.suspend_takeover();
            return Err(io::Error::other(format!(
                "terminal transferred, callback binding failed: {error}"
            )));
        }
        self.app
            .register_pool_runtime(&tid, None)
            .inspect_err(|_| self.suspend_takeover())?;
        self.app.sync_agent_metadata_deadline();
        let response = self.app.attach_agent(
            id,
            AgentAttachParams {
                terminal_id: tid.to_string(),
                workspace_id: request.workspace,
            },
        );
        if !matches!(
            serde_json::from_str::<SuccessResponse>(&response),
            Ok(SuccessResponse {
                result: ResponseResult::PaneInfo { .. },
                ..
            })
        ) {
            self.suspend_takeover();
            return Err(io::Error::other(
                "terminal transferred, target attachment failed",
            ));
        }
        self.takeover_checkpoint()
            .inspect_err(|_| self.suspend_takeover())
            .map_err(|e| {
                io::Error::other(format!(
                    "terminal transferred, target checkpoint refresh failed: {e}"
                ))
            })?;
        Ok(response)
    }

    fn stage_offer(
        &self,
        offer: &mut Offer,
        tid: &TerminalId,
    ) -> io::Result<(crate::terminal::TerminalState, TerminalRuntime, u64)> {
        if offer.pane.terminal_id.as_ref() != Some(tid)
            || !offer.ticket.supports_callbacks()
            || offer.state.child_pid != offer.ticket.pid
        {
            return Err(io::Error::other(
                "invalid terminal identity or incompatible callback route",
            ));
        }
        let mut state = offer.pane.pool_terminal(tid.clone());
        if let Some(agent) = offer.state.agent_state.clone() {
            state.restore_handoff_agent_state(agent);
        }
        if let Some(program) = offer.state.program_status.clone() {
            state.restore_handoff_program_status(program);
        }
        offer.state.pane_id = crate::layout::PaneId::alloc().raw();
        let ticket = offer.ticket.clone();
        let import = ImportedHandoffRuntime {
            state: offer.state.clone(),
            master_fd: runtime::stage(ticket.clone(), None)?,
        };
        let app = &self.app;
        let imported = TerminalRuntime::from_handoff_fd(
            import,
            app.state.pane_scrollback_limit_bytes,
            app.state.host_terminal_theme,
            None,
            app.event_tx.clone(),
            app.render_notify.clone(),
            app.render_dirty.clone(),
        )?;
        imported.sync_detection_authority(&state);
        let link = imported.supervisor().ok_or(io::ErrorKind::NotConnected)?;
        let (pid, connection) = link.standby()?;
        if pid != ticket.pid {
            return Err(io::Error::other("standby controller identity mismatch"));
        }
        Ok((state, imported, connection))
    }
}
