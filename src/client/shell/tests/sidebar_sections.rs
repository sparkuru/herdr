use super::*;
use crate::api::schema::{Method, PoolMember, ResponseResult};
use crate::client::shell::sections::{AGENTS, BACKGROUND, SPACES};

fn mouse(kind: MouseEventKind, r: Rect) -> RawInputEvent {
    assert!(!r.is_empty());
    RawInputEvent::Mouse(MouseEvent {
        kind,
        column: r.x + 1,
        row: r.y,
        modifiers: KeyModifiers::NONE,
    })
}

fn click(r: Rect) -> Vec<RawInputEvent> {
    vec![
        mouse(MouseEventKind::Down(MouseButton::Left), r),
        mouse(MouseEventKind::Up(MouseButton::Left), r),
    ]
}

fn drag(from: Rect, to: Rect) -> Vec<RawInputEvent> {
    vec![
        mouse(MouseEventKind::Down(MouseButton::Left), from),
        mouse(MouseEventKind::Drag(MouseButton::Left), to),
        mouse(MouseEventKind::Up(MouseButton::Left), to),
    ]
}

fn choose(state: &mut ClientShellState, action: ClientContextMenuAction) -> ClientShellInput {
    let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
        panic!("missing menu");
    };
    let index = menu
        .items()
        .iter()
        .position(|i| i.action == action)
        .unwrap();
    let mut input = ClientShellInput::default();
    state.activate_context_menu_item(index, &mut input);
    input
}

fn local() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let mut s = snapshot();
    s.agents.push(agent("review", AgentStatus::Working, 2));
    state.set_snapshot(Box::new(s));
    state.set_pane_surface(surface());
    state.compose(100, 32).unwrap();
    state
}

#[test]
fn sidebar_hidden_drag_round_trip_does_not_focus_or_move_agent() {
    let mut state = local();
    let row = state.hits.agents[0].0;
    let hidden = state.hits.sections.hidden[AGENTS];
    let input = state.handle_raw_events(drag(row, hidden));
    assert!(input.actions.is_empty() && input.requests.is_empty());
    let frame = state.compose(100, 32).unwrap();
    assert!(state.hits.agents.is_empty());
    assert_eq!(state.hits.workspaces.len(), 1);
    assert!(frame_rows(&frame.frame)[hidden.y as usize].contains("Hidden 1 ●"));
    state.handle_raw_events(click(hidden));
    state.compose(100, 32).unwrap();
    let row = state.hits.sections.rows[0].0;
    let body = state.hits.agent_body;
    let input = state.handle_raw_events(drag(row, body));
    assert!(input.actions.is_empty() && input.requests.is_empty());
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.agents[0].1, "pane_1");
}

#[test]
fn sidebar_hidden_space_preserves_agent_choice_and_endpoint_identity() {
    let (mut state, remote) = state_with_remote();
    let mut projection = snapshot();
    projection
        .agents
        .push(agent("review", AgentStatus::Working, 1));
    state.set_snapshot(Box::new(projection));
    state.compose(100, 32).unwrap();
    let row = state.hits.endpoint_agents[0].0;
    state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Right), row)]);
    assert!(choose(&mut state, ClientContextMenuAction::Hide)
        .actions
        .is_empty());
    state.compose(100, 32).unwrap();
    let ws = state.hits.workspaces[0].rect;
    state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Right), ws)]);
    assert!(choose(&mut state, ClientContextMenuAction::Hide)
        .actions
        .is_empty());
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.workspaces.len(), 1);
    assert_eq!(state.hits.workspaces[0].endpoint_id, remote);
    for section in [SPACES, AGENTS] {
        let header = state.hits.sections.hidden[section];
        state.handle_raw_events(vec![mouse(
            MouseEventKind::Down(MouseButton::Right),
            header,
        )]);
        choose(&mut state, ClientContextMenuAction::UnhideAll);
        state.compose(100, 32).unwrap();
        assert_eq!(state.hits.workspaces.len(), 2);
        assert_eq!(state.hits.endpoint_agents.is_empty(), section == SPACES);
    }
}

#[test]
fn sidebar_hidden_current_workspace_prefers_recent_visible_and_rejects_stale_menu() {
    let mut state = local();
    let mut s = snapshot();
    for id in ["ws_2", "ws_3"] {
        let mut w = s.workspaces[0].clone();
        w.workspace_id = id.into();
        w.focused = false;
        s.workspaces.push(w);
    }
    for id in ["ws_3", "ws_1"] {
        s.focused_workspace_id = Some(id.into());
        for w in &mut s.workspaces {
            w.focused = w.workspace_id == id;
        }
        state.set_snapshot(Box::new(s.clone()));
    }
    state.compose(100, 32).unwrap();
    let ws = state.hits.workspaces[0].rect;
    let hidden = state.hits.sections.hidden[SPACES];
    let input = state.handle_raw_events(drag(ws, hidden));
    assert!(
        matches!(input.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, Method::WorkspaceFocus(target) if target.workspace_id == "ws_3"))
    );
    state.open_workspace_context_menu("ws_2".into(), 1, 1);
    s.workspaces.remove(1);
    state.set_snapshot(Box::new(s));
    assert!(choose(&mut state, ClientContextMenuAction::Hide)
        .actions
        .is_empty());
    assert!(!state
        .sections
        .prefs
        .hidden(&ClientEndpointId::Local, SPACES, "ws_2"));
}

#[test]
fn sidebar_sections_persist_independently_and_double_click_restores_default() {
    let path = std::env::temp_dir().join(format!("herdr-sections-{}.json", std::process::id()));
    let make = || {
        let mut state = ClientShellState::new(
            ClientShellConfig::from_config(&Config::default()).with_preferences_path(path.clone()),
        );
        state.set_snapshot(Box::new(snapshot()));
        state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
        state.set_pane_surface(surface());
        state.compose(100, 32).unwrap();
        state
    };
    let mut state = make();
    let line = state.hits.sections.background_divider;
    let target = Rect::new(line.x, line.y - 4, line.width, 1);
    let input = state.handle_raw_events(drag(line, target));
    assert!(input.repaint && !input.resize && input.actions.is_empty());
    let mut restored = make();
    assert_eq!(restored.hits.sections.background_divider, target);
    restored.handle_raw_events(click(target));
    restored.handle_raw_events(click(target));
    let mut restored = make();
    assert_eq!(restored.hits.sections.background_divider, line);
    let space = restored.hits.workspaces[0].rect;
    let hidden = restored.hits.sections.hidden[SPACES];
    restored.handle_raw_events(drag(space, hidden));
    restored.handle_raw_events(click(hidden));
    let mut restored = make();
    assert!(restored.hits.workspaces.is_empty());
    let row = restored.hits.sections.rows[0].0;
    restored.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Right), row)]);
    choose(&mut restored, ClientContextMenuAction::Unhide);
    let mut restored = make();
    assert_eq!(restored.hits.workspaces.len(), 1);
    let header = restored.hits.sections.headings[SPACES];
    restored.handle_raw_events(click(header));
    let mut folded = make();
    assert!(folded.hits.workspaces.is_empty());
    folded.compose(90, 8).unwrap();
    assert!(folded.hits.sections.headings.iter().all(|h| !h.is_empty()));
    let agent_heading = folded.hits.sections.headings[AGENTS];
    folded.handle_raw_events(click(agent_heading));
    folded.compose(90, 8).unwrap();
    assert!(!folded.hits.agent_body.is_empty());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn sidebar_pool_requires_advertisement_and_does_not_poll_or_open_a_menu() {
    let mut state = local();
    let mut input = ClientShellInput::default();
    state.request_sidebar_pool(&mut input);
    assert!(input.actions.is_empty());
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.compose(100, 32).unwrap();
    state.request_sidebar_pool(&mut input);
    state.request_sidebar_pool(&mut input);
    let [ClientShellAction::Endpoint { request, .. }] = input.actions.as_slice() else {
        panic!()
    };
    assert!(matches!(request.method, Method::AgentPool(_)));
    let terminal_id = "term_123456789abcdef0";
    let terminals = vec![PoolMember {
        terminal_id: terminal_id.into(),
        origin_workspace: Some("review".into()),
        origin_tab: Some("work".into()),
        cwd: None,
        agent: Some("helper".into()),
        agent_status: AgentStatus::Working,
        status_source: "hook".into(),
        observed_at_ms: None,
    }];
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(ResponseResult::AgentPool { terminals }),
    );
    let frame = state.compose(100, 32).unwrap();
    let text = frame_rows(&frame.frame).join("\n");
    assert!(text.contains("12345678 helper") && text.contains("working · review"));
    assert!(state.overlay.is_none());
    let (row, item) = state.hits.sections.rows[0].clone();
    assert_eq!(item.section, BACKGROUND);
    assert_eq!(item.id, terminal_id);
    state.request_sidebar_pool(&mut input);
    assert_eq!(input.actions.len(), 1);
    state.handle_raw_events(click(row));
    let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
        panic!()
    };
    assert!(menu.items().iter().all(|item| !matches!(
        item.action,
        ClientContextMenuAction::PoolAttach | ClientContextMenuAction::PoolTerminate
    )));
}

#[test]
fn sidebar_hidden_workspace_signals_pending_question_without_changing_working_status() {
    use crate::protocol::endpoint::EndpointAgentQuestions;

    let (mut state, remote) = state_with_remote();
    let mut s = snapshot();
    s.boot_id = "remote-boot".into();
    s.agents.push(agent("review", AgentStatus::Working, 1));
    state.set_endpoint_agent_questions(
        &remote,
        7,
        EndpointAgentQuestions {
            boot_id: s.boot_id.clone(),
            revision: s.revision,
            pending: ["pane_1".to_owned()].into_iter().collect(),
        },
    );
    state.set_endpoint_snapshot_for_generation(&remote, 7, Box::new(s));
    state.compose(100, 32).unwrap();
    let ws = state
        .hits
        .workspaces
        .iter()
        .find(|w| w.endpoint_id == remote)
        .unwrap()
        .rect;
    let hidden = state.hits.sections.hidden[SPACES];
    let input = state.handle_raw_events(drag(ws, hidden));
    assert!(input.actions.is_empty());
    let frame = state.compose(100, 32).unwrap();
    assert!(state.hits.endpoint_agents.is_empty());
    assert!(frame_rows(&frame.frame)[hidden.y as usize].contains("Hidden 1 ● ?"));
    state.mark_endpoint_disconnected(&remote);
    let frame = state.compose(100, 32).unwrap();
    let line = &frame_rows(&frame.frame)[hidden.y as usize];
    assert!(line.contains("Hidden 1 ●") && !line.contains("● ?"));
}

#[test]
fn sidebar_hiding_collapsed_worktree_parent_leaves_child_accessible() {
    let mut state = local();
    let mut s = snapshot();
    s.workspaces[0].worktree = Some(ClientShellWorktree {
        key: "repo".into(),
        label: "repo".into(),
        is_linked_worktree: false,
    });
    let mut child = s.workspaces[0].clone();
    child.workspace_id = "ws_2".into();
    child.worktree.as_mut().unwrap().is_linked_worktree = true;
    child.focused = false;
    s.workspaces.push(child);
    state.collapsed_groups.insert("repo".into());
    state.set_snapshot(Box::new(s));
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.workspaces.len(), 1);
    let ws = state.hits.workspaces[0].rect;
    let hidden = state.hits.sections.hidden[SPACES];
    state.handle_raw_events(drag(ws, hidden));
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.workspaces[0].workspace_id, "ws_2");
    assert!(!state.hits.workspaces[0].indented);
}
