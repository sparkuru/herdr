//! Mixed direct/supervised v3 sender state machine.
//!
//! Before disconnecting any client, the actual import child proves that it is a
//! v3-capable build over the private channel. The source then rechecks the
//! pane set and ownership, pauses every reader, and sends a v3 manifest with
//! descriptors only for direct panes. After commit it never resumes the old
//! readers; a missing or invalid acknowledgement is reconciled with durable
//! destination evidence and an independent supervisor probe before the source
//! is allowed to exit.
use super::*;
use crate::ipc::remove_socket_file_if_owned;
use crate::server::client_accept::reject_pending_client_connections;
use std::collections::HashMap;
use std::io;
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MIXED_RECONCILE_TIMEOUT: Duration = Duration::from_secs(5);

fn close_mixed_fds(fds: &mut Vec<std::os::fd::RawFd>) {
    for fd in fds.drain(..) {
        let _ = unsafe { libc::close(fd) };
    }
}

impl HeadlessServer {
    pub(super) fn perform_mixed_live_handoff_impl(
        &mut self,
        params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        let initial_plan = self.mixed_live_handoff_plan().map_err(|readiness| {
            io::Error::other(
                super::super::handoff_preflight::live_handoff_refusal_message(&readiness),
            )
        })?;
        tracing::info!("starting mixed v3 live handoff");
        let import_exe = params.import_exe.as_deref().map(PathBuf::from);
        let socket_path = crate::server::handoff::handoff_socket_path();
        let token = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let listener = crate::server::handoff::bind_listener(&socket_path)?;
        let mut import_child = match crate::server::handoff::spawn_handoff_import(
            import_exe.as_deref(),
            &socket_path,
            &token,
        ) {
            Ok(child) => child,
            Err(err) => {
                let _ = std::fs::remove_file(&socket_path);
                return Err(err);
            }
        };
        let child_pid = import_child.id();
        tracing::info!(
            pid = child_pid,
            socket = %socket_path.display(),
            "spawned mixed handoff import server"
        );

        let probe_result = crate::server::handoff::accept_mixed_import_probe(
            listener,
            &socket_path,
            &token,
            params.expected_protocol,
            params.expected_version.clone(),
        );
        let mut stream = match probe_result {
            Ok(stream) => stream,
            Err(err) => {
                crate::server::handoff::cleanup_failed_import_child(&mut import_child);
                let _ = std::fs::remove_file(&socket_path);
                return Err(io::Error::other(format!(
                    "mixed handoff target could not confirm v3 support before disconnect: {err}"
                )));
            }
        };

        // Recheck the exact pane set and ownership class after the target has
        // proven support, still before disconnecting or pausing any source.
        let recheck = (|| -> io::Result<()> {
            let current = self.mixed_live_handoff_plan().map_err(|readiness| {
                io::Error::other(
                    super::super::handoff_preflight::live_handoff_refusal_message(&readiness),
                )
            })?;
            if current.pane_by_terminal != initial_plan.pane_by_terminal
                || current.ownership_by_terminal != initial_plan.ownership_by_terminal
            {
                return Err(io::Error::other(
                    "live handoff pane set or ownership changed before disconnect",
                ));
            }
            self.verify_mixed_supervisor_ownership()
        })();
        if let Err(err) = recheck {
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            let _ = std::fs::remove_file(&socket_path);
            return Err(err);
        }

        self.handoff_in_progress = true;
        self.disconnect_all_clients_for_handoff();
        let _ = reject_pending_client_connections(&self.client_listener);

        let mut paused_terminal_ids = Vec::new();
        for terminal_id in initial_plan.pane_by_terminal.keys() {
            if let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) {
                paused_terminal_ids.push(terminal_id.clone());
                if let Err(err) = runtime.pause_handoff_reader(Duration::from_secs(2)) {
                    crate::server::handoff::cleanup_failed_import_child(&mut import_child);
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(err);
                }
            }
        }

        let snapshot = crate::persist::capture(
            &self.app.state.workspaces,
            &self.app.state.terminals,
            &self.app.terminal_runtimes,
            self.app.state.active,
            self.app.state.selected,
        );
        let mut handoff_entries = Vec::new();
        for (terminal_id, runtime) in self.app.terminal_runtimes.iter() {
            let Some(pane_id) = initial_plan.pane_by_terminal.get(terminal_id).copied() else {
                continue;
            };
            let mut handoff_runtime = runtime.handoff_runtime_state(pane_id);
            if let Some(terminal) = self.app.state.terminals.get(terminal_id) {
                handoff_runtime.agent_state = terminal.handoff_agent_state();
                handoff_runtime.program_status =
                    terminal.handoff_program_status(runtime.latest_program_status_report());
            }
            let has_agent_session = self
                .app
                .state
                .terminals
                .get(terminal_id)
                .is_some_and(|terminal| terminal.persisted_agent_session.is_some());
            if !has_agent_session {
                handoff_runtime.initial_history_ansi = runtime.handoff_history_ansi();
            }
            handoff_entries.push((terminal_id.clone(), handoff_runtime));
        }
        let panes = handoff_entries
            .iter()
            .map(|(_, runtime)| runtime.clone())
            .collect();
        let mut manifest = crate::server::handoff::manifest_for(
            snapshot,
            panes,
            params.expected_protocol,
            params.expected_version,
            self.api_window_title.clone(),
            self.host_shutdown_intent.get(),
        );
        manifest.version = super::super::reattach::MIXED_VERSION;
        for (terminal_id, state) in &handoff_entries {
            if let Some(link) = self
                .app
                .terminal_runtimes
                .get(terminal_id)
                .and_then(|runtime| runtime.supervisor())
            {
                let ticket = match link.ticket() {
                    Ok(ticket) => ticket,
                    Err(err) => {
                        crate::server::handoff::cleanup_failed_import_child(&mut import_child);
                        self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                        return Err(err);
                    }
                };
                manifest.supervisors.insert(state.pane_id, ticket);
            }
        }
        if let Err(err) = self.map_live_dormant(&mut manifest) {
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        let mut direct_fds = Vec::new();
        let duplicate_result = (|| {
            for (terminal_id, _) in &handoff_entries {
                let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) else {
                    continue;
                };
                if runtime.supervisor().is_some() {
                    continue;
                }
                direct_fds.push(runtime.duplicate_handoff_fd()?);
            }
            Ok::<(), io::Error>(())
        })();
        if let Err(err) = duplicate_result {
            close_mixed_fds(&mut direct_fds);
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        if let Err(err) = crate::server::handoff::send_manifest_and_wait_validated(
            &mut stream,
            &socket_path,
            &manifest,
        ) {
            close_mixed_fds(&mut direct_fds);
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }
        if let Err(err) =
            crate::server::handoff::send_fds_and_wait_restored(&mut stream, &direct_fds)
        {
            close_mixed_fds(&mut direct_fds);
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        if let Some(api_server) = &self.api_server {
            let _ = api_server.remove_socket_file_if_owned();
        } else {
            let _ = std::fs::remove_file(crate::api::socket_path());
        }
        let _ = remove_socket_file_if_owned(&self.client_socket_path, &self.client_socket_identity);

        let ready = crate::server::handoff::wait_ready(&mut stream).and_then(|()| {
            let line = crate::server::handoff::read_line_unbuffered(&mut stream)?;
            let targets: HashMap<u32, u64> =
                serde_json::from_str(&line).map_err(io::Error::other)?;
            for ticket in manifest.supervisors.values() {
                if !targets.contains_key(&ticket.pid) {
                    return Err(io::Error::other("missing supervisor handoff target"));
                }
                let status = ticket.inspect()?;
                if status.pid != ticket.pid
                    || status.owner.is_none()
                    || status.generation != ticket.generation
                    || status.exit.is_some()
                {
                    return Err(io::Error::other("invalid supervisor handoff target"));
                }
            }
            Ok(targets)
        });
        let targets = match ready {
            Ok(targets) => targets,
            Err(err) => {
                close_mixed_fds(&mut direct_fds);
                crate::server::handoff::cleanup_failed_import_child(&mut import_child);
                match self.wait_then_restore_public_sockets_after_failed_handoff() {
                    Ok(()) => {
                        self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    }
                    Err(restore_err) => {
                        self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                        return Err(io::Error::other(format!(
                            "handoff replacement server did not become ready: {err}; old server could not restore public sockets: {restore_err}"
                        )));
                    }
                }
                return Err(io::Error::other(format!(
                    "handoff replacement server did not become ready: {err}"
                )));
            }
        };

        // From this point on a failed write is not evidence that commit was
        // not delivered. Never roll back or unpause source readers.
        let commit_result = crate::server::handoff::report_committed(&mut stream);

        // Release source control only after commit was attempted. Direct
        // actors stop reading here, but the duplicated direct descriptors stay
        // open while confirmation or independent reconciliation is pending.
        self.transfer_and_release_mixed_runtimes(&initial_plan, &manifest, &targets);

        let ack_confirmed = commit_result.is_ok()
            && crate::server::handoff::wait_mixed_owned(&mut stream).is_some_and(|ack| {
                crate::server::handoff::ack_matches_manifest(&ack, &token, &manifest)
            });
        let reconciled = ack_confirmed
            || self.reconcile_mixed_commit(
                &mut import_child,
                &token,
                &manifest,
                &targets,
                MIXED_RECONCILE_TIMEOUT,
            );
        if reconciled {
            close_mixed_fds(&mut direct_fds);
            crate::server::handoff::remove_mixed_commit_record(&token);
            crate::server::handoff::remove_mixed_pending_state(&token);
            tracing::info!(pid = child_pid, "mixed live handoff confirmed");
            return Ok(());
        }

        // Evidence is insufficient. Keep the owned direct descriptors alive,
        // disable persistence, and let the main loop stay isolated while a
        // background monitor keeps checking complete destination evidence.
        self.app.policy.persist_session = false;
        self.handoff_in_progress = true;
        let reason = match commit_result {
            Ok(()) => "handoff commit confirmation was lost and could not be verified".to_owned(),
            Err(err) => format!("handoff commit result was ambiguous: {err}"),
        };
        let panes = crate::server::handoff::manifest_pane_identities(&manifest);
        let pending = crate::server::handoff::MixedPendingState {
            handoff: token.clone(),
            source_pid: std::process::id(),
            reason: reason.clone(),
            panes: panes.clone(),
        };
        if let Err(err) = crate::server::handoff::write_mixed_pending_state(&pending) {
            tracing::warn!(%err, "could not persist mixed handoff pending state");
        }
        let owned_fds = direct_fds
            .drain(..)
            .map(|fd| unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
            .collect::<Vec<_>>();
        let tickets = manifest.supervisors.values().cloned().collect::<Vec<_>>();
        self.pending_mixed_handoff = Some(crate::server::handoff::MixedHandoffIsolation::start(
            token, child_pid, panes, tickets, targets, owned_fds,
        ));
        Err(io::Error::other(format!(
            "handoff completion is unconfirmed: {reason}; source remains isolated and the import server was left running"
        )))
    }

    pub(in crate::server::headless) fn poll_mixed_handoff_isolation(&mut self) -> bool {
        let resolved = match self.pending_mixed_handoff.as_ref() {
            None => return false,
            Some(pending) => pending.is_resolved(),
        };
        if resolved {
            self.pending_mixed_handoff = None;
            self.finish_live_handoff_shutdown();
        } else {
            self.app.policy.persist_session = false;
            self.handoff_in_progress = true;
        }
        true
    }

    fn verify_mixed_supervisor_ownership(&self) -> io::Result<()> {
        for runtime in self.app.terminal_runtimes.values() {
            let Some(link) = runtime.supervisor() else {
                continue;
            };
            let ticket = link.ticket()?;
            let status = ticket.inspect()?;
            if status.pid != ticket.pid
                || status.generation != ticket.generation
                || status.owner.is_none()
                || status.exit.is_some()
            {
                return Err(io::Error::other(
                    "supervisor ownership changed before mixed handoff",
                ));
            }
        }
        Ok(())
    }

    fn transfer_and_release_mixed_runtimes(
        &mut self,
        plan: &super::super::handoff_preflight::LiveHandoffPlan,
        manifest: &crate::server::handoff::HandoffManifest,
        targets: &HashMap<u32, u64>,
    ) {
        for (terminal_id, runtime) in self.app.terminal_runtimes.drain_for_handoff() {
            let Some(pane_id) = plan.pane_by_terminal.get(&terminal_id).copied() else {
                continue;
            };
            tracing::debug!(terminal = %terminal_id, "preserving pane runtime for mixed handoff");
            if let Some(link) = runtime.supervisor() {
                if let Some(ticket) = manifest.supervisors.get(&pane_id) {
                    if let Some(target) = targets.get(&ticket.pid).copied() {
                        if let Err(err) = link.transfer(target) {
                            let reconciled = ticket.inspect().is_ok_and(|status| {
                                status.pid == ticket.pid
                                    && ticket.generation.checked_add(1) == Some(status.generation)
                                    && status.owner == Some(target)
                                    && status.exit.is_none()
                            });
                            if !reconciled {
                                tracing::warn!(
                                    %err,
                                    pid = ticket.pid,
                                    "committed supervisor transfer failed; destination must reconcile ownership"
                                );
                            }
                        }
                    } else {
                        tracing::warn!(
                            pid = ticket.pid,
                            "committed transfer missing supervisor target"
                        );
                    }
                }
            }
            runtime.preserve_for_handoff();
        }
    }

    fn reconcile_mixed_commit(
        &mut self,
        child: &mut std::process::Child,
        token: &str,
        manifest: &crate::server::handoff::HandoffManifest,
        targets: &HashMap<u32, u64>,
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let child_alive = matches!(child.try_wait(), Ok(None));
            if child_alive {
                let record_ok = crate::server::handoff::read_mixed_commit_record(token)
                    .ok()
                    .flatten()
                    .is_some_and(|record| {
                        crate::server::handoff::commit_record_matches(
                            &record,
                            token,
                            child.id(),
                            manifest,
                        )
                    });
                if record_ok && self.mixed_supervisors_transferred(manifest, targets) {
                    return true;
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn mixed_supervisors_transferred(
        &self,
        manifest: &crate::server::handoff::HandoffManifest,
        targets: &HashMap<u32, u64>,
    ) -> bool {
        for ticket in manifest.supervisors.values() {
            let Some(target) = targets.get(&ticket.pid).copied() else {
                return false;
            };
            let confirmed = ticket.inspect().is_ok_and(|status| {
                status.pid == ticket.pid
                    && ticket.generation.checked_add(1) == Some(status.generation)
                    && status.owner == Some(target)
                    && status.exit.is_none()
            });
            if !confirmed {
                return false;
            }
        }
        true
    }
}
