use super::*;
use crate::protocol::{
    SurfaceGraphicsAsset, SurfaceGraphicsAssetKey, SurfaceGraphicsFormat, SurfaceGraphicsPlacement,
    SurfaceGraphicsSource, SurfaceGraphicsTarget,
};

fn image(
    target: SurfaceGraphicsTarget,
    x: u16,
    y: u16,
    id: u32,
) -> (SurfaceGraphicsAsset, SurfaceGraphicsPlacement) {
    let key = SurfaceGraphicsAssetKey {
        source: SurfaceGraphicsSource::Terminal {
            target,
            image_id: id,
        },
        image_width: 1,
        image_height: 1,
        format: SurfaceGraphicsFormat::Rgba,
        data_len: 4,
        data_fingerprint: u64::from(id),
    };
    (
        SurfaceGraphicsAsset {
            key: key.clone(),
            data: vec![1, 2, 3, 4],
        },
        SurfaceGraphicsPlacement {
            asset: key,
            logical_placement_id: id,
            x,
            y,
            cols: 1,
            rows: 1,
            source_x: 0,
            source_y: 0,
            source_width: 1,
            source_height: 1,
            x_offset: 0,
            y_offset: 0,
            z: 0,
            scrollback_offset: 0,
        },
    )
}

fn add_main_image(
    surface: &mut PaneSurfaceFrame,
    layout: ClientShellLayout,
    point: (u16, u16),
    id: u32,
) {
    let (asset, placement) = image(
        SurfaceGraphicsTarget::Pane {
            pane_id: "pane_1".into(),
        },
        point.0 - layout.pane_surface.x,
        point.1 - layout.pane_surface.y,
        id,
    );
    surface.graphics.assets.push(asset);
    surface.graphics.placements.push(placement);
}

#[cfg(unix)]
#[test]
fn failed_direct_ack_composition_restores_graphics_for_inline_retry() {
    use crate::kitty_graphics::surface::host_image_id;

    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let mut pane = surface();
    let (mut asset, mut placement) = image(
        SurfaceGraphicsTarget::Pane {
            pane_id: "pane_1".into(),
        },
        0,
        0,
        71,
    );
    asset.key.source = SurfaceGraphicsSource::PaneLayer {
        pane_id: "pane_1".into(),
        layer_id: "direct-rollback".into(),
    };
    placement.asset = asset.key.clone();
    let key = asset.key.clone();
    pane.graphics.assets.push(asset);
    pane.graphics.placements.push(placement);
    state.set_pane_surface(pane);

    // Model an ACK arriving while projection pairing makes composition unavailable.
    state.pending_pane_surface = Some(surface());
    let image_id = host_image_id(state.graphics_scope(), &key);
    let graphics_before = format!("{:?}", state.graphics);
    let checkpoint = state.direct_graphics_checkpoint();
    assert!(state.trust_direct_graphics_asset(&key, image_id));
    assert!(state.compose(106, 20).is_none());
    state.restore_direct_graphics_checkpoint(checkpoint);
    assert_eq!(format!("{:?}", state.graphics), graphics_before);

    // Once pairing is available, fallback still owns the asset and uploads it normally.
    state.pending_pane_surface = None;
    let retry = state.compose(106, 20).expect("fallback frame");
    assert!(String::from_utf8_lossy(&retry.graphics.into_inline_bytes()).contains("a=t"));
}

fn is_placed(bytes: &[u8], point: (u16, u16)) -> bool {
    String::from_utf8_lossy(bytes).contains(&format!("\x1b[{};{}H", point.1 + 1, point.0 + 1))
}

fn assert_graphics_cover(state: &mut ClientShellState, covered: Rect, cols: u16, rows: u16) {
    let layout = state.layout(cols, rows);
    let covered = covered.intersection(layout.pane_surface);
    assert!(!covered.is_empty());
    let inside = (covered.right() - 1, covered.bottom() - 1);
    let outside = (layout.pane_surface.y..layout.pane_surface.bottom())
        .find_map(|y| {
            (layout.pane_surface.x..layout.pane_surface.right())
                .find(|&x| !covered.contains((x, y).into()))
                .map(|x| (x, y))
        })
        .unwrap();
    let mut surface = surface();
    add_main_image(&mut surface, layout, outside, 1);
    add_main_image(&mut surface, layout, inside, 2);
    state.set_pane_surface(surface);
    let frame = state.compose(cols, rows).unwrap();
    assert!(
        is_placed(&frame.graphics.clone().into_inline_bytes(), outside),
        "outside={outside:?} cover={covered:?}"
    );
    assert!(
        !is_placed(&frame.graphics.clone().into_inline_bytes(), inside),
        "inside={inside:?} cover={covered:?}"
    );
}

#[test]
fn notifications_and_clipboard_feedback_only_cover_their_drawn_corners() {
    use crate::config::{ToastClipboardPosition as Clipboard, ToastHerdrPosition as Toast};
    for (cols, rows) in [(106, 40), (40, 24)] {
        for position in [
            Toast::TopLeft,
            Toast::TopRight,
            Toast::BottomLeft,
            Toast::BottomRight,
        ] {
            let mut state =
                ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
            state.sidebar_collapsed = true;
            state.set_snapshot(Box::new(snapshot()));
            state.set_pane_surface(surface());
            state.visible_notification = Some(ClientVisibleNotification {
                endpoint_id: ClientEndpointId::Local,
                event: SemanticNotification {
                    kind: SemanticNotificationKind::Custom,
                    title: "notice".into(),
                    body: Some("body".into()),
                    sound: None,
                    agent: None,
                    workspace_id: None,
                    tab_id: None,
                    pane_id: None,
                    position: Some(position),
                },
                deadline: std::time::Instant::now(),
            });
            state.compose(cols, rows).unwrap();
            let rect = state.hits.notification_toast;
            assert_graphics_cover(&mut state, rect, cols, rows);
        }
        for position in [
            Clipboard::TopLeft,
            Clipboard::TopCenter,
            Clipboard::TopRight,
            Clipboard::BottomLeft,
            Clipboard::BottomCenter,
            Clipboard::BottomRight,
        ] {
            let mut state =
                ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
            state.sidebar_collapsed = true;
            state.config.clipboard_toast_position = position;
            state.set_snapshot(Box::new(snapshot()));
            state.set_pane_surface(surface());
            state.copy_feedback = Some(crate::app::state::CopyFeedback {
                message: "copied".into(),
            });
            let layout = state.layout(cols, rows);
            let area = if layout.mobile_header.is_empty() {
                layout.pane_surface
            } else {
                Rect::new(0, 0, cols, rows)
            };
            let mut buffer = Buffer::empty(Rect::new(0, 0, cols, rows));
            let rect = crate::ui::render_copy_feedback_buffer(
                &mut buffer,
                area,
                state.copy_feedback.as_ref().unwrap(),
                0,
                position,
                &state.config.palette,
            );
            assert_graphics_cover(&mut state, rect, cols, rows);
        }
    }
}

#[test]
fn endpoint_notice_and_multiline_diagnostic_cover_the_actual_rows() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.visible_endpoint_notice = Some(ClientVisibleEndpointNotice {
        key: ClientEndpointNoticeKey {
            boot_id: "boot-1".into(),
            kind: ClientEndpointNoticeKind::Rejected,
            code: "test".into(),
        },
        title: "error".into(),
        body: "body".into(),
        deadline: std::time::Instant::now(),
    });
    state.compose(106, 20).unwrap();
    let rect = state.hits.notification_toast;
    assert_graphics_cover(&mut state, rect, 106, 20);
    state.visible_endpoint_notice = None;
    state.config_diagnostic = Some("first\nsecond\nthird warning".into());
    assert_graphics_cover(&mut state, Rect::new(91, 2, 15, 1), 106, 20);
}

#[test]
fn every_dialog_and_menu_occludes_its_panel_not_the_whole_screen() {
    let overlays = vec![
        ClientShellOverlay::Onboarding,
        ClientShellOverlay::ProductAnnouncement(crate::app::state::ProductAnnouncementState {
            version: "1".into(),
            id: "test".into(),
            title: "news".into(),
            body: "body".into(),
            scroll: 0,
            preview: false,
        }),
        ClientShellOverlay::ReleaseNotes(crate::app::state::ReleaseNotesState {
            version: "1".into(),
            body: "body".into(),
            scroll: 0,
            preview: false,
        }),
        ClientShellOverlay::Rename(ClientRenameOverlay {
            title: "rename",
            input: "name".into(),
            target: ClientRenameTarget::Pane {
                pane_id: "pane_1".into(),
            },
        }),
        ClientShellOverlay::ConfirmClose(ClientConfirmCloseOverlay {
            workspace_id: "ws_1".into(),
            close_group: false,
            tab_target: None,
            title: "close".into(),
            detail: "confirm".into(),
        }),
        ClientShellOverlay::Help(ClientHelpOverlay {
            query: TextEditor::default(),
            search_focused: false,
            scroll: 0,
        }),
        ClientShellOverlay::Navigator(ClientNavigatorOverlay {
            query: TextEditor::default(),
            search_focused: false,
            selected: None,
            scroll: 0,
            filter: None,
        }),
        ClientShellOverlay::WorktreeCreate(ClientWorktreeCreateOverlay {
            source_workspace_id: "ws_1".into(),
            repo_name: "repo".into(),
            branch: "branch".into(),
            checkout_path: "path".into(),
            error: None,
            creating: false,
        }),
        ClientShellOverlay::WorktreeOpen(ClientWorktreeOpenOverlay {
            source_workspace_id: "ws_1".into(),
            entries: Vec::new(),
            selected: 0,
            query: TextEditor::default(),
            search_focused: false,
            error: None,
            opening: false,
        }),
        ClientShellOverlay::WorktreeRemove(ClientWorktreeRemoveOverlay {
            workspace_id: "ws_1".into(),
            path: "path".into(),
            error: None,
            removing: false,
            force_confirmation: false,
        }),
        ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Tab {
                endpoint: ClientEndpointId::Local,
                organize: None,
                tab_id: "tab_1".into(),
                workspace_id: "ws_1".into(),
            },
            x: 35,
            y: 8,
            highlighted: 0,
        }),
        ClientShellOverlay::GlobalMenu(ClientGlobalMenuOverlay {
            highlighted: 0,
            first_visible: 0,
        }),
        ClientShellOverlay::Settings(ClientSettingsOverlay {
            section: ClientSettingsSection::Theme,
            selected: 0,
            original_theme_name: "catppuccin".to_string(),
            original_dark_name: "catppuccin".to_string(),
            original_light_name: "catppuccin-latte".to_string(),
            original_theme_mode: crate::config::ThemeMode::Fixed,
            original_transparent: false,
            theme_preview: None,
            dark_preview: None,
            light_preview: None,
            mode_preview: None,
            transparent_preview: None,
            active_slot: crate::client::shell::state::ThemeSlot::Manual,
            integrations: Vec::new(),
            integration_messages: Vec::new(),
            loading_integrations: false,
            installing_integrations: false,
            theme_cursor: 0,
            save_error: None,
            indicator_choice: 0,
            sound_choice: 0,
            toast_choice: 0,
            duration_seconds: 0,
            dirty: false,
            hover_choice: None,
            hover_section: None,
            integration_scroll: 0,
            gallery_scroll: None,
            gallery_click: None,
            host_light: None,
        }),
    ];
    for overlay in overlays {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.set_snapshot(Box::new(snapshot()));
        state.set_pane_surface(surface());
        state.compose(106, 40).unwrap();
        let layout = state.layout(106, 40);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 106, 40));
        let snapshot = state.snapshot.as_deref().unwrap();
        let rendered = match &overlay {
            ClientShellOverlay::ContextMenu(menu) => render::render_context_menu(
                &mut buffer,
                layout.content,
                menu,
                &state.config.palette,
            ),
            ClientShellOverlay::GlobalMenu(menu) => render::render_global_menu(
                &mut buffer,
                layout.content,
                state.hits.global_launcher,
                menu,
                snapshot,
                &state.config.palette,
            ),
            _ => render::render_client_overlay(
                &mut buffer,
                &overlay,
                snapshot,
                &state.endpoints,
                &state.active_endpoint_id,
                &state.config.keybinds,
                &state.config.palette,
            ),
        }
        .unwrap();
        let area = rendered.area;
        assert!(!area.is_empty(), "{overlay:?}");
        let covered = area.intersection(layout.pane_surface);
        let outside = (layout.pane_surface.y..layout.pane_surface.bottom())
            .find_map(|y| {
                (layout.pane_surface.x..layout.pane_surface.right())
                    .find(|&x| !area.contains((x, y).into()))
                    .map(|x| (x, y))
            })
            .unwrap();
        let mut surface = surface();
        add_main_image(&mut surface, layout, outside, 1);
        let border = (!covered.is_empty()).then(|| (covered.right() - 1, covered.bottom() - 1));
        if let Some(border) = border {
            add_main_image(&mut surface, layout, border, 2);
        }
        state.set_pane_surface(surface);
        state.compose(106, 40).unwrap();
        state.overlay = Some(overlay);
        let frame = state.compose(106, 40).unwrap();
        assert!(
            is_placed(&frame.graphics.clone().into_inline_bytes(), outside),
            "{:?}",
            state.overlay
        );
        if let Some(border) = border {
            assert!(
                !is_placed(&frame.graphics.clone().into_inline_bytes(), border),
                "{:?}",
                state.overlay
            );
            assert!(
                String::from_utf8_lossy(&frame.graphics.clone().into_inline_bytes())
                    .contains("a=d,d=i")
            );
        }
        state.overlay = None;
        let restored = state.compose(106, 40).unwrap();
        assert!(is_placed(
            &restored.graphics.clone().into_inline_bytes(),
            outside
        ));
        if let Some(border) = border {
            assert!(is_placed(
                &restored.graphics.clone().into_inline_bytes(),
                border
            ));
        }
        assert!(
            !String::from_utf8_lossy(&restored.graphics.clone().into_inline_bytes())
                .contains("a=t")
        );
    }
}

#[test]
fn selection_copy_cursor_and_search_hide_only_the_highlighted_images() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let layout = state.layout(106, 20);
    let mut surface = surface();
    surface.panes[0].scroll = Some(crate::protocol::PaneSurfaceScrollMetrics {
        offset_from_bottom: 0,
        max_offset_from_bottom: 0,
        viewport_rows: 2,
    });
    let points = [(0, 0), (1, 1), (2, 0), (3, 0)]
        .map(|(x, y)| (layout.pane_surface.x + x, layout.pane_surface.y + y));
    for (id, point) in points.iter().enumerate() {
        add_main_image(&mut surface, layout, *point, id as u32 + 1);
    }
    state.set_pane_surface(surface);
    state.compose(106, 20).unwrap();
    assert!(state.enter_copy_mode(&mut ClientShellInput::default()));
    state.selection = Some(crate::selection::Selection::absolute_range(
        "pane_1".into(),
        (0, 0),
        (0, 0),
    ));
    state
        .copy_mode
        .as_mut()
        .unwrap()
        .search_matches
        .push(crate::api::schema::PaneTextRange {
            start: crate::api::schema::PaneTextPoint { row: 0, col: 2 },
            end: crate::api::schema::PaneTextPoint { row: 0, col: 2 },
        });
    let frame = state.compose(106, 20).unwrap();
    for point in &points[..3] {
        assert!(
            !is_placed(&frame.graphics.clone().into_inline_bytes(), *point),
            "{point:?}"
        );
    }
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        points[3]
    ));
    state.mode = ClientShellMode::Terminal;
    state.copy_mode = None;
    state.selection = None;
    let frame = state.compose(106, 20).unwrap();
    for point in points {
        assert!(is_placed(
            &frame.graphics.clone().into_inline_bytes(),
            point
        ));
    }
    assert!(!String::from_utf8_lossy(&frame.graphics.clone().into_inline_bytes()).contains("a=t"));
}

#[test]
fn mobile_switcher_still_hides_the_entire_underlying_surface() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let layout = state.layout(40, 24);
    let point = (layout.pane_surface.x, layout.pane_surface.y);
    let mut surface = surface();
    add_main_image(&mut surface, layout, point, 1);
    state.set_pane_surface(surface);
    let frame = state.compose(40, 24).unwrap();
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        point
    ));
    state.mode = ClientShellMode::Navigate;
    let frame = state.compose(40, 24).unwrap();
    assert!(!is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        point
    ));
    assert!(
        String::from_utf8_lossy(&frame.graphics.clone().into_inline_bytes()).contains("a=d,d=i")
    );
    state.mode = ClientShellMode::Terminal;
    let frame = state.compose(40, 24).unwrap();
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        point
    ));
    assert!(!String::from_utf8_lossy(&frame.graphics.clone().into_inline_bytes()).contains("a=t"));
}

#[test]
fn popup_terminal_keeps_own_graphics_and_hides_only_background_overlap() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface_with_popup());
    state.compose(106, 20).unwrap();
    let popup = state.hits.popup.clone().unwrap();
    let layout = state.layout(106, 20);
    let outside = (layout.pane_surface.right() - 1, layout.pane_surface.y);
    let border = (popup.rect.x, popup.rect.y);
    let inside = (popup.inner_rect.x, popup.inner_rect.y);
    let mut surface = surface_with_popup();
    add_main_image(&mut surface, layout, outside, 1);
    add_main_image(&mut surface, layout, border, 2);
    let (asset, placement) = image(
        SurfaceGraphicsTarget::Popup {
            terminal_id: "terminal-popup".into(),
        },
        0,
        0,
        3,
    );
    surface.graphics.assets.push(asset);
    surface.graphics.placements.push(placement);
    state.set_pane_surface(surface);
    let frame = state.compose(106, 20).unwrap();
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        outside
    ));
    assert!(!is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        border
    ));
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        inside
    ));
    state.overlay = Some(ClientShellOverlay::Onboarding);
    let frame = state.compose(106, 20).unwrap();
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        outside
    ));
    assert!(!is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        inside
    ));
    state.overlay = None;
    let frame = state.compose(106, 20).unwrap();
    assert!(is_placed(
        &frame.graphics.clone().into_inline_bytes(),
        inside
    ));
    assert!(!String::from_utf8_lossy(&frame.graphics.clone().into_inline_bytes()).contains("a=t"));
}

#[test]
fn dock_resize_hides_stale_kitty_placements_and_restores_main_images() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let mut outcome = ClientShellInput::default();
    state.set_dock_available(true, &mut outcome);
    let original_layout = state.layout(106, 30);
    let old_point = (
        original_layout.pane_surface.x,
        original_layout.pane_surface.y,
    );
    let mut original = surface();
    add_main_image(&mut original, original_layout, old_point, 91);
    state.set_pane_surface(original.clone());
    let before = state.compose(106, 30).expect("initial graphics");
    assert!(is_placed(&before.graphics.into_inline_bytes(), old_point));

    state.set_dock_visible(true, &mut outcome);
    let waiting = state.compose(106, 30).expect("waiting for resized pane");
    assert!(String::from_utf8_lossy(&waiting.graphics.into_inline_bytes()).contains("a=d,d=i"));

    let layout = state.layout(106, 30);
    let inside = (layout.pane_surface.x, layout.pane_surface.y);
    // The previous terminal origin now belongs to the left dock. The same
    // pane-relative placement must move with the terminal and leave no copy.
    assert!(layout.dock_surface.contains(old_point.into()));
    let mut current = surface();
    add_main_image(&mut current, layout, inside, 92);
    state.set_pane_surface(current);
    let composed = state.compose(106, 30).expect("resized graphics");
    let graphics = composed.graphics.into_inline_bytes();
    assert!(is_placed(&graphics, inside));
    assert!(!is_placed(&graphics, old_point));

    state.set_dock_visible(false, &mut outcome);
    let waiting = state.compose(106, 30).expect("waiting after close");
    assert!(String::from_utf8_lossy(&waiting.graphics.into_inline_bytes()).contains("a=d,d=i"));
    state.set_pane_surface(original);
    let restored = state.compose(106, 30).expect("restored graphics");
    assert!(is_placed(&restored.graphics.into_inline_bytes(), old_point));
}

#[test]
fn ports_resize_hides_stale_kitty_placements_and_restores_main_images() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let original_layout = state.layout(140, 30);
    let old_point = (
        original_layout.pane_surface.x,
        original_layout.pane_surface.y,
    );
    let mut original = surface();
    add_main_image(&mut original, original_layout, old_point, 95);
    state.set_pane_surface(original.clone());
    let before = state.compose(140, 30).expect("initial graphics");
    assert!(is_placed(&before.graphics.into_inline_bytes(), old_point));

    state.toggle_ports_sidebar(&mut ClientShellInput::default());
    let waiting = state.compose(140, 30).expect("waiting for resized pane");
    assert!(String::from_utf8_lossy(&waiting.graphics.into_inline_bytes()).contains("a=d,d=i"));
    let layout = state.layout(140, 30);
    let new_point = (layout.pane_surface.x, layout.pane_surface.y);
    assert!(layout.ports.contains(old_point.into()));
    let mut current = surface();
    add_main_image(&mut current, layout, new_point, 96);
    state.set_pane_surface(current);
    let graphics = state
        .compose(140, 30)
        .expect("resized graphics")
        .graphics
        .into_inline_bytes();
    assert!(is_placed(&graphics, new_point));
    assert!(!is_placed(&graphics, old_point));

    state.toggle_ports_sidebar(&mut ClientShellInput::default());
    let waiting = state.compose(140, 30).expect("waiting after close");
    assert!(String::from_utf8_lossy(&waiting.graphics.into_inline_bytes()).contains("a=d,d=i"));
    state.set_pane_surface(original);
    let restored = state.compose(140, 30).expect("restored graphics");
    assert!(is_placed(&restored.graphics.into_inline_bytes(), old_point));
}

#[test]
fn compact_ports_occludes_and_restores_terminal_images() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    let layout = state.layout(40, 20);
    let origin = (layout.pane_surface.x, layout.pane_surface.y);
    let mut original = surface();
    add_main_image(&mut original, layout, origin, 97);
    state.set_pane_surface(original);
    let before = state.compose(40, 20).expect("terminal graphics");
    assert!(is_placed(&before.graphics.into_inline_bytes(), origin));

    let mut outcome = ClientShellInput::default();
    state.toggle_ports_sidebar(&mut outcome);
    assert!(!outcome.resize);
    assert!(state.layout(40, 20).ports_overlay);
    let covered = state.compose(40, 20).expect("compact ports");
    let graphics = covered.graphics.into_inline_bytes();
    assert!(!is_placed(&graphics, origin));
    assert!(String::from_utf8_lossy(&graphics).contains("a=d,d=i"));

    state.toggle_ports_sidebar(&mut outcome);
    let restored = state.compose(40, 20).expect("restored graphics");
    assert!(is_placed(&restored.graphics.into_inline_bytes(), origin));
}

#[test]
fn file_preview_graphics_are_local_and_restore_terminal_pixels_after_replacement() {
    let mut state = super::dock::open_dock();
    let layout = state.layout(106, 30);
    let origin = (layout.pane_surface.x, layout.pane_surface.y);
    let mut underlying = surface();
    add_main_image(&mut underlying, layout, origin, 92);
    state.set_pane_surface(underlying.clone());
    assert!(is_placed(
        &state.compose(106, 30).unwrap().graphics.into_inline_bytes(),
        origin
    ));

    state.show_workspace_image("/repo", "x.png".into());
    state
        .file_preview
        .as_mut()
        .unwrap()
        .show(Ok(preview::Content::Image {
            width: 2,
            height: 2,
            rgba: vec![255; 16],
        }));
    let fallback = state.compose(106, 30).unwrap();
    assert!(frame_rows(&fallback.frame).join("\n").contains('▀'));
    assert!(!is_placed(&fallback.graphics.into_inline_bytes(), origin));
    state.set_preview_profile(Ok(()));
    state.set_graphics_cell_size(8, 16, false);
    let estimated = state.compose(106, 30).unwrap();
    assert!(frame_rows(&estimated.frame).join(" ").contains('▀'));
    assert!(!String::from_utf8_lossy(&estimated.graphics.into_inline_bytes()).contains("a=t"));
    state.set_graphics_cell_size(0, 16, true);
    assert!(state.preview_graphics().is_err());
    state.set_graphics_cell_size(1, 1, true);
    let bytes = state.compose(106, 30).unwrap().graphics.into_inline_bytes();
    assert!(String::from_utf8_lossy(&bytes).contains("a=t"));
    assert!(!is_placed(&bytes, origin));
    let replay = state.compose(106, 30).unwrap().graphics.into_inline_bytes();
    assert!(!String::from_utf8_lossy(&replay).contains("a=t"));
    let mut popup_surface = surface_with_popup();
    // Reserve two borders and a scrollbar alongside the ten text cells.
    popup_surface.popup.as_mut().unwrap().width =
        Some(crate::protocol::ClientShellPopupSize::Cells(13));
    add_main_image(&mut popup_surface, layout, origin, 92);
    state.set_pane_surface(popup_surface);
    let popup = state.compose(106, 30).unwrap();
    assert!(frame_rows(&popup.frame).join("\n").contains("popup-live"));
    let press = state.handle_input_bytes(b"x");
    assert!(matches!(
        press.requests.as_slice(),
        [ClientMessage::ClientShellPopupInput { .. }]
    ));
    assert!(press.dock_events.is_empty());

    state.set_pane_surface(underlying);
    state.show_remote_text("x.txt".into(), "replacement".into(), 1);
    let text = state.compose(106, 30).unwrap();
    assert!(String::from_utf8_lossy(&text.graphics.into_inline_bytes()).contains("a=d,d=I"));
    state.clear_file_preview();
    let restored = state.compose(106, 30).unwrap();
    assert!(is_placed(&restored.graphics.into_inline_bytes(), origin));
}

#[test]
fn file_preview_gif_refreshes_both_outputs_and_releases_on_disconnect() {
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};
    let mut shell = super::dock::open_dock();
    let data = preview::animation::tests::sample(2, gif::Repeat::Infinite);
    shell.show_link_message("sample.gif".into(), "Loading…".into());
    shell
        .file_preview
        .as_mut()
        .unwrap()
        .show(preview::decode_remote_gif(&data, &AtomicBool::new(false)));
    let first = shell.compose(106, 30).unwrap();
    assert!(frame_rows(&first.frame).join(" ").contains('▀'));
    let now = Instant::now();
    let ms = Duration::from_millis;
    assert_eq!(shell.preview_deadline(now, true), Some(now + ms(40)));
    assert!(shell.tick_preview(now + ms(40)));
    let second = shell.compose(106, 30).unwrap();
    assert!(first
        .frame
        .cells
        .iter()
        .zip(&second.frame.cells)
        .any(|(a, b)| b.symbol == "▀" && (a.symbol != b.symbol || a.fg != b.fg || a.bg != b.bg)));
    shell.set_preview_profile(Ok(()));
    shell.set_graphics_cell_size(8, 16, true);
    let kitty = shell.compose(106, 30).unwrap().graphics.into_inline_bytes();
    assert!(String::from_utf8_lossy(&kitty).contains("a=t"));
    assert_eq!(shell.preview_deadline(now + ms(50), false), None);
    assert!(!shell.tick_preview(now + ms(200)));
    assert_eq!(
        shell.preview_deadline(now + ms(200), true),
        Some(now + ms(280))
    );
    assert!(shell.tick_preview(now + ms(280)));
    let next = shell.compose(106, 30).unwrap().graphics.into_inline_bytes();
    assert!(String::from_utf8_lossy(&next).contains("a=t"));
    shell.mark_endpoint_disconnected(&crate::client::endpoint::ClientEndpointId::Local);
    assert!(shell.file_preview.is_none());
    assert!(shell.preview_deadline(now + ms(300), true).is_none());
    assert!(!shell.tick_preview(now + ms(400)));
}
