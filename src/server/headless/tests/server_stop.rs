use super::*;

fn attach_shell(
    server: &mut HeadlessServer,
    client_id: u64,
    surface_active: bool,
) -> (
    std::sync::mpsc::Receiver<Vec<u8>>,
    std::sync::mpsc::Receiver<Vec<u8>>,
) {
    server.app.state.workspaces = vec![crate::workspace::Workspace::test_new("stop")];
    server.app.state.ensure_test_terminals();
    server.app.state.active = Some(0);
    let (writer, control_rx, render_rx) = test_client_writer();
    assert!(
        server.handle_server_event(ServerEvent::ClientShellConnected {
            surface_reuse: false,
            surface_delta: false,
            surface_scroll: false,
            client_id,
            surface_cols: 80,
            surface_rows: 23,
            cell_width_px: 0,
            cell_height_px: 0,
            pixel_mouse: false,
            direct_graphics: false,
            pane_graphics: false,
            endpoint_keybindings: false,
            mouse_capture: false,
            surface_active,
            writer,
        })
    );
    let _ = client_shell_snapshot(&control_rx);
    (control_rx, render_rx)
}

fn endpoint_request(
    server: &mut HeadlessServer,
    control_rx: &std::sync::mpsc::Receiver<Vec<u8>>,
    client_id: u64,
    boot_id: &str,
    id: &str,
    method: api::schema::Method,
) -> serde_json::Value {
    assert!(
        !server.handle_server_event(ServerEvent::ClientShellEndpointRequest {
            client_id,
            boot_id: boot_id.into(),
            request: Box::new(api::schema::Request {
                id: id.into(),
                method,
            }),
        })
    );
    let ServerMessage::ClientShellEndpointResponseChunk {
        boot_id: response_boot,
        request_id,
        final_chunk,
        data,
    } = read_server_message(control_rx.recv_timeout(Duration::from_secs(1)).unwrap())
    else {
        panic!("expected endpoint response");
    };
    assert_eq!(response_boot, boot_id);
    assert_eq!(request_id, id);
    assert!(final_chunk);
    serde_json::from_slice(&data).unwrap()
}

fn stop_v1() -> api::schema::Method {
    api::schema::Method::ServerStopV1(api::schema::EmptyParams::default())
}

#[tokio::test]
async fn endpoint_stop_requires_the_active_connection_and_current_boot() {
    let mut server = test_headless_server();
    let other = test_headless_server();
    let client_id = 41;
    let (control_rx, _render_rx) = attach_shell(&mut server, client_id, false);
    let boot = server.client_shell_boot_id.clone();

    assert!(
        !server.handle_server_event(ServerEvent::ClientShellEndpointRequest {
            client_id: 999,
            boot_id: boot.clone(),
            request: Box::new(api::schema::Request {
                id: "disconnected".into(),
                method: stop_v1(),
            }),
        })
    );
    assert!(!server.server_stop.is_requested());

    let response = endpoint_request(
        &mut server,
        &control_rx,
        client_id,
        &boot,
        "legacy",
        api::schema::Method::ServerStop(api::schema::EmptyParams::default()),
    );
    assert_eq!(response["error"]["code"], "unsupported_endpoint_command");
    let response = endpoint_request(
        &mut server,
        &control_rx,
        client_id,
        "old-boot",
        "stale",
        stop_v1(),
    );
    assert_eq!(response["error"]["code"], "stale_boot");
    let response = endpoint_request(
        &mut server,
        &control_rx,
        client_id,
        &boot,
        "inactive",
        stop_v1(),
    );
    assert_eq!(response["error"]["code"], "surface_inactive");

    let client = server.clients.get_mut(&client_id).unwrap();
    client.shell_surface_active = true;
    client.shell_endpoint_command_in_flight = true;
    let response = endpoint_request(
        &mut server,
        &control_rx,
        client_id,
        &boot,
        "busy",
        stop_v1(),
    );
    assert_eq!(response["error"]["code"], "endpoint_busy");
    assert!(!server.server_stop.is_requested());
    assert!(!other.server_stop.is_requested());

    server
        .clients
        .get_mut(&client_id)
        .unwrap()
        .shell_endpoint_command_in_flight = false;
    let response = endpoint_request(
        &mut server,
        &control_rx,
        client_id,
        &boot,
        "confirmed",
        stop_v1(),
    );
    assert_eq!(response["result"]["type"], "ok");
    assert!(server.server_stop.is_requested());
    assert_eq!(
        server.server_stop.take_reason(),
        Some(ShutdownReason::ApiStop {
            caller: Some("client shell connection 41".into()),
        })
    );
    assert!(!other.server_stop.is_requested());
    shutdown_test_runtimes(&mut server);
}

#[cfg(herdr_pty_supervisor)]
#[tokio::test]
async fn endpoint_stop_respects_handoff_reservation() {
    let mut server = test_headless_server();
    let client_id = 42;
    let (control_rx, _render_rx) = attach_shell(&mut server, client_id, true);
    let boot = server.client_shell_boot_id.clone();
    server.server_stop.reserve().unwrap();

    let response = endpoint_request(
        &mut server,
        &control_rx,
        client_id,
        &boot,
        "reserved",
        stop_v1(),
    );
    assert_eq!(response["error"]["code"], "handoff_reserved");
    assert!(!server.server_stop.is_requested());
    assert!(server.clients.contains_key(&client_id));

    server.server_stop.cancel_reservation();
    let response = endpoint_request(
        &mut server,
        &control_rx,
        client_id,
        &boot,
        "after-cancel",
        stop_v1(),
    );
    assert_eq!(response["result"]["type"], "ok");
    assert!(server.server_stop.is_requested());
    shutdown_test_runtimes(&mut server);
}

#[tokio::test]
async fn endpoint_stop_rejects_a_non_shell_client() {
    let mut server = test_headless_server();
    let (writer, _control_rx, _render_rx) = test_client_writer();
    let client_id = 43;
    assert!(!server.handle_server_event(ServerEvent::ClientConnected {
        client_id,
        cols: 80,
        rows: 24,
        cell_width_px: 0,
        cell_height_px: 0,
        pixel_mouse: false,
        writer,
    }));
    let boot = server.client_shell_boot_id.clone();
    assert!(
        server.handle_server_event(ServerEvent::ClientShellEndpointRequest {
            client_id,
            boot_id: boot,
            request: Box::new(api::schema::Request {
                id: "untrusted".into(),
                method: stop_v1(),
            }),
        })
    );
    assert!(!server.clients.contains_key(&client_id));
    assert!(!server.server_stop.is_requested());
    shutdown_test_runtimes(&mut server);
}
