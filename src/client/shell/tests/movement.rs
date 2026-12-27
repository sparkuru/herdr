use super::*;
use crate::api::schema::{Method, PoolMember, ResponseResult};

const TERMINAL: &str = "term_123456789abcdef0123456789abcdef0123456789abcdef0";

fn setup() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let mut s = snapshot();
    s.agents.push(agent("review", AgentStatus::Working, 1));
    let mut ws = s.workspaces[0].clone();
    ws.workspace_id = "ws_2".into();
    ws.number = 2;
    ws.label = "destination".into();
    ws.focused = false;
    ws.active_tab_id = "tab_2".into();
    s.workspaces.push(ws);
    let mut tab = s.tabs[0].clone();
    tab.workspace_id = "ws_2".into();
    tab.tab_id = "tab_2".into();
    tab.focused = false;
    s.tabs.push(tab);
    state.set_snapshot(Box::new(s));
    state.set_pane_surface(surface());
    state.set_endpoint_methods(Some(vec![
        "agent.background.v1".into(),
        "agent.pool.v1".into(),
        "agent.attach.v1".into(),
        "pane.relocate.v1".into(),
        "tab.move.v1".into(),
    ]));
    state.sections.receive_pool(Some(vec![PoolMember {
        terminal_id: TERMINAL.into(),
        origin_workspace: None,
        origin_tab: None,
        cwd: None,
        agent: Some("review".into()),
        agent_status: AgentStatus::Working,
        status_source: "hook".into(),
        observed_at_ms: None,
    }]));
    state.compose(110, 36).unwrap();
    state
}

fn mouse(kind: MouseEventKind, r: Rect) -> RawInputEvent {
    assert!(!r.is_empty());
    RawInputEvent::Mouse(MouseEvent {
        kind,
        column: r.x + u16::from(r.width > 1),
        row: r.y,
        modifiers: KeyModifiers::NONE,
    })
}

fn begin(state: &mut ClientShellState, from: Rect, to: Rect) {
    let input = state.handle_raw_events(vec![
        mouse(MouseEventKind::Down(MouseButton::Left), from),
        mouse(MouseEventKind::Drag(MouseButton::Left), to),
    ]);
    assert!(input.actions.is_empty() && input.requests.is_empty());
}

fn release(state: &mut ClientShellState, to: Rect) -> Vec<ClientShellAction> {
    let input = state.handle_raw_events(vec![mouse(MouseEventKind::Up(MouseButton::Left), to)]);
    assert!(input.requests.is_empty());
    assert!(state.movement_highlight().is_none());
    input.actions
}

#[test]
fn movement_routes_agent_and_whole_tab_to_the_highlighted_workspace() {
    for tab in [false, true] {
        for new in [false, true] {
            let mut state = setup();
            let from = if tab {
                state.hits.tabs[0].0
            } else {
                state.hits.agents[0].0
            };
            let to = if new {
                state.hits.new_workspace
            } else {
                state.hits.workspaces[1].rect
            };
            let expected = if new { "new" } else { "ws_2" };
            begin(&mut state, from, to);
            assert_eq!(state.movement_highlight(), Some(to));
            let buffer = state.compose(110, 36).unwrap().to_ratatui_buffer().unwrap();
            assert_eq!(
                buffer[(to.x + 1, to.y)].bg,
                state.config.palette.active_row_bg
            );
            let actions = release(&mut state, to);
            let [ClientShellAction::Endpoint { request, .. }] = actions.as_slice() else {
                panic!()
            };
            match &request.method {
                Method::TabMoveV1(p) if tab => {
                    assert_eq!(p.tab_id, "tab_1");
                    assert_eq!(p.workspace_id, expected);
                }
                Method::PaneRelocate(p) if !tab => {
                    assert_eq!(p.pane_id, "pane_1");
                    assert_eq!(p.workspace_id, expected);
                }
                _ => panic!("unexpected movement method"),
            }
        }
    }
}

#[test]
fn movement_background_refreshes_after_success_and_attach_uses_full_id() {
    let mut state = setup();
    state.sections.refresh = false;
    let agent = state.hits.agents[0].0;
    let background = state.hits.sections.headings[sections::BACKGROUND];
    begin(&mut state, agent, background);
    assert_eq!(
        state.movement_highlight(),
        Some(state.hits.background_zone())
    );
    let actions = release(&mut state, background);
    let [ClientShellAction::Endpoint { request, .. }] = actions.as_slice() else {
        panic!()
    };
    assert!(matches!(&request.method, Method::AgentBackground(p) if p.pane_id == "pane_1"));
    assert!(!state.sections.refresh);
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(ResponseResult::AgentBackground {
            terminal_id: TERMINAL.into(),
        }),
    );
    assert!(state.sections.refresh);
    let row = state.hits.sections.rows[0].0;
    let ws = state.hits.workspaces[1].rect;
    begin(&mut state, row, ws);
    assert_eq!(state.movement_highlight(), Some(ws));
    assert!(matches!(release(&mut state, ws).as_slice(),
        [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, Method::AgentAttach(p)
            if p.terminal_id == TERMINAL && p.workspace_id == "ws_2")));
}

#[test]
fn movement_rejects_stale_identity_changed_row_missing_method_and_escape() {
    for tab in [false, true] {
        for case in 0..7 {
            let mut state = setup();
            let from = if tab {
                state.hits.tabs[0].0
            } else {
                state.hits.agents[0].0
            };
            let to = state.hits.workspaces[1].rect;
            begin(&mut state, from, to);
            assert_eq!(state.movement_highlight(), Some(to));
            match case {
                0 => state.endpoints[0].snapshot_generation = Some(99),
                1 => state.endpoints[0].snapshot.as_mut().unwrap().boot_id = "replacement".into(),
                2 => state.set_endpoint_methods(Some(vec![])),
                3 => {
                    state.hits.workspaces[1].endpoint_id =
                        ClientEndpointId::Ssh(remote_profile().id)
                }
                4 => state.hits.workspaces[1].workspace_id = "ws_1".into(),
                5 => {
                    let input = state.handle_raw_events(vec![RawInputEvent::Key(
                        crate::input::TerminalKey::new(KeyCode::Esc, KeyModifiers::NONE),
                    )]);
                    assert!(input.requests.is_empty() && input.actions.is_empty());
                }
                _ => state.hits.sidebar_divider.height += 1,
            }
            assert!(release(&mut state, to).is_empty());
        }
    }
}

#[test]
fn movement_cancels_on_original_space_or_blank_and_does_not_reuse_last_hover() {
    let mut state = setup();
    for from in [state.hits.tabs[0].0, state.hits.agents[0].0] {
        for to in [
            state.hits.workspaces[0].rect,
            state.hits.sections.headings[sections::SPACES],
        ] {
            let valid = state.hits.workspaces[1].rect;
            begin(&mut state, from, valid);
            assert_eq!(state.movement_highlight(), Some(valid));
            state.handle_raw_events(vec![mouse(MouseEventKind::Drag(MouseButton::Left), to)]);
            assert!(state.movement_highlight().is_none());
            assert!(release(&mut state, to).is_empty());
        }
    }
}

#[test]
fn movement_never_routes_a_foreign_agent_to_a_same_named_local_pane() {
    let (mut state, remote) = state_with_remote();
    let mut s = snapshot();
    s.boot_id = "remote-boot".into();
    s.revision += 1;
    s.agents.push(agent("remote", AgentStatus::Working, 1));
    state.set_endpoint_snapshot(&remote, Box::new(s));
    let mut local = snapshot();
    local.revision += 1;
    local.agents.push(agent("local", AgentStatus::Working, 1));
    let mut local_surface = surface();
    local_surface.projection_revision = local.revision;
    local_surface.surface_revision += 1;
    state.set_snapshot(Box::new(local));
    state.set_pane_surface(local_surface);
    state.set_endpoint_methods(Some(vec![
        "agent.background.v1".into(),
        "agent.pool.v1".into(),
    ]));
    state
        .compose(110, 36)
        .expect("matching local surface and aggregate sidebar");
    let row_for = |id: &ClientEndpointId| {
        state
            .hits
            .endpoint_agents
            .iter()
            .find(|(_, endpoint, pane)| endpoint == id && pane == "pane_1")
            .unwrap_or_else(|| panic!("missing rendered pane_1 for {id:?}"))
            .0
    };
    let row = row_for(&remote);
    let local_row = row_for(&ClientEndpointId::Local);
    assert_ne!(row, local_row);
    let background = state.hits.background_zone();
    begin(&mut state, row, background);
    let source = &state
        .sections
        .press
        .as_ref()
        .expect("captured remote drag")
        .item;
    assert_eq!(source.endpoint, remote);
    assert_eq!(source.id, "pane_1");
    assert!(state.movement_highlight().is_none());
    let frame = state.compose(110, 36).unwrap();
    let text = frame_rows(&frame.frame).join("\n");
    assert!(text.contains("Release to hide"));
    assert!(!text.contains("Release to background"));
    assert!(release(&mut state, background).is_empty());

    // The same drop must be actionable for the local pane with the identical ID.
    begin(&mut state, local_row, background);
    assert_eq!(
        state.movement_highlight(),
        Some(state.hits.background_zone())
    );
    assert!(matches!(release(&mut state, background).as_slice(),
        [ClientShellAction::Endpoint { endpoint_id: ClientEndpointId::Local, request, .. }]
        if matches!(&request.method, Method::AgentBackground(p) if p.pane_id == "pane_1")));
}

fn split_terminal(reporting: bool) -> ClientShellState {
    let mut state = setup();
    let mut s = state.snapshot.as_deref().unwrap().clone();
    s.revision += 1;
    let mut other = s.panes[0].clone();
    other.pane_id = "pane_2".into();
    other.focused = false;
    s.panes.push(other);

    let mut frame = surface();
    frame.projection_revision = s.revision;
    frame.surface_revision += 1;
    frame.frame = FrameData::from_ratatui_buffer_with_hyperlinks(
        &Buffer::with_lines(["LIVE+----+", "PANE|term|"]),
        None,
        &[],
    );
    let mut other = frame.panes[0].clone();
    other.pane_id = "pane_2".into();
    other.focused = false;
    other.mouse_reporting = reporting;
    other.rect = SurfaceRect {
        x: 4,
        y: 0,
        width: 6,
        height: 2,
    };
    other.inner_rect = SurfaceRect {
        x: 5,
        y: 1,
        width: 4,
        height: 1,
    };
    frame.panes.push(other);
    state.set_snapshot(Box::new(s));
    state.set_pane_surface(frame);
    state.compose(110, 36).unwrap();
    state
}

fn alt_down(rect: Rect) -> RawInputEvent {
    RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + 1,
        row: rect.y,
        modifiers: KeyModifiers::ALT,
    })
}

#[test]
fn movement_alt_drag_moves_only_the_unfocused_terminal_in_a_split() {
    for reporting in [false, true] {
        let mut state = split_terminal(reporting);
        let pane = &state.hits.panes[1];
        let from = if reporting {
            pane.rect
        } else {
            pane.inner_rect
        };
        let to = state.hits.workspaces[1].rect;
        let input = state.handle_raw_events(vec![
            alt_down(from),
            mouse(MouseEventKind::Drag(MouseButton::Left), to),
        ]);
        assert!(input.requests.is_empty() && input.actions.is_empty());
        assert!(state.selection.is_none());
        assert_eq!(state.movement_highlight(), Some(to));
        assert!(matches!(release(&mut state, to).as_slice(),
            [ClientShellAction::Endpoint { request, .. }]
            if matches!(&request.method, Method::PaneRelocate(p)
                if p.pane_id == "pane_2" && p.workspace_id == "ws_2")));
    }
}

#[test]
fn movement_preserves_plain_selection_and_alt_reporting_in_terminal_content() {
    let mut state = split_terminal(false);
    let body = state.hits.panes[1].inner_rect;
    state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Left), body)]);
    assert!(state.selection.is_some());
    assert!(state.sections.pane_press.is_none());

    let mut state = split_terminal(true);
    let body = state.hits.panes[1].inner_rect;
    let input = state.handle_raw_events(vec![alt_down(body)]);
    assert!(matches!(input.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { pane_id, events }]
        if pane_id == "pane_2" && matches!(events.as_slice(),
            [ClientPaneInputEvent::Mouse { modifiers, .. }] if *modifiers == KeyModifiers::ALT.bits())));
    assert!(state.sections.pane_press.is_none());
    assert!(state.pane_mouse_gesture.is_some());
}

#[test]
fn movement_alt_drag_rechecks_source_capability_and_cancellation() {
    for case in 0..5 {
        let mut state = split_terminal(false);
        let from = state.hits.panes[1].inner_rect;
        let to = state.hits.new_workspace;
        state.handle_raw_events(vec![
            alt_down(from),
            mouse(MouseEventKind::Drag(MouseButton::Left), to),
        ]);
        assert_eq!(state.movement_highlight(), Some(to));
        match case {
            0 => state.endpoints[0].snapshot_generation = Some(42),
            1 => state.set_endpoint_methods(Some(vec![])),
            2 => state.hits.panes[1].pane_id = "replacement".into(),
            3 => {
                let input = state.handle_raw_events(vec![RawInputEvent::Key(
                    crate::input::TerminalKey::new(KeyCode::Esc, KeyModifiers::NONE),
                )]);
                assert!(input.requests.is_empty() && input.actions.is_empty());
            }
            _ => state.active_endpoint_id = ClientEndpointId::Ssh(remote_profile().id),
        }
        assert!(release(&mut state, to).is_empty());
    }
}

#[test]
fn movement_hidden_agent_follows_only_a_confirmed_current_tab_move() {
    for (changed, stale) in [(false, false), (true, true), (true, false)] {
        let mut state = setup();
        let local = ClientEndpointId::Local;
        state
            .sections
            .prefs
            .set_hidden(&local, sections::AGENTS, "pane_1", true);
        let mut input = ClientShellInput::default();
        assert!(state.relocate_tab("tab_1", "ws_2", &mut input));
        let [ClientShellAction::Endpoint { request, .. }] = input.actions.as_slice() else {
            panic!("expected tab move");
        };
        if stale {
            state.active_snapshot_generation = Some(99);
        }
        let result = ResponseResult::Relocated {
            changed,
            workspace_id: "ws_2".into(),
            tab_id: "tab_3".into(),
            pane_id: "pane_4".into(),
            pane_ids: std::collections::BTreeMap::from([
                ("pane_1".into(), "pane_5".into()),
                ("pane_2".into(), "pane_4".into()),
            ]),
        };
        state.handle_endpoint_result("boot-1", &request.id, Ok(result));
        let hidden = |id| state.sections.prefs.hidden(&local, sections::AGENTS, id);
        assert_eq!(hidden("pane_5"), changed && !stale);
        assert_eq!(hidden("pane_1"), !changed || stale);
        assert!(!hidden("pane_4"));
    }
}

#[test]
fn movement_alt_drag_respects_background_only_capability() {
    let mut state = split_terminal(false);
    state.set_endpoint_methods(Some(vec![
        "agent.background.v1".into(),
        "agent.pool.v1".into(),
    ]));
    state.compose(110, 36).unwrap();
    let from = state.hits.panes[1].inner_rect;
    let ws = state.hits.workspaces[1].rect;
    let background = state.hits.background_zone();
    let input = state.handle_raw_events(vec![
        alt_down(from),
        mouse(MouseEventKind::Drag(MouseButton::Left), ws),
    ]);
    assert!(input.actions.is_empty() && input.requests.is_empty());
    assert!(state.movement_highlight().is_none());
    state.handle_raw_events(vec![mouse(
        MouseEventKind::Drag(MouseButton::Left),
        background,
    )]);
    assert_eq!(state.movement_highlight(), Some(background));
    assert!(matches!(release(&mut state, background).as_slice(),
        [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, Method::AgentBackground(p) if p.pane_id == "pane_2")));
}

#[test]
fn movement_drag_zones_follow_pointer_without_shifting_existing_destinations() {
    let mut state = setup();
    state.sections.receive_pool(Some(Vec::new()));
    state.compose(110, 45).unwrap();
    let source = state.hits.agents[0].0;
    let workspace = state.hits.workspaces[1].rect;
    let new_workspace = state.hits.new_workspace;
    let hide = state.hits.hide_zone(sections::AGENTS);
    let pool = state.hits.background_zone();
    assert!(hide.bottom() < pool.y && hide.y >= source.bottom());
    assert!((5..=7).contains(&hide.height));
    assert!((5..=7).contains(&pool.height));
    state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Left), source)]);
    let frame = state.compose(110, 45).unwrap();
    assert!(!frame_rows(&frame.frame).join("\n").contains("Release to"));
    for target in [hide, pool, workspace, new_workspace] {
        state.handle_raw_events(vec![mouse(MouseEventKind::Drag(MouseButton::Left), target)]);
        let frame = state.compose(110, 45).unwrap();
        let rows = frame_rows(&frame.frame);
        let buffer = frame.to_ratatui_buffer().unwrap();
        assert_eq!(state.hits.agents[0].0, source);
        assert_eq!(state.hits.workspaces[1].rect, workspace);
        assert_eq!(state.hits.new_workspace, new_workspace);
        for (zone, hint) in [(hide, "Release to hide"), (pool, "Release to background")] {
            let title = if zone == hide {
                " hidden "
            } else {
                " background "
            };
            assert!(rows[usize::from(zone.y)].contains(title));
            assert_eq!(zone.x, state.hits.agent_body.x + 1);
            assert_eq!(zone.right() + 1, state.hits.agent_body.right());
            for (x, y, symbol) in [
                (zone.x, zone.y, "╭"),
                (zone.right() - 1, zone.y, "╮"),
                (zone.x, zone.bottom() - 1, "╰"),
                (zone.right() - 1, zone.bottom() - 1, "╯"),
            ] {
                assert_eq!(buffer[(x, y)].symbol(), symbol);
                assert_eq!(
                    buffer[(x, y)].fg == state.config.palette.accent,
                    target == zone
                );
            }
            let y = (zone.y..zone.bottom())
                .find(|y| rows[usize::from(*y)].contains(hint))
                .expect("visible release prompt");
            assert!(rows[usize::from(y + 1)].contains("↓ review"));
            assert_eq!(
                buffer[(zone.x + zone.width / 2, y)].bg == state.config.palette.accent,
                target == zone
            );
        }
    }
    assert!(release(&mut state, pool).is_empty());
    assert!(state.sections.prefs.hidden.is_empty());
}

#[test]
fn movement_escape_cancels_space_hide_and_reorder_together() {
    let mut state = setup();
    state.compose(110, 45).unwrap();
    let source = state.hits.workspaces[0].rect;
    let target = state.hits.hide_zone(sections::SPACES);
    begin(&mut state, source, target);
    let frame = state.compose(110, 45).unwrap();
    let rows = frame_rows(&frame.frame);
    assert!((5..=7).contains(&target.height));
    let y = (target.y..target.bottom())
        .find(|y| rows[usize::from(*y)].contains("Release to hide"))
        .expect("space hide prompt");
    assert!(rows[usize::from(y + 1)].contains("↓ client-shell"));
    assert!(!rows.join("\n").contains("Release to background"));
    let input = state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    ))]);
    assert!(input.requests.is_empty() && input.actions.is_empty());
    assert!(state.workspace_press.is_none() && state.chrome_drag.is_none());
    assert!(release(&mut state, target).is_empty());
    assert!(state.sections.prefs.hidden.is_empty());
}

#[test]
fn movement_blank_below_append_slot_cancels_workspace_reorder() {
    let mut state = setup();
    let first = state.hits.workspaces[0].rect;
    let last = state.hits.workspaces[1].rect;
    let zone = state.hits.hide_zone(sections::SPACES);
    let blank = Rect::new(first.x, zone.y - 1, first.width, 1);
    assert!(blank.y > last.bottom());
    begin(&mut state, first, blank);
    assert!(release(&mut state, blank).is_empty());
    assert!(state.sections.prefs.hidden.is_empty());
}

#[test]
fn movement_existing_folded_hidden_keeps_dragged_name() {
    let mut state = setup();
    state
        .sections
        .prefs
        .set_hidden(&ClientEndpointId::Local, sections::SPACES, "ws_2", true);
    state.compose(110, 45).unwrap();
    let first = state.hits.workspaces[0].rect;
    let hidden = state.hits.sections.hidden[sections::SPACES];
    begin(&mut state, first, hidden);
    let frame = state.compose(110, 45).unwrap();
    let text = frame_rows(&frame.frame).join("\n");
    assert!(text.contains("Release to hide") && text.contains("↓ client-shell"));
    assert_eq!(state.hits.workspaces[0].rect, first);
}

#[test]
fn movement_short_agent_drawer_keeps_background_drop_distinct_from_hide() {
    let mut state = setup();
    let mut s = state.snapshot.as_deref().unwrap().clone();
    s.agents.push(ClientShellAgent {
        pane_id: "pane_2".into(),
        focused: false,
        ..agent("hidden", AgentStatus::Idle, 2)
    });
    state.set_snapshot(Box::new(s));
    state.sections.receive_pool(Some(Vec::new()));
    state
        .sections
        .prefs
        .set_hidden(&ClientEndpointId::Local, sections::AGENTS, "pane_2", true);
    state.compose(110, 9).unwrap();
    let source = state.hits.agents[0].0;
    let hide = state.hits.hide_zone(sections::AGENTS);
    let background = state.hits.background_zone();
    assert!(!state.hits.sections.hidden[sections::AGENTS].is_empty());
    assert!(!hide.is_empty() && hide.bottom() <= background.y);
    begin(&mut state, source, background);
    let frame = state.compose(110, 9).unwrap();
    assert!(frame_rows(&frame.frame)[usize::from(background.y)].contains("Release to background"));
    assert_eq!(state.movement_highlight(), Some(background));
    assert!(matches!(release(&mut state, background).as_slice(),
        [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, Method::AgentBackground(p) if p.pane_id == "pane_1")));
    assert!(!state
        .sections
        .prefs
        .hidden(&ClientEndpointId::Local, sections::AGENTS, "pane_1"));
}

#[test]
fn movement_drawer_gutters_cancel_hide_and_background() {
    let mut state = setup();
    let source = state.hits.agents[0].0;
    for zone in [
        state.hits.hide_zone(sections::AGENTS),
        state.hits.background_zone(),
    ] {
        for x in [zone.x - 1, zone.right()] {
            let gutter = Rect::new(x, zone.y, 1, 1);
            begin(&mut state, source, zone);
            state.handle_raw_events(vec![mouse(MouseEventKind::Drag(MouseButton::Left), gutter)]);
            assert!(state.movement_highlight().is_none());
            assert!(state.sections.press.as_ref().unwrap().over.is_none());
            assert!(release(&mut state, gutter).is_empty());
            assert!(state.sections.prefs.hidden.is_empty());
        }
    }
}
