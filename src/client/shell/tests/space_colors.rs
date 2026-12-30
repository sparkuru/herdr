use super::*;

fn agent(pane_id: &str, workspace_id: &str, tab_id: &str, focused: bool) -> ClientShellAgent {
    ClientShellAgent {
        pane_id: pane_id.into(),
        workspace_id: workspace_id.into(),
        tab_id: tab_id.into(),
        name: Some(pane_id.into()),
        display_agent: None,
        agent: Some("pi".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: AgentStatus::Working,
        state_change_seq: 1,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused,
    }
}

fn spaces_with_agents() -> ClientShellSnapshot {
    let mut projected = snapshot();
    let mut workspace = projected.workspaces[0].clone();
    workspace.workspace_id = "ws_2".into();
    workspace.active_tab_id = "tab_2".into();
    workspace.label = "second".into();
    workspace.number = 2;
    workspace.focused = false;
    projected.workspaces.push(workspace);

    let mut tab = projected.tabs[0].clone();
    tab.tab_id = "tab_2".into();
    tab.workspace_id = "ws_2".into();
    tab.focused = false;
    projected.tabs.push(tab);
    for pane_id in ["pane_2", "pane_3"] {
        let mut pane = projected.panes[0].clone();
        pane.pane_id = pane_id.into();
        pane.workspace_id = "ws_2".into();
        pane.tab_id = "tab_2".into();
        pane.focused = false;
        projected.panes.push(pane);
    }
    for pane_id in ["pane_4", "pane_5"] {
        let mut pane = projected.panes[0].clone();
        pane.pane_id = pane_id.into();
        pane.focused = false;
        projected.panes.push(pane);
    }
    projected.agents = vec![
        agent("pane_1", "ws_1", "tab_1", true),
        agent("pane_4", "ws_1", "tab_1", false),
        agent("pane_5", "ws_1", "tab_1", false),
        agent("pane_2", "ws_2", "tab_2", false),
        agent("pane_3", "ws_2", "tab_2", false),
    ];
    projected
}

fn workspace_rect(state: &ClientShellState, id: &str) -> Rect {
    state
        .hits
        .workspaces
        .iter()
        .find(|hit| hit.workspace_id == id)
        .unwrap()
        .rect
}

fn agent_rect(state: &ClientShellState, id: &str) -> Rect {
    state
        .hits
        .agents
        .iter()
        .find(|(_, pane)| pane == id)
        .unwrap()
        .0
}

fn report_dark_host(state: &mut ClientShellState) {
    state.handle_raw_events(vec![RawInputEvent::HostDefaultColor {
        kind: crate::terminal_theme::DefaultColorKind::Background,
        color: crate::terminal_theme::RgbColor {
            r: 35,
            g: 38,
            b: 39,
        },
    }]);
}

fn assert_original_content_preserved(
    colored: &Buffer,
    original: &Buffer,
    selected: &[Rect],
    working_agents: &[Rect],
    wave_color: ratatui::style::Color,
) {
    fn rgb(color: ratatui::style::Color) -> Option<crate::terminal_theme::RgbColor> {
        match color {
            ratatui::style::Color::Rgb(r, g, b) => {
                Some(crate::terminal_theme::RgbColor { r, g, b })
            }
            _ => None,
        }
    }

    for y in colored.area.y..colored.area.bottom() {
        for x in colored.area.x..colored.area.right() {
            let new = &colored[(x, y)];
            let old = &original[(x, y)];
            let is_selected = selected
                .iter()
                .any(|rect| super::super::contains(*rect, (x, y)));
            if is_selected && new.symbol() == "▏" && old.symbol() == " " {
                continue;
            }
            assert_eq!(new.symbol(), old.symbol(), "{x},{y}");
            assert_eq!(new.modifier, old.modifier, "{x},{y}");
            // Decorative wave ink is mixed against the row background.
            if new.fg == old.fg || matches!(new.symbol(), "▁" | "▂" | "▃" | "▄" | "▅") {
                continue;
            }
            let (Some(fg_old), Some(fg_new), Some(bg)) = (rgb(old.fg), rgb(new.fg), rgb(new.bg))
            else {
                panic!("unexpected non-rgb foreground change at {x},{y}");
            };
            let is_status = matches!(
                old.symbol(),
                "●" | "○" | "◔" | "◑" | "◕" | "✓" | "×" | "◌" | "◐" | "◒" | "◓" | "◍"
            );
            let min = if is_status { 3.0 } else { 4.5 };
            assert!(
                fg_new.contrast_ratio(bg) >= min,
                "changed fg not readable at {x},{y}: {}",
                fg_new.contrast_ratio(bg)
            );
            let working_second_line = working_agents.iter().find_map(|rect| {
                (rect.height >= 2 && y == rect.y + 1 && x >= rect.x && x < rect.right())
                    .then_some(*rect)
            });
            if let Some(rect) = working_second_line {
                let base = colored[(rect.x, y)].bg;
                let worst = super::super::space_colors::tint(base, wave_color, 5).unwrap_or(base);
                let Some(worst) = rgb(worst) else {
                    panic!("working agent row must have rgb background at {x},{y}");
                };
                assert!(
                    fg_old.contrast_ratio(worst) < min,
                    "unnecessary fg change at {x},{y}: old {} new {} base {:?} worst {:?}",
                    fg_old.contrast_ratio(worst),
                    fg_new.contrast_ratio(bg),
                    bg,
                    worst
                );
            } else {
                assert!(
                    fg_old.contrast_ratio(bg) < min,
                    "unnecessary fg change at {x},{y}: old {} new {} bg {:?}",
                    fg_old.contrast_ratio(bg),
                    fg_new.contrast_ratio(bg),
                    bg
                );
            }
        }
    }
}

#[test]
fn pending_question_changes_only_agent_indicator_for_both_focus_states() {
    use crate::config::{AgentSidebarToken, StatusIndicatorStyle};

    let mut config = Config::default();
    config.ui.status_indicators = StatusIndicatorStyle::Symbols;
    config.ui.sidebar.agents.rows = vec![vec![
        AgentSidebarToken::StateIcon,
        AgentSidebarToken::StateText,
    ]];
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    report_dark_host(&mut state);
    let projected = spaces_with_agents();

    for auto_colors in [false, true] {
        state.config.auto_space_colors = auto_colors;
        for pane_id in ["pane_1", "pane_4"] {
            let row = super::super::agent_sidebar::agent_row(
                &projected,
                pane_id,
                &state.config,
                None,
                &ClientEndpointId::Local,
                true,
                &state.sections.prefs,
            )
            .expect("test agent row");
            let mut buffer = Buffer::empty(Rect::new(0, 0, 24, 1));
            super::super::agent_sidebar::render_agent_row(
                &mut buffer,
                Rect::new(0, 0, 24, 1),
                &row,
                &state.config,
            );
            assert_eq!(buffer[(1, 0)].symbol(), "×", "{pane_id}, {auto_colors}");
            assert_eq!(buffer[(1, 0)].fg, state.config.palette.red);
            assert_eq!(buffer[(3, 0)].symbol(), "w", "{pane_id}, {auto_colors}");
            assert_eq!(buffer[(3, 0)].fg, state.config.palette.yellow);
        }
    }
}

#[test]
fn space_colors_cover_entries_and_match_agents_without_changing_text() {
    for compact in [false, true] {
        let mut config = Config::default();
        config.ui.sidebar.spaces = toml::from_str(
            r##"rows = [["state_icon", { token = "workspace", fg = "#f8a", bold = false }], ["branch"]]"##,
        ).unwrap();
        config.ui.sidebar.agents = toml::from_str(
            r##"rows = [["state_icon", { token = "workspace", fg = "#8af" }], ["agent"]]"##,
        )
        .unwrap();
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
        report_dark_host(&mut state);
        state.sidebar_collapsed = compact;
        state.set_snapshot(Box::new(spaces_with_agents()));
        state.set_pane_surface(surface());
        let colored = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
        let first = workspace_rect(&state, "ws_1");
        let second = workspace_rect(&state, "ws_2");
        let selected_agent = agent_rect(&state, "pane_1");
        let unselected_same_space = [agent_rect(&state, "pane_4"), agent_rect(&state, "pane_5")];
        let other_agents = [agent_rect(&state, "pane_2"), agent_rect(&state, "pane_3")];
        if !compact {
            assert_eq!(second.height, 2, "the Space includes its branch row");
        }
        let normal = colored[(second.x, second.y)].bg;
        let selected = colored[(first.x, first.y)].bg;
        assert_ne!(normal, selected);
        for rect in std::iter::once(second).chain(other_agents) {
            for y in rect.y..rect.bottom() {
                for x in rect.x..rect.right() {
                    let bg = colored[(x, y)].bg;
                    if rect != second && y == rect.y + 1 && x > rect.x {
                        assert!((1..=5).any(|weight| super::super::space_colors::tint(
                            normal,
                            state.config.palette.yellow,
                            weight
                        ) == Some(bg)));
                    } else {
                        assert_eq!(bg, normal, "compact={compact}, {x},{y}");
                    }
                }
            }
        }
        assert_eq!(colored[(selected_agent.x, selected_agent.y)].bg, selected);
        let same_space_normal =
            colored[(unselected_same_space[0].x, unselected_same_space[0].y)].bg;
        assert_ne!(same_space_normal, selected);
        assert_eq!(
            colored[(unselected_same_space[1].x, unselected_same_space[1].y)].bg,
            same_space_normal
        );

        state.config.auto_space_colors = false;
        let original = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
        let working_agents = state
            .hits
            .agents
            .iter()
            .filter(|(rect, _)| rect.height >= 2)
            .map(|(rect, _)| *rect)
            .collect::<Vec<_>>();
        assert_original_content_preserved(
            &colored,
            &original,
            &[first, selected_agent],
            &working_agents,
            state.config.palette.yellow,
        );
        assert_eq!(
            original[(second.x, second.y)].bg,
            state.config.palette.sidebar_bg
        );
    }
}

#[test]
fn space_colors_follow_migrated_workspace_and_agents_in_both_layouts() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    report_dark_host(&mut state);
    state.set_snapshot(Box::new(spaces_with_agents()));
    state.set_pane_surface(surface());
    let accent = super::super::space_colors::accent_index(&ClientEndpointId::Local, "w7");
    state
        .config
        .preferences
        .local_accents
        .insert("ws_2".into(), accent);
    let expected = super::super::space_colors::background_for_index(
        accent,
        &state.config.palette,
        state.config.space_color_host,
        false,
    )
    .unwrap();
    for compact in [false, true] {
        state.sidebar_collapsed = compact;
        let frame = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
        for row in [workspace_rect(&state, "ws_2"), agent_rect(&state, "pane_2")] {
            assert_eq!(frame[(row.x, row.y)].bg, expected);
        }
    }
}

#[test]
fn space_colors_survive_reordering_and_agent_count_changes() {
    let initial = spaces_with_agents();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    report_dark_host(&mut state);
    state.set_snapshot(Box::new(initial.clone()));
    state.set_pane_surface(surface());
    let before = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let second = workspace_rect(&state, "ws_2");
    let color = before[(second.x, second.y)].bg;

    let mut changed = initial;
    changed.revision += 1;
    changed.workspaces.reverse();
    changed.agents.reverse();
    changed.agents.retain(|agent| agent.pane_id != "pane_3");
    for workspace in &mut changed.workspaces {
        workspace.worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: workspace.workspace_id == "ws_2",
        });
    }
    let mut updated_surface = surface();
    updated_surface.projection_revision = changed.revision;
    state.set_snapshot(Box::new(changed));
    state.set_pane_surface(updated_surface);
    let after = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let second = workspace_rect(&state, "ws_2");
    let agent = agent_rect(&state, "pane_2");
    assert_eq!(after[(second.x, second.y)].bg, color);
    assert_eq!(after[(agent.x, agent.y)].bg, color);
}

#[test]
fn sidebar_hover_tracks_only_the_pointed_entry_and_clears_on_leave_or_focus_loss() {
    use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    report_dark_host(&mut state);
    state.set_snapshot(Box::new(spaces_with_agents()));
    state.set_pane_surface(surface());
    let before = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let hovered = agent_rect(&state, "pane_4");
    let sibling = agent_rect(&state, "pane_5");
    let selected = agent_rect(&state, "pane_1");
    let moved = |column, row| {
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        })
    };

    let outcome = state.handle_raw_events(vec![moved(hovered.x + 1, hovered.y)]);
    assert!(outcome.repaint);
    let after = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    assert_ne!(
        after[(hovered.x, hovered.y)].bg,
        before[(hovered.x, hovered.y)].bg
    );
    for y in hovered.y..hovered.bottom() {
        assert_eq!(after[(hovered.x, y)].bg, after[(hovered.x, hovered.y)].bg);
    }
    assert_eq!(
        after[(sibling.x, sibling.y)].bg,
        before[(sibling.x, sibling.y)].bg
    );
    assert_eq!(
        after[(selected.x, selected.y)].bg,
        before[(selected.x, selected.y)].bg
    );
    assert!(
        !state
            .handle_raw_events(vec![moved(hovered.x + 2, hovered.y)])
            .repaint
    );

    let lost = state.handle_raw_events(vec![RawInputEvent::OuterFocusLost]);
    assert!(lost.repaint);
    let no_focus = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(
        no_focus[(hovered.x, hovered.y)].bg,
        before[(hovered.x, hovered.y)].bg
    );
    state.handle_raw_events(vec![RawInputEvent::OuterFocusGained]);
    assert!(
        state
            .handle_raw_events(vec![moved(hovered.x + 1, hovered.y)])
            .repaint
    );
    state.compose(100, 40).unwrap();
    assert!(state.handle_raw_events(vec![moved(99, 39)]).repaint);
    let left = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(
        left[(hovered.x, hovered.y)].bg,
        before[(hovered.x, hovered.y)].bg
    );
}

#[test]
fn sidebar_hover_follows_the_pointer_after_reordering_and_is_hidden_by_overlays() {
    use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

    let initial = spaces_with_agents();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    report_dark_host(&mut state);
    state.set_snapshot(Box::new(initial.clone()));
    state.set_pane_surface(surface());
    state.compose(100, 40).unwrap();
    let target = agent_rect(&state, "pane_4");
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: target.x + 1,
        row: target.y,
        modifiers: KeyModifiers::empty(),
    })]);
    let mut changed = initial;
    changed.revision += 1;
    changed.agents.reverse();
    let mut updated_surface = surface();
    updated_surface.projection_revision = changed.revision;
    state.set_snapshot(Box::new(changed));
    state.set_pane_surface(updated_surface);
    let moved = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let actual =
        super::super::render::sidebar_hover_rect(&state.hits, (target.x + 1, target.y)).unwrap();
    assert_eq!(actual.y, target.y);
    let hovered_color = moved[(actual.x, actual.y)].bg;
    state.sidebar_pointer = None;
    let without = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    assert_ne!(hovered_color, without[(actual.x, actual.y)].bg);

    state.sidebar_pointer = Some((actual.x + 1, actual.y));
    state.overlay = Some(ClientShellOverlay::GlobalMenu(ClientGlobalMenuOverlay {
        highlighted: 0,
        first_visible: 0,
    }));
    let overlay = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(
        overlay[(actual.x, actual.y)].bg,
        without[(actual.x, actual.y)].bg
    );
}

#[test]
fn space_colors_render_distinctly_with_a_light_theme_on_a_dark_terminal() {
    use crate::terminal_theme::{DefaultColorKind, RgbColor};

    let mut config = Config::default();
    config.theme.name = Some("rose-pine-dawn".into());
    config.theme.mode = Some(crate::config::ThemeMode::Transparent);
    config.ui.sidebar.spaces =
        toml::from_str(r#"rows = [["state_icon", "workspace"], ["branch"]]"#).unwrap();
    let mut projected = spaces_with_agents();
    projected.focused_workspace_id = Some("w8F".into());
    for workspace in &mut projected.workspaces {
        workspace.workspace_id = if workspace.workspace_id == "ws_1" {
            "w8F"
        } else {
            "w8Z"
        }
        .into();
    }
    for id in projected
        .tabs
        .iter_mut()
        .map(|tab| &mut tab.workspace_id)
        .chain(
            projected
                .panes
                .iter_mut()
                .map(|pane| &mut pane.workspace_id),
        )
        .chain(
            projected
                .agents
                .iter_mut()
                .map(|agent| &mut agent.workspace_id),
        )
    {
        *id = if id.as_str() == "ws_1" { "w8F" } else { "w8Z" }.into();
    }
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.handle_raw_events(vec![RawInputEvent::HostDefaultColor {
        kind: DefaultColorKind::Background,
        color: RgbColor {
            r: 35,
            g: 38,
            b: 39,
        },
    }]);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    let colored = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let first = workspace_rect(&state, "w8F");
    let second = workspace_rect(&state, "w8Z");
    let first_agent = agent_rect(&state, "pane_4");
    let second_agent = agent_rect(&state, "pane_2");
    let first_background = colored[(first_agent.x, first_agent.y)].bg;
    let second_background = colored[(second.x, second.y)].bg;
    assert_ne!(first_background, second_background);
    assert_ne!(colored[(first.x, first.y)].bg, first_background);
    assert_eq!(
        colored[(second_agent.x, second_agent.y)].bg,
        second_background
    );
    assert_eq!(second.height, 2);
    assert_eq!(colored[(second.x, second.y + 1)].bg, second_background);
    let ratatui::style::Color::Rgb(r, g, b) = second_background else {
        panic!("dark sidebar must have an RGB tint");
    };
    assert!(
        r <= 60 && g <= 60 && b <= 60,
        "unexpectedly bright background"
    );
    assert_eq!(colored[(first.x, first.y)].symbol(), "▏");
    assert_eq!(colored[(first.x, first.y + 1)].symbol(), "▏");

    state.config.auto_space_colors = false;
    let original = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let working_agents = state
        .hits
        .agents
        .iter()
        .filter(|(rect, _)| rect.height >= 2)
        .map(|(rect, _)| *rect)
        .collect::<Vec<_>>();
    assert_original_content_preserved(
        &colored,
        &original,
        &[first, agent_rect(&state, "pane_1")],
        &working_agents,
        state.config.palette.yellow,
    );
    let selected_text = (first.x..first.right())
        .find(|&x| {
            original[(x, first.y)].fg == state.config.palette.text
                && original[(x, first.y)].symbol() != " "
        })
        .expect("selected workspace text");
    assert_ne!(
        colored[(selected_text, first.y)].fg,
        original[(selected_text, first.y)].fg
    );
    assert_eq!(
        colored[(first.x + 1, first.y)].fg,
        original[(first.x + 1, first.y)].fg,
        "status dot foreground"
    );
    assert_eq!(
        colored[(first.x + 2, first.y + 1)].fg,
        original[(first.x + 2, first.y + 1)].fg,
        "branch color"
    );
    assert_eq!(
        colored[(first.x, first.y - 2)].bg,
        original[(first.x, first.y - 2)].bg,
        "header background"
    );
}

#[test]
fn transparent_light_theme_waits_for_host_before_tinting() {
    use crate::terminal_theme::{DefaultColorKind, RgbColor};
    use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

    let mut config = Config::default();
    config.theme.name = Some("rose-pine-dawn".into());
    config.theme.mode = Some(crate::config::ThemeMode::Transparent);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(spaces_with_agents()));
    state.set_pane_surface(surface());
    let unknown = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let selected = workspace_rect(&state, "ws_1");
    let outcome = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: selected.x + 1,
        row: selected.y,
        modifiers: KeyModifiers::empty(),
    })]);
    assert!(!outcome.repaint, "unknown host must not repaint on hover");
    let hovered = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(unknown, hovered, "unknown host must not tint on hover");
    state.handle_raw_events(vec![RawInputEvent::HostColorSchemeChanged(
        crate::terminal_theme::HostAppearance::Dark,
    )]);
    let appearance_only = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(
        unknown, appearance_only,
        "appearance alone has no sidebar RGB"
    );
    state.config.auto_space_colors = false;
    let original = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(unknown, original, "unknown host must preserve the old rows");

    state.config.auto_space_colors = true;
    let outcome = state.handle_raw_events(vec![RawInputEvent::HostDefaultColor {
        kind: DefaultColorKind::Background,
        color: RgbColor {
            r: 35,
            g: 38,
            b: 39,
        },
    }]);
    assert!(outcome.repaint);
    let colored = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let row = workspace_rect(&state, "ws_2");
    let agent = agent_rect(&state, "pane_2");
    let ratatui::style::Color::Rgb(r, g, b) = colored[(row.x, row.y)].bg else {
        panic!("host report must enable an RGB background")
    };
    assert!(r <= 60 && g <= 60 && b <= 60, "must use the dark host");
    assert_eq!(colored[(row.x, row.y)].bg, colored[(agent.x, agent.y)].bg);
}

#[test]
fn named_sidebar_background_keeps_original_rows_when_rgb_is_unknown() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    report_dark_host(&mut state);
    state.config.palette.sidebar_bg = ratatui::style::Color::Black;
    state.set_snapshot(Box::new(spaces_with_agents()));
    state.set_pane_surface(surface());
    let unknown = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    state.config.auto_space_colors = false;
    let original = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    assert_eq!(unknown, original);
}

#[test]
fn terminal_theme_space_colors_follow_host_appearance_and_fallback_when_unknown() {
    use crate::terminal_theme::{DefaultColorKind, HostAppearance, RgbColor};
    use ratatui::style::Color;

    for compact in [false, true] {
        let mut config = Config::default();
        config.theme.name = Some("terminal".into());
        config.theme.mode = Some(crate::config::ThemeMode::Transparent);
        let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
        state.sidebar_collapsed = compact;
        state.set_snapshot(Box::new(spaces_with_agents()));
        state.set_pane_surface(surface());

        // Without any host information, preserve the old sidebar colors.
        let unknown = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
        state.config.auto_space_colors = false;
        let original = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
        assert_eq!(unknown, original, "compact={compact}");
        state.config.auto_space_colors = true;

        let mut last_color = None;
        for (background, foreground, light) in [
            (
                RgbColor {
                    r: 245,
                    g: 245,
                    b: 245,
                },
                RgbColor {
                    r: 25,
                    g: 25,
                    b: 25,
                },
                true,
            ),
            (
                RgbColor {
                    r: 25,
                    g: 25,
                    b: 25,
                },
                RgbColor {
                    r: 235,
                    g: 235,
                    b: 235,
                },
                false,
            ),
        ] {
            let outcome = state.handle_raw_events(vec![
                RawInputEvent::HostDefaultColor {
                    kind: DefaultColorKind::Foreground,
                    color: foreground,
                },
                RawInputEvent::HostDefaultColor {
                    kind: DefaultColorKind::Background,
                    color: background,
                },
            ]);
            assert!(outcome.repaint, "host appearance change should repaint");
            let rendered = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
            let selected = workspace_rect(&state, "ws_1");
            let space = workspace_rect(&state, "ws_2");
            let agent = agent_rect(&state, "pane_2");
            let selected_color = rendered[(selected.x, selected.y)].bg;
            let Color::Rgb(r, g, b) = selected_color else {
                panic!("expected an automatic background after host detection");
            };
            let selected_color = RgbColor { r, g, b };
            assert_eq!(
                selected_color.inferred_appearance()
                    == crate::terminal_theme::HostAppearance::Light,
                light
            );
            assert!(foreground.contrast_ratio(selected_color) >= 4.5);
            assert_eq!(
                rendered[(space.x, space.y)].bg,
                rendered[(agent.x, agent.y)].bg
            );
            if let Some(previous) = last_color {
                assert_ne!(selected_color, previous);
            }
            last_color = Some(selected_color);
            let working_agents = state
                .hits
                .agents
                .iter()
                .filter(|(rect, _)| rect.height >= 2)
                .map(|(rect, _)| *rect)
                .collect::<Vec<_>>();
            assert_original_content_preserved(
                &rendered,
                &original,
                &[selected, agent_rect(&state, "pane_1")],
                &working_agents,
                state.config.palette.yellow,
            );
        }

        // An explicit scheme report invalidates the cached OSC 11 color until
        // a matching background report arrives.
        let outcome = state.handle_raw_events(vec![RawInputEvent::HostColorSchemeChanged(
            HostAppearance::Light,
        )]);
        assert!(outcome.repaint);
        assert_eq!(
            state.config.space_color_host.appearance,
            Some(HostAppearance::Light)
        );
        let awaiting_rgb = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
        state.config.auto_space_colors = false;
        let original = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
        assert_eq!(awaiting_rgb, original, "stale host RGB must not be used");

        state.config.auto_space_colors = true;
        let refreshed = state.handle_raw_events(vec![RawInputEvent::HostDefaultColor {
            kind: DefaultColorKind::Background,
            color: RgbColor {
                r: 25,
                g: 25,
                b: 25,
            },
        }]);
        assert!(refreshed.repaint);
        let actual = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
        let row = workspace_rect(&state, "ws_2");
        let Color::Rgb(r, g, b) = actual[(row.x, row.y)].bg else {
            panic!("fresh RGB must restore automatic background")
        };
        assert!(
            r < 100 && g < 100 && b < 100,
            "actual dark RGB wins over light appearance"
        );

        state.handle_raw_events(vec![RawInputEvent::HostColorSchemeChanged(
            HostAppearance::Light,
        )]);
        let repeated = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
        assert_eq!(
            actual[(row.x, row.y)].bg,
            repeated[(row.x, row.y)].bg,
            "a repeated appearance report must not invalidate the RGB"
        );
    }
}

#[test]
fn agent_motion_preserves_text_and_respects_reduced_motion() {
    let mut config = Config::default();
    config.ui.sidebar.agents =
        toml::from_str(r#"rows = [["state_icon", "workspace"], ["agent"]]"#).unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(spaces_with_agents()));
    state.set_pane_surface(surface());
    let frame = state.compose(100, 40).unwrap();
    let now = std::time::Instant::now();
    let patch = state.tick_agent_motion(now, Some(&frame)).unwrap();
    assert!(!patch.rows.is_empty());
    for row in &patch.rows {
        assert!(state.hits.agents.iter().any(|(rect, _)| {
            row.y == rect.y + 1
                && row.x == rect.x + 1
                && row.cells.len() + 1 == usize::from(rect.width)
        }));
    }
    let patched = super::super::apply_composed_surface_patch(&frame, patch).unwrap();
    for row in &state.hits.agents {
        let start = usize::from(row.0.y + 1) * 100 + usize::from(row.0.x + 3);
        for i in start..start + row.1.len() {
            assert_eq!(patched.cells[i].symbol, frame.cells[i].symbol);
            assert_eq!(patched.cells[i].fg, frame.cells[i].fg);
        }
    }
    assert_eq!(patched.cells, state.compose(100, 40).unwrap().cells);
    state.outer_focused = Some(false);
    let background = state.compose(100, 40).unwrap();
    assert_eq!(patched.cells, background.cells);
    let patch = (1..=4).find_map(|tick| {
        state.tick_agent_motion(
            now + std::time::Duration::from_millis(100 * tick),
            Some(&background),
        )
    });
    assert!(patch.is_some(), "the next wave should appear without focus");
    state.config.reduced_motion = true;
    let frame = state.compose(100, 40).unwrap();
    assert!(state
        .tick_agent_motion(now + std::time::Duration::from_secs(1), Some(&frame))
        .is_none());
}

#[test]
fn agent_motion_question_spans_two_rows_and_fades_without_moving_text() {
    let mut config = Config::default();
    config.ui.sidebar.agents =
        toml::from_str(r#"rows = [["state_icon", "workspace"], ["agent"]]"#).unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    report_dark_host(&mut state);
    let mut snapshot = spaces_with_agents();
    snapshot.agents.truncate(1);
    snapshot.agents[0].agent_status = AgentStatus::Blocked;
    state.set_snapshot(Box::new(snapshot.clone()));
    state.set_pane_surface(surface());
    let mut frame = state.compose(106, 40).unwrap().frame;
    let rect = agent_rect(&state, "pane_1");
    for y in rect.y..rect.bottom() {
        let start = usize::from(y) * 106 + usize::from(rect.x);
        let line = &frame.cells[start..start + usize::from(rect.width)];
        assert!(line.iter().any(|c| c
            .symbol
            .starts_with(|s| ('\u{2801}'..='\u{28ff}').contains(&s))));
    }
    let now = std::time::Instant::now();
    for tick in 1..=44 {
        if tick == 37 {
            snapshot.agents[0].agent_status = AgentStatus::Idle;
            state.set_snapshot(Box::new(snapshot.clone()));
            frame = state.compose(106, 40).unwrap().frame;
        }
        if let Some(patch) = state.tick_agent_motion(
            now + std::time::Duration::from_millis(tick * 100),
            Some(&frame),
        ) {
            frame = super::super::apply_composed_surface_patch(&frame, patch).unwrap();
        }
        assert_eq!(
            frame.cells,
            state.compose(106, 40).unwrap().frame.cells,
            "tick {tick}"
        );
    }
    assert!(!frame.cells.iter().any(|c| c
        .symbol
        .starts_with(|s| ('\u{2801}'..='\u{28ff}').contains(&s))));
}

#[test]
fn agent_motion_done_settles_then_clears_only_on_presented_result() {
    let mut config = Config::default();
    config.ui.sidebar.agents =
        toml::from_str(r#"rows = [["state_icon", "workspace"], ["agent"]]"#).unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    report_dark_host(&mut state);
    let mut projected = spaces_with_agents();
    projected.agents.retain(|agent| agent.pane_id == "pane_4");
    state.set_snapshot(Box::new(projected.clone()));
    state.set_pane_surface(surface());
    state.compose(106, 40).unwrap();
    projected.agents[0].agent_status = AgentStatus::Idle;
    projected.agents[0].state_change_seq += 1;
    projected.revision += 1;
    state.set_snapshot(Box::new(projected.clone()));
    let mut background = surface();
    background.projection_revision = projected.revision;
    state.set_pane_surface(background.clone());
    let mut frame = state.compose(106, 40).unwrap().frame;
    let rect = agent_rect(&state, "pane_4");
    let marks = |frame: &FrameData| {
        (rect.y..rect.bottom())
            .filter(|&y| {
                let start = usize::from(y) * 106 + usize::from(rect.x);
                frame.cells[start..start + usize::from(rect.width)]
                    .iter()
                    .any(|c| {
                        c.symbol
                            .starts_with(|s| ('\u{2801}'..='\u{28ff}').contains(&s))
                    })
            })
            .count()
    };
    let now = std::time::Instant::now();
    assert_eq!(marks(&frame), 0);
    for tick in 1..=20 {
        if let Some(patch) = state.tick_agent_motion(
            now + std::time::Duration::from_millis(tick * 100),
            Some(&frame),
        ) {
            frame = super::super::apply_composed_surface_patch(&frame, patch).unwrap();
        }
        let full = state.compose(106, 40).unwrap();
        assert!(frame.cells == full.frame.cells, "tick {tick}");
    }
    assert_eq!(marks(&frame), 2);
    let start = usize::from(rect.y) * 106 + usize::from(rect.x);
    assert_eq!(frame.cells[start + 1].symbol, "✓");
    for y in 0..2 {
        let line = start + y * 106;
        for x in 1..usize::from(rect.width) {
            assert_eq!(frame.cells[line + x].bg, frame.cells[line + 1].bg);
        }
    }
    assert!(state
        .tick_agent_motion(now + std::time::Duration::from_secs(3), Some(&frame))
        .is_none());
    background.panes[0].pane_id = "pane_4".into();
    background.surface_revision += 1;
    state.set_pane_surface(background);
    let seen = state.compose(106, 40).unwrap();
    assert_eq!(marks(&seen.frame), 0);
    assert_eq!(
        seen.frame.cells[usize::from(rect.y) * 106 + usize::from(rect.x) + 1].symbol,
        "○"
    );
}

#[test]
fn row_mix_levels_are_distinct_and_hover_is_intermediate() {
    use crate::terminal_theme::{DefaultColorKind, RgbColor};
    use ratatui::style::Color;

    let mut config = Config::default();
    config.theme.name = Some("rose-pine-dawn".into());
    config.theme.mode = Some(crate::config::ThemeMode::Transparent);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(spaces_with_agents()));
    state.set_pane_surface(surface());
    state.handle_raw_events(vec![RawInputEvent::HostDefaultColor {
        kind: DefaultColorKind::Background,
        color: RgbColor {
            r: 35,
            g: 38,
            b: 39,
        },
    }]);
    let frame = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let normal = workspace_rect(&state, "ws_2");
    let selected = workspace_rect(&state, "ws_1");
    let normal_bg = frame[(normal.x, normal.y)].bg;
    let selected_bg = frame[(selected.x, selected.y)].bg;
    let hover_bg = super::super::space_colors::hover_background(normal_bg);
    assert_ne!(normal_bg, selected_bg);
    assert_ne!(normal_bg, hover_bg);
    assert_ne!(selected_bg, hover_bg);

    // The tinted row must keep known RGB text/status readable.
    for (rect, bg_color) in [(normal, normal_bg), (selected, selected_bg)] {
        let Color::Rgb(r, g, b) = bg_color else {
            panic!("expected rgb row background");
        };
        let bg = RgbColor { r, g, b };
        let Color::Rgb(hr, hg, hb) = super::super::space_colors::hover_background(bg_color) else {
            panic!("expected rgb hover background");
        };
        let hover = RgbColor {
            r: hr,
            g: hg,
            b: hb,
        };
        for x in rect.x..rect.right() {
            for y in rect.y..rect.bottom() {
                let cell = &frame[(x, y)];
                let Color::Rgb(r, g, b) = cell.fg else {
                    continue;
                };
                let fg = RgbColor { r, g, b };
                if cell.symbol().trim().is_empty() || cell.symbol() == "▏" {
                    continue;
                }
                let is_status = matches!(
                    cell.symbol(),
                    "●" | "○" | "◔" | "◑" | "◕" | "✓" | "×" | "◌" | "◐" | "◒" | "◓"
                );
                let min = if is_status { 3.0 } else { 4.5 };
                assert!(
                    fg.contrast_ratio(bg) >= min,
                    "contrast {} < {} for {:?} at {x},{y}",
                    fg.contrast_ratio(bg),
                    min,
                    cell.symbol()
                );
                assert!(
                    fg.contrast_ratio(hover) >= min,
                    "hover contrast {} < {} for {:?} at {x},{y}",
                    fg.contrast_ratio(hover),
                    min,
                    cell.symbol()
                );
            }
        }
    }
}

#[test]
fn light_sidebar_mix_levels_keep_distinct_rows() {
    use crate::terminal_theme::{DefaultColorKind, RgbColor};
    use ratatui::style::Color;

    let mut config = Config::default();
    config.theme.name = Some("rose-pine-dawn".into());
    config.theme.mode = Some(crate::config::ThemeMode::Transparent);
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config));
    state.set_snapshot(Box::new(spaces_with_agents()));
    state.set_pane_surface(surface());
    state.handle_raw_events(vec![RawInputEvent::HostDefaultColor {
        kind: DefaultColorKind::Background,
        color: RgbColor {
            r: 245,
            g: 245,
            b: 240,
        },
    }]);
    let frame = state.compose(100, 40).unwrap().to_ratatui_buffer().unwrap();
    let normal = workspace_rect(&state, "ws_2");
    let selected = workspace_rect(&state, "ws_1");
    let normal_bg = frame[(normal.x, normal.y)].bg;
    let selected_bg = frame[(selected.x, selected.y)].bg;
    let hover_bg = super::super::space_colors::hover_background(normal_bg);
    assert_ne!(normal_bg, selected_bg);
    assert_ne!(normal_bg, hover_bg);
    assert_ne!(selected_bg, hover_bg);
    for bg in [normal_bg, selected_bg, hover_bg] {
        let Color::Rgb(r, g, b) = bg else {
            panic!("expected rgb")
        };
        assert!(
            RgbColor { r, g, b }.inferred_appearance()
                == crate::terminal_theme::HostAppearance::Light
        );
    }
}
