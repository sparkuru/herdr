use super::*;

fn shell_client(pane_graphics: bool, surface_active: bool, writer: bool) -> ClientConnection {
    let writer = writer.then(|| test_client_writer().0);
    let mut client = ClientConnection::new(
        (80, 24),
        crate::kitty_graphics::HostCellSize {
            width_px: 8,
            height_px: 16,
        },
        0,
        crate::protocol::RenderEncoding::SemanticFrame,
        writer,
    );
    client.pane_graphics = pane_graphics;
    client.shell_surface_active = surface_active;
    client
}

#[tokio::test]
async fn pane_graphics_queries_intersect_active_shell_writers() {
    let mut server = test_headless_server();
    assert!(
        !server.pane_graphics_queries_enabled(),
        "no viewer means no support"
    );

    server.clients.insert(1, shell_client(true, true, true));
    assert!(server.pane_graphics_queries_enabled());

    server.clients.insert(2, shell_client(false, true, true));
    assert!(!server.pane_graphics_queries_enabled());

    // An inactive viewer is not part of the answer until it owns a surface.
    assert!(server.set_client_shell_surface_active(2, false).is_some());
    assert!(server.pane_graphics_queries_enabled());

    // A shell without a writer, and a non-shell terminal, are not viewers.
    server.clients.clear();
    server.clients.insert(3, shell_client(true, true, false));
    server.clients.insert(4, shell_client(true, true, true));
    server.clients.get_mut(&4).unwrap().mode =
        crate::server::clients::ClientConnectionMode::TerminalAttach {
            terminal_id: "terminal".into(),
        };
    assert!(!server.pane_graphics_queries_enabled());

    // The server's own graphics switch always wins, even with a capable viewer.
    server.clients.clear();
    server.clients.insert(5, shell_client(true, true, true));
    server.app.state.kitty_graphics_enabled = false;
    assert!(!server.pane_graphics_queries_enabled());

    shutdown_test_runtimes(&mut server);
}

#[tokio::test]
async fn disconnect_removes_a_viewer_from_the_intersection() {
    let mut server = test_headless_server();
    server.clients.insert(1, shell_client(true, true, true));
    server.clients.insert(2, shell_client(false, true, true));
    assert!(!server.pane_graphics_queries_enabled());

    server.remove_client(2);
    assert!(server.pane_graphics_queries_enabled());

    server.remove_client(1);
    assert!(!server.pane_graphics_queries_enabled());

    shutdown_test_runtimes(&mut server);
}
