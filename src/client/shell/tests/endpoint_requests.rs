use super::*;
use crate::client::endpoint::{ClientEndpointId, ClientEndpointStatus};

fn pending_popup() -> (ClientShellState, Vec<ClientShellAction>) {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let binding = crate::config::CustomCommandKeybind {
        bindings: crate::config::ActionKeybinds::prefix("t"),
        label: "prefix+t".into(),
        command: "popup-command".into(),
        action: crate::config::CustomCommandAction::Popup,
        description: None,
        width: None,
        height: None,
    };
    let mut projection = snapshot();
    projection
        .commands
        .push(crate::protocol::ClientShellCommand {
            command_id: "cmd_popup".into(),
            binding_label: binding.label.clone(),
            binding_labels: binding.bindings.labels(),
            action: crate::protocol::ClientShellCommandAction::Popup,
            description: None,
        });
    state.set_snapshot(Box::new(projection));
    state.set_pane_surface(surface());
    let mut outcome = ClientShellInput::default();
    state.record_binding(crate::input::KeybindMatch::Command(binding), &mut outcome);
    assert!(state.popup_pending);
    (state, outcome.actions)
}

fn pending_worktree() -> (ClientShellState, Vec<ClientShellAction>) {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    submit_worktree(state)
}

fn submit_worktree(mut state: ClientShellState) -> (ClientShellState, Vec<ClientShellAction>) {
    let boot_id = state.snapshot.as_ref().unwrap().boot_id.clone();
    let mut outcome = ClientShellInput::default();
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::NewWorktree),
        &mut outcome,
    );
    let [ClientShellAction::Endpoint { request, .. }] = &outcome.actions[..] else {
        panic!("expected worktree preparation");
    };
    state.handle_endpoint_result(&boot_id, &request.id, Ok(worktree_list_result(None)));
    state.handle_input_bytes(b"feature/reconnect");
    let outcome = state.handle_input_bytes(b"\r");
    assert!(matches!(
        &state.overlay,
        Some(ClientShellOverlay::WorktreeCreate(create)) if create.creating
    ));
    (state, outcome.actions)
}

fn request_id(actions: &[ClientShellAction]) -> &str {
    let [ClientShellAction::Endpoint { request, .. }] = actions else {
        panic!("expected one endpoint request");
    };
    &request.id
}

fn worktree_created_result() -> crate::api::schema::ResponseResult {
    serde_json::from_value(serde_json::json!({
        "type": "worktree_created",
        "workspace": {
            "workspace_id": "ws_2", "number": 2, "label": "worktree",
            "focused": false, "pane_count": 1, "tab_count": 1,
            "active_tab_id": "tab_2", "agent_status": "idle"
        },
        "tab": {
            "tab_id": "tab_2", "workspace_id": "ws_2", "number": 1,
            "label": "worktree", "focused": false, "pane_count": 1,
            "agent_status": "idle"
        },
        "root_pane": {
            "pane_id": "pane_2", "terminal_id": "term_2", "workspace_id": "ws_2",
            "tab_id": "tab_2", "focused": false, "agent_status": "idle", "revision": 0
        },
        "worktree": {
            "path": "/repo-feature", "branch": "feature/reconnect", "is_bare": false,
            "is_detached": false, "is_prunable": false, "is_linked_worktree": true,
            "open_workspace_id": "ws_2", "label": "worktree"
        }
    }))
    .unwrap()
}

fn add_remote(state: &mut ClientShellState) -> ClientEndpointId {
    let profile = crate::client::endpoint::SavedSshEndpoint {
        id: crate::client::endpoint::ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "dev@build.example".into(),
        session: "agents".into(),
        enabled: true,
    };
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let mut projection = snapshot();
    projection.boot_id = "remote-boot".into();
    state.set_endpoint_snapshot(&remote, Box::new(projection));
    remote
}

#[test]
fn worktree_create_leaves_server_focus_unchanged() {
    let (_, actions) = pending_worktree();
    let [ClientShellAction::Endpoint { request, .. }] = &actions[..] else {
        panic!("expected worktree creation");
    };
    assert!(matches!(
        &request.method,
        crate::api::schema::Method::WorktreeCreate(params) if !params.focus
    ));
}

#[test]
fn worktree_create_success_focuses_returned_tab_on_its_endpoint_after_snapshot_update() {
    for use_remote in [false, true] {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(snapshot()));
        if use_remote {
            let remote = add_remote(&mut state);
            assert!(state.activate_endpoint_projection(&remote));
        }
        let (mut state, actions) = submit_worktree(state);
        let endpoint_id = state.active_endpoint_id.clone();
        let mut updated = state.snapshot.clone().unwrap();
        let boot_id = updated.boot_id.clone();
        updated.revision += 1;
        updated.workspaces[0].label = "updated while creating".into();
        state.set_endpoint_snapshot(&endpoint_id, updated);
        let (repaint, focus) = state.handle_endpoint_result(
            &boot_id,
            request_id(&actions),
            Ok(worktree_created_result()),
        );
        assert!(repaint);
        assert!(state.overlay.is_none());
        let [ClientShellAction::Endpoint {
            endpoint_id: target,
            boot_id: target_boot,
            request,
        }] = &focus[..]
        else {
            panic!("creation should request focus through normal client navigation");
        };
        assert_eq!(target, &endpoint_id);
        assert_eq!(target_boot, &boot_id);
        assert!(matches!(
            &request.method,
            crate::api::schema::Method::TabFocus(target) if target.tab_id == "tab_2"
        ));
        assert!(state
            .handle_endpoint_result(
                &boot_id,
                request_id(&actions),
                Ok(worktree_created_result())
            )
            .1
            .is_empty());
    }
}

#[test]
fn worktree_create_late_success_does_not_focus_after_switching_away_and_back() {
    let (mut state, actions) = pending_worktree();
    let remote = add_remote(&mut state);
    assert!(state.activate_endpoint_projection(&remote));
    assert!(state.activate_endpoint_projection(&ClientEndpointId::Local));
    assert!(state
        .handle_endpoint_result(
            "boot-1",
            request_id(&actions),
            Ok(worktree_created_result())
        )
        .1
        .is_empty());
}

#[test]
fn worktree_create_cancelled_or_failed_request_never_focuses() {
    for cancel in [false, true] {
        let (mut state, actions) = pending_worktree();
        let id = request_id(&actions);
        if cancel {
            assert!(state.cancel_endpoint_request(id));
        } else {
            let (_, follow_up) = state.handle_endpoint_result(
                "boot-1",
                id,
                Err(ClientShellEndpointError {
                    code: Some("worktree_failed".into()),
                    message: "creation failed".into(),
                }),
            );
            assert!(follow_up.is_empty());
        }
        assert!(state
            .handle_endpoint_result("boot-1", id, Ok(worktree_created_result()))
            .1
            .is_empty());
    }
}

#[test]
fn cancelling_popup_request_unblocks_input_and_ignores_late_success() {
    let (mut state, actions) = pending_popup();
    let id = request_id(&actions);
    assert!(state.cancel_endpoint_request(id));
    assert!(!state.popup_pending);
    assert!(state.pending_requests.is_empty());
    assert!(state
        .handle_endpoint_result("boot-1", id, Ok(crate::api::schema::ResponseResult::Ok {}))
        .1
        .is_empty());
    assert!(!state.popup_pending);
    assert!(!state.handle_input_bytes(b"x").requests.is_empty());
}

#[test]
fn disconnect_cancels_worktree_dialog_before_same_server_reconnect() {
    let (mut state, _) = pending_worktree();
    state.mark_endpoint_disconnected(&ClientEndpointId::Local);
    assert!(state.pending_requests.is_empty());
    assert!(matches!(
        &state.overlay,
        Some(ClientShellOverlay::WorktreeCreate(create)) if !create.creating
    ));
    state.set_endpoint_status(&ClientEndpointId::Local, ClientEndpointStatus::Online);
    state.set_endpoint_snapshot(&ClientEndpointId::Local, Box::new(snapshot()));
    assert!(state.activate_endpoint_projection(&ClientEndpointId::Local));
    state.set_pane_surface(surface());
    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    ))]);
    assert!(state.overlay.is_none());
    assert!(!state.handle_input_bytes(b"x").requests.is_empty());
}

struct TestTransport {
    fail: bool,
}

impl crate::client::endpoint::EndpointTransport for TestTransport {
    fn send(&mut self, _: &ClientMessage) -> std::io::Result<()> {
        if self.fail {
            Err(std::io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}

#[test]
fn local_selection_is_scheduled_ahead_of_a_full_event_queue() {
    use crate::client::{
        endpoint::{EndpointNegotiation, EndpointRegistry},
        endpoint_commands::EndpointCommands,
        ClientLoopEvent,
    };
    let mut endpoints = EndpointRegistry::new(
        TestTransport { fail: false },
        1,
        EndpointNegotiation::default(),
    );
    let mut commands = EndpointCommands::default();
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    tx.try_send(ClientLoopEvent::Timer).unwrap();
    let mut scheduled = None;
    crate::client::shell_runtime::dispatch_client_shell_actions(
        vec![ClientShellAction::ActivateEndpoint {
            endpoint_id: ClientEndpointId::Local,
            target: Some(ClientEndpointFocusTarget::Workspace("ws_1".into())),
        }],
        &mut commands,
        &mut endpoints,
        None,
        &mut Vec::new(),
        &mut scheduled,
    )
    .unwrap();
    let next = scheduled.take().or_else(|| rx.try_recv().ok());
    assert!(matches!(next, Some(ClientLoopEvent::ActivateEndpoint {
        endpoint_id: ClientEndpointId::Local,
        target: Some(ClientEndpointFocusTarget::Workspace(id)), ..
    }) if id == "ws_1"));
    assert!(matches!(rx.try_recv(), Ok(ClientLoopEvent::Timer)));
}

#[test]
fn dispatcher_cancels_worktree_requests_on_frozen_surface_or_failed_send() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry};
    use crate::client::endpoint_commands::EndpointCommands;

    for fail_send in [false, true] {
        let (mut state, actions) = pending_worktree();
        let mut endpoints = EndpointRegistry::new(
            TestTransport { fail: fail_send },
            1,
            EndpointNegotiation::default(),
        );
        endpoints.set_surface_active(&ClientEndpointId::Local, fail_send);
        let mut commands = EndpointCommands::default();
        let mut scheduled = None;
        let (replay, repaint) = crate::client::shell_runtime::dispatch_client_shell_actions(
            actions,
            &mut commands,
            &mut endpoints,
            Some(&mut state),
            &mut Vec::new(),
            &mut scheduled,
        )
        .unwrap();
        assert!(repaint);
        assert!(replay.is_empty());
        assert!(state.pending_requests.is_empty());
        assert!(matches!(
            &state.overlay,
            Some(ClientShellOverlay::WorktreeCreate(create)) if !create.creating
        ));
        assert!(state
            .visible_endpoint_notice
            .as_ref()
            .is_some_and(|notice| { notice.title == "Action interrupted" }));
        assert!(commands.disconnect(&ClientEndpointId::Local).is_empty());
    }
}

#[test]
fn stale_queued_request_is_cancelled_without_blocking_the_current_generation() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry};
    use crate::client::endpoint_commands::EndpointCommands;

    let (mut state, actions) = pending_popup();
    let stale_id = request_id(&actions).to_owned();
    let current = state.focus_endpoint_target(ClientEndpointFocusTarget::Workspace("ws_1".into()));
    let current_id = request_id(&current).to_owned();
    let mut commands = EndpointCommands::default();
    for (generation, actions) in [(1, actions), (2, current)] {
        for action in actions {
            let ClientShellAction::Endpoint {
                endpoint_id,
                boot_id,
                request,
            } = action
            else {
                panic!("expected endpoint request");
            };
            commands.enqueue(endpoint_id, generation, boot_id, request);
        }
    }
    let mut endpoints = EndpointRegistry::new(
        TestTransport { fail: false },
        2,
        EndpointNegotiation::default(),
    );
    let cancelled = commands.send_next(&ClientEndpointId::Local, &mut endpoints);
    assert_eq!(cancelled, vec![stale_id.clone()]);
    state.cancel_endpoint_request(&stale_id);
    assert!(!state.popup_pending);
    assert!(!commands.accepts_response(&ClientEndpointId::Local, 1, "boot-1", &stale_id));
    assert!(commands.accepts_response(&ClientEndpointId::Local, 2, "boot-1", &current_id));
    assert!(state.pending_requests.contains_key(&current_id));
}

#[test]
fn cancelled_integration_install_does_not_queue_a_refresh() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.open_settings_overlay();
    let Some(ClientShellOverlay::Settings(settings)) = state.overlay.as_mut() else {
        panic!("settings overlay");
    };
    settings.installing_integrations = true;
    state.pending_integration_installs = 1;
    let mut outcome = ClientShellInput::default();
    assert!(state.push_endpoint_method_with_kind(
        crate::api::schema::Method::IntegrationInstall(
            crate::api::schema::IntegrationInstallParams {
                target: crate::api::schema::IntegrationTarget::Pi,
            }
        ),
        PendingEndpointKind::IntegrationInstall,
        &mut outcome,
    ));
    assert!(state.cancel_endpoint_request(request_id(&outcome.actions)));
    assert!(state.pending_requests.is_empty());
    assert_eq!(state.pending_integration_installs, 0);
    assert!(matches!(
        &state.overlay,
        Some(ClientShellOverlay::Settings(settings))
            if !settings.installing_integrations && !settings.loading_integrations
    ));
}

#[test]
fn failed_selection_copy_does_not_send_terminal_input() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.selection = Some(crate::selection::Selection::absolute_range(
        "pane_1".into(),
        (0, 0),
        (0, 2),
    ));
    for result in [
        Ok(crate::api::schema::ResponseResult::PaneSelection {
            pane_id: "pane_1".into(),
            text: String::new(),
        }),
        Err(ClientShellEndpointError {
            code: Some("endpoint_cancelled".into()),
            message: "cancelled".into(),
        }),
        Err(ClientShellEndpointError {
            code: Some("selection_unavailable".into()),
            message: "selection text is unavailable".into(),
        }),
    ] {
        let mut outcome = ClientShellInput::default();
        state.request_selection_copy(&mut outcome, false);
        let (_, actions) =
            state.handle_endpoint_result("boot-1", request_id(&outcome.actions), result);
        assert!(actions.is_empty());
        assert!(state.pending_requests.is_empty());
    }
}

#[test]
fn cancelled_link_activation_does_not_replay_mouse_input() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(100, 28).unwrap();
    let pane_id = state.hits.panes[0].pane_id.clone();
    let inner_rect = state.hits.panes[0].inner_rect;
    let mut outcome = ClientShellInput::default();
    state.push_endpoint_method_with_kind(
        crate::api::schema::Method::PaneLinkActivate(crate::api::schema::PaneLinkActivateParams {
            pane_id: pane_id.clone(),
            viewport_row: 0,
            col: 0,
            content_revision: None,
            offset_from_bottom: None,
        }),
        PendingEndpointKind::PaneLinkActivate {
            params: crate::api::schema::PaneLinkActivateParams {
                pane_id,
                viewport_row: 0,
                col: 0,
                content_revision: None,
                offset_from_bottom: None,
            },
            inner_rect,
            fallback_events: vec![MouseEvent {
                kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
                column: inner_rect.x,
                row: inner_rect.y,
                modifiers: KeyModifiers::NONE,
            }],
        },
        &mut outcome,
    );
    let (_, actions) = state.handle_endpoint_result(
        "boot-1",
        request_id(&outcome.actions),
        Err(ClientShellEndpointError {
            code: Some("endpoint_cancelled".into()),
            message: "cancelled".into(),
        }),
    );
    assert!(actions.is_empty());
    assert!(state.url_click_consumes_until_up);
}

#[test]
fn another_machine_disconnect_does_not_cancel_active_popup() {
    let (mut state, _) = pending_popup();
    let remote = ClientEndpointId::Ssh(
        crate::client::endpoint::ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
    );
    state.mark_endpoint_disconnected(&remote);
    assert!(state.popup_pending);
    assert_eq!(state.pending_requests.len(), 1);
}

#[test]
fn terminal_link_edit_reads_original_and_saves_with_grant_and_version() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry, EndpointTransport};
    use crate::protocol::files::{self, edit, Action, Data, Payload};
    use base64::{engine::general_purpose::STANDARD, Engine};

    struct Capture(std::sync::mpsc::Sender<files::Request>);
    impl EndpointTransport for Capture {
        fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
            if matches!(message, ClientMessage::Detach) {
                return Ok(());
            }
            let ClientMessage::EndpointControl { kind, data } = message else {
                panic!("unexpected message")
            };
            assert_eq!(kind, files::REQUEST);
            self.0.send(serde_json::from_str(data).unwrap()).unwrap();
            Ok(())
        }
    }

    let (tx, rx) = std::sync::mpsc::channel();
    let mut registry = EndpointRegistry::new(
        Capture(tx),
        7,
        EndpointNegotiation::new(
            vec![],
            vec![
                files::LINK_PREVIEW.into(),
                files::LINK_EDIT.into(),
                edit::CAPABILITY.into(),
            ],
        ),
    );
    let endpoint = ClientEndpointId::Local;
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.set_endpoint_snapshot_for_generation(&endpoint, 7, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.compose(106, 20).unwrap();
    let params = crate::api::schema::PaneLinkActivateParams {
        pane_id: "pane_1".into(),
        col: 1,
        viewport_row: 0,
        content_revision: Some(0),
        offset_from_bottom: None,
    };
    let url = "./doc.md:2:2";
    shell.open_terminal_link(&mut registry, params.clone(), url.into(), true);
    let preview = rx.try_recv().unwrap();
    assert!(matches!(preview.action, Action::LinkPreviewBound { .. }));
    shell.finish_terminal_link(
        &mut registry,
        Ok(Payload::BoundLinkPreview {
            ticket: 17,
            data: Data::Text {
                lines: vec!["preview only".into(), "界xy".into()],
                truncated: true,
            },
        }),
    );
    let (open_params, open_url) = shell.queue_link_open().unwrap();
    shell.open_terminal_link(&mut registry, open_params, open_url, true);
    let open = rx.try_recv().unwrap();
    assert!(matches!(
        open.action,
        Action::LinkEditOpen { ticket: 17, .. }
    ));
    assert!(!shell.expects_terminal_link(&endpoint, 8, open.id));
    assert!(shell.expects_terminal_link(&endpoint, 7, open.id));
    let original = "\u{feff}real original\r\n界xy\r\n".as_bytes();
    shell.finish_terminal_link(
        &mut registry,
        Ok(Payload::LinkEditOpened {
            grant: 99,
            document: edit::Response::Document {
                path: "workspace/doc.md".into(),
                version: "v1".into(),
                base64: STANDARD.encode(original),
                size: original.len(),
                digest: edit::digest(original),
            },
        }),
    );
    let preview = shell.file_preview.as_mut().unwrap();
    assert_eq!(preview.file_text(), Some("real original\r\n界xy\r\n"));
    preview.paste("!");
    let mut outcome = ClientShellInput::default();
    let key = crate::input::TerminalKey::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    assert!(shell.preview_key(&key, &mut outcome));
    let [ClientShellAction::PreviewFileLink { params, url }] = outcome.actions.as_slice() else {
        panic!("expected linked save")
    };
    shell.open_terminal_link(&mut registry, params.clone(), url.clone(), true);
    let begin = rx.try_recv().unwrap();
    let Action::LinkEdit {
        grant,
        step:
            edit::Step::Begin {
                path,
                version,
                size,
                digest,
            },
    } = begin.action
    else {
        panic!("expected begin")
    };
    assert_eq!(
        (grant, path.as_str(), version.as_str()),
        (99, "workspace/doc.md", "v1")
    );
    shell.finish_terminal_link(
        &mut registry,
        Ok(Payload::Edit(edit::Response::Accepted {
            operation: 123,
            offset: 0,
        })),
    );
    let append = rx.try_recv().unwrap();
    let Action::LinkEdit {
        grant: 99,
        step:
            edit::Step::Append {
                operation: 123,
                offset: 0,
                base64,
            },
    } = append.action
    else {
        panic!("expected append")
    };
    let bytes = STANDARD.decode(base64).unwrap();
    assert_eq!(bytes.len(), size);
    assert_eq!(edit::digest(&bytes), digest);
    assert!(bytes.starts_with(b"\xef\xbb\xbfreal original\r\n"));
    shell.finish_terminal_link(
        &mut registry,
        Ok(Payload::Edit(edit::Response::Accepted {
            operation: 123,
            offset: size,
        })),
    );
    assert!(matches!(
        rx.try_recv().unwrap().action,
        Action::LinkEdit {
            grant: 99,
            step: edit::Step::Commit { operation: 123 }
        }
    ));
    shell.finish_terminal_link(
        &mut registry,
        Ok(Payload::Edit(edit::Response::Saved {
            operation: 123,
            version: "v2".into(),
            digest,
        })),
    );
    assert!(!shell.document_dirty());

    shell.file_preview.as_mut().unwrap().paste("draft");
    let mut outcome = ClientShellInput::default();
    assert!(shell.preview_key(&key, &mut outcome));
    let [ClientShellAction::PreviewFileLink { params, url }] = outcome.actions.as_slice() else {
        panic!("expected second save")
    };
    shell.open_terminal_link(&mut registry, params.clone(), url.clone(), true);
    assert!(matches!(rx.try_recv().unwrap().action, Action::LinkEdit {
        step: edit::Step::Begin { ref version, .. }, ..
    } if version == "v2"));
    shell.finish_terminal_link(&mut registry, Err("Edit conflict: file changed".into()));
    assert!(shell.document_dirty());
    assert!(shell
        .file_preview
        .as_ref()
        .unwrap()
        .file_text()
        .unwrap()
        .contains("draft"));
    assert!(rx.try_recv().is_err());

    // A lost commit is never replayed, even after a second explicit Save.
    let mut outcome = ClientShellInput::default();
    assert!(shell.preview_key(&key, &mut outcome));
    let [ClientShellAction::PreviewFileLink { params, url }] = outcome.actions.as_slice() else {
        panic!("expected save")
    };
    shell.open_terminal_link(&mut registry, params.clone(), url.clone(), true);
    let begin = rx.try_recv().unwrap();
    let Action::LinkEdit {
        step: edit::Step::Begin { size, .. },
        ..
    } = begin.action
    else {
        panic!("expected begin")
    };
    shell.finish_terminal_link(
        &mut registry,
        Ok(Payload::Edit(edit::Response::Accepted {
            operation: 124,
            offset: 0,
        })),
    );
    assert!(matches!(
        rx.try_recv().unwrap().action,
        Action::LinkEdit {
            step: edit::Step::Append { operation: 124, .. },
            ..
        }
    ));
    shell.finish_terminal_link(
        &mut registry,
        Ok(Payload::Edit(edit::Response::Accepted {
            operation: 124,
            offset: size,
        })),
    );
    assert!(matches!(
        rx.try_recv().unwrap().action,
        Action::LinkEdit {
            step: edit::Step::Commit { operation: 124 },
            ..
        }
    ));
    assert!(
        shell.expire_terminal_link(std::time::Instant::now() + std::time::Duration::from_secs(9))
    );
    let mut outcome = ClientShellInput::default();
    assert!(shell.preview_key(&key, &mut outcome));
    let [ClientShellAction::PreviewFileLink { params, url }] = outcome.actions.as_slice() else {
        panic!("expected explicit retry")
    };
    shell.open_terminal_link(&mut registry, params.clone(), url.clone(), true);
    assert!(rx.try_recv().is_err());
    assert!(shell.document_dirty());
}

#[test]
fn terminal_link_edit_old_server_stays_read_only_and_explains_once() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry, EndpointTransport};
    use crate::protocol::files::{self, Action, Data, Payload};
    struct Capture(std::sync::mpsc::Sender<files::Request>);
    impl EndpointTransport for Capture {
        fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
            if let ClientMessage::EndpointControl { data, .. } = message {
                self.0.send(serde_json::from_str(data).unwrap()).unwrap();
            }
            Ok(())
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let mut registry = EndpointRegistry::new(
        Capture(tx),
        7,
        EndpointNegotiation::new(vec![], vec![files::LINK_PREVIEW.into()]),
    );
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 7, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.compose(106, 20).unwrap();
    let params = crate::api::schema::PaneLinkActivateParams {
        pane_id: "pane_1".into(),
        col: 1,
        viewport_row: 0,
        content_revision: Some(0),
        offset_from_bottom: None,
    };
    shell.open_terminal_link(&mut registry, params, "./old.md".into(), true);
    assert!(matches!(
        rx.try_recv().unwrap().action,
        Action::LinkPreview { .. }
    ));
    shell.finish_terminal_link(
        &mut registry,
        Ok(Payload::Data(Data::Text {
            lines: vec!["preview".into()],
            truncated: false,
        })),
    );
    for _ in 0..2 {
        let (params, url) = shell.queue_link_open().unwrap();
        shell.open_terminal_link(&mut registry, params, url, true);
        assert!(rx.try_recv().is_err());
        let frame = frame_rows(&shell.compose(106, 20).unwrap().frame).join(" ");
        assert_eq!(frame.matches(files::LINK_EDIT).count(), 1);
    }
    assert_eq!(
        shell.file_preview.as_ref().unwrap().file_text(),
        Some("preview")
    );
    assert!(!shell.document_dirty());
}

#[test]
fn terminal_link_image_independent_negotiation_and_stale_chunks() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry, EndpointTransport};
    use crate::protocol::files::{self, Action, Data, Payload};
    use base64::{engine::general_purpose::STANDARD, Engine};

    struct Capture(std::sync::mpsc::Sender<files::Request>);
    impl EndpointTransport for Capture {
        fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
            // EndpointRegistry sends Detach before flushing on drop.
            if matches!(message, ClientMessage::Detach) {
                return Ok(());
            }
            let ClientMessage::EndpointControl { kind, data } = message else {
                panic!("unexpected message")
            };
            assert_eq!(kind, files::REQUEST);
            let request: files::Request = serde_json::from_str(data).unwrap();
            assert!(matches!(request.action, Action::LinkImageChunk { .. }));
            self.0.send(request).unwrap();
            Ok(())
        }
    }

    let endpoint = ClientEndpointId::Local;
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.set_endpoint_snapshot_for_generation(&endpoint, 7, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.compose(106, 20).unwrap();
    let params = crate::api::schema::PaneLinkActivateParams {
        pane_id: "pane_1".into(),
        col: 1,
        viewport_row: 0,
        content_revision: Some(0),
        offset_from_bottom: None,
    };
    for (capabilities, url, allowed) in [
        (vec![files::LINK_PREVIEW], "/other/a.png", false),
        (vec![files::LINK_IMAGE], "/other/a.GIF", false),
        (vec![files::LINK_IMAGE], "/other/a.png", true),
        (vec![files::LINK_IMAGE, files::GIF], "/other/a.GIF", true),
    ] {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut registry = EndpointRegistry::new(
            Capture(tx),
            7,
            EndpointNegotiation::new(
                vec![],
                capabilities.into_iter().map(str::to_owned).collect(),
            ),
        );
        shell.open_terminal_link(&mut registry, params.clone(), url.into(), true);
        if !allowed {
            assert!(rx.try_recv().is_err());
            assert!(frame_rows(&shell.compose(106, 20).unwrap().frame)
                .join(" ")
                .contains("unavailable"));
            continue;
        }
        let first = rx.try_recv().unwrap();
        assert_eq!(first.boot, "boot-1");
        let Action::LinkImageChunk {
            params: sent,
            offset,
            gif,
            ..
        } = first.action
        else {
            panic!("expected image request")
        };
        assert_eq!(sent, params);
        assert_eq!(offset, 0);
        assert_eq!(gif, url.ends_with("GIF"));
        assert!(!shell.expects_terminal_link(&endpoint, 6, first.id));
        assert!(shell.expects_terminal_link(&endpoint, 7, first.id));
        shell.finish_terminal_link(
            &mut registry,
            Ok(Payload::Data(Data::ImageChunk {
                modified: None,
                total: files::IMAGE_CHUNK_SIZE as u64 + 1,
                offset: 0,
                base64: STANDARD.encode(vec![0; files::IMAGE_CHUNK_SIZE]),
            })),
        );
        let next = rx.try_recv().unwrap();
        let Action::LinkImageChunk { offset, .. } = next.action else {
            panic!("expected next image request")
        };
        assert_eq!(offset, files::IMAGE_CHUNK_SIZE as u64);
        assert!(!shell.expects_terminal_link(&endpoint, 7, first.id));
        assert!(shell.expects_terminal_link(&endpoint, 7, next.id));
        shell.clear_file_preview();
        assert!(!shell.expects_terminal_link(&endpoint, 7, next.id));
        shell.open_terminal_link(&mut registry, params.clone(), url.into(), true);
        let replacement = rx.try_recv().unwrap();
        assert!(shell
            .expire_terminal_link(std::time::Instant::now() + std::time::Duration::from_secs(9)));
        assert!(!shell.expects_terminal_link(&endpoint, 7, replacement.id));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let mut registry = EndpointRegistry::new(
        Capture(tx),
        7,
        EndpointNegotiation::new(vec![], vec![files::LINK_IMAGE.into()]),
    );
    shell.open_terminal_link(&mut registry, params, "/other/b.png".into(), true);
    let pending = rx.try_recv().unwrap();
    let mut updated = surface();
    updated.surface_revision += 1;
    updated.panes[0].content_revision += 2;
    shell.set_pane_surface(updated);
    assert!(shell.expire_terminal_link(std::time::Instant::now()));
    assert!(!shell.expects_terminal_link(&endpoint, 7, pending.id));
    assert!(rx.try_recv().is_err());
}

#[test]
fn terminal_link_relative_paths_use_source_service_and_report_context() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry, EndpointTransport};
    use crate::protocol::files::{self, Action, Data, Payload};

    struct Capture(std::sync::mpsc::Sender<files::Request>);
    impl EndpointTransport for Capture {
        fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
            if matches!(message, ClientMessage::Detach) {
                return Ok(());
            }
            let ClientMessage::EndpointControl { kind, data } = message else {
                panic!("unexpected message")
            };
            assert_eq!(kind, files::REQUEST);
            let request: files::Request = serde_json::from_str(data).unwrap();
            self.0.send(request).unwrap();
            Ok(())
        }
    }

    let endpoint = ClientEndpointId::Local;
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.set_endpoint_snapshot_for_generation(&endpoint, 7, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.compose(106, 20).unwrap();
    let params = crate::api::schema::PaneLinkActivateParams {
        pane_id: "pane_1".into(),
        col: 1,
        viewport_row: 0,
        content_revision: Some(0),
        offset_from_bottom: None,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut registry = EndpointRegistry::new(
        Capture(tx),
        7,
        EndpointNegotiation::new(vec![], vec![files::LINK_PREVIEW.into()]),
    );
    shell.open_terminal_link(
        &mut registry,
        params.clone(),
        "./docs/fork-release.md:12:3".into(),
        false,
    );
    let request = rx.try_recv().unwrap();
    assert_eq!(request.boot, "boot-1");
    assert!(matches!(
        request.action,
        Action::LinkPreview { ref url, .. } if url.as_str() == "./docs/fork-release.md:12:3"
    ));
    let loading = frame_rows(&shell.compose(106, 20).unwrap().frame).join(" ");
    assert!(loading.contains("current pane cwd"));
    assert!(loading.contains("earlier output"));
    assert!(loading.contains("current directory"));
    let mut lines = vec!["prefix line".to_owned(); 11];
    lines.push("# Fork release".into());
    shell.finish_terminal_link(
        &mut registry,
        Ok(Payload::Data(Data::Text {
            lines,
            truncated: false,
        })),
    );
    let text = frame_rows(&shell.compose(106, 20).unwrap().frame).join(" ");
    assert!(text.contains("# Fork release"));
    assert!(text.contains("current pane cwd"));
    assert!(text.contains("./docs/fork-release.md"));

    for (url, error) in [
        ("../LICENSE", "No such file or directory (os error 2)"),
        ("./missing.rs", "File link is invalid or has changed"),
    ] {
        let expected = url;
        shell.open_terminal_link(&mut registry, params.clone(), expected.into(), false);
        let request = rx.try_recv().unwrap();
        assert!(matches!(
            request.action,
            Action::LinkPreview { ref url, .. } if url.as_str() == expected
        ));
        shell.finish_terminal_link(&mut registry, Err(error.into()));
        let failed = frame_rows(&shell.compose(106, 20).unwrap().frame).join(" ");
        assert!(failed.contains(error));
        assert!(failed.contains("earlier output"));
        assert!(failed.contains("current directory"));
        assert!(failed.contains("current pane cwd"));
    }
}

#[test]
fn terminal_link_relative_images_use_source_without_local_shortcut() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry, EndpointTransport};
    use crate::protocol::files::{self, Action};

    struct Capture(std::sync::mpsc::Sender<files::Request>);
    impl EndpointTransport for Capture {
        fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
            if matches!(message, ClientMessage::Detach) {
                return Ok(());
            }
            let ClientMessage::EndpointControl { kind, data } = message else {
                panic!("unexpected message")
            };
            assert_eq!(kind, files::REQUEST);
            let request: files::Request = serde_json::from_str(data).unwrap();
            self.0.send(request).unwrap();
            Ok(())
        }
    }

    let endpoint = ClientEndpointId::Local;
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.set_endpoint_snapshot_for_generation(&endpoint, 7, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.compose(106, 20).unwrap();
    let params = crate::api::schema::PaneLinkActivateParams {
        pane_id: "pane_1".into(),
        col: 1,
        viewport_row: 0,
        content_revision: Some(0),
        offset_from_bottom: None,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let mut registry = EndpointRegistry::new(
        Capture(tx),
        7,
        EndpointNegotiation::new(vec![], vec![files::LINK_IMAGE.into()]),
    );
    // A local launch is allowed to open absolute images from the client, but a
    // relative image must still be resolved by the source pane's server.
    shell.open_terminal_link(
        &mut registry,
        params.clone(),
        "./images/photo.png".into(),
        false,
    );
    let request = rx
        .try_recv()
        .expect("relative image must use the source service");
    let Action::LinkImageChunk {
        url,
        params: sent,
        offset,
        gif,
    } = request.action
    else {
        panic!("expected image request")
    };
    assert_eq!(url, "./images/photo.png");
    assert_eq!(sent, params);
    assert_eq!((offset, gif), (0, false));
    let loading = frame_rows(&shell.compose(106, 20).unwrap().frame).join(" ");
    assert!(loading.contains("current pane cwd"));
    assert!(loading.contains("earlier output"));

    for (capabilities, url, capability) in [
        (
            vec![files::LINK_PREVIEW],
            "./images/photo.png",
            files::LINK_IMAGE,
        ),
        (vec![files::LINK_IMAGE], "../images/clip.gif", files::GIF),
    ] {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut registry = EndpointRegistry::new(
            Capture(tx),
            7,
            EndpointNegotiation::new(
                vec![],
                capabilities.into_iter().map(str::to_owned).collect(),
            ),
        );
        shell.open_terminal_link(&mut registry, params.clone(), url.into(), false);
        assert!(
            rx.try_recv().is_err(),
            "an old endpoint must not fall back to a local relative image"
        );
        let rows = frame_rows(&shell.compose(106, 20).unwrap().frame).join(" ");
        assert!(rows.contains("unavailable"));
        assert!(rows.contains(capability));
        assert!(rows.contains("earlier output"));
    }
}

#[test]
fn terminal_link_relative_old_endpoint_and_offline_source_report_feedback() {
    use crate::client::endpoint::{EndpointNegotiation, EndpointRegistry, EndpointTransport};
    use crate::protocol::files::{self, Action};

    struct Capture(std::sync::mpsc::Sender<files::Request>);
    impl EndpointTransport for Capture {
        fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
            if matches!(message, ClientMessage::Detach) {
                return Ok(());
            }
            let ClientMessage::EndpointControl { kind, data } = message else {
                panic!("unexpected message")
            };
            assert_eq!(kind, files::REQUEST);
            let request: files::Request = serde_json::from_str(data).unwrap();
            self.0.send(request).unwrap();
            Ok(())
        }
    }

    let endpoint = ClientEndpointId::Local;
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.set_endpoint_snapshot_for_generation(&endpoint, 7, Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.compose(106, 20).unwrap();
    let params = crate::api::schema::PaneLinkActivateParams {
        pane_id: "pane_1".into(),
        col: 1,
        viewport_row: 0,
        content_revision: Some(0),
        offset_from_bottom: None,
    };

    let (tx, rx) = std::sync::mpsc::channel();
    let mut registry =
        EndpointRegistry::new(Capture(tx), 7, EndpointNegotiation::new(vec![], vec![]));
    shell.open_terminal_link(&mut registry, params.clone(), "./LICENSE".into(), false);
    assert!(rx.try_recv().is_err());
    let missing = frame_rows(&shell.compose(106, 20).unwrap().frame).join(" ");
    assert!(missing.contains("unavailable"));
    assert!(missing.contains(files::LINK_PREVIEW));
    assert!(missing.contains("current pane cwd"));
    assert!(missing.contains("earlier output"));

    let (tx, rx) = std::sync::mpsc::channel();
    let mut registry = EndpointRegistry::new(
        Capture(tx),
        7,
        EndpointNegotiation::new(vec![], vec![files::LINK_PREVIEW.into()]),
    );
    shell.open_terminal_link(&mut registry, params, "./LICENSE".into(), false);
    let request = rx.try_recv().unwrap();
    assert!(matches!(
        &request.action,
        Action::LinkPreview { url, .. } if url.as_str() == "./LICENSE"
    ));
    shell.set_endpoint_status(&endpoint, ClientEndpointStatus::Reconnecting);
    assert!(shell.expire_terminal_link(std::time::Instant::now()));
    assert!(!shell.expects_terminal_link(&endpoint, 7, request.id));
    let offline = frame_rows(&shell.compose(106, 20).unwrap().frame).join(" ");
    assert!(offline.contains("Source endpoint unavailable"));
    assert!(offline.contains("current pane cwd"));
    assert!(offline.contains("earlier output"));
}

#[test]
fn surface_layout_waits_for_matching_frame_and_resets_on_last_close() {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let mut meta = snapshot();
    shell.set_snapshot(Box::new(meta.clone()));
    let mut frame = surface();
    frame.frame = FrameData::from_ratatui_buffer_with_hyperlinks(
        &Buffer::empty(Rect::new(0, 0, 120, 30)),
        None,
        &[],
    );
    frame.panes[0].rect = Rect::new(0, 0, 120, 30).into();
    frame.panes[0].inner_rect = frame.panes[0].rect;
    shell.set_pane_surface(frame.clone());
    shell.open_editor(
        file_preview::FilePreview::note("test.md".into(), "text".into()),
        true,
    );
    let mut output = ClientShellInput::default();
    shell.pump_projection(&mut output);
    assert!(
        output.actions.is_empty(),
        "old endpoint has no layout method"
    );
    shell.set_endpoint_methods(Some(vec!["surface.layout.v1".into()]));
    shell.pump_projection(&mut output);
    let id = request_id(&output.actions);
    shell.handle_endpoint_result(
        &meta.boot_id,
        id,
        Ok(crate::api::schema::ResponseResult::Ok {}),
    );
    assert!(!shell.projection_ready());
    let mut projected = frame.clone();
    projected.panes[0].rect = shell.editor_projection()[0].1.into();
    projected.panes[0].inner_rect = projected.panes[0].rect;
    projected.projection_revision = 2;
    projected.surface_revision = 2;
    shell.set_pane_surface(projected);
    assert!(
        !shell.projection_ready(),
        "future surface is not yet visible"
    );
    meta.revision = 2;
    shell.set_snapshot(Box::new(meta.clone()));
    assert!(shell.projection_ready());
    assert_eq!(shell.editor_baseline()[0].1.width, 120);
    shell.forget_editor(&ClientEndpointId::Local, shell.last_editor_id().unwrap());
    let mut reset = ClientShellInput::default();
    shell.pump_projection(&mut reset);
    let [ClientShellAction::Endpoint { request, .. }] = &reset.actions[..] else {
        panic!("expected one reset");
    };
    assert!(
        matches!(&request.method, crate::api::schema::Method::SurfaceLayoutV1(p) if p.panes.is_empty())
    );
    meta.revision = 3;
    shell.set_snapshot(Box::new(meta));
    frame.projection_revision = 3;
    frame.surface_revision = 3;
    shell.set_pane_surface(frame);
    assert!(shell.projection_ready());
}
