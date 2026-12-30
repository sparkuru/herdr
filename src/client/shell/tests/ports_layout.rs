use super::*;

fn mouse(kind: MouseEventKind, x: u16, y: u16) -> RawInputEvent {
    RawInputEvent::Mouse(MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::empty(),
    })
}

fn shell() -> ClientShellState {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.set_snapshot(Box::new(snapshot()));
    shell.set_pane_surface(surface());
    shell.compose(180, 40).expect("initial shell");
    shell
}

fn narrow_shell() -> ClientShellState {
    let mut state = shell();
    state.set_dock_layout_size(40, 20, &mut ClientShellInput::default());
    state.set_pane_surface(surface());
    state.compose(40, 20).expect("narrow shell");
    state
}

#[test]
fn narrow_shortcut_opens_compact_ports_without_resizing_terminal_and_escape_closes_it() {
    let mut state = narrow_shell();
    let baseline = state.layout(40, 20);
    assert!(baseline.ports.is_empty());
    let outcome = state.handle_input_bytes(b"\x02f");
    let layout = state.layout(40, 20);
    assert!(state.ports.open && state.ports.focused);
    assert!(layout.ports_overlay && !layout.ports.is_empty());
    assert_eq!(layout.pane_surface, baseline.pane_surface);
    assert!(!outcome.resize);
    let frame = state.compose(40, 20).expect("compact ports");
    assert!(frame_rows(&frame.frame).join("\n").contains("Ports"));
    assert_eq!(state.hits.ports_sidebar.area, layout.ports);
    assert!(frame.frame.cursor.is_none());

    let outcome = state.handle_raw_events(vec![RawInputEvent::Key(
        crate::input::TerminalKey::new(KeyCode::Esc, KeyModifiers::empty()),
    )]);
    assert!(!state.ports.open);
    assert!(!outcome.resize);
    assert_eq!(state.layout(40, 20), baseline);
    assert!(
        frame_rows(&state.compose(40, 20).expect("terminal restored").frame)
            .join("\n")
            .contains("LIVE")
    );
}

#[test]
fn narrow_activity_button_toggles_compact_ports_without_reopening_it() {
    let mut state = super::dock::open_dock();
    state.set_dock_layout_size(80, 30, &mut ClientShellInput::default());
    state.set_pane_surface(surface());
    state.compose(80, 30).expect("narrow desktop");
    let rail = state.hits.activity;
    let row = (rail.y..rail.bottom())
        .find(|&row| state.activity_at((rail.x, row)) == Some(2))
        .expect("ports activity button");
    let click = || {
        vec![
            mouse(MouseEventKind::Down(MouseButton::Left), rail.x, row),
            mouse(MouseEventKind::Up(MouseButton::Left), rail.x, row),
        ]
    };
    let outcome = state.handle_raw_events(click());
    assert!(state.layout(80, 30).ports_overlay);
    assert!(!outcome.resize);
    state.compose(80, 30).expect("compact ports");
    state.handle_raw_events(click());
    assert!(!state.ports.open);
}

#[test]
fn compact_ports_identifies_itself_in_a_very_small_terminal() {
    let mut state = narrow_shell();
    state.set_dock_layout_size(3, 1, &mut ClientShellInput::default());
    state.compose(3, 1).expect("tiny terminal");
    state.open_ports(&mut ClientShellInput::default());
    let frame = state.compose(3, 1).expect("tiny ports");
    assert!(state.ports.focused && state.layout(3, 1).ports_overlay);
    assert_eq!(frame_rows(&frame.frame)[0], "Por");
    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert!(!state.ports.open);
}

#[test]
fn explicit_reopen_after_narrowing_restores_sidebar_and_widening_docks_it() {
    let mut state = shell();
    state.ports_width = 52;
    state.open_ports(&mut ClientShellInput::default());
    state.set_dock_layout_size(40, 20, &mut ClientShellInput::default());
    assert!(state.ports.open && !state.ports.focused);
    assert!(state.layout(40, 20).ports.is_empty());

    state.open_ports(&mut ClientShellInput::default());
    assert!(state.ports.open && state.ports.focused);
    assert!(state.layout(40, 20).ports_overlay);
    state.set_dock_layout_size(180, 40, &mut ClientShellInput::default());
    let expanded = state.layout(180, 40);
    assert!(!expanded.ports_overlay);
    assert_eq!(expanded.ports.width, 52);
    assert!(state.ports.focused);
}

#[test]
fn narrowing_an_open_compact_view_releases_focus_and_can_be_reopened() {
    let mut state = narrow_shell();
    state.open_ports(&mut ClientShellInput::default());
    state.compose(40, 20).expect("compact ports");
    state.set_dock_layout_size(35, 20, &mut ClientShellInput::default());
    assert!(state.ports.open && !state.ports.focused);
    assert!(state.layout(35, 20).ports.is_empty());
    let input = state.handle_input_bytes(b"x");
    assert!(input
        .requests
        .iter()
        .any(|request| matches!(request, ClientMessage::ClientShellPaneInput { .. })));

    state.compose(35, 20).expect("suspended ports");
    state.open_ports(&mut ClientShellInput::default());
    assert!(state.ports.focused && state.layout(35, 20).ports_overlay);
}

#[test]
fn clicking_outside_compact_ports_closes_it_and_restores_terminal_focus() {
    let mut state = narrow_shell();
    state.open_ports(&mut ClientShellInput::default());
    state.compose(40, 20).expect("compact ports");
    let area = state.hits.ports_sidebar.area;
    assert!(area.right() < 40);
    state.handle_raw_events(vec![mouse(
        MouseEventKind::Down(MouseButton::Left),
        area.right(),
        area.y + 1,
    )]);
    assert!(!state.ports.open && !state.ports.focused);
    let input = state.handle_input_bytes(b"x");
    assert!(input
        .requests
        .iter()
        .any(|request| matches!(request, ClientMessage::ClientShellPaneInput { .. })));
}

#[test]
fn compact_ports_owns_mouse_and_restores_it_after_modal_dismissal() {
    let mut state = narrow_shell();
    state.open_ports(&mut ClientShellInput::default());
    state.compose(40, 20).expect("compact ports");
    let area = state.hits.ports_sidebar.area;
    let mut control_click = mouse(
        MouseEventKind::Down(MouseButton::Left),
        area.x + 1,
        area.y + 3,
    );
    if let RawInputEvent::Mouse(event) = &mut control_click {
        event.modifiers = KeyModifiers::CONTROL;
    }
    let outcome = state.handle_raw_events(vec![
        control_click,
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            area.x + 1,
            area.y + 3,
        ),
    ]);
    assert!(outcome.requests.is_empty() && outcome.dock_events.is_empty());

    state.handle_raw_events(vec![
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            area.right() - 6,
            area.y,
        ),
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            area.right() - 6,
            area.y,
        ),
    ]);
    assert!(matches!(state.overlay, Some(ClientShellOverlay::Ports)));
    state.compose(40, 20).expect("port form");
    assert!(state.hits.ports_sidebar.area.is_empty());
    let dialog = state.hits.ports.area;
    let content = state.layout(40, 20).content;
    assert!(!dialog.is_empty());
    assert!(dialog.x >= content.x && dialog.right() <= content.right());
    assert!(dialog.y >= content.y && dialog.bottom() <= content.bottom());
    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert!(state.overlay.is_none() && state.ports.open);
    state.compose(40, 20).expect("compact ports restored");
    assert_eq!(state.hits.ports_sidebar.area, area);

    state.popup_pending = true;
    state.compose(40, 20).expect("higher priority popup");
    assert!(state.hits.ports_sidebar.area.is_empty());
    let outcome = state.handle_raw_events(vec![mouse(
        MouseEventKind::Down(MouseButton::Left),
        area.right() - 6,
        area.y,
    )]);
    assert!(outcome.requests.is_empty());
    assert!(state.overlay.is_none());
    assert!(state.ports.open);
}

#[test]
fn compact_ports_recomposes_retained_patches_instead_of_overwriting_the_sidebar() {
    let mut state = narrow_shell();
    state.open_ports(&mut ClientShellInput::default());
    state.compose(40, 20).expect("compact ports");
    let area = state.hits.ports_sidebar.area;
    let cell = crate::protocol::CellData {
        symbol: "Ω".into(),
        fg: 0,
        bg: 0,
        modifier: 0,
        skip: false,
        hyperlink: None,
    };
    let mut pane = state.pane_surface.as_ref().expect("pane surface").panes[0].clone();
    pane.content_revision += 1;
    let patch = crate::protocol::PaneSurfacePatch {
        boot_id: "boot-1".into(),
        projection_revision: 1,
        base_surface_revision: 1,
        surface_revision: 2,
        rows: vec![crate::protocol::PaneSurfacePatchRow {
            x: 0,
            y: 0,
            cells: vec![cell],
        }],
        panes: vec![pane],
        cursor: Some(crate::protocol::CursorState {
            x: 0,
            y: 0,
            visible: true,
            shape: 1,
        }),
    };
    assert!(matches!(
        state.apply_pane_surface_patch(patch),
        ClientPaneSurfacePatchOutcome::Applied(None)
    ));
    let frame = state.compose(40, 20).expect("recomposed compact ports");
    let buffer = frame.to_ratatui_buffer().expect("buffer");
    assert_ne!(buffer[(area.x, area.y)].symbol(), "Ω");
    assert!(frame.frame.cursor.is_none());
}

#[test]
fn ports_reserves_an_independent_column_and_preserves_the_no_plugin_baseline() {
    let mut state = shell();
    let baseline = state.layout(180, 40);
    assert!(baseline.ports.is_empty());
    assert_eq!(baseline.content, Rect::new(0, 0, 180, 40));

    let mut outcome = ClientShellInput::default();
    state.toggle_ports_sidebar(&mut outcome);
    let ports = state.layout(180, 40);
    assert!(outcome.resize && outcome.repaint);
    assert_eq!(ports.ports.width, DEFAULT_PORTS_WIDTH);
    assert_eq!(ports.ports.right(), ports.ports_divider.x);
    assert_eq!(ports.ports_divider.right(), ports.pane_surface.x);
    assert_eq!(ports.tab_bar.x, ports.pane_surface.x);
    assert_eq!(ports.pane_surface.right(), baseline.pane_surface.right());

    state.dock_available = true;
    state.dock_visible = true;
    state.notes.visible = true;
    let combined = state.layout(180, 40);
    assert_eq!(combined.dock_divider.right(), combined.ports.x);
    assert_eq!(combined.ports_divider.right(), combined.pane_surface.x);
    assert_eq!(combined.pane_surface.right(), combined.notes_divider.x);
    assert_eq!(combined.notes_divider.right(), combined.notes.x);
    state.notes.zoom = true;
    let zoomed = state.layout(180, 40);
    assert_eq!(zoomed.ports, combined.ports);
    assert_eq!(zoomed.notes.x, zoomed.ports_divider.right());
    assert_eq!(zoomed.pane_surface.width, 0);

    state.dock_available = false;
    state.dock_visible = false;
    state.notes.visible = false;
    state.notes.zoom = false;
    state.toggle_ports_sidebar(&mut ClientShellInput::default());
    assert_eq!(state.layout(180, 40), baseline);
}

#[test]
fn narrow_resize_suspends_focus_and_restores_the_saved_width() {
    let mut state = shell();
    state.ports_width = 52;
    state.toggle_ports_sidebar(&mut ClientShellInput::default());
    assert!(state.ports.focused);
    assert_eq!(state.layout(180, 40).ports.width, 52);

    state.set_dock_layout_size(20, 20, &mut ClientShellInput::default());
    assert!(state.layout(20, 20).ports.is_empty());
    assert!(!state.ports.focused);
    assert!(state.ports.open);
    assert_eq!(state.ports_width, 52);

    let input = state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char('x'),
        KeyModifiers::empty(),
    ))]);
    assert!(input
        .requests
        .iter()
        .any(|request| matches!(request, ClientMessage::ClientShellPaneInput { .. })));
    state.set_dock_layout_size(180, 40, &mut ClientShellInput::default());
    assert_eq!(state.layout(180, 40).ports.width, 52);
}

#[test]
fn opening_ports_cancels_pending_dock_autofocus() {
    let mut state = shell();
    let mut outcome = ClientShellInput::default();
    state.set_dock_available(true, &mut outcome);
    state.set_dock_visible(true, &mut outcome);
    assert!(state.dock_focus_when_ready);

    state.toggle_ports_sidebar(&mut outcome);
    assert!(state.ports.focused);
    assert!(!state.dock_focus_when_ready);
    state.set_dock_instance(Some("later-dock".into()), &mut outcome);
    assert!(!state.dock_focused);
    assert!(state.ports.focused);
}

#[test]
fn clicking_a_compressed_divider_does_not_replace_the_saved_width() {
    let mut state = shell();
    state.ports_width = 80;
    state.toggle_ports_sidebar(&mut ClientShellInput::default());
    state.set_dock_layout_size(100, 40, &mut ClientShellInput::default());
    state.set_pane_surface(surface());
    state.compose(100, 40).expect("compressed ports");
    let divider = state.hits.ports_divider;
    assert!(!divider.is_empty());
    assert!(state.layout(100, 40).ports.width < state.ports_width);
    let point = (divider.x + 1, divider.y + 1);
    state.handle_raw_events(vec![
        mouse(MouseEventKind::Down(MouseButton::Left), point.0, point.1),
        mouse(MouseEventKind::Up(MouseButton::Left), point.0, point.1),
    ]);
    assert_eq!(state.ports_width, 80);
    assert_eq!(state.layout(180, 40).ports.width, 80);
}

#[test]
fn sidebar_focus_captures_its_input_until_a_click_on_the_terminal() {
    let mut state = shell();
    state.toggle_ports_sidebar(&mut ClientShellInput::default());
    state.set_pane_surface(surface());
    state.compose(180, 40).expect("visible ports");
    let layout = state.layout(180, 40);
    assert_eq!(state.hits.ports_sidebar.area, layout.ports);

    let outcome = state.handle_raw_events(vec![
        RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Down,
            KeyModifiers::empty(),
        )),
        RawInputEvent::Paste("ports input".into()),
    ]);
    assert!(outcome.requests.is_empty());
    assert!(outcome.dock_events.is_empty());
    assert!(state.ports.focused);

    state.handle_raw_events(vec![
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            layout.pane_surface.x + 1,
            layout.pane_surface.y,
        ),
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            layout.pane_surface.x + 1,
            layout.pane_surface.y,
        ),
    ]);
    assert!(!state.ports.focused);
    let outcome = state.handle_raw_events(vec![RawInputEvent::Key(
        crate::input::TerminalKey::new(KeyCode::Char('x'), KeyModifiers::empty()),
    )]);
    assert!(outcome
        .requests
        .iter()
        .any(|request| matches!(request, ClientMessage::ClientShellPaneInput { .. })));
}

#[test]
fn focused_sidebar_keeps_terminal_cursor_hidden_in_retained_patches() {
    let mut state = shell();
    state.toggle_ports_sidebar(&mut ClientShellInput::default());
    state.set_pane_surface(surface());
    let composed = state.compose(180, 40).expect("visible ports");
    assert!(composed.frame.cursor.is_none());
    let patch = crate::protocol::PaneSurfacePatch {
        boot_id: "boot-1".into(),
        projection_revision: 1,
        base_surface_revision: 1,
        surface_revision: 2,
        rows: Vec::new(),
        panes: Vec::new(),
        cursor: Some(crate::protocol::CursorState {
            x: 0,
            y: 0,
            visible: true,
            shape: 1,
        }),
    };
    let ClientPaneSurfacePatchOutcome::Applied(Some(patch)) = state.apply_pane_surface_patch(patch)
    else {
        panic!("expected retained pane patch");
    };
    let patched = apply_composed_surface_patch(&composed.frame, patch).expect("apply patch");
    assert!(patched.cursor.is_none());
}

#[test]
fn dragging_the_divider_persists_width_without_dropping_other_preferences() {
    let directory = std::env::temp_dir().join(format!(
        "herdr-ports-layout-{}",
        crate::client::endpoint::ProfileId::generate()
    ));
    std::fs::create_dir(&directory).expect("create test directory");
    let path = directory.join("chrome.json");
    std::fs::write(&path, br#"{"future_setting":3}"#).expect("write preferences");
    let config =
        ClientShellConfig::from_config(&Config::default()).with_preferences_path(path.clone());
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(180, 40).expect("initial shell");
    state.toggle_ports_sidebar(&mut ClientShellInput::default());
    state.set_pane_surface(surface());
    state.compose(180, 40).expect("visible ports");
    let divider = state.hits.ports_divider;
    let x = divider.x + 1;
    let y = divider.y + 1;
    state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Left), x, y)]);
    let drag = state.handle_raw_events(vec![mouse(
        MouseEventKind::Drag(MouseButton::Left),
        x + 8,
        y,
    )]);
    assert!(drag.resize);
    state.handle_raw_events(vec![mouse(MouseEventKind::Up(MouseButton::Left), x + 8, y)]);
    assert_eq!(state.ports_width, DEFAULT_PORTS_WIDTH + 8);

    let document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(document["future_setting"], 3);
    assert_eq!(document["ports_width"], DEFAULT_PORTS_WIDTH + 8);
    let restored = ClientShellState::new(
        ClientShellConfig::from_config(&Config::default()).with_preferences_path(path),
    );
    assert_eq!(restored.ports_width, DEFAULT_PORTS_WIDTH + 8);
    assert!(!restored.ports.open);
    std::fs::remove_dir_all(directory).expect("remove test directory");
}
