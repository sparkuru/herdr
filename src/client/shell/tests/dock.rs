use super::*;
use crossterm::event::{KeyEventKind, MouseEventKind};

fn click(kind: MouseEventKind, column: u16, row: u16) -> RawInputEvent {
    RawInputEvent::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    })
}

fn context(state: &ClientShellState, revision: u64) -> crate::protocol::terminal_host::Context {
    let size = state.dock_surface_size(106, 30).expect("visible dock");
    crate::protocol::terminal_host::Context {
        version: 1,
        revision,
        endpoint: "local".into(),
        workspace_id: Some("ws_1".into()),
        workspace_key: None,
        tab_id: Some("tab_1".into()),
        first_pane_id: Some("pane_1".into()),
        cwd: Some("/repo".into()),
        visible: true,
        cols: size.cols,
        rows: size.rows,
    }
}

fn dock_frame(
    context: &crate::protocol::terminal_host::Context,
    instance: &str,
    revision: u64,
) -> crate::protocol::terminal_host::Frame {
    let mut buffer = Buffer::empty(Rect::new(0, 0, context.cols, context.rows));
    buffer.set_string(0, 0, "DEMO", Style::default());
    crate::protocol::terminal_host::Frame {
        boot_id: "boot-1".into(),
        instance_id: instance.into(),
        revision,
        context_revision: context.revision,
        preview: None,
        frame: FrameData::from_ratatui_buffer_with_hyperlinks(
            &buffer,
            Some(crate::protocol::CursorState {
                x: 1,
                y: 1,
                visible: true,
                shape: 2,
            }),
            &[],
        ),
        mouse_reporting: true,
        sgr_pixel_mouse: false,
        pixel_width: 0,
        pixel_height: 0,
    }
}

pub(super) fn open_dock() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("initial shell");
    let mut outcome = ClientShellInput::default();
    state.set_dock_available(true, &mut outcome);
    state.set_dock_visible(true, &mut outcome);
    state.set_dock_instance(Some("instance-a".into()), &mut outcome);
    let current = context(&state, 1);
    assert!(state.set_dock_context("instance-a", &current));
    assert!(state.set_dock_frame(dock_frame(&current, "instance-a", 1)));
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("dock shell");
    state
}

#[test]
fn dock_reserves_space_only_when_available_and_wide_enough() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("initial shell");
    let initial = state.surface_size(106, 30);
    assert!(state.dock_surface_size(106, 30).is_none());

    let mut outcome = ClientShellInput::default();
    state.set_dock_available(true, &mut outcome);
    assert!(outcome.resize);
    state.set_pane_surface(surface());
    state.set_dock_visible(true, &mut outcome);
    assert!(outcome.resize);
    assert_eq!(
        state.dock_surface_size(106, 30).unwrap().cols,
        DEFAULT_DOCK_WIDTH
    );
    assert_eq!(
        state.surface_size(106, 30).cols,
        initial.cols - DEFAULT_DOCK_WIDTH - 1 - 2
    );
    assert!(state.dock_surface_size(30, 20).is_none());
    assert!(state.surface_size(30, 20).cols > 0);
    assert!(state.dock_surface_size(106, 1).is_none());
    assert!(state.surface_size(106, 1).cols > 0);

    state.set_dock_available(false, &mut outcome);
    assert!(state.dock_surface_size(106, 30).is_none());
    assert_eq!(state.surface_size(106, 30).cols, initial.cols);
}

#[test]
fn dock_frame_is_composed_and_old_or_malformed_frames_are_rejected() {
    let mut state = open_dock();
    let frame = state.compose(106, 30).expect("frame");
    let text = frame_rows(&frame.frame).join("\n");
    assert!(text.contains("LIVE"));
    assert!(text.contains("DEMO"));
    let current = context(&state, 1);
    assert!(!state.set_dock_frame(dock_frame(&current, "old-instance", 2)));
    let mut malformed = dock_frame(&current, "instance-a", 2);
    malformed.frame.cells.clear();
    assert!(!state.set_dock_frame(malformed));
    assert!(frame_rows(&state.compose(106, 30).unwrap().frame)
        .join("\n")
        .contains("DEMO"));
}

#[test]
fn dock_frame_error_is_visible_until_a_newer_frame_recovers() {
    let mut state = open_dock();
    assert!(state.clear_dock_frame());
    assert!(state.set_dock_notice(Some("Plugin panel is too large".into())));
    let error = frame_rows(&state.compose(106, 30).expect("error frame").frame).join("\n");
    assert!(error.contains("Plugin panel is too large"));
    assert!(!error.contains("DEMO"));

    let current = context(&state, 1);
    assert!(state.set_dock_frame(dock_frame(&current, "instance-a", 2)));
    let recovered = frame_rows(&state.compose(106, 30).expect("recovered frame").frame).join("\n");
    assert!(recovered.contains("DEMO"));
    assert!(!recovered.contains("Plugin panel is too large"));
}

#[test]
fn dock_waiting_for_frame_can_regain_focus_without_stealing_popup_input() {
    let mut state = open_dock();
    state.invalidate_dock_context();
    state.compose(106, 30).expect("waiting shell");
    let pane = state.hits.panes[0].inner_rect;
    state.handle_raw_events(vec![
        click(MouseEventKind::Down(MouseButton::Left), pane.x, pane.y),
        click(MouseEventKind::Up(MouseButton::Left), pane.x, pane.y),
    ]);
    assert!(!state.dock_is_focused());

    let dock = state.hits.dock_surface;
    let focus = state.handle_raw_events(vec![click(
        MouseEventKind::Down(MouseButton::Left),
        dock.x + 1,
        dock.y + 1,
    )]);
    assert!(state.dock_is_focused());
    assert!(
        focus.dock_events.is_empty(),
        "mouse capabilities are still unknown"
    );
    let input = state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "ack",
    ))]);
    assert!(matches!(
        input.dock_events.as_slice(),
        [(id, ClientPaneInputEvent::TextCommit(text))] if id == "instance-a" && text == "ack"
    ));

    state.handle_raw_events(vec![
        click(MouseEventKind::Down(MouseButton::Left), pane.x, pane.y),
        click(MouseEventKind::Up(MouseButton::Left), pane.x, pane.y),
    ]);
    assert!(!state.dock_is_focused());
    state.set_pane_surface(surface_with_popup());
    state.compose(106, 30).expect("popup shell");
    let blocked = state.handle_raw_events(vec![click(
        MouseEventKind::Down(MouseButton::Left),
        dock.x + 1,
        dock.y + 1,
    )]);
    assert!(!state.dock_is_focused());
    assert!(blocked.dock_events.is_empty());
    let popup = state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "popup",
    ))]);
    assert!(popup.dock_events.is_empty());
    assert!(matches!(
        popup.requests.as_slice(),
        [ClientMessage::ClientShellPopupInput { .. }]
    ));
}

#[test]
fn dock_input_stays_with_original_instance_across_replacement() {
    let mut state = open_dock();
    let area = state.hits.dock_surface;
    let mouse = state.handle_raw_events(vec![
        click(
            MouseEventKind::Down(MouseButton::Left),
            area.x + 1,
            area.y + 1,
        ),
        click(
            MouseEventKind::Up(MouseButton::Left),
            area.x + 1,
            area.y + 1,
        ),
    ]);
    assert!(state.dock_is_focused());
    assert_eq!(mouse.dock_events.len(), 2);
    assert!(mouse.dock_events.iter().all(|(id, _)| id == "instance-a"));

    let key = crate::input::TerminalKey::new(KeyCode::Char('x'), KeyModifiers::empty());
    let press = state.handle_raw_events(vec![RawInputEvent::Key(key.clone())]);
    assert!(
        matches!(press.dock_events.as_slice(), [(id, ClientPaneInputEvent::Key { kind: crate::protocol::ClientKeyKind::Press, .. })] if id == "instance-a")
    );
    let mut changed = ClientShellInput::default();
    state.set_dock_instance(Some("instance-b".into()), &mut changed);
    assert!(
        matches!(changed.dock_events.as_slice(), [(id, ClientPaneInputEvent::Key { kind: crate::protocol::ClientKeyKind::Release, .. })] if id == "instance-a")
    );
    let previous = context(&state, 1);
    assert!(!state.set_dock_frame(dock_frame(&previous, "instance-a", 2)));
    assert!(!state.dock_is_focused());
    let release = state.handle_raw_events(vec![RawInputEvent::Key(
        key.with_kind(KeyEventKind::Release),
    )]);
    assert!(release.dock_events.is_empty());
}

#[test]
fn dock_mouse_release_survives_focus_and_popup_transition() {
    let mut state = open_dock();
    let area = state.hits.dock_surface;
    let down = state.handle_raw_events(vec![click(
        MouseEventKind::Down(MouseButton::Left),
        area.x + 1,
        area.y + 1,
    )]);
    assert_eq!(down.dock_events.len(), 1);
    state.set_pane_surface(surface_with_popup());
    state.compose(106, 30).expect("popup shell");
    let release = state.handle_raw_events(vec![click(MouseEventKind::Up(MouseButton::Left), 1, 1)]);
    assert!(
        matches!(release.dock_events.as_slice(), [(id, ClientPaneInputEvent::Mouse { kind: crate::protocol::ClientMouseKind::Up(_), .. })] if id == "instance-a")
    );
    let text = state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "popup",
    ))]);
    assert!(text.dock_events.is_empty());
    assert!(matches!(
        text.requests.as_slice(),
        [ClientMessage::ClientShellPopupInput { .. }]
    ));
}

#[test]
fn dock_divider_drag_resizes_central_and_plugin_surfaces() {
    let mut state = open_dock();
    let divider = state.hits.dock_divider;
    state.handle_raw_events(vec![click(
        MouseEventKind::Down(MouseButton::Left),
        divider.x,
        divider.y + 2,
    )]);
    let resized = state.handle_raw_events(vec![click(
        MouseEventKind::Drag(MouseButton::Left),
        divider.x + 6,
        divider.y + 2,
    )]);
    assert!(resized.resize);
    assert_eq!(
        state.dock_surface_size(106, 30).unwrap().cols,
        DEFAULT_DOCK_WIDTH + 6
    );
    state.handle_raw_events(vec![click(
        MouseEventKind::Up(MouseButton::Left),
        divider.x + 6,
        divider.y + 2,
    )]);
    assert!(state.chrome_drag.is_none());
}

#[test]
fn hiding_dock_releases_held_keys_and_returns_input_to_terminal() {
    let mut state = open_dock();
    let area = state.hits.dock_surface;
    state.handle_raw_events(vec![
        click(
            MouseEventKind::Down(MouseButton::Left),
            area.x + 1,
            area.y + 1,
        ),
        click(
            MouseEventKind::Up(MouseButton::Left),
            area.x + 1,
            area.y + 1,
        ),
    ]);
    let key = crate::input::TerminalKey::new(KeyCode::Left, KeyModifiers::empty());
    assert_eq!(
        state
            .handle_raw_events(vec![RawInputEvent::Key(key)])
            .dock_events
            .len(),
        1
    );
    let mut outcome = ClientShellInput::default();
    state.set_dock_visible(false, &mut outcome);
    assert!(outcome.resize);
    assert!(matches!(
        outcome.dock_events.as_slice(),
        [(id, ClientPaneInputEvent::Key { kind: crate::protocol::ClientKeyKind::Release, .. })]
            if id == "instance-a"
    ));
    assert!(state.dock_surface_size(106, 30).is_none());
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("restored terminal");
    let text = state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "terminal",
    ))]);
    assert!(text.dock_events.is_empty());
    assert!(matches!(
        text.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1"
    ));
}

#[test]
fn dock_keyboard_open_focus_and_cycle_back_need_no_mouse() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("initial shell");
    state.set_dock_available(true, &mut ClientShellInput::default());
    assert!(state.dock_shortcut_available());
    let open = state.handle_input_bytes(b"\x02u");
    assert!(open.resize);
    assert!(state.dock_visible);
    state.set_dock_instance(Some("instance-a".into()), &mut ClientShellInput::default());
    let current = context(&state, 1);
    assert!(state.set_dock_context("instance-a", &current));
    assert!(state.set_dock_frame(dock_frame(&current, "instance-a", 1)));
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("panel shell");
    assert!(state.dock_is_focused());
    let text = state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "dock",
    ))]);
    assert!(
        matches!(text.dock_events.as_slice(), [(id, ClientPaneInputEvent::TextCommit(value))] if id == "instance-a" && value == "dock")
    );
    state.handle_input_bytes(b"\x02\t");
    assert!(!state.dock_is_focused());
    let text = state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "pane",
    ))]);
    assert!(
        matches!(text.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1")
    );
}

#[test]
fn dock_report_all_keys_keep_their_target_across_popup_and_pane_focus() {
    let mut state = open_dock();
    state.set_host_reports_key_releases(true);
    let press = state.handle_input_bytes(b"\x1b[120;;120u");
    assert!(matches!(
        press.dock_events.as_slice(),
        [(
            _,
            ClientPaneInputEvent::Key {
                kind: crate::protocol::ClientKeyKind::Press,
                ..
            }
        )]
    ));
    state.set_pane_surface(surface_with_popup());
    state.compose(106, 30).expect("popup shell");
    let release = state.handle_input_bytes(b"\x1b[120;1:3u");
    assert!(matches!(
        release.dock_events.as_slice(),
        [(
            _,
            ClientPaneInputEvent::Key {
                kind: crate::protocol::ClientKeyKind::Release,
                ..
            }
        )]
    ));
    let popup = state.handle_input_bytes(b"\x1b[99;5u");
    assert!(matches!(
        popup.requests.as_slice(),
        [ClientMessage::ClientShellPopupInput { .. }]
    ));
    let popup_release = state.handle_input_bytes(b"\x1b[99;5:3u");
    assert!(matches!(
        popup_release.requests.as_slice(),
        [ClientMessage::ClientShellPopupInput { .. }]
    ));
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("pane shell");
    state.handle_input_bytes(b"\x02\t");
    let pane = state.handle_input_bytes(b"\x1b[99;5u");
    let pane_release = state.handle_input_bytes(b"\x1b[99;5:3u");
    assert!(
        matches!(pane.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1")
    );
    assert!(
        matches!(pane_release.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1")
    );
}

#[test]
fn dock_shortcut_respects_existing_custom_prefix_binding() {
    let config: Config = toml::from_str("[keys]\nprevious_tab = \"prefix+u\"\n").unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(106, 30).expect("shell");
    state.set_dock_available(true, &mut ClientShellInput::default());
    assert!(!state.dock_shortcut_available());
    state.handle_input_bytes(b"\x02u");
    assert!(!state.dock_visible);
}

#[test]
fn dock_retained_pane_patch_keeps_focused_plugin_cursor() {
    let mut state = open_dock();
    let composed = state.compose(106, 30).expect("initial frame");
    let expected = composed.cursor.clone();
    assert!(state.dock_is_focused());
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
    assert_eq!(patched.cursor, expected);

    // A late pre-resize patch must not paint over the bottom frame.
    let mut oversized = surface();
    oversized.surface_revision = 3;
    oversized.frame = FrameData::from_ratatui_buffer(&Buffer::empty(Rect::new(0, 0, 4, 28)), None);
    state.set_pane_surface(oversized);
    let late = crate::protocol::PaneSurfacePatch {
        boot_id: "boot-1".into(),
        projection_revision: 1,
        base_surface_revision: 3,
        surface_revision: 4,
        rows: Vec::new(),
        panes: Vec::new(),
        cursor: None,
    };
    assert!(matches!(
        state.apply_pane_surface_patch(late),
        ClientPaneSurfacePatchOutcome::Applied(None)
    ));
}

#[test]
fn dock_resize_releases_input_and_requires_fresh_matching_context() {
    let mut state = open_dock();
    let old = context(&state, 1);
    let key = crate::input::TerminalKey::new(KeyCode::Left, KeyModifiers::empty());
    assert_eq!(
        state
            .handle_raw_events(vec![RawInputEvent::Key(key)])
            .dock_events
            .len(),
        1
    );
    let mut outcome = ClientShellInput::default();
    state.set_dock_layout_size(30, 20, &mut outcome);
    assert!(!state.dock_is_focused());
    assert!(state.dock_frame.is_none());
    assert!(
        matches!(outcome.dock_events.as_slice(), [(id, ClientPaneInputEvent::Key { kind: crate::protocol::ClientKeyKind::Release, .. })] if id == "instance-a")
    );
    let text = state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "pane",
    ))]);
    assert!(text.dock_events.is_empty());
    state.set_dock_layout_size(106, 30, &mut outcome);
    assert!(!state.set_dock_context("instance-a", &old));
    assert!(!state.set_dock_frame(dock_frame(&old, "instance-a", 2)));
    let current = context(&state, 3);
    assert!(state.set_dock_context("instance-a", &current));
    assert!(state.set_dock_frame(dock_frame(&current, "instance-a", 2)));
    let mut wrong_workspace = current.clone();
    wrong_workspace.revision = 4;
    wrong_workspace.workspace_id = Some("other".into());
    assert!(!state.set_dock_context("instance-a", &wrong_workspace));
}

#[test]
fn dock_mouse_reporting_and_pixel_coordinates_follow_frame_metadata() {
    let mut state = open_dock();
    let current = context(&state, 1);
    let mut frame = dock_frame(&current, "instance-a", 2);
    frame.mouse_reporting = false;
    assert!(state.set_dock_frame(frame));
    let area = state.hits.dock_surface;
    let click_outcome = state.handle_raw_events(vec![click(
        MouseEventKind::Down(MouseButton::Left),
        area.x + 1,
        area.y + 1,
    )]);
    assert!(click_outcome.dock_events.is_empty());
    let moved = state.handle_raw_events(vec![click(MouseEventKind::Moved, area.x + 1, area.y + 1)]);
    assert!(moved.dock_events.is_empty());

    let mut frame = dock_frame(&current, "instance-a", 3);
    frame.sgr_pixel_mouse = true;
    frame.pixel_width = u32::from(current.cols) * 10;
    frame.pixel_height = u32::from(current.rows) * 20;
    assert!(state.set_dock_frame(frame));
    let geometry = crate::input::mouse::HostGeometry::new(106, 30, 1060, 600).unwrap();
    let x = u32::from(area.x) * 10 + 21;
    let y = u32::from(area.y) * 20 + 21;
    let down = state.handle_pixel_mouse(format!("\x1b[<0;{x};{y}M").as_bytes(), geometry);
    assert!(matches!(
        down.dock_events.as_slice(),
        [(
            _,
            ClientPaneInputEvent::Mouse {
                position: ClientMousePosition::Pixels { x: 21, y: 21, .. },
                geometry: Some(_),
                ..
            }
        )]
    ));
    let lost = state.handle_raw_events(vec![RawInputEvent::OuterFocusLost]);
    assert!(matches!(
        lost.dock_events.as_slice(),
        [(
            _,
            ClientPaneInputEvent::Mouse {
                kind: crate::protocol::ClientMouseKind::Up(_),
                position: ClientMousePosition::Pixels { x: 21, y: 21, .. },
                ..
            }
        )]
    ));
}

#[test]
fn activity_bar_controls_left_panels_and_returns_focus_to_console() {
    let mut state = open_dock();
    let layout = state.layout(106, 30);
    assert_eq!(layout.content, Rect::new(1, 1, 104, 28));
    assert_eq!(layout.activity, Rect::new(1, 1, 4, 28));
    assert_eq!(layout.activity.right(), layout.sidebar.x);
    assert_eq!(layout.sidebar.right(), layout.dock_surface.x);
    assert_eq!(layout.dock_surface.right(), layout.dock_divider.x);
    assert_eq!(layout.dock_divider.right(), layout.pane_surface.x);
    assert_eq!(layout.pane_surface.right(), layout.content.right());
    assert_eq!(layout.pane_surface.bottom(), layout.content.bottom());
    assert_eq!(layout.tab_bar.y, layout.content.y);
    let frame = state.compose(106, 30).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(frame[(0, 0)].symbol(), "╭");
    assert_eq!(frame[(105, 29)].symbol(), "╯");
    assert_eq!(frame[(layout.dock_divider.x, 0)].symbol(), "┬");
    assert_eq!(frame[(layout.dock_divider.x, 29)].symbol(), "┴");
    let press = |state: &mut ClientShellState, row| {
        let outcome = state.handle_raw_events(vec![
            click(MouseEventKind::Down(MouseButton::Left), 1, row),
            click(MouseEventKind::Up(MouseButton::Left), 1, row),
        ]);
        assert!(outcome.resize);
        assert!(outcome.dock_events.is_empty());
        state.set_pane_surface(surface());
        state.compose(106, 30).unwrap();
    };
    state.mode = ClientShellMode::Prefix;
    press(&mut state, 1);
    assert_eq!(state.mode, ClientShellMode::Terminal);
    assert!(state.sidebar_collapsed);
    assert!(state.dock_visible);
    assert!(!state.dock_is_focused());
    let input = state.handle_raw_events(vec![RawInputEvent::Text(crate::input::TextCommit::new(
        "console",
    ))]);
    assert!(matches!(
        input.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1"
    ));
    press(&mut state, 10);
    assert!(!state.dock_visible);
    assert_eq!(
        state.layout(106, 30).pane_surface.x,
        layout.activity.right()
    );
    assert_eq!(state.hits.activity, layout.activity);
    press(&mut state, 10);
    assert!(state.dock_is_focused());
    assert_eq!(state.hits.dock_surface.x, layout.activity.right());
    press(&mut state, 1);
    assert!(!state.sidebar_collapsed);
    assert_eq!(state.layout(106, 30), layout);
    press(&mut state, 10);
    assert!(!state.dock_visible);
    assert!(!state.sidebar_collapsed);
    assert!(state.layout(30, 20).activity.is_empty());
    state.set_dock_available(false, &mut ClientShellInput::default());
    assert!(state.layout(106, 30).activity.is_empty());
}

#[test]
fn activity_bar_preserves_keyboard_workspace_navigation() {
    let mut state = open_dock();
    state.sidebar_collapsed = true;
    let terminal = state.layout(106, 30).pane_surface;
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::WorkspacePicker),
        &mut ClientShellInput::default(),
    );
    state.compose(106, 30).unwrap();
    assert!(state.hits.activity.is_empty());
    assert!(!state.hits.workspaces.is_empty());
    assert_eq!(state.layout(106, 30).pane_surface, terminal);

    state.mode = ClientShellMode::Terminal;
    state.config.mouse_capture = false;
    let layout = state.layout(106, 30);
    assert!(layout.activity.is_empty());
    assert_eq!(layout.sidebar.width, 4);
    assert_eq!(layout.content, Rect::new(0, 0, 106, 30));
    assert_eq!(layout.pane_surface.width, terminal.width + 2);
    assert_eq!(layout.pane_surface.height, terminal.height + 2);
}

#[test]
fn activity_bar_native_expansion_invalidates_only_resized_dock_frames() {
    let mut state = open_dock();
    let toggle = crate::input::KeybindMatch::Action(crate::input::KeybindAction::ToggleSidebar);
    let mut outcome = ClientShellInput::default();
    state.record_binding(toggle.clone(), &mut outcome);
    assert!(state.dock_transition_pending);
    assert!(state.dock_frame.is_some());
    state.set_dock_layout_size(66, 30, &mut outcome);
    assert!(state.dock_frame.is_some());
    state.record_binding(toggle, &mut outcome);
    assert!(state.dock_frame.is_none());
    assert!(state.dock_context.is_none());
}

#[test]
fn activity_labels_adapt_without_losing_menu_or_workspace_controls() {
    let mut state = open_dock();
    for height in [4, 6, 9, 14, 17, 24, 32, 47] {
        let composed = state.compose(106, height).unwrap();
        let lines = frame_rows(&composed.frame);
        let names: String = lines
            .iter()
            .filter_map(|line| line.chars().nth(usize::from(state.hits.activity.x + 1)))
            .filter(|c| c.is_ascii_uppercase())
            .collect();
        assert_eq!(
            names,
            match height {
                4 | 6 => "",
                9 | 14 => "HERDR",
                _ => "HERDRWORKSPACE",
            }
        );
        let menu = state.hits.global_launcher;
        assert_eq!(menu.bottom(), height - u16::from(height >= 6));
        assert!(lines.iter().any(|line| line.contains('☰')));
    }
    let new = state.hits.new_workspace;
    assert!(new.width > 5);
    let menu = state.hits.global_launcher;
    state.handle_raw_events(vec![click(
        MouseEventKind::Down(MouseButton::Left),
        1,
        menu.y,
    )]);
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::GlobalMenu(_))
    ));
}

#[test]
fn activity_search_switches_in_place_without_leaking_queries_to_the_console() {
    let mut state = open_dock();
    state.set_search_available(true, &mut ClientShellInput::default());
    for height in [4, 6, 10, 18, 23, 34] {
        let frame = state.compose(106, height).unwrap();
        let labels: String = frame_rows(&frame.frame)
            .iter()
            .filter_map(|line| line.chars().nth(usize::from(state.hits.activity.x + 1)))
            .filter(|c| c.is_ascii_uppercase())
            .collect();
        assert_eq!(
            labels,
            match height {
                4 | 6 => "",
                10 => "HERDR",
                18 => "HERDRWORKSPACE",
                _ => "HERDRWORKSPACESEARCH",
            }
        );
        assert_eq!(
            state.hits.global_launcher.bottom(),
            height - u16::from(height >= 6)
        );
    }
    let press = |state: &mut ClientShellState, row| {
        state.handle_raw_events(vec![
            click(MouseEventKind::Down(MouseButton::Left), 1, row),
            click(MouseEventKind::Up(MouseButton::Left), 1, row),
        ])
    };
    let layout = state.layout(106, 34);
    assert!(!press(&mut state, 22).resize);
    assert!(state.dock_search_selected());
    assert_eq!(state.layout(106, 34), layout);
    assert!(state.dock_frame.is_none());
    let early = state.handle_raw_events(vec![RawInputEvent::Paste("query".into())]);
    assert!(early.requests.is_empty());
    state.set_dock_instance(Some("search".into()), &mut ClientShellInput::default());
    assert!(state.dock_is_focused());
    let input = state.handle_raw_events(vec![RawInputEvent::Paste("query".into())]);
    assert!(
        matches!(input.dock_events.as_slice(), [(id, ClientPaneInputEvent::Paste(query))] if id == "search" && query == "query")
    );
    assert!(press(&mut state, 22).resize);
    assert!(!state.dock_visible);
    state.set_pane_surface(surface());
    state.compose(106, 34).unwrap();
    assert!(press(&mut state, 10).resize);
    assert!(!state.dock_search_selected());
    assert!(state.dock_visible);
}

#[test]
fn dragging_activity_divider_keeps_controls_usable_when_collapsed() {
    let mut state = open_dock();
    state.sidebar_collapsed = true;
    state.compose(106, 30).unwrap();
    let drag = state.handle_raw_events(vec![
        click(MouseEventKind::Down(MouseButton::Left), 4, 1),
        click(MouseEventKind::Drag(MouseButton::Left), 6, 1),
        click(MouseEventKind::Up(MouseButton::Left), 6, 1),
    ]);
    assert!(drag.resize);
    assert!(state.sidebar_collapsed);
    assert_eq!(state.layout(106, 30).dock_surface.x, 7);
    assert!(state.chrome_drag.is_none());
}

#[test]
fn restored_activity_width_resizes_the_console_on_local_handoff() {
    let mut config = ClientShellConfig::from_config(&Config::default());
    config.preferences.activity_width = Some(7);
    config.preferences.sidebar_collapsed = Some(true);
    let mut state = ClientShellState::new(config);
    let initial = state.surface_size(100, 30);
    for available in [true, false] {
        let mut outcome = ClientShellInput::default();
        state.set_dock_available(available, &mut outcome);
        assert!(outcome.resize);
        let size = state.surface_size(100, 30);
        assert_eq!(size.cols, if available { 91 } else { initial.cols });
    }
}

#[test]
fn file_preview_wraps_scrolls_and_returns_input_without_forwarding_the_close_click() {
    let mut state = open_dock();
    let layout = state.layout(106, 30);
    let pane = layout.pane_surface;
    let dock = layout.dock_surface;
    state.set_file_preview(Some("/repo/demo.rs".into()));
    let source = format!(
        "\talpha  beta\r\n{}tail\n{}bottom",
        "界".repeat(55),
        "\n".repeat(34)
    );
    state
        .file_preview
        .as_mut()
        .unwrap()
        .show(Ok(preview::Content::Text(source)));
    let frame = state.compose(106, 30).unwrap();
    let visible = frame_rows(&frame.frame).join("\n");
    assert!(visible.contains("    alpha  beta"));
    assert!(visible.contains("tail"));
    assert!(visible.contains("DEMO"));
    assert!(!visible.contains("LIVE"));
    assert!(!visible.contains("bottom"));
    let scroll = state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::PageDown,
        KeyModifiers::empty(),
    ))]);
    assert!(scroll.dock_events.is_empty() && scroll.requests.is_empty());
    assert!(frame_rows(&state.compose(106, 30).unwrap().frame)
        .join("\n")
        .contains("bottom"));
    let select = state.handle_raw_events(vec![
        click(MouseEventKind::Down(MouseButton::Left), dock.x, dock.y),
        click(MouseEventKind::Up(MouseButton::Left), dock.x, dock.y),
    ]);
    assert_eq!(select.dock_events.len(), 2);
    state.set_file_preview(Some("/repo/new.rs".into()));
    assert!(frame_rows(&state.compose(106, 30).unwrap().frame)
        .join("\n")
        .contains("new.rs"));
    let close = state.handle_raw_events(vec![
        click(
            MouseEventKind::Down(MouseButton::Left),
            pane.x + 1,
            pane.y + 1,
        ),
        click(
            MouseEventKind::Up(MouseButton::Left),
            pane.x + 1,
            pane.y + 1,
        ),
    ]);
    assert!(close.requests.is_empty());
    assert!(!state.dock_is_focused());
    assert!(state.file_preview.is_none());
    assert_eq!(state.layout(106, 30), layout);
    assert!(frame_rows(&state.compose(106, 30).unwrap().frame)
        .join("\n")
        .contains("LIVE"));
    let next = state.handle_input_bytes(b"x");
    assert!(
        matches!(next.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1")
    );
}

#[test]
fn file_preview_closes_on_escape_and_context_change_but_survives_resize() {
    let mut state = open_dock();
    state.set_file_preview(Some("/repo/example".into()));
    let mut outcome = ClientShellInput::default();
    state.set_dock_layout_size(106, 32, &mut outcome);
    let mut next = context(&state, 2);
    next.rows = state.dock_surface_size(106, 32).unwrap().rows;
    assert!(state.set_dock_context("instance-a", &next));
    assert!(state.file_preview.is_some());
    next.revision += 1;
    next.cwd = Some("/other".into());
    assert!(state.set_dock_context("instance-a", &next));
    assert!(state.file_preview.is_none());
    state.set_file_preview(Some("/other/example".into()));
    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);
    assert!(state.file_preview.is_none());
    assert!(!state.dock_is_focused());
}

#[test]
fn remote_workspace_without_file_methods_preserves_navigation_and_terminal_focus() {
    use crate::client::remote_browser::RemoteBrowser;
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let mut browser = RemoteBrowser::default();
    let mut outcome = ClientShellInput::default();
    browser.reconcile(&mut state, (106, 30), [false; 4], &mut outcome);
    state.set_dock_visible(true, &mut outcome);
    browser.reconcile(&mut state, (106, 30), [false; 4], &mut outcome);
    state.set_pane_surface(surface());
    let frame = state.compose(106, 30).unwrap();
    assert!(!state.hits.activity.is_empty());
    assert!(frame_rows(&frame.frame).join("\n").contains("Workspace"));
    assert!(!state.dock_is_focused());
    assert!(browser.next_query().is_none());
    let input = state.handle_input_bytes(b"x");
    assert!(matches!(
        input.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { .. }]
    ));
}

#[test]
fn remote_file_preview_uses_endpoint_text_and_clears_on_root_change() {
    use crate::client::remote_browser::RemoteBrowser;
    use crate::protocol::files::{Data, Item, Query};
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let mut browser = RemoteBrowser::default();
    let mut outcome = ClientShellInput::default();
    let flags = [true, true, false, false];
    browser.reconcile(&mut state, (106, 30), flags, &mut outcome);
    state.set_dock_visible(true, &mut outcome);
    browser.reset(false);
    browser.set_root("/repo".into());
    browser.reconcile(&mut state, (106, 30), flags, &mut outcome);
    let list = browser.next_query().unwrap();
    browser.receive(
        list,
        Ok(Data::List {
            items: vec![Item {
                path: "Cargo.toml".into(),
                dir: false,
            }],
            more: false,
        }),
    );
    browser.reconcile(&mut state, (106, 30), flags, &mut outcome);
    state.set_pane_surface(surface());
    state.compose(106, 30).unwrap();
    let rect = state.hits.dock_surface;
    let clicked = state.handle_raw_events(vec![click(
        MouseEventKind::Down(MouseButton::Left),
        rect.x + 2,
        rect.y + 2,
    )]);
    assert!(clicked.requests.is_empty());
    browser.input(clicked.dock_events);
    let read = browser.next_query().unwrap();
    assert_eq!(
        read,
        Query::Read {
            path: "Cargo.toml".into()
        }
    );
    browser.receive(
        read,
        Ok(Data::Text {
            lines: vec!["remote-only content".into()],
            truncated: true,
        }),
    );
    browser.reconcile(&mut state, (106, 30), flags, &mut outcome);
    let frame = frame_rows(&state.compose(106, 30).unwrap().frame).join("\n");
    assert!(frame.contains("remote-only content"));
    assert!(frame.contains("[truncated]"));
    browser.reset(false);
    browser.reconcile(&mut state, (106, 30), flags, &mut outcome);
    assert!(state.file_preview.is_none());
}
