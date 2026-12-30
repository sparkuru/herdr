use super::*;

fn key(code: KeyCode) -> RawInputEvent {
    RawInputEvent::Key(crate::input::TerminalKey::new(code, KeyModifiers::empty()))
}

fn click(point: (u16, u16)) -> Vec<RawInputEvent> {
    [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ]
    .into_iter()
    .map(|kind| {
        RawInputEvent::Mouse(MouseEvent {
            kind,
            column: point.0,
            row: point.1,
            modifiers: KeyModifiers::empty(),
        })
    })
    .collect()
}

fn assert_dialog_centered(area: Rect, content: Rect) {
    assert!(!area.is_empty());
    assert!(area.x >= content.x && area.right() <= content.right());
    assert!(area.y >= content.y && area.bottom() <= content.bottom());
    assert!((area.x - content.x).abs_diff(content.right() - area.right()) <= 1);
    assert!((area.y - content.y).abs_diff(content.bottom() - area.bottom()) <= 1);
}

#[test]
fn ports_sidebar_and_form_have_independent_lifetimes() {
    let mut state = super::dock::open_dock();
    state.ports = Default::default();
    state.compose(106, 30).expect("initial frame");
    state.open_ports(&mut ClientShellInput::default());
    assert!(state.ports.open);
    assert!(state.overlay.is_none());
    state.compose(106, 30).expect("sidebar");
    let area = state.hits.ports_sidebar.area;
    assert!(!area.is_empty());
    let added = state.handle_raw_events(click((area.right() - 6, area.y)));
    assert!(added.requests.is_empty() && added.dock_events.is_empty());
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Ports)));
    let frame = state.compose(106, 30).expect("form");
    let dialog = state.hits.ports.area;
    assert_dialog_centered(dialog, state.layout(106, 30).content);
    assert!((68..=76).contains(&dialog.width));
    let cursor = frame.frame.cursor.as_ref().expect("host editor cursor");
    assert!(cursor.x >= dialog.x && cursor.x < dialog.right());
    assert!(cursor.y >= dialog.y && cursor.y < dialog.bottom());
    let screen = frame_rows(&frame.frame).join("\n");
    for label in [
        "Forward a Port",
        "SSH host",
        "Remote port",
        "Local port",
        "Advanced",
        "Cancel",
        "Forward",
    ] {
        assert!(screen.contains(label), "missing {label:?}");
    }

    // A fresh form has no default host. Typing and Tab must fill host,
    // remote, then local; the route checks the fields independently.
    for event in [
        RawInputEvent::Paste("lab-alias".into()),
        key(KeyCode::Tab),
        RawInputEvent::Paste("3000".into()),
    ] {
        let input = state.handle_raw_events(vec![event]);
        assert!(input.requests.is_empty() && input.dock_events.is_empty());
    }
    let frame = state.compose(106, 30).expect("default local port");
    let screen = frame_rows(&frame.frame).join("\n");
    assert!(screen.contains("This computer"));
    assert!(screen.contains("Remote server"));
    assert!(screen.contains("127.0.0.1:3000"));
    assert!(screen.contains("lab-alias:3000"));
    state.handle_raw_events(vec![key(KeyCode::Tab)]);
    let input = state.handle_raw_events(vec![RawInputEvent::Paste("8080".into())]);
    assert!(input.requests.is_empty() && input.dock_events.is_empty());
    let frame = state.compose(106, 30).expect("overridden local port");
    let screen = frame_rows(&frame.frame).join("\n");
    assert!(screen.contains("127.0.0.1:8080"));
    assert!(screen.contains("lab-alias:3000"));
    state.handle_raw_events(vec![key(KeyCode::Esc)]);
    assert!(state.overlay.is_none());
    assert!(state.ports.open && state.ports.focused);
    state.compose(106, 30).expect("sidebar restored");
    state.handle_raw_events(vec![key(KeyCode::Char('n'))]);
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Ports)));
    state.handle_raw_events(vec![key(KeyCode::Esc)]);
    state.open_ports(&mut ClientShellInput::default());
    assert!(!state.ports.open);
}

#[test]
fn populated_default_host_starts_at_remote_port() {
    let mut state = super::dock::open_dock();
    state.ports = Default::default();
    let profile = SavedSshEndpoint::new("Lab", "lab-aio", "default").expect("profile");
    let endpoint = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_status(&endpoint, ClientEndpointStatus::Online);
    state.set_endpoint_snapshot(&endpoint, Box::new(snapshot()));
    assert!(state.activate_endpoint_projection(&endpoint));
    state.set_pane_surface(surface());
    state.open_ports(&mut ClientShellInput::default());
    state.compose(106, 30).expect("sidebar");
    let area = state.hits.ports_sidebar.area;
    state.handle_raw_events(click((area.right() - 6, area.y)));
    state.compose(106, 30).expect("form with host");

    state.handle_raw_events(vec![RawInputEvent::Paste("3000".into())]);
    state.handle_raw_events(vec![key(KeyCode::Tab)]);
    state.handle_raw_events(vec![RawInputEvent::Paste("8080".into())]);
    let frame = state.compose(106, 30).expect("route");
    let screen = frame_rows(&frame.frame).join("\n");
    assert!(screen.contains("127.0.0.1:8080"));
    assert!(screen.contains("lab-aio:3000"));
}

#[test]
fn open_form_shrinks_and_restores_with_its_draft_after_resize() {
    let mut state = super::dock::open_dock();
    state.ports = Default::default();
    state.compose(106, 30).expect("initial frame");
    state.open_ports(&mut ClientShellInput::default());
    state.compose(106, 30).expect("sidebar");
    let area = state.hits.ports_sidebar.area;
    state.handle_raw_events(click((area.right() - 6, area.y)));
    state.compose(106, 30).expect("wide form");
    let wide = state.hits.ports.area;
    assert_dialog_centered(wide, state.layout(106, 30).content);
    state.handle_raw_events(vec![RawInputEvent::Paste("lab-alias".into())]);
    state.handle_raw_events(vec![key(KeyCode::Tab)]);
    state.handle_raw_events(vec![RawInputEvent::Paste("3000".into())]);

    state.set_dock_layout_size(40, 20, &mut ClientShellInput::default());
    state.set_pane_surface(surface());
    state.compose(40, 20).expect("compact form");
    let narrow = state.hits.ports.area;
    assert_dialog_centered(narrow, state.layout(40, 20).content);
    assert!(narrow.width < wide.width);
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Ports)));

    state.set_dock_layout_size(106, 30, &mut ClientShellInput::default());
    state.set_pane_surface(surface());
    let frame = state.compose(106, 30).expect("restored form");
    assert_eq!(state.hits.ports.area.width, wide.width);
    assert_dialog_centered(state.hits.ports.area, state.layout(106, 30).content);
    let screen = frame_rows(&frame.frame).join("\n");
    assert!(screen.contains("lab-alias"));
    assert!(screen.contains("3000"));
    state.handle_raw_events(vec![key(KeyCode::Esc)]);
    assert!(state.overlay.is_none() && state.ports.open);
}

#[test]
fn form_clicks_do_not_reach_the_pane_or_reactivate_the_sidebar() {
    let mut state = super::dock::open_dock();
    state.ports = Default::default();
    state.set_dock_layout_size(160, 40, &mut ClientShellInput::default());
    state.open_ports(&mut ClientShellInput::default());
    let mut pane = surface();
    pane.panes[0].mouse_reporting = true;
    state.set_pane_surface(pane);
    state.compose(160, 40).expect("sidebar");
    let sidebar = state.hits.ports_sidebar.area;
    let add = (sidebar.right() - 6, sidebar.y);
    let pane = state.hits.panes.first().expect("terminal pane");
    assert!(pane.mouse_reporting);
    let pane_point = (pane.inner_rect.x, pane.inner_rect.y);
    state.handle_raw_events(click(add));
    state.compose(160, 40).expect("form");
    let dialog = state.hits.ports.area;

    let inside = state.handle_raw_events(click((dialog.x + 1, dialog.y + 1)));
    assert!(
        inside.requests.is_empty() && inside.dock_events.is_empty() && inside.actions.is_empty()
    );
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Ports)));

    // The dismissing press and release land on the sidebar's add button.
    // They must close this form without opening a replacement underneath it.
    assert!(add.0 < dialog.x || add.0 >= dialog.right() || add.1 < dialog.y);
    let outside = state.handle_raw_events(click(add));
    assert!(
        outside.requests.is_empty() && outside.dock_events.is_empty() && outside.actions.is_empty()
    );
    assert!(state.overlay.is_none() && state.ports.open);
    state.compose(160, 40).expect("sidebar after dismissal");
    state.handle_raw_events(click(add));
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Ports)));

    state.compose(160, 40).expect("reopened form");
    let dialog = state.hits.ports.area;
    assert!(pane_point.0 < dialog.x || pane_point.0 >= dialog.right() || pane_point.1 < dialog.y);
    let dismiss_over_pane = state.handle_raw_events(click(pane_point));
    assert!(dismiss_over_pane.requests.is_empty() && dismiss_over_pane.dock_events.is_empty());
    assert!(dismiss_over_pane.actions.is_empty());
    assert!(state.overlay.is_none() && state.ports.open);
    state.compose(160, 40).expect("terminal after dismissal");
    let terminal_click = state.handle_raw_events(click(pane_point));
    assert!(terminal_click
        .requests
        .iter()
        .any(|request| matches!(request, ClientMessage::ClientShellPaneInput { .. })));
}

#[test]
fn ports_without_workspace_plugin_keeps_closed_layout_and_is_not_in_menu() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    for height in [3, 4, 6, 9, 14, 24, 30] {
        state.compose(106, height).expect("frame");
        let layout = state.layout(106, height);
        assert!(layout.activity.is_empty());
        assert_eq!(layout.content, Rect::new(0, 0, 106, height));
    }
    let launcher = state.hits.global_launcher;
    state.handle_raw_events(click((launcher.x, launcher.y)));
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::GlobalMenu(_))
    ));
    state.compose(106, 30).expect("global menu");
    assert!(super::super::global_menu::global_menu_items(
        state.snapshot.as_deref().expect("snapshot")
    )
    .iter()
    .all(|(label, _)| *label != "ports"));
    state.handle_raw_events(vec![key(KeyCode::Esc)]);
    state.open_ports(&mut ClientShellInput::default());
    assert!(state.ports.open);
    assert!(state.overlay.is_none());
    state.compose(106, 30).expect("sidebar");
    assert!(!state.hits.ports_sidebar.area.is_empty());
}

#[test]
fn ports_activity_and_menu_remain_available_on_short_plugin_screens() {
    let mut state = super::dock::open_dock();
    for height in [3, 4, 6, 9, 14, 24, 30] {
        state.compose(106, height).expect("frame");
        let rail = state.hits.activity;
        assert!(!rail.is_empty());
        assert_eq!(state.hits.global_launcher.bottom(), rail.bottom());
        if rail.height >= 4 {
            assert!((rail.y..rail.bottom()).any(|row| state.activity_at((rail.x, row)) == Some(2)));
        }
    }
}

#[test]
fn closing_form_returns_focus_without_closing_the_sidebar() {
    let mut state = super::dock::open_dock();
    state.compose(106, 30).expect("initial frame");
    state.open_ports(&mut ClientShellInput::default());
    state.compose(106, 30).expect("sidebar");
    let area = state.hits.ports_sidebar.area;
    state.handle_raw_events(click((area.right() - 6, area.y)));
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Ports)));
    state.handle_raw_events(vec![key(KeyCode::Esc)]);
    assert!(state.overlay.is_none() && state.ports.open);
    state.handle_raw_events(vec![key(KeyCode::Esc)]);
    assert!(!state.ports.focused);
    let terminal = state.handle_raw_events(vec![RawInputEvent::Text(
        crate::input::TextCommit::new("terminal"),
    )]);
    assert!(matches!(
        terminal.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { .. }]
    ));
}
