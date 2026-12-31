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
    drawer_label(state.hits.sections.headings[BACKGROUND])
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

fn pool_menu(state: &mut ClientShellState) {
    let title = state.hits.sections.headings[AGENTS];
    state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Right), title)]);
}

fn open_pool(state: &mut ClientShellState) {
    pool_menu(state);
    let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
        panic!("missing Agents menu");
    };
    assert_eq!(menu.items()[0].label, "Background pool...");
    assert!(choose(state, ClientContextMenuAction::ShowPool).repaint);
    assert!(state.overlay.is_none());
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
    // Synchronous geometry tests use the immediate presentation path.
    state.config.reduced_motion = true;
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
    state.sidebar_width = 34;
    state.compose(100, 32).unwrap();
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
    let heading = &frame_rows(&hovered.frame)[usize::from(title.y)];
    assert!(heading.contains("agents (1)") && heading.contains("grouped"));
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
    assert_eq!(hidden.bottom() + 1, restored.hits.sidebar_section_divider.y);
    assert_eq!(
        restored.hits.new_workspace.y,
        restored.hits.workspace_body.y
    );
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
    open_pool(&mut state);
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
        state.hits.workspace_body.bottom() + 1,
        state.hits.sections.hidden[SPACES].y
    );
    assert_eq!(list.bottom() + 2, state.hits.sidebar_section_divider.y);
    assert_eq!(
        state.hits.new_workspace.y,
        state.hits.workspaces[0].rect.bottom()
    );
    let header = state.hits.sections.hidden[SPACES];
    assert_eq!(header.x, state.hits.workspace_body.x + 1);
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
    assert!(line.contains("╭─ ▸ background (1)") && line.contains('↻'));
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
        assert_eq!(header.width, width - 2);
        state.handle_raw_events(vec![mouse(MouseEventKind::Moved, refresh)]);
        let frame = state.compose(100, 32).unwrap();
        let line = &frame_rows(&frame.frame)[usize::from(header.y)];
        assert!(
            line.contains("bg") && line.contains("(1)") && line.contains("↻╮"),
            "{line}"
        );
        assert_eq!(refresh.x, header.right() - 2);
    }
}

#[test]
fn sidebar_titles_keep_resting_position_and_show_hover_totals() {
    let mut state = local();
    state.sidebar_width = 34;
    let frame = state.compose(100, 32).unwrap();
    let buffer = frame.to_ratatui_buffer().unwrap();
    let divider = state.hits.sidebar_section_divider;
    assert_eq!(
        buffer[(divider.x, divider.y)].fg,
        crate::client::shell::space_colors::protect_foreground(
            state.config.palette.surface_dim,
            Some(state.config.palette.sidebar_bg),
            3.0,
        )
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
            crate::client::shell::space_colors::protect_foreground(
                state.config.palette.overlay0,
                Some(state.config.palette.sidebar_bg),
                4.5,
            )
        );
        state.handle_raw_events(vec![mouse(MouseEventKind::Moved, row)]);
        let hover = state.compose(100, 32).unwrap();
        let hovered = text(&hover.frame);
        assert!(hovered.contains("(1)"));
        if index == SPACES {
            assert_eq!(
                hovered.split_once(label).unwrap().0.chars().count(),
                usize::from(offset)
            );
        } else {
            let group = "agents (1) grouped";
            assert_eq!(hovered.trim(), group);
            assert_eq!(
                hovered.find(group),
                Some((usize::from(row.width) - group.len()) / 2)
            );
        }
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
fn sidebar_agent_hover_prioritizes_count_and_centers_the_visible_controls() {
    let mut state = local();
    state.config.sidebar_min_width = 12;
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    for (width, expected, sort_width) in [
        (13, "agents (1)", 0),
        (15, "agents (1) grp", 3),
        (24, "agents (1) grouped", 7),
    ] {
        state.sidebar_width = width;
        state.compose(100, 32).unwrap();
        let row = state.hits.sections.headings[AGENTS];
        state.handle_raw_events(vec![mouse(MouseEventKind::Moved, row)]);
        let frame = state.compose(100, 32).unwrap();
        let line = frame_rows(&frame.frame)[usize::from(row.y)]
            .chars()
            .skip(usize::from(row.x))
            .take(usize::from(row.width))
            .collect::<String>();
        assert_eq!(line.trim(), expected);
        assert_eq!(
            line.find(expected),
            Some((usize::from(row.width) - expected.len()) / 2)
        );
        let button = state.hits.agent_sort_toggle;
        assert_eq!(button.width, sort_width);
        if sort_width > 0 {
            assert_eq!(
                button.x,
                row.x + (row.width - expected.len() as u16) / 2 + 11
            );
            assert!(button.right() <= row.right());
        }
    }
    let row = state.hits.sections.headings[AGENTS];
    let button = state.hits.agent_sort_toggle;
    let order = state.config.agent_panel_sort;
    state.handle_raw_events(click(button));
    let frame = state.compose(100, 32).unwrap();
    assert_ne!(state.config.agent_panel_sort, order);
    assert!(frame_rows(&frame.frame)[usize::from(row.y)].contains("agents (1) priority"));
    assert!(state.hits.sections.headings[BACKGROUND].is_empty());
}

#[test]
fn sidebar_narrow_sort_cells_and_wrapped_pool_hint_with_activity_rail() {
    let mut state = local();
    state.sidebar_width = 20;
    state.set_dock_available(true, &mut ClientShellInput::default());
    state.set_pane_surface(surface());
    state.set_endpoint_methods(Some(vec![
        "agent.pool.v1".into(),
        "agent.background.v1".into(),
    ]));
    state.sections.receive_pool(Some(Vec::new()));
    state.compose(80, 45).unwrap();
    let heading = state.hits.sections.headings[AGENTS];
    assert_eq!(heading.width, 15);
    let button = state.hits.agent_sort_toggle;
    assert_eq!(button.width, 3);
    for x in button.x..button.right() {
        for (before, after) in [("grp", "pri"), ("pri", "grp")] {
            state.handle_raw_events(vec![mouse(MouseEventKind::Moved, heading)]);
            let frame = state.compose(80, 45).unwrap().to_ratatui_buffer().unwrap();
            let label = |buffer: &Buffer| {
                (button.x..button.right())
                    .map(|col| buffer[(col, heading.y)].symbol())
                    .collect::<String>()
            };
            assert_eq!(label(&frame), before);
            let mut events = click(Rect::new(x, heading.y, 1, 1));
            events.push(mouse(MouseEventKind::Moved, Rect::new(59, 3, 1, 1)));
            assert!(state.handle_raw_events(events).repaint);
            state.compose(80, 45).unwrap();
            state.handle_raw_events(vec![mouse(MouseEventKind::Moved, heading)]);
            let frame = state.compose(80, 45).unwrap().to_ratatui_buffer().unwrap();
            assert_eq!(label(&frame), after);
        }
    }
    state.sidebar_width = 18;
    state.compose(80, 45).unwrap();
    open_pool(&mut state);
    let frame = state.compose(80, 45).unwrap().to_ratatui_buffer().unwrap();
    let body = state.hits.sections.lists[BACKGROUND];
    assert_eq!(body.width, 9);
    assert!(body.height >= 3);
    for (y, hint) in (body.y..body.bottom()).zip(["Drag an", "agent", "here"]) {
        let line = (body.x..body.right())
            .map(|x| frame[(x, y)].symbol())
            .collect::<String>();
        assert_eq!(line.trim(), hint);
        assert_eq!(frame[(body.right(), y)].symbol(), "│");
    }
}

#[test]
fn sidebar_three_row_hidden_frame_keeps_bottom_on_first_folding_frame() {
    let mut state = local();
    state
        .sections
        .prefs
        .set_hidden(&ClientEndpointId::Local, SPACES, "ws_1", true);
    state.compose(100, 7).unwrap();
    let folded = state.hits.sections.hidden[SPACES];
    state.handle_raw_events(click(folded));
    state.compose(100, 7).unwrap();
    let open = state.hits.sections.hidden[SPACES];
    assert_eq!(open.y + 2, folded.y);
    state.config.reduced_motion = false;
    state.handle_raw_events(click(open));
    let frame = state.compose(100, 7).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(state.hits.sections.hidden[SPACES], open);
    assert_eq!(frame[(open.x, folded.y)].symbol(), "╰");
    assert_eq!(frame[(open.right() - 1, folded.y)].symbol(), "╯");
}

#[test]
fn sidebar_hidden_spaces_stay_anchored_while_add_follows_visible_content() {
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
        assert!(zone.bottom() <= add.y || add.bottom() <= zone.y);
        assert_eq!(add.y, state.hits.workspaces.last().unwrap().rect.bottom());
        let mut events = drag(source, zone);
        let release = events.pop().unwrap();
        state.handle_raw_events(events);
        let frame = state.compose(100, height).unwrap();
        let buffer = frame.to_ratatui_buffer().unwrap();
        assert!((add.x..add.right()).any(|x| buffer[(x, add.y)].symbol() == "+"));
        state.handle_raw_events(vec![release]);
        state.compose(100, height).unwrap();
        let header = state.hits.sections.hidden[SPACES];
        let moved = state.hits.new_workspace;
        assert_eq!(moved.y, state.hits.workspaces.last().unwrap().rect.bottom());
        assert!(moved.bottom() <= header.y);
        if height == 32 {
            assert!(moved.y < add.y);
            assert_eq!(header.bottom() + 1, state.hits.sidebar_section_divider.y);
        }
        state.handle_raw_events(click(header));
        state.compose(100, height).unwrap();
        let row = state.hits.sections.rows[0].0;
        assert_eq!(row.height, 1);
        assert_eq!(row.bottom() + 1, header.bottom());
        assert!(state.hits.new_workspace.bottom() <= state.hits.sections.hidden[SPACES].y);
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
    state.handle_raw_events(vec![mouse(MouseEventKind::Moved, agents)]);
    let frame = state.compose(100, 32).unwrap();
    let line = &frame_rows(&frame.frame)[usize::from(agents.y)];
    assert!(line.contains("agents") && line.contains("grouped"));
    assert!(!line.contains('⇩') && !line.contains('⇅'));
    open_pool(&mut state);
    state.sections.receive_pool(Some(Vec::new()));
    let frame = state.compose(100, 32).unwrap();
    let rows = frame_rows(&frame.frame);
    let divider = state.hits.sections.background_dividers[1];
    assert!(rows[usize::from(divider.y)].contains("╭─ ▾ background ─"));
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
        if supported {
            open_pool(&mut state);
        } else {
            pool_menu(&mut state);
            assert!(state.overlay.is_none());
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
        state.handle_raw_events(vec![mouse(MouseEventKind::Moved, Rect::new(60, 3, 1, 1))]);
        state.sidebar_width = width + 1;
        let frame = state.compose(100, 8).unwrap();
        let [spaces, agents, background] = state.hits.sections.headings;
        assert!(spaces.right() < agents.x && background.is_empty());
        assert_eq!(spaces.y, agents.y);
        assert_eq!(state.hits.workspaces.len(), 1);
        assert_eq!(state.hits.agents.len(), 1);
        let line = &frame_rows(&frame.frame)[usize::from(spaces.y)];
        assert!(line.contains("spaces") && line.contains("agents"));
        state.handle_raw_events(vec![mouse(MouseEventKind::Moved, agents)]);
        let hovered = state.compose(100, 8).unwrap();
        let line = &frame_rows(&hovered.frame)[usize::from(agents.y)];
        assert!(line.contains("(1)"), "{line}");
        let button = state.hits.agent_sort_toggle;
        if !button.is_empty() {
            assert!(button.x >= agents.x && button.right() <= agents.right());
            assert!(line.contains("agents (1) grp"), "{line}");
        }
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
            assert!(
                line.contains("╭─ ▾ background (1) ─") && line.contains("↻╮"),
                "{line}"
            );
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
    for height in [7, 9] {
        let mut state = local();
        state.config.prompt_new_workspace_name = false;
        state.set_endpoint_methods(Some(vec![
            "agent.pool.v1".into(),
            "workspace.create".into(),
        ]));
        state.sections.receive_pool(Some(Vec::new()));
        state
            .sections
            .prefs
            .set_hidden(&ClientEndpointId::Local, SPACES, "ws_1", true);
        state.compose(100, height).unwrap();
        open_pool(&mut state);
        state.compose(100, height).unwrap();
        let add_y = state.hits.new_workspace.y;
        state.handle_raw_events(click(state.hits.sections.hidden[SPACES]));
        state.compose(100, height).unwrap();
        let add = state.hits.new_workspace;
        let launcher = state.hits.global_launcher;
        assert_eq!(add.y, add_y);
        assert!(!add.is_empty() && !launcher.is_empty());
        assert_eq!(add.y, launcher.y);
        assert!(add.right() <= launcher.x);
        assert!(add.bottom() <= state.hits.sections.hidden[SPACES].y);
        assert!(!state.hits.sections.lists[BACKGROUND].is_empty());
        let row = state.hits.sections.rows[0].0;
        assert!(add.bottom() <= row.y);
        let input = state.handle_raw_events(click(Rect::new(add.right() - 1, add.y, 1, 1)));
        assert!(matches!(input.actions.as_slice(),
            [ClientShellAction::Endpoint { request, .. }]
            if matches!(request.method, Method::WorkspaceCreate(_))));
        state.handle_raw_events(drag(row, state.hits.sections.headings[SPACES]));
        state.compose(100, height).unwrap();
        assert_eq!(state.hits.workspaces[0].workspace_id, "ws_1");
        if height == 7 {
            assert_eq!(state.hits.agent_body.height, 2);
        }
    }
}

#[test]
fn sidebar_compact_minimum_width_keeps_pool_and_refresh_clickable() {
    let mut state = local();
    state.config.sidebar_min_width = 12;
    state.sidebar_width = 12;
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.sections.receive_pool(Some(Vec::new()));
    state.compose(100, 8).unwrap();
    assert!(state.hits.agent_sort_toggle.is_empty());
    open_pool(&mut state);
    let frame = state.compose(100, 8).unwrap();
    let header = state.hits.sections.headings[BACKGROUND];
    assert_eq!(header.width, 9);
    assert!(frame_rows(&frame.frame)[usize::from(header.y)].contains("▾ bg"));
    let input = state.handle_raw_events(click(state.hits.sections.refresh));
    assert!(
        matches!(input.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
        if matches!(request.method, Method::AgentPool(_)))
    );
}

#[test]
fn sidebar_drawers_slide_between_anchored_frames_and_stop_ticking() {
    use std::time::Duration;
    let ms = Duration::from_millis;
    for index in [SPACES, AGENTS, BACKGROUND] {
        let mut state = local();
        if index == BACKGROUND {
            state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
            state.sections.receive_pool(Some(pool()));
            state.compose(100, 32).unwrap();
            state.handle_raw_events(click(background_title(&state)));
            assert!(state.sections.slide_deadline().is_none());
        } else {
            let id = if index == SPACES { "ws_1" } else { "pane_1" };
            state
                .sections
                .prefs
                .set_hidden(&ClientEndpointId::Local, index, id, true);
        }
        state.config.reduced_motion = false;
        let header = |s: &ClientShellState| {
            if index == BACKGROUND {
                s.hits.sections.headings[index]
            } else {
                s.hits.sections.hidden[index]
            }
        };
        let frame = state.compose(100, 32).unwrap();
        let folded = header(&state);
        let add = state.hits.new_workspace;
        assert!(frame_rows(&frame.frame)[usize::from(folded.y)].contains("╭─ ▸ "));
        state.handle_raw_events(click(drawer_label(folded)));
        let first = state.sections.slide_deadline().unwrap();
        assert_eq!(state.timer_delay(first - ms(10)), ms(10));
        state.compose(100, 32).unwrap();
        assert_eq!(header(&state), folded);
        assert!(state.tick_sidebar_slides(first + ms(40)));
        state.compose(100, 32).unwrap();
        let middle = header(&state);
        assert_eq!(state.hits.new_workspace, add);
        assert!(state.tick_sidebar_slides(first + ms(100)));
        let expanded = state.compose(100, 32).unwrap();
        let open = header(&state);
        assert!(open.y < middle.y && middle.y < folded.y);
        assert_eq!((open.x, open.width), (folded.x, folded.width));
        assert_eq!(state.hits.new_workspace, add);
        assert_eq!(state.hits.sections.lists[index].bottom(), folded.y);
        assert!(frame_rows(&expanded.frame)[usize::from(open.y)].contains("╭─ ▾ "));
        assert!(!state.tick_sidebar_slides(first + ms(120)));
        assert_eq!(state.timer_delay(first + ms(120)), ms(100));

        let before = expanded.to_ratatui_buffer().unwrap();
        state.handle_raw_events(vec![mouse(MouseEventKind::Moved, open)]);
        let hovered = state.compose(100, 32).unwrap().to_ratatui_buffer().unwrap();
        for (x, y) in [
            (open.x + 3, open.y),
            (open.x, open.y + 1),
            (open.right() - 1, folded.y),
        ] {
            assert_eq!(hovered[(x, y)].fg, state.config.palette.accent);
        }
        let list = state.hits.sections.lists[index];
        for x in list.x..list.right() {
            assert_eq!(hovered[(x, list.y)], before[(x, list.y)]);
        }
        state.handle_raw_events(click(drawer_label(open)));
        let first = state.sections.slide_deadline().unwrap();
        assert!(state.tick_sidebar_slides(first + ms(40)));
        state.compose(100, 32).unwrap();
        assert_eq!(header(&state), middle);
        assert!(state.tick_sidebar_slides(first + ms(100)));
        state.compose(100, 32).unwrap();
        assert_eq!(header(&state), folded);
        assert!(state.hits.sections.lists[index].is_empty());
        assert!(state.sections.slide_deadline().is_none());
    }
}

fn drawer_label(header: Rect) -> Rect {
    Rect::new(header.x + 4, header.y, 1, 1)
}

#[test]
fn sidebar_empty_drawer_reverses_in_place_and_reduced_motion_finishes_immediately() {
    use std::time::Duration;
    let mut state = local();
    state.config.reduced_motion = false;
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.sections.receive_pool(Some(Vec::new()));
    state.compose(100, 32).unwrap();
    let body = state.hits.agent_body;
    open_pool(&mut state);
    let first = state.sections.slide_deadline().unwrap();
    assert!(state.tick_sidebar_slides(first + Duration::from_millis(40)));
    state.compose(100, 32).unwrap();
    let middle = state.hits.sections.headings[BACKGROUND];
    assert_eq!(middle.y + 3, body.bottom());
    state.handle_raw_events(click(background_title(&state)));
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.sections.headings[BACKGROUND], middle);
    state.config.reduced_motion = true;
    state.compose(100, 32).unwrap();
    assert_eq!(state.hits.agent_body, body);
    assert!(state.sections.slide_deadline().is_none());
    open_pool(&mut state);
    state.compose(100, 32).unwrap();
    assert_eq!(
        state.hits.sections.headings[BACKGROUND].y + 6,
        body.bottom()
    );
    assert!(state.sections.slide_deadline().is_none());
}

#[test]
fn sidebar_agents_menu_rechecks_generation_and_opens_populated_drawer_idempotently() {
    let mut state = local();
    state.set_endpoint_methods(Some(vec!["agent.pool.v1".into()]));
    state.sections.receive_pool(Some(pool()));
    state.compose(100, 32).unwrap();
    state.handle_raw_events(click(background_title(&state)));
    state.compose(100, 32).unwrap();
    pool_menu(&mut state);
    let generation = state.active_snapshot_generation;
    state.active_snapshot_generation = Some(generation.unwrap_or_default() + 1);
    assert!(choose(&mut state, ClientContextMenuAction::ShowPool)
        .actions
        .is_empty());
    state.active_snapshot_generation = generation;
    state.compose(100, 32).unwrap();
    assert!(state.hits.sections.lists[BACKGROUND].is_empty());
    for _ in 0..2 {
        open_pool(&mut state);
        state.compose(100, 32).unwrap();
        assert_eq!(state.hits.sections.lists[BACKGROUND].height, 2);
    }
}

#[test]
fn sidebar_add_follows_machine_and_branch_rows_and_survives_a_full_viewport() {
    let (mut state, remote) = state_with_remote();
    state.compose(100, 40).unwrap();
    let last = state.hits.workspaces.last().unwrap();
    assert_eq!(last.endpoint_id, remote);
    assert!(last.rect.height > 1);
    assert_eq!(state.hits.new_workspace.y, last.rect.bottom());
    state.collapsed_endpoints.insert(remote);
    state.compose(100, 40).unwrap();
    let machine = state.hits.machines.last().unwrap();
    assert_eq!(state.hits.new_workspace.y, machine.rect.bottom());

    let mut state = local();
    let mut s = snapshot();
    s.workspaces[0].branch = None;
    for n in 2..=18 {
        let mut ws = s.workspaces[0].clone();
        ws.workspace_id = format!("ws_{n}");
        ws.focused = false;
        s.workspaces.push(ws);
    }
    state.set_snapshot(Box::new(s));
    state.config.spaces.row_gap = 0;
    state
        .sections
        .prefs
        .set_hidden(&ClientEndpointId::Local, SPACES, "ws_18", true);
    state.compose(100, 32).unwrap();
    for expanded in [false, true] {
        let last = state.hits.workspaces.last().unwrap();
        let add = state.hits.new_workspace;
        assert!(state.hits.workspace_max_scroll > 0);
        assert_eq!(last.rect.bottom(), add.y);
        assert!(add.bottom() <= state.hits.sections.hidden[SPACES].y);
        let zone = state.hits.hide_zone(SPACES);
        assert!(add.bottom() <= zone.y);
        if expanded {
            assert_eq!(zone.height, 3);
            let id = last.workspace_id.clone();
            let mut events = drag(last.rect, zone);
            let release = events.pop().unwrap();
            state.handle_raw_events(events);
            let frame = state.compose(100, 32).unwrap();
            let rows = frame_rows(&frame.frame);
            assert!(rows[usize::from(add.y)].contains('+'));
            assert!(rows[usize::from(zone.y + 1)].contains("Release to hide"));
            assert!(rows[usize::from(zone.bottom() - 1)].contains("╯"));
            assert_eq!(state.hits.new_workspace, add);
            assert_eq!(state.sections.press.as_ref().unwrap().over, Some(zone));
            state.handle_raw_events(vec![release]);
            assert!(state
                .sections
                .prefs
                .hidden(&ClientEndpointId::Local, SPACES, &id));
        } else {
            state.handle_raw_events(click(state.hits.sections.hidden[SPACES]));
            state.compose(100, 32).unwrap();
        }
    }
}

fn empty_workspace_snapshot() -> ClientShellSnapshot {
    let mut s = snapshot();
    s.workspaces.clear();
    s.tabs.clear();
    s.panes.clear();
    s.agents.clear();
    s.focused_workspace_id = None;
    s.focused_tab_id = None;
    s.focused_pane_id = None;
    s
}

fn empty_workspace_surface() -> crate::protocol::PaneSurfaceFrame {
    let mut s = surface();
    s.frame = crate::protocol::FrameData::from_ratatui_buffer_with_hyperlinks(
        &ratatui::buffer::Buffer::empty(Rect::new(0, 0, 4, 2)),
        None,
        &[],
    );
    s.panes.clear();
    s.splits.clear();
    s
}

#[test]
fn empty_workspace_compose_shows_center_action_and_preserves_sidebar_add() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.config.reduced_motion = true;
    state.config.prompt_new_workspace_name = false;
    state.set_snapshot(Box::new(empty_workspace_snapshot()));
    state.set_pane_surface(empty_workspace_surface());
    let frame = state.compose(100, 32).unwrap();

    let action = state.hits.empty_workspace_action;
    assert!(!action.is_empty());
    let rows = frame_rows(&frame.frame);
    let row = &rows[usize::from(action.y)];
    assert!(row.contains("New Space"));
    assert!(row.contains('+'));

    let sidebar_add = state.hits.new_workspace;
    assert!(!sidebar_add.is_empty());
    assert_ne!(sidebar_add, action);

    let input = state.handle_raw_events(click(action));
    assert!(
        matches!(input.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, Method::WorkspaceCreate(_)))
    );

    let input = state.handle_raw_events(click(sidebar_add));
    assert!(
        matches!(input.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
        if matches!(&request.method, Method::WorkspaceCreate(_)))
    );
}

#[test]
fn empty_workspace_opaque_background_and_non_empty_terminal_preserved() {
    // Opaque: uncovered area gets panel_bg (assert beside button, not button itself).
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.config.reduced_motion = true;
    state.config.theme_runtime.mode = crate::config::ThemeMode::Fixed;
    state.config.theme_runtime.transparent = false;
    state.set_snapshot(Box::new(empty_workspace_snapshot()));
    state.set_pane_surface(empty_workspace_surface());
    let frame = state.compose(100, 32).unwrap();
    let buf = frame.to_ratatui_buffer().unwrap();
    let action = state.hits.empty_workspace_action;
    assert!(!action.is_empty());
    let beside_x = action.right().min(buf.area.width.saturating_sub(1));
    let beside_y = action.y;
    let beside = &buf[(beside_x, beside_y)];
    assert_ne!(beside.bg, ratatui::style::Color::Reset);

    // Transparent: uncovered area keeps Reset.
    let mut transparent = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    transparent.config.reduced_motion = true;
    transparent.config.theme_runtime.transparent = true;
    transparent.config.theme_runtime.mode = crate::config::ThemeMode::Transparent;
    transparent.set_snapshot(Box::new(empty_workspace_snapshot()));
    transparent.set_pane_surface(empty_workspace_surface());
    let frame = transparent.compose(100, 32).unwrap();
    let buf = frame.to_ratatui_buffer().unwrap();
    let action = transparent.hits.empty_workspace_action;
    assert!(!action.is_empty());
    let y = action.y.saturating_sub(2);
    let x = action.x;
    assert_eq!(buf[(x, y)].bg, ratatui::style::Color::Reset);

    // Non-empty terminal content preserved.
    let mut live = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    live.config.reduced_motion = true;
    live.set_snapshot(Box::new(snapshot()));
    live.set_pane_surface(surface());
    let frame = live.compose(100, 32).unwrap();
    let rows = frame_rows(&frame.frame);
    assert!(rows.iter().any(|row| row.contains("LIVE")));
}

#[test]
fn opaque_split_separator_maps_reset_defaults_but_keeps_explicit_colors() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.config.reduced_motion = true;
    state.config.theme_runtime.mode = crate::config::ThemeMode::Fixed;
    state.config.theme_runtime.transparent = false;
    state.set_snapshot(Box::new(snapshot()));

    let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 20, 5));
    for y in 0..5 {
        for x in 0..20 {
            buf[(x, y)].set_symbol("x");
            buf[(x, y)].set_fg(ratatui::style::Color::Reset);
            buf[(x, y)].set_bg(ratatui::style::Color::Reset);
        }
    }
    // Explicit color on a content cell should survive opaque mapping.
    buf[(8, 1)].set_fg(ratatui::style::Color::Red);
    buf[(8, 1)].set_bg(ratatui::style::Color::Blue);

    let mut frame =
        crate::protocol::FrameData::from_ratatui_buffer_with_hyperlinks(&buf, None, &[]);
    let reset = crate::protocol::color_to_u32(ratatui::style::Color::Reset);
    // Ensure separator-adjacent cells are reset (separator path still maps it).
    for y in 0..5u16 {
        frame.cells[usize::from(y) * 20 + 9].fg = reset;
        frame.cells[usize::from(y) * 20 + 9].bg = reset;
        frame.cells[usize::from(y) * 20 + 10].fg = reset;
        frame.cells[usize::from(y) * 20 + 10].bg = reset;
        frame.cells[usize::from(y) * 20 + 11].fg = reset;
        frame.cells[usize::from(y) * 20 + 11].bg = reset;
    }

    let surface = crate::protocol::PaneSurfaceFrame {
        boot_id: "boot-1".into(),
        projection_revision: 1,
        surface_revision: 1,
        frame,
        panes: vec![
            crate::protocol::PaneSurfacePane {
                pane_id: "pane_1".into(),
                content_revision: 0,
                rect: crate::protocol::SurfaceRect {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 5,
                },
                inner_rect: crate::protocol::SurfaceRect {
                    x: 0,
                    y: 0,
                    width: 9,
                    height: 5,
                },
                scrollbar_rect: None,
                scroll: None,
                focused: true,
                mouse_reporting: false,
                sgr_pixel_mouse: false,
                alternate_screen_active: false,
                pixel_width: 0,
                pixel_height: 0,
            },
            PaneSurfacePane {
                pane_id: "pane_2".into(),
                content_revision: 0,
                rect: crate::protocol::SurfaceRect {
                    x: 10,
                    y: 0,
                    width: 10,
                    height: 5,
                },
                inner_rect: crate::protocol::SurfaceRect {
                    x: 11,
                    y: 0,
                    width: 9,
                    height: 5,
                },
                scrollbar_rect: None,
                scroll: None,
                focused: false,
                mouse_reporting: false,
                sgr_pixel_mouse: false,
                alternate_screen_active: false,
                pixel_width: 0,
                pixel_height: 0,
            },
        ],
        splits: vec![crate::protocol::PaneSurfaceSplit {
            direction: crate::protocol::PaneSurfaceSplitDirection::Horizontal,
            pos: 10,
            area: crate::protocol::SurfaceRect {
                x: 0,
                y: 0,
                width: 20,
                height: 5,
            },
            hit_rect: crate::protocol::SurfaceRect {
                x: 10,
                y: 0,
                width: 1,
                height: 5,
            },
            path: Vec::new(),
        }],
        popup: None,
        graphics: crate::protocol::SurfaceGraphicsScene::default(),
    };
    state.set_pane_surface(surface);
    let frame = state.compose(100, 32).unwrap();
    let out = frame.frame;
    assert_eq!(state.hits.panes.len(), 2);
    let sep_x = state.hits.panes[0].rect.right();
    let left_x = sep_x.saturating_sub(1);
    let right_x = sep_x.saturating_add(1);
    let y = state.hits.panes[0].rect.y + 1;
    let idx = |x: u16, y: u16| usize::from(y) * usize::from(out.width) + usize::from(x);
    let panel_bg = crate::protocol::color_to_u32(state.config.palette.panel_bg);
    let text_fg = crate::protocol::color_to_u32(state.config.palette.text);
    assert_eq!(out.cells[idx(sep_x, y)].bg, panel_bg);
    assert_eq!(out.cells[idx(left_x, y)].bg, panel_bg);
    assert_eq!(out.cells[idx(left_x, y)].fg, text_fg);
    assert_eq!(out.cells[idx(right_x, y)].bg, panel_bg);
    assert_eq!(out.cells[idx(right_x, y)].fg, text_fg);

    let explicit_y = state.hits.panes[0].rect.y + 1;
    let explicit_x = state.hits.panes[0].rect.x + 8;
    assert_eq!(
        out.cells[idx(explicit_x, explicit_y)].fg,
        crate::protocol::color_to_u32(ratatui::style::Color::Red)
    );
    assert_eq!(
        out.cells[idx(explicit_x, explicit_y)].bg,
        crate::protocol::color_to_u32(ratatui::style::Color::Blue)
    );
}

#[test]
fn terminal_surface_reset_defaults_follow_theme_only_when_opaque() {
    fn compose(transparent: bool) -> (ClientShellState, crate::protocol::FrameData) {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.config.reduced_motion = true;
        state.config.theme_runtime.mode = if transparent {
            crate::config::ThemeMode::Transparent
        } else {
            crate::config::ThemeMode::Fixed
        };
        state.config.theme_runtime.transparent = transparent;
        state.set_snapshot(Box::new(snapshot()));

        let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 4, 2));
        for y in 0..2 {
            for x in 0..4 {
                buf[(x, y)].set_symbol("x");
                buf[(x, y)].set_fg(ratatui::style::Color::Reset);
                buf[(x, y)].set_bg(ratatui::style::Color::Reset);
            }
        }
        buf[(1, 0)].set_symbol("界");
        buf[(2, 0)].set_symbol("R");
        buf[(2, 0)].set_style(
            ratatui::style::Style::default()
                .fg(ratatui::style::Color::Rgb(1, 2, 3))
                .bg(ratatui::style::Color::Indexed(7))
                .add_modifier(ratatui::style::Modifier::REVERSED | ratatui::style::Modifier::BOLD),
        );
        buf[(3, 1)].set_symbol("G");

        let mut pane = surface();
        pane.frame =
            crate::protocol::FrameData::from_ratatui_buffer_with_hyperlinks(&buf, None, &[]);
        pane.panes[0].rect.width = 4;
        pane.panes[0].rect.height = 2;
        pane.panes[0].inner_rect.width = 4;
        pane.panes[0].inner_rect.height = 2;
        state.set_pane_surface(pane);
        let frame = state.compose(100, 32).unwrap().frame;
        (state, frame)
    }

    let reset = crate::protocol::color_to_u32(ratatui::style::Color::Reset);
    let (opaque_state, opaque) = compose(false);
    let (_transparent_state, transparent) = compose(true);
    let pane = opaque_state.hits.panes[0].inner_rect;
    let idx = |frame: &crate::protocol::FrameData, x: u16, y: u16| {
        usize::from(y) * usize::from(frame.width) + usize::from(x)
    };
    let text_fg = crate::protocol::color_to_u32(opaque_state.config.palette.text);
    let panel_bg = crate::protocol::color_to_u32(opaque_state.config.palette.panel_bg);

    let ox = pane.x;
    let oy = pane.y;
    // Reset default cell maps to theme in opaque mode, stays reset in transparent.
    let o_reset = &opaque.cells[idx(&opaque, ox, oy)];
    let t_reset = &transparent.cells[idx(&transparent, ox, oy)];
    assert_eq!(o_reset.symbol, "x");
    assert_eq!(o_reset.fg, text_fg);
    assert_eq!(o_reset.bg, panel_bg);
    assert_eq!(t_reset.symbol, "x");
    assert_eq!(t_reset.fg, reset);
    assert_eq!(t_reset.bg, reset);

    // Wide/unicode symbol preserved.
    assert_eq!(opaque.cells[idx(&opaque, ox + 1, oy)].symbol, "界");
    assert_eq!(
        transparent.cells[idx(&transparent, ox + 1, oy)].symbol,
        "界"
    );

    // Explicit colors and modifiers preserved in both modes.
    let o_explicit = &opaque.cells[idx(&opaque, ox + 2, oy)];
    let t_explicit = &transparent.cells[idx(&transparent, ox + 2, oy)];
    assert_eq!(o_explicit.symbol, "R");
    assert_eq!(
        o_explicit.fg,
        crate::protocol::color_to_u32(ratatui::style::Color::Rgb(1, 2, 3))
    );
    assert_eq!(
        o_explicit.bg,
        crate::protocol::color_to_u32(ratatui::style::Color::Indexed(7))
    );
    assert_eq!(
        o_explicit.modifier,
        crate::protocol::modifier_to_u16(
            ratatui::style::Modifier::REVERSED | ratatui::style::Modifier::BOLD
        )
    );
    assert_eq!(t_explicit.fg, o_explicit.fg);
    assert_eq!(t_explicit.bg, o_explicit.bg);
    assert_eq!(t_explicit.modifier, o_explicit.modifier);

    // Another reset cell also maps (not a one-off).
    let o_reset2 = &opaque.cells[idx(&opaque, ox + 3, oy + 1)];
    let t_reset2 = &transparent.cells[idx(&transparent, ox + 3, oy + 1)];
    assert_eq!(o_reset2.symbol, "G");
    assert_eq!(o_reset2.fg, text_fg);
    assert_eq!(o_reset2.bg, panel_bg);
    assert_eq!(t_reset2.fg, reset);
    assert_eq!(t_reset2.bg, reset);
}
