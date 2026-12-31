use super::*;

fn group(anchor: &str, id: u64) -> Group {
    Group {
        anchor: anchor.to_owned(),
        tabs: vec![id],
        active: id,
        percent: 50,
        ..Default::default()
    }
}

#[test]
fn editor_pane_projection_preserves_the_other_terminal_and_reserves_divider() {
    let mut layout = Layout {
        groups: vec![group("A", 1)],
        ..Default::default()
    };
    let original = [
        ("A".to_owned(), Rect::new(0, 0, 120, 16)),
        ("B".to_owned(), Rect::new(0, 17, 120, 16)),
    ];
    for below in [false, true] {
        for reverse in [false, true] {
            let mut panes = original.clone();
            layout.groups[0].below = below;
            layout.groups[0].reverse = reverse;
            let tiles = layout.tiles(&mut panes);
            assert_eq!(tiles.len(), 1);
            let t = tiles[0];
            assert_eq!(panes[1], original[1]);
            assert_eq!(
                panes[0].1.area() + t.area.area() + t.divider.area(),
                original[0].1.area()
            );
            assert!(panes[0].1.intersection(t.area).is_empty());
            assert!(panes[0].1.intersection(t.divider).is_empty());
            assert!(t.area.intersection(t.divider).is_empty());
        }
    }
    let mut narrow = [("A".to_string(), Rect::new(0, 0, 20, 7))];
    assert!(layout.tiles(&mut narrow).is_empty());
    assert_eq!(narrow[0].1, Rect::new(0, 0, 20, 7));
}

#[test]
fn editor_pane_handoff_is_tab_scoped_and_protects_drafts() {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let endpoint = ClientEndpointId::Local;
    let snap = crate::client::shell::tests::snapshot();
    shell.set_endpoint_snapshot_for_generation(&endpoint, 7, Box::new(snap.clone()));
    shell.last_composed_size = Some((150, 32));
    let open = |s: &mut ClientShellState, name: &str| {
        s.open_document(
            name.into(),
            b"original".to_vec(),
            name.into(),
            "version".into(),
            1,
            1,
        )
        .unwrap()
    };
    open(&mut shell, "first");
    assert!(shell.file_preview.is_some());
    assert!(shell.move_preview_to_panel(&mut ClientShellInput::default()));
    assert!(shell.file_preview.is_none());
    assert!(!shell.notes.visible);
    assert!(shell.note_file_titles().is_empty());
    let first = shell.last_editor_id().unwrap();
    shell
        .panel_files_preview_by_id_mut(&endpoint, first)
        .unwrap()
        .file_append("draft")
        .unwrap();
    let mut outcome = ClientShellInput::default();
    shell.editor_input(
        &RawInputEvent::Key(crate::input::TerminalKey::new(
            KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        )),
        &mut outcome,
    );
    assert!(shell
        .panel_files_preview_by_id(&endpoint, first)
        .unwrap()
        .dirty());
    open(&mut shell, "second");
    open(&mut shell, "third");
    assert_eq!(shell.editor_layout().unwrap().groups[0].tabs.len(), 2);
    let mut next = snap.clone();
    next.focused_tab_id = Some("different".into());
    next.revision += 1;
    shell.set_endpoint_snapshot_for_generation(&endpoint, 7, Box::new(next));
    assert!(!shell.editor_active());
    assert!(shell.panel_files_dirty());
}

#[test]
fn editor_drop_selects_matching_dirty_document_without_reloading_it() {
    use crate::client::remote_browser::DocumentTitle;

    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let endpoint = ClientEndpointId::Local;
    shell.set_endpoint_snapshot_for_generation(
        &endpoint,
        7,
        Box::new(crate::client::shell::tests::snapshot()),
    );
    shell.last_composed_size = Some((150, 32));
    let title = |name: &str| DocumentTitle {
        key: name.into(),
        display: format!("/repo/{name}"),
        read_only_reason: None,
        origin: None,
    };
    let source = |name: &str| {
        serde_json::json!({
            "local": false,
            "boot": "boot-1",
            "workspace": "ws_1",
            "pane": "pane_1",
            "root": "/repo",
            "path": name,
            "generation": 7,
            "token": 42
        })
        .to_string()
    };
    shell
        .open_document(
            title("first"),
            b"original".to_vec(),
            source("first"),
            "v1".into(),
            1,
            1,
        )
        .unwrap();
    assert!(shell.move_preview_to_panel(&mut ClientShellInput::default()));
    let first = shell.last_editor_id().unwrap();
    shell
        .panel_files_preview_by_id_mut(&endpoint, first)
        .unwrap()
        .file_append("draft")
        .unwrap();
    shell
        .open_document(
            title("second"),
            b"second".to_vec(),
            source("second"),
            "v1".into(),
            1,
            1,
        )
        .unwrap();
    let second = shell.last_editor_id().unwrap();
    assert_ne!(first, second);

    assert!(!shell.activate_dropped_file(false, "/other", &title("first")));
    assert!(!shell.activate_dropped_file(true, "/repo", &title("first")));
    assert_eq!(shell.last_editor_id(), Some(second));
    shell.editor_layout_mut().unwrap().groups[0].temporary = Some(first);
    assert!(shell.activate_dropped_file(false, "/repo", &title("first")));
    assert_eq!(shell.last_editor_id(), Some(first));
    assert_eq!(shell.editor_layout().unwrap().groups[0].temporary, None);
    let preview = shell.panel_files_preview_by_id(&endpoint, first).unwrap();
    assert_eq!(preview.file_text(), Some("original\ndraft"));
    assert!(preview.dirty());
    assert_eq!(
        shell.editor_layout().unwrap().groups[0].tabs,
        vec![first, second]
    );

    shell.active_snapshot_generation = Some(8);
    assert!(!shell.activate_dropped_file(false, "/repo", &title("first")));
}

#[test]
fn editor_headers_distinguish_active_tabs_and_readable_controls_in_dark_and_light_themes() {
    for palette in [Palette::catppuccin(), Palette::catppuccin_latte()] {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        let endpoint = ClientEndpointId::Local;
        shell.config.palette = palette.clone();
        shell.set_endpoint_snapshot_for_generation(
            &endpoint,
            7,
            Box::new(crate::client::shell::tests::snapshot()),
        );
        shell.last_composed_size = Some((150, 32));
        for name in ["first", "second"] {
            shell
                .open_document(
                    name.into(),
                    b"text".to_vec(),
                    name.into(),
                    "v1".into(),
                    1,
                    1,
                )
                .unwrap();
            if shell.file_preview.is_some() {
                assert!(shell.move_preview_to_panel(&mut ClientShellInput::default()));
            }
        }
        let tile = shell.editor_tiles()[0];
        let group = &shell.editor_layout().unwrap().groups[tile.group];
        let active = group.active;
        let inactive = group.tabs.iter().copied().find(|id| *id != active).unwrap();
        let mut active_rect = Rect::default();
        let mut inactive_rect = Rect::default();
        let mut close_rect = Rect::default();
        for (rect, button) in controls(group, tile.area) {
            match button {
                Button::Tab(id) if id == active => active_rect = rect,
                Button::Tab(id) if id == inactive => inactive_rect = rect,
                Button::Close => close_rect = rect,
                _ => {}
            }
        }
        assert!(!active_rect.is_empty() && !inactive_rect.is_empty() && !close_rect.is_empty());
        let blank = Buffer::empty(Rect::new(0, 0, 150, 32));
        let mut frame = FrameData::from_ratatui_buffer_with_hyperlinks(&blank, None, &[]);
        shell.draw_editors(&mut frame);
        let buffer = frame.to_ratatui_buffer().unwrap();
        let selected = &buffer[(active_rect.x, active_rect.y)];
        assert_eq!(selected.bg, palette.accent);
        assert_eq!(selected.fg, palette.accent_foreground());
        let other = &buffer[(inactive_rect.x, inactive_rect.y)];
        assert_eq!(other.bg, palette.surface0);
        assert_eq!(other.fg, palette.text);
        let close = &buffer[(
            close_rect.x + u16::from(close_rect.width == 3),
            close_rect.y,
        )];
        assert_eq!(close.fg, palette.text);
        assert_eq!(close.bg, palette.surface0);
    }
}

fn editor_test_shell() -> ClientShellState {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    let endpoint = ClientEndpointId::Local;
    shell.config.mouse_capture = true;
    shell.overlay = None;
    shell.set_endpoint_snapshot_for_generation(
        &endpoint,
        7,
        Box::new(crate::client::shell::tests::snapshot()),
    );
    shell.last_composed_size = Some((150, 32));
    for name in ["first", "second"] {
        shell
            .open_document(
                name.into(),
                format!("{name} text").into_bytes(),
                name.into(),
                "v1".into(),
                1,
                1,
            )
            .unwrap();
        if shell.file_preview.is_some() {
            assert!(shell.move_preview_to_panel(&mut ClientShellInput::default()));
        }
    }
    shell
}

fn editor_mouse_event(kind: MouseEventKind, point: (u16, u16)) -> MouseEvent {
    MouseEvent {
        kind,
        column: point.0,
        row: point.1,
        modifiers: KeyModifiers::NONE,
    }
}

fn editor_menu_action(shell: &ClientShellState, action: ClientContextMenuAction) -> usize {
    let Some(ClientShellOverlay::ContextMenu(menu)) = shell.overlay.as_ref() else {
        panic!("editor context menu did not open");
    };
    menu.items()
        .iter()
        .position(|item| item.action == action)
        .unwrap()
}

fn open_editor_context_menu(
    shell: &mut ClientShellState,
    point: (u16, u16),
    outcome: &mut ClientShellInput,
) {
    shell.handle_mouse(
        editor_mouse_event(MouseEventKind::Down(MouseButton::Right), point),
        outcome,
    );
    shell.handle_mouse(
        editor_mouse_event(MouseEventKind::Up(MouseButton::Right), point),
        outcome,
    );
}

fn choose_editor_context_action(
    shell: &mut ClientShellState,
    point: (u16, u16),
    action: ClientContextMenuAction,
    outcome: &mut ClientShellInput,
) {
    open_editor_context_menu(shell, point, outcome);
    let index = editor_menu_action(shell, action);
    shell.activate_context_menu_item(index, outcome);
}

#[test]
fn editor_compact_controls_keep_clear_actions_and_non_overlapping_hits() {
    let mut group = group("A", 1);
    group.tabs.push(2);
    for width in [18, 27, 32, 40, 80] {
        let area = Rect::new(11, 3, width, 1);
        let hits = controls(&group, area);
        for button in [Button::Prev, Button::Next, Button::Layout, Button::Close] {
            assert!(hits.iter().any(|(_, candidate)| *candidate == button));
        }
        for (i, (rect, _)) in hits.iter().enumerate() {
            assert!(!rect.is_empty());
            assert_eq!(rect.intersection(area), *rect);
            for (other, _) in hits.iter().skip(i + 1) {
                assert!(rect.intersection(*other).is_empty());
            }
        }
    }
}

#[test]
fn editor_right_click_targets_inactive_tab_and_preserves_dirty_draft() {
    let mut shell = editor_test_shell();
    let endpoint = ClientEndpointId::Local;
    let tile = shell.editor_tiles()[0];
    let group = &shell.editor_layout().unwrap().groups[tile.group];
    let active = group.active;
    let other = group.tabs.iter().copied().find(|id| *id != active).unwrap();
    let rect = controls(group, tile.area)
        .into_iter()
        .find_map(|(rect, button)| (button == Button::Tab(other)).then_some(rect))
        .unwrap();
    shell
        .panel_files_preview_by_id_mut(&endpoint, other)
        .unwrap()
        .file_append(" draft")
        .unwrap();
    let point = (rect.x, rect.y);
    let mut outcome = ClientShellInput::default();
    shell.handle_mouse(
        editor_mouse_event(MouseEventKind::Down(MouseButton::Right), point),
        &mut outcome,
    );
    assert_eq!(shell.last_editor_id(), Some(active));
    assert!(outcome.requests.is_empty());
    assert!(shell
        .panel_files_preview_by_id(&endpoint, other)
        .unwrap()
        .dirty());
    shell.handle_mouse(
        editor_mouse_event(MouseEventKind::Up(MouseButton::Right), point),
        &mut outcome,
    );
    let Some(ClientShellOverlay::ContextMenu(menu)) = shell.overlay.as_ref() else {
        panic!("editor tab menu did not open");
    };
    let items = menu.items();
    assert!(!items
        .iter()
        .any(|item| item.action == ClientContextMenuAction::EditorSelectAll));
    assert_eq!(
        items.last().map(|item| item.action),
        Some(ClientContextMenuAction::EditorClose)
    );
    let close = editor_menu_action(&shell, ClientContextMenuAction::EditorClose);
    shell.activate_context_menu_item(close, &mut outcome);
    let preview = shell.panel_files_preview_by_id(&endpoint, other).unwrap();
    assert!(preview.confirming());
    assert_eq!(preview.file_text(), Some("first text\n draft"));
    assert_eq!(shell.last_editor_id(), Some(other));
}

#[test]
fn editor_body_menu_uses_existing_selection_and_rejects_stale_targets() {
    let mut shell = editor_test_shell();
    let id = shell.last_editor_id().unwrap();
    let endpoint = ClientEndpointId::Local;
    let tile = shell.editor_tiles()[0];
    let point = (tile.area.x + 1, tile.area.y + 2);
    let mut outcome = ClientShellInput::default();
    for action in [
        ClientContextMenuAction::EditorSelectAll,
        ClientContextMenuAction::EditorCopy,
    ] {
        shell.handle_mouse(
            editor_mouse_event(MouseEventKind::Down(MouseButton::Right), point),
            &mut outcome,
        );
        shell.handle_mouse(
            editor_mouse_event(MouseEventKind::Up(MouseButton::Right), point),
            &mut outcome,
        );
        let index = editor_menu_action(&shell, action);
        shell.activate_context_menu_item(index, &mut outcome);
    }
    assert_eq!(shell.reader_route.clipboard.as_deref(), Some("second text"));
    let selection = shell
        .panel_files_preview_by_id(&endpoint, id)
        .unwrap()
        .note_selection();
    assert_eq!(selection, 0.."second text".len());

    shell.handle_mouse(
        editor_mouse_event(MouseEventKind::Down(MouseButton::Right), point),
        &mut outcome,
    );
    shell.handle_mouse(
        editor_mouse_event(MouseEventKind::Up(MouseButton::Right), point),
        &mut outcome,
    );
    let close = editor_menu_action(&shell, ClientContextMenuAction::EditorClose);
    shell.active_snapshot_generation = Some(8);
    shell.activate_context_menu_item(close, &mut outcome);
    assert!(shell.panel_files_preview_by_id(&endpoint, id).is_some());
    assert!(outcome.requests.is_empty());

    shell.active_snapshot_generation = Some(7);
    open_editor_context_menu(&mut shell, point, &mut outcome);
    let select_all = editor_menu_action(&shell, ClientContextMenuAction::EditorSelectAll);
    let other = shell.editor_layout().unwrap().groups[tile.group]
        .tabs
        .iter()
        .copied()
        .find(|other| *other != id)
        .unwrap();
    shell.editor_layout_mut().unwrap().groups[tile.group].active = other;
    shell.activate_context_menu_item(select_all, &mut outcome);
    assert_eq!(shell.last_editor_id(), Some(other));
    assert!(shell
        .panel_files_preview_by_id(&endpoint, other)
        .unwrap()
        .note_selection()
        .is_empty());
}

#[test]
fn editor_body_menu_routes_editing_history_and_clipboard_without_losing_target() {
    use ClientContextMenuAction as Action;

    let mut shell = editor_test_shell();
    let endpoint = ClientEndpointId::Local;
    let id = shell.last_editor_id().unwrap();
    let tile = shell.editor_tiles()[0];
    let point = (tile.area.x + 1, tile.area.y + 2);
    let mut outcome = ClientShellInput::default();

    // Enter edit mode using the reader's existing mode control.
    let area = Rect::new(0, 0, 96, 12);
    let preview = shell.panel_files_preview_by_id_mut(&endpoint, id).unwrap();
    let mode_point = (2, area.bottom() - 1);
    let _ = preview.mouse(
        area,
        editor_mouse_event(MouseEventKind::Down(MouseButton::Left), mode_point),
        3,
    );
    let _ = preview.mouse(
        area,
        editor_mouse_event(MouseEventKind::Up(MouseButton::Left), mode_point),
        3,
    );
    assert!(preview.document_text_mutations_available());

    choose_editor_context_action(&mut shell, point, Action::EditorSelectAll, &mut outcome);
    choose_editor_context_action(&mut shell, point, Action::EditorCut, &mut outcome);
    assert_eq!(shell.reader_route.clipboard.as_deref(), Some("second text"));
    assert_eq!(
        shell
            .panel_files_preview_by_id(&endpoint, id)
            .unwrap()
            .file_text(),
        Some("")
    );
    choose_editor_context_action(&mut shell, point, Action::EditorUndo, &mut outcome);
    assert_eq!(
        shell
            .panel_files_preview_by_id(&endpoint, id)
            .unwrap()
            .file_text(),
        Some("second text")
    );
    choose_editor_context_action(&mut shell, point, Action::EditorRedo, &mut outcome);
    assert_eq!(
        shell
            .panel_files_preview_by_id(&endpoint, id)
            .unwrap()
            .file_text(),
        Some("")
    );
    choose_editor_context_action(&mut shell, point, Action::EditorPaste, &mut outcome);
    assert_eq!(
        shell
            .panel_files_preview_by_id(&endpoint, id)
            .unwrap()
            .file_text(),
        Some("second text")
    );

    choose_editor_context_action(&mut shell, point, Action::EditorSelectAll, &mut outcome);
    open_editor_context_menu(&mut shell, point, &mut outcome);
    let cut = editor_menu_action(&shell, Action::EditorCut);
    let _ = shell
        .panel_files_preview_by_id_mut(&endpoint, id)
        .unwrap()
        .key(&crate::input::TerminalKey::new(
            KeyCode::Home,
            KeyModifiers::NONE,
        ));
    shell.activate_context_menu_item(cut, &mut outcome);
    assert_eq!(
        shell
            .panel_files_preview_by_id(&endpoint, id)
            .unwrap()
            .file_text(),
        Some("second text")
    );
    assert_eq!(shell.reader_route.clipboard.as_deref(), Some("second text"));
    assert!(outcome.requests.is_empty());

    // A mode change after the menu opened revokes its pending mutation.
    open_editor_context_menu(&mut shell, point, &mut outcome);
    let paste = editor_menu_action(&shell, Action::EditorPaste);
    let preview = shell.panel_files_preview_by_id_mut(&endpoint, id).unwrap();
    let _ = preview.mouse(
        area,
        editor_mouse_event(MouseEventKind::Down(MouseButton::Left), mode_point),
        3,
    );
    let _ = preview.mouse(
        area,
        editor_mouse_event(MouseEventKind::Up(MouseButton::Left), mode_point),
        3,
    );
    assert!(!preview.document_text_mutations_available());
    shell.activate_context_menu_item(paste, &mut outcome);
    assert_eq!(
        shell
            .panel_files_preview_by_id(&endpoint, id)
            .unwrap()
            .file_text(),
        Some("second text")
    );
}

#[test]
fn editor_menu_hides_mutations_for_read_only_content_and_separates_header_actions() {
    use ClientContextMenuAction as Action;

    let mut shell = editor_test_shell();
    let endpoint = ClientEndpointId::Local;
    let mut outcome = ClientShellInput::default();
    shell.show_remote_file_in_panel("readonly".into(), "read only".into(), 0, &mut outcome);
    let id = shell.last_editor_id().unwrap();
    let preview = shell.panel_files_preview_by_id_mut(&endpoint, id).unwrap();
    let _ = preview.key(&crate::input::TerminalKey::new(
        KeyCode::Char('a'),
        KeyModifiers::CONTROL,
    ));
    let tile = shell.editor_tiles()[0];
    let body_point = (tile.area.x + 1, tile.area.y + 2);
    open_editor_context_menu(&mut shell, body_point, &mut outcome);
    let Some(ClientShellOverlay::ContextMenu(menu)) = shell.overlay.as_ref() else {
        panic!("editor body menu did not open");
    };
    let actions: Vec<_> = menu.items().into_iter().map(|item| item.action).collect();
    assert!(actions.contains(&Action::DocumentFind));
    assert!(actions.contains(&Action::EditorCopy));
    assert!(actions.contains(&Action::EditorSelectAll));
    for action in [
        Action::EditorUndo,
        Action::EditorRedo,
        Action::EditorCut,
        Action::EditorPaste,
    ] {
        assert!(!actions.contains(&action));
    }
    assert_eq!(actions.last(), Some(&Action::EditorClose));
    let find = editor_menu_action(&shell, Action::DocumentFind);
    shell.activate_context_menu_item(find, &mut outcome);
    let preview = shell.panel_files_preview_by_id_mut(&endpoint, id).unwrap();
    assert!(!preview.document_text_actions_available());
    let _ = preview.key(&crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    ));
    assert!(preview.document_text_actions_available());

    let group = &shell.editor_layout().unwrap().groups[tile.group];
    let layout_button = controls(group, tile.area)
        .into_iter()
        .find_map(|(rect, button)| (button == Button::Layout).then_some(rect))
        .unwrap();
    for point in [
        (layout_button.x, layout_button.y),
        (tile.area.x + 1, tile.area.y + 1),
        (tile.area.x + 1, tile.area.bottom() - 1),
    ] {
        open_editor_context_menu(&mut shell, point, &mut outcome);
        let Some(ClientShellOverlay::ContextMenu(menu)) = shell.overlay.as_ref() else {
            panic!("editor layout menu did not open");
        };
        let actions: Vec<_> = menu.items().into_iter().map(|item| item.action).collect();
        assert_eq!(
            actions,
            [Action::EditorAxis, Action::EditorSwap, Action::EditorZoom]
        );
        shell.dismiss_context_menu();
    }
}

#[test]
fn editor_hover_tracks_tabs_and_every_header_control_without_activating_them() {
    for palette in [Palette::catppuccin(), Palette::catppuccin_latte()] {
        let mut shell = editor_test_shell();
        shell.config.palette = palette.clone();
        let tile = shell.editor_tiles()[0];
        let layout = shell.editor_layout().unwrap();
        let active = layout.groups[tile.group].active;
        let hits = controls(&layout.groups[tile.group], tile.area);
        for (rect, button) in hits {
            let mut outcome = ClientShellInput::default();
            shell.update_editor_hover(
                editor_mouse_event(MouseEventKind::Moved, (rect.x, rect.y)),
                &mut outcome,
            );
            assert!(outcome.repaint);
            let blank = Buffer::empty(Rect::new(0, 0, 150, 32));
            let mut frame = FrameData::from_ratatui_buffer_with_hyperlinks(&blank, None, &[]);
            shell.draw_editors(&mut frame);
            let buffer = frame.to_ratatui_buffer().unwrap();
            let cell = &buffer[(rect.x, rect.y)];
            if button == Button::Tab(active) {
                assert_eq!(cell.bg, palette.accent);
            } else {
                assert_eq!(cell.bg, palette.active_row_bg);
            }
            assert!(cell.modifier.contains(Modifier::UNDERLINED));
            assert_eq!(shell.last_editor_id(), Some(active));
            assert!(shell.overlay.is_none());
        }
        let mut outcome = ClientShellInput::default();
        shell.update_editor_hover(
            editor_mouse_event(MouseEventKind::Moved, (0, 0)),
            &mut outcome,
        );
        assert!(outcome.repaint && shell.editors.hover.is_none());
    }
}
