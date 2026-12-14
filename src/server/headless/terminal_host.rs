use super::*;

use crate::protocol::terminal_host::{
    self, Context, Frame, Request, RequestAction, Status, StatusEvent,
};

const CONTEXT_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const CONTEXT_ACK_NOTICE_DELAY: Duration = Duration::from_secs(5);
const TERMINAL_HOST_RESIZE_TIMEOUT: Duration = Duration::from_secs(5);

impl HeadlessServer {
    fn terminal_instance_info(&self, client_id: u64) -> Option<api::schema::TerminalInstanceInfo> {
        let host = self.clients.get(&client_id)?.terminal_host.as_ref()?;
        Some(api::schema::TerminalInstanceInfo {
            instance_id: host.terminal_id.to_string(),
            client_id,
            plugin_id: host.plugin_id.clone(),
            entrypoint: host.entrypoint.clone(),
            title: host.title.clone(),
            context: host.context.clone(),
        })
    }

    pub(super) fn handle_terminal_instance_api(
        &mut self,
        request: &api::schema::Request,
    ) -> (String, bool) {
        use api::schema::{Method, ResponseResult};
        let error = |code: &str, message: String| {
            crate::server::client_commands::error_response(request.id.clone(), code, message)
        };
        let mut changed = false;
        let result = match &request.method {
            Method::TerminalInstanceList(_) => {
                let mut clients = self
                    .clients
                    .iter()
                    .filter_map(|(&client_id, client)| {
                        matches!(client.mode, ClientConnectionMode::ClientShell).then_some(
                            api::schema::TerminalInstanceClient {
                                client_id,
                                surface_active: client.shell_surface_active,
                                host_supported: client.terminal_host_enabled,
                            },
                        )
                    })
                    .collect::<Vec<_>>();
                clients.sort_by_key(|client| client.client_id);
                let instances = clients
                    .iter()
                    .filter_map(|client| self.terminal_instance_info(client.client_id))
                    .collect();
                ResponseResult::TerminalInstanceList {
                    boot_id: self.client_shell_boot_id.clone(),
                    clients,
                    instances,
                }
            }
            Method::TerminalInstanceOpen(params) => {
                if params.boot_id != self.client_shell_boot_id {
                    return (
                        error(
                            "stale_boot",
                            "terminal request targeted an earlier server boot".into(),
                        ),
                        false,
                    );
                }
                let (instance_id, title) = match self.open_terminal_host(
                    params.client_id,
                    &params.plugin_id,
                    &params.entrypoint,
                    params.cols,
                    params.rows,
                ) {
                    Ok(result) => result,
                    Err((code, message)) => return (error(code, message), false),
                };
                let Some(instance) = self.terminal_instance_info(params.client_id) else {
                    return (
                        error("server_unavailable", "terminal instance disappeared".into()),
                        false,
                    );
                };
                self.send_terminal_host_status(
                    params.client_id,
                    0,
                    StatusEvent::Opened { instance_id, title },
                );
                if self.terminal_instance_info(params.client_id).is_none() {
                    return (
                        error(
                            "client_not_found",
                            "terminal host owner disconnected".into(),
                        ),
                        false,
                    );
                }
                self.send_terminal_host_context(params.client_id);
                self.send_terminal_host_frame(params.client_id);
                changed = true;
                ResponseResult::TerminalInstanceOpen { instance }
            }
            Method::TerminalInstanceClose(params) => {
                if params.boot_id != self.client_shell_boot_id {
                    return (
                        error(
                            "stale_boot",
                            "terminal request targeted an earlier server boot".into(),
                        ),
                        false,
                    );
                }
                let owner = self.clients.iter().find_map(|(&client_id, client)| {
                    client
                        .terminal_host
                        .as_ref()
                        .is_some_and(|host| host.terminal_id.as_str() == params.instance_id)
                        .then_some(client_id)
                });
                let closed = owner.is_some_and(|client_id| {
                    self.close_terminal_host(client_id, &params.instance_id)
                });
                if let Some(client_id) = owner.filter(|_| closed) {
                    self.send_terminal_host_status(
                        client_id,
                        0,
                        StatusEvent::Closed {
                            instance_id: params.instance_id.clone(),
                        },
                    );
                }
                changed = closed;
                ResponseResult::TerminalInstanceClose {
                    instance_id: params.instance_id.clone(),
                    closed,
                }
            }
            _ => {
                return (
                    error("unsupported_method", "unsupported terminal method".into()),
                    false,
                )
            }
        };
        let response = serde_json::to_string(&api::schema::SuccessResponse {
            id: request.id.clone(),
            result,
        })
        .unwrap_or_else(|_| {
            error(
                "serialization_error",
                "cannot encode terminal response".into(),
            )
        });
        (response, changed)
    }

    fn terminal_host_context(
        &self,
        client_id: u64,
        cols: u16,
        rows: u16,
        visible: bool,
        revision: u64,
        previous: Option<&Context>,
    ) -> Context {
        let mut context = Context {
            version: 1,
            revision,
            endpoint: "local".into(),
            workspace_id: None,
            workspace_key: None,
            tab_id: None,
            first_pane_id: None,
            cwd: None,
            visible,
            cols,
            rows,
        };
        let Some(target) = self.shell_target_for_client(client_id) else {
            return context;
        };
        let Some(workspace) = self.app.state.workspaces.get(target.workspace_index) else {
            return context;
        };
        let Some(tab) = workspace.tabs.get(target.tab_index) else {
            return context;
        };
        let mut node = tab.layout.root();
        let first_pane = loop {
            match node {
                crate::layout::Node::Pane(pane_id) => break *pane_id,
                crate::layout::Node::Split { first, .. } => node = first,
            }
        };
        context.workspace_id = Some(self.app.public_workspace_id(target.workspace_index));
        context.workspace_key = Some(workspace.state_identity.key.clone());
        context.tab_id = self
            .app
            .public_tab_id(target.workspace_index, target.tab_index);
        context.first_pane_id = self.app.public_pane_id(target.workspace_index, first_pane);
        // OSC reports are already cached by the PTY. Do not probe a process or
        // the filesystem from geometry changes or the rendering loop.
        let terminal_id = tab.terminal_id(first_pane);
        let reported = terminal_id
            .and_then(|id| self.app.terminal_runtimes.get(id))
            .and_then(|runtime| runtime.reported_cwd());
        context.cwd = reported
            .map(|path| path.display().to_string())
            .or_else(|| {
                previous
                    .filter(|previous| {
                        previous.workspace_key == context.workspace_key
                            && previous.first_pane_id == context.first_pane_id
                    })
                    .and_then(|previous| previous.cwd.clone())
            })
            .or_else(|| {
                terminal_id
                    .and_then(|id| self.app.state.terminals.get(id))
                    .map(|terminal| terminal.cwd.display().to_string())
            });
        context
    }

    fn send_terminal_host_status(&mut self, client_id: u64, request_id: u64, event: StatusEvent) {
        let status = Status {
            boot_id: self.client_shell_boot_id.clone(),
            request_id,
            event,
        };
        match terminal_host::status_message(&status) {
            Ok(message) => {
                self.send_to_client(client_id, message);
            }
            Err(error) => warn!(client_id, %error, "failed to encode terminal host status"),
        }
    }

    pub(super) fn handle_terminal_host_request(&mut self, client_id: u64, data: String) -> bool {
        let Ok(request) = serde_json::from_str::<Request>(&data) else {
            return false;
        };
        if request.boot_id != self.client_shell_boot_id {
            self.send_terminal_host_status(
                client_id,
                request.request_id,
                StatusEvent::Error {
                    instance_id: None,
                    message: "terminal host request targeted an earlier server boot".into(),
                },
            );
            return false;
        }
        let Some(client) = self.clients.get_mut(&client_id) else {
            return false;
        };
        if !matches!(client.mode, ClientConnectionMode::ClientShell) {
            return false;
        }
        if matches!(request.action, RequestAction::List) {
            // An explicit opt-in complements the server's advertised capability;
            // older clients never start an instance or receive its frames.
            client.terminal_host_enabled = true;
        } else if !client.terminal_host_enabled {
            return false;
        }

        match request.action {
            RequestAction::List => match self.app.plugin_terminal_host_entries() {
                Ok(entries) => self.send_terminal_host_status(
                    client_id,
                    request.request_id,
                    StatusEvent::Entries { entries },
                ),
                Err(message) => self.send_terminal_host_status(
                    client_id,
                    request.request_id,
                    StatusEvent::Error {
                        instance_id: None,
                        message,
                    },
                ),
            },
            RequestAction::Open {
                plugin_id,
                entrypoint,
                cols,
                rows,
            } => match self.open_terminal_host(client_id, &plugin_id, &entrypoint, cols, rows) {
                Ok((instance_id, title)) => {
                    self.send_terminal_host_status(
                        client_id,
                        request.request_id,
                        StatusEvent::Opened { instance_id, title },
                    );
                    self.send_terminal_host_context(client_id);
                    self.send_terminal_host_frame(client_id);
                }
                Err((_, message)) => self.send_terminal_host_status(
                    client_id,
                    request.request_id,
                    StatusEvent::Error {
                        instance_id: None,
                        message,
                    },
                ),
            },
            RequestAction::Update {
                instance_id,
                visible,
                cols,
                rows,
            } => self.update_terminal_host(client_id, &instance_id, visible, cols, rows),
            RequestAction::Focus {
                instance_id,
                focused,
            } => {
                if let Some(host) = self
                    .clients
                    .get_mut(&client_id)
                    .and_then(|client| client.terminal_host.as_mut())
                    .filter(|host| host.terminal_id.as_str() == instance_id)
                {
                    host.focused = focused;
                    if host.plugin_id == "fork.files" && host.entrypoint == "files" {
                        if let Some(ack) = &host.context_ack {
                            ack.set_preview_focus(if focused { request.request_id } else { 0 });
                        }
                    }
                }
                self.sync_terminal_host_focus(client_id);
            }
            RequestAction::Input {
                instance_id,
                events,
            } => return self.input_terminal_host(client_id, &instance_id, events),
            RequestAction::Close { instance_id } => {
                if self.close_terminal_host(client_id, &instance_id) {
                    self.send_terminal_host_status(
                        client_id,
                        request.request_id,
                        StatusEvent::Closed { instance_id },
                    );
                }
            }
        }
        false
    }

    pub(super) fn open_terminal_host(
        &mut self,
        client_id: u64,
        plugin_id: &str,
        entrypoint: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(String, String), (&'static str, String)> {
        let client = self.clients.get(&client_id).ok_or_else(|| {
            (
                "client_not_found",
                "terminal host owner is not connected".into(),
            )
        })?;
        if !client.is_active_shell_client() {
            return Err(("surface_inactive", "client surface is not active".into()));
        }
        if !client.terminal_host_enabled {
            return Err((
                "unsupported_client",
                "client has not enabled terminal hosts".into(),
            ));
        }
        if client.terminal_host.is_some() {
            return Err((
                "terminal_instance_busy",
                "client already owns a terminal host".into(),
            ));
        }
        if !terminal_host::valid_geometry(cols, rows) {
            return Err(("invalid_geometry", "terminal host size is invalid".into()));
        }
        let reap_permit = self.terminal_host_reaper.try_reserve().ok_or_else(|| {
            (
                "terminal_host_capacity",
                "too many active or closing plugin terminals".into(),
            )
        })?;
        let cell_size = client.cell_size;
        let terminal_id = crate::terminal::TerminalId::alloc();
        let pane_id = crate::layout::PaneId::alloc();
        let context = self.terminal_host_context(client_id, cols, rows, true, 1, None);
        let publisher = crate::server::terminal_host::ContextPublisher::new(
            &terminal_id,
            context.clone(),
            client_id,
            self.server_event_tx.clone(),
        )
        .map_err(|error| ("terminal_context_failed", error.to_string()))?;
        let launch = self
            .app
            .plugin_terminal_host_launch(plugin_id, entrypoint, &context, publisher.path())
            .map_err(|message| ("plugin_terminal_unavailable", message))?;
        let context_ack = (launch.context_mode
            == api::schema::PluginTerminalSurfaceContextMode::Acknowledged)
            .then(|| std::sync::Arc::new(crate::pane::HostContextAck::new(context.revision)));
        let ack_notice_deadline = context_ack
            .as_ref()
            .map(|_| Instant::now() + CONTEXT_ACK_NOTICE_DELAY);
        let (event_tx, mut event_rx) = mpsc::channel(64);
        let runtime = crate::terminal::TerminalRuntime::spawn_argv_command(
            pane_id,
            rows,
            cols,
            launch.cwd.clone(),
            &launch.argv,
            &crate::pane::PaneLaunchEnv::from_extra(launch.env).without_pane_identity(),
            crate::pane::AgentDetection::Disabled,
            context_ack.clone(),
            self.app.state.pane_scrollback_limit_bytes,
            self.app.state.host_terminal_theme,
            self.app.pane_host_terminal_appearance(),
            event_tx,
            self.app.render_notify.clone(),
            self.app.render_dirty.clone(),
        )
        .map_err(|error| ("terminal_spawn_failed", error.to_string()))?;
        runtime.resize(rows, cols, cell_size.width_px, cell_size.height_px);
        let mut terminal = crate::terminal::TerminalState::new(terminal_id.clone(), launch.cwd)
            .with_launch_argv(launch.argv);
        terminal.set_manual_label(launch.title.clone());
        self.app
            .terminal_runtimes
            .insert(terminal_id.clone(), runtime);
        self.app
            .state
            .terminals
            .insert(terminal_id.clone(), terminal);
        let instance_id = terminal_id.to_string();
        let event_instance_id = instance_id.clone();
        let server_events = self.server_event_tx.clone();
        tokio::spawn(async move {
            while let Some(event) = event_rx.recv().await {
                if server_events
                    .send(ServerEvent::TerminalHostRuntimeEvent {
                        client_id,
                        instance_id: event_instance_id.clone(),
                        event: Box::new(event),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let client = self.clients.get_mut(&client_id).ok_or_else(|| {
            (
                "client_not_found",
                "terminal host owner disconnected".into(),
            )
        })?;
        client.terminal_host = Some(crate::server::terminal_host::Instance {
            terminal_id,
            pane_id,
            plugin_id: plugin_id.to_string(),
            entrypoint: entrypoint.to_string(),
            title: launch.title.clone(),
            context,
            context_ack,
            ack_notice_deadline,
            resize_pending: false,
            resize_waiter: None,
            resize_retries: 0,
            control_suspended: false,
            focused: false,
            focus_active: false,
            publisher,
            _installation_lease: launch.installation_lease,
            reap_permit,
            next_context_check: Instant::now() + CONTEXT_CHECK_INTERVAL,
            next_cwd_probe: Instant::now() + CONTEXT_CHECK_INTERVAL,
            frame_revision: 0,
            frame_pending: true,
            cwd_probe_in_flight: None,
            next_cwd_probe_id: 1,
        });
        self.sync_immediate_pty_sources();
        Ok((instance_id, launch.title))
    }

    pub(super) fn update_terminal_host(
        &mut self,
        client_id: u64,
        instance_id: &str,
        visible: bool,
        cols: u16,
        rows: u16,
    ) {
        let Some(previous) = self.clients.get(&client_id).and_then(|client| {
            let host = client.terminal_host.as_ref()?;
            (host.terminal_id.as_str() == instance_id).then(|| host.context.clone())
        }) else {
            return;
        };
        if visible && !terminal_host::valid_geometry(cols, rows) {
            return;
        }
        if !visible {
            self.release_terminal_host_inputs(client_id, instance_id);
        }
        let (cols, rows) = if visible {
            (cols, rows)
        } else {
            (previous.cols, previous.rows)
        };
        let context = self.terminal_host_context(
            client_id,
            cols,
            rows,
            visible,
            previous.revision,
            Some(&previous),
        );
        self.begin_terminal_host_context_update(client_id, context);
        self.sync_immediate_pty_sources();
    }

    /// Invalidate the previous context immediately; publish the replacement
    /// only after the PTY actor has applied its matching geometry.
    fn begin_terminal_host_context_update(&mut self, client_id: u64, mut context: Context) {
        let Some((instance_id, locked, same_owner)) =
            self.clients.get(&client_id).and_then(|client| {
                let host = client.terminal_host.as_ref()?;
                Some((
                    host.terminal_id.to_string(),
                    self.app
                        .state
                        .direct_attach_resize_locks
                        .contains(&host.terminal_id),
                    context.same_file_context(&host.context)
                        && (context.cols, context.rows) != (host.context.cols, host.context.rows),
                ))
            })
        else {
            return;
        };
        if let Some(host) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.as_mut())
        {
            context.revision = host.context.revision.saturating_add(1);
            if let Some(waiter) = host.resize_waiter.take() {
                waiter.abort();
            }
            if let Some(ack) = &host.context_ack {
                ack.expect(context.revision);
            }
            host.context = context.clone();
            host.ack_notice_deadline = None;
            host.frame_pending = context.visible;
            host.resize_pending = context.visible;
            host.resize_retries = 0;
            host.control_suspended = context.visible && locked;
        }
        self.sync_terminal_host_focus(client_id);
        if !context.visible {
            if let Some(host) = self
                .clients
                .get_mut(&client_id)
                .and_then(|client| client.terminal_host.as_mut())
            {
                host.publisher.publish(context);
            }
            self.send_terminal_host_context(client_id);
            return;
        }
        self.send_terminal_host_status(
            client_id,
            0,
            StatusEvent::Pending {
                instance_id,
                geometry_only: same_owner && !locked,
                message: if locked {
                    "Terminal controlled elsewhere".into()
                } else {
                    "Updating plugin context".into()
                },
            },
        );
        if !locked {
            self.queue_terminal_host_resize(client_id);
        }
    }

    fn queue_terminal_host_resize(&mut self, client_id: u64) {
        let Some((terminal_id, revision, cols, rows, cell_size)) =
            self.clients.get(&client_id).and_then(|client| {
                let host = client.terminal_host.as_ref()?;
                (host.resize_pending && !host.control_suspended).then(|| {
                    (
                        host.terminal_id.clone(),
                        host.context.revision,
                        host.context.cols,
                        host.context.rows,
                        client.cell_size,
                    )
                })
            })
        else {
            return;
        };
        let Some(runtime) = self.app.terminal_runtimes.get(&terminal_id) else {
            let instance_id = terminal_id.to_string();
            if self.close_terminal_host(client_id, &instance_id) {
                self.send_terminal_host_status(
                    client_id,
                    0,
                    StatusEvent::Failed {
                        instance_id,
                        message: "Plugin terminal unavailable".into(),
                    },
                );
            }
            return;
        };
        let receiver =
            runtime.resize_with_completion(rows, cols, cell_size.width_px, cell_size.height_px);
        let waiter = crate::server::terminal_host::wait_for_resize(
            self.server_event_tx.clone(),
            (client_id, terminal_id.to_string(), revision),
            receiver,
            TERMINAL_HOST_RESIZE_TIMEOUT,
        );
        if let Some(host) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.as_mut())
        {
            host.resize_waiter = Some(waiter);
        }
    }

    pub(super) fn handle_terminal_host_resize_completed(
        &mut self,
        completion: crate::server::terminal_host::ResizeCompletion,
    ) {
        let crate::server::terminal_host::ResizeCompletion {
            client_id,
            instance_id,
            context_revision,
            result,
            cancelled,
        } = completion;
        let Some((terminal_id, retries)) = self.clients.get(&client_id).and_then(|client| {
            let host = client.terminal_host.as_ref()?;
            (host.terminal_id.as_str() == instance_id
                && host.context.revision == context_revision
                && host.resize_pending
                && !host.control_suspended)
                .then(|| (host.terminal_id.clone(), host.resize_retries))
        }) else {
            return;
        };
        if self
            .app
            .state
            .direct_attach_resize_locks
            .contains(&terminal_id)
        {
            self.suspend_terminal_host_for_control(&instance_id);
            return;
        }
        if let Err(message) = result {
            if cancelled && retries < 3 {
                if let Some(host) = self
                    .clients
                    .get_mut(&client_id)
                    .and_then(|client| client.terminal_host.as_mut())
                {
                    host.resize_waiter = None;
                    host.resize_retries += 1;
                }
                self.queue_terminal_host_resize(client_id);
                return;
            }
            warn!(client_id, %instance_id, %message, "plugin terminal resize failed");
            if self.close_terminal_host(client_id, &instance_id) {
                self.send_terminal_host_status(
                    client_id,
                    0,
                    StatusEvent::Failed {
                        instance_id,
                        message: "Plugin resize failed; reopen panel".into(),
                    },
                );
            }
            return;
        }
        if let Some(host) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.as_mut())
        {
            host.resize_waiter = None;
            host.resize_pending = false;
            host.ack_notice_deadline = host
                .context_ack
                .as_ref()
                .map(|_| Instant::now() + CONTEXT_ACK_NOTICE_DELAY);
            host.publisher.publish(host.context.clone());
        }
        self.send_terminal_host_context(client_id);
        self.send_terminal_host_frame(client_id);
    }

    fn input_terminal_host(
        &mut self,
        client_id: u64,
        instance_id: &str,
        mut events: Vec<protocol::ClientPaneInputEvent>,
    ) -> bool {
        if events.len() > terminal_host::MAX_INPUT_EVENTS {
            return false;
        }
        let Some((terminal_id, visible, pixel_mouse)) =
            self.clients.get(&client_id).and_then(|client| {
                let host = client.terminal_host.as_ref()?;
                (host.terminal_id.as_str() == instance_id).then(|| {
                    (
                        host.terminal_id.clone(),
                        host.context.visible
                            && client.is_active_shell_client()
                            && !host.control_suspended,
                        client.pixel_mouse && client.host_sgr_pixels_active == Some(true),
                    )
                })
            })
        else {
            return false;
        };
        let Some(runtime) = self.app.terminal_runtimes.get(&terminal_id) else {
            return false;
        };
        super::super::pane_input::downgrade_ineligible_pixel_mouse(
            &mut events,
            pixel_mouse,
            runtime.current_size(),
            runtime.pixel_size(),
        );
        let popup_blocks = self.app.state.popup_pane.is_some()
            && self.popup_owner_tab_id == self.shell_tab_id_for_client(client_id);
        if !visible || popup_blocks {
            // A popup or hidden host has already lost input ownership. Release
            // any tracked presses here before focus-out and discard late client
            // releases so they cannot arrive twice after the transition.
            self.release_terminal_host_inputs(client_id, instance_id);
            self.sync_terminal_host_focus(client_id);
            return false;
        }
        if events.is_empty() {
            return false;
        }
        let interaction = client_pane_input_has_interaction(&events);
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.track_shell_input(
                ClientShellInputTarget::TerminalHost(instance_id.to_string()),
                &events,
            );
        }
        let foreground_changed = interaction && self.promote_client_to_foreground(client_id);
        let Some(runtime) = self.app.terminal_runtimes.get(&terminal_id) else {
            return foreground_changed;
        };
        if let Err(error) = apply_client_popup_input_events(runtime, &events) {
            warn!(client_id, %instance_id, %error, "terminal host input failed");
        }
        foreground_changed
    }

    fn release_terminal_host_inputs(&mut self, client_id: u64, instance_id: &str) {
        let target = ClientShellInputTarget::TerminalHost(instance_id.to_string());
        let held = self
            .clients
            .get_mut(&client_id)
            .map(|client| client.drain_shell_inputs_for_target(&target))
            .unwrap_or_default();
        self.release_client_shell_inputs(client_id, held);
    }

    fn terminal_host_should_focus(&self, client_id: u64) -> bool {
        let Some(client) = self.clients.get(&client_id) else {
            return false;
        };
        let Some(host) = client.terminal_host.as_ref() else {
            return false;
        };
        client.is_active_shell_client()
            && client.outer_terminal_focus == Some(true)
            && host.context.visible
            && host.focused
            && !host.control_suspended
            && !(self.app.state.popup_pane.is_some()
                && self.popup_owner_tab_id == self.shell_tab_id_for_client(client_id))
    }

    /// Apply effective focus transitions only to the owning host. Releasing
    /// held inputs first prevents a key-up from arriving after focus-out.
    pub(super) fn sync_terminal_host_focus(&mut self, client_id: u64) {
        let active = self.terminal_host_should_focus(client_id);
        let Some((terminal_id, was_active)) = self.clients.get(&client_id).and_then(|client| {
            let host = client.terminal_host.as_ref()?;
            Some((host.terminal_id.clone(), host.focus_active))
        }) else {
            return;
        };
        if active == was_active {
            return;
        }
        if !active {
            self.release_terminal_host_inputs(client_id, terminal_id.as_str());
        }
        if let Some(host) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.as_mut())
            .filter(|host| host.terminal_id == terminal_id)
        {
            host.focus_active = active;
        }
        if let Some(runtime) = self.app.terminal_runtimes.get(&terminal_id) {
            runtime.try_send_focus_event(if active {
                crate::ghostty::FocusEvent::Gained
            } else {
                crate::ghostty::FocusEvent::Lost
            });
        }
    }

    /// Popup ownership can change independently of dock control messages.
    /// The empty result allocates nothing when every host is already in sync.
    pub(super) fn sync_terminal_host_focuses(&mut self) {
        let changed = self
            .clients
            .iter()
            .filter_map(|(&client_id, client)| {
                let host = client.terminal_host.as_ref()?;
                (host.focus_active != self.terminal_host_should_focus(client_id))
                    .then_some(client_id)
            })
            .collect::<Vec<_>>();
        for client_id in changed {
            self.sync_terminal_host_focus(client_id);
        }
    }

    pub(super) fn close_terminal_host(&mut self, client_id: u64, instance_id: &str) -> bool {
        let matches = self
            .clients
            .get(&client_id)
            .and_then(|client| client.terminal_host.as_ref())
            .is_some_and(|host| host.terminal_id.as_str() == instance_id);
        if !matches {
            return false;
        }
        self.release_terminal_host_inputs(client_id, instance_id);
        let Some(host) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.take())
        else {
            return false;
        };
        self.cleanup_terminal_host(host);
        self.sync_immediate_pty_sources();
        true
    }

    pub(super) fn cleanup_terminal_host(
        &mut self,
        mut host: crate::server::terminal_host::Instance,
    ) {
        if let Some(waiter) = host.resize_waiter.take() {
            waiter.abort();
        }
        if host.focus_active {
            if let Some(runtime) = self.app.terminal_runtimes.get(&host.terminal_id) {
                runtime.try_send_focus_event(crate::ghostty::FocusEvent::Lost);
            }
        }
        self.shutdown_terminal_stream_clients(
            host.terminal_id.as_str(),
            "terminal instance closed".into(),
        );
        self.app.state.terminals.remove(&host.terminal_id);
        self.app
            .state
            .direct_attach_resize_locks
            .remove(&host.terminal_id);
        let runtime = self.app.terminal_runtimes.remove(&host.terminal_id);
        let permit = host.reap_permit;
        let installation_lease = host._installation_lease;
        let publisher = host.publisher;
        drop(self.terminal_host_reaper.reap(permit, move || {
            if let Some(runtime) = runtime {
                runtime.shutdown();
            }
            drop(publisher);
            drop(installation_lease);
        }));
    }

    pub(super) fn handle_terminal_host_runtime_event(
        &mut self,
        client_id: u64,
        instance_id: String,
        event: AppEvent,
    ) -> bool {
        let current = self
            .clients
            .get(&client_id)
            .and_then(|client| client.terminal_host.as_ref())
            .is_some_and(|host| host.terminal_id.as_str() == instance_id);
        if !current {
            return false;
        }
        match event {
            AppEvent::TerminalBell { count, .. } => {
                self.send_to_client(client_id, ServerMessage::TerminalBell { count });
            }
            AppEvent::ClipboardWrite { content } => {
                let data = base64::engine::general_purpose::STANDARD.encode(content);
                self.send_to_client(client_id, ServerMessage::Clipboard { data });
            }
            AppEvent::PaneDied { .. } if self.close_terminal_host(client_id, &instance_id) => {
                self.send_terminal_host_status(client_id, 0, StatusEvent::Closed { instance_id });
            }
            _ => {}
        }
        false
    }

    pub(super) fn handle_terminal_host_context_failed(
        &mut self,
        client_id: u64,
        instance_id: String,
        message: String,
    ) {
        if self.close_terminal_host(client_id, &instance_id) {
            self.send_terminal_host_status(
                client_id,
                0,
                StatusEvent::Failed {
                    instance_id,
                    message: format!("Plugin context could not be updated: {message}"),
                },
            );
        }
    }

    pub(super) fn send_terminal_host_frame(&mut self, client_id: u64) -> bool {
        let Some((terminal_id, context, revision, preview)) =
            self.clients.get(&client_id).and_then(|client| {
                let host = client.terminal_host.as_ref()?;
                (client.is_active_shell_client()
                    && host.context.visible
                    && host.frame_pending
                    && !host.resize_pending
                    && !host.control_suspended
                    && host
                        .context_ack
                        .as_ref()
                        .is_none_or(|ack| ack.is_confirmed(host.context.revision)))
                .then(|| {
                    (
                        host.terminal_id.clone(),
                        host.context.clone(),
                        host.frame_revision.saturating_add(1),
                        host.context_ack
                            .as_ref()
                            .and_then(|ack| ack.preview(host.context.revision)),
                    )
                })
            })
        else {
            return false;
        };
        let Some(runtime) = self.app.terminal_runtimes.get(&terminal_id) else {
            return false;
        };
        let (synchronized, epoch) = runtime.synchronized_output_state();
        if synchronized {
            return false;
        }
        let area = Rect::new(0, 0, context.cols, context.rows);
        let (buffer, cursor) = crate::server::render_stream::render_terminal_virtual(runtime, area);
        let hyperlinks = runtime.visible_hyperlinks(area);
        let (synchronized, after_epoch) = runtime.synchronized_output_state();
        if synchronized || epoch != after_epoch {
            return false;
        }
        let frame = Frame {
            boot_id: self.client_shell_boot_id.clone(),
            instance_id: terminal_id.to_string(),
            revision,
            context_revision: context.revision,
            preview,
            frame: FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, cursor, &hyperlinks),
            mouse_reporting: runtime.mouse_reporting_enabled(),
            sgr_pixel_mouse: runtime.sgr_pixel_mouse_enabled(),
            pixel_width: runtime.pixel_size().map_or(0, |size| size.0),
            pixel_height: runtime.pixel_size().map_or(0, |size| size.1),
        };
        let Ok(message) = terminal_host::frame_message(&frame) else {
            return false;
        };
        let Ok(framed) = Self::frame_server_message(&message) else {
            // The control lane is prioritized over a pending host frame. Drop
            // that old frame first so it cannot arrive after the error and
            // hide it; a frame already being written precedes the error on
            // the same socket. Central and other clients' frames stay intact.
            if let Some(writer) = self.clients.get(&client_id).and_then(|c| c.writer.as_ref()) {
                writer.render.discard_pending_terminal_host();
            }
            if let Some(host) = self
                .clients
                .get_mut(&client_id)
                .and_then(|client| client.terminal_host.as_mut())
            {
                host.frame_pending = false;
            }
            self.send_terminal_host_status(
                client_id,
                0,
                StatusEvent::Error {
                    instance_id: Some(terminal_id.to_string()),
                    message:
                        "Plugin panel is too large to display; make the panel or terminal smaller"
                            .into(),
                },
            );
            return false;
        };
        let sent = self
            .clients
            .get(&client_id)
            .and_then(|client| client.writer.as_ref())
            .is_some_and(|writer| writer.render.try_send_terminal_host(framed).is_ok());
        if sent {
            if let Some(host) = self
                .clients
                .get_mut(&client_id)
                .and_then(|client| client.terminal_host.as_mut())
            {
                if host.terminal_id == terminal_id {
                    host.frame_revision = revision;
                    host.frame_pending = false;
                }
            }
        }
        sent
    }

    fn send_terminal_host_context(&mut self, client_id: u64) {
        let event = self
            .clients
            .get(&client_id)
            .and_then(|client| client.terminal_host.as_ref())
            .map(|host| {
                (
                    StatusEvent::Context {
                        instance_id: host.terminal_id.to_string(),
                        context: host.context.clone(),
                    },
                    (host.context.visible
                        && host
                            .context_ack
                            .as_ref()
                            .is_some_and(|ack| !ack.is_confirmed(host.context.revision)))
                    .then(|| host.terminal_id.to_string()),
                )
            });
        if let Some((event, waiting)) = event {
            self.send_terminal_host_status(client_id, 0, event);
            if let Some(instance_id) = waiting {
                self.send_terminal_host_status(
                    client_id,
                    0,
                    StatusEvent::Notice {
                        instance_id,
                        message: "Waiting for plugin context".into(),
                    },
                );
            }
        }
    }

    pub(super) fn stream_terminal_host_sources(
        &mut self,
        sources: &mut HashSet<crate::layout::PaneId>,
    ) -> bool {
        if !self.clients.values().any(|client| {
            client
                .terminal_host
                .as_ref()
                .is_some_and(|host| sources.contains(&host.pane_id))
        }) {
            return false;
        }
        let direct_targets = self
            .clients
            .values()
            .filter_map(|client| match &client.mode {
                ClientConnectionMode::TerminalAttach { terminal_id }
                | ClientConnectionMode::TerminalObserve { terminal_id } => {
                    Some(terminal_id.as_str())
                }
                _ => None,
            })
            .collect::<HashSet<_>>();
        let owners = self
            .clients
            .iter()
            .filter_map(|(&client_id, client)| {
                let host = client.terminal_host.as_ref()?;
                sources.contains(&host.pane_id).then_some((
                    client_id,
                    host.pane_id,
                    host.context.visible && client.is_active_shell_client(),
                    direct_targets.contains(host.terminal_id.as_str()),
                ))
            })
            .collect::<Vec<_>>();
        let mut presented = false;
        for (client_id, pane_id, visible, observed_directly) in owners {
            if !observed_directly {
                sources.remove(&pane_id);
            }
            if !visible {
                continue;
            }
            if let Some(host) = self
                .clients
                .get_mut(&client_id)
                .and_then(|client| client.terminal_host.as_mut())
            {
                host.frame_pending = true;
            }
            presented |= self.send_terminal_host_frame(client_id);
        }
        presented
    }

    pub(super) fn suspend_terminal_host_for_control(&mut self, terminal_id: &str) {
        let owner = self.clients.iter().find_map(|(&client_id, client)| {
            let host = client.terminal_host.as_ref()?;
            (host.terminal_id.as_str() == terminal_id).then_some(client_id)
        });
        let Some(client_id) = owner else {
            return;
        };
        self.release_terminal_host_inputs(client_id, terminal_id);
        if let Some(host) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.as_mut())
        {
            if let Some(waiter) = host.resize_waiter.take() {
                waiter.abort();
            }
            host.control_suspended = true;
            host.resize_pending = true;
            host.ack_notice_deadline = None;
        }
        self.sync_terminal_host_focus(client_id);
        self.send_terminal_host_status(
            client_id,
            0,
            StatusEvent::Pending {
                instance_id: terminal_id.to_string(),
                geometry_only: false,
                message: "Terminal controlled elsewhere".into(),
            },
        );
    }

    pub(super) fn restore_terminal_host_geometry(&mut self, terminal_id: &str) {
        let owner = self.clients.iter().find_map(|(&client_id, client)| {
            let host = client.terminal_host.as_ref()?;
            (host.terminal_id.as_str() == terminal_id).then_some((
                client_id,
                host.context.visible,
                host.context.cols,
                host.context.rows,
            ))
        });
        let Some((client_id, visible, cols, rows)) = owner else {
            return;
        };
        if visible {
            self.update_terminal_host(client_id, terminal_id, true, cols, rows);
        } else if let Some(host) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.as_mut())
        {
            host.control_suspended = false;
            host.resize_pending = false;
        }
    }

    pub(super) fn refresh_terminal_host_contexts(&mut self, now: Instant) {
        let due = self
            .clients
            .iter()
            .filter_map(|(&client_id, client)| {
                let host = client.terminal_host.as_ref()?;
                (now >= host.next_context_check).then_some((
                    client_id,
                    host.context.clone(),
                    host.plugin_id.clone(),
                    host.terminal_id.to_string(),
                ))
            })
            .collect::<Vec<_>>();
        for (client_id, previous, plugin_id, instance_id) in due {
            if !self
                .app
                .state
                .installed_plugins
                .get(&plugin_id)
                .is_some_and(|plugin| plugin.enabled)
            {
                if self.close_terminal_host(client_id, &instance_id) {
                    self.send_terminal_host_status(
                        client_id,
                        0,
                        StatusEvent::Closed { instance_id },
                    );
                }
                continue;
            }
            let expired = self
                .clients
                .get_mut(&client_id)
                .and_then(|client| client.terminal_host.as_mut())
                .is_some_and(|host| {
                    let Some(deadline) = host.ack_notice_deadline else {
                        return false;
                    };
                    if host
                        .context_ack
                        .as_ref()
                        .is_some_and(|ack| ack.is_confirmed(host.context.revision))
                    {
                        host.ack_notice_deadline = None;
                        return false;
                    }
                    if now >= deadline {
                        host.ack_notice_deadline = None;
                        return true;
                    }
                    false
                });
            if expired {
                self.send_terminal_host_status(
                    client_id,
                    0,
                    StatusEvent::Notice {
                        instance_id: instance_id.clone(),
                        message: "No context confirmation yet".into(),
                    },
                );
            }
            if !previous.visible {
                if let Some(host) = self
                    .clients
                    .get_mut(&client_id)
                    .and_then(|client| client.terminal_host.as_mut())
                {
                    host.next_context_check = now + CONTEXT_CHECK_INTERVAL;
                }
                continue;
            }
            let current = self.terminal_host_context(
                client_id,
                previous.cols,
                previous.rows,
                previous.visible,
                previous.revision,
                Some(&previous),
            );
            if let Some(host) = self
                .clients
                .get_mut(&client_id)
                .and_then(|client| client.terminal_host.as_mut())
            {
                host.next_context_check = now + CONTEXT_CHECK_INTERVAL;
            }
            if current != previous {
                self.begin_terminal_host_context_update(client_id, current);
            }
            self.start_terminal_host_cwd_probe(client_id, now);
        }
    }

    /// Layout and navigation transactions call this before publishing the
    /// next central surface. It uses cached terminal state only; process cwd
    /// probes remain independently rate-limited and run in the background.
    pub(super) fn refresh_terminal_host_contexts_after_state_change(&mut self) {
        let changed = self
            .clients
            .iter()
            .filter_map(|(&client_id, client)| {
                let host = client.terminal_host.as_ref()?;
                if !client.is_active_shell_client() || !host.context.visible {
                    return None;
                }
                let current = self.terminal_host_context(
                    client_id,
                    host.context.cols,
                    host.context.rows,
                    true,
                    host.context.revision,
                    Some(&host.context),
                );
                (current != host.context).then(|| {
                    (
                        client_id,
                        host.terminal_id.to_string(),
                        host.context.cols,
                        host.context.rows,
                    )
                })
            })
            .collect::<Vec<_>>();
        for (client_id, instance_id, cols, rows) in changed {
            self.update_terminal_host(client_id, &instance_id, true, cols, rows);
        }
    }

    fn start_terminal_host_cwd_probe(&mut self, client_id: u64, now: Instant) {
        let Some((instance_id, pane_id, context_revision)) = self
            .clients
            .get(&client_id)
            .and_then(|client| {
                let host = client.terminal_host.as_ref()?;
                (host.context.visible
                    && host.cwd_probe_in_flight.is_none()
                    && now >= host.next_cwd_probe)
                    .then(|| {
                        (
                            host.terminal_id.to_string(),
                            host.context.first_pane_id.clone(),
                            host.context.revision,
                        )
                    })
            })
            .and_then(|(instance_id, pane_id, revision)| Some((instance_id, pane_id?, revision)))
        else {
            return;
        };
        let Some((workspace_index, pane)) = self.app.parse_pane_id(&pane_id) else {
            return;
        };
        let Some(runtime) = self.app.state.runtime_for_pane_in_workspace(
            &self.app.terminal_runtimes,
            workspace_index,
            pane,
        ) else {
            return;
        };
        if runtime.reported_cwd().is_some() {
            return;
        }
        let Some(pid) = runtime.child_pid() else {
            return;
        };
        let Some(probe_id) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.as_mut())
            .map(|host| {
                let probe_id = host.next_cwd_probe_id;
                host.next_cwd_probe_id = host.next_cwd_probe_id.saturating_add(1);
                host.cwd_probe_in_flight = Some(probe_id);
                host.next_cwd_probe = now + CONTEXT_CHECK_INTERVAL;
                probe_id
            })
        else {
            return;
        };
        let sender = self.server_event_tx.clone();
        tokio::task::spawn_blocking(move || {
            let cwd = crate::platform::pane_process_cwd(pid);
            let _ = sender.blocking_send(ServerEvent::TerminalHostCwdObserved(
                crate::server::terminal_host::CwdObservation {
                    client_id,
                    instance_id,
                    pane_id,
                    pid,
                    context_revision,
                    probe_id,
                    cwd,
                },
            ));
        });
    }

    pub(super) fn handle_terminal_host_cwd_observed(
        &mut self,
        observation: crate::server::terminal_host::CwdObservation,
    ) {
        let crate::server::terminal_host::CwdObservation {
            client_id,
            instance_id,
            pane_id,
            pid,
            context_revision,
            probe_id,
            cwd,
        } = observation;
        let current = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.as_mut())
            .filter(|host| host.terminal_id.as_str() == instance_id);
        let Some(host) = current else {
            return;
        };
        if host.cwd_probe_in_flight != Some(probe_id) {
            return;
        }
        host.cwd_probe_in_flight = None;
        if !host.context.visible
            || host.context.revision != context_revision
            || host.context.first_pane_id.as_deref() != Some(pane_id.as_str())
        {
            return;
        }
        let Some(cwd) = cwd.filter(|cwd| cwd.is_absolute()) else {
            return;
        };
        let Some((workspace_index, pane)) = self.app.parse_pane_id(&pane_id) else {
            return;
        };
        let Some(runtime) = self.app.state.runtime_for_pane_in_workspace(
            &self.app.terminal_runtimes,
            workspace_index,
            pane,
        ) else {
            return;
        };
        if runtime.child_pid() != Some(pid) || runtime.reported_cwd().is_some() {
            return;
        }
        let cwd = cwd.display().to_string();
        let Some(host) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.terminal_host.as_mut())
        else {
            return;
        };
        if host.context.cwd.as_deref() == Some(cwd.as_str()) {
            return;
        }
        let mut context = host.context.clone();
        context.cwd = Some(cwd);
        self.begin_terminal_host_context_update(client_id, context);
    }
}
