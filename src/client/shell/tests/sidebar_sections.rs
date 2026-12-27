use super::*;
use crate::api::schema::{Method, PoolMember, ResponseResult};
use crate::client::shell::sections::{AGENTS, BACKGROUND, SPACES};

fn mouse(kind: MouseEventKind, r: Rect) -> RawInputEvent {
    assert!(!r.is_empty());
    RawInputEvent::Mouse(MouseEvent {
        kind,
        column: r.x + u16::from(r.width > 1),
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

fn background_title(state: &ClientShellState) -> Rect {
    let row = state.hits.sections.headings[BACKGROUND];
    Rect::new(row.x + 4, row.y, 1, 1)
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

fn pool() -> Vec<PoolMember> {
    vec![PoolMember {
        terminal_id: "term_123456789abcdef0".into(),
        origin_workspace: Some("review".into()),
        origin_tab: Some("work".into()),
        cwd: None,
        agent: Some("helper".into()),
        agent_status: AgentStatus::Working,
        status_source: "hook".into(),
        observed_at_ms: None,
    }]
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
    let zone = state.hits.hide_zone(AGENTS);
    let input = state.handle_raw_events(drag(row, zone));
    assert!(input.actions.is_empty() && input.requests.is_empty());
    let frame = state.compose(100, 32).unwrap();
    assert!(state.hits.agents.is_empty());
    assert_eq!(state.hits.workspaces.len(), 1);
    let hidden = state.hits.sections.hidden[AGENTS];
    assert!(frame_rows(&frame.frame)[hidden.y as usize].contains("hidden (1) ●"));
    let title = state.hits.sections.headings[AGENTS];
    assert!(!frame_rows(&frame.frame)[usize::from(title.y)].contains("(1)"));
    state.handle_raw_events(vec![mouse(MouseEventKind::Moved, title)]);
    let hovered = state.compose(100, 32).unwrap();
    assert!(frame_rows(&hovered.frame)[usize::from(title.y)].contains("(1)"));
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
    let zone = state.hits.hide_zone(SPACES);
    let input = state.handle_raw_events(drag(ws, zone));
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
        state.sections.receive_pool(Some(pool()));
        state.set_pane_surface(surface());
        state.compose(100, 32).unwrap();
        state
    };
    let mut state = make();
    let line = state.hits.sections.background_dividers[1];
    let target = Rect::new(line.x, line.y - 4, line.width, 1);
    let input = state.handle_raw_events(drag(line, target));
    assert!(input.repaint && !input.resize && input.actions.is_empty());
    let mut restored = make();
    assert_eq!(restored.hits.sections.background_dividers[1], target);
    restored.handle_raw_events(click(target));
    restored.handle_raw_events(click(target));
    let mut restored = make();
    assert_eq!(restored.hits.sections.background_dividers[1], line);
    let space = restored.hits.workspaces[0].rect;
    let zone = restored.hits.hide_zone(SPACES);
    restored.handle_raw_events(drag(space, zone));
    restored.compose(100, 32).unwrap();
    let hidden = restored.hits.sections.hidden[SPACES];
    assert_eq!(hidden.bottom() + 1, restored.hits.new_workspace.y);
    restored.handle_raw_events(click(hidden));
    let mut restored = make();
    assert!(restored.hits.workspaces.is_empty());
    let row = restored.hits.sections.rows[0].0;
    restored.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Right), row)]);
    choose(&mut restored, ClientContextMenuAction::Unhide);
    let mut restored = make();
    assert_eq!(restored.hits.workspaces.len(), 1);
    restored.sections.prefs = serde_json::from_str(r#"{"folded":[true,true,false]}"#).unwrap();
    for height in [32, 8] {
        restored.compose(90, height).unwrap();
        for section in [SPACES, AGENTS] {
            let heading = restored.hits.sections.headings[section];
            let input = restored.handle_raw_events(click(heading));
            assert!(input.actions.is_empty() && input.requests.is_empty());
            restored.compose(90, height).unwrap();
            assert_eq!(restored.hits.workspaces.len(), 1);
            assert!(!restored.hits.agent_body.is_empty());
        }
    }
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
    let terminals = pool();
    let terminal_id = terminals[0].terminal_id.clone();
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(ResponseResult::AgentPool { terminals }),
    );
    let frame = state.compose(100, 32).unwrap();
    let text = frame_rows(&frame.frame).join("\n");
    assert!(text.contains("helper · 12345678") && text.contains("working · review"));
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
    let zone = state.hits.hide_zone(SPACES);
    let input = state.handle_raw_events(drag(ws, zone));
    assert!(input.actions.is_empty());
    let frame = state.compose(100, 32).unwrap();
    assert!(state.hits.endpoint_agents.is_empty());
    let hidden = state.hits.sections.hidden[SPACES];
    assert!(frame_rows(&frame.frame)[hidden.y as usize].contains("hidden (1) ● ?"));
    state.mark_endpoint_disconnected(&remote);
    let frame = state.compose(100, 32).unwrap();
    let line = &frame_rows(&frame.frame)[state.hits.sections.hidden[SPACES].y as usize];
    assert!(line.contains("hidden (1) ●") && !line.contains("● ?"));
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
    let zone = state.hits.hide_zone(SPACES);
    state.handle_raw_events(drag(ws, zone));
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.workspaces[0].workspace_id, "ws_2");
    assert!(!state.hits.workspaces[0].indented);
}

#[test]
fn sidebar_hidden_click_waits_for_double_click_to_restore_and_focus() {
    for section in [AGENTS, SPACES] {
        let mut state = local();
        let source = if section == AGENTS {
            state.hits.agents[0].0
        } else {
            state.hits.workspaces[0].rect
        };
        let target = state.hits.hide_zone(section);
        assert!(state.hits.sections.hidden[section].is_empty());
        state.handle_raw_events(drag(source, target));
        state.compose(100, 32).unwrap();
        let hidden = state.hits.sections.hidden[section];
        assert!(state.hits.sections.lists[section].is_empty());
        state.handle_raw_events(click(hidden));
        let frame = state.compose(100, 32).unwrap();
        let row = state.hits.sections.rows[0].0;
        let text = &frame_rows(&frame.frame)[usize::from(row.y)];
        assert!(!text.contains("Local"));
        assert!(state.handle_raw_events(click(row)).actions.is_empty());
        state.compose(100, 32).unwrap();
        assert_eq!(state.hits.sections.rows[0].0, row);
        let result = state.handle_raw_events(click(row));
        let [ClientShellAction::Endpoint { request, .. }] = result.actions.as_slice() else {
            panic!("double click should restore and focus");
        };
        match &request.method {
            Method::WorkspaceFocus(w) if section == SPACES => assert_eq!(w.workspace_id, "ws_1"),
            Method::PaneFocus(p) if section == AGENTS => assert_eq!(p.pane_id, "pane_1"),
            _ => panic!("wrong focus target"),
        }
        state.compose(100, 32).unwrap();
        assert!(state.hits.sections.hidden[section].is_empty());
    }
}

#[test]
fn sidebar_empty_background_disappears_and_grows_on_first_member() {
    let mut state = local();
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.sections.receive_pool(Some(pool()));
    state.compose(100, 32).unwrap();
    let mut fold = state.handle_raw_events(click(background_title(&state)));
    state.request_sidebar_pool(&mut fold);
    let [ClientShellAction::Endpoint { request, .. }] = fold.actions.as_slice() else {
        panic!("missing pool request after folding");
    };
    assert!(matches!(request.method, Method::AgentPool(_)));
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(ResponseResult::AgentPool { terminals: vec![] }),
    );
    state.compose(100, 32).unwrap();
    assert!(state.hits.sections.headings[BACKGROUND].is_empty());
    assert!(state.hits.sections.lists[BACKGROUND].is_empty());
    assert!(state.hits.sections.refresh.is_empty());
    let toggle = state.hits.sections.background_toggle;
    state.handle_raw_events(click(toggle));
    state.compose(100, 32).unwrap();
    let refresh = state.hits.sections.refresh;
    let input = state.handle_raw_events(click(refresh));
    let [ClientShellAction::Endpoint { request, .. }] = input.actions.as_slice() else {
        panic!("missing refresh");
    };
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(ResponseResult::AgentPool { terminals: pool() }),
    );
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.sections.lists[BACKGROUND].height, 2);
    let mut members = pool();
    members.push(PoolMember {
        terminal_id: "term_123456789abcdef1".into(),
        ..pool().remove(0)
    });
    state.sections.receive_pool(Some(members));
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.sections.lists[BACKGROUND].height, 4);
}

#[test]
fn sidebar_hidden_list_scroll_keeps_branch_and_normal_entries_separate() {
    let mut state = local();
    let mut s = snapshot();
    for i in 2..=12 {
        let mut workspace = s.workspaces[0].clone();
        workspace.workspace_id = format!("ws_{i}");
        workspace.label = format!("project-{i}");
        workspace.branch = Some(format!("topic-{i}"));
        workspace.focused = false;
        state.sections.prefs.set_hidden(
            &ClientEndpointId::Local,
            SPACES,
            &workspace.workspace_id,
            true,
        );
        s.workspaces.push(workspace);
    }
    state.set_snapshot(Box::new(s));
    let frame = state.compose(100, 40).unwrap();
    let title = state.hits.sections.headings[SPACES];
    assert!(!frame_rows(&frame.frame)[usize::from(title.y)].contains("(12)"));
    state.handle_raw_events(vec![mouse(MouseEventKind::Moved, title)]);
    let hovered = state.compose(100, 40).unwrap();
    assert!(frame_rows(&hovered.frame)[usize::from(title.y)].contains("spaces (12)"));
    let header = state.hits.sections.hidden[SPACES];
    state.handle_raw_events(click(header));
    let frame = state.compose(100, 40).unwrap();
    let list = state.hits.sections.lists[SPACES];
    let parent_height = state.hits.sidebar_section_divider.y - state.hits.sidebar_divider.y;
    assert!(list.height > 0 && list.height < parent_height / 2);
    assert_eq!(
        state.hits.workspace_body.bottom(),
        state.hits.sections.hidden[SPACES].y
    );
    assert_eq!(list.bottom() + 2, state.hits.new_workspace.y);
    let header = state.hits.sections.hidden[SPACES];
    assert_eq!(header.x, state.hits.workspace_body.x + 2);
    let buffer = frame.to_ratatui_buffer().unwrap();
    assert_eq!(buffer[(header.x, header.y)].symbol(), "╭");
    assert_eq!(buffer[(header.right() - 1, list.bottom())].symbol(), "╯");
    assert!(frame_rows(&frame.frame)[usize::from(header.y)].contains("▾ hidden (11)"));
    assert!(frame_rows(&frame.frame)[usize::from(list.y + 1)].contains("topic-2"));
    state.handle_raw_events(vec![mouse(MouseEventKind::ScrollDown, list)]);
    let frame = state.compose(100, 40).unwrap();
    assert_eq!(state.hits.sections.rows[0].1.id, "ws_3");
    assert!(frame_rows(&frame.frame)[usize::from(list.y + 1)].contains("topic-3"));
    assert_eq!(state.hits.workspaces[0].workspace_id, "ws_1");
}

#[test]
fn sidebar_short_agent_section_can_restore_hidden_row() {
    let mut state = local();
    state
        .sections
        .prefs
        .set_hidden(&ClientEndpointId::Local, AGENTS, "pane_1", true);
    state.compose(100, 9).unwrap();
    let hidden = state.hits.sections.hidden[AGENTS];
    state.handle_raw_events(click(hidden));
    state.compose(100, 9).unwrap();
    let row = state.hits.sections.rows[0].0;
    state.handle_raw_events(click(row));
    state.handle_raw_events(click(row));
    state.compose(100, 9).unwrap();
    assert_eq!(state.hits.agents[0].1, "pane_1");
}

#[test]
fn sidebar_retry_after_error_preserves_manual_background_fold() {
    let mut state = local();
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.sections.receive_pool(Some(pool()));
    state.compose(100, 32).unwrap();
    state.handle_raw_events(click(background_title(&state)));
    state.sections.receive_pool(None);
    let failed = state.compose(100, 32).unwrap();
    let header = state.hits.sections.headings[BACKGROUND];
    assert!(!state.hits.sections.refresh.is_empty());
    assert!(state.hits.sections.lists[BACKGROUND].is_empty());
    assert!(frame_rows(&failed.frame)[usize::from(header.y)].contains("Refresh failed"));
    state.sections.receive_pool(Some(pool()));
    let frame = state.compose(100, 32).unwrap();
    let header = state.hits.sections.headings[BACKGROUND];
    let line = &frame_rows(&frame.frame)[usize::from(header.y)];
    assert!(line.contains("▸ background (1)") && !line.contains('↻'));
    state.handle_raw_events(vec![mouse(MouseEventKind::Moved, header)]);
    let hovered = state.compose(100, 32).unwrap();
    let line = &frame_rows(&hovered.frame)[usize::from(header.y)];
    assert!(line.contains("▸ background (1)") && line.contains('↻'));
    assert!(state.hits.sections.lists[BACKGROUND].is_empty());
}

#[test]
fn sidebar_narrow_refresh_hover_preserves_title() {
    let mut state = local();
    state.config.sidebar_min_width = 12;
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.sections.receive_pool(Some(pool()));
    for width in 12..=17 {
        state.sidebar_width = width + 1;
        state.compose(100, 32).unwrap();
        let header = state.hits.sections.headings[BACKGROUND];
        let refresh = state.hits.sections.refresh;
        assert_eq!(header.width, width);
        state.handle_raw_events(vec![mouse(MouseEventKind::Moved, refresh)]);
        let frame = state.compose(100, 32).unwrap();
        let line = &frame_rows(&frame.frame)[usize::from(header.y)];
        assert!(line.contains("background") && line.contains('↻'), "{line}");
        assert!(!state.hits.sections.background_dividers[0].is_empty());
    }
}

#[test]
fn sidebar_titles_keep_original_spacing_and_hover_position() {
    let mut state = local();
    let frame = state.compose(100, 32).unwrap();
    let buffer = frame.to_ratatui_buffer().unwrap();
    let divider = state.hits.sidebar_section_divider;
    assert_eq!(
        buffer[(divider.x, divider.y)].fg,
        state.config.palette.surface_dim
    );
    for (index, label, y, body) in [
        (
            SPACES,
            "spaces",
            state.hits.sidebar_divider.y,
            state.hits.workspace_body,
        ),
        (AGENTS, "agents", divider.bottom(), state.hits.agent_body),
    ] {
        let row = state.hits.sections.headings[index];
        assert_eq!(row.y, y);
        assert_eq!(body.y, row.y + 2);
        let text = |frame: &FrameData| {
            frame_rows(frame)[usize::from(y)]
                .chars()
                .skip(usize::from(row.x))
                .take(usize::from(row.width))
                .collect::<String>()
        };
        let baseline = text(&frame.frame);
        assert_eq!(baseline.trim(), label);
        let offset = (row.width - 6) / 2;
        assert_eq!(baseline.find(label), Some(usize::from(offset)));
        assert_eq!(
            buffer[(row.x + offset, y)].fg,
            state.config.palette.overlay0
        );
        state.handle_raw_events(vec![mouse(MouseEventKind::Moved, row)]);
        let hover = state.compose(100, 32).unwrap();
        let hovered = text(&hover.frame);
        assert!(hovered.contains("(1)"));
        assert_eq!(
            hovered.split_once(label).unwrap().0.chars().count(),
            usize::from(offset)
        );
        let painted = hover.to_ratatui_buffer().unwrap();
        assert_eq!(painted[(row.x, y)].bg, buffer[(row.x, y)].bg);
    }
}

#[test]
fn sidebar_divider_follows_drag_and_resets_without_folding() {
    let mut state = local();
    let line = state.hits.sidebar_section_divider;
    let target = Rect::new(line.x, line.y + 3, line.width, 1);
    state.handle_raw_events(vec![mouse(MouseEventKind::Moved, line)]);
    let hover = state.compose(100, 32).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(hover[(line.x, line.y)].fg, state.config.palette.accent);
    let mut events = drag(line, target);
    let release = events.pop().unwrap();
    state.handle_raw_events(events);
    let frame = state.compose(100, 32).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(state.hits.sidebar_section_divider, target);
    assert_eq!(frame[(target.x, target.y)].fg, state.config.palette.accent);
    state.handle_raw_events(vec![release]);
    state.handle_raw_events(click(target));
    state.handle_raw_events(click(target));
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.sidebar_section_divider, line);
}

#[test]
fn sidebar_narrow_agent_controls_keep_separate_single_cell_targets() {
    let mut state = local();
    state.config.sidebar_min_width = 12;
    state.sidebar_width = 13;
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.compose(100, 32).unwrap();
    let row = state.hits.sections.headings[AGENTS];
    state.handle_raw_events(vec![mouse(MouseEventKind::Moved, row)]);
    let frame = state.compose(100, 32).unwrap();
    let buffer = frame.to_ratatui_buffer().unwrap();
    let line = &frame_rows(&frame.frame)[usize::from(row.y)];
    assert!(line.contains("agents") && !line.contains("(1)"));
    for (offset, glyph) in [(3, "⇩"), (1, "⇅")] {
        assert_eq!(buffer[(row.right() - offset, row.y)].symbol(), glyph);
    }
    let toggle = state.hits.sections.background_toggle;
    state.handle_raw_events(vec![mouse(MouseEventKind::Moved, toggle)]);
    let hovered = state.compose(100, 32).unwrap();
    let line = &frame_rows(&hovered.frame)[usize::from(row.y)];
    assert!(line.contains("bg agents⇩ ⇅"), "{line}");
    let between = Rect::new(row.right() - 2, row.y, 1, 1);
    let order = state.config.agent_panel_sort;
    state.handle_raw_events(click(between));
    state.compose(100, 32).unwrap();
    assert_eq!(state.config.agent_panel_sort, order);
    assert!(state.hits.sections.headings[BACKGROUND].is_empty());
}

#[test]
fn sidebar_hidden_spaces_fit_content_above_fixed_add_button() {
    for height in [8, 32] {
        let mut state = local();
        let mut s = snapshot();
        let mut plain = s.workspaces[0].clone();
        plain.workspace_id = "ws_2".into();
        plain.branch = None;
        plain.focused = false;
        s.workspaces.insert(0, plain);
        state.set_snapshot(Box::new(s));
        state.compose(100, height).unwrap();
        let add = state.hits.new_workspace;
        let source = state.hits.workspaces[0].rect;
        let zone = state.hits.hide_zone(SPACES);
        assert!(zone.bottom() <= add.y);
        let mut events = drag(source, zone);
        let release = events.pop().unwrap();
        state.handle_raw_events(events);
        let frame = state.compose(100, height).unwrap();
        let buffer = frame.to_ratatui_buffer().unwrap();
        assert_eq!(buffer[(add.x + add.width / 2, add.y)].symbol(), "+");
        state.handle_raw_events(vec![release]);
        state.compose(100, height).unwrap();
        assert_eq!(state.hits.new_workspace, add);
        let header = state.hits.sections.hidden[SPACES];
        assert_eq!(header.bottom() + 1, add.y);
        state.handle_raw_events(click(header));
        state.compose(100, height).unwrap();
        assert_eq!(state.hits.new_workspace, add);
        let row = state.hits.sections.rows[0].0;
        assert_eq!(row.height, 1);
        assert_eq!(row.bottom() + 2, add.y);
        let title = state.hits.sections.headings[SPACES];
        state.handle_raw_events(drag(row, title));
        state.compose(100, height).unwrap();
        assert!(state.hits.sections.hidden[SPACES].is_empty());
        assert_eq!(state.hits.new_workspace, add);
    }
}

#[test]
fn sidebar_empty_background_stays_open_across_refresh_resize_and_reset() {
    let mut state = local();
    state.set_endpoint_methods(Some(vec![
        "agent.pool.v1".into(),
        "agent.background.v1".into(),
    ]));
    state.sections.receive_pool(Some(Vec::new()));
    state.compose(100, 32).unwrap();
    let closed = state.hits.sections.headings[BACKGROUND];
    assert!(closed.is_empty());
    let body = state.hits.agent_body;
    assert_eq!(body.bottom(), state.hits.sidebar_divider.bottom());
    let agents = state.hits.sections.headings[AGENTS];
    let toggle = state.hits.sections.background_toggle;
    assert_eq!(toggle, Rect::new(agents.right() - 3, agents.y, 1, 1));
    state.handle_raw_events(vec![mouse(MouseEventKind::Moved, toggle)]);
    let frame = state.compose(100, 32).unwrap();
    let line = &frame_rows(&frame.frame)[usize::from(agents.y)];
    assert!(line.contains("agents (1)") && line.contains("⇩ ⇅"));
    assert!(frame_rows(&frame.frame).join("\n").contains("background"));
    state.handle_raw_events(click(toggle));
    state.sections.receive_pool(Some(Vec::new()));
    let frame = state.compose(100, 32).unwrap();
    let rows = frame_rows(&frame.frame);
    let divider = state.hits.sections.background_dividers[1];
    assert!(rows[usize::from(divider.y)].contains("── background ─"));
    assert!(rows[usize::from(divider.y + 1)].contains("Drag an agent here"));
    assert!(rows[usize::from(divider.y + 2)].contains("Right-click a pane"));
    let target = Rect::new(divider.x, divider.y - 4, divider.width, 1);
    state.handle_raw_events(drag(divider, target));
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.sections.background_dividers[1], target);
    state.handle_raw_events(click(target));
    state.handle_raw_events(click(target));
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.sections.background_dividers[1], divider);
    state.handle_raw_events(click(background_title(&state)));
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.sections.headings[BACKGROUND], closed);
    assert_eq!(state.hits.agent_body, body);
    assert!(state.hits.sections.lists[BACKGROUND].is_empty());
}

#[test]
fn sidebar_empty_background_only_suggests_advertised_actions() {
    let mut state = local();
    for methods in [None, Some(vec!["agent.pool.v1".into()])] {
        let supported = methods.is_some();
        state.set_endpoint_methods(methods);
        state.sections.receive_pool(Some(Vec::new()));
        state.compose(100, 32).unwrap();
        let toggle = state.hits.sections.background_toggle;
        assert_eq!(!toggle.is_empty(), supported);
        if supported {
            state.handle_raw_events(click(toggle));
        }
        let frame = state.compose(100, 32).unwrap();
        let text = frame_rows(&frame.frame).join("\n");
        assert!(!text.contains("Drag an agent here") && !text.contains("Right-click a pane"));
    }
}

#[test]
fn sidebar_hidden_mixed_heights_scroll_under_a_stationary_pointer() {
    let mut state = local();
    let mut s = snapshot();
    for (i, branch) in [None, Some("one"), Some("two"), None]
        .into_iter()
        .enumerate()
    {
        let mut ws = s.workspaces[0].clone();
        ws.workspace_id = format!("hidden-{i}");
        ws.branch = branch.map(str::to_owned);
        ws.focused = false;
        state
            .sections
            .prefs
            .set_hidden(&ClientEndpointId::Local, SPACES, &ws.workspace_id, true);
        s.workspaces.push(ws);
    }
    state.set_snapshot(Box::new(s));
    state.compose(100, 20).unwrap();
    state.handle_raw_events(click(state.hits.sections.hidden[SPACES]));
    state.compose(100, 20).unwrap();
    let list = state.hits.sections.lists[SPACES];
    assert_eq!(list.height, 3);
    for (event, first) in [
        (MouseEventKind::ScrollDown, "hidden-1"),
        (MouseEventKind::ScrollDown, "hidden-2"),
        (MouseEventKind::ScrollUp, "hidden-1"),
        (MouseEventKind::ScrollUp, "hidden-0"),
    ] {
        state.handle_raw_events(vec![mouse(event, list)]);
        state.compose(100, 20).unwrap();
        assert_eq!(state.hits.sections.lists[SPACES], list);
        assert_eq!(state.hits.sections.rows[0].1.id, first);
        assert_eq!(state.hits.sections.rows[0].0.y, list.y);
    }
}

#[test]
fn sidebar_compact_headings_share_a_row_without_folding_either_list() {
    let mut state = local();
    state.config.sidebar_min_width = 12;
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    for width in [18, 24, 31, 35] {
        state.sidebar_width = width + 1;
        let frame = state.compose(100, 8).unwrap();
        let [spaces, agents, background] = state.hits.sections.headings;
        assert!(spaces.right() < agents.x && background.is_empty());
        assert_eq!(spaces.y, agents.y);
        assert_eq!(state.hits.workspaces.len(), 1);
        assert_eq!(state.hits.agents.len(), 1);
        let line = &frame_rows(&frame.frame)[usize::from(spaces.y)];
        assert!(line.contains("spaces") && line.contains("agents"));
        assert_eq!(state.hits.sections.background_toggle.x, agents.right() - 3);
        assert_eq!(state.hits.agent_sort_toggle.x, agents.right() - 1);
    }
}

#[test]
fn sidebar_background_both_visible_rules_resize_and_reset() {
    let mut state = local();
    state.config.sidebar_min_width = 12;
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.sections.receive_pool(Some(pool()));
    for width in [12, 13, 17, 18, 25, 30] {
        state.sidebar_width = width + 1;
        let frame = state.compose(100, 32).unwrap();
        let buffer = frame.to_ratatui_buffer().unwrap();
        let hits = &state.hits.sections;
        let row = hits.headings[BACKGROUND];
        let lines = hits.background_dividers;
        if width == 30 {
            let line = &frame_rows(&frame.frame)[usize::from(row.y)];
            assert!(line.contains("── ▾ background (1) ─────────↻"), "{line}");
            let title = hits.headings[AGENTS];
            state.handle_raw_events(vec![mouse(MouseEventKind::Moved, title)]);
            let hovered = state.compose(100, 32).unwrap();
            assert!(frame_rows(&hovered.frame)[usize::from(title.y)].contains("agents (1)"));
        }
        for x in row.x..row.right() {
            assert_eq!(
                lines.iter().any(|r| contains(*r, (x, row.y))),
                buffer[(x, row.y)].symbol() == "─"
            );
        }
        for (i, line) in lines.into_iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let target = Rect::new(line.x, line.y - 4, line.width, 1);
            state.handle_raw_events(drag(line, target));
            state.compose(100, 32).unwrap();
            assert_eq!(state.hits.sections.background_dividers[i], target);
            state.handle_raw_events(click(target));
            state.handle_raw_events(click(target));
            state.compose(100, 32).unwrap();
            assert_eq!(state.hits.sections.background_dividers, lines);
        }
    }
}

#[test]
fn sidebar_failed_refresh_blocks_stale_rows_until_retry() {
    let mut state = local();
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into(), "agent.attach.v1".into()]));
    state.sections.receive_pool(Some(pool()));
    state.compose(100, 32).unwrap();
    let (row, item) = state.hits.sections.rows[0].clone();
    assert!(state.sidebar_item_current(&item));
    let input = state.handle_raw_events(click(state.hits.sections.refresh));
    let [ClientShellAction::Endpoint { request, .. }] = input.actions.as_slice() else {
        panic!("missing refresh");
    };
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Err(ClientShellEndpointError {
            code: None,
            message: "offline".into(),
        }),
    );
    assert!(!state.sidebar_item_current(&item));
    let stale = state.handle_raw_events(click(row));
    assert!(stale.actions.is_empty() && state.overlay.is_none());
    let frame = state.compose(100, 32).unwrap();
    assert!(frame_rows(&frame.frame)
        .join("\n")
        .contains("Refresh failed"));
    assert!(state.hits.sections.rows.is_empty());
    assert_eq!(state.sections.pool.len(), 1);
    let retry = state.handle_raw_events(click(state.hits.sections.refresh));
    let [ClientShellAction::Endpoint { request, .. }] = retry.actions.as_slice() else {
        panic!("missing retry");
    };
    assert!(matches!(request.method, Method::AgentPool(_)));
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(ResponseResult::AgentPool { terminals: vec![] }),
    );
    state.compose(100, 32).unwrap();
    assert!(state.hits.sections.headings[BACKGROUND].is_empty());
}

#[test]
fn sidebar_short_open_background_leaves_room_to_restore_hidden_space() {
    let mut state = local();
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.sections.receive_pool(Some(Vec::new()));
    state
        .sections
        .prefs
        .set_hidden(&ClientEndpointId::Local, SPACES, "ws_1", true);
    state.compose(100, 9).unwrap();
    state.handle_raw_events(click(state.hits.sections.background_toggle));
    state.compose(100, 9).unwrap();
    let add = state.hits.new_workspace;
    assert!(!add.is_empty());
    state.handle_raw_events(click(state.hits.sections.hidden[SPACES]));
    state.compose(100, 9).unwrap();
    assert_eq!(state.hits.new_workspace, add);
    assert!(!state.hits.sections.lists[BACKGROUND].is_empty());
    let row = state.hits.sections.rows[0].0;
    assert!(row.bottom() <= add.y);
    state.handle_raw_events(drag(row, state.hits.sections.headings[SPACES]));
    state.compose(100, 9).unwrap();
    assert_eq!(state.hits.workspaces[0].workspace_id, "ws_1");
}

#[test]
fn sidebar_compact_minimum_width_keeps_pool_and_refresh_clickable() {
    let mut state = local();
    state.config.sidebar_min_width = 12;
    state.sidebar_width = 12;
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.sections.receive_pool(Some(Vec::new()));
    state.compose(100, 8).unwrap();
    let agents = state.hits.sections.headings[AGENTS];
    let toggle = state.hits.sections.background_toggle;
    assert_eq!(toggle, Rect::new(agents.right() - 3, agents.y, 1, 1));
    assert_eq!(state.hits.agent_sort_toggle.x, agents.right() - 1);
    state.handle_raw_events(click(toggle));
    let frame = state.compose(100, 8).unwrap();
    let header = state.hits.sections.headings[BACKGROUND];
    assert_eq!(header.width, 11);
    assert!(frame_rows(&frame.frame)[usize::from(header.y)].contains("background↻"));
    let input = state.handle_raw_events(click(state.hits.sections.refresh));
    assert!(
        matches!(input.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
        if matches!(request.method, Method::AgentPool(_)))
    );
}
