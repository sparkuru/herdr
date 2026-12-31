use super::*;
use crate::api::schema::{Method, ResponseResult};
use ClientContextMenuAction as Action;

fn shell() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let mut s = snapshot();
    s.agents.push(agent("review", AgentStatus::Working, 1));
    for number in 2..=25 {
        let mut ws = s.workspaces[0].clone();
        ws.number = number;
        ws.workspace_id = format!("ws_{number}");
        ws.label = format!("项目 {number}");
        ws.focused = false;
        s.workspaces.push(ws);
    }
    state.set_snapshot(Box::new(s));
    state.set_pane_surface(surface());
    state.set_endpoint_methods(Some(vec![
        "pane.get".into(),
        "pane.relocate.v1".into(),
        "tab.move.v1".into(),
        "agent.background.v1".into(),
        "agent.pool.v1".into(),
    ]));
    state.compose(110, 36).unwrap();
    state
}

fn mouse(kind: MouseEventKind, rect: Rect) -> RawInputEvent {
    RawInputEvent::Mouse(MouseEvent {
        kind,
        column: rect.x + 1,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })
}

fn menu(state: &ClientShellState) -> &ClientContextMenuOverlay {
    let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
        panic!("expected a menu")
    };
    menu
}

fn choose(state: &mut ClientShellState, action: Action) -> ClientShellInput {
    let index = menu(state)
        .items()
        .iter()
        .position(|i| i.action == action)
        .unwrap();
    let mut out = ClientShellInput::default();
    state.activate_context_menu_item(index, &mut out);
    out
}

#[test]
fn context_menu_scroll_hits_displayed_workspace_without_tab_focus_or_input() {
    let mut state = shell();
    let tab = state.hits.tabs[0].0;
    let opened =
        state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Right), tab)]);
    assert!(opened.actions.is_empty());
    assert!(choose(&mut state, Action::LocalMove).actions.is_empty());
    state.compose(88, 14).unwrap();
    let row = state.hits.context_menu_rows[0].0;
    state.handle_raw_events(vec![mouse(MouseEventKind::ScrollDown, row)]);
    let frame = state.compose(88, 14).unwrap();
    let (row, index) = state.hits.context_menu_rows[0];
    assert!(index > 0);
    let expected = format!("ws_{}", index + 1);
    assert!(frame_rows(&frame.frame)[usize::from(row.y)].contains(&expected));
    let out = state.handle_raw_events(vec![
        mouse(MouseEventKind::Moved, row),
        mouse(MouseEventKind::Down(MouseButton::Left), row),
        mouse(MouseEventKind::Up(MouseButton::Left), row),
    ]);
    assert!(out.requests.is_empty());
    assert!(
        matches!(out.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, Method::TabMoveV1(p) if p.tab_id == "tab_1" && p.workspace_id == expected))
    );
}

#[test]
fn context_menu_agent_keeps_hide_and_moves_only_the_terminal() {
    let mut state = shell();
    let row = state.hits.agents[0].0;
    state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Right), row)]);
    for action in [
        Action::Hide,
        Action::Background,
        Action::Details,
        Action::CopyId,
    ] {
        assert!(menu(&state)
            .items()
            .iter()
            .any(|item| item.action == action));
    }
    state.compose(110, 36).unwrap();
    let separator = state.hits.context_menu_separators[0];
    let out = state.handle_raw_events(vec![
        mouse(MouseEventKind::Down(MouseButton::Left), separator),
        mouse(MouseEventKind::Up(MouseButton::Left), separator),
    ]);
    assert!(out.requests.is_empty() && out.actions.is_empty());
    let (rect, _) = state
        .hits
        .context_menu_rows
        .iter()
        .find(|(_, index)| menu(&state).action_at(*index) == Some(Action::LocalMove))
        .copied()
        .unwrap();
    state.handle_raw_events(vec![
        mouse(MouseEventKind::Down(MouseButton::Left), rect),
        mouse(MouseEventKind::Up(MouseButton::Left), rect),
    ]);
    let out = choose(&mut state, Action::Choose(0));
    assert!(
        matches!(out.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, Method::PaneRelocate(p) if p.pane_id == "pane_1" && p.workspace_id == "new"))
    );
}

#[test]
fn context_menu_rechecks_capability_generation_and_workspace_before_dispatch() {
    for change in 0..3 {
        let mut state = shell();
        state.open_pane_context_menu("pane_1".into(), 1, 1);
        choose(&mut state, Action::LocalMove);
        match change {
            0 => state.set_endpoint_methods(None),
            1 => state.active_snapshot_generation = Some(42),
            _ => state
                .snapshot
                .as_mut()
                .unwrap()
                .workspaces
                .retain(|w| w.workspace_id != "ws_2"),
        }
        let out = choose(&mut state, Action::Choose(1));
        assert!(out.actions.is_empty() && out.requests.is_empty());
    }
}

#[test]
fn context_menu_remote_never_offers_local_session_operations() {
    let (mut state, remote) = state_with_remote();
    assert!(state.activate_endpoint_projection(&remote));
    state.set_endpoint_methods(Some(vec!["pane.get".into(), "agent.pool.v1".into()]));
    state.open_workspace_context_menu("ws_1".into(), 2, 3);
    assert!(menu(&state)
        .items()
        .iter()
        .all(|i| !matches!(i.action, Action::Sessions | Action::Import)));
    state.open_pane_context_menu("pane_1".into(), 2, 3);
    assert!(menu(&state).items().iter().all(|i| !matches!(
        i.action,
        Action::Sessions | Action::CopyCommand | Action::LocalMove
    )));
    assert!(menu(&state)
        .items()
        .iter()
        .any(|i| i.action == Action::CopyId));
}

#[test]
fn context_menu_cancelled_lookup_cannot_copy_or_replace_new_details() {
    let mut state = shell();
    let open = |state: &mut ClientShellState, action| {
        state.open_pane_context_menu("pane_1".into(), 1, 1);
        let out = choose(state, action);
        let [ClientShellAction::Endpoint { request, .. }] = out.actions.as_slice() else {
            panic!()
        };
        assert!(matches!(&request.method, Method::PaneGet(p) if p.pane_id == "pane_1"));
        request.id.clone()
    };
    let id = "term_12345678abcdef0123456789abcdef0123456789abcdef01";
    let result = || ResponseResult::PaneInfo {
        pane: serde_json::from_value(serde_json::json!({
            "pane_id":"pane_1", "tab_id":"tab_1", "workspace_id":"ws_1",
            "terminal_id": id, "focused":true, "agent_status":"idle", "revision":1,
            "cwd":"/old", "foreground_cwd":"/actual/project"
        }))
        .unwrap(),
    };
    let cancelled = open(&mut state, Action::CopyId);
    state.handle_input_bytes(b"\x1b");
    assert!(state.overlay.is_none());
    let current = open(&mut state, Action::Details);
    assert!(state
        .handle_endpoint_result("boot-1", &cancelled, Ok(result()))
        .1
        .is_empty());
    state.handle_endpoint_result("boot-1", &current, Ok(result()));
    assert!(menu(&state)
        .items()
        .iter()
        .any(|i| i.label.contains("/actual/project")));
    assert!(
        matches!(choose(&mut state, Action::CopyId).actions.as_slice(),
        [ClientShellAction::ClipboardWrite(data)] if data.as_slice() == id.as_bytes())
    );
}
