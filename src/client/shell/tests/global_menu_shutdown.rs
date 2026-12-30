use std::io;
use std::sync::{Arc, Mutex};

use super::*;
use crate::client::endpoint::{
    ClientEndpointId, ClientEndpointStatus, EndpointNegotiation, EndpointRegistry,
    EndpointTransport, ProfileId, SavedSshEndpoint,
};
use crate::client::endpoint_commands::EndpointCommands;

fn key(code: KeyCode) -> RawInputEvent {
    RawInputEvent::Key(crate::input::TerminalKey::new(code, KeyModifiers::empty()))
}

fn state_with_shutdown() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.endpoints[0].target = "host.example".into();
    state.endpoints[0].session = "build".into();
    state.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 7, Box::new(snapshot()));
    state.set_endpoint_methods(Some(vec!["server.stop.v1".into()]));
    state.set_pane_surface(surface());
    state
}

fn open_confirmation(state: &mut ClientShellState) {
    let mut outcome = ClientShellInput::default();
    state.activate_global_menu_item(4, &mut outcome);
    assert!(outcome.actions.is_empty());
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::ConfirmShutdown(_))
    ));
}

fn confirm(state: &mut ClientShellState) -> Vec<ClientShellAction> {
    state.compose(106, 30).expect("confirmation frame");
    state
        .handle_raw_events(vec![key(KeyCode::Right), key(KeyCode::Enter)])
        .actions
}

#[test]
fn menu_order_separator_and_detach_stay_consistent() {
    let mut state = state_with_shutdown();
    let items = super::super::global_menu::global_menu_items(state.snapshot.as_deref().unwrap());
    assert_eq!(
        items.iter().map(|item| item.0).collect::<Vec<_>>(),
        [
            "settings",
            "keybinds",
            "reload-config",
            "",
            "shutdown",
            "detach"
        ]
    );
    state.toggle_global_menu();
    state.move_global_menu_selection(1);
    state.move_global_menu_selection(1);
    state.move_global_menu_selection(1);
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::GlobalMenu(ClientGlobalMenuOverlay {
            highlighted: 4,
            ..
        }))
    ));
    let frame = state.compose(106, 6).expect("short menu");
    assert!(state
        .hits
        .global_menu_rows
        .iter()
        .any(|(_, index)| *index == 4));
    assert!(state
        .hits
        .global_menu_rows
        .iter()
        .all(|(_, index)| *index != 3));
    let shutdown = state
        .hits
        .global_menu_rows
        .iter()
        .find(|(_, index)| *index == 4)
        .unwrap()
        .0;
    let buffer = frame.to_ratatui_buffer().unwrap();
    assert_eq!(
        buffer[(shutdown.x + 1, shutdown.y)].fg,
        state.config.palette.red
    );
    let help = state
        .hits
        .global_menu_rows
        .iter()
        .find(|(_, index)| *index == 1)
        .unwrap()
        .0;
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: help.x,
        row: help.y,
        modifiers: KeyModifiers::empty(),
    })]);
    state.compose(106, 6).expect("hovered short menu");
    assert_eq!(
        state
            .hits
            .global_menu_rows
            .iter()
            .find(|(_, index)| *index == 1)
            .unwrap()
            .0,
        help
    );
    let mut separator = ClientShellInput::default();
    state.activate_global_menu_item(3, &mut separator);
    assert!(separator.actions.is_empty() && !separator.detach);
    let mut detach = ClientShellInput::default();
    state.activate_global_menu_item(5, &mut detach);
    assert!(detach.detach);
}

#[test]
fn shutdown_requires_advertisement_and_explicit_confirmation() {
    let mut state = state_with_shutdown();
    state.set_endpoint_methods(None);
    let mut outcome = ClientShellInput::default();
    state.activate_global_menu_item(4, &mut outcome);
    assert!(outcome.actions.is_empty());
    assert!(state.overlay.is_none());
    assert!(state.visible_endpoint_notice.is_some());
    state.set_endpoint_methods(Some(vec!["server.stop".into()]));
    state.activate_global_menu_item(4, &mut outcome);
    assert!(outcome.actions.is_empty());

    state.set_endpoint_methods(Some(vec!["server.stop.v1".into()]));
    state.endpoints[0].target.clear();
    state.activate_global_menu_item(4, &mut outcome);
    assert!(state.overlay.is_none() && outcome.actions.is_empty());
    state.endpoints[0].target = "host.example".into();
    open_confirmation(&mut state);
    state.compose(106, 30).expect("confirmation");
    assert!(state
        .handle_raw_events(vec![key(KeyCode::Enter)])
        .actions
        .is_empty());
    assert!(state.overlay.is_none());
    open_confirmation(&mut state);
    let frame = state.compose(106, 30).expect("confirmation");
    let text = frame
        .cells
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect::<String>();
    for label in [
        "Shutdown server?",
        "host.example",
        "build",
        "terminals and agents",
        "Cancel",
        "Shutdown",
    ] {
        assert!(text.contains(label), "missing {label}");
    }
    let actions = confirm(&mut state);
    assert!(matches!(
        &actions[..],
        [ClientShellAction::Shutdown {
            endpoint_id: ClientEndpointId::Local,
            generation: 7,
            boot_id,
            request,
        }] if boot_id == "boot-1"
            && matches!(request.method, crate::api::schema::Method::ServerStopV1(_))
    ));
    assert!(state
        .handle_raw_events(vec![key(KeyCode::Enter)])
        .actions
        .iter()
        .all(|action| !matches!(action, ClientShellAction::Shutdown { .. })));
}

#[test]
fn shutdown_mouse_cancel_and_short_window_cannot_send() {
    let mut state = state_with_shutdown();
    open_confirmation(&mut state);
    state.popup_pending = true;
    state.compose(106, 30).unwrap();
    let cancel = state.hits.overlay_cancel;
    let cancelled = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: cancel.x,
        row: cancel.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(cancelled.actions.is_empty() && state.overlay.is_none());

    open_confirmation(&mut state);
    state.compose(30, 8).unwrap();
    assert!(state.hits.overlay_primary.is_empty());
    assert!(state
        .handle_raw_events(vec![key(KeyCode::Right), key(KeyCode::Enter)])
        .actions
        .is_empty());
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::ConfirmShutdown(_))
    ));
    state.handle_raw_events(vec![key(KeyCode::Esc)]);
    assert!(state.overlay.is_none());

    open_confirmation(&mut state);
    state.compose(106, 30).unwrap();
    let shutdown = state.hits.overlay_primary;
    let clicked = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shutdown.x,
        row: shutdown.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(matches!(
        &clicked.actions[..],
        [ClientShellAction::Shutdown { .. }]
    ));
    state.popup_pending = false;
    let release = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: shutdown.x,
        row: shutdown.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(release.requests.is_empty());
}

#[test]
fn shutdown_confirmation_tracks_target_and_is_cancelled_on_replacement_or_switch() {
    let mut state = state_with_shutdown();
    let profile = SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build alias".into(),
        target: "dev@build.example".into(),
        session: "agents".into(),
        enabled: true,
    };
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let mut remote_snapshot = snapshot();
    remote_snapshot.boot_id = "remote-boot".into();
    state.set_endpoint_snapshot_for_generation(&remote, 9, Box::new(remote_snapshot.clone()));
    state.set_endpoint_methods_for(&remote, Some(vec!["server.stop.v1".into()]));
    assert!(state.activate_endpoint_projection(&remote));
    open_confirmation(&mut state);
    assert!(matches!(
        &state.overlay,
        Some(ClientShellOverlay::ConfirmShutdown(confirm))
            if confirm.host == "dev@build.example" && confirm.session == "agents"
    ));
    state.set_endpoint_status(&remote, ClientEndpointStatus::Reconnecting);
    assert!(state.overlay.is_none());
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    open_confirmation(&mut state);
    state.set_endpoint_snapshot_for_generation(&remote, 10, Box::new(remote_snapshot.clone()));
    assert!(state.overlay.is_none());
    open_confirmation(&mut state);
    remote_snapshot.boot_id = "new-boot".into();
    state.set_endpoint_snapshot_for_generation(&remote, 10, Box::new(remote_snapshot));
    assert!(state.overlay.is_none());
    open_confirmation(&mut state);
    assert!(state.activate_endpoint_projection(&ClientEndpointId::Local));
    assert!(state.overlay.is_none());
    assert!(state.activate_endpoint_projection(&remote));
    assert!(state.overlay.is_none());
}

fn check_shutdown_target_process_case(case: &str) {
    let root = std::path::PathBuf::from(std::env::var_os(crate::home::HERDR_HOME_ENV_VAR).unwrap());
    let api_env = crate::api::SOCKET_PATH_ENV_VAR;
    let client_env = crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR;
    let identity_env = crate::remote::REMOTE_PREFERENCES_ENV_VAR;
    let remote_env = crate::remote::REMOTE_KEYBINDINGS_ENV_VAR;
    let identity = r#"["lab-aio","build"]"#;

    match case {
        "named" => std::env::set_var(crate::session::SESSION_ENV_VAR, "build"),
        "custom-api" => {
            std::env::set_var(api_env, crate::session::api_socket_path_for(Some("build")));
        }
        "custom-client" => std::env::set_var(
            client_env,
            crate::session::client_socket_path_for(Some("build")),
        ),
        "captured-custom" => std::env::set_var(client_env, root.join("custom-client.sock")),
        "api-default" => {
            std::env::set_var(crate::session::SESSION_ENV_VAR, "build");
            std::env::set_var(api_env, crate::session::api_socket_path_for(None));
        }
        "api-wins" => {
            std::env::set_var(api_env, crate::session::api_socket_path_for(None));
            std::env::set_var(
                client_env,
                crate::session::client_socket_path_for(Some("build")),
            );
        }
        "remote"
        | "remote-named"
        | "remote-server"
        | "remote-shadowed"
        | "remote-local-socket"
        | "remote-invalid-session"
        | "remote-invalid-marker" => {
            let marker = match case {
                "remote-server" => "server",
                "remote-invalid-marker" => "unexpected",
                _ => "local",
            };
            std::env::set_var(remote_env, marker);
            if case == "remote-named" {
                std::env::set_var(crate::session::SESSION_ENV_VAR, "build");
            }
            std::env::set_var(
                identity_env,
                if case == "remote-invalid-session" {
                    r#"["lab-aio","bad/session"]"#
                } else {
                    identity
                },
            );
            std::env::set_var(
                client_env,
                if case == "remote-local-socket" {
                    crate::session::client_socket_path_for(None)
                } else {
                    root.join("ssh-bridge.sock")
                },
            );
            if case == "remote-shadowed" {
                std::env::set_var(api_env, root.join("other.sock"));
            }
        }
        "metadata-only" => std::env::set_var(identity_env, identity),
        "marker-only" => {
            std::env::set_var(remote_env, "local");
            std::env::set_var(client_env, root.join("ssh-bridge.sock"));
        }
        "explicit" | "explicit-default" => {
            std::env::set_var(api_env, root.join("stale.sock"));
            std::env::set_var(client_env, root.join("stale-client.sock"));
            std::env::set_var(remote_env, "local");
            std::env::set_var(identity_env, identity);
        }
        "default" | "captured-default" => {}
        _ => panic!("unknown case {case}"),
    }

    let args = match case {
        "explicit" => vec!["herdr", "client", "--session", "build"],
        "explicit-default" => vec!["herdr", "client", "--session", "default"],
        _ => vec!["herdr", "client"],
    }
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    crate::session::configure_from_args(&args).unwrap();
    let socket = crate::server::socket_paths::client_socket_path();
    let config = ClientShellConfig::from_config(&Config::default())
        .with_process_endpoint_preferences(&socket);
    if case == "captured-custom" {
        std::env::remove_var(client_env);
    } else if case == "captured-default" {
        std::env::set_var(crate::session::SESSION_ENV_VAR, "build");
    }

    let mut state = ClientShellState::new(config);
    state.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 7, Box::new(snapshot()));
    state.set_endpoint_methods(Some(vec!["server.stop.v1".into()]));
    let mut outcome = ClientShellInput::default();
    state.activate_global_menu_item(4, &mut outcome);
    assert!(outcome.actions.is_empty());

    let local_host = || crate::platform::hostname().filter(|host| !host.is_empty());
    let expected = match case {
        "default" | "captured-default" | "api-default" | "api-wins" | "explicit-default" => {
            local_host().map(|host| (host, "default"))
        }
        "named" | "explicit" => local_host().map(|host| (host, "build")),
        "remote" | "remote-named" | "remote-server" => Some(("lab-aio".to_owned(), "build")),
        _ => None,
    };
    match expected {
        Some((host, session)) => assert!(matches!(
            &state.overlay,
            Some(ClientShellOverlay::ConfirmShutdown(confirm))
                if confirm.host == host && confirm.session == session
        )),
        None => {
            assert!(
                state.overlay.is_none(),
                "{case} must not open a confirmation"
            );
            assert!(state
                .visible_endpoint_notice
                .as_ref()
                .is_some_and(|notice| { notice.body.contains("could not be identified") }));
            let mut detach = ClientShellInput::default();
            state.activate_global_menu_item(5, &mut detach);
            assert!(detach.detach, "{case} must not disable detach");
        }
    }
}

#[test]
fn shutdown_target_uses_actual_socket_and_matching_direct_context() {
    const CASE_ENV: &str = "HERDR_TEST_SHUTDOWN_TARGET_CASE";
    if let Ok(case) = std::env::var(CASE_ENV) {
        check_shutdown_target_process_case(&case);
        return;
    }
    let binary = std::env::current_exe().unwrap();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    for case in [
        "default",
        "named",
        "custom-api",
        "custom-client",
        "captured-custom",
        "captured-default",
        "api-default",
        "api-wins",
        "remote",
        "remote-named",
        "remote-server",
        "metadata-only",
        "marker-only",
        "remote-shadowed",
        "remote-local-socket",
        "remote-invalid-session",
        "remote-invalid-marker",
        "explicit",
        "explicit-default",
    ] {
        let root = std::env::temp_dir().join(format!(
            "herdr-shutdown-target-{}-{nonce}-{case}",
            std::process::id()
        ));
        let output = std::process::Command::new(&binary)
            .args([
                "--exact",
                "client::shell::tests::global_menu_shutdown::shutdown_target_uses_actual_socket_and_matching_direct_context",
                "--nocapture",
            ])
            .env(CASE_ENV, case)
            .env(crate::home::HERDR_HOME_ENV_VAR, root)
            .env_remove(crate::api::SOCKET_PATH_ENV_VAR)
            .env_remove(crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR)
            .env_remove(crate::session::SESSION_ENV_VAR)
            .env_remove(crate::remote::REMOTE_PREFERENCES_ENV_VAR)
            .env_remove(crate::remote::REMOTE_KEYBINDINGS_ENV_VAR)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{case} failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
}

struct RecordingTransport(Arc<Mutex<Vec<ClientMessage>>>);

impl EndpointTransport for RecordingTransport {
    fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
        self.0.lock().unwrap().push(message.clone());
        Ok(())
    }
}

#[test]
fn shutdown_dispatch_checks_connection_and_never_queues_behind_other_work() {
    for scenario in ["current", "generation", "capability", "boot", "busy"] {
        let mut state = state_with_shutdown();
        open_confirmation(&mut state);
        let actions = confirm(&mut state);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut registry = EndpointRegistry::new(
            RecordingTransport(sent.clone()),
            if scenario == "generation" { 8 } else { 7 },
            EndpointNegotiation::new(
                if scenario == "capability" {
                    vec![]
                } else {
                    vec!["server.stop.v1".into()]
                },
                vec![],
            ),
        );
        let mut commands = EndpointCommands::default();
        if scenario == "boot" {
            let mut replacement = snapshot();
            replacement.boot_id = "replacement".into();
            state.set_endpoint_snapshot_for_generation(
                &ClientEndpointId::Local,
                7,
                Box::new(replacement),
            );
        }
        if scenario == "busy" {
            commands.enqueue(
                ClientEndpointId::Local,
                7,
                "boot-1".into(),
                Box::new(crate::api::schema::Request {
                    id: "other".into(),
                    method: crate::api::schema::Method::WorkspaceList(
                        crate::api::schema::EmptyParams::default(),
                    ),
                }),
            );
            assert!(commands
                .send_next(&ClientEndpointId::Local, &mut registry)
                .is_empty());
        }
        let mut children = Vec::new();
        let mut activation = None;
        crate::client::shell_runtime::dispatch_client_shell_actions(
            actions,
            &mut commands,
            &mut registry,
            Some(&mut state),
            &mut children,
            &mut activation,
        )
        .unwrap();
        if scenario == "busy" {
            let response = serde_json::to_vec(&crate::api::schema::SuccessResponse {
                id: "other".into(),
                result: crate::api::schema::ResponseResult::Ok {},
            })
            .unwrap();
            assert!(commands
                .receive_chunk(
                    &ClientEndpointId::Local,
                    7,
                    "boot-1",
                    "other",
                    true,
                    response
                )
                .unwrap()
                .is_some());
            assert!(commands
                .send_next(&ClientEndpointId::Local, &mut registry)
                .is_empty());
        }
        let messages = sent.lock().unwrap();
        let shutdowns = messages
            .iter()
            .filter(|message| {
                matches!(message,
                    ClientMessage::ClientShellEndpointRequest { request, .. } if request.contains("server.stop.v1")
                )
            })
            .count();
        assert_eq!(shutdowns, usize::from(scenario == "current"), "{scenario}");
        if scenario != "current" {
            assert!(state.visible_endpoint_notice.is_some());
        }
    }
}
