use super::*;
use crate::api::schema::{
    ErrorResponse, PaneMoveDestination, PaneMoveParams, PaneMoveResult, ResponseResult,
    SuccessResponse,
};

fn pane_move_server() -> HeadlessServer {
    let mut server = test_headless_server();
    let mut first = crate::workspace::Workspace::test_new("first");
    first.test_add_tab(Some("remaining"));
    first.switch_tab(0);
    server.app.state.workspaces = vec![first, crate::workspace::Workspace::test_new("second")];
    server.app.state.ensure_test_terminals();
    server.app.state.active = Some(0);
    server.app.state.selected = 0;
    server.app.state.mode = crate::app::Mode::Terminal;
    server
}

fn public_move(
    server: &mut HeadlessServer,
    params: PaneMoveParams,
) -> Result<PaneMoveResult, ErrorResponse> {
    let (respond_to, response_rx) = std::sync::mpsc::channel();
    server.handle_api_request_with_shutdown_check(crate::api::ApiRequestMessage {
        request: crate::api::schema::Request {
            id: "move-pane".into(),
            method: crate::api::schema::Method::PaneMove(params),
        },
        respond_to,
        response_write_complete: None,
    });
    let response = response_rx.recv().expect("pane move response");
    match serde_json::from_str::<SuccessResponse>(&response) {
        Ok(SuccessResponse {
            result: ResponseResult::PaneMove { move_result },
            ..
        }) => Ok(move_result),
        Ok(other) => panic!("expected pane move response, got {other:?}"),
        Err(_) => Err(serde_json::from_str(&response).expect("error response")),
    }
}

#[tokio::test]
async fn public_pane_move_focus_follows_the_moved_pane() {
    let mut server = pane_move_server();
    let source = server.app.state.workspaces[0].tabs[0].root_pane;
    let terminal_id = server.app.state.workspaces[0].tabs[0]
        .terminal_id(source)
        .unwrap()
        .clone();
    let (runtime, mut input_rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
    server.app.terminal_runtimes.insert(terminal_id, runtime);
    let source_id = server.app.public_pane_id(0, source).unwrap();
    let destination_id = server.app.public_workspace_id(1);
    let (control_rx, render_rx) = connect_test_shell(&mut server, 9, 80, 23);
    let initial = client_shell_snapshot(&control_rx);

    let moved = public_move(
        &mut server,
        PaneMoveParams {
            pane_id: source_id,
            destination: PaneMoveDestination::NewTab {
                workspace_id: Some(destination_id.clone()),
                label: None,
            },
            focus: true,
        },
    )
    .unwrap();
    assert!(moved.changed);
    assert_eq!(server.app.state.active, Some(1));
    assert!(moved.closed_tab_id.is_some());
    let location = server.clients[&9].shell_location.as_ref().unwrap();
    assert_eq!(
        location.focused_workspace_id.as_deref(),
        Some(destination_id.as_str()),
        "successful public pane move with focus must move the attached client"
    );
    assert_eq!(location.focused_tab_id(), Some(moved.pane.tab_id.as_str()));

    server.render_and_stream();
    let snapshot = client_shell_snapshot(&control_rx);
    assert!(snapshot.revision > initial.revision);
    assert_eq!(
        snapshot.focused_workspace_id.as_deref(),
        Some(destination_id.as_str())
    );
    assert_eq!(
        snapshot.focused_tab_id.as_deref(),
        Some(moved.pane.tab_id.as_str())
    );
    assert_eq!(
        snapshot.focused_pane_id.as_deref(),
        Some(moved.pane.pane_id.as_str())
    );
    let surface = recv_pane_surface(&render_rx, "moved pane surface");
    assert_eq!(surface.projection_revision, snapshot.revision);

    server.handle_server_event(ServerEvent::ClientShellPaneInput {
        client_id: 9,
        pane_id: moved.pane.pane_id,
        events: vec![crate::protocol::ClientPaneInputEvent::TextCommit(
            "x".into(),
        )],
    });
    assert_eq!(
        input_rx.try_recv().expect("input reaches moved terminal"),
        Bytes::from_static(b"x")
    );
    assert_eq!(server.app.state.active, Some(1));
    assert_eq!(server.shell_tab_id_for_client(9), Some(moved.pane.tab_id));
    for workspace in &server.app.state.workspaces {
        workspace.assert_invariants_for_test();
    }
    shutdown_test_runtimes(&mut server);
}

#[tokio::test]
async fn public_pane_move_focus_handles_source_removal_and_unchanged_server_target() {
    // Both moves leave the server's numeric workspace/tab coordinates unchanged.
    // One creates a workspace; the other moves into an already-focused split tab.
    for new_workspace in [true, false] {
        let mut server = pane_move_server();
        let source = server.app.state.workspaces[0].tabs[0].root_pane;
        let source_id = server.app.public_pane_id(0, source).unwrap();
        let first_tab = server.app.public_tab_id(0, 0).unwrap();
        let second_tab = server.app.public_tab_id(1, 0).unwrap();
        let destination = if new_workspace {
            server.app.state.workspaces.remove(1);
            server.app.state.workspaces[0].tabs.remove(1);
            PaneMoveDestination::NewWorkspace {
                label: None,
                tab_label: None,
            }
        } else {
            server.app.state.switch_workspace_tab(1, 0);
            PaneMoveDestination::Tab {
                tab_id: second_tab,
                target_pane_id: None,
                split: crate::api::schema::SplitDirection::Right,
                ratio: None,
            }
        };
        let target_before = server.default_shell_target();
        let (_first_control, _first_render) = connect_test_shell(&mut server, 9, 80, 23);
        let (_second_control, _second_render) = connect_test_shell(&mut server, 10, 80, 23);
        assert!(server.focus_shell_client_on_tab(9, &first_tab));
        assert!(server.focus_shell_client_on_tab(10, &first_tab));
        let moved = public_move(
            &mut server,
            PaneMoveParams {
                pane_id: source_id,
                destination,
                focus: true,
            },
        )
        .unwrap();
        assert!(moved.changed);
        assert_eq!(server.default_shell_target(), target_before);
        assert_eq!(moved.closed_workspace_id.is_some(), new_workspace);
        for client_id in [9, 10] {
            assert_eq!(
                server.shell_tab_id_for_client(client_id).as_deref(),
                Some(moved.pane.tab_id.as_str())
            );
            let target = server.shell_focus_target(client_id).unwrap();
            assert_eq!(target.pane_id, source);
            if new_workspace {
                let location = server.clients[&client_id].shell_location.as_ref().unwrap();
                assert_eq!(location.active_tab_ids.len(), 1);
            }
        }
        shutdown_test_runtimes(&mut server);
    }
}

#[tokio::test]
async fn public_pane_move_without_effective_focus_preserves_client_views() {
    for case in ["no-focus", "same-tab", "zoomed", "invalid"] {
        let mut server = pane_move_server();
        let source = server.app.state.workspaces[0].tabs[0].root_pane;
        let source_id = server.app.public_pane_id(0, source).unwrap();
        let remaining_tab = server.app.public_tab_id(0, 1).unwrap();
        let destination_tab = server.app.public_tab_id(1, 0).unwrap();
        let (_control, _render) = connect_test_shell(&mut server, 9, 80, 23);
        let (_source_control, _source_render) = connect_test_shell(&mut server, 10, 80, 23);
        // Keep a valid view distinct from the server default in every case.
        assert!(server.focus_shell_client_on_tab(9, &remaining_tab));
        let location_before = server.clients[&9].shell_location.clone();
        let revision_before = server.clients[&9].shell_projection_revision;
        if case == "zoomed" {
            server.app.state.workspaces[0].tabs[0].zoomed = true;
        }
        let tab_id = match case {
            "same-tab" => server.app.public_tab_id(0, 0).unwrap(),
            "invalid" => "missing-tab".into(),
            _ => destination_tab,
        };
        let result = public_move(
            &mut server,
            PaneMoveParams {
                pane_id: source_id,
                destination: PaneMoveDestination::Tab {
                    tab_id,
                    target_pane_id: None,
                    split: crate::api::schema::SplitDirection::Right,
                    ratio: None,
                },
                focus: case != "no-focus",
            },
        );
        if case == "invalid" {
            assert_eq!(result.unwrap_err().error.code, "tab_not_found");
        } else {
            assert_eq!(result.unwrap().changed, case == "no-focus");
        }
        assert_eq!(server.clients[&9].shell_location, location_before, "{case}");
        assert_eq!(
            server.clients[&9].shell_projection_revision, revision_before,
            "{case}"
        );
        assert_eq!(server.app.state.active, Some(0));
        if case == "no-focus" {
            // A later change to the server default must not move this client.
            server.app.state.switch_workspace_tab(1, 0);
            assert_eq!(
                server.shell_tab_id_for_client(10).as_deref(),
                Some(remaining_tab.as_str()),
                "the removed source tab must be reconciled to the remaining source tab"
            );
        }
        shutdown_test_runtimes(&mut server);
    }
}

fn relocation(
    server: &mut HeadlessServer,
    client: Option<u64>,
    method: api::schema::Method,
) -> Result<ResponseResult, ErrorResponse> {
    let (respond_to, rx) = std::sync::mpsc::channel();
    let message = api::ApiRequestMessage {
        request: api::schema::Request {
            id: "relocate".into(),
            method,
        },
        respond_to,
        response_write_complete: None,
    };
    if let Some(client) = client {
        server.handle_client_shell_api_request(client, message);
    } else {
        server.handle_api_request_with_shutdown_check(message);
    }
    let reply = rx.recv().unwrap();
    match serde_json::from_str::<SuccessResponse>(&reply) {
        Ok(response) => Ok(response.result),
        Err(_) => Err(serde_json::from_str(&reply).unwrap()),
    }
}

#[tokio::test]
async fn relocation_appends_intact_tab_and_preserves_runtime_bindings() {
    use api::schema::{Method, TabMoveV1Params};

    let mut server = test_headless_server();
    server.app.state = crate::app::AppState::test_with_adversarial_identity_state();
    let state = &mut server.app.state;
    state
        .workspaces
        .push(crate::workspace::Workspace::test_adversarial_identity_state());
    state.ensure_test_terminals();
    let index = state.workspaces[0].tabs.len() - 1;
    let appended = state.workspaces[1].tabs.len();
    let tab = &mut state.workspaces[0].tabs[index];
    tab.custom_name = Some("review".into());
    tab.zoomed = true;
    assert!(tab.layout.set_ratio_at(&[], 0.37));
    let root = tab.root_pane;
    let focus = tab.layout.focused();
    let panes = tab.layout.pane_ids();
    let aliases: Vec<_> = panes
        .iter()
        .map(|&p| {
            (
                server.app.public_pane_id(0, p).unwrap(),
                server.app.state.workspaces[0]
                    .terminal_id(p)
                    .unwrap()
                    .clone(),
            )
        })
        .collect();
    let destination = server.app.public_workspace_id(1);
    let method = Method::TabMoveV1(TabMoveV1Params {
        tab_id: server.app.public_tab_id(0, index).unwrap(),
        workspace_id: destination.clone(),
    });
    let ResponseResult::Relocated {
        changed: true,
        workspace_id,
        tab_id,
        pane_id,
        pane_ids,
    } = relocation(&mut server, None, method.clone()).unwrap()
    else {
        panic!("expected tab relocation");
    };
    assert_eq!(workspace_id, destination);
    assert_eq!(server.app.parse_tab_id(&tab_id), Some((1, appended)));
    assert_eq!(server.app.parse_pane_id(&pane_id), Some((1, focus)));
    let target = &server.app.state.workspaces[1];
    assert_eq!(target.active_tab, appended);
    let moved = &target.tabs[appended];
    assert_eq!(moved.custom_name.as_deref(), Some("review"));
    assert!(moved.zoomed);
    assert_eq!(moved.root_pane, root);
    assert_eq!(moved.layout.pane_ids(), panes);
    assert_eq!(moved.layout.focused(), focus);
    let crate::layout::Node::Split { ratio, .. } = moved.layout.root() else {
        panic!("lost split");
    };
    assert_eq!(*ratio, 0.37);
    assert_eq!(pane_ids.len(), panes.len());
    for (pane, (old, terminal)) in panes.into_iter().zip(aliases) {
        assert_eq!(pane_ids[&old], server.app.public_pane_id(1, pane).unwrap());
        assert_eq!(server.app.parse_pane_id(&old), Some((1, pane)));
        assert_eq!(moved.terminal_id(pane), Some(&terminal));
    }
    assert_eq!(
        relocation(&mut server, None, method)
            .unwrap_err()
            .error
            .code,
        "tab_not_found"
    );
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn relocation_moves_only_selected_pane_and_routes_input_once() {
    use api::schema::{Method, PaneRelocateParams};

    let mut server = pane_move_server();
    let ws = &mut server.app.state.workspaces[0];
    ws.tabs[0].custom_name = Some("build".into());
    let root = ws.tabs[0].root_pane;
    let pane = ws.test_split(ratatui::layout::Direction::Horizontal);
    let terminal = ws.terminal_id(pane).unwrap().clone();
    server.app.state.ensure_test_terminals();
    let cwd = std::env::temp_dir();
    let state = server.app.state.terminals.get_mut(&terminal).unwrap();
    state.cwd = cwd.clone();
    state.set_manual_label("worker".into());
    let (runtime, mut input) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
    server
        .app
        .terminal_runtimes
        .insert(terminal.clone(), runtime);
    let (control, _render) = connect_test_shell(&mut server, 9, 80, 23);
    let _ = client_shell_snapshot(&control);
    let method = Method::PaneRelocate(PaneRelocateParams {
        pane_id: server.app.public_pane_id(0, pane).unwrap(),
        workspace_id: "new".into(),
    });
    let ResponseResult::Relocated {
        changed: true,
        pane_id,
        tab_id,
        ..
    } = relocation(&mut server, Some(9), method.clone()).unwrap()
    else {
        panic!("expected pane relocation");
    };
    assert_eq!(server.shell_tab_id_for_client(9), Some(tab_id));
    assert_eq!(server.app.state.workspaces.len(), 3);
    let source = &server.app.state.workspaces[0].tabs[0];
    assert_eq!(source.layout.pane_ids(), vec![root]);
    let target = &server.app.state.workspaces[2].tabs[0];
    assert_eq!(target.layout.pane_ids(), vec![pane]);
    assert_eq!(target.custom_name, source.custom_name);
    assert_eq!(target.terminal_id(pane), Some(&terminal));
    let state = &server.app.state.terminals[&terminal];
    assert_eq!(state.cwd, cwd);
    assert_eq!(state.manual_label.as_deref(), Some("worker"));
    assert_eq!(
        relocation(&mut server, None, method)
            .unwrap_err()
            .error
            .code,
        "pane_not_found"
    );
    assert_eq!(server.app.state.workspaces.len(), 3);
    server.render_and_stream();
    let snapshot = client_shell_snapshot(&control);
    assert_eq!(snapshot.focused_pane_id.as_ref(), Some(&pane_id));
    assert!(input.try_recv().is_err());
    server.handle_server_event(ServerEvent::ClientShellPaneInput {
        client_id: 9,
        pane_id,
        events: vec![crate::protocol::ClientPaneInputEvent::TextCommit(
            "x".into(),
        )],
    });
    assert_eq!(input.try_recv().unwrap(), Bytes::from_static(b"x"));
    assert!(input.try_recv().is_err());
    server.app.state.assert_invariants_for_test();
    shutdown_test_runtimes(&mut server);
}

#[tokio::test]
async fn relocation_rejects_missing_target_and_cancels_same_workspace_before_removal() {
    use api::schema::{Method, TabMoveV1Params};

    let mut server = pane_move_server();
    let tab_id = server.app.public_tab_id(1, 0).unwrap();
    let request = |workspace_id| {
        Method::TabMoveV1(TabMoveV1Params {
            tab_id: tab_id.clone(),
            workspace_id,
        })
    };
    let same = request(server.app.public_workspace_id(1));
    assert!(matches!(
        relocation(&mut server, None, same),
        Ok(ResponseResult::Relocated { changed: false, .. })
    ));
    let missing = relocation(&mut server, None, request("gone".into())).unwrap_err();
    assert_eq!(missing.error.code, "workspace_not_found");
    assert_eq!(server.app.state.active, Some(0));
    assert_eq!(server.app.parse_tab_id(&tab_id), Some((1, 0)));
    let to = request(server.app.public_workspace_id(0));
    let ResponseResult::Relocated { tab_id, .. } = relocation(&mut server, None, to).unwrap()
    else {
        panic!("expected relocation");
    };
    assert_eq!(server.app.state.workspaces.len(), 1);
    assert_eq!(server.app.parse_tab_id(&tab_id), Some((0, 2)));
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn relocation_projects_public_focus_after_source_index_disappears() {
    use api::schema::{Method, PaneRelocateParams, TabMoveV1Params};

    let mut server = pane_move_server();
    let source = crate::workspace::Workspace::test_new("source");
    let pane = source.tabs[0].root_pane;
    server.app.state.workspaces.insert(0, source);
    server.app.state.ensure_test_terminals();
    let destination = server.app.public_workspace_id(1);
    let (_control, _render) = connect_test_shell(&mut server, 9, 80, 23);
    let method = Method::PaneRelocate(PaneRelocateParams {
        pane_id: server.app.public_pane_id(0, pane).unwrap(),
        workspace_id: destination.clone(),
    });
    let ResponseResult::Relocated { tab_id, .. } = relocation(&mut server, None, method).unwrap()
    else {
        panic!("expected pane relocation");
    };
    assert_eq!(server.app.public_workspace_id(0), destination);
    assert_eq!(server.app.parse_tab_id(&tab_id), Some((0, 2)));
    assert_eq!(server.shell_tab_id_for_client(9).as_ref(), Some(&tab_id));
    server.app.state.assert_invariants_for_test();

    let method = Method::TabMoveV1(TabMoveV1Params {
        tab_id,
        workspace_id: "new".into(),
    });
    let ResponseResult::Relocated { tab_id, .. } = relocation(&mut server, None, method).unwrap()
    else {
        panic!("expected new workspace");
    };
    assert_eq!(server.app.parse_tab_id(&tab_id), Some((2, 0)));
    assert_eq!(server.shell_tab_id_for_client(9), Some(tab_id));
    assert_eq!(server.shell_focus_target(9).unwrap().pane_id, pane);
    server.app.state.assert_invariants_for_test();
}

#[tokio::test]
async fn tab_move_migrates_independent_tab_note_after_success() {
    use api::schema::{Method, TabMoveV1Params};

    for client in [None, Some(9_u64)] {
        let mut server = single_tab_move_server();
        if client.is_some() {
            let (_control, _render) = connect_test_shell(&mut server, 9, 80, 23);
        }
        let source_tab_id = server.app.public_tab_id(0, 0).unwrap();
        let source_key = seed_tab_note(&server, &source_tab_id, "follow tab");
        let ResponseResult::Relocated {
            changed: true,
            workspace_id,
            tab_id,
            ..
        } = relocation(
            &mut server,
            client,
            Method::TabMoveV1(TabMoveV1Params {
                tab_id: source_tab_id,
                workspace_id: "new".into(),
            }),
        )
        .unwrap()
        else {
            panic!("expected tab relocation");
        };
        wait_notes_migrations(&mut server);
        let (workspace_index, _) = server.app.parse_tab_id(&tab_id).unwrap();
        assert_eq!(
            server.app.state.workspaces[workspace_index].id,
            workspace_id
        );
        let target_key = note_tab_key(&server, &tab_id);
        assert!(!stored_notes(&server).contains_key(&source_key));
        assert_note(&server, &target_key, &tab_id, "follow tab");
        shutdown_test_runtimes(&mut server);
    }
}

fn single_tab_move_server() -> HeadlessServer {
    let mut server = test_headless_server();
    server.app.state.workspaces = vec![crate::workspace::Workspace::test_new("first")];
    server.app.state.ensure_test_terminals();
    server.app.state.active = Some(0);
    server.app.state.selected = 0;
    server.app.state.mode = crate::app::Mode::Terminal;
    server
}

fn note_tab_key(server: &HeadlessServer, tab_id: &str) -> String {
    let (workspace_index, tab_index) = server.app.parse_tab_id(tab_id).unwrap();
    let workspace = &server.app.state.workspaces[workspace_index];
    format!(
        "{}:{}",
        workspace.state_identity.key,
        workspace.public_tab_number(tab_index).unwrap()
    )
}

fn seed_tab_note(server: &HeadlessServer, tab_id: &str, text: &str) -> String {
    let key = note_tab_key(server, tab_id);
    let root = &server.notes_root;
    std::fs::create_dir_all(root).unwrap();
    let mut notes = serde_json::Map::new();
    notes.insert(
        key.clone(),
        serde_json::json!({
            "scope": { "Tab": tab_id },
            "key": key.clone(),
            "version": 3,
            "text": text,
        }),
    );
    let db = serde_json::json!({
        "notes": notes,
        "trash": [],
        "next_id": 0,
    });
    std::fs::write(root.join("notes.json"), serde_json::to_vec(&db).unwrap()).unwrap();
    key
}

fn wait_notes_migrations(server: &mut HeadlessServer) {
    server.wait_notes_idle_for_test();
}

fn stored_notes(server: &HeadlessServer) -> serde_json::Map<String, serde_json::Value> {
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(server.notes_root.join("notes.json")).unwrap())
            .unwrap();
    stored["notes"].as_object().unwrap().clone()
}

fn assert_note(server: &HeadlessServer, key: &str, tab_id: &str, text: &str) {
    assert_stored_note(server, key, tab_id, text, 3);
}

fn assert_stored_note(server: &HeadlessServer, key: &str, tab_id: &str, text: &str, version: u64) {
    let notes = stored_notes(server);
    let note = notes
        .get(key)
        .unwrap_or_else(|| panic!("missing note {key}"));
    assert_eq!(note["key"].as_str(), Some(key));
    assert_eq!(note["version"].as_u64(), Some(version));
    assert_eq!(note["text"].as_str(), Some(text));
    assert_eq!(note["scope"]["Tab"].as_str(), Some(tab_id));
}

#[tokio::test]
async fn tab_move_migrates_note_between_same_name_workspaces() {
    use api::schema::{Method, TabMoveV1Params};

    let mut server = pane_move_server();
    for workspace in &mut server.app.state.workspaces {
        workspace.custom_name = Some("shared".into());
    }
    let source_tab_id = server.app.public_tab_id(0, 0).unwrap();
    let source_key = seed_tab_note(&server, &source_tab_id, "same name 正文");
    let destination = server.app.public_workspace_id(1);
    let ResponseResult::Relocated {
        changed: true,
        workspace_id,
        tab_id,
        ..
    } = relocation(
        &mut server,
        None,
        Method::TabMoveV1(TabMoveV1Params {
            tab_id: source_tab_id,
            workspace_id: destination.clone(),
        }),
    )
    .unwrap()
    else {
        panic!("expected tab relocation");
    };
    wait_notes_migrations(&mut server);
    assert_eq!(workspace_id, destination);
    let target_key = note_tab_key(&server, &tab_id);
    assert_ne!(source_key, target_key);
    assert!(!stored_notes(&server).contains_key(&source_key));
    assert_note(&server, &target_key, &tab_id, "same name 正文");
    server.app.state.assert_invariants_for_test();
    shutdown_test_runtimes(&mut server);
}

#[tokio::test]
async fn tab_move_failure_and_same_workspace_leave_note_unmoved() {
    use api::schema::{Method, TabMoveV1Params};

    let mut server = single_tab_move_server();
    let tab_id = server.app.public_tab_id(0, 0).unwrap();
    let source_key = seed_tab_note(&server, &tab_id, "stay put");
    let workspace_id = server.app.public_workspace_id(0);
    let same = relocation(
        &mut server,
        None,
        Method::TabMoveV1(TabMoveV1Params {
            tab_id: tab_id.clone(),
            workspace_id,
        }),
    )
    .unwrap();
    assert!(matches!(
        same,
        ResponseResult::Relocated { changed: false, .. }
    ));
    wait_notes_migrations(&mut server);
    let failed = relocation(
        &mut server,
        None,
        Method::TabMoveV1(TabMoveV1Params {
            tab_id: tab_id.clone(),
            workspace_id: "missing".into(),
        }),
    )
    .unwrap_err();
    assert_eq!(failed.error.code, "workspace_not_found");
    wait_notes_migrations(&mut server);
    let notes = stored_notes(&server);
    assert_eq!(notes.len(), 1);
    assert_note(&server, &source_key, &tab_id, "stay put");
    server.app.state.assert_invariants_for_test();
    shutdown_test_runtimes(&mut server);
}

#[tokio::test]
async fn rapid_cross_workspace_tab_moves_preserve_note_text() {
    use api::schema::{Method, TabMoveV1Params};

    let mut server = single_tab_move_server();
    let tab_id = server.app.public_tab_id(0, 0).unwrap();
    let source_key = seed_tab_note(&server, &tab_id, "rapid 中文 body");
    let move_to_new = |server: &mut HeadlessServer, tab_id: String| {
        relocation(
            server,
            None,
            Method::TabMoveV1(TabMoveV1Params {
                tab_id,
                workspace_id: "new".into(),
            }),
        )
    };
    let ResponseResult::Relocated {
        changed: true,
        workspace_id: first_workspace,
        tab_id: first_tab_id,
        ..
    } = move_to_new(&mut server, tab_id).unwrap()
    else {
        panic!("expected first tab relocation");
    };
    let intermediate_key = note_tab_key(&server, &first_tab_id);
    let ResponseResult::Relocated {
        changed: true,
        workspace_id: second_workspace,
        tab_id,
        ..
    } = move_to_new(&mut server, first_tab_id).unwrap()
    else {
        panic!("expected second tab relocation");
    };
    assert_ne!(first_workspace, second_workspace);
    wait_notes_migrations(&mut server);
    let final_key = note_tab_key(&server, &tab_id);
    assert_ne!(source_key, intermediate_key);
    assert_ne!(intermediate_key, final_key);
    let notes = stored_notes(&server);
    assert!(!notes.contains_key(&source_key));
    assert!(!notes.contains_key(&intermediate_key));
    assert_note(&server, &final_key, &tab_id, "rapid 中文 body");
    server.app.state.assert_invariants_for_test();
    shutdown_test_runtimes(&mut server);
}

fn send_notes_command(
    server: &mut HeadlessServer,
    client_id: u64,
    id: u64,
    command: crate::protocol::files::notes::Command,
) {
    let request = crate::protocol::files::Request {
        boot: server.client_shell_boot_id.clone(),
        id,
        action: crate::protocol::files::Action::Notes(command),
    };
    server.file_request(client_id, serde_json::to_string(&request).unwrap());
}

fn notes_reply(
    control: &std::sync::mpsc::Receiver<Vec<u8>>,
    id: u64,
) -> Result<crate::protocol::files::notes::Reply, String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "notes reply {id} timed out before delivery"
        );
        let bytes = control
            .recv_timeout(remaining)
            .unwrap_or_else(|_| panic!("notes reply {id} not received"));
        let ServerMessage::EndpointControl { kind, data } = read_server_message(bytes) else {
            continue;
        };
        if kind != crate::protocol::files::RESPONSE {
            continue;
        }
        let reply: crate::protocol::files::Reply =
            serde_json::from_str(&data).expect("decode file reply");
        if reply.id != id {
            continue;
        }
        return reply.result.map(|payload| match payload {
            crate::protocol::files::Payload::Notes(reply) => reply,
            other => panic!("expected notes payload, got {other:?}"),
        });
    }
}

#[tokio::test]
async fn queued_write_tab_move_and_read_follow_fifo_without_intermediate_wait() {
    use crate::protocol::files::notes::{Command, Note, Reply, Scope};
    use api::schema::{Method, TabMoveV1Params};

    let mut server = single_tab_move_server();
    let (control, _render) = connect_test_shell(&mut server, 9, 80, 23);
    let source_tab_id = server.app.public_tab_id(0, 0).unwrap();
    let source_key = note_tab_key(&server, &source_tab_id);
    let body = "queued 中文 body";
    send_notes_command(
        &mut server,
        9,
        1,
        Command::Write(Note {
            scope: Scope::Tab(source_tab_id.clone()),
            key: source_key.clone(),
            version: 0,
            text: body.into(),
        }),
    );
    let ResponseResult::Relocated {
        changed: true,
        tab_id,
        ..
    } = relocation(
        &mut server,
        Some(9),
        Method::TabMoveV1(TabMoveV1Params {
            tab_id: source_tab_id,
            workspace_id: "new".into(),
        }),
    )
    .unwrap()
    else {
        panic!("expected tab relocation");
    };
    send_notes_command(&mut server, 9, 2, Command::Read(Scope::Tab(tab_id.clone())));
    server.wait_notes_idle_for_test();

    let Reply::Current(written) = notes_reply(&control, 1).unwrap() else {
        panic!("expected write success");
    };
    assert_eq!(written.key, source_key);
    assert_eq!(written.version, 1);
    assert_eq!(written.text, body);

    let target_key = note_tab_key(&server, &tab_id);
    assert_ne!(source_key, target_key);
    let Reply::Current(read) = notes_reply(&control, 2).unwrap() else {
        panic!("expected read success");
    };
    assert_eq!(read.scope, Scope::Tab(tab_id.clone()));
    assert_eq!(read.key, target_key);
    assert_eq!(read.version, 1);
    assert_eq!(read.text, body);
    let notes = stored_notes(&server);
    assert!(!notes.contains_key(&source_key));
    assert_stored_note(&server, &target_key, &tab_id, body, 1);
    shutdown_test_runtimes(&mut server);
}

#[tokio::test]
async fn concurrent_same_version_note_writes_allow_one_success_and_keep_body() {
    use crate::protocol::files::notes::{Command, Note, Reply, Scope};

    let mut server = single_tab_move_server();
    let tab_id = server.app.public_tab_id(0, 0).unwrap();
    let key = seed_tab_note(&server, &tab_id, "initial 正文");
    let (first_control, _first_render) = connect_test_shell(&mut server, 9, 80, 23);
    let (second_control, _second_render) = connect_test_shell(&mut server, 10, 80, 23);
    let first_text = "first client 正文";
    let second_text = "second client 正文";
    for (client_id, id, text) in [(9, 1, first_text), (10, 1, second_text)] {
        send_notes_command(
            &mut server,
            client_id,
            id,
            Command::Write(Note {
                scope: Scope::Tab(tab_id.clone()),
                key: key.clone(),
                version: 3,
                text: text.into(),
            }),
        );
    }
    server.wait_notes_idle_for_test();

    let first = notes_reply(&first_control, 1).unwrap();
    let second = notes_reply(&second_control, 1).unwrap();
    let saved = match first {
        Reply::Current(saved) => saved,
        other => panic!("expected first accepted write to succeed, got {other:?}"),
    };
    let conflict = match second {
        Reply::Conflict(conflict) => conflict,
        other => panic!("expected second write to conflict, got {other:?}"),
    };
    assert_eq!(saved.scope, Scope::Tab(tab_id.clone()));
    assert_eq!(saved.key, key);
    assert_eq!(saved.version, 4);
    assert_eq!(saved.text, first_text);
    assert_eq!(conflict.scope, Scope::Tab(tab_id.clone()));
    assert_eq!(conflict.key, key);
    assert_eq!(conflict.version, 4);
    assert_eq!(conflict.text, first_text);
    assert_stored_note(&server, &key, &tab_id, first_text, 4);
    let notes = stored_notes(&server);
    assert!(notes
        .values()
        .all(|note| note["text"].as_str() != Some(second_text)));

    send_notes_command(
        &mut server,
        10,
        2,
        Command::Read(Scope::Tab(tab_id.clone())),
    );
    server.wait_notes_idle_for_test();
    let Reply::Current(read) = notes_reply(&second_control, 2).unwrap() else {
        panic!("expected read after conflict");
    };
    assert_eq!(read.key, key);
    assert_eq!(read.version, 4);
    assert_eq!(read.text, first_text);
    shutdown_test_runtimes(&mut server);
}

#[tokio::test]
async fn queued_write_survives_normal_server_drop_and_reads_as_global() {
    use crate::protocol::files::notes::{Command, Note, Reply, Scope};

    let mut first = test_headless_server();
    let notes_root = first.notes_root.clone();
    let (_first_control, _first_render) = connect_test_shell(&mut first, 9, 80, 23);
    let body = "restart 中文 body";
    send_notes_command(
        &mut first,
        9,
        1,
        Command::Write(Note {
            scope: Scope::Global,
            key: "global".into(),
            version: 0,
            text: body.into(),
        }),
    );
    drop(first);

    let mut second = test_headless_server();
    second.notes_root = notes_root;
    let (control, _render) = connect_test_shell(&mut second, 9, 80, 23);
    send_notes_command(&mut second, 9, 1, Command::Read(Scope::Global));
    second.wait_notes_idle_for_test();
    let Reply::Current(read) = notes_reply(&control, 1).unwrap() else {
        panic!("expected global read after restart");
    };
    assert_eq!(read.scope, Scope::Global);
    assert_eq!(read.key, "global");
    assert_eq!(read.version, 1);
    assert_eq!(read.text, body);
    shutdown_test_runtimes(&mut second);
}
