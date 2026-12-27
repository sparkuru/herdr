use super::*;

fn install_demo(server: &mut HeadlessServer) {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/plugins/terminal-surface"
    );
    let mut plugin = crate::app::load_plugin_manifest(path, true).expect("demo manifest");
    // Most lifecycle tests use a context-independent fixture so their timing
    // does not depend on the demo process's context polling interval.
    plugin.terminal_surfaces[0].context_mode =
        crate::api::schema::PluginTerminalSurfaceContextMode::Independent;
    server
        .app
        .state
        .installed_plugins
        .insert(plugin.plugin_id.clone(), plugin);
}

fn add_owner(server: &mut HeadlessServer, id: u64) -> ClientWriter {
    let writer = ClientWriter::test_paused();
    let mut client = ClientConnection::new(
        (90, 30),
        crate::kitty_graphics::HostCellSize::default(),
        id,
        RenderEncoding::SemanticFrame,
        Some(writer.clone()),
    );
    client.terminal_host_enabled = true;
    server.clients.insert(id, client);
    writer
}

#[tokio::test]
async fn workspace_files_local_context_uses_focused_split_instead_of_plugin_origin() {
    use crate::protocol::files::{Action, Payload, Reply, Request, RESPONSE};

    let mut server = test_headless_server();
    install_shared_view_test_runtime(&mut server);
    let workspace = &mut server.app.state.workspaces[0];
    let second = workspace.test_split(ratatui::layout::Direction::Horizontal);
    // Only the second runtime has a process cwd. No shell input is required.
    let (runtime, mut input) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
    runtime.test_set_child_pid(std::process::id());
    workspace.insert_test_runtime(second, runtime);
    let (writer, control, _render) = test_client_writer();
    let mut client = ClientConnection::new(
        (90, 30),
        crate::kitty_graphics::HostCellSize::default(),
        7,
        RenderEncoding::SemanticFrame,
        Some(writer),
    );
    client.terminal_host_enabled = true;
    server.clients.insert(7, client);

    let request = Request {
        boot: server.client_shell_boot_id.clone(),
        id: 1,
        action: Action::LocalContext,
    };
    server.file_request(7, serde_json::to_string(&request).unwrap());
    let frame = control.recv_timeout(Duration::from_secs(3)).unwrap();
    let ServerMessage::EndpointControl { kind, data } = read_server_message(frame) else {
        panic!("expected file control");
    };
    assert_eq!(kind, RESPONSE);
    let reply: Reply = serde_json::from_str(&data).unwrap();
    assert_eq!(reply.id, request.id);
    let Payload::Context { root, pinned, .. } = reply.result.unwrap() else {
        panic!("expected local context");
    };
    assert!(!pinned);
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(std::path::PathBuf::from(root), cwd);
    assert!(input.try_recv().is_err());
}

fn add_direct_client(server: &mut HeadlessServer, id: u64) -> ClientWriter {
    let writer = ClientWriter::test_paused();
    server.clients.insert(
        id,
        ClientConnection::new_with_mode(
            ClientConnectionMode::TerminalPending,
            (100, 30),
            crate::kitty_graphics::HostCellSize::default(),
            id,
            RenderEncoding::TerminalAnsi,
            Some(writer.clone()),
        ),
    );
    writer
}

fn demo_open(server: &mut HeadlessServer, client_id: u64) -> String {
    server
        .open_terminal_host(client_id, "fork.terminal-surface-demo", "demo", 28, 20)
        .expect("spawn demo terminal")
        .0
}

fn host_action(
    server: &mut HeadlessServer,
    client_id: u64,
    action: crate::protocol::terminal_host::RequestAction,
) {
    let request = crate::protocol::terminal_host::Request {
        boot_id: server.client_shell_boot_id.clone(),
        request_id: 99,
        action,
    };
    server.handle_terminal_host_request(client_id, serde_json::to_string(&request).unwrap());
}

fn pump_terminal_host_events(server: &mut HeadlessServer) {
    while let Ok(event) = server.server_event_rx.try_recv() {
        server.handle_server_event(event);
    }
}

fn layout_api(
    server: &mut HeadlessServer,
    client_id: Option<u64>,
    method: api::schema::Method,
) -> api::schema::ResponseResult {
    let (respond_to, response_rx) = std::sync::mpsc::channel();
    let request = api::ApiRequestMessage {
        request: api::schema::Request {
            id: "layout-test".into(),
            method,
        },
        respond_to,
        response_write_complete: None,
    };
    if let Some(client_id) = client_id {
        server.handle_client_shell_api_request(client_id, request);
    } else {
        server.handle_api_request_with_shutdown_check(request);
    }
    let response = response_rx.recv().expect("layout API response");
    serde_json::from_str::<api::schema::SuccessResponse>(&response)
        .unwrap_or_else(|_| panic!("layout API failed: {response}"))
        .result
}

#[test]
fn terminal_host_navigation_transactions_refresh_and_hot_paths_do_not() {
    use api::schema::{
        EmptyParams, Method, PaneScrollParams, PaneSwapParams, PaneTarget, PaneZoomParams,
        PluginPaneFocusParams, Request, TabTarget, WorkspaceTarget,
    };
    let pane = || PaneTarget {
        pane_id: "1".into(),
    };
    let cases = [
        (
            Method::WorkspaceFocus(WorkspaceTarget {
                workspace_id: "1".into(),
            }),
            true,
        ),
        (Method::TabFocus(TabTarget { tab_id: "1".into() }), true),
        (Method::PaneFocus(pane()), true),
        (Method::PaneSwap(PaneSwapParams::default()), true),
        (Method::PaneZoom(PaneZoomParams::default()), true),
        (Method::PaneClose(pane()), true),
        (
            Method::PluginPaneFocus(PluginPaneFocusParams {
                pane_id: "1".into(),
            }),
            true,
        ),
        (Method::PaneClear(pane()), false),
        (
            Method::PaneScroll(PaneScrollParams {
                pane_id: "1".into(),
                offset_from_bottom: 0,
            }),
            false,
        ),
        (Method::SessionSnapshot(EmptyParams {}), false),
    ];
    for (method, expected) in cases {
        let name = method.operation().name;
        let request = Request {
            id: "classification".into(),
            method,
        };
        assert_eq!(
            HeadlessServer::terminal_host_context_may_change(&request),
            expected,
            "{name}"
        );
    }
}

#[tokio::test]
async fn terminal_host_public_plugin_focus_projects_context_across_spaces_immediately() {
    use api::schema::{Method, PluginPaneFocusParams, ResponseResult};

    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    server
        .app
        .state
        .workspaces
        .push(crate::workspace::Workspace::test_new("plugin-target"));
    server.app.state.ensure_test_terminals();
    server.app.state.mode = crate::app::Mode::Terminal;
    crate::ui::compute_view_with_runtime_registry(
        &mut server.app.state,
        &server.app.terminal_runtimes,
        Rect::new(0, 0, 100, 30),
    );
    install_demo(&mut server);
    let first_writer = add_owner(&mut server, 7);
    let second_writer = add_owner(&mut server, 8);
    let old_workspace = server.app.public_workspace_id(0);
    let old_tab = server.app.public_tab_id(0, 2).unwrap();
    let target_workspace = server.app.public_workspace_id(1);
    let target_tab = server.app.public_tab_id(1, 0).unwrap();
    for (client_id, workspace, tab) in [
        (7, &old_workspace, &old_tab),
        (8, &target_workspace, &target_tab),
    ] {
        server.clients.get_mut(&client_id).unwrap().shell_location =
            Some(crate::server::clients::ClientShellLocation {
                focused_workspace_id: Some(workspace.clone()),
                active_tab_ids: [(workspace.clone(), tab.clone())].into_iter().collect(),
            });
    }
    let pane_id = server.app.state.workspaces[1].tabs[0].root_pane;
    let public_pane = server.app.public_pane_id(1, pane_id).unwrap();
    server.app.state.plugin_panes.insert(
        pane_id,
        crate::app::state::PluginPaneRecord {
            plugin_id: "fork.terminal-surface-demo".into(),
            entrypoint: "demo".into(),
        },
    );
    let first_id = demo_open(&mut server, 7);
    let second_id = demo_open(&mut server, 8);
    for client_id in [7, 8] {
        server
            .clients
            .get_mut(&client_id)
            .unwrap()
            .terminal_host
            .as_mut()
            .unwrap()
            .next_context_check = Instant::now() + Duration::from_secs(60);
    }
    let before = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    let other_before = server.clients[&8]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    first_writer.test_drain();
    second_writer.test_drain();

    let response = layout_api(
        &mut server,
        None,
        Method::PluginPaneFocus(PluginPaneFocusParams {
            pane_id: public_pane.clone(),
        }),
    );
    assert!(matches!(response, ResponseResult::PluginPaneFocused { .. }));
    let context = &server.clients[&7].terminal_host.as_ref().unwrap().context;
    assert!(before.workspace_key.is_some());
    assert!(other_before.workspace_key.is_some());
    assert_ne!(before.workspace_key, other_before.workspace_key);
    assert_eq!(context.workspace_key, other_before.workspace_key);
    assert!(context.revision > before.revision);
    assert_eq!(
        context.workspace_id.as_deref(),
        Some(target_workspace.as_str())
    );
    assert_eq!(context.tab_id.as_deref(), Some(target_tab.as_str()));
    assert_eq!(context.first_pane_id.as_deref(), Some(public_pane.as_str()));
    assert_eq!(
        server.clients[&8].terminal_host.as_ref().unwrap().context,
        other_before
    );
    assert!(first_writer.test_drain().into_iter().map(read_server_message).any(|message|
        matches!(message, ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("\"event\":\"pending\""))));
    assert!(second_writer.test_drain().into_iter().map(read_server_message).all(|message|
        !matches!(message, ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("\"event\":\"pending\""))));
    assert!(server.close_terminal_host(7, &first_id));
    assert!(server.close_terminal_host(8, &second_id));
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn terminal_host_public_plugin_open_projects_only_actual_focus_changes() {
    use api::schema::{
        Method, PaneTarget, PluginManifestPane, PluginPaneOpenParams, PluginPanePlacement,
        ResponseResult,
    };

    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    server.app.state.switch_workspace_tab(0, 2);
    server.app.state.mode = crate::app::Mode::Terminal;
    crate::ui::compute_view_with_runtime_registry(
        &mut server.app.state,
        &server.app.terminal_runtimes,
        Rect::new(0, 0, 100, 30),
    );
    install_demo(&mut server);
    server
        .app
        .state
        .installed_plugins
        .get_mut("fork.terminal-surface-demo")
        .unwrap()
        .panes
        .push(PluginManifestPane {
            id: "focus-fixture".into(),
            title: "Focus fixture".into(),
            description: None,
            platforms: None,
            placement: PluginPanePlacement::Split,
            width: None,
            height: None,
            command: vec!["sh".into(), "-c".into(), "exec sleep 30".into()],
        });
    let _first_writer = add_owner(&mut server, 7);
    let _second_writer = add_owner(&mut server, 8);
    let workspace = server.app.public_workspace_id(0);
    let old_tab = server.app.public_tab_id(0, 2).unwrap();
    let target_tab = server.app.public_tab_id(0, 0).unwrap();
    for (client_id, tab) in [(7, &old_tab), (8, &target_tab)] {
        server.clients.get_mut(&client_id).unwrap().shell_location =
            Some(crate::server::clients::ClientShellLocation {
                focused_workspace_id: Some(workspace.clone()),
                active_tab_ids: [(workspace.clone(), tab.clone())].into_iter().collect(),
            });
    }
    let target_pane = server.app.state.workspaces[0].tabs[0].root_pane;
    let target_pane_id = server.app.public_pane_id(0, target_pane).unwrap();
    let first_id = demo_open(&mut server, 7);
    let second_id = demo_open(&mut server, 8);
    let before = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    let other = server.clients[&8]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    let params = |placement| PluginPaneOpenParams {
        plugin_id: "fork.terminal-surface-demo".into(),
        entrypoint: "focus-fixture".into(),
        placement: Some(placement),
        width: None,
        height: None,
        workspace_id: None,
        target_pane_id: Some(target_pane_id.clone()),
        direction: None,
        cwd: None,
        focus: false,
        env: Default::default(),
    };
    let ResponseResult::PluginPaneOpened { plugin_pane: split } = layout_api(
        &mut server,
        None,
        Method::PluginPaneOpen(params(PluginPanePlacement::Split)),
    ) else {
        panic!("expected unfocused split")
    };
    assert_eq!(
        server.clients[&7].terminal_host.as_ref().unwrap().context,
        before
    );
    assert_eq!(
        server.clients[&8].terminal_host.as_ref().unwrap().context,
        other
    );
    let ResponseResult::PluginPaneOpened {
        plugin_pane: zoomed,
    } = layout_api(
        &mut server,
        None,
        Method::PluginPaneOpen(params(PluginPanePlacement::Zoomed)),
    )
    else {
        panic!("expected focused zoomed plugin pane")
    };
    let focused = &server.clients[&7].terminal_host.as_ref().unwrap().context;
    assert_eq!(focused.tab_id.as_deref(), Some(target_tab.as_str()));
    assert_eq!(
        focused.first_pane_id.as_deref(),
        Some(target_pane_id.as_str())
    );
    assert!(focused.revision > before.revision);
    assert_eq!(
        server.clients[&8].terminal_host.as_ref().unwrap().context,
        other
    );
    assert!(server.close_terminal_host(7, &first_id));
    assert!(server.close_terminal_host(8, &second_id));
    for pane_id in [zoomed.pane.pane_id, split.pane.pane_id] {
        layout_api(&mut server, None, Method::PaneClose(PaneTarget { pane_id }));
    }
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn terminal_host_layout_transactions_invalidate_only_affected_client_before_render() {
    use api::schema::{
        Method, PaneMoveDestination, PaneMoveParams, PaneSwapParams, PaneTarget, PaneZoomMode,
        PaneZoomParams, SplitDirection,
    };
    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    server.app.state.mode = crate::app::Mode::Terminal;
    crate::ui::compute_view_with_runtime_registry(
        &mut server.app.state,
        &server.app.terminal_runtimes,
        Rect::new(0, 0, 100, 30),
    );
    install_demo(&mut server);
    let first_writer = add_owner(&mut server, 7);
    let second_writer = add_owner(&mut server, 8);
    let workspace = server.app.public_workspace_id(0);
    let source_tab = server.app.public_tab_id(0, 2).unwrap();
    let other_tab = server.app.public_tab_id(0, 0).unwrap();
    for (client_id, tab) in [(7, &source_tab), (8, &other_tab)] {
        server.clients.get_mut(&client_id).unwrap().shell_location =
            Some(crate::server::clients::ClientShellLocation {
                focused_workspace_id: Some(workspace.clone()),
                active_tab_ids: [(workspace.clone(), tab.clone())].into_iter().collect(),
            });
    }
    let first_id = demo_open(&mut server, 7);
    let second_id = demo_open(&mut server, 8);
    let panes = server.app.state.workspaces[0].tabs[2].layout.pane_ids();
    assert!(panes.len() >= 3);
    let first_pane = server.app.public_pane_id(0, panes[0]).unwrap();
    let second_pane = server.app.public_pane_id(0, panes[1]).unwrap();
    let before = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    let other_before = server.clients[&8]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    assert_eq!(before.first_pane_id.as_deref(), Some(first_pane.as_str()));

    let response = layout_api(
        &mut server,
        Some(7),
        Method::PaneSwap(PaneSwapParams {
            source_pane_id: Some(first_pane.clone()),
            target_pane_id: Some(second_pane.clone()),
            ..PaneSwapParams::default()
        }),
    );
    assert!(matches!(response, api::schema::ResponseResult::PaneSwap { ref swap } if swap.changed));
    let swapped = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    assert_eq!(swapped.first_pane_id.as_deref(), Some(second_pane.as_str()));
    assert!(swapped.revision > before.revision);
    assert_eq!(
        server.clients[&8].terminal_host.as_ref().unwrap().context,
        other_before
    );
    server.render_and_stream();
    let messages = first_writer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .collect::<Vec<_>>();
    let pending = messages.iter().position(|message| matches!(message,
        ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("\"event\":\"pending\"")))
        .expect("context invalidation control");
    if let Some(surface) = messages
        .iter()
        .position(|message| matches!(message, ServerMessage::PaneSurface(_)))
    {
        assert!(
            pending < surface,
            "invalidation must precede the new central surface"
        );
    }
    assert!(second_writer.test_drain().into_iter().map(read_server_message).all(|message|
        !matches!(message, ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("\"event\":\"pending\""))));

    layout_api(
        &mut server,
        Some(7),
        Method::PaneZoom(PaneZoomParams {
            pane_id: Some(second_pane.clone()),
            mode: PaneZoomMode::On,
        }),
    );
    assert_eq!(
        server.clients[&7].terminal_host.as_ref().unwrap().context,
        swapped
    );
    layout_api(
        &mut server,
        Some(7),
        Method::PaneZoom(PaneZoomParams {
            pane_id: Some(second_pane.clone()),
            mode: PaneZoomMode::Off,
        }),
    );
    assert_eq!(
        server.clients[&7].terminal_host.as_ref().unwrap().context,
        swapped
    );
    layout_api(
        &mut server,
        None,
        Method::PaneMove(PaneMoveParams {
            pane_id: second_pane,
            destination: PaneMoveDestination::Tab {
                tab_id: other_tab,
                target_pane_id: None,
                split: SplitDirection::Right,
                ratio: None,
            },
            focus: false,
        }),
    );
    let moved = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    assert_ne!(moved.first_pane_id, swapped.first_pane_id);
    assert!(moved.revision > swapped.revision);
    assert_eq!(
        server.clients[&8].terminal_host.as_ref().unwrap().context,
        other_before
    );
    let root = moved.first_pane_id.clone().unwrap();
    layout_api(
        &mut server,
        None,
        Method::PaneClose(PaneTarget { pane_id: root }),
    );
    assert_ne!(
        server.clients[&7]
            .terminal_host
            .as_ref()
            .unwrap()
            .context
            .first_pane_id,
        moved.first_pane_id
    );
    assert_eq!(
        server.clients[&8].terminal_host.as_ref().unwrap().context,
        other_before
    );
    assert!(server.close_terminal_host(7, &first_id));
    assert!(server.close_terminal_host(8, &second_id));
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn terminal_host_capacity_releases_failed_starts_and_reaps_after_detaching() {
    let mut server = test_headless_server();
    install_demo(&mut server);
    let _first = add_owner(&mut server, 7);
    let second = add_owner(&mut server, 8);
    let mut held = Vec::new();
    for _ in 1..crate::server::terminal_host::MAX_TERMINAL_HOST_INSTANCES {
        held.push(server.terminal_host_reaper.try_reserve().unwrap());
    }
    assert_eq!(
        server
            .open_terminal_host(7, "missing.plugin", "none", 28, 20)
            .unwrap_err()
            .0,
        "plugin_terminal_unavailable"
    );
    let original_command = server.app.state.installed_plugins["fork.terminal-surface-demo"]
        .terminal_surfaces[0]
        .command
        .clone();
    server
        .app
        .state
        .installed_plugins
        .get_mut("fork.terminal-surface-demo")
        .unwrap()
        .terminal_surfaces[0]
        .command = vec!["/__herdr_missing_terminal_host_program__".into()];
    assert_eq!(
        server
            .open_terminal_host(7, "fork.terminal-surface-demo", "demo", 28, 20)
            .unwrap_err()
            .0,
        "terminal_spawn_failed"
    );
    server
        .app
        .state
        .installed_plugins
        .get_mut("fork.terminal-surface-demo")
        .unwrap()
        .terminal_surfaces[0]
        .command = original_command;
    let free = server
        .terminal_host_reaper
        .try_reserve()
        .expect("failed start released slot");
    drop(free);
    server.clients.get_mut(&7).unwrap().shell_surface_active = false;
    assert_eq!(
        server
            .open_terminal_host(7, "fork.terminal-surface-demo", "demo", 28, 20)
            .unwrap_err()
            .0,
        "surface_inactive"
    );
    let free = server
        .terminal_host_reaper
        .try_reserve()
        .expect("cancelled start kept slot free");
    drop(free);
    server.clients.get_mut(&7).unwrap().shell_surface_active = true;
    let id = demo_open(&mut server, 7);
    assert_eq!(
        server
            .open_terminal_host(8, "fork.terminal-surface-demo", "demo", 28, 20)
            .unwrap_err()
            .0,
        "terminal_host_capacity"
    );
    assert!(server.close_terminal_host(7, &id));
    assert!(server.clients[&7].terminal_host.is_none());
    assert!(server.runtime_for_terminal_id_string(&id).is_none());
    host_action(
        &mut server,
        8,
        crate::protocol::terminal_host::RequestAction::List,
    );
    assert!(
        !second.test_drain().is_empty(),
        "other clients continue while reaping"
    );
    let permit = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(permit) = server.terminal_host_reaper.try_reserve() {
                break permit;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("closed host eventually releases its slot");
    drop(permit);
    drop(held);
}

#[tokio::test]
async fn terminal_host_resize_stale_completion_and_failure_are_local() {
    let mut server = test_headless_server();
    install_demo(&mut server);
    let first = add_owner(&mut server, 7);
    let second = add_owner(&mut server, 8);
    let id = demo_open(&mut server, 7);
    let other_id = demo_open(&mut server, 8);
    let path = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .publisher
        .path()
        .to_owned();
    let other = server.clients[&8]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    server.update_terminal_host(7, &id, true, 29, 20);
    let old_revision = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .revision;
    server.update_terminal_host(7, &id, true, 30, 20);
    let current_revision = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .revision;
    assert!(current_revision > old_revision);
    server.handle_terminal_host_resize_completed(crate::server::terminal_host::ResizeCompletion {
        client_id: 7,
        instance_id: id.clone(),
        context_revision: old_revision,
        result: Ok(()),
        cancelled: false,
    });
    assert!(
        server.clients[&7]
            .terminal_host
            .as_ref()
            .unwrap()
            .resize_pending
    );
    let published: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(
        published["revision"], 1,
        "stale completion must not publish new context"
    );
    assert_eq!(
        server.clients[&8].terminal_host.as_ref().unwrap().context,
        other
    );
    server.handle_terminal_host_resize_completed(crate::server::terminal_host::ResizeCompletion {
        client_id: 7,
        instance_id: id.clone(),
        context_revision: current_revision,
        result: Err("PTY resize timed out".into()),
        cancelled: false,
    });
    assert!(server.clients[&7].terminal_host.is_none());
    assert!(server.runtime_for_terminal_id_string(&id).is_none());
    assert!(first.test_drain().into_iter().map(read_server_message).any(|message|
        matches!(message, ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("\"event\":\"failed\""))));
    assert!(second.test_drain().is_empty());
    server.handle_terminal_host_context_failed(8, other_id, "test write error".into());
    assert!(server.clients[&8].terminal_host.is_none());
    assert!(second.test_drain().into_iter().map(read_server_message).any(|message|
        matches!(message, ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("\"event\":\"failed\""))));
}

#[tokio::test]
async fn terminal_host_isolates_owner_effects_and_rejects_stale_boot() {
    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    install_demo(&mut server);
    let first = add_owner(&mut server, 7);
    let second = add_owner(&mut server, 8);
    server.foreground_client_id = Some(8);
    server.app.state.assert_invariants_for_test();

    let first_id = demo_open(&mut server, 7);
    let second_id = demo_open(&mut server, 8);
    server.app.state.assert_invariants_for_test();
    assert_ne!(first_id, second_id);
    let pane_id = server.clients[&7].terminal_host.as_ref().unwrap().pane_id;
    server.handle_terminal_host_runtime_event(
        7,
        first_id.clone(),
        AppEvent::TerminalBell { pane_id, count: 2 },
    );
    server.handle_terminal_host_runtime_event(
        7,
        first_id.clone(),
        AppEvent::ClipboardWrite {
            pane_id,
            content: b"first".to_vec(),
        },
    );
    let received = first
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .collect::<Vec<_>>();
    assert!(received
        .iter()
        .any(|message| matches!(message, ServerMessage::TerminalBell { count: 2 })));
    assert!(received
        .iter()
        .any(|message| matches!(message, ServerMessage::Clipboard { data } if data == "Zmlyc3Q=")));
    assert!(second.test_drain().is_empty());

    let stale = api::schema::Request {
        id: "stale".into(),
        method: api::schema::Method::TerminalInstanceClose(
            api::schema::TerminalInstanceCloseParams {
                boot_id: "old-boot".into(),
                instance_id: first_id.clone(),
            },
        ),
    };
    let (response, changed) = server.handle_terminal_instance_api(&stale);
    assert!(!changed);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&response).unwrap()["error"]["code"],
        "stale_boot"
    );
    assert!(server.clients[&7].terminal_host.is_some());

    let stale_open = api::schema::Request {
        id: "stale-open".into(),
        method: api::schema::Method::TerminalInstanceOpen(
            api::schema::TerminalInstanceOpenParams {
                boot_id: "old-boot".into(),
                client_id: 7,
                plugin_id: "fork.terminal-surface-demo".into(),
                entrypoint: "demo".into(),
                cols: 28,
                rows: 20,
            },
        ),
    };
    let (response, changed) = server.handle_terminal_instance_api(&stale_open);
    assert!(!changed);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&response).unwrap()["error"]["code"],
        "stale_boot"
    );
    assert_eq!(
        server.clients[&7]
            .terminal_host
            .as_ref()
            .unwrap()
            .terminal_id
            .as_str(),
        first_id
    );

    assert!(server.close_terminal_host(7, &first_id));
    server.handle_terminal_host_runtime_event(
        7,
        first_id,
        AppEvent::ClipboardWrite {
            pane_id,
            content: b"late".to_vec(),
        },
    );
    assert!(first.test_drain().is_empty());
    assert!(second.test_drain().is_empty());
    server.app.state.assert_invariants_for_test();
    server.remove_client(8);
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn terminal_host_surface_deactivation_closes_before_or_after_open() {
    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    install_demo(&mut server);
    let writer = add_owner(&mut server, 7);
    let request = crate::protocol::terminal_host::Request {
        boot_id: "test-boot".into(),
        request_id: 42,
        action: crate::protocol::terminal_host::RequestAction::Open {
            plugin_id: "fork.terminal-surface-demo".into(),
            entrypoint: "demo".into(),
            cols: 28,
            rows: 20,
        },
    };
    server.handle_terminal_host_request(7, serde_json::to_string(&request).unwrap());
    let id = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .terminal_id
        .to_string();
    server
        .set_client_shell_surface_active(7, false)
        .expect("deactivate owner");
    assert!(server.clients[&7].terminal_host.is_none());
    assert!(server.runtime_for_terminal_id_string(&id).is_none());
    let responses = writer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .collect::<Vec<_>>();
    assert!(responses.iter().any(
        |message| matches!(message, ServerMessage::EndpointControl { kind, data }
        if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("opened"))
    ));
    // The queued Opened response may reach the old client after deactivation;
    // the server has already retired its process, and a late Open cannot revive it.
    server.handle_terminal_host_request(7, serde_json::to_string(&request).unwrap());
    assert!(server.clients[&7].terminal_host.is_none());
    assert!(writer.test_drain().into_iter().map(read_server_message).any(|message| matches!(message,
        ServerMessage::EndpointControl { kind, data } if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("not active"))));
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn terminal_host_explicit_update_resynchronizes_only_its_owner() {
    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    install_demo(&mut server);
    let first = add_owner(&mut server, 7);
    let second = add_owner(&mut server, 8);
    let first_id = demo_open(&mut server, 7);
    let second_id = demo_open(&mut server, 8);
    let before = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    let other = server.clients[&8]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();

    // A rapid A -> B -> A navigation can leave the final server context
    // unchanged. An explicit update still supplies a new revision to A.
    server.update_terminal_host(7, &first_id, true, before.cols, before.rows);
    let mut after = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    assert_eq!(after.revision, before.revision + 1);
    after.revision = before.revision;
    assert_eq!(after, before);
    assert_eq!(
        server.clients[&8].terminal_host.as_ref().unwrap().context,
        other
    );
    let pending = first
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .collect::<Vec<_>>();
    assert!(pending.iter().any(|message| matches!(message,
        ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND
                && data.contains("\"event\":\"pending\""))));
    assert!(!pending.iter().any(|message| matches!(message,
        ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND
                && data.contains("\"event\":\"context\""))));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            pump_terminal_host_events(&mut server);
            if !server.clients[&7]
                .terminal_host
                .as_ref()
                .unwrap()
                .resize_pending
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("real PTY resize completed");
    assert!(first
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .any(|message| {
            match message {
                ServerMessage::EndpointControl { kind, data }
                    if kind == crate::protocol::terminal_host::STATUS_KIND =>
                {
                    let status: crate::protocol::terminal_host::Status =
                        serde_json::from_str(&data).unwrap();
                    matches!(status.event,
                    crate::protocol::terminal_host::StatusEvent::Context { instance_id, context }
                    if instance_id == first_id && context.revision == before.revision + 1)
                }
                _ => false,
            }
        }));
    assert!(second.test_drain().is_empty());
    assert!(server.close_terminal_host(7, &first_id));
    assert!(server.close_terminal_host(8, &second_id));
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn terminal_host_focus_mouse_and_keyboard_modes_follow_the_owning_client() {
    use crate::protocol::terminal_host::RequestAction;
    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    install_demo(&mut server);
    let first_writer = add_owner(&mut server, 7);
    let second_writer = add_owner(&mut server, 8);
    let workspace = server.app.public_workspace_id(0);
    let first_tab = server.app.public_tab_id(0, 0).unwrap();
    let second_tab = server.app.public_tab_id(0, 1).unwrap();
    for (client_id, tab) in [(7, &first_tab), (8, &second_tab)] {
        let client = server.clients.get_mut(&client_id).unwrap();
        client.shell_location = Some(crate::server::clients::ClientShellLocation {
            focused_workspace_id: Some(workspace.clone()),
            active_tab_ids: [(workspace.clone(), tab.clone())].into_iter().collect(),
        });
        client.outer_terminal_focus = Some(true);
        client.pixel_mouse = true;
        client.cell_size = crate::kitty_graphics::HostCellSize {
            width_px: 10,
            height_px: 20,
        };
    }
    let first_id = demo_open(&mut server, 7);
    let second_id = demo_open(&mut server, 8);
    let first_terminal = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .terminal_id
        .clone();
    let second_terminal = server.clients[&8]
        .terminal_host
        .as_ref()
        .unwrap()
        .terminal_id
        .clone();
    server.app.shutdown_terminal_runtime(first_terminal.clone());
    server
        .app
        .shutdown_terminal_runtime(second_terminal.clone());
    let (first_runtime, mut first_input) =
        crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
            28,
            20,
            0,
            b"\x1b[?1000h\x1b[?1006h\x1b[?1016h\x1b[?1004h\x1b[>15u",
            32,
        );
    first_runtime.resize(20, 28, 10, 20);
    let (second_runtime, mut second_input) =
        crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
            28,
            20,
            0,
            b"\x1b[?1004h",
            32,
        );
    server
        .app
        .terminal_runtimes
        .insert(first_terminal, first_runtime);
    server
        .app
        .terminal_runtimes
        .insert(second_terminal, second_runtime);
    for (client_id, instance_id) in [(7, &first_id), (8, &second_id)] {
        host_action(
            &mut server,
            client_id,
            RequestAction::Focus {
                instance_id: instance_id.clone(),
                focused: true,
            },
        );
    }
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[I");
    assert_eq!(second_input.try_recv().unwrap().as_ref(), b"\x1b[I");
    server.stream_host_mouse_capture_mode();
    server.stream_direct_terminal_keyboard_mode();
    let first_modes = first_writer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .collect::<Vec<_>>();
    let second_modes = second_writer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .collect::<Vec<_>>();
    assert!(first_modes.iter().any(|message| matches!(
        message,
        ServerMessage::MouseCapture {
            enabled: true,
            sgr_pixels: true
        }
    )));
    assert!(first_modes.iter().any(|message| matches!(
        message,
        ServerMessage::ClientShellKeyboardReportAll { enabled: true }
    )));
    assert!(second_modes.iter().any(|message| matches!(
        message,
        ServerMessage::MouseCapture {
            enabled: false,
            sgr_pixels: false
        }
    )));
    assert!(second_modes.iter().any(|message| matches!(
        message,
        ServerMessage::ClientShellKeyboardReportAll { enabled: false }
    )));

    for kind in [
        protocol::ClientMouseKind::Down(protocol::ClientMouseButton::Left),
        protocol::ClientMouseKind::Up(protocol::ClientMouseButton::Left),
    ] {
        host_action(
            &mut server,
            7,
            RequestAction::Input {
                instance_id: first_id.clone(),
                events: vec![protocol::ClientPaneInputEvent::Mouse {
                    kind,
                    position: protocol::ClientMousePosition::Pixels {
                        x: 21,
                        y: 22,
                        column: 2,
                        row: 1,
                    },
                    geometry: Some(protocol::ClientMouseGeometry {
                        cols: 28,
                        rows: 20,
                        width_px: 280,
                        height_px: 400,
                    }),
                    modifiers: 0,
                    lines: 1,
                }],
            },
        );
    }
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[<0;21;22M");
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[<0;21;22m");
    assert!(second_input.try_recv().is_err());

    let key = protocol::ClientPaneInputEvent::Key {
        code: protocol::ClientKeyCode::Char('x'),
        modifiers: 0,
        kind: protocol::ClientKeyKind::Press,
        repeat_count: 1,
        shifted_codepoint: None,
        generated_text: Some("x".into()),
        tracks_release: true,
        physical_key_id: Some(45),
        windows_record: None,
    };
    host_action(
        &mut server,
        7,
        RequestAction::Input {
            instance_id: first_id.clone(),
            events: vec![key.clone()],
        },
    );
    assert!(!first_input.try_recv().unwrap().is_empty());
    host_action(
        &mut server,
        7,
        RequestAction::Focus {
            instance_id: first_id.clone(),
            focused: false,
        },
    );
    assert!(first_input.try_recv().unwrap().ends_with(b";1:3u"));
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[O");
    server.stream_direct_terminal_keyboard_mode();
    assert!(first_writer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .any(|message| matches!(
            message,
            ServerMessage::ClientShellKeyboardReportAll { enabled: false }
        )));
    assert!(second_writer.test_drain().is_empty());

    host_action(
        &mut server,
        7,
        RequestAction::Focus {
            instance_id: first_id.clone(),
            focused: true,
        },
    );
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[I");
    server.stream_direct_terminal_keyboard_mode();
    first_writer.test_drain();
    host_action(
        &mut server,
        7,
        RequestAction::Input {
            instance_id: first_id.clone(),
            events: vec![key.clone()],
        },
    );
    assert!(!first_input.try_recv().unwrap().is_empty());
    server.app.install_test_popup_runtime(
        crate::terminal::TerminalRuntime::test_with_screen_bytes(40, 12, b"popup"),
    );
    server.popup_owner_tab_id = Some(first_tab);
    server.sync_terminal_host_focuses();
    assert!(first_input.try_recv().unwrap().ends_with(b";1:3u"));
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[O");
    assert!(second_input.try_recv().is_err());
    let mut late_release = key.clone();
    if let protocol::ClientPaneInputEvent::Key { kind, .. } = &mut late_release {
        *kind = protocol::ClientKeyKind::Release;
    }
    host_action(
        &mut server,
        7,
        RequestAction::Input {
            instance_id: first_id.clone(),
            events: vec![late_release],
        },
    );
    assert!(first_input.try_recv().is_err());
    server.stream_direct_terminal_keyboard_mode();
    assert!(first_writer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .any(|message| matches!(
            message,
            ServerMessage::ClientShellKeyboardReportAll { enabled: false }
        )));
    server.app.close_popup_pane();
    server.popup_owner_tab_id = None;
    server.sync_terminal_host_focuses();
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[I");

    assert!(server.handle_server_event(ServerEvent::ClientShellFocus {
        client_id: 7,
        focused: false
    }));
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[O");
    assert!(server.handle_server_event(ServerEvent::ClientShellFocus {
        client_id: 7,
        focused: true
    }));
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[I");
    server.update_terminal_host(7, &first_id, false, 28, 20);
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[O");
    server.update_terminal_host(7, &first_id, true, 28, 20);
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[I");
    assert!(second_input.try_recv().is_err());

    host_action(
        &mut server,
        7,
        RequestAction::Input {
            instance_id: first_id.clone(),
            events: vec![key],
        },
    );
    assert!(!first_input.try_recv().unwrap().is_empty());
    server.remove_client(7);
    assert!(first_input.try_recv().unwrap().ends_with(b";1:3u"));
    assert_eq!(first_input.try_recv().unwrap().as_ref(), b"\x1b[O");
    assert!(second_input.try_recv().is_err());
    assert!(server.close_terminal_host(8, &second_id));
    assert_eq!(second_input.try_recv().unwrap().as_ref(), b"\x1b[O");
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn terminal_host_focus_reports_reach_a_running_plugin_pty() {
    use crate::protocol::terminal_host::RequestAction;
    let mut server = test_headless_server();
    install_demo(&mut server);
    let _writer = add_owner(&mut server, 7);
    server.clients.get_mut(&7).unwrap().outer_terminal_focus = Some(true);
    let id = demo_open(&mut server, 7);
    let terminal_id = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .terminal_id
        .clone();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let runtime = server.app.terminal_runtimes.get(&terminal_id).unwrap();
        let (buffer, cursor) =
            crate::server::render_stream::render_terminal_virtual(runtime, Rect::new(0, 0, 28, 20));
        if frame_text(&FrameData::from_ratatui_buffer(&buffer, cursor)).contains("Press q") {
            break;
        }
        assert!(Instant::now() < deadline, "demo PTY did not become ready");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    server
        .app
        .terminal_runtimes
        .get(&terminal_id)
        .unwrap()
        .test_process_pty_bytes(b"\x1b[?1004h");
    for (focused, marker) in [(true, "Last input: ?[I"), (false, "Last input: ?[O")] {
        host_action(
            &mut server,
            7,
            RequestAction::Focus {
                instance_id: id.clone(),
                focused,
            },
        );
        loop {
            let runtime = server.app.terminal_runtimes.get(&terminal_id).unwrap();
            let (buffer, cursor) = crate::server::render_stream::render_terminal_virtual(
                runtime,
                Rect::new(0, 0, 28, 20),
            );
            if frame_text(&FrameData::from_ratatui_buffer(&buffer, cursor)).contains(marker) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "focus report did not reach the demo PTY: {marker}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    assert!(server.close_terminal_host(7, &id));
}

#[tokio::test]
async fn terminal_host_does_not_render_idle_or_hidden_sources() {
    let mut server = test_headless_server();
    install_demo(&mut server);
    let writer = add_owner(&mut server, 7);
    let id = demo_open(&mut server, 7);
    server.send_terminal_host_frame(7);
    assert!(!writer.test_drain().is_empty());
    server.send_terminal_host_frame(7);
    assert!(writer.test_drain().is_empty());
    server.update_terminal_host(7, &id, false, 28, 20);
    writer.test_drain();
    let pane = server.clients[&7].terminal_host.as_ref().unwrap().pane_id;
    let mut dirty = HashSet::from([pane]);
    assert!(!server.stream_terminal_host_sources(&mut dirty));
    assert!(dirty.is_empty());
    assert!(writer.test_drain().is_empty());
    assert!(server.close_terminal_host(7, &id));
}

#[tokio::test]
async fn terminal_host_oversize_error_discards_only_its_pending_frame() {
    let mut server = test_headless_server();
    install_demo(&mut server);
    let writer = add_owner(&mut server, 7);
    let other_writer = add_owner(&mut server, 8);
    let instance = demo_open(&mut server, 7);
    let other_instance = demo_open(&mut server, 8);
    assert!(server.send_terminal_host_frame(7));
    assert!(server.send_terminal_host_frame(8));
    let central = vec![1, 2, 3];
    writer.test_fill_render(central.clone());

    // This valid cell geometry serializes past the normal frame byte limit.
    // A paused writer represents a slow client with an earlier frame queued.
    let host = server
        .clients
        .get_mut(&7)
        .unwrap()
        .terminal_host
        .as_mut()
        .unwrap();
    host.context.cols = 400;
    host.context.rows = 300;
    host.frame_pending = true;
    assert!(!server.send_terminal_host_frame(7));
    let queued = writer.test_drain();
    assert_eq!(queued.len(), 2, "error and unrelated central frame remain");
    assert_eq!(queued[1], central);
    assert!(matches!(read_server_message(queued[0].clone()),
        ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND
                && data.contains("\"event\":\"error\"")
                && data.contains("too large")));
    let other = other_writer.test_drain();
    assert_eq!(other.len(), 1, "other owner's host frame remains queued");
    assert!(matches!(read_server_message(other[0].clone()),
        ServerMessage::EndpointControl { kind, .. }
            if kind == crate::protocol::terminal_host::FRAME_KIND));
    assert!(server.close_terminal_host(7, &instance));
    assert!(server.close_terminal_host(8, &other_instance));
}

#[tokio::test]
async fn terminal_host_context_ack_gates_real_pty_frames_and_ignores_out_of_order_markers() {
    use crate::protocol::terminal_host::{Frame, RequestAction, FRAME_KIND};
    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/plugins/terminal-surface"
    );
    let mut plugin = crate::app::load_plugin_manifest(path, true).expect("demo manifest");
    plugin.terminal_surfaces[0].command = vec![
        "python3".into(),
        "-u".into(),
        "-c".into(),
        r#"
import json, os, sys, tty
tty.setcbreak(0)
def ack(revision):
    sys.stdout.write("\x1b]5150;herdr-context-ack-v1;%s\x07" % revision)
    sys.stdout.flush()
def paint():
    with open(os.environ["HERDR_PLUGIN_CONTEXT_PATH"], encoding="utf-8") as source:
        context = json.load(source)
    size = os.get_terminal_size(0)
    sys.stdout.write("\x1b[2J\x1b[HTab: %s\r\nSIZE:%sx%s\r\n" %
                     (context["tab_id"], size.columns, size.lines))
    sys.stdout.flush()
    ack(context["revision"])
paint()
while True:
    data = os.read(0, 128)
    if not data:
        break
    for byte in data:
        if byte == ord("s"):
            sys.stdout.write("PENDING\r\n")
            sys.stdout.flush()
            ack(1)
            ack(999999)
        elif byte == ord("a"):
            paint()
"#
        .into(),
    ];
    server
        .app
        .state
        .installed_plugins
        .insert(plugin.plugin_id.clone(), plugin);
    let first_writer = add_owner(&mut server, 7);
    let second_writer = add_owner(&mut server, 8);
    let workspace = server.app.public_workspace_id(0);
    let first_tab = server.app.public_tab_id(0, 0).unwrap();
    let second_tab = server.app.public_tab_id(0, 1).unwrap();
    for (client_id, tab) in [(7, &first_tab), (8, &second_tab)] {
        server.clients.get_mut(&client_id).unwrap().shell_location =
            Some(crate::server::clients::ClientShellLocation {
                focused_workspace_id: Some(workspace.clone()),
                active_tab_ids: [(workspace.clone(), tab.clone())].into_iter().collect(),
            });
    }
    let first_id = demo_open(&mut server, 7);
    let second_id = demo_open(&mut server, 8);
    let host = server.clients[&7].terminal_host.as_ref().unwrap();
    let pane_id = host.pane_id;
    let terminal_id = host.terminal_id.clone();
    let context_path = host.publisher.path().to_owned();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if server.clients[&7]
            .terminal_host
            .as_ref()
            .unwrap()
            .context_ack
            .as_ref()
            .unwrap()
            .is_confirmed(1)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "initial PTY context was not confirmed"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    server.send_terminal_host_frame(7);
    let initial = first_writer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .find_map(|message| match message {
            ServerMessage::EndpointControl { kind, data } if kind == FRAME_KIND => {
                Some(serde_json::from_str::<Frame>(&data).unwrap())
            }
            _ => None,
        })
        .expect("initial confirmed frame");
    assert!(frame_text(&initial.frame).contains(&format!("Tab: {first_tab}")));
    let other_before = server.clients[&8]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();

    server
        .clients
        .get_mut(&7)
        .unwrap()
        .shell_location
        .as_mut()
        .unwrap()
        .active_tab_ids
        .insert(workspace, second_tab.clone());
    server.update_terminal_host(7, &first_id, true, 28, 20);
    let revision = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .revision;
    assert_eq!(revision, 2);
    assert_eq!(
        server.clients[&8].terminal_host.as_ref().unwrap().context,
        other_before
    );
    assert!(first_writer.test_drain().into_iter().map(read_server_message).all(|message|
        !matches!(message, ServerMessage::EndpointControl { kind, .. } if kind == FRAME_KIND)));
    let _ = server.app.render_dirty.take();
    let mut early = HashSet::from([pane_id]);
    assert!(!server.stream_terminal_host_sources(&mut early));
    assert!(
        first_writer.test_drain().is_empty(),
        "old PTY content must not be relabeled"
    );

    loop {
        pump_terminal_host_events(&mut server);
        let current: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&context_path).unwrap()).unwrap();
        if current["revision"] == revision {
            break;
        }
        assert!(Instant::now() < deadline, "new context was not published");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(first_writer.test_drain().into_iter().map(read_server_message).all(|message|
        !matches!(message, ServerMessage::EndpointControl { kind, .. } if kind == FRAME_KIND)));
    host_action(
        &mut server,
        7,
        RequestAction::Input {
            instance_id: first_id.clone(),
            events: vec![protocol::ClientPaneInputEvent::TextCommit("s".into())],
        },
    );
    loop {
        let runtime = server.app.terminal_runtimes.get(&terminal_id).unwrap();
        let (buffer, cursor) =
            crate::server::render_stream::render_terminal_virtual(runtime, Rect::new(0, 0, 28, 20));
        if frame_text(&FrameData::from_ratatui_buffer(&buffer, cursor)).contains("PENDING") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "input was not delivered while waiting"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context_ack
        .as_ref()
        .unwrap()
        .is_confirmed(revision));
    let mut stale = HashSet::from([pane_id]);
    assert!(!server.stream_terminal_host_sources(&mut stale));
    assert!(
        first_writer.test_drain().is_empty(),
        "stale and future markers cannot unlock a frame"
    );

    let now = Instant::now();
    let host = server
        .clients
        .get_mut(&7)
        .unwrap()
        .terminal_host
        .as_mut()
        .unwrap();
    host.ack_notice_deadline = Some(now);
    host.next_context_check = now;
    server.refresh_terminal_host_contexts(now);
    assert!(first_writer.test_drain().into_iter().map(read_server_message).any(|message|
        matches!(message, ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("No context confirmation yet"))));

    let _ = server.app.render_dirty.take();
    host_action(
        &mut server,
        7,
        RequestAction::Input {
            instance_id: first_id.clone(),
            events: vec![protocol::ClientPaneInputEvent::TextCommit("a".into())],
        },
    );
    loop {
        if server.clients[&7]
            .terminal_host
            .as_ref()
            .unwrap()
            .context_ack
            .as_ref()
            .unwrap()
            .is_confirmed(revision)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "current PTY context was not confirmed"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let mut render = server.app.render_dirty.take();
    assert!(
        render.pty_sources.contains(&pane_id),
        "confirmation must wake a consumed render signal"
    );
    assert!(server.stream_terminal_host_sources(&mut render.pty_sources));
    let frame = first_writer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .find_map(|message| match message {
            ServerMessage::EndpointControl { kind, data } if kind == FRAME_KIND => {
                Some(serde_json::from_str::<Frame>(&data).unwrap())
            }
            _ => None,
        })
        .expect("confirmed replacement frame");
    assert_eq!(frame.context_revision, revision);
    assert!(frame_text(&frame.frame).contains(&format!("Tab: {second_tab}")));
    assert!(!frame_text(&frame.frame).contains(&format!("Tab: {first_tab}")));
    assert!(second_writer.test_drain().is_empty());

    let _controller = add_direct_client(&mut server, 9);
    assert!(server.control_terminal_client(9, first_id.clone(), false));
    assert!(
        server.clients[&7]
            .terminal_host
            .as_ref()
            .unwrap()
            .control_suspended
    );
    assert!(first_writer.test_drain().into_iter().map(read_server_message).any(|message|
        matches!(message, ServerMessage::EndpointControl { kind, data }
            if kind == crate::protocol::terminal_host::STATUS_KIND && data.contains("controlled elsewhere"))));
    assert!(!server.send_terminal_host_frame(7));
    assert!(second_writer.test_drain().is_empty());
    server.remove_client(9);
    // A newer owner resize may replace the restore before the actor completes.
    server.update_terminal_host(7, &first_id, true, 31, 19);
    let final_revision = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .revision;
    loop {
        pump_terminal_host_events(&mut server);
        let current: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&context_path).unwrap()).unwrap();
        if current["revision"] == final_revision {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "restored PTY geometry was not published"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    first_writer.test_drain();
    host_action(
        &mut server,
        7,
        RequestAction::Input {
            instance_id: first_id.clone(),
            events: vec![protocol::ClientPaneInputEvent::TextCommit("a".into())],
        },
    );
    loop {
        if server.clients[&7]
            .terminal_host
            .as_ref()
            .unwrap()
            .context_ack
            .as_ref()
            .unwrap()
            .is_confirmed(final_revision)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "restored PTY context was not confirmed"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let mut restored = server.app.render_dirty.take();
    if !restored.pty_sources.contains(&pane_id) {
        restored.pty_sources.insert(pane_id);
    }
    assert!(server.stream_terminal_host_sources(&mut restored.pty_sources));
    let frame = first_writer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .find_map(|message| match message {
            ServerMessage::EndpointControl { kind, data } if kind == FRAME_KIND => {
                Some(serde_json::from_str::<Frame>(&data).unwrap())
            }
            _ => None,
        })
        .expect("confirmed restored frame");
    assert_eq!(frame.context_revision, final_revision);
    assert!(frame_text(&frame.frame).contains("SIZE:31x19"));
    assert!(second_writer.test_drain().is_empty());
    assert!(server.close_terminal_host(7, &first_id));
    assert!(server.close_terminal_host(8, &second_id));
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn terminal_host_switches_layout_context_and_ignores_old_cwd_observations() {
    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    install_demo(&mut server);
    let _writer = add_owner(&mut server, 7);
    let workspace_id = server.app.public_workspace_id(0);
    let first_tab = server.app.public_tab_id(0, 0).unwrap();
    let second_tab = server.app.public_tab_id(0, 1).unwrap();
    let terminal_a = {
        let tab = &server.app.state.workspaces[0].tabs[0];
        tab.terminal_id(tab.layout.pane_ids()[0]).unwrap().clone()
    };
    let terminal_b = {
        let tab = &server.app.state.workspaces[0].tabs[1];
        tab.terminal_id(tab.layout.pane_ids()[0]).unwrap().clone()
    };
    server.app.state.terminals.get_mut(&terminal_a).unwrap().cwd = "/tmp/host-a".into();
    server.app.state.terminals.get_mut(&terminal_b).unwrap().cwd = "/tmp/host-b".into();
    let runtime = crate::terminal::TerminalRuntime::test_with_screen_bytes(40, 20, b"");
    runtime.test_set_child_pid(123);
    server
        .app
        .terminal_runtimes
        .insert(terminal_a.clone(), runtime);
    server.clients.get_mut(&7).unwrap().shell_location =
        Some(crate::server::clients::ClientShellLocation {
            focused_workspace_id: Some(workspace_id.clone()),
            active_tab_ids: [(workspace_id.clone(), first_tab)].into_iter().collect(),
        });
    let id = demo_open(&mut server, 7);
    let old = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    assert_eq!(old.cwd.as_deref(), Some("/tmp/host-a"));
    let pane_a = old.first_pane_id.clone().unwrap();
    server
        .clients
        .get_mut(&7)
        .unwrap()
        .terminal_host
        .as_mut()
        .unwrap()
        .cwd_probe_in_flight = Some(10);
    server.update_terminal_host(7, &id, true, 29, 20);
    let resized = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    assert_eq!(resized.first_pane_id.as_deref(), Some(pane_a.as_str()));
    server.handle_terminal_host_cwd_observed(crate::server::terminal_host::CwdObservation {
        client_id: 7,
        instance_id: id.clone(),
        pane_id: pane_a.clone(),
        pid: 123,
        context_revision: old.revision,
        probe_id: 10,
        cwd: Some("/tmp/stale-same-pane".into()),
    });
    assert_eq!(
        server.clients[&7].terminal_host.as_ref().unwrap().context,
        resized
    );
    server
        .clients
        .get_mut(&7)
        .unwrap()
        .terminal_host
        .as_mut()
        .unwrap()
        .cwd_probe_in_flight = Some(11);
    server.handle_terminal_host_cwd_observed(crate::server::terminal_host::CwdObservation {
        client_id: 7,
        instance_id: id.clone(),
        pane_id: pane_a.clone(),
        pid: 123,
        context_revision: old.revision,
        probe_id: 10,
        cwd: Some("/tmp/duplicate".into()),
    });
    assert_eq!(
        server.clients[&7]
            .terminal_host
            .as_ref()
            .unwrap()
            .cwd_probe_in_flight,
        Some(11)
    );
    server.handle_terminal_host_cwd_observed(crate::server::terminal_host::CwdObservation {
        client_id: 7,
        instance_id: id.clone(),
        pane_id: pane_a.clone(),
        pid: 123,
        context_revision: resized.revision,
        probe_id: 11,
        cwd: Some("/tmp/fresh".into()),
    });
    assert_eq!(
        server.clients[&7]
            .terminal_host
            .as_ref()
            .unwrap()
            .context
            .cwd
            .as_deref(),
        Some("/tmp/fresh")
    );
    server
        .clients
        .get_mut(&7)
        .unwrap()
        .shell_location
        .as_mut()
        .unwrap()
        .active_tab_ids
        .insert(workspace_id, second_tab);
    server.update_terminal_host(7, &id, true, 29, 20);
    let next = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .context
        .clone();
    assert_ne!(old.first_pane_id, next.first_pane_id);
    assert_eq!(next.cwd.as_deref(), Some("/tmp/host-b"));
    assert!(next.revision > old.revision);
    server
        .clients
        .get_mut(&7)
        .unwrap()
        .terminal_host
        .as_mut()
        .unwrap()
        .cwd_probe_in_flight = Some(12);
    server.handle_terminal_host_cwd_observed(crate::server::terminal_host::CwdObservation {
        client_id: 7,
        instance_id: id.clone(),
        pane_id: pane_a,
        pid: 123,
        context_revision: next.revision,
        probe_id: 12,
        cwd: Some("/tmp/stale".into()),
    });
    assert_eq!(
        server.clients[&7].terminal_host.as_ref().unwrap().context,
        next
    );
    assert!(server.close_terminal_host(7, &id));
    server
        .app
        .terminal_runtimes
        .get(&terminal_a)
        .unwrap()
        .test_set_child_pid(0);
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn terminal_host_direct_observe_control_and_close_share_the_runtime() {
    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    install_demo(&mut server);
    let _owner = add_owner(&mut server, 7);
    let id = demo_open(&mut server, 7);
    let terminal_id = server.clients[&7]
        .terminal_host
        .as_ref()
        .unwrap()
        .terminal_id
        .clone();
    let pane_id = server.clients[&7].terminal_host.as_ref().unwrap().pane_id;
    let controller = add_direct_client(&mut server, 9);
    assert!(server.control_terminal_client(9, id.clone(), false));
    assert_eq!(
        server
            .app
            .terminal_runtimes
            .get(&terminal_id)
            .unwrap()
            .current_size(),
        (30, 100)
    );

    // Owner geometry changes cannot override an attached controller's resize lease.
    server.update_terminal_host(7, &id, true, 20, 16);
    assert_eq!(
        server
            .app
            .terminal_runtimes
            .get(&terminal_id)
            .unwrap()
            .current_size(),
        (30, 100)
    );

    // The public direct-control input reaches the actual example subprocess.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let runtime = server.app.terminal_runtimes.get(&terminal_id).unwrap();
        let (buffer, cursor) = crate::server::render_stream::render_terminal_virtual(
            runtime,
            Rect::new(0, 0, 100, 30),
        );
        if frame_text(&FrameData::from_ratatui_buffer(&buffer, cursor)).contains("Press q") {
            break;
        }
        assert!(Instant::now() < deadline, "demo did not become ready");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    server.handle_server_event(ServerEvent::ClientInput {
        client_id: 9,
        data: b"z".to_vec(),
    });
    loop {
        let runtime = server.app.terminal_runtimes.get(&terminal_id).unwrap();
        let (buffer, cursor) = crate::server::render_stream::render_terminal_virtual(
            runtime,
            Rect::new(0, 0, 100, 30),
        );
        if frame_text(&FrameData::from_ratatui_buffer(&buffer, cursor)).contains("Last input: z") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "direct control input did not reach demo"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    server.remove_client(9);
    assert_eq!(
        server
            .app
            .terminal_runtimes
            .get(&terminal_id)
            .unwrap()
            .current_size(),
        (16, 20)
    );

    let observer = add_direct_client(&mut server, 10);
    assert!(server.observe_terminal_client(10, id.clone()));
    server.update_terminal_host(7, &id, false, 20, 16);
    server.sync_immediate_pty_sources();
    let mut sources = [pane_id].into_iter().collect::<HashSet<_>>();
    server.stream_terminal_host_sources(&mut sources);
    assert!(
        sources.contains(&pane_id),
        "hidden host output must reach direct observer"
    );
    server
        .app
        .terminal_runtimes
        .get(&terminal_id)
        .unwrap()
        .test_process_pty_bytes(b"\rOBSERVER-MARKER");
    server.render_and_stream();
    let frames = observer
        .test_drain()
        .into_iter()
        .map(read_server_message)
        .collect::<Vec<_>>();
    assert!(frames.iter().any(|message| matches!(message, ServerMessage::Terminal(frame) if String::from_utf8_lossy(&frame.bytes).contains("OBSERVER-MARKER"))));

    assert!(server.close_terminal_host(7, &id));
    assert!(!server.clients.contains_key(&10));
    assert!(server.runtime_for_terminal_id_string(&id).is_none());
    server.app.state.assert_invariants_for_test();
    drop(controller);
}
