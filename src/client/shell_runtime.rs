use super::*;

pub(super) fn dispatch_client_shell_actions(
    actions: Vec<shell::ClientShellAction>,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    endpoints: &mut endpoint::EndpointRegistry,
    mut shell: Option<&mut shell::ClientShellState>,
    detached_process_children: &mut Vec<std::process::Child>,
    scheduled_activation: &mut Option<ClientLoopEvent>,
) -> Result<(Vec<crossterm::event::MouseEvent>, bool), ClientError> {
    let mut replay_mouse = Vec::new();
    let mut repaint = false;
    for action in actions {
        match action {
            shell::ClientShellAction::Shutdown {
                endpoint_id,
                generation,
                boot_id,
                request,
            } => {
                let current = endpoints.active_id() == &endpoint_id
                    && endpoints.active_surface_available()
                    && endpoints
                        .connection(&endpoint_id)
                        .is_some_and(|connection| {
                            connection.generation == generation
                                && connection.negotiation.supports_method("server.stop.v1")
                        })
                    && shell.as_deref().is_some_and(|shell| {
                        shell.shutdown_target_is_current(&endpoint_id, generation, &boot_id)
                    });
                let request_id = request.id.clone();
                if !current
                    || !endpoint_commands.send_now(
                        endpoint_id,
                        generation,
                        boot_id,
                        request,
                        endpoints,
                    )
                {
                    let Some(shell) = shell.as_deref_mut() else {
                        continue;
                    };
                    repaint |= shell.cancel_endpoint_request(&request_id);
                    repaint |= shell.receive_endpoint_unavailable(
                        "Shutdown was not sent: the connection changed or another action is pending."
                            .into(),
                    );
                }
            }
            shell::ClientShellAction::Endpoint {
                endpoint_id,
                boot_id,
                request,
            } => {
                if let Some(connection) = endpoints.connection(&endpoint_id).filter(|connection| {
                    endpoints.active_id() == &endpoint_id
                        && (endpoints.active_surface_available()
                            // The coherent target is visible before its input fence opens.
                            // Retain workspace navigation; sending remains gated below.
                            || (connection.surface_active
                                && matches!(
                                    request.method,
                                    crate::api::schema::Method::WorkspaceFocus(_)
                                )))
                }) {
                    endpoint_commands.enqueue(endpoint_id, connection.generation, boot_id, request);
                } else if let Some(shell) = shell.as_deref_mut() {
                    repaint |= shell.cancel_endpoint_request(&request.id);
                }
            }
            shell::ClientShellAction::ClipboardWrite(bytes) => {
                if crate::selection::write_osc52_bytes(&bytes) {
                    if let Some(shell) = shell.as_deref_mut() {
                        repaint |= shell.show_copy_feedback(std::time::Instant::now());
                    }
                }
            }
            shell::ClientShellAction::ActivateEndpoint {
                endpoint_id,
                target,
            } => {
                *scheduled_activation = Some(ClientLoopEvent::ActivateEndpoint {
                    endpoint_id,
                    target,
                    force: false,
                });
            }
            shell::ClientShellAction::PreviewFileLink { params, url } => {
                if let Some(shell) = shell.as_deref_mut() {
                    shell.open_terminal_link(endpoints, params, url, is_remote_client_process());
                    repaint = true;
                }
            }
            shell::ClientShellAction::OpenSafeWebUrl(url) => {
                if crate::app::actions::safe_web_url(&url).is_some() {
                    match crate::platform::open_url(&url) {
                        Ok(Some(child)) => detached_process_children.push(child),
                        Ok(None) => {}
                        Err(err) => warn!(err = %err, url = %url, "failed to open pane URL"),
                    }
                }
            }
            shell::ClientShellAction::ReplayMouse(events) => replay_mouse.extend(events),
            shell::ClientShellAction::Keybind(action) => {
                debug!(
                    ?action,
                    "client shell action awaits its presentation family"
                );
            }
        }
    }
    // A source-off-first handoff leaves the registry's committed identity pointing at a
    // deliberately surface-inactive source. Do not drain its retained queue into a server that
    // must reject it; completion below resumes the committed owner's lane.
    if endpoints.active_surface_available() {
        let active_endpoint = endpoints.active_id().clone();
        let cancelled = endpoint_commands.send_next(&active_endpoint, endpoints);
        if let Some(shell) = shell {
            for request_id in cancelled {
                repaint |= shell.cancel_endpoint_request(&request_id);
            }
        }
    }
    Ok((replay_mouse, repaint))
}

pub(super) fn client_shell_resize_message(
    shell: &shell::ClientShellState,
    cols: u16,
    rows: u16,
    cell_width_px: u32,
    cell_height_px: u32,
    pixel_mouse: bool,
) -> ClientMessage {
    ClientMessage::ClientShellResize {
        cell_width_px,
        cell_height_px,
        surface_size: shell.surface_size(cols, rows),
        pixel_mouse,
    }
}

/// Synchronize the optional terminal host without sending host traffic to remote
/// or older endpoints. Its input lease is always released before geometry changes.
pub(super) fn reconcile_terminal_host(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    activation_pending: bool,
) {
    if reconcile_terminal_host_inner(state, endpoints, activation_pending) {
        repaint_terminal_host(state);
    }
}

/// Reconcile without presenting, so a batch of input events can paint once.
fn reconcile_terminal_host_inner(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    activation_pending: bool,
) -> bool {
    let Some(shell) = state.shell.as_mut() else {
        return false;
    };
    let outcome =
        state
            .terminal_host
            .reconcile(shell, endpoints, state.reported_size, activation_pending);
    if outcome.resize && !activation_pending && endpoints.active_surface_available() {
        let resize = client_shell_resize_message(
            shell,
            state.reported_size.0,
            state.reported_size.1,
            state.reported_cell_size.0,
            state.reported_cell_size.1,
            state.pixel_geometry_exact && state.host_sgr_pixel_mouse == Some(true),
        );
        let _ = endpoints.send(&resize);
    }
    outcome.repaint
}

pub(super) fn repaint_terminal_host(state: &mut ClientState) {
    if state.presentation_frozen {
        return;
    }
    let (cleanup, frame) = match state.shell.as_mut() {
        Some(shell) => (
            shell.take_pending_graphics_cleanup(),
            shell.compose(state.reported_size.0, state.reported_size.1),
        ),
        None => return,
    };
    state.present_graphics(&cleanup);
    if let Some(frame) = frame {
        state.present_frame(frame);
    }
}

fn retire_terminal_host(state: &mut ClientState, endpoints: &mut endpoint::EndpointRegistry) {
    if let Some(shell) = state.shell.as_mut() {
        let outcome = state.terminal_host.retire(shell, endpoints);
        if outcome.repaint {
            state.request_repaint();
        }
    }
}

pub(super) fn sync_client_shell_keyboard_report_all(
    state: &mut ClientState,
) -> Result<(), ClientError> {
    let Some(shell) = state.shell.as_ref() else {
        return Ok(());
    };
    let desired = state.pane_keyboard_report_all || shell.host_keyboard_report_all_requested();
    if desired == state.keyboard_report_all_active {
        return Ok(());
    }
    crate::terminal_modes::set_host_kitty_keyboard_report_all(&mut io::stdout(), desired)
        .map_err(ClientError::ConnectionFailed)?;
    state.keyboard_report_all_active = desired;
    if let Some(shell) = state.shell.as_mut() {
        shell.set_host_reports_all_keys(desired);
    }
    Ok(())
}

pub(super) fn clear_endpoint_host_effects(
    state: &mut ClientState,
    host_mouse_capture_active: &std::sync::atomic::AtomicBool,
    host_sgr_pixels_active: &std::sync::atomic::AtomicBool,
) {
    state.endpoint_mouse_capture_requested = false;
    state.endpoint_sgr_pixels_requested = false;
    let enabled = if state.shell.is_some() {
        state.shell_mouse_capture_preference
    } else {
        state.direct_mouse_capture_preference
    };
    let sgr_pixels =
        super::effective_sgr_pixel_mouse(enabled, false, state.pixel_mouse_available());
    if enabled != state.mouse_capture_active
        || sgr_pixels != host_sgr_pixels_active.load(std::sync::atomic::Ordering::Acquire)
    {
        let _ = super::set_mouse_capture(enabled, sgr_pixels);
    }
    state.mouse_capture_active = enabled;
    host_mouse_capture_active.store(enabled, std::sync::atomic::Ordering::Release);
    host_sgr_pixels_active.store(sgr_pixels, std::sync::atomic::Ordering::Release);

    state.pane_keyboard_report_all = false;
    let _ = sync_client_shell_keyboard_report_all(state);
    let _ = crate::terminal_effects::write_window_title(&mut std::io::stdout(), None);
}

pub(super) fn apply_client_shell_input_source_changes(
    state: &mut ClientState,
    prefix_input_source: &mut impl crate::platform::PrefixInputSource,
) {
    let changes = state
        .shell
        .as_mut()
        .map(shell::ClientShellState::take_input_source_changes)
        .unwrap_or_default();
    for active in changes {
        if active {
            prefix_input_source.switch_to_ascii();
        } else {
            prefix_input_source.restore();
        }
    }
}

fn install_pending_activation(
    state: &mut ClientState,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    pending: &mut Option<endpoint::PendingEndpointActivation>,
    next_surface_serial: &mut u64,
    activation: endpoint::PendingEndpointActivation,
) {
    // A fresh target epoch must not replay navigation retained by an abandoned handoff.
    let mut retired = endpoint_commands.retire_lane(activation.target());
    if let Some(source) = activation.source_command_lane() {
        retired.extend(endpoint_commands.retire_lane(source));
    }
    if let Some(shell) = state.shell.as_mut() {
        for request_id in retired {
            shell.cancel_endpoint_request(&request_id);
        }
    }
    *next_surface_serial = next_surface_serial.saturating_add(1);
    state.freeze_presentation();
    *pending = Some(activation);
}

fn local_activation_metadata_ready(
    state: &ClientState,
    endpoints: &endpoint::EndpointRegistry,
) -> bool {
    endpoints
        .connection(&endpoint::ClientEndpointId::Local)
        .is_some_and(|connection| {
            state.shell.as_ref().is_some_and(|shell| {
                shell
                    .endpoint_snapshot_identity(
                        &endpoint::ClientEndpointId::Local,
                        connection.generation,
                    )
                    .is_some()
            })
        })
}

pub(super) fn take_ready_local_activation(
    state: &mut ClientState,
    endpoints: &endpoint::EndpointRegistry,
) -> Option<ClientLoopEvent> {
    if !local_activation_metadata_ready(state, endpoints) {
        return None;
    }
    state
        .deferred_local_activation
        .take()
        .map(|intent| ClientLoopEvent::ActivateEndpoint {
            endpoint_id: intent.endpoint_id,
            target: intent.target,
            force: false,
        })
}

pub(super) fn begin_endpoint_activation(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    pending: &mut Option<endpoint::PendingEndpointActivation>,
    next_surface_serial: &mut u64,
    endpoint_id: endpoint::ClientEndpointId,
    target: Option<shell::ClientEndpointFocusTarget>,
    force: bool,
    now: std::time::Instant,
    scheduled_activation: &mut Option<ClientLoopEvent>,
) -> Result<(), ClientError> {
    #[cfg(windows)]
    if target.as_ref().is_some_and(|target| {
        !state
            .shell
            .as_ref()
            .is_some_and(|shell| shell.notification_target_is_current(&endpoint_id, target))
    }) {
        return Ok(());
    }
    state.deferred_local_activation = None;
    if endpoint_id.is_local() && !local_activation_metadata_ready(state, endpoints) {
        state.deferred_local_activation = Some(endpoint::EndpointActivationIntent {
            endpoint_id,
            target,
        });
        if let Some(shell) = state.shell.as_mut() {
            shell.receive_endpoint_unavailable(
                "Local is reconnecting; selection will resume when it is ready".into(),
            );
        }
        return Ok(());
    }
    let replace_pending = endpoint_id.is_local()
        && pending
            .as_ref()
            .is_some_and(|activation| !activation.can_retarget(&endpoint_id));
    if !replace_pending {
        if let Some(activation) = pending.as_mut() {
            if activation.can_retarget(&endpoint_id) {
                let retarget_error = activation.retarget(target, endpoints).err();
                if let Some(error) = retarget_error {
                    rollback_endpoint_activation(state, endpoints, pending, error, false);
                }
            } else {
                // Once rollback starts, even a request for the original target is a new intent.
                // Retain it until restoration finishes; Local can instead abandon this handoff.
                let outcome = activation.supersede(endpoint_id, target, endpoints);
                if let endpoint::ActivationRollback::Unavailable(message) = outcome {
                    *pending = None;
                    present_handoff_unavailable(state, message, None);
                }
            }
            return Ok(());
        }
    }
    let already_active = !replace_pending
        && !force
        && endpoints.active_id() == &endpoint_id
        && endpoints
            .connection(&endpoint_id)
            .is_some_and(|connection| connection.surface_active);
    if already_active {
        if let (Some(shell), Some(target)) = (state.shell.as_mut(), target) {
            let actions = shell.focus_endpoint_target(target);
            let (_, repaint) = dispatch_client_shell_actions(
                actions,
                endpoint_commands,
                endpoints,
                Some(shell),
                &mut state.detached_process_children,
                scheduled_activation,
            )?;
            if repaint {
                if let Some(frame) = shell.compose(state.reported_size.0, state.reported_size.1) {
                    state.present_frame(frame);
                }
            }
        }
        return Ok(());
    }
    let Some(shell) = state.shell.as_ref() else {
        return Ok(());
    };
    let resize = client_shell_resize_message(
        shell,
        state.reported_size.0,
        state.reported_size.1,
        state.reported_cell_size.0,
        state.reported_cell_size.1,
        state.pixel_mouse_available(),
    );
    let prepared = endpoint::PendingEndpointActivation::prepare(
        shell,
        endpoints,
        endpoint_id.clone(),
        target,
        resize,
        *next_surface_serial,
        now,
    );
    match prepared.and_then(|mut activation| {
        // Close and release the old dock before source-off/focus loss. Prepare
        // has already validated the handoff, so failed preflight leaves it alone.
        retire_terminal_host(state, endpoints);
        if let Some(shell) = state.shell.as_ref() {
            let resize = client_shell_resize_message(
                shell,
                state.reported_size.0,
                state.reported_size.1,
                state.reported_cell_size.0,
                state.reported_cell_size.1,
                state.pixel_mouse_available(),
            );
            activation
                .update_resize(resize, endpoints)
                .map_err(endpoint::ActivationBeginError::Preflight)?;
        }
        // Preserve the old transaction if Local fails preflight. After retiring it,
        // all send failures belong to the prepared replacement's rollback path.
        if replace_pending {
            if let Some(previous) = pending.take() {
                previous.abandon(endpoints);
            }
        }
        activation.start(endpoints)
    }) {
        Ok(activation) => install_pending_activation(
            state,
            endpoint_commands,
            pending,
            next_surface_serial,
            activation,
        ),
        Err(endpoint::ActivationBeginError::Preflight(error)) => {
            if let Some(shell) = state.shell.as_mut() {
                shell.receive_endpoint_unavailable(format!(
                    "{}: {error}",
                    shell.endpoint_label(&endpoint_id)
                ));
            }
        }
        Err(endpoint::ActivationBeginError::Partial { activation, error }) => {
            // A send error is not evidence that its peer did not observe the write. Freeze and
            // retain the lifecycle object before rollback so no source or target output can be
            // projected until one ownership path has been proved again.
            install_pending_activation(
                state,
                endpoint_commands,
                pending,
                next_surface_serial,
                *activation,
            );
            rollback_endpoint_activation(
                state,
                endpoints,
                pending,
                format!(
                    "{}: {error}",
                    state
                        .shell
                        .as_ref()
                        .map(|shell| shell.endpoint_label(&endpoint_id).to_owned())
                        .unwrap_or_else(|| format!("{endpoint_id:?}"))
                ),
                false,
            );
        }
    }
    Ok(())
}

pub(super) fn complete_endpoint_activation(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    pending: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
) -> Result<Option<ClientLoopEvent>, ClientError> {
    let sync_endpoint = pending
        .as_ref()
        .and_then(endpoint::PendingEndpointActivation::presentation_sync_endpoint)
        .cloned();
    if let Some(endpoint_id) = sync_endpoint.as_ref() {
        state.replay_host_theme(endpoints, endpoint_id);
    }
    let completion = {
        let Some(activation) = pending.as_mut() else {
            return Ok(None);
        };
        let Some(shell) = state.shell.as_mut() else {
            return Ok(None);
        };
        match activation.complete(shell, endpoints) {
            Ok(completion) => completion,
            Err(error) => {
                shell.receive_endpoint_unavailable(error);
                return Ok(None);
            }
        }
    };

    if matches!(
        completion,
        endpoint::ActivationCompletion::AwaitingPresentationSync { .. }
    ) {
        // The coherent target frame can replace the frozen source now, but the registry keeps
        // pane input disabled until a second projection epoch has replayed host modes/effects.
        state.unfreeze_presentation();
        let (cleanup, frame) = {
            let shell = state.shell.as_mut().expect("checked client shell");
            (
                shell.take_pending_graphics_cleanup(),
                shell.compose(state.reported_size.0, state.reported_size.1),
            )
        };
        state.present_graphics(&cleanup);
        if let Some(frame) = frame {
            state.present_frame(frame);
        }
        return Ok(None);
    }
    if completion == endpoint::ActivationCompletion::AwaitingPresentationEffects {
        return Ok(None);
    }

    let _ = pending.take();
    endpoints.unfreeze_input();
    let successor = match completion {
        endpoint::ActivationCompletion::RestoredSource {
            error,
            successor: next,
            ..
        } => {
            if next.is_none() {
                if let Some(shell) = state.shell.as_mut() {
                    shell.receive_endpoint_unavailable(error);
                }
            }
            next
        }
        endpoint::ActivationCompletion::Activated => None,
        endpoint::ActivationCompletion::AwaitingPresentationSync { .. }
        | endpoint::ActivationCompletion::AwaitingPresentationEffects => unreachable!(),
    };
    state.unfreeze_presentation();
    reconcile_terminal_host(state, endpoints, false);
    if successor.is_none() {
        let active_endpoint = endpoints.active_id().clone();
        let cancelled = endpoint_commands.send_next(&active_endpoint, endpoints);
        if let Some(shell) = state.shell.as_mut() {
            for request_id in cancelled {
                shell.cancel_endpoint_request(&request_id);
            }
        }
    }
    let (cleanup, frame) = {
        let shell = state.shell.as_mut().expect("checked client shell");
        (
            shell.take_pending_graphics_cleanup(),
            shell.compose(state.reported_size.0, state.reported_size.1),
        )
    };
    state.present_graphics(&cleanup);
    if let Some(frame) = frame {
        state.present_frame(frame);
    }
    // A Local selection made while reconnecting is newer than this transaction's successor.
    if let Some(intent) = successor.filter(|_| state.deferred_local_activation.is_none()) {
        return Ok(Some(ClientLoopEvent::ActivateEndpoint {
            endpoint_id: intent.endpoint_id,
            target: intent.target,
            force: true,
        }));
    }
    Ok(None)
}

pub(super) fn present_endpoint_connection_failure(
    state: &mut ClientState,
    endpoint_id: &endpoint::ClientEndpointId,
    status: endpoint::ClientEndpointStatus,
    message: String,
) {
    let active_failure = state
        .shell
        .as_ref()
        .is_some_and(|shell| shell.endpoint_is_active(endpoint_id));
    if active_failure {
        state.freeze_presentation();
    }
    let unavailable = state.shell.as_mut().and_then(|shell| {
        shell.set_endpoint_status(endpoint_id, status);
        shell.set_machine_diagnostic(endpoint_id, message.clone());
        let requested = shell.report_machine_retry(endpoint_id);
        (active_failure && status == endpoint::ClientEndpointStatus::Attention && !requested)
            .then(|| format!("{}: {message}", shell.endpoint_label(endpoint_id)))
    });
    if let Some(message) = unavailable {
        present_handoff_unavailable(state, message, Some(endpoint_id));
    } else if let Some(frame) = state
        .shell
        .as_mut()
        .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1))
    {
        if active_failure {
            state.present_frozen_chrome(frame);
        } else {
            state.present_frame(frame);
        }
    }
}

pub(super) fn present_handoff_unavailable(
    state: &mut ClientState,
    message: String,
    machine: Option<&endpoint::ClientEndpointId>,
) {
    // An unavailable committed endpoint has no presentation lease. Keep all pane input and late
    // source output blocked, while allowing this client-owned chrome frame through the freeze.
    state.freeze_presentation();
    let frame = state.shell.as_mut().and_then(|shell| {
        if let Some(machine) = machine {
            shell.receive_machine_unavailable(machine, message);
        } else {
            shell.receive_endpoint_unavailable(message);
        }
        shell.compose(state.reported_size.0, state.reported_size.1)
    });
    if let Some(frame) = frame {
        state.present_frozen_chrome(frame);
    }
}

pub(super) fn rollback_endpoint_activation(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    pending: &mut Option<endpoint::PendingEndpointActivation>,
    error: String,
    source_release_rejected: bool,
) {
    let Some(activation) = pending.as_mut() else {
        return;
    };
    match activation.rollback(endpoints, error.clone(), source_release_rejected) {
        endpoint::ActivationRollback::Pending => state.freeze_presentation(),
        endpoint::ActivationRollback::Unavailable(message) => {
            *pending = None;
            // No endpoint has been proven safe to present. Keep pane input frozen, but render
            // the client-owned unavailable chrome rather than silently swallowing the error.
            present_handoff_unavailable(state, message, None);
        }
    }
}

pub(super) fn handle_endpoint_disconnect(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    supervisors: &mut endpoint::EndpointSupervisors,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_id: &endpoint::ClientEndpointId,
    generation: u64,
    now: std::time::Instant,
    notice: &str,
) -> bool {
    if state.terminal_host.owns_connection(endpoint_id, generation) {
        retire_terminal_host(state, endpoints);
    }
    supervisors.disconnected(endpoint_id, generation, now);
    #[cfg(unix)]
    state.retire_endpoint_graphics(endpoint_id, generation);
    if pending_activation
        .as_ref()
        .is_some_and(|pending| pending.involves_endpoint(endpoint_id))
    {
        let outcome = pending_activation
            .as_mut()
            .expect("checked pending activation")
            .endpoint_disconnected(
                endpoints,
                endpoint_id,
                format!("endpoint connection was lost while activating {notice}"),
            );
        match outcome {
            endpoint::ActivationRollback::Pending => {}
            endpoint::ActivationRollback::Unavailable(error) => {
                *pending_activation = None;
                present_handoff_unavailable(state, error, None);
            }
        }
    }
    let endpoint_was_active = endpoints.active_id() == endpoint_id;
    let cancelled = endpoint_commands.disconnect(endpoint_id);
    let unavailable = state.shell.as_mut().and_then(|shell| {
        for request_id in cancelled {
            shell.cancel_endpoint_request(&request_id);
        }
        shell.mark_endpoint_disconnected(endpoint_id);
        endpoint_was_active.then(|| format!("{} {notice}", shell.endpoint_label(endpoint_id)))
    });
    if let Some(message) = unavailable {
        present_handoff_unavailable(state, message, Some(endpoint_id));
    } else if let Some(frame) = state
        .shell
        .as_mut()
        .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1))
    {
        state.present_frame(frame);
    }
    endpoint_was_active
}

pub(super) fn handle_endpoint_attention(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    supervisors: &mut endpoint::EndpointSupervisors,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_id: &endpoint::ClientEndpointId,
    generation: u64,
    now: std::time::Instant,
    message: String,
) -> bool {
    if state.terminal_host.owns_connection(endpoint_id, generation) {
        retire_terminal_host(state, endpoints);
    }
    endpoints.disconnect(endpoint_id);
    supervisors.record_status(
        endpoint_id,
        generation,
        endpoint::ClientEndpointStatus::Attention,
        now,
    );
    #[cfg(unix)]
    state.retire_endpoint_graphics(endpoint_id, generation);
    if pending_activation
        .as_ref()
        .is_some_and(|pending| pending.involves_endpoint(endpoint_id))
    {
        let outcome = pending_activation
            .as_mut()
            .expect("checked pending activation")
            .endpoint_disconnected(
                endpoints,
                endpoint_id,
                "endpoint reported attention while activating".into(),
            );
        if let endpoint::ActivationRollback::Unavailable(error) = outcome {
            *pending_activation = None;
            present_handoff_unavailable(state, error, None);
        }
    }
    let endpoint_was_active = endpoints.active_id() == endpoint_id;
    let cancelled = endpoint_commands.disconnect(endpoint_id);
    let unavailable = state.shell.as_mut().and_then(|shell| {
        for request_id in cancelled {
            shell.cancel_endpoint_request(&request_id);
        }
        shell.set_endpoint_status(endpoint_id, endpoint::ClientEndpointStatus::Attention);
        shell.set_machine_diagnostic(endpoint_id, message.clone());
        endpoint_was_active.then(|| format!("{}: {message}", shell.endpoint_label(endpoint_id)))
    });
    if let Some(message) = unavailable {
        present_handoff_unavailable(state, message, Some(endpoint_id));
    } else if let Some(frame) = state
        .shell
        .as_mut()
        .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1))
    {
        state.present_frame(frame);
    }
    endpoint_was_active
}

pub(super) fn install_client_shell_snapshot(
    state: &mut ClientState,
    endpoint_id: &endpoint::ClientEndpointId,
    snapshot: Box<crate::protocol::ClientShellSnapshot>,
    projection_pending: bool,
    endpoints: &mut endpoint::EndpointRegistry,
    prefix_input_source: &mut impl crate::platform::PrefixInputSource,
) -> Result<(), ClientError> {
    let Some(connection) = endpoints.connection(endpoint_id) else {
        return Ok(());
    };
    let generation = connection.generation;
    let project_snapshot =
        !projection_pending && endpoints.active_id() == endpoint_id && connection.surface_active;
    let snapshot_focus = (
        snapshot.focused_workspace_id.clone(),
        snapshot.focused_tab_id.clone(),
    );
    let pixel_mouse_available = state.pixel_mouse_available();
    let (composed, resize, graphics_cleanup) = if let Some(shell) = &mut state.shell {
        let waits_for_selected_surface = projection_pending
            || (endpoints.active_id() == endpoint_id
                && !project_snapshot
                && shell.has_presented_surface());
        let previous_size = shell.surface_size(state.reported_size.0, state.reported_size.1);
        if !waits_for_selected_surface {
            shell.set_endpoint_status(endpoint_id, endpoint::ClientEndpointStatus::Online);
        }
        if project_snapshot {
            shell.set_endpoint_snapshot_for_generation(endpoint_id, generation, snapshot);
            state
                .terminal_host
                .snapshot_changed(shell, snapshot_focus.0, snapshot_focus.1);
        } else {
            shell.cache_endpoint_snapshot_inactive_for_generation(
                endpoint_id,
                generation,
                snapshot,
            );
        }
        let graphics_cleanup = shell.take_pending_graphics_cleanup();
        let next_size = shell.surface_size(state.reported_size.0, state.reported_size.1);
        (
            shell.compose(state.reported_size.0, state.reported_size.1),
            (previous_size != next_size).then(|| {
                client_shell_resize_message(
                    shell,
                    state.reported_size.0,
                    state.reported_size.1,
                    state.reported_cell_size.0,
                    state.reported_cell_size.1,
                    pixel_mouse_available,
                )
            }),
            graphics_cleanup,
        )
    } else {
        (None, None, Vec::new())
    };
    apply_client_shell_input_source_changes(state, prefix_input_source);
    state.present_graphics(&graphics_cleanup);
    if let Some(resize) = resize {
        endpoints.send_to(endpoint_id, &resize);
    }
    if let Some(frame) = composed {
        if projection_pending {
            state.present_frame(frame);
        } else {
            state.present_frozen_chrome(frame);
        }
    }
    Ok(())
}

pub(super) fn finish_client_shell_input(
    state: &mut ClientState,
    outcome: shell::ClientShellInput,
    frame: Option<super::frame_output::ComposedFrame>,
    endpoints: &mut endpoint::EndpointRegistry,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    prefix_input_source: &mut impl crate::platform::PrefixInputSource,
    scheduled_activation: &mut Option<ClientLoopEvent>,
) -> Result<bool, ClientError> {
    finish_client_shell_input_inner(
        state,
        outcome,
        frame,
        endpoints,
        pending_activation,
        endpoint_commands,
        prefix_input_source,
        scheduled_activation,
        false,
        None,
    )
    .map(|(detach, _)| detach)
}

// Batching parsed input still needs each event's focus and target to be sent
// in order; presentation can be deferred until the complete batch is handled.
#[allow(clippy::too_many_arguments)] // The batch and single-event paths share the same transport state.
fn finish_client_shell_input_inner(
    state: &mut ClientState,
    mut outcome: shell::ClientShellInput,
    frame: Option<super::frame_output::ComposedFrame>,
    endpoints: &mut endpoint::EndpointRegistry,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    prefix_input_source: &mut impl crate::platform::PrefixInputSource,
    scheduled_activation: &mut Option<ClientLoopEvent>,
    defer_repaint: bool,
    captured_focus: Option<bool>,
) -> Result<(bool, bool), ClientError> {
    apply_client_shell_input_source_changes(state, prefix_input_source);
    if state
        .shell
        .as_mut()
        .is_some_and(shell::ClientShellState::take_notes_resize_pending)
    {
        outcome.resize = true;
        outcome.repaint = true;
    }
    let mut repaint = defer_repaint && outcome.repaint;
    let had_actions = !outcome.actions.is_empty();
    let reconcile = outcome.repaint || outcome.resize || had_actions;
    let had_host_instance = state.terminal_host.has_instance();
    let mut dock_events = std::mem::take(&mut outcome.dock_events);
    // Releases belong to the previous focus/geometry. Send them before any
    // focus or size change, and send focus-in before new host input.
    let first_input = dock_events
        .iter()
        .position(|(_, event)| {
            !matches!(
                event,
                crate::protocol::ClientPaneInputEvent::Key {
                    kind: crate::protocol::ClientKeyKind::Release,
                    ..
                } | crate::protocol::ClientPaneInputEvent::Mouse {
                    kind: crate::protocol::ClientMouseKind::Up(_),
                    ..
                }
            )
        })
        .unwrap_or(dock_events.len());
    let new_input = dock_events.split_off(first_input);
    state.terminal_host.send_input(endpoints, dock_events);
    if reconcile && had_host_instance {
        let changed = reconcile_terminal_host_inner(state, endpoints, pending_activation.is_some());
        if defer_repaint {
            repaint |= changed;
        } else if changed {
            repaint_terminal_host(state);
        }
    }
    if pending_activation.is_none() {
        if let (Some((instance_id, _)), Some(shell)) = (new_input.first(), state.shell.as_ref()) {
            state
                .terminal_host
                .focus_for_input(endpoints, instance_id, shell, captured_focus);
        }
    }
    let remote_input = state.terminal_host.remote.is_some() && !new_input.is_empty();
    state.terminal_host.send_input(endpoints, new_input);
    if outcome.detach {
        let _ = write_to_server(endpoints, &ClientMessage::Detach);
        return Ok((true, repaint));
    }
    if outcome.resize {
        let shell = state.shell.as_ref().expect("shell mode remains active");
        let resize = client_shell_resize_message(
            shell,
            state.reported_size.0,
            state.reported_size.1,
            state.reported_cell_size.0,
            state.reported_cell_size.1,
            state.pixel_mouse_available(),
        );
        if let Some(activation) = pending_activation.as_mut() {
            if let Err(error) = activation.update_resize(resize, endpoints) {
                rollback_endpoint_activation(state, endpoints, pending_activation, error, false);
            }
        } else {
            let _ = write_to_server(endpoints, &resize);
        }
    }
    #[cfg(not(windows))]
    if outcome.query_host_appearance {
        query_host_terminal_appearance();
    }
    if outcome.query_host_theme {
        query_host_terminal_theme();
    }
    sync_client_shell_keyboard_report_all(state)?;
    let (replay, dispatch_repaint) = dispatch_client_shell_actions(
        outcome.actions,
        endpoint_commands,
        endpoints,
        state.shell.as_mut(),
        &mut state.detached_process_children,
        scheduled_activation,
    )?;
    let frame = if dispatch_repaint && defer_repaint {
        repaint = true;
        None
    } else if dispatch_repaint {
        state
            .shell
            .as_mut()
            .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1))
    } else {
        frame
    };
    debug_assert!(
        replay.is_empty(),
        "mouse replay only follows endpoint results"
    );
    let active_endpoint_online = state
        .shell
        .as_ref()
        .is_none_or(|shell| shell.endpoint_is_online(endpoints.active_id()))
        && endpoints.active_surface_available();
    for request in outcome.requests {
        if let ClientMessage::ClientShellHostTheme { update } = &request {
            state.record_host_theme_update(update);
            if let Some(activation) = pending_activation.as_mut() {
                if let Err(error) = activation.update_host_theme(update.clone(), endpoints) {
                    rollback_endpoint_activation(
                        state,
                        endpoints,
                        pending_activation,
                        error,
                        false,
                    );
                }
                continue;
            }
            if endpoints.active_surface_available() {
                write_to_server(endpoints, &request).map_err(ClientError::ConnectionLost)?;
            }
            continue;
        }
        // Host focus belongs to a pending target even when the source has gone offline or has
        // already had its surface revoked. Route it before the ordinary source-online gate.
        if let ClientMessage::ClientShellFocus { focused } = request {
            if let Some(activation) = pending_activation.as_mut() {
                if let Err(error) = activation.update_host_focus(focused, endpoints) {
                    rollback_endpoint_activation(
                        state,
                        endpoints,
                        pending_activation,
                        error,
                        false,
                    );
                }
                continue;
            }
            if active_endpoint_online {
                write_to_server(endpoints, &ClientMessage::ClientShellFocus { focused })
                    .map_err(ClientError::ConnectionLost)?;
            }
            continue;
        }
        if !active_endpoint_online {
            continue;
        }
        if pending_activation.is_some() {
            // Pane input and non-focus host effects do not cross the frozen handoff boundary.
            continue;
        }
        write_to_server(endpoints, &request).map_err(ClientError::ConnectionLost)?;
    }
    if let Some(frame) = frame {
        if pending_activation.is_some() {
            state.present_frame(frame);
        } else {
            state.present_frozen_chrome(frame);
        }
    }
    if (reconcile && (!had_host_instance || had_actions)) || remote_input {
        let changed = reconcile_terminal_host_inner(state, endpoints, pending_activation.is_some());
        if defer_repaint {
            repaint |= changed;
        } else if changed {
            repaint_terminal_host(state);
        }
    }
    Ok((false, repaint))
}

#[derive(PartialEq, Eq)]
enum InputBatchTarget {
    Pane(String),
    Dock(String),
}

/// Even individually valid events can exceed the endpoint's payload or
/// expanded-event limits when combined. This bound leaves room for JSON
/// escaping when 256 events are carried by a terminal-host control message.
fn input_event_can_batch(event: &crate::protocol::ClientPaneInputEvent) -> bool {
    use crate::protocol::{ClientMouseKind, ClientPaneInputEvent};

    match event {
        ClientPaneInputEvent::Paste(_) => false,
        ClientPaneInputEvent::TextCommit(text) => text.len() <= 256,
        ClientPaneInputEvent::Key {
            repeat_count,
            generated_text,
            ..
        } => *repeat_count <= 1 && generated_text.as_ref().is_none_or(|text| text.len() <= 256),
        ClientPaneInputEvent::Mouse {
            kind: ClientMouseKind::ScrollUp | ClientMouseKind::ScrollDown,
            lines,
            ..
        } => *lines <= 16,
        ClientPaneInputEvent::Mouse { .. } => true,
    }
}

/// Only outcomes containing pure input may be delayed and combined. Actions,
/// focus transitions, paint, resize, and host effects are ordering barriers.
fn input_batch_target(outcome: &shell::ClientShellInput) -> Option<(InputBatchTarget, usize)> {
    if outcome.detach
        || outcome.repaint
        || outcome.resize
        || outcome.query_host_appearance
        || outcome.query_host_theme
        || !outcome.actions.is_empty()
    {
        return None;
    }
    match (outcome.requests.as_slice(), outcome.dock_events.as_slice()) {
        ([ClientMessage::ClientShellPaneInput { pane_id, events }], [])
            if !events.is_empty() && events.iter().all(input_event_can_batch) =>
        {
            Some((InputBatchTarget::Pane(pane_id.clone()), events.len()))
        }
        ([], [(instance_id, _), ..])
            if outcome
                .dock_events
                .iter()
                .all(|(id, event)| id == instance_id && input_event_can_batch(event)) =>
        {
            Some((
                InputBatchTarget::Dock(instance_id.clone()),
                outcome.dock_events.len(),
            ))
        }
        _ => None,
    }
}

fn append_input_batch(target: &mut shell::ClientShellInput, mut next: shell::ClientShellInput) {
    if let (
        [ClientMessage::ClientShellPaneInput { events, .. }],
        [ClientMessage::ClientShellPaneInput {
            events: next_events,
            ..
        }],
    ) = (target.requests.as_mut_slice(), next.requests.as_mut_slice())
    {
        events.append(next_events);
    } else {
        target.dock_events.append(&mut next.dock_events);
    }
}

/// Interpret parsed events in order, combining only contiguous input for one
/// target; present once after the complete batch.
#[allow(clippy::too_many_arguments)] // Shares the single-event transport and activation state.
pub(super) fn finish_ordered_raw_events(
    state: &mut ClientState,
    events: Vec<crate::raw_input::RawInputEvent>,
    endpoints: &mut endpoint::EndpointRegistry,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    prefix_input_source: &mut impl crate::platform::PrefixInputSource,
    scheduled_activation: &mut Option<ClientLoopEvent>,
) -> Result<bool, ClientError> {
    if !state.terminal_host.has_instance() {
        // There cannot be a dock input target until an asynchronous Opened
        // message installs an instance. Preserve the original fast path.
        let shell = state.shell.as_mut().expect("shell mode remains active");
        let outcome = shell.handle_raw_events(events);
        let frame = outcome
            .repaint
            .then(|| shell.compose(state.reported_size.0, state.reported_size.1))
            .flatten();
        return finish_client_shell_input(
            state,
            outcome,
            frame,
            endpoints,
            pending_activation,
            endpoint_commands,
            prefix_input_source,
            scheduled_activation,
        );
    }
    let mut repaint = false;
    {
        let mut send = |state: &mut ClientState, outcome, captured_focus| {
            let (detach, changed) = finish_client_shell_input_inner(
                state,
                outcome,
                None,
                endpoints,
                pending_activation,
                endpoint_commands,
                prefix_input_source,
                scheduled_activation,
                true,
                captured_focus,
            )?;
            repaint |= changed;
            Ok::<_, ClientError>(detach)
        };
        let mut pending: Option<(
            InputBatchTarget,
            usize,
            Option<bool>,
            shell::ClientShellInput,
        )> = None;
        if events.is_empty() {
            let outcome = state
                .shell
                .as_mut()
                .expect("shell mode remains active")
                .handle_raw_events(Vec::new());
            if send(state, outcome, None)? {
                return Ok(true);
            }
        } else {
            for event in events {
                let outcome = state
                    .shell
                    .as_mut()
                    .expect("shell mode remains active")
                    .handle_raw_events(vec![event]);
                let target = input_batch_target(&outcome)
                    .filter(|(_, len)| *len <= crate::protocol::terminal_host::MAX_INPUT_EVENTS);
                if let Some((target, count)) = target {
                    let joins = pending.as_ref().is_some_and(|(old, len, _, _)| {
                        *old == target
                            && len + count <= crate::protocol::terminal_host::MAX_INPUT_EVENTS
                    });
                    if joins {
                        let (_, len, _, batch) = pending.as_mut().expect("checked pending batch");
                        *len += count;
                        append_input_batch(batch, outcome);
                    } else {
                        if let Some((_, _, focus, batch)) = pending.take() {
                            if send(state, batch, focus)? {
                                return Ok(true);
                            }
                        }
                        // Handling the next event can change focus before this
                        // batch is sent; retain the focus at input time.
                        let focus = matches!(&target, InputBatchTarget::Dock(_)).then(|| {
                            state
                                .shell
                                .as_ref()
                                .is_some_and(|shell| shell.dock_is_focused())
                        });
                        pending = Some((target, count, focus, outcome));
                    }
                } else {
                    if let Some((_, _, focus, batch)) = pending.take() {
                        if send(state, batch, focus)? {
                            return Ok(true);
                        }
                    }
                    if send(state, outcome, None)? {
                        return Ok(true);
                    }
                }
            }
            if let Some((_, _, focus, batch)) = pending {
                if send(state, batch, focus)? {
                    return Ok(true);
                }
            }
        }
    }
    if repaint {
        let frame = state
            .shell
            .as_mut()
            .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1));
        if let Some(frame) = frame {
            if pending_activation.is_some() {
                state.present_frame(frame);
            } else {
                state.present_frozen_chrome(frame);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_batch_limits_utf8_bytes_repeats_and_scroll_expansion() {
        use crate::protocol::{ClientMouseKind, ClientMousePosition, ClientPaneInputEvent};
        use crossterm::event::{KeyCode, KeyModifiers};

        assert!(input_event_can_batch(&ClientPaneInputEvent::TextCommit(
            "é".repeat(128)
        )));
        assert!(!input_event_can_batch(&ClientPaneInputEvent::TextCommit(
            "é".repeat(129)
        )));
        assert!(!input_event_can_batch(&ClientPaneInputEvent::Paste(
            "x".into()
        )));
        let key = |count| {
            ClientPaneInputEvent::from_terminal_key(
                crate::input::TerminalKey::new(KeyCode::Left, KeyModifiers::empty())
                    .with_repeat_count(count),
            )
            .unwrap()
        };
        assert!(input_event_can_batch(&key(1)));
        assert!(!input_event_can_batch(&key(2)));
        let scroll = |lines| ClientPaneInputEvent::Mouse {
            kind: ClientMouseKind::ScrollUp,
            position: ClientMousePosition::Cell { column: 0, row: 0 },
            geometry: None,
            modifiers: 0,
            lines,
        };
        assert!(input_event_can_batch(&scroll(16)));
        assert!(!input_event_can_batch(&scroll(17)));
    }

    #[test]
    fn host_color_reaches_server_before_first_snapshot() {
        #[derive(Clone)]
        struct Capture(std::sync::Arc<std::sync::Mutex<Vec<ClientMessage>>>);

        impl endpoint::EndpointTransport for Capture {
            fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
                self.0.lock().unwrap().push(message.clone());
                Ok(())
            }
        }

        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut endpoints = endpoint::EndpointRegistry::new(
            Capture(sent.clone()),
            1,
            endpoint::EndpointNegotiation::new(Vec::new(), Vec::new()),
        );
        let mut state = ClientState::test_new();
        assert!(!state
            .shell
            .as_ref()
            .unwrap()
            .endpoint_is_online(&endpoint::ClientEndpointId::Local));
        let outcome = state.shell.as_mut().unwrap().handle_raw_events(vec![
            crate::raw_input::RawInputEvent::HostDefaultColor {
                kind: crate::terminal_theme::DefaultColorKind::Background,
                color: crate::terminal_theme::RgbColor {
                    r: 0x11,
                    g: 0x22,
                    b: 0x33,
                },
            },
        ]);
        let mut pending_activation = None;
        let mut endpoint_commands = endpoint_commands::EndpointCommands::default();
        let mut prefix_input_source = crate::platform::RealPrefixInputSource::default();
        let mut scheduled_activation = None;
        finish_client_shell_input(
            &mut state,
            outcome,
            None,
            &mut endpoints,
            &mut pending_activation,
            &mut endpoint_commands,
            &mut prefix_input_source,
            &mut scheduled_activation,
        )
        .unwrap();

        assert_eq!(
            *sent.lock().unwrap(),
            vec![ClientMessage::ClientShellHostTheme {
                update: crate::protocol::ClientHostThemeUpdate::DefaultColor {
                    kind: crate::protocol::ClientHostDefaultColorKind::Background,
                    color: crate::protocol::ClientHostColor {
                        r: 0x11,
                        g: 0x22,
                        b: 0x33,
                    },
                },
            }]
        );

        let local = endpoint::ClientEndpointId::Local;
        assert!(endpoints.set_surface_active(&local, false));
        let outcome = state.shell.as_mut().unwrap().handle_raw_events(vec![
            crate::raw_input::RawInputEvent::HostDefaultColor {
                kind: crate::terminal_theme::DefaultColorKind::Foreground,
                color: crate::terminal_theme::RgbColor { r: 4, g: 5, b: 6 },
            },
        ]);
        finish_client_shell_input(
            &mut state,
            outcome,
            None,
            &mut endpoints,
            &mut pending_activation,
            &mut endpoint_commands,
            &mut prefix_input_source,
            &mut scheduled_activation,
        )
        .unwrap();
        assert_eq!(sent.lock().unwrap().len(), 1);

        assert!(endpoints.set_surface_active(&local, true));
        state.replay_host_theme(&mut endpoints, &local);
        let messages = sent.lock().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1], messages[0]);
        assert_eq!(
            messages[2],
            ClientMessage::ClientShellHostTheme {
                update: crate::protocol::ClientHostThemeUpdate::DefaultColor {
                    kind: crate::protocol::ClientHostDefaultColorKind::Foreground,
                    color: crate::protocol::ClientHostColor { r: 4, g: 5, b: 6 },
                },
            }
        );
    }
}
