use super::*;

#[cfg(all(unix, herdr_pty_supervisor))]
mod mixed;

const LIVE_HANDOFF_RESPONSE_WRITE_TIMEOUT: Duration = Duration::from_secs(6);

pub(super) fn wait_for_live_handoff_response_write(
    response_write_complete: Option<std::sync::mpsc::Receiver<()>>,
) {
    let Some(response_write_complete) = response_write_complete else {
        return;
    };

    match response_write_complete.recv_timeout(LIVE_HANDOFF_RESPONSE_WRITE_TIMEOUT) {
        Ok(()) => {}
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            warn!("timed out waiting for live handoff response write; old server exiting");
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            warn!("live handoff response writer disconnected; old server exiting");
        }
    }
}

impl HeadlessServer {
    #[cfg(unix)]
    pub(super) fn perform_live_handoff(
        &mut self,
        params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        // Recompute readiness on the execution path before binding a private
        // socket, disconnecting clients or pausing readers. A query result is
        // only an observation; the sender stays authoritative here.
        let plan = self.live_handoff_plan().map_err(|readiness| {
            io::Error::other(super::handoff_preflight::live_handoff_refusal_message(
                &readiness,
            ))
        })?;
        let pane_by_terminal = plan.pane_by_terminal;
        info!("starting live handoff");
        let import_exe = params.import_exe.as_deref().map(std::path::PathBuf::from);
        let socket_path = crate::server::handoff::handoff_socket_path();
        let token = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let listener = match crate::server::handoff::bind_listener(&socket_path) {
            Ok(listener) => listener,
            Err(err) => {
                self.handoff_in_progress = false;
                return Err(err);
            }
        };

        self.handoff_in_progress = true;
        self.disconnect_all_clients_for_handoff();
        let _ = reject_pending_client_connections(&self.client_listener);

        let mut paused_terminal_ids = Vec::new();
        for terminal_id in pane_by_terminal.keys() {
            if let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) {
                if let Err(err) = runtime.pause_handoff_reader(Duration::from_secs(2)) {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(err);
                }
                paused_terminal_ids.push(terminal_id.clone());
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
            let Some(pane_id) = pane_by_terminal.get(terminal_id).copied() else {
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
        let manifest = crate::server::handoff::manifest_for(
            snapshot,
            panes,
            params.expected_protocol,
            params.expected_version,
            self.api_window_title.clone(),
            self.host_shutdown_intent.get(),
        );
        #[cfg(herdr_pty_supervisor)]
        let manifest = {
            let mut manifest = manifest;
            for (terminal_id, state) in &handoff_entries {
                if let Some(link) = self
                    .app
                    .terminal_runtimes
                    .get(terminal_id)
                    .and_then(|r| r.supervisor())
                {
                    let ticket = match link.ticket() {
                        Ok(ticket) => ticket,
                        Err(err) => {
                            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                            return Err(err);
                        }
                    };
                    manifest.supervisors.insert(state.pane_id, ticket);
                }
            }
            if !manifest.supervisors.is_empty() {
                if manifest.supervisors.len() != handoff_entries.len() {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(io::Error::other("mixed PTY handoff is unavailable"));
                }
                manifest.version = reattach::VERSION;
                if let Err(err) = self.map_live_dormant(&mut manifest) {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(err);
                }
            }
            manifest
        };
        let mut import_child = match crate::server::handoff::spawn_handoff_import(
            import_exe.as_deref(),
            &socket_path,
            &token,
        ) {
            Ok(child) => child,
            Err(err) => {
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(err);
            }
        };
        let child_pid = import_child.id();
        info!(pid = child_pid, socket = %socket_path.display(), "spawned handoff import server");

        let mut fds = Vec::new();
        let duplicate_result = (|| {
            for (terminal_id, _) in &handoff_entries {
                let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) else {
                    continue;
                };
                #[cfg(herdr_pty_supervisor)]
                if runtime.supervisor().is_some() {
                    continue;
                }
                fds.push(runtime.duplicate_handoff_fd()?);
            }
            Ok::<(), io::Error>(())
        })();
        if let Err(err) = duplicate_result {
            for fd in fds {
                let _ = unsafe { libc::close(fd) };
            }
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        let mut stream = match crate::server::handoff::accept_and_validate_on(
            listener,
            &socket_path,
            &token,
            &manifest,
        ) {
            Ok(stream) => stream,
            Err(err) => {
                for fd in fds {
                    let _ = unsafe { libc::close(fd) };
                }
                crate::server::handoff::cleanup_failed_import_child(&mut import_child);
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(err);
            }
        };

        let send_result = crate::server::handoff::send_fds_and_wait_restored(&mut stream, &fds);
        for fd in fds {
            let _ = unsafe { libc::close(fd) };
        }
        if let Err(err) = send_result {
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
        #[cfg(herdr_pty_supervisor)]
        let mut targets = HashMap::<u32, u64>::new();
        let ready = crate::server::handoff::wait_ready(&mut stream);
        #[cfg(herdr_pty_supervisor)]
        let ready = ready.and_then(|()| {
            if manifest.version == reattach::VERSION {
                let line = crate::server::handoff::read_line_unbuffered(&mut stream)?;
                targets = serde_json::from_str(&line).map_err(io::Error::other)?;
                for ticket in manifest.supervisors.values() {
                    let status = ticket.inspect()?;
                    if !targets.contains_key(&ticket.pid)
                        || status.owner.is_none()
                        || status.generation != ticket.generation
                    {
                        return Err(io::Error::other("invalid supervisor handoff target"));
                    }
                }
            }
            Ok(())
        });
        if let Err(err) = ready {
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
        if let Err(err) = crate::server::handoff::report_committed(&mut stream) {
            crate::server::handoff::cleanup_failed_import_child(&mut import_child);
            match self.wait_then_restore_public_sockets_after_failed_handoff() {
                Ok(()) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                }
                Err(restore_err) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(io::Error::other(format!(
                        "handoff replacement server was ready, but commit failed: {err}; old server could not restore public sockets: {restore_err}"
                    )));
                }
            }
            return Err(err);
        }

        for (terminal_id, runtime) in self.app.terminal_runtimes.drain_for_handoff() {
            if !pane_by_terminal.contains_key(&terminal_id) {
                continue;
            }
            debug!(terminal = %terminal_id, "preserving pane runtime for handoff");
            #[cfg(herdr_pty_supervisor)]
            if let Some(link) = runtime.supervisor() {
                if let Some(target) = runtime.child_pid().and_then(|pid| targets.get(&pid)) {
                    if let Err(err) = link.transfer(*target) {
                        warn!(%err, "committed transfer requires replacement ownership check");
                    }
                }
            }
            runtime.preserve_for_handoff();
        }
        let acknowledged = crate::server::handoff::wait_owned_ack(&mut stream);
        #[cfg(not(herdr_pty_supervisor))]
        let _ = acknowledged;
        #[cfg(herdr_pty_supervisor)]
        if !acknowledged {
            for ticket in manifest.supervisors.values() {
                match ticket.inspect() {
                    Ok(status)
                        if status.generation == ticket.generation + 1
                            && status.owner == targets.get(&ticket.pid).copied() =>
                    {
                        info!(
                            pid = status.pid,
                            generation = status.generation,
                            "supervisor confirms new owner"
                        );
                    }
                    _ => {
                        // Commit is irreversible. Never reactivate the source
                        // or advertise success without a matching controller.
                        self.finish_live_handoff_shutdown();
                        return Err(io::Error::other(format!(
                            "handoff committed but PTY ownership is unknown for child {}",
                            ticket.pid
                        )));
                    }
                }
            }
        }

        Ok(())
    }

    pub(super) fn finish_live_handoff_shutdown(&mut self) {
        self.shutting_down = true;
        self.app.state.should_quit = true;
        self.app.policy.persist_session = false;
        info!("live handoff completed; old server exiting");
    }

    #[cfg(not(unix))]
    pub(super) fn perform_live_handoff(
        &mut self,
        _params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        Err(io::Error::other("live handoff is only supported on Unix"))
    }

    #[cfg(all(unix, herdr_pty_supervisor))]
    pub(super) fn perform_mixed_live_handoff(
        &mut self,
        params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        self.perform_mixed_live_handoff_impl(params)
    }

    #[cfg(not(all(unix, herdr_pty_supervisor)))]
    pub(super) fn perform_mixed_live_handoff(
        &mut self,
        _params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        #[cfg(unix)]
        {
            Err(io::Error::other(
                "mixed PTY handoff requires supervisor support",
            ))
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::other("live handoff is only supported on Unix"))
        }
    }

    #[cfg(not(all(unix, herdr_pty_supervisor)))]
    pub(super) fn poll_mixed_handoff_isolation(&mut self) -> bool {
        false
    }

    #[cfg(unix)]
    fn restore_public_sockets_after_failed_handoff(&mut self) -> io::Result<()> {
        let api_tx = self
            .api_tx
            .clone()
            .ok_or_else(|| io::Error::other("cannot restore api socket without api sender"))?;
        let api_server = api::start_server_with_stop_control(
            api_tx,
            self.app.event_hub.clone(),
            self.server_stop.clone(),
        )?;

        let client_path = client_socket_path();
        prepare_socket_path(&client_path)?;
        let listener = bind_local_listener(&client_path)?;
        restrict_socket_permissions(&client_path)?;
        let client_socket_identity = socket_file_identity(&client_path)?;
        listener.set_nonblocking(ListenerNonblockingMode::Accept)?;

        self.api_server = Some(api_server);
        self.client_listener = listener;
        self.client_socket_path = client_path;
        self.client_socket_identity = client_socket_identity;
        Ok(())
    }

    #[cfg(unix)]
    fn wait_then_restore_public_sockets_after_failed_handoff(&mut self) -> io::Result<()> {
        let timeout = crate::server::handoff::COMMIT_TIMEOUT + Duration::from_secs(2);
        wait_for_old_public_sockets_to_close(timeout)?;
        self.restore_public_sockets_after_failed_handoff()
    }

    #[cfg(unix)]
    fn rollback_handoff_before_commit(
        &mut self,
        socket_path: &Path,
        paused_terminal_ids: &[crate::terminal::TerminalId],
    ) {
        for terminal_id in paused_terminal_ids {
            if let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) {
                runtime.set_handoff_reader_paused(false);
            }
        }
        self.handoff_in_progress = false;
        let _ = std::fs::remove_file(socket_path);
    }

    #[cfg(any(unix, herdr_pty_supervisor))]
    pub(super) fn nudge_handoff_panes_on_first_client_attach(&mut self) {
        if !self.pending_handoff_repaint_nudge {
            return;
        }
        self.pending_handoff_repaint_nudge = false;
        self.app
            .terminal_runtimes
            .nudge_child_redraw_after_handoff();
    }

    #[cfg(not(any(unix, herdr_pty_supervisor)))]
    pub(super) fn nudge_handoff_panes_on_first_client_attach(&mut self) {}
    /// Initiates graceful shutdown.
    pub(super) fn initiate_shutdown(&mut self) {
        if self.shutting_down {
            return;
        }
        let reason = match self.server_stop.take_reason() {
            Some(reason @ ShutdownReason::ApiStop { .. }) => reason,
            _ if self.host_shutdown_requested.load(Ordering::Acquire) => {
                ShutdownReason::HostShutdown
            }
            reason => reason.unwrap_or(ShutdownReason::Unknown),
        };
        #[cfg(herdr_pty_supervisor)]
        if self.app.policy.persist_session {
            if reason == ShutdownReason::HostShutdown {
                self.app.save_for_host_shutdown();
                // Do not race a timed-out writer with another save at loop exit.
                self.app.policy.persist_session = false;
            } else if let Err(err) = crate::server::batch::active::stopped() {
                warn!(%err, "could not revoke reboot recovery");
            }
        }
        info!(%reason, "server shutdown initiated");
        self.shutting_down = true;

        // Clear client-local host graphics, then send ServerShutdown to all connected clients.
        let shutdown_msg = ServerMessage::ServerShutdown {
            reason: Some("server is shutting down".to_owned()),
        };
        self.send_to_all_clients(shutdown_msg);

        // Give client writer threads a moment to flush the shutdown message.
        // A short sleep ensures the message is written to the socket before
        // we close the connections.
        std::thread::sleep(Duration::from_millis(50));

        // Signal the main loop to exit.
        self.should_quit.store(true, Ordering::Release);
        self.app.state.should_quit = true;
    }

    /// Completes the shutdown sequence: send ServerShutdown to clients,
    /// close client connections, remove socket files, and clean up.
    pub(super) async fn complete_shutdown(&mut self) -> io::Result<()> {
        info!("completing server shutdown");
        // Stop note intake and drain accepted work before clients are told the
        // server is gone or another server can open the same note store.
        self.notes_queue.finish();
        self.reject_late_client_connections().await;

        // Send ServerShutdown to all remaining clients.
        if !self.clients.is_empty() {
            let shutdown_msg = ServerMessage::ServerShutdown {
                reason: Some("server is shutting down".to_owned()),
            };
            self.send_to_all_clients(shutdown_msg);

            // Give writer threads a moment to flush before closing.
            std::thread::sleep(Duration::from_millis(50));
        }

        // Reject only the requests already queued when shutdown reached cleanup.
        self.reject_queued_api_requests_for_shutdown();

        // Close all client connections.
        let staged_files = self
            .clients
            .drain()
            .flat_map(|(_, client)| client.staged_clipboard_files)
            .collect::<Vec<_>>();
        crate::server::clipboard_image::remove_files(staged_files);

        #[cfg(herdr_pty_supervisor)]
        if !self.handoff_in_progress && crate::platform::pty_supervisor::runtime::enabled() {
            #[cfg(windows)]
            for terminal in self.app.terminal_runtimes.values() {
                if let Some(link) = terminal.supervisor() {
                    link.stop_owned()?;
                }
            }
            crate::platform::pty_supervisor::runtime::save(None)?;
        }

        // Remove socket files.
        self.cleanup_sockets()?;

        Ok(())
    }

    /// Removes socket files created by the server.
    pub(super) fn cleanup_sockets(&self) -> io::Result<()> {
        if let Err(err) =
            remove_socket_file_if_owned(&self.client_socket_path, &self.client_socket_identity)
        {
            if err.kind() != io::ErrorKind::NotFound {
                warn!(
                    path = %self.client_socket_path.display(),
                    err = %err,
                    "failed to remove client socket on shutdown"
                );
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(super) fn wait_for_old_public_sockets_to_close(timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let api_socket = api::socket_path();
    let client_socket = client_socket_path();
    while Instant::now() < deadline {
        let api_open = api_socket.exists() && crate::ipc::connect_local_stream(&api_socket).is_ok();
        let client_open =
            client_socket.exists() && crate::ipc::connect_local_stream(&client_socket).is_ok();
        if !api_open && !client_open {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "old server sockets did not close before handoff import bind",
    ))
}
