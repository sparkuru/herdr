use super::*;
use crate::api::schema::Method;
use crossterm::event::{MouseButton, MouseEventKind};
use ClientContextMenuAction as Action;

fn pane_state(methods: Option<Vec<&str>>) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.config.confirm_close = false;
    let mut projected = snapshot();
    projected.panes.push(ClientShellPane {
        pane_id: "pane_2".into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_1".into(),
        label: None,
        cwd: Some("/repo".into()),
        foreground_cwd: Some("/repo".into()),
        focused: false,
        right_click_passthrough: false,
    });
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state.set_endpoint_methods(methods.map(|methods| {
        methods
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<String>>()
    }));
    state
}

fn open_pane_menu(state: &mut ClientShellState, pane_id: &str) -> FrameData {
    state.overlay = None;
    state.open_pane_context_menu(pane_id.into(), 2, 2);
    state.compose(106, 30).expect("pane context menu").frame
}

fn items(state: &ClientShellState) -> Vec<ClientContextMenuItem<'_>> {
    let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
        panic!("expected pane context menu");
    };
    menu.items()
}

fn actions(state: &ClientShellState) -> Vec<Action> {
    items(state).into_iter().map(|item| item.action).collect()
}

fn mouse(kind: MouseEventKind, rect: Rect) -> RawInputEvent {
    RawInputEvent::Mouse(MouseEvent {
        kind,
        column: rect.x + 1,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    })
}

fn click(state: &mut ClientShellState, rect: Rect) -> ClientShellInput {
    state.handle_raw_events(vec![mouse(MouseEventKind::Down(MouseButton::Left), rect)])
}

fn sorted_rows(state: &ClientShellState) -> Vec<(Rect, usize)> {
    let mut rows = state.hits.context_menu_rows.clone();
    rows.sort_by_key(|(rect, _)| rect.y);
    rows
}

fn assert_only_actionable(items: &[ClientContextMenuItem<'_>]) {
    assert!(!items.is_empty());
    for item in items {
        assert!(!item.label.trim().is_empty());
        assert!(!item
            .label
            .chars()
            .all(|c| matches!(c, '─' | '━' | '┄' | '┅' | '┈' | '┉' | '╌' | '╍' | '-' | '—')));
        assert!(!matches!(item.action, Action::Dismiss));
    }
}

#[test]
fn pane_menu_keeps_conditional_items_and_close_last() {
    let category_methods = || {
        Some(vec![
            "pane.relocate.v1",
            "agent.background.v1",
            "pane.get",
            "agent.pool.v1",
        ])
    };

    let mut state = pane_state(None);
    open_pane_menu(&mut state, "pane_1");
    let minimal = items(&state);
    assert_only_actionable(&minimal);
    let minimal_actions = minimal.iter().map(|item| item.action).collect::<Vec<_>>();
    assert_eq!(minimal_actions.len(), 8);
    for expected in [
        Action::RenamePane,
        Action::SplitRight,
        Action::SplitDown,
        Action::Zoom,
        Action::ToggleRightClickPassthrough,
        Action::NoteOpen(NoteScopeTarget::Tab),
        Action::NoteOpen(NoteScopeTarget::Global),
        Action::ClosePane,
    ] {
        assert!(minimal_actions.contains(&expected), "missing {expected:?}");
    }
    assert_eq!(minimal_actions.last(), Some(&Action::ClosePane));
    assert!(!minimal_actions.contains(&Action::ClearPaneName));
    assert!(!minimal_actions.contains(&Action::SwapWithFocusedPane));
    assert!(!minimal_actions.contains(&Action::Background));
    assert!(!minimal_actions
        .iter()
        .any(|action| matches!(action, Action::RecoverImage(..))));

    let mut state = pane_state(category_methods());
    state.snapshot.as_mut().unwrap().panes[0].label = Some("build".into());
    state.staged_image = Some(StagedPaneImage {
        pane_id: "pane_1".into(),
        image: 7,
        request: None,
    });
    open_pane_menu(&mut state, "pane_1");
    let full = items(&state);
    assert_only_actionable(&full);
    let full_actions = full.iter().map(|item| item.action).collect::<Vec<_>>();
    for expected in [
        Action::RenamePane,
        Action::ClearPaneName,
        Action::RecoverImage(7, ImageRecovery::Copy),
        Action::RecoverImage(7, ImageRecovery::Reinsert),
        Action::SplitRight,
        Action::SplitDown,
        Action::Zoom,
        Action::ToggleRightClickPassthrough,
        Action::LocalMove,
        Action::Background,
        Action::Details,
        Action::CopyId,
        Action::ClosePane,
    ] {
        assert!(full_actions.contains(&expected), "missing {expected:?}");
    }
    assert_eq!(full_actions.last(), Some(&Action::ClosePane));
    assert_eq!(
        full_actions
            .iter()
            .filter(|action| **action == Action::ClosePane)
            .count(),
        1
    );

    state.snapshot.as_mut().unwrap().panes[0].label = None;
    state.staged_image = None;
    open_pane_menu(&mut state, "pane_1");
    let reduced = actions(&state);
    assert!(!reduced.contains(&Action::ClearPaneName));
    assert!(!reduced
        .iter()
        .any(|action| matches!(action, Action::RecoverImage(..))));
    assert!(reduced.contains(&Action::Background));
    assert_eq!(reduced.last(), Some(&Action::ClosePane));

    let mut state = pane_state(None);
    open_pane_menu(&mut state, "pane_2");
    let swap_actions = actions(&state);
    assert!(swap_actions.contains(&Action::SwapWithFocusedPane));
    assert_eq!(swap_actions.last(), Some(&Action::ClosePane));
    open_pane_menu(&mut state, "pane_1");
    assert!(!actions(&state).contains(&Action::SwapWithFocusedPane));
}

#[test]
fn pane_menu_separators_have_no_action_and_keep_row_mapping() {
    let mut state = pane_state(Some(vec![
        "pane.relocate.v1",
        "agent.background.v1",
        "pane.get",
        "agent.pool.v1",
    ]));
    state.snapshot.as_mut().unwrap().panes[0].label = Some("build".into());
    state.staged_image = Some(StagedPaneImage {
        pane_id: "pane_1".into(),
        image: 7,
        request: None,
    });
    let frame = open_pane_menu(&mut state, "pane_1");
    let rendered_rows = frame_rows(&frame);
    let labels = items(&state)
        .into_iter()
        .map(|item| item.label.to_owned())
        .collect::<Vec<_>>();
    let rows = sorted_rows(&state);
    assert_eq!(rows.len(), labels.len());
    let mut separators = Vec::new();
    for (offset, (rect, index)) in rows.iter().enumerate() {
        assert!(
            rendered_rows[usize::from(rect.y)].contains(labels[*index].as_str()),
            "row at y {} should render item {index}",
            rect.y
        );
        assert_eq!(*index, offset, "actionable rows must map to item indices");
        if let Some((previous, _)) = rows.get(offset.wrapping_sub(1)) {
            let gap = rect.y.saturating_sub(previous.y);
            assert!(gap >= 1);
            assert!(gap <= 2, "separator rows should not collapse or stack");
            if gap == 2 {
                separators.push(Rect {
                    y: previous.y + 1,
                    ..*rect
                });
            }
        }
    }
    assert!(!separators.is_empty(), "pane groups need a separator");
    assert_eq!(separators, state.hits.context_menu_separators);
    for separator in &separators {
        let rendered = rendered_rows[usize::from(separator.y)]
            .chars()
            .skip(usize::from(separator.x))
            .take(usize::from(separator.width))
            .collect::<String>();
        assert!(!rendered.is_empty());
        assert!(
            rendered.chars().all(|c| c == '─'),
            "separator row should render a continuous rule"
        );
    }
    let close_index = actions(&state)
        .iter()
        .position(|action| *action == Action::ClosePane)
        .expect("close pane item");
    let close = rows
        .iter()
        .find(|(_, index)| *index == close_index)
        .copied()
        .expect("close pane row");
    assert_eq!(rows.last(), Some(&close));
    assert!(
        separators
            .iter()
            .any(|separator| separator.y + 1 == close.0.y),
        "close pane must be isolated from the preceding group"
    );
    for separator in &separators {
        open_pane_menu(&mut state, "pane_1");
        let outcome = click(&mut state, *separator);
        assert!(
            outcome.actions.is_empty(),
            "separator must not trigger an action"
        );
        assert!(outcome.requests.is_empty());
    }

    let frame = open_pane_menu(&mut state, "pane_1");
    let rows = sorted_rows(&state);
    let background_index = actions(&state)
        .iter()
        .position(|action| *action == Action::Background)
        .expect("organization background item");
    let background_row = rows
        .iter()
        .find(|(_, index)| *index == background_index)
        .expect("background row")
        .0;
    assert!(frame_rows(&frame)[usize::from(background_row.y)]
        .contains(labels[background_index].as_str()));
    let outcome = click(&mut state, background_row);
    assert!(
        matches!(outcome.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
            if matches!(&request.method, Method::AgentBackground(target) if target.pane_id == "pane_1")),
        "displayed organization row must dispatch its own action"
    );

    let mut close_state = pane_state(Some(vec![
        "pane.relocate.v1",
        "agent.background.v1",
        "pane.get",
        "agent.pool.v1",
        "pane.close",
    ]));
    open_pane_menu(&mut close_state, "pane_1");
    let close_index = items(&close_state)
        .iter()
        .position(|item| item.action == Action::ClosePane)
        .expect("close pane item");
    let close_row = close_state
        .hits
        .context_menu_rows
        .iter()
        .find(|(_, index)| *index == close_index)
        .expect("close row")
        .0;
    let separator = close_state
        .hits
        .context_menu_separators
        .iter()
        .find(|rect| rect.y + 1 == close_row.y)
        .expect("close row must be separated from the preceding group");
    assert_eq!(separator.y + 1, close_row.y);
    let outcome = click(&mut close_state, close_row);
    let close_methods = outcome
        .actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => Some(&request.method),
            _ => None,
        })
        .filter(|method| !matches!(method, Method::TabFocus(_) | Method::PaneFocus(_)))
        .collect::<Vec<_>>();
    assert!(
        matches!(close_methods.as_slice(), [Method::PaneClose(target)] if target.pane_id == "pane_1"),
        "close row after separator must dispatch close to pane_1"
    );
    assert!(outcome.requests.is_empty());
    assert!(!matches!(
        close_state.overlay,
        Some(ClientShellOverlay::ConfirmClose(_))
    ));

    let mut unsupported = pane_state(Some(vec!["pane.relocate.v1", "pane.get"]));
    open_pane_menu(&mut unsupported, "pane_1");
    let close_index = items(&unsupported)
        .iter()
        .position(|item| item.action == Action::ClosePane)
        .expect("close pane item");
    let close_row = unsupported
        .hits
        .context_menu_rows
        .iter()
        .find(|(_, index)| *index == close_index)
        .expect("close row")
        .0;
    let outcome = click(&mut unsupported, close_row);
    assert!(
        outcome.actions.iter().all(|action| !matches!(
            action,
            ClientShellAction::Endpoint { request, .. }
                if matches!(request.method, Method::PaneClose(_))
        )),
        "missing pane.close capability must not dispatch close"
    );
    assert!(outcome.requests.is_empty());
}

#[test]
fn pane_menu_minimal_groups_stay_compact_and_keyboard_reaches_close() {
    let mut state = pane_state(None);
    open_pane_menu(&mut state, "pane_1");
    let count = items(&state).len();
    let rows = sorted_rows(&state);
    assert_eq!(rows.len(), count);
    for pair in rows.windows(2) {
        let gap = pair[1].0.y.saturating_sub(pair[0].0.y);
        assert!(
            (1..=2).contains(&gap),
            "empty groups must not create extra separators"
        );
    }
    let close = rows
        .iter()
        .find(|(_, index)| actions(&state).get(*index) == Some(&Action::ClosePane))
        .copied()
        .expect("close row");
    assert_eq!(rows.last(), Some(&close));
    assert_eq!(close.0.y.saturating_sub(rows[rows.len() - 2].0.y), 2);

    for step in 1..count {
        state.handle_input_bytes(b"\x1b[B");
        let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
            panic!("keyboard navigation must keep the menu open");
        };
        assert_eq!(menu.highlighted, step);
    }
    let outcome = state.handle_input_bytes(b"\r");
    assert!(
        matches!(outcome.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
            if matches!(&request.method, Method::PaneClose(target) if target.pane_id == "pane_1")),
        "keyboard selection must land on the action at the highlighted index"
    );
}

fn highlighted(state: &ClientShellState) -> usize {
    let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
        panic!("expected pane context menu");
    };
    menu.highlighted
}

#[test]
fn pane_menu_fits_small_window_corners_and_keeps_rows_clickable() {
    let (cols, rows) = (80u16, 8u16);
    let mut state = pane_state(None);
    for (x, y) in [(1, 1), (cols - 1, 1), (1, rows - 1), (cols - 1, rows - 1)] {
        state.overlay = None;
        state.open_pane_context_menu("pane_1".into(), x, y);
        let frame = state
            .compose(cols, rows)
            .expect("small window pane menu")
            .frame;
        let rendered_rows = frame_rows(&frame);
        let menu_rows = sorted_rows(&state);
        assert!(!menu_rows.is_empty(), "small window must show rows");
        for (rect, _) in &menu_rows {
            assert!(rect.width > 0 && rect.height == 1);
            assert!(usize::from(rect.bottom()) <= rendered_rows.len());
            assert!(usize::from(rect.right()) <= usize::from(frame.width));
        }
        for rect in &state.hits.context_menu_separators {
            assert!(usize::from(rect.bottom()) <= rendered_rows.len());
            assert!(usize::from(rect.right()) <= usize::from(frame.width));
        }

        let labels = items(&state)
            .into_iter()
            .map(|item| item.label.to_owned())
            .collect::<Vec<_>>();
        let split_index = actions(&state)
            .iter()
            .position(|action| *action == Action::SplitRight)
            .expect("split right item");
        let split_row = menu_rows
            .iter()
            .find(|(_, index)| *index == split_index)
            .copied()
            .expect("top item visible in small window");
        assert!(
            rendered_rows[usize::from(split_row.0.y)].contains(labels[split_index].as_str()),
            "corner menu row must render its anchored item"
        );
        let outcome = click(&mut state, split_row.0);
        assert!(outcome.requests.is_empty());
        assert!(
            matches!(outcome.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
                if matches!(&request.method, Method::PaneSplit(params)
                    if params.target_pane_id.as_deref() == Some("pane_1")
                        && params.direction == crate::api::schema::SplitDirection::Right)),
            "corner menu row must dispatch its own action"
        );
        assert!(state.overlay.is_none());
    }
}

#[test]
fn pane_menu_keyboard_arrows_home_end_and_enter_follow_actions() {
    let mut state = pane_state(None);
    open_pane_menu(&mut state, "pane_1");
    let close_index = actions(&state)
        .iter()
        .position(|action| *action == Action::ClosePane)
        .expect("close pane item");
    assert_eq!(highlighted(&state), 0);

    let down = state.handle_input_bytes(b"\x1b[B");
    assert!(down.requests.is_empty() && down.actions.is_empty());
    assert_eq!(highlighted(&state), 1);

    let up = state.handle_input_bytes(b"\x1b[A");
    assert!(up.requests.is_empty() && up.actions.is_empty());
    assert_eq!(highlighted(&state), 0);

    let end = state.handle_input_bytes(b"\x1b[F");
    assert!(end.requests.is_empty() && end.actions.is_empty());
    assert_eq!(highlighted(&state), close_index);

    let home = state.handle_input_bytes(b"\x1b[H");
    assert!(home.requests.is_empty() && home.actions.is_empty());
    assert_eq!(highlighted(&state), 0);

    let end = state.handle_input_bytes(b"\x1b[F");
    assert!(end.requests.is_empty() && end.actions.is_empty());
    let outcome = state.handle_input_bytes(b"\r");
    assert!(outcome.requests.is_empty());
    assert!(
        matches!(outcome.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
            if matches!(&request.method, Method::PaneClose(target) if target.pane_id == "pane_1")),
        "Enter must activate the action selected by End"
    );
    assert!(state.overlay.is_none());
}

#[test]
fn pane_menu_enter_and_cancel_do_not_leak_input_to_pane() {
    let mut state = pane_state(None);
    open_pane_menu(&mut state, "pane_1");
    let typed = state.handle_input_bytes(b"x");
    assert!(
        typed.requests.is_empty(),
        "menu keystrokes must not reach the pane"
    );
    assert!(state.overlay.is_some());

    let shifted = state.handle_input_bytes(b"\x1b[B");
    assert!(shifted.requests.is_empty());
    let cancel = state.handle_input_bytes(b"\x1b");
    assert!(cancel.actions.is_empty() && cancel.requests.is_empty());
    assert!(cancel.repaint);
    assert!(state.overlay.is_none());
    let after_cancel = state.handle_input_bytes(b"x");
    assert!(
        matches!(after_cancel.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }]
            if pane_id == "pane_1"),
        "focus and input must return to the pane after cancel"
    );

    open_pane_menu(&mut state, "pane_1");
    let activated = state.handle_input_bytes(b"\r");
    assert!(activated.requests.is_empty());
    assert!(
        matches!(activated.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
            if matches!(&request.method, Method::PaneSplit(params)
                if params.target_pane_id.as_deref() == Some("pane_1")
                    && params.direction == crate::api::schema::SplitDirection::Right)),
        "Enter must activate the highlighted action without leaking input"
    );
    assert!(state.overlay.is_none());
    let after_enter = state.handle_input_bytes(b"y");
    assert!(
        matches!(after_enter.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }]
            if pane_id == "pane_1"),
        "focus and input must return to the pane after activation"
    );
}

#[test]
fn pane_menu_right_click_toggle_reflects_state_and_dispatches_switch() {
    let mut state = pane_state(None);
    state.pane_surface.as_mut().expect("pane surface").panes[0].mouse_reporting = true;
    state.compose(80, 20).expect("pane surface");
    let pane = state.hits.panes[0].clone();
    let right_click = |kind| {
        RawInputEvent::Mouse(MouseEvent {
            kind,
            column: pane.inner_rect.x + 1,
            row: pane.inner_rect.y,
            modifiers: KeyModifiers::NONE,
        })
    };

    let opened =
        state.handle_raw_events(vec![right_click(MouseEventKind::Down(MouseButton::Right))]);
    assert!(opened.requests.is_empty());
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::ContextMenu(_))
    ));
    let toggle_index = actions(&state)
        .iter()
        .position(|action| *action == Action::ToggleRightClickPassthrough)
        .expect("toggle right click item");
    let false_label = items(&state)[toggle_index].label.to_owned();
    let mut toggled = ClientShellInput::default();
    state.activate_context_menu_item(toggle_index, &mut toggled);
    assert!(state.overlay.is_none());
    assert!(
        matches!(toggled.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
            if matches!(&request.method, Method::PaneInputSet(params)
                if params.pane_id == "pane_1"
                    && params.right_click == crate::api::schema::PaneRightClickTarget::Pane)),
        "disabled passthrough must switch right-click ownership to the pane"
    );

    state.snapshot.as_mut().expect("snapshot").panes[0].right_click_passthrough = true;
    state.compose(80, 20).expect("updated pane surface");
    let pane = state.hits.panes[0].clone();
    let forwarded = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: pane.inner_rect.x + 1,
        row: pane.inner_rect.y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(
        matches!(forwarded.requests.as_slice(), [ClientMessage::ClientShellPaneInput { pane_id, .. }]
            if pane_id == "pane_1"),
        "enabled passthrough must route right-click to the pane"
    );
    assert!(state.overlay.is_none());
    let _ = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Right),
        column: pane.inner_rect.x + 1,
        row: pane.inner_rect.y,
        modifiers: KeyModifiers::NONE,
    })]);

    state.overlay = None;
    state.open_pane_context_menu("pane_1".into(), 2, 2);
    let toggle_index = actions(&state)
        .iter()
        .position(|action| *action == Action::ToggleRightClickPassthrough)
        .expect("toggle right click item");
    let true_label = items(&state)[toggle_index].label.to_owned();
    assert_ne!(
        false_label, true_label,
        "menu label must reflect right-click state and switch result"
    );
    let mut toggled = ClientShellInput::default();
    state.activate_context_menu_item(toggle_index, &mut toggled);
    assert!(
        matches!(toggled.actions.as_slice(), [ClientShellAction::Endpoint { request, .. }]
            if matches!(&request.method, Method::PaneInputSet(params)
                if params.pane_id == "pane_1"
                    && params.right_click == crate::api::schema::PaneRightClickTarget::Herdr)),
        "enabled passthrough must switch right-click ownership to Herdr"
    );
}
