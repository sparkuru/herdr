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
fn native_transfer_path_input_owns_prefix_until_dismissed() {
    let mut state = open_dock();
    let frame = state.dock_frame.take().unwrap().frame;
    state.set_remote_dock_frame(Some(frame.clone()), false, None, true);
    state.set_dock_focused(true, &mut ClientShellInput::default());
    let input = state.handle_input_bytes(b"\x02");
    assert!(!input.dock_events.is_empty());
    assert_eq!(state.mode, ClientShellMode::Terminal);
    state.set_remote_dock_frame(Some(frame), false, None, false);
    state.handle_input_bytes(b"\x02");
    assert_eq!(state.mode, ClientShellMode::Prefix);
}

#[test]
fn native_transfer_divider_captures_only_its_own_drag_until_release() {
    use crate::protocol::{ClientMouseButton, ClientMouseKind};

    let mut state = open_dock();
    let area = state.hits.dock_surface;
    let frame = state.dock_frame.take().unwrap().frame;
    state.set_remote_dock_frame(Some(frame), false, Some(8), false);
    let down = |row| {
        click(
            MouseEventKind::Down(MouseButton::Left),
            area.x,
            area.y + row,
        )
    };
    let ordinary = state.handle_raw_events(vec![
        down(1),
        click(MouseEventKind::Up(MouseButton::Left), area.x, area.y + 1),
    ]);
    assert_eq!(ordinary.dock_events.len(), 1);
    assert!(state.dock_mouse_gesture.is_none());

    let input = state.handle_raw_events(vec![
        down(8),
        click(MouseEventKind::Drag(MouseButton::Left), area.right() + 3, 0),
        click(MouseEventKind::Up(MouseButton::Left), 0, area.bottom()),
    ]);
    assert!(input.requests.is_empty());
    assert!(state.dock_mouse_gesture.is_none());
    assert_eq!(input.dock_events.len(), 3);
    for ((id, event), (kind, column, row)) in input.dock_events.iter().zip([
        (ClientMouseKind::Down(ClientMouseButton::Left), 0, 8),
        (
            ClientMouseKind::Drag(ClientMouseButton::Left),
            area.width - 1,
            0,
        ),
        (
            ClientMouseKind::Up(ClientMouseButton::Left),
            0,
            area.height - 1,
        ),
    ]) {
        assert_eq!(id, "instance-a");
        let ClientPaneInputEvent::Mouse {
            kind: actual,
            position,
            geometry: None,
            ..
        } = event
        else {
            panic!("expected cell-based dock mouse input");
        };
        assert_eq!(*actual, kind);
        assert_eq!(*position, ClientMousePosition::Cell { column, row });
    }
}

#[test]
fn native_transfer_tree_drag_only_drops_on_an_explicit_inside_release() {
    use crate::protocol::{ClientMouseButton, ClientMouseKind};

    let mut state = open_dock();
    let area = state.hits.dock_surface;
    let frame = state.dock_frame.take().unwrap().frame;
    state.set_remote_dock_frame(Some(frame), false, Some(8), false);
    let left = MouseButton::Left;
    let up = MouseEventKind::Up(left);
    for (release, expected) in [
        (click(up, area.x + 3, area.y + 10), (3, 10)),
        (click(up, area.right(), area.y + 10), (u16::MAX, u16::MAX)),
        (RawInputEvent::OuterFocusLost, (u16::MAX, u16::MAX)),
    ] {
        let input = state.handle_raw_events(vec![
            click(MouseEventKind::Down(left), area.x + 1, area.y + 2),
            click(MouseEventKind::Drag(left), area.x + 3, area.y + 10),
            release,
        ]);
        assert!(state.dock_mouse_gesture.is_none());
        assert_eq!(input.dock_events.len(), 3);
        let button = ClientMouseButton::Left;
        for ((id, event), (kind, (column, row))) in input.dock_events.iter().zip([
            (ClientMouseKind::Down(button), (1, 2)),
            (ClientMouseKind::Drag(button), (3, 10)),
            (ClientMouseKind::Up(button), expected),
        ]) {
            assert_eq!(id, "instance-a");
            let ClientPaneInputEvent::Mouse {
                kind: actual,
                position,
                geometry: None,
                ..
            } = event
            else {
                panic!("expected native tree input");
            };
            assert_eq!(*actual, kind);
            assert_eq!(*position, ClientMousePosition::Cell { column, row });
        }
    }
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
fn shell_dividers_keep_contrast_and_restore_after_pointer_leaves() {
    let mut state = open_dock();
    state.config.preview_transparent = Some(true);
    state.config.palette.sidebar_bg = ratatui::style::Color::Reset;
    state.config.palette.surface_dim = ratatui::style::Color::Rgb(210, 210, 210);
    state.config.palette.accent = ratatui::style::Color::Rgb(180, 40, 100);
    state.config.space_color_host = super::super::space_colors::ColorHost {
        appearance: Some(crate::terminal_theme::HostAppearance::Light),
        background: Some(crate::terminal_theme::RgbColor {
            r: 248,
            g: 248,
            b: 248,
        }),
    };
    state.notes.visible = true;

    let layout = state.layout(106, 30);
    let dividers = [
        super::super::render::vertical_edge(layout.sidebar),
        layout.dock_divider,
        layout.notes_divider,
    ];
    assert!(dividers.iter().all(|divider| !divider.is_empty()));
    let initial = state.compose(106, 30).expect("static divider frame").frame;
    let hits = [
        state.hits.sidebar_divider,
        state.hits.dock_divider,
        state.hits.notes_divider,
    ];
    let points: Vec<_> = dividers
        .iter()
        .map(|divider| {
            (
                divider.x + divider.width / 2,
                divider.y + divider.height / 2,
            )
        })
        .collect();
    fn cell(frame: &FrameData, point: (u16, u16)) -> &crate::protocol::CellData {
        &frame.cells[usize::from(point.1) * usize::from(frame.width) + usize::from(point.0)]
    }
    let static_cells: Vec<_> = points.iter().map(|point| cell(&initial, *point)).collect();
    assert!(static_cells.iter().all(|cell| cell.symbol == "│"));
    assert!(static_cells
        .iter()
        .all(|cell| cell.bg == static_cells[0].bg));
    assert!(static_cells
        .iter()
        .all(|cell| cell.fg == static_cells[0].fg));
    assert_eq!(
        static_cells[0].fg,
        crate::protocol::color_to_u32(super::super::render::divider_foreground(
            &state.config.palette,
            ratatui::style::Color::Reset,
            state.config.space_color_host,
            false,
        ))
    );

    for (index, point) in points.iter().copied().enumerate() {
        state.handle_raw_events(vec![click(MouseEventKind::Moved, point.0, point.1)]);
        let hovered = state.compose(106, 30).expect("hovered divider frame").frame;
        let highlighted = cell(&hovered, point);
        assert_eq!(highlighted.symbol, "│");
        assert_ne!(highlighted.fg, static_cells[index].fg);
        assert_eq!(highlighted.bg, static_cells[index].bg);
        assert_eq!(
            highlighted.fg,
            crate::protocol::color_to_u32(super::super::render::divider_foreground(
                &state.config.palette,
                ratatui::style::Color::Reset,
                state.config.space_color_host,
                true,
            ))
        );
        for y in dividers[index].y..dividers[index].bottom() {
            for x in dividers[index].x..dividers[index].right() {
                let before = cell(&initial, (x, y));
                let after = cell(&hovered, (x, y));
                assert_eq!(after.bg, before.bg);
                assert_eq!(after.symbol, before.symbol);
            }
        }
        assert_eq!(
            [
                state.hits.sidebar_divider,
                state.hits.dock_divider,
                state.hits.notes_divider,
            ],
            hits
        );

        let outside = (layout.activity.x + 1, layout.activity.y + 1);
        state.handle_raw_events(vec![click(MouseEventKind::Moved, outside.0, outside.1)]);
        let rested = state
            .compose(106, 30)
            .expect("restored divider frame")
            .frame;
        for y in dividers[index].y..dividers[index].bottom() {
            for x in dividers[index].x..dividers[index].right() {
                let before = cell(&initial, (x, y));
                let after = cell(&rested, (x, y));
                assert_eq!(after.bg, before.bg);
                assert_eq!(after.symbol, before.symbol);
            }
        }
        assert_eq!(cell(&rested, point).fg, static_cells[index].fg);
    }

    let dock_point = points[1];
    state.handle_raw_events(vec![click(
        MouseEventKind::Down(MouseButton::Left),
        dock_point.0,
        dock_point.1,
    )]);
    assert!(matches!(
        state.chrome_drag.as_ref(),
        Some(ClientChromeDrag::DockWidth)
    ));
    let dragging = state
        .compose(106, 30)
        .expect("dragging divider frame")
        .frame;
    assert_ne!(cell(&dragging, dock_point).fg, static_cells[1].fg);
    assert_eq!(cell(&dragging, dock_point).bg, static_cells[1].bg);
    state.handle_raw_events(vec![click(
        MouseEventKind::Up(MouseButton::Left),
        dock_point.0,
        dock_point.1,
    )]);
    let released = state
        .compose(106, 30)
        .expect("released divider frame")
        .frame;
    assert_eq!(cell(&released, dock_point).fg, static_cells[1].fg);
    assert_eq!(cell(&released, dock_point).bg, static_cells[1].bg);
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
    for height in [3, 4, 5, 6, 9, 14, 17, 24, 32, 47] {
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
                3..=9 => "",
                14 | 17 => "HERDR",
                _ => "HERDRWORKSPACEPORTS",
            }
        );
        let menu = state.hits.global_launcher;
        assert_eq!(menu.bottom(), height - u16::from(height >= 5));
        assert!(lines.iter().any(|line| line.contains("...")));
    }
    let new = state.hits.new_workspace;
    assert!(new.width > 5);
    assert_eq!(new.height, 1);
    let menu = state.hits.global_launcher;
    let before = state.compose(106, 47).unwrap().to_ratatui_buffer().unwrap();
    state.handle_raw_events(vec![click(MouseEventKind::Moved, menu.x, menu.y)]);
    let after = state.compose(106, 47).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(after[(menu.x, menu.y)], before[(menu.x, menu.y)]);
    assert_eq!(
        after[(menu.x + menu.width / 2, menu.y + menu.height / 2)].bg,
        state.config.palette.active_row_bg
    );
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
    use crate::client::remote_browser::RemoteBrowser;
    use crate::protocol::files::{Data, Query};

    let mut state = open_dock();
    let mut browser = RemoteBrowser::default();
    browser.receive(
        Query::Tools,
        Ok(Data::Tools {
            git: false,
            search: true,
        }),
    );
    let reconcile = |browser: &mut RemoteBrowser, state: &mut ClientShellState| {
        browser.reconcile(
            state,
            (106, 34),
            [true, true, false, true],
            &mut ClientShellInput::default(),
        );
    };
    reconcile(&mut browser, &mut state);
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
                _ => "HERDRWORKSPACEPORTS",
            }
        );
        assert_eq!(
            state.hits.global_launcher.bottom(),
            height - u16::from(height >= 5)
        );
    }
    let press = |state: &mut ClientShellState, row| {
        state.handle_raw_events(vec![
            click(MouseEventKind::Down(MouseButton::Left), 1, row),
            click(MouseEventKind::Up(MouseButton::Left), 1, row),
        ])
    };
    let layout = state.layout(106, 34);
    assert!(!press(&mut state, 20).resize);
    assert!(!state.dock_search_selected());
    state.set_dock_instance(None, &mut ClientShellInput::default());
    let open = state.handle_input_bytes(b"\x02/");
    assert!(!open.resize && open.requests.is_empty());
    assert!(state.dock_search_selected());
    assert_eq!(state.layout(106, 34), layout);
    assert!(state.dock_frame.is_none());
    let early = state.handle_raw_events(vec![RawInputEvent::Paste("query".into())]);
    assert!(early.requests.is_empty() && early.dock_events.is_empty());
    assert!(state.clipboard_image_target().is_none());
    reconcile(&mut browser, &mut state);
    assert!(state.dock_is_focused());
    let input = state.handle_raw_events(vec![RawInputEvent::Paste("query".into())]);
    assert!(input.requests.is_empty());
    browser.input(input.dock_events);
    assert_eq!(
        browser.next_query(),
        Some(Query::Search {
            query: "query".into()
        })
    );
    reconcile(&mut browser, &mut state);
    state.set_pane_surface(surface());
    state.compose(106, 34).unwrap();
    let rect = state.hits.dock_surface;
    let files = state.handle_raw_events(vec![click(
        MouseEventKind::Down(MouseButton::Left),
        rect.x + 1,
        rect.y,
    )]);
    assert!(files.requests.is_empty() && !files.resize);
    browser.input(files.dock_events);
    reconcile(&mut browser, &mut state);
    assert!(!state.dock_search_selected());
    assert!(state.dock_visible && state.dock_is_focused());
    state.set_dock_focused(false, &mut ClientShellInput::default());
    let refocus = state.handle_input_bytes(b"\x02/");
    assert!(!refocus.resize && state.dock_is_focused());
    reconcile(&mut browser, &mut state);
    assert!(state.dock_search_selected());
    assert!(press(&mut state, 10).resize);
    assert!(!state.dock_visible);
    state.set_pane_surface(surface());
    state.compose(106, 34).unwrap();
    assert!(press(&mut state, 10).resize);
    assert!(state.dock_search_selected());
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
    let source = format!(
        "\talpha  beta\r\n{}tail\n{}bottom",
        "界".repeat(55),
        "\n".repeat(34)
    );
    state.show_remote_text("demo.rs".into(), source, 1);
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
    state.show_remote_text("new.rs".into(), "replacement".into(), 1);
    assert!(frame_rows(&state.compose(106, 30).unwrap().frame)
        .join("\n")
        .contains("new.rs"));
    let position = state.handle_raw_events(vec![
        click(
            MouseEventKind::Down(MouseButton::Left),
            pane.x + 6,
            pane.y + 1,
        ),
        click(
            MouseEventKind::Up(MouseButton::Left),
            pane.x + 6,
            pane.y + 1,
        ),
    ]);
    assert!(position.requests.is_empty() && position.dock_events.is_empty());
    assert!(state.file_preview.is_some() && state.preview_focus().is_some());
    let close = state.handle_raw_events(vec![
        click(
            MouseEventKind::Down(MouseButton::Left),
            pane.right() - 2,
            pane.y,
        ),
        click(MouseEventKind::Up(MouseButton::Left), dock.x, dock.y),
    ]);
    assert!(close.dock_events.is_empty());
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
    state.show_remote_text("example".into(), "original".into(), 1);
    let mut outcome = ClientShellInput::default();
    state.set_dock_layout_size(106, 32, &mut outcome);
    assert!(state.file_preview.is_some());
    let mut next = snapshot();
    next.boot_id = "replacement-server".into();
    state.set_snapshot(Box::new(next));
    assert!(state.file_preview.is_none());
    state.show_remote_text("example".into(), "replacement".into(), 1);
    assert!(state.file_preview.is_some());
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
    assert!(!state.handle_input_bytes(b"\x02/").resize);
    assert!(!state.dock_search_selected() && !state.dock_is_focused());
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
    let clicked = state.handle_raw_events(vec![
        click(
            MouseEventKind::Down(MouseButton::Left),
            rect.x + 2,
            rect.y + 2,
        ),
        click(
            MouseEventKind::Up(MouseButton::Left),
            rect.x + 2,
            rect.y + 2,
        ),
    ]);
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

#[test]
fn native_context_menu_outside_press_and_release_do_not_reach_pane() {
    use crate::client::remote_browser::RemoteBrowser;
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
    state.set_pane_surface(surface());
    state.compose(106, 30).unwrap();
    let dock = state.hits.dock_surface;
    let pane = state.layout(106, 30).pane_surface;
    for batched in [false, true] {
        let right = click(
            MouseEventKind::Down(MouseButton::Right),
            dock.x + 1,
            dock.y + 1,
        );
        let mut events = vec![right];
        if !batched {
            let input = state.handle_raw_events(std::mem::take(&mut events));
            browser.input(input.dock_events);
            browser.reconcile(&mut state, (106, 30), flags, &mut outcome);
            assert!(browser.menu_open());
        }
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            events.push(click(kind, pane.x + 2, pane.y + 2));
        }
        let input = state.handle_raw_events(events);
        assert!(input.requests.is_empty());
        browser.input(input.dock_events);
        assert!(!browser.menu_open());
        assert!(state.dock_is_focused());
        browser.reconcile(&mut state, (106, 30), flags, &mut outcome);
    }
}

#[test]
fn desktop_hover_preserves_active_tab_and_clears_on_leave() {
    let mut state = open_dock();
    let mut snap = snapshot();
    let mut second = snap.tabs[0].clone();
    second.tab_id = "tab_2".into();
    second.focused = false;
    snap.tabs.push(second);
    state.set_snapshot(Box::new(snap));
    let frame =
        |state: &mut ClientShellState| state.compose(106, 30).unwrap().to_ratatui_buffer().unwrap();
    let before = frame(&mut state);
    let active = state.hits.tabs[0].0;
    assert_eq!(before[(active.x, active.y)].bg, state.config.palette.accent);
    for rect in [
        state.hits.tabs[1].0,
        state.hits.new_tab,
        state.hits.notes_launcher,
    ] {
        assert_eq!(before[(rect.x, rect.y)].bg, state.config.palette.surface0);
        assert_eq!(
            before[(rect.right() - 1, rect.y)].bg,
            state.config.palette.surface0
        );
    }
    for rect in [
        state.hits.tabs[1].0,
        state.hits.new_tab,
        state.hits.notes_launcher,
        state.hits.new_workspace,
    ] {
        assert_eq!(rect.height, 1);
        let moved = state.handle_raw_events(vec![click(MouseEventKind::Moved, rect.x, rect.y)]);
        assert!(moved.repaint && moved.requests.is_empty());
        let after = frame(&mut state);
        assert_eq!(after[(active.x, active.y)], before[(active.x, active.y)]);
        assert_eq!(
            after[(rect.right() - 1, rect.y)].bg,
            state.config.palette.active_row_bg
        );
        state.handle_raw_events(vec![click(MouseEventKind::Moved, 0, 0)]);
        let left = frame(&mut state);
        assert_eq!(left[(rect.x, rect.y)], before[(rect.x, rect.y)]);
    }
    state.notes.visible = true;
    let shown = frame(&mut state);
    let launcher = state.hits.notes_launcher;
    assert_eq!(
        shown[(launcher.x, launcher.y)].bg,
        state.config.palette.accent
    );
    state.handle_raw_events(vec![click(MouseEventKind::Moved, launcher.x, launcher.y)]);
    let hover = frame(&mut state);
    assert_eq!(
        hover[(launcher.x, launcher.y)].bg,
        state.config.palette.accent
    );
    assert!(hover[(launcher.x, launcher.y)]
        .modifier
        .contains(Modifier::UNDERLINED));
}

#[test]
fn native_files_tree_drag_requires_real_release_on_original_focused_pane() {
    use crate::protocol::{ClientMouseButton, ClientMouseKind, ClientMousePosition};

    for case in [
        "ok",
        "no motion",
        "lost release",
        "focus lost",
        "generation",
        "resize",
        "other pane",
        "other endpoint",
    ] {
        let mut state = open_dock();
        state.active_snapshot_generation = Some(7);
        state.pane_surface_generation = Some(7);
        let area = state.hits.dock_surface;
        let pane = state.hits.panes[0].inner_rect;
        let frame = state.dock_frame.take().unwrap().frame;
        state.set_remote_dock_frame(Some(frame), false, None, false);
        state.set_dock_file_rows(2..10);
        let left = MouseButton::Left;
        let mut events = vec![click(MouseEventKind::Down(left), area.x + 3, area.y + 2)];
        if case != "no motion" {
            events.push(click(MouseEventKind::Drag(left), pane.x, pane.y));
        }
        let start = state.handle_raw_events(events);
        assert!(
            start.requests.is_empty(),
            "{case} press: {:?}",
            start.requests
        );
        let gesture = state.dock_mouse_gesture.as_ref().expect("captured press");
        assert!(gesture.native_tree, "{case}");
        assert_eq!(gesture.tree_target, Some(("pane_1".into(), pane)), "{case}");
        match case {
            "generation" => state.active_snapshot_generation = Some(8),
            "resize" => state.hits.dock_surface.width -= 1,
            "other pane" => state.hits.panes[0].pane_id = "pane_2".into(),
            "other endpoint" => {
                let id =
                    crate::client::endpoint::ProfileId::parse("0123456789abcdef0123456789abcdef")
                        .unwrap();
                state.active_endpoint_id = ClientEndpointId::Ssh(id);
            }
            _ => {}
        }
        if case == "lost release" {
            let motion =
                state.handle_raw_events(vec![click(MouseEventKind::Moved, pane.x, pane.y)]);
            assert!(motion.dock_events.is_empty() && motion.requests.is_empty());
            assert!(state.file_drop_cue().is_none());
        }
        let end = state.handle_raw_events(vec![if case == "focus lost" {
            RawInputEvent::OuterFocusLost
        } else {
            click(MouseEventKind::Up(left), pane.x, pane.y)
        }]);
        // Focus loss notifies the shell. Its synthetic mouse-up belongs only to the dock.
        if case == "focus lost" {
            assert!(end.repaint, "focus loss must clear the drag cue");
            assert_eq!(
                end.requests.as_slice(),
                &[ClientMessage::ClientShellFocus { focused: false }],
                "{case}"
            );
        } else {
            assert!(
                end.requests.is_empty(),
                "{case} release: {:?}",
                end.requests
            );
        }
        assert!(state.dock_mouse_gesture.is_none(), "{case}");
        let [(
            id,
            ClientPaneInputEvent::Mouse {
                kind: ClientMouseKind::Up(ClientMouseButton::Left),
                position,
                geometry: None,
                ..
            },
        )] = end.dock_events.as_slice()
        else {
            panic!("{case} unexpected dock events: {:?}", end.dock_events);
        };
        assert_eq!(id, "instance-a", "{case}");
        let expected = if case == "ok" {
            ClientShellState::FILES_PANE_DROP
        } else {
            ClientMousePosition::Cell {
                column: u16::MAX,
                row: u16::MAX,
            }
        };
        assert_eq!(*position, expected, "{case}");
    }
}

#[test]
fn workspace_files_selection_binds_marks_and_anchor_to_connection_pane_and_root() {
    use crate::client::remote_browser::RemoteBrowser;
    use crate::protocol::files::{Data, Item};

    let mut state = open_dock();
    let mut browser = RemoteBrowser::default();
    let mut revision = 1;
    let reconcile = |browser: &mut RemoteBrowser, state: &mut ClientShellState| {
        browser.reconcile(
            state,
            (106, 30),
            [true, true, false, false],
            &mut ClientShellInput::default(),
        );
    };
    let mut visit = |browser: &mut RemoteBrowser,
                     state: &mut ClientShellState,
                     generation,
                     pane: &str,
                     root: &str| {
        revision += 1;
        let mut next = snapshot();
        next.revision = revision;
        next.focused_pane_id = Some(pane.into());
        next.panes[0].focused = pane == "pane_1";
        let mut other = next.panes[0].clone();
        other.pane_id = "pane_2".into();
        other.focused = pane == "pane_2";
        next.panes.push(other);
        let away = pane == "pane_3";
        let mut workspace = next.workspaces[0].clone();
        workspace.workspace_id = "ws_2".into();
        workspace.active_tab_id = "tab_2".into();
        workspace.focused = away;
        next.workspaces[0].focused = !away;
        next.workspaces.push(workspace);
        let mut tab = next.tabs[0].clone();
        tab.tab_id = "tab_2".into();
        tab.workspace_id = "ws_2".into();
        tab.focused = away;
        next.tabs[0].focused = !away;
        next.tabs.push(tab);
        let mut third = next.panes[0].clone();
        third.workspace_id = "ws_2".into();
        third.tab_id = "tab_2".into();
        third.pane_id = "pane_3".into();
        third.focused = away;
        next.panes.push(third);
        if away {
            next.focused_workspace_id = Some("ws_2".into());
            next.focused_tab_id = Some("tab_2".into());
        }
        state.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            generation,
            Box::new(next),
        );
        browser.reset(false);
        reconcile(browser, state);
        browser.resume_root(false, root.into(), true);
        let list = browser.next_query().unwrap();
        browser.receive(
            list,
            Ok(Data::List {
                items: ["a", "b", "c"]
                    .into_iter()
                    .map(|path| Item {
                        path: path.into(),
                        dir: false,
                    })
                    .collect(),
                more: false,
            }),
        );
        reconcile(browser, state);
    };
    let select = |browser: &mut RemoteBrowser, state: &mut ClientShellState, row, modifiers| {
        browser.input(vec![(
            "remote-workspace".into(),
            ClientPaneInputEvent::Mouse {
                kind: crate::protocol::ClientMouseKind::Down(
                    crate::protocol::ClientMouseButton::Left,
                ),
                position: crate::protocol::ClientMousePosition::Cell { column: 3, row },
                geometry: None,
                modifiers,
                lines: 1,
            },
        )]);
        reconcile(browser, state);
    };
    let marks = |state: &ClientShellState| {
        frame_rows(state.remote_dock.as_ref().unwrap())[2..5]
            .iter()
            .map(|row| row.starts_with('■'))
            .collect::<Vec<_>>()
    };
    visit(&mut browser, &mut state, 1, "pane_1", "/same");
    select(&mut browser, &mut state, 2, KeyModifiers::CONTROL.bits());
    browser.resume_root(false, String::new(), true);
    visit(&mut browser, &mut state, 1, "pane_3", "/away");
    assert_eq!(marks(&state), [false, false, false]);
    visit(&mut browser, &mut state, 1, "pane_1", "/same");
    assert_eq!(marks(&state), [true, false, false]);
    visit(&mut browser, &mut state, 1, "pane_2", "/same");
    assert_eq!(marks(&state), [false, false, false]);
    select(&mut browser, &mut state, 3, KeyModifiers::CONTROL.bits());
    visit(&mut browser, &mut state, 1, "pane_1", "/same");
    assert_eq!(marks(&state), [true, false, false]);
    select(&mut browser, &mut state, 4, KeyModifiers::SHIFT.bits());
    assert_eq!(marks(&state), [true, true, true]);
    visit(&mut browser, &mut state, 1, "pane_2", "/same");
    assert_eq!(marks(&state), [false, true, false]);
    visit(&mut browser, &mut state, 1, "pane_1", "/different");
    assert_eq!(marks(&state), [false, false, false]);
    visit(&mut browser, &mut state, 1, "pane_1", "/same");
    assert_eq!(marks(&state), [false, false, false]);
    visit(&mut browser, &mut state, 2, "pane_2", "/same");
    assert_eq!(marks(&state), [false, false, false]);
}

fn reader_key(code: KeyCode) -> RawInputEvent {
    RawInputEvent::Key(crate::input::TerminalKey::new(code, KeyModifiers::empty()))
}

fn reader_ctrl(c: char) -> RawInputEvent {
    RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Char(c),
        KeyModifiers::CONTROL,
    ))
}

fn reader_input(state: &mut ClientShellState, events: Vec<RawInputEvent>) {
    let outcome = state.handle_raw_events(events);
    assert!(outcome.requests.is_empty());
    assert!(outcome.dock_events.is_empty());
    assert!(outcome.actions.is_empty());
}

fn edit_document(state: &mut ClientShellState) {
    state.compose(106, 30).unwrap();
    let pane = state.layout(106, 30).pane_surface;
    reader_input(
        state,
        vec![
            click(
                MouseEventKind::Down(MouseButton::Left),
                pane.x + 2,
                pane.bottom() - 1,
            ),
            click(
                MouseEventKind::Up(MouseButton::Left),
                pane.x + 2,
                pane.bottom() - 1,
            ),
        ],
    );
}

#[test]
fn file_preview_routes_selection_across_dock_and_cancels_capture_on_focus_loss() {
    let mut state = open_dock();
    state.show_remote_text("x".into(), "one\r\n二\nthree".into(), 1);
    state.compose(106, 30).unwrap();
    let layout = state.layout(106, 30);
    let pane = layout.pane_surface;
    let dock = layout.dock_surface;
    let left = MouseButton::Left;
    reader_input(
        &mut state,
        vec![
            click(MouseEventKind::Down(left), pane.x + 1, pane.y + 2),
            click(MouseEventKind::Drag(left), dock.x, pane.y + 1),
            click(MouseEventKind::Up(left), dock.x, pane.y + 1),
        ],
    );
    assert_eq!(state.reader_route.clipboard.as_deref(), Some("one\r\n二\n"));
    assert!(state.preview_release.is_none());
    reader_input(
        &mut state,
        vec![
            reader_ctrl('f'),
            RawInputEvent::Paste("three".into()),
            reader_key(KeyCode::Esc),
            click(MouseEventKind::Down(left), pane.x + 1, pane.y + 3),
        ],
    );
    assert!(state.file_preview.as_ref().unwrap().captured());
    state.handle_raw_events(vec![RawInputEvent::OuterFocusLost]);
    assert!(!state.file_preview.as_ref().unwrap().captured());
    reader_input(
        &mut state,
        vec![click(MouseEventKind::Up(left), dock.x, dock.y)],
    );
    assert_eq!(state.reader_route.clipboard.as_deref(), Some("one\r\n二\n"));
    state.handle_raw_events(vec![RawInputEvent::OuterFocusGained]);
    reader_input(&mut state, vec![reader_key(KeyCode::Esc)]);
    assert!(state.file_preview.is_some());
    reader_input(&mut state, vec![reader_key(KeyCode::Esc)]);
    assert!(state.file_preview.is_none());
}

#[test]
fn file_preview_routes_commits_cut_paste_and_serial_versioned_saves() {
    let mut state = open_dock();
    state
        .open_document(
            "label".into(),
            "one\r\n界e\u{301}!".as_bytes().to_vec(),
            "opaque source".into(),
            "v1".into(),
            2,
            3,
        )
        .unwrap();
    edit_document(&mut state);
    reader_input(
        &mut state,
        vec![
            RawInputEvent::Text(crate::input::TextCommit::new("字")),
            RawInputEvent::Paste("x".into()),
            reader_ctrl('a'),
            reader_ctrl('x'),
            reader_ctrl('v'),
            reader_ctrl('s'),
            reader_ctrl('s'),
            reader_key(KeyCode::Esc),
        ],
    );
    let bytes = "one\r\n界e\u{301}字x!".as_bytes().to_vec();
    assert_eq!(
        state.take_document_save(),
        Some(("opaque source".into(), "v1".into(), bytes.clone()))
    );
    assert!(state.take_document_save().is_none());
    state.clear_file_preview();
    state.show_remote_text("late".into(), "other".into(), 1);
    state.finish_document_save(Err("Disconnected".into()));
    assert!(state.document_dirty());
    reader_input(&mut state, vec![reader_ctrl('s')]);
    assert_eq!(state.take_document_save().unwrap().2, bytes);
    state.finish_document_save(Ok("v2".into()));
    assert!(!state.document_dirty());
    let z = crate::input::TerminalKey::new(KeyCode::Char('z'), KeyModifiers::empty());
    reader_input(
        &mut state,
        vec![
            reader_ctrl('g'),
            RawInputEvent::Paste("1:1".into()),
            reader_key(KeyCode::Enter),
            RawInputEvent::Key(z.clone()),
            RawInputEvent::Key(z.clone().with_kind(KeyEventKind::Repeat)),
            RawInputEvent::Key(z.with_kind(KeyEventKind::Release)),
            reader_ctrl('s'),
        ],
    );
    let (_, version, updated) = state.take_document_save().unwrap();
    assert_eq!(version, "v2");
    assert_eq!(updated, [b"zz".as_slice(), &bytes].concat());
}

#[test]
fn file_preview_switch_cancel_failed_save_discard_and_save_before_close() {
    let mut state = open_dock();
    let open = |state: &mut ClientShellState, name: &str| {
        state
            .open_document(name.into(), vec![], name.into(), "1".into(), 1, 1)
            .unwrap();
    };
    open(&mut state, "first");
    edit_document(&mut state);
    reader_input(&mut state, vec![RawInputEvent::Paste("keep".into())]);
    open(&mut state, "second");
    // A queued key before first paint is not a decision to discard.
    reader_input(&mut state, vec![reader_key(KeyCode::Char('d'))]);
    assert!(state.document_dirty());
    let frame = state.compose(106, 30).unwrap();
    assert!(frame_rows(&frame.frame).join("\n").contains("Discard"));
    reader_input(&mut state, vec![reader_key(KeyCode::Esc)]);
    assert!(state.document_dirty());
    open(&mut state, "third");
    reader_input(&mut state, vec![reader_ctrl('s')]);
    assert_eq!(state.take_document_save().unwrap().2, b"keep");
    state.finish_document_save(Err("Conflict".into()));
    assert!(state.document_dirty());
    open(&mut state, "fourth");
    state.compose(106, 30).unwrap();
    reader_input(&mut state, vec![reader_key(KeyCode::Char('d'))]);
    assert!(!state.document_dirty());
    edit_document(&mut state);
    reader_input(
        &mut state,
        vec![
            RawInputEvent::Paste("new".into()),
            reader_key(KeyCode::Esc),
            reader_ctrl('s'),
        ],
    );
    assert_eq!(
        state.take_document_save(),
        Some(("fourth".into(), "1".into(), b"new".to_vec()))
    );
    state.finish_document_save(Ok("2".into()));
    assert!(state.file_preview.is_none() && !state.dock_is_focused());
}

#[test]
fn file_preview_bounds_raw_bytes_and_does_not_replay_a_save_on_context_change() {
    let mut state = open_dock();
    let open = |state: &mut ClientShellState, size| {
        state.open_document(
            "text".into(),
            vec![b'a'; size],
            "source".into(),
            "base".into(),
            1,
            1,
        )
    };
    open(&mut state, 64 * 1024).unwrap();
    edit_document(&mut state);
    reader_input(
        &mut state,
        vec![RawInputEvent::Paste("x".into()), reader_ctrl('s')],
    );
    assert!(state.document_dirty());
    assert!(state.take_document_save().is_none());
    assert!(open(&mut state, 64 * 1024 + 1).is_err());
    reader_input(
        &mut state,
        vec![reader_key(KeyCode::Delete), reader_ctrl('s')],
    );
    let (_, version, bytes) = state.take_document_save().unwrap();
    assert_eq!(version, "base");
    assert_eq!(bytes.len(), 64 * 1024);
    assert_eq!(bytes[0], b'x');
    state.reset_endpoint_projection();
    assert!(state.document_dirty());
    assert!(state.take_document_save().is_none());
    state.finish_document_save(Err("Unknown result".into()));
    assert!(state.document_dirty());
    state.finish_document_save(Ok("stale".into()));
    assert!(state.document_dirty());
}

#[test]
fn workspace_local_copy_paste_follows_focus_without_stealing_terminal_input() {
    let mut state = open_dock();
    let frame = state.dock_frame.take().unwrap().frame;
    state.set_remote_dock_frame(Some(frame), false, None, false);
    let paste = || RawInputEvent::Paste("'/tmp/中文 file' ".into());
    state.set_dock_focused(false, &mut ClientShellInput::default());
    let input = state.handle_raw_events(vec![paste()]);
    assert!(input.dock_events.is_empty());
    assert!(matches!(
        input.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { events, .. }]
            if matches!(events.as_slice(), [ClientPaneInputEvent::Paste(text)] if text == "'/tmp/中文 file' ")
    ));
    state.set_dock_focused(true, &mut ClientShellInput::default());
    let input = state.handle_raw_events(vec![paste()]);
    assert!(matches!(
        input.dock_events.as_slice(),
        [(_, ClientPaneInputEvent::Paste(text))] if text == "'/tmp/中文 file' "
    ));
}

#[test]
fn editor_drop_central_release_opens_checked_files_in_order_without_terminal_input() {
    use crate::client::remote_browser::RemoteBrowser;
    use crate::protocol::files::{Data, Item, Query};
    let mut state = open_dock();
    state.active_snapshot_generation = Some(7);
    state.pane_surface_generation = Some(7);
    let size = state.surface_size(106, 30);
    let mut frame = surface();
    let bounds = Rect::new(0, 0, size.cols, size.rows);
    frame.frame = FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(bounds), None, &[]);
    frame.panes[0].rect = bounds.into();
    frame.panes[0].inner_rect = bounds.into();
    frame.surface_revision += 1;
    state.set_pane_surface(frame);
    state.pane_surface_generation = Some(7);
    state.compose(106, 30).expect("full terminal bounds");
    let mut browser = RemoteBrowser::default();
    let reconcile = |b: &mut RemoteBrowser, s: &mut ClientShellState| {
        b.reconcile(
            s,
            (106, 30),
            [true, true, false, false],
            &mut ClientShellInput::default(),
        );
    };
    browser.reset(false);
    reconcile(&mut browser, &mut state);
    browser.resume_root(false, "/repo".into(), true);
    let list = browser.next_query().unwrap();
    browser.receive(
        list,
        Ok(Data::List {
            items: ["a.rs", "b.rs", "c.rs"]
                .into_iter()
                .map(|path| Item {
                    path: path.into(),
                    dir: false,
                })
                .collect(),
            more: false,
        }),
    );
    reconcile(&mut browser, &mut state);
    let area = state.hits.dock_surface;
    let pane = state.hits.panes[0].inner_rect;
    let left = MouseButton::Left;
    let x = pane.x + pane.width / 2;
    let y = pane.y + pane.height / 2;

    // The cue follows the drag, including cancellation without a mouse-up.
    // Reconcile after each event, as the native browser owns the selection.
    let drag = state.handle_raw_events(vec![
        click(MouseEventKind::Down(left), area.x + 3, area.y + 2),
        click(MouseEventKind::Drag(left), x, y),
    ]);
    assert!(drag.repaint);
    browser.input(drag.dock_events);
    let mut drag_reconcile = ClientShellInput::default();
    browser.reconcile(
        &mut state,
        (106, 30),
        [true, true, false, false],
        &mut drag_reconcile,
    );
    assert!(drag_reconcile.repaint);
    assert!(state.file_drop_cue().is_some());
    assert!(frame_rows(&state.compose(106, 30).unwrap().frame)
        .join("\n")
        .contains("Open beside"));
    let away = state.handle_raw_events(vec![click(
        MouseEventKind::Drag(left),
        area.x + 3,
        area.y + 2,
    )]);
    assert!(away.repaint);
    browser.input(away.dock_events);
    reconcile(&mut browser, &mut state);
    assert!(state.file_drop_cue().is_none());
    assert!(!frame_rows(&state.compose(106, 30).unwrap().frame)
        .join("\n")
        .contains("Open beside"));
    let back = state.handle_raw_events(vec![click(MouseEventKind::Drag(left), x, y)]);
    browser.input(back.dock_events);
    reconcile(&mut browser, &mut state);
    assert!(state.file_drop_cue().is_some());
    let lost_release = state.handle_raw_events(vec![click(MouseEventKind::Moved, x, y)]);
    assert!(lost_release.repaint);
    browser.input(lost_release.dock_events);
    reconcile(&mut browser, &mut state);
    assert!(state.file_drop_cue().is_none());
    assert!(state.file_drop_target.is_none());
    assert!(!browser.editor_batch_due(std::time::Instant::now()));
    assert!(browser.take_path_action().is_none() && browser.take_path_batch().is_none());

    // A motion report with missing button bits must not synthesize a release.
    let resumed = state.handle_raw_events(vec![click(MouseEventKind::Drag(left), x, y)]);
    browser.input(resumed.dock_events);
    reconcile(&mut browser, &mut state);
    assert!(state.file_drop_cue().is_some());
    let nearby = state.handle_raw_events(vec![click(MouseEventKind::Drag(left), x + 1, y)]);
    assert!(nearby.dock_events.is_empty());
    let edge = state.handle_raw_events(vec![click(MouseEventKind::Drag(left), pane.x, y)]);
    assert!(edge.repaint);
    let ambiguous = state.handle_raw_events(vec![
        click(MouseEventKind::Moved, x, y),
        click(MouseEventKind::Up(left), x, y),
    ]);
    browser.input(ambiguous.dock_events);
    reconcile(&mut browser, &mut state);
    assert!(state.dock_mouse_gesture.is_none() && state.file_drop_target.is_none());
    assert!(!browser.editor_batch_due(std::time::Instant::now()));
    assert!(browser.take_path_action().is_none() && browser.take_path_batch().is_none());

    // Esc cancels the browser selection even when no release follows.
    let drag = state.handle_raw_events(vec![
        click(MouseEventKind::Down(left), area.x + 3, area.y + 2),
        click(MouseEventKind::Drag(left), x, y),
    ]);
    browser.input(drag.dock_events);
    reconcile(&mut browser, &mut state);
    assert!(state.file_drop_cue().is_some());
    let escape = state.handle_raw_events(vec![reader_key(KeyCode::Esc)]);
    browser.input(escape.dock_events);
    let mut cancelled = ClientShellInput::default();
    browser.reconcile(
        &mut state,
        (106, 30),
        [true, true, false, false],
        &mut cancelled,
    );
    assert!(cancelled.repaint);
    assert!(state.file_drop_cue().is_none());
    assert!(state.dock_mouse_gesture.is_none());

    let result = state.handle_raw_events(vec![
        click(MouseEventKind::Down(left), area.x, area.y + 4),
        click(MouseEventKind::Up(left), area.x, area.y + 4),
        click(MouseEventKind::Down(left), area.x, area.y + 2),
        click(MouseEventKind::Up(left), area.x, area.y + 2),
        click(MouseEventKind::Down(left), area.x + 3, area.y + 4),
        click(MouseEventKind::Drag(left), x, y),
        click(MouseEventKind::Up(left), x, y),
    ]);
    assert!(result.requests.is_empty());
    assert!(
        state.file_drop_target.is_some(),
        "expected editor hit with pane {pane:?}"
    );
    browser.input(result.dock_events);
    reconcile(&mut browser, &mut state);
    for path in ["a.rs", "c.rs"] {
        assert!(browser.take_path_action().is_none() && browser.take_path_batch().is_none());
        let query = browser.next_query().unwrap();
        assert_eq!(query, Query::Read { path: path.into() });
        browser.receive(
            query,
            Ok(Data::Text {
                lines: vec![path.into()],
                truncated: false,
            }),
        );
        reconcile(&mut browser, &mut state);
        reconcile(&mut browser, &mut state);
    }
    assert_eq!(state.notes.files.titles(&ClientEndpointId::Local).len(), 2);
    assert!(!browser.editor_batch_due(std::time::Instant::now()));

    // After the split, drop the first file onto the second tab's editor.
    // It must activate the existing view without waiting for another read.
    let size = state.surface_size(106, 30);
    let bounds = Rect::new(0, 0, size.cols, size.rows);
    let mut frame = surface();
    frame.frame = FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(bounds), None, &[]);
    frame.panes[0].rect = bounds.into();
    frame.panes[0].inner_rect = bounds.into();
    frame.surface_revision += 2;
    state.set_pane_surface(frame);
    state.compose(106, 30).unwrap();
    let endpoint = ClientEndpointId::Local;
    let first = state.panel_files_id_at(&endpoint, 0).unwrap();
    assert_ne!(state.last_editor_id(), Some(first));
    let (editor, _) = state.editor_drop_region((pane.right() - 2, y)).unwrap();
    let dest = editor.x + editor.width / 2;
    let outside = editor.x;
    let cancel = state.handle_raw_events(vec![
        click(MouseEventKind::Down(left), area.x + 3, area.y + 2),
        click(MouseEventKind::Drag(left), outside, y),
    ]);
    browser.input(cancel.dock_events);
    reconcile(&mut browser, &mut state);
    let text = frame_rows(&state.compose(106, 30).unwrap().frame).join("\n");
    assert!(text.contains("Outside: cancel"), "{text}");
    let release = state.handle_raw_events(vec![click(MouseEventKind::Up(left), outside, y)]);
    assert!(release.requests.is_empty());
    browser.input(release.dock_events);
    reconcile(&mut browser, &mut state);
    assert_ne!(state.last_editor_id(), Some(first));
    assert!(browser.take_path_action().is_none() && browser.take_path_batch().is_none());
    let start = state.handle_raw_events(vec![click(
        MouseEventKind::Down(left),
        area.x + 3,
        area.y + 2,
    )]);
    browser.input(start.dock_events);
    reconcile(&mut browser, &mut state);
    // Hold the same press while crossing the divider repeatedly. A frame may
    // change its cue but must not activate the tab or insert anything yet.
    let terminal = state.hits.panes[0].inner_rect;
    let middle = terminal.x + terminal.width / 2;
    for (column, expected, absent) in [
        (dest, "Open here", "Open beside"),
        (outside, "Outside: cancel", "Open beside"),
        (middle, "Open beside", "Open here"),
        (dest, "Open here", "Open beside"),
    ] {
        let motion = state.handle_raw_events(vec![click(MouseEventKind::Drag(left), column, y)]);
        assert!(motion.requests.is_empty() && motion.repaint);
        browser.input(motion.dock_events);
        reconcile(&mut browser, &mut state);
        let text = frame_rows(&state.compose(106, 30).unwrap().frame).join("\n");
        assert!(text.contains(expected) && !text.contains(absent), "{text}");
        assert_ne!(state.last_editor_id(), Some(first));
        assert!(state.file_drop_target.is_none());
        assert!(browser.take_path_action().is_none() && browser.take_path_batch().is_none());
    }
    let result = state.handle_raw_events(vec![click(MouseEventKind::Up(left), dest, y)]);
    assert!(result.requests.is_empty());
    browser.input(result.dock_events);
    reconcile(&mut browser, &mut state);
    assert_eq!(state.last_editor_id(), Some(first));
    assert_eq!(state.notes.files.titles(&endpoint).len(), 2);
    assert!(!browser.editor_batch_due(std::time::Instant::now()));
    // The same browser drag outside the center inserts only path text in
    // a writable reader. No read request or terminal paste is needed.
    state
        .open_document(
            "draft".into(),
            b"hello".to_vec(),
            "draft".into(),
            "v1".into(),
            1,
            1,
        )
        .unwrap();
    let draft = state.last_editor_id().unwrap();
    let preview = state
        .panel_files_preview_by_id_mut(&endpoint, draft)
        .unwrap();
    let mode = Rect::new(0, 0, 96, 12);
    for kind in [MouseEventKind::Down(left), MouseEventKind::Up(left)] {
        let RawInputEvent::Mouse(event) = click(kind, 2, mode.bottom() - 1) else {
            unreachable!()
        };
        let _ = preview.mouse(mode, event, 3);
    }
    assert!(preview.document_text_mutations_available());
    state.compose(106, 30).unwrap();
    let row = editor.y + 2;
    browser.copy_token = Some(42);
    let drag_to_document = |state: &mut ClientShellState| {
        state.handle_raw_events(vec![
            click(MouseEventKind::Down(left), area.x + 3, area.y + 3),
            click(MouseEventKind::Drag(left), dest, row),
            click(MouseEventKind::Up(left), dest, row),
        ])
    };
    let stale = drag_to_document(&mut state);
    assert!(state.file_drop_target.is_some());
    browser.input(stale.dock_events);
    state.active_snapshot_generation = Some(8);
    assert!(!state.accept_text_drop("stale"));
    state.active_snapshot_generation = Some(7);
    let result = drag_to_document(&mut state);
    assert!(result.requests.is_empty());
    assert!(state.file_drop_target.is_some());
    browser.input(result.dock_events);
    reconcile(&mut browser, &mut state);
    assert_eq!(
        state
            .panel_files_preview_by_id(&endpoint, draft)
            .unwrap()
            .file_text(),
        Some("hello/repo/b.rs")
    );
    assert!(state.editor_focused() && !state.dock_is_focused());
    assert!(browser.take_path_action().is_none() && browser.take_path_batch().is_none());
    assert!(!browser.editor_batch_due(std::time::Instant::now()));
}
