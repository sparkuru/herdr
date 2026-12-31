use super::*;

fn rule(id: u64, target: &str, local: u16, listening: bool) -> Rule {
    Rule {
        id,
        revision: id + 10,
        target: target.into(),
        local,
        remote: 80,
        temporary: false,
        needs_identity: false,
        listening,
        connections: 0,
        error: None,
    }
}

fn shell() -> ClientShellState {
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.ports = Ports::default();
    shell.ports.open = true;
    shell
}

fn rows(buffer: &Buffer) -> Vec<String> {
    (buffer.area.y..buffer.area.bottom())
        .map(|y| {
            (buffer.area.x..buffer.area.right())
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        })
        .collect()
}

fn popup_form(shell: &ClientShellState) -> FormMode {
    match shell.ports.popup.clone() {
        Some(Popup::Form(mode)) => mode,
        _ => panic!("expected form"),
    }
}

fn paint_popup(shell: &mut ClientShellState, width: u16, height: u16) {
    let palette = crate::app::client_palette_from_config(&Config::default());
    let mut buffer = Buffer::empty(Rect::new(0, 0, width, height));
    shell.hits.ports = render(
        &mut buffer,
        &shell.ports,
        &palette,
        Rect::new(0, 0, width, height),
    )
    .expect("popup")
    .hits;
}

fn menu_mouse(kind: MouseEventKind, point: (u16, u16)) -> MouseEvent {
    MouseEvent {
        kind,
        column: point.0,
        row: point.1,
        modifiers: crossterm::event::KeyModifiers::empty(),
    }
}

#[test]
fn grouping_counts_rules_not_connections_and_retains_collapsed_total() {
    let mut ports = Ports {
        rules: vec![
            rule(1, "lab-aio", 8001, true),
            rule(2, "lab-aio", 8002, true),
            rule(3, "lab-aio", 8003, false),
            rule(4, "mba", 8004, false),
        ],
        ..Ports::default()
    };
    ports.rules[0].connections = 7;
    ports.rules[3].error = Some("authentication failed".into());
    ports.rules[2].temporary = true;
    let palette = crate::app::client_palette_from_config(&Config::default());
    let mut buffer = Buffer::empty(Rect::new(0, 0, 42, 12));
    let area = buffer.area;
    let hits = render_sidebar(&mut buffer, area, &ports, &palette);
    let lines = rows(&buffer);
    assert!(lines[0].contains("Ports 4"));
    assert!(lines.iter().any(|line| line.contains("lab-aio (3)")));
    assert!(lines.iter().any(|line| line.contains("mba (1)")));
    assert!(lines
        .iter()
        .any(|line| line.contains("8003") && line.contains("CLI")));
    assert!(lines
        .iter()
        .any(|line| line.contains("8004") && line.contains("authentication failed")));
    let first = hits
        .entries
        .iter()
        .find_map(|(rect, hit)| matches!(hit, SidebarHit::Rule(1, _)).then_some(*rect))
        .expect("first row");
    assert_eq!(buffer[(first.right() - 1, first.y)].symbol(), "7");
    ports.pointer = Some((1, 1));
    let mut hovered = Buffer::empty(area);
    render_sidebar(&mut hovered, area, &ports, &palette);
    assert!(rows(&hovered)[1].contains("lab-aio (3)"));
    assert!(rows(&hovered)[1].ends_with("+..."));
    ports.pointer = None;
    ports.collapsed.insert("lab-aio".into());
    let mut collapsed = Buffer::empty(Rect::new(0, 0, 42, 12));
    let area = collapsed.area;
    let collapsed_hits = render_sidebar(&mut collapsed, area, &ports, &palette);
    let lines = rows(&collapsed);
    assert!(lines.iter().any(|line| line.contains("lab-aio (3)")));
    assert!(!collapsed_hits
        .entries
        .iter()
        .any(|(_, hit)| matches!(hit, SidebarHit::Rule(1..=3, _))));
    assert!(collapsed_hits
        .entries
        .iter()
        .any(|(_, hit)| matches!(hit, SidebarHit::Rule(4, _))));
}

#[test]
fn narrow_hover_keeps_group_and_connection_counts_visible() {
    let target = "very-long-host-name.example";
    let mut first = rule(1, target, 8001, true);
    first.connections = 7;
    let mut ports = Ports {
        rules: vec![
            first,
            rule(2, target, 8002, false),
            rule(3, target, 8003, false),
        ],
        selected_group: Some(target.into()),
        ..Ports::default()
    };
    let palette = crate::app::client_palette_from_config(&Config::default());
    let area = Rect::new(0, 0, 12, 8);
    let mut before = Buffer::empty(area);
    render_sidebar(&mut before, area, &ports, &palette);
    let initial_group = rows(&before)[1].clone();
    assert!(initial_group.contains("(3)"));
    ports.pointer = Some((1, 1));
    let mut hovered = Buffer::empty(area);
    render_sidebar(&mut hovered, area, &ports, &palette);
    let hovered_group = rows(&hovered)[1].clone();
    assert!(hovered_group.contains("v… (3)"));
    assert!(hovered_group.ends_with("+..."));

    ports.selected_group = None;
    ports.selected = Some(1);
    ports.pointer = Some((1, 2));
    let mut selected = Buffer::empty(area);
    let hits = render_sidebar(&mut selected, area, &ports, &palette);
    assert_eq!(selected[(area.right() - 1, 2)].symbol(), "7");
    assert!(hits
        .entries
        .iter()
        .any(|(_, hit)| matches!(hit, SidebarHit::RuleMenu(1, 11))));
}

#[test]
fn unicode_group_count_stays_adjacent_and_clicking_it_folds_the_group() {
    let target = "服务器remote.example";
    let mut shell = shell();
    shell.ports.rules = vec![
        rule(1, target, 8001, true),
        rule(2, target, 8002, false),
        rule(3, target, 8003, false),
    ];
    shell.ports.pointer = Some((1, 1));
    let palette = crate::app::client_palette_from_config(&Config::default());
    let area = Rect::new(0, 0, 16, 8);
    let mut buffer = Buffer::empty(area);
    let hits = render_sidebar(&mut buffer, area, &shell.ports, &palette);
    let rendered_rows = rows(&buffer);
    let line = &rendered_rows[1];
    assert!(line.contains("… (3)"));
    assert!(line.ends_with("+..."));
    assert_eq!(buffer[(2, 1)].symbol(), "服");
    assert_eq!(buffer[(4, 1)].symbol(), "务");
    let count_x = (area.x..area.right())
        .find(|x| buffer[(*x, 1)].symbol() == "(")
        .expect("visible group count");
    assert!(matches!(
        hits.entries.iter().find(|(rect, _)| contains(*rect, (count_x, 1))),
        Some((_, SidebarHit::Group(group))) if group == target
    ));
    shell.hits.ports_sidebar = hits;
    shell.ports_sidebar_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: count_x,
            row: 1,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
        &mut ClientShellInput::default(),
    );
    assert!(shell.ports.collapsed.contains(target));
}

#[test]
fn narrow_hover_keeps_three_digit_group_count_and_actions() {
    let target = "long-host.example";
    let ports = Ports {
        rules: (1..=100).map(|id| rule(id, target, 8000, false)).collect(),
        pointer: Some((1, 1)),
        ..Ports::default()
    };
    let palette = crate::app::client_palette_from_config(&Config::default());
    let area = Rect::new(0, 0, 12, 8);
    let mut buffer = Buffer::empty(area);
    render_sidebar(&mut buffer, area, &ports, &palette);
    let rendered_rows = rows(&buffer);
    assert!(rendered_rows[1].contains("(100)"));
    assert!(rendered_rows[1].ends_with("+..."));
}

#[test]
fn selected_forward_shows_connection_count_after_success() {
    let mut listening = rule(1, "lab-aio", 8080, true);
    listening.connections = 2;
    let mut ports = Ports {
        rules: vec![listening.clone()],
        selected: Some(1),
        message: Some("Updating forwards…".into()),
        ..Ports::default()
    };
    assert!(ports.accept_reply(Reply {
        rules: Some(vec![listening]),
        error: None,
        action: true
    }));
    assert!(ports.message.is_none());
    let palette = crate::app::client_palette_from_config(&Config::default());
    let area = Rect::new(0, 0, 42, 8);
    for (connections, expected) in [
        (2, "Listening · 2 connections"),
        (1, "Listening · 1 connection"),
        (0, "Listening · 0 connections"),
    ] {
        ports.rules[0].connections = connections;
        let mut buffer = Buffer::empty(area);
        render_sidebar(&mut buffer, area, &ports, &palette);
        assert!(rows(&buffer)
            .last()
            .is_some_and(|line| line.contains(expected)));
    }
}

#[test]
fn error_details_can_be_read_and_scrolled_without_manager_access() {
    let mut shell = shell();
    let mut failed = rule(4, "lab", 4000, false);
    failed.error = Some(format!(
        "{}\nEND-OF-ERROR",
        "authentication failed ".repeat(20)
    ));
    shell.ports.rules.push(failed);
    let target = MenuTarget::Rule(4, 14);
    assert!(shell
        .ports
        .menu_items(&target)
        .contains(&MenuAction::Details));
    shell.ports_activate_menu(
        target,
        MenuAction::Details,
        &mut ClientShellInput::default(),
    );
    let palette = crate::app::client_palette_from_config(&Config::default());
    let area = Rect::new(0, 0, 30, 10);
    let mut buffer = Buffer::empty(area);
    shell.hits.ports = render(&mut buffer, &shell.ports, &palette, area)
        .expect("details")
        .hits;
    assert!(rows(&buffer).join("\n").contains("lab:4000"));
    let page_down =
        crate::input::TerminalKey::new(KeyCode::PageDown, crossterm::event::KeyModifiers::empty());
    for _ in 0..20 {
        shell.ports_key(&page_down, &mut ClientShellInput::default());
    }
    let mut end = Buffer::empty(area);
    render(&mut end, &shell.ports, &palette, area).expect("scrolled details");
    assert!(rows(&end).join("\n").contains("END-OF-ERROR"));
    assert!(shell.ports.jobs.is_empty());
}

#[test]
fn create_defaults_to_remote_port_and_uses_identity_only_for_matching_target() {
    let mut shell = shell();
    shell.ports.direct_target = Some("lab-aio".into());
    shell.ports.direct_identity = Some(PathBuf::from("private-key"));
    shell.ports.direct_context_known = true;
    shell.ports_form(FormMode::Add, Some("lab-aio"));
    shell.ports.remote = TextEditor::from("3000");
    shell.ports_submit_form(popup_form(&shell));
    let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
        panic!("expected action");
    };
    match actions.as_slice() {
        [Action::Add(spec)] => {
            assert_eq!(
                (spec.target.as_str(), spec.local, spec.remote),
                ("lab-aio", 3000, 3000)
            );
            assert_eq!(
                spec.identity.as_deref(),
                Some(std::path::Path::new("private-key"))
            );
        }
        _ => panic!("expected Add"),
    }
    shell.ports.accept_reply(Reply {
        rules: Some(Vec::new()),
        error: None,
        action: true,
    });
    shell.ports_form(FormMode::Add, Some("mba"));
    shell.ports.remote = TextEditor::from("8080");
    shell.ports_submit_form(popup_form(&shell));
    let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
        panic!("expected action");
    };
    assert!(matches!(actions.as_slice(), [Action::Add(spec)] if spec.identity.is_none()));
}

#[test]
fn default_target_follows_the_current_endpoint_without_changing_existing_rules() {
    let profile = SavedSshEndpoint::new("Lab", "lab-alias", "default").expect("profile");
    let mut ports = Ports {
        direct_target: Some("direct-alias".into()),
        rules: vec![rule(1, "elsewhere", 8080, true)],
        ..Ports::default()
    };
    ports.set_profiles(std::slice::from_ref(&profile));
    ports.update_default_target(&ClientEndpointId::Ssh(profile.id));
    assert_eq!(ports.default_target, "lab-alias");
    ports.update_default_target(&ClientEndpointId::Local);
    assert_eq!(ports.default_target, "direct-alias");
    assert_eq!(ports.rules[0].target, "elsewhere");
}

#[test]
fn editing_moves_the_rule_between_groups_using_its_original_revision() {
    let mut shell = shell();
    let original = rule(4, "lab", 4000, false);
    shell.ports.rules.push(original.clone());
    shell.ports_form(FormMode::Edit(original.clone()), None);
    shell.ports.target = TextEditor::from("mba");
    shell.ports_submit_form(popup_form(&shell));
    let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
        panic!("expected edit");
    };
    assert!(matches!(actions.as_slice(), [Action::Edit(4, 14, spec)] if spec.target == "mba"));
    let mut moved = original;
    moved.target = "mba".into();
    moved.revision += 1;
    assert!(shell.ports.accept_reply(Reply {
        rules: Some(vec![moved]),
        error: None,
        action: true
    }));
    assert_eq!(shell.ports.rules[0].target, "mba");
}

#[test]
fn existing_rules_do_not_inherit_the_viewing_windows_identity() {
    let mut shell = shell();
    shell.ports.direct_target = Some("lab".into());
    shell.ports.direct_identity = Some(PathBuf::from("window-b-key"));
    shell.ports.direct_context_known = true;
    let mut saved = rule(3, "lab", 3000, false);
    saved.needs_identity = true;
    shell.ports.rules.push(saved.clone());

    shell.ports_form(FormMode::Edit(saved.clone()), None);
    shell.ports_submit_form(popup_form(&shell));
    let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
        panic!("expected edit");
    };
    assert!(matches!(actions.as_slice(), [Action::Edit(3, 13, spec)] if spec.identity.is_none()));
    shell.ports.accept_reply(Reply {
        rules: Some(vec![saved.clone()]),
        error: None,
        action: true,
    });

    shell.ports_activate_menu(
        MenuTarget::Rule(3, 13),
        MenuAction::Start,
        &mut ClientShellInput::default(),
    );
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Form(FormMode::Start(_, false)))
    ));
    shell.ports_submit_form(popup_form(&shell));
    assert!(shell.ports.jobs.is_empty());
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|message| message.contains("identity")));
    shell.ports.identity = TextEditor::from("rule-key");
    shell.ports_submit_form(popup_form(&shell));
    assert!(matches!(&shell.ports.popup,
        Some(Popup::Confirm { actions, .. })
            if matches!(actions.as_slice(), [Action::Start(3, 13, Some(path))] if path == std::path::Path::new("rule-key"))));

    shell.ports.rules[0].listening = true;
    shell.ports_activate_menu(
        MenuTarget::Rule(3, 13),
        MenuAction::Restart,
        &mut ClientShellInput::default(),
    );
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Form(FormMode::Start(_, true)))
    ));
    shell.ports_submit_form(popup_form(&shell));
    assert!(shell.ports.jobs.is_empty());
    shell.ports.identity = TextEditor::from("explicit-restart-key");
    shell.ports_submit_form(popup_form(&shell));
    assert!(matches!(&shell.ports.popup,
        Some(Popup::Confirm { actions, .. })
            if matches!(actions.as_slice(), [Action::Restart(3, 13, Some(path))] if path == std::path::Path::new("explicit-restart-key"))));
}

#[test]
fn start_restart_and_batch_without_required_identity_pass_none() {
    let mut shell = shell();
    shell.ports.direct_target = Some("lab".into());
    shell.ports.direct_identity = Some(PathBuf::from("window-b-key"));
    shell.ports.direct_context_known = true;
    shell.ports.rules = vec![rule(1, "lab", 8001, false), rule(2, "lab", 8002, true)];

    shell.ports_activate_menu(
        MenuTarget::Rule(1, 11),
        MenuAction::Start,
        &mut ClientShellInput::default(),
    );
    let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
        panic!("expected start");
    };
    assert!(matches!(actions.as_slice(), [Action::Start(1, 11, None)]));

    shell.ports_activate_menu(
        MenuTarget::Rule(2, 12),
        MenuAction::Restart,
        &mut ClientShellInput::default(),
    );
    assert!(matches!(&shell.ports.popup,
        Some(Popup::Confirm { actions, .. }) if matches!(actions.as_slice(), [Action::Restart(2, 12, None)])));
    shell.close_ports_popup();

    shell.ports_activate_menu(
        MenuTarget::Group("lab".into()),
        MenuAction::StartAll,
        &mut ClientShellInput::default(),
    );
    assert!(matches!(&shell.ports.popup,
        Some(Popup::Confirm { actions, .. }) if matches!(actions.as_slice(), [Action::Start(1, 11, None)])));
}

#[test]
fn cli_rule_must_be_kept_before_any_edit_path() {
    let mut shell = shell();
    let mut temporary = rule(7, "lab", 7000, true);
    temporary.temporary = true;
    shell.ports.rules.push(temporary.clone());
    let target = MenuTarget::Rule(7, 17);
    let menu = shell.ports.menu_items(&target);
    assert!(!menu.contains(&MenuAction::Edit));
    assert!(menu.contains(&MenuAction::Keep));
    assert!(menu.contains(&MenuAction::Stop));
    assert!(menu.contains(&MenuAction::CopyAddress));

    shell.ports_menu(target.clone());
    shell.ports_activate_menu(target, MenuAction::Edit, &mut ClientShellInput::default());
    assert!(matches!(shell.ports.popup, Some(Popup::Menu { .. })));
    shell.ports_form(FormMode::Edit(temporary.clone()), None);
    assert!(matches!(shell.ports.popup, Some(Popup::Menu { .. })));
    shell.ports_submit_form(FormMode::Edit(temporary));
    assert!(shell.ports.jobs.is_empty());
    assert!(shell
        .ports
        .message
        .as_deref()
        .is_some_and(|message| message.contains("Keep")));
}

#[test]
fn invalid_fields_and_unknown_direct_context_cannot_silently_start() {
    let mut shell = shell();
    shell.ports.direct_target = Some("lab".into());
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.remote = TextEditor::from("80");
    shell.ports_submit_form(popup_form(&shell));
    assert!(shell.ports.jobs.is_empty());
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|message| message.contains("identity")));
    shell.ports.identity = TextEditor::from("explicit-key");
    shell.ports.remote = TextEditor::from("65536");
    shell.ports_submit_form(popup_form(&shell));
    assert!(shell.ports.jobs.is_empty());
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|message| message.contains("65535")));
}

#[test]
fn changing_the_host_discards_a_manually_entered_identity() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.identity = TextEditor::from("private-key");
    shell.ports.focus = 0;
    assert!(shell.ports.insert("-other"));
    assert!(shell.ports.identity.is_empty());
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|message| message.contains("cleared")));
}

#[test]
fn destructive_actions_require_confirmation_and_keep_the_captured_revision() {
    let mut shell = shell();
    let rule = rule(3, "lab", 3000, true);
    shell.ports.rules.push(rule.clone());
    shell.ports_menu(MenuTarget::Rule(rule.id, rule.revision));
    shell.ports_activate_menu(
        MenuTarget::Rule(rule.id, rule.revision),
        MenuAction::Stop,
        &mut ClientShellInput::default(),
    );
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Confirm { selected: 0, .. })
    ));
    assert!(shell.ports.jobs.is_empty());
    shell.ports_activate_choice(0, &mut ClientShellInput::default());
    assert!(shell.ports.jobs.is_empty());
    shell.ports_menu(MenuTarget::Rule(rule.id, rule.revision));
    shell.ports_activate_menu(
        MenuTarget::Rule(rule.id, rule.revision),
        MenuAction::Remove,
        &mut ClientShellInput::default(),
    );
    paint_popup(&mut shell, 100, 24);
    shell.ports_activate_choice(1, &mut ClientShellInput::default());
    let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
        panic!("expected action");
    };
    assert!(matches!(actions.as_slice(), [Action::Remove(3, 13)]));
}

#[test]
fn a_stale_menu_never_edits_or_deletes_the_new_revision() {
    let mut shell = shell();
    let mut rule = rule(5, "lab", 5000, false);
    shell.ports.rules.push(rule.clone());
    shell.ports_menu(MenuTarget::Rule(rule.id, rule.revision));
    rule.revision += 1;
    shell.ports.rules[0] = rule;
    shell.ports_activate_menu(
        MenuTarget::Rule(5, 15),
        MenuAction::Remove,
        &mut ClientShellInput::default(),
    );
    assert!(shell.ports.jobs.is_empty());
    assert!(shell
        .ports
        .message
        .as_deref()
        .is_some_and(|message| message.contains("changed")));
    let mut outcome = ClientShellInput::default();
    shell.ports_rule_click(5, 15, false, None, &mut outcome);
    assert!(outcome.actions.is_empty());
    assert!(shell.ports.selected.is_none());
}

#[test]
fn batch_start_collects_each_missing_identity_before_submitting_any_rule() {
    let mut shell = shell();
    shell.ports.direct_target = Some("lab".into());
    shell.ports.direct_identity = Some(PathBuf::from("window-b-key"));
    shell.ports.direct_context_known = true;
    let mut first = rule(1, "lab", 8001, false);
    let mut second = rule(2, "mba", 8002, false);
    first.needs_identity = true;
    second.needs_identity = true;
    shell.ports.rules = vec![first, second];
    shell.ports_activate_menu(
        MenuTarget::All,
        MenuAction::StartAll,
        &mut ClientShellInput::default(),
    );
    assert!(shell.ports.jobs.is_empty());
    shell.ports_submit_form(popup_form(&shell));
    assert!(shell.ports.jobs.is_empty());
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|message| message.contains("identity")));
    shell.ports.identity = TextEditor::from("key-one");
    shell.ports_submit_form(popup_form(&shell));
    assert!(shell.ports.jobs.is_empty());
    shell.ports.identity = TextEditor::from("key-two");
    shell.ports_submit_form(popup_form(&shell));
    assert!(shell.ports.jobs.is_empty());
    paint_popup(&mut shell, 100, 24);
    shell.ports_activate_choice(1, &mut ClientShellInput::default());
    let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
        panic!("expected batch");
    };
    match actions.as_slice() {
        [Action::Start(1, 11, Some(a)), Action::Start(2, 12, Some(b))] => {
            assert_eq!(a, std::path::Path::new("key-one"));
            assert_eq!(b, std::path::Path::new("key-two"));
        }
        _ => panic!("unexpected batch"),
    }
}

#[test]
fn temporary_rule_can_be_kept_and_double_click_opens_the_local_url() {
    let mut shell = shell();
    let mut rule = rule(9, "lab", 9123, true);
    rule.temporary = true;
    shell.ports.rules.push(rule.clone());
    assert!(shell
        .ports
        .menu_items(&MenuTarget::Rule(9, 19))
        .contains(&MenuAction::Keep));
    shell.ports_activate_menu(
        MenuTarget::Rule(9, 19),
        MenuAction::Keep,
        &mut ClientShellInput::default(),
    );
    let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
        panic!("expected keep");
    };
    assert!(matches!(actions.as_slice(), [Action::Keep(9, 19)]));
    let mut outcome = ClientShellInput::default();
    shell.ports_rule_click(9, 19, false, None, &mut outcome);
    assert!(outcome.actions.is_empty());
    shell.ports_rule_click(9, 19, false, None, &mut outcome);
    assert!(
        matches!(&outcome.actions[..], [ClientShellAction::OpenSafeWebUrl(url)] if url == "http://127.0.0.1:9123")
    );
}

#[test]
fn pending_worker_does_not_block_input_or_queue_a_second_job() {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let mut ports = Ports {
        open: true,
        pending: Some(Pending {
            receiver,
            action: true,
            affected: vec![1],
        }),
        ..Ports::default()
    };
    assert!(!ports.request(Job::Apply(vec![Action::Stop(1, 11)])));
    assert!(ports.jobs.is_empty());
    let now = Instant::now();
    assert!(!ports.poll(now));
    sender
        .send(Reply {
            rules: Some(vec![rule(1, "lab", 3000, true)]),
            error: None,
            action: true,
        })
        .expect("reply");
    assert!(ports.poll(now));
    assert_eq!(ports.rules.len(), 1);
    assert!(ports.pending.is_none());
    assert!(ports.jobs.is_empty());
}

#[test]
fn unknown_mutation_blocks_new_changes_until_a_snapshot_is_received() {
    let mut ports = Ports::default();
    ports.accept_reply(Reply {
        rules: None,
        error: Some("unknown".into()),
        action: true,
    });
    assert!(!ports.request(Job::Apply(vec![Action::Stop(1, 11)])));
    assert!(ports.jobs.is_empty());
    assert!(ports.request(Job::Refresh));
    assert!(matches!(ports.jobs.pop(), Some(Job::Refresh)));
    ports.accept_reply(Reply {
        rules: Some(vec![rule(1, "lab", 3000, true)]),
        error: None,
        action: false,
    });
    assert!(ports.request(Job::Apply(vec![Action::Stop(1, 11)])));
}

#[test]
fn long_confirmation_must_be_reviewed_after_each_new_dialog() {
    let mut shell = shell();
    let rule = rule(2, &"long-host-".repeat(12), 8022, true);
    shell.ports.rules.push(rule.clone());
    shell.ports_menu(MenuTarget::Rule(rule.id, rule.revision));
    shell.ports_activate_menu(
        MenuTarget::Rule(rule.id, rule.revision),
        MenuAction::Remove,
        &mut ClientShellInput::default(),
    );
    paint_popup(&mut shell, 24, 12);
    assert!(shell.hits.ports.confirm_review.is_none());
    shell.ports_activate_choice(1, &mut ClientShellInput::default());
    assert!(shell.ports.jobs.is_empty());
    for _ in 0..64 {
        paint_popup(&mut shell, 24, 12);
        if shell.hits.ports.confirm_review.is_some() {
            break;
        }
        shell.ports_activate_choice(2, &mut ClientShellInput::default());
    }
    assert!(shell.hits.ports.confirm_review.is_some());
    shell.ports_activate_choice(1, &mut ClientShellInput::default());
    assert!(matches!(shell.ports.jobs.pop(), Some(Job::Apply(_))));
    shell.ports_menu(MenuTarget::Rule(rule.id, rule.revision));
    shell.ports_activate_menu(
        MenuTarget::Rule(rule.id, rule.revision),
        MenuAction::Remove,
        &mut ClientShellInput::default(),
    );
    shell.ports_activate_choice(1, &mut ClientShellInput::default());
    assert!(
        shell.ports.jobs.is_empty(),
        "old painted approval must not approve a new dialog"
    );
}

#[test]
fn keyboard_can_fold_and_open_a_group_menu() {
    let mut shell = shell();
    shell.ports.rules = vec![rule(1, "lab", 3000, true)];
    let mut outcome = ClientShellInput::default();
    let key = |code| crate::input::TerminalKey::new(code, crossterm::event::KeyModifiers::empty());
    shell.ports_key(&key(KeyCode::Down), &mut outcome);
    assert_eq!(shell.ports.selected_group.as_deref(), Some("lab"));
    shell.ports_key(&key(KeyCode::Left), &mut outcome);
    assert!(shell.ports.collapsed.contains("lab"));
    shell.ports_key(&key(KeyCode::Enter), &mut outcome);
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Menu {
            target: MenuTarget::Group(_),
            ..
        })
    ));
    assert!(shell.ports.jobs.is_empty());
}

#[test]
fn empty_sidebar_clears_background_and_exposes_hoverable_add() {
    let mut shell = shell();
    let palette = crate::app::client_palette_from_config(&Config::default());
    let area = Rect::new(2, 1, 24, 8);
    let mut buffer = Buffer::empty(Rect::new(0, 0, 30, 12));
    buffer[(area.right() - 1, area.y + 3)].set_symbol("│");
    shell.ports.pointer = Some((area.x + 2, area.y + 1));
    let hits = render_sidebar(&mut buffer, area, &shell.ports, &palette);
    assert_eq!(buffer[(area.right() - 1, area.y + 3)].symbol(), " ");
    assert!(rows(&buffer)
        .iter()
        .any(|line| line.contains("+ Forward a Port")));
    let add = hits
        .entries
        .iter()
        .find_map(|(rect, hit)| {
            (matches!(hit, SidebarHit::Add) && rect.y > area.y).then_some(*rect)
        })
        .expect("empty add row");
    assert_eq!(buffer[(add.x, add.y)].bg, palette.surface0);
    shell.hits.ports_sidebar = hits;
    shell.ports_sidebar_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: add.x,
            row: add.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
        &mut ClientShellInput::default(),
    );
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Form(FormMode::Add))
    ));
}

#[test]
fn empty_and_error_actions_remain_legible_at_minimum_width() {
    let mut ports = Ports::default();
    let palette = crate::app::client_palette_from_config(&Config::default());
    let area = Rect::new(0, 0, 12, 6);
    let mut empty = Buffer::empty(area);
    let hits = render_sidebar(&mut empty, area, &ports, &palette);
    let text = rows(&empty).join("\n");
    assert!(text.contains("+ Forward"));
    assert!(text.contains("a Port"));
    assert_eq!(
        hits.entries
            .iter()
            .filter(|(_, hit)| matches!(hit, SidebarHit::Add))
            .count(),
        3
    );
    ports.load_error = Some("Permission denied".into());
    let mut failed = Buffer::empty(area);
    let hits = render_sidebar(&mut failed, area, &ports, &palette);
    let text = rows(&failed).join("\n");
    assert!(text.contains("Load failed"));
    assert!(text.contains("Details"));
    assert_eq!(
        hits.entries
            .iter()
            .filter(|(_, hit)| matches!(hit, SidebarHit::LoadError))
            .count(),
        2
    );
}

#[test]
fn enter_on_empty_sidebar_opens_form_and_enter_on_load_error_opens_details() {
    let mut shell = shell();
    let enter =
        crate::input::TerminalKey::new(KeyCode::Enter, crossterm::event::KeyModifiers::empty());
    shell.ports_key(&enter, &mut ClientShellInput::default());
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Form(FormMode::Add))
    ));
    shell.close_ports_popup();
    shell.ports.load_error = Some("Permission denied".into());
    shell.ports_key(&enter, &mut ClientShellInput::default());
    assert!(matches!(shell.ports.popup, Some(Popup::Details { .. })));
}

#[test]
fn loading_error_is_distinct_from_empty_and_details_are_reachable() {
    let mut shell = shell();
    shell.ports.accept_reply(Reply {
        rules: None,
        error: Some("Could not read Ports state: permission denied.".into()),
        action: false,
    });
    let palette = crate::app::client_palette_from_config(&Config::default());
    let mut buffer = Buffer::empty(Rect::new(0, 0, 30, 8));
    let area = buffer.area;
    shell.hits.ports_sidebar = render_sidebar(&mut buffer, area, &shell.ports, &palette);
    let text = rows(&buffer).join("\n");
    assert!(text.contains("Load failed"));
    assert!(!text.contains("Forward a Port"));
    let hit = shell
        .hits
        .ports_sidebar
        .entries
        .iter()
        .find_map(|(rect, hit)| matches!(hit, SidebarHit::LoadError).then_some(*rect))
        .expect("load error target");
    shell.ports_sidebar_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x,
            row: hit.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
        &mut ClientShellInput::default(),
    );
    assert!(
        matches!(&shell.ports.popup, Some(Popup::Details { text, .. }) if text.contains("permission denied"))
    );
    shell.ports.accept_reply(Reply {
        rules: Some(Vec::new()),
        error: None,
        action: false,
    });
    assert!(shell.ports.load_error.is_none());
}

#[test]
fn centered_form_keeps_sidebar_and_returns_to_the_selected_rule() {
    let mut shell = shell();
    shell.ports.rules = vec![rule(1, "lab", 3000, false), rule(2, "mba", 4000, false)];
    shell.ports.selected = Some(1);
    let palette = crate::app::client_palette_from_config(&Config::default());
    let screen = Rect::new(0, 0, 120, 30);
    let sidebar = Rect::new(1, 2, 25, 24);
    shell.ports_form(FormMode::Add, Some("lab"));
    let mut buffer = Buffer::empty(screen);
    let sidebar_hits = render_sidebar(&mut buffer, sidebar, &shell.ports, &palette);
    let rendered = render(&mut buffer, &shell.ports, &palette, sidebar).expect("form");
    let area = rendered.hits.area;
    assert_eq!(area.width, 72);
    assert_eq!(area.x, (screen.width - area.width) / 2);
    assert_eq!(area.y, (screen.height - area.height) / 2);
    assert!(sidebar_hits
        .entries
        .iter()
        .any(|(_, hit)| matches!(hit, SidebarHit::Rule(1, _))));
    assert!(rows(&buffer).iter().any(|line| line.contains("Ports 2")));
    assert!(rendered.hits.fields[0].y < rendered.hits.fields[1].y);
    assert!(rendered.hits.fields[1].y < rendered.hits.fields[2].y);
    assert_eq!(shell.ports.focus, 1);
    shell.ports_cancel_popup();
    assert_eq!(shell.ports.selected, Some(1));
    assert!(shell.ports.open);

    let original = shell.ports.rules[0].clone();
    shell.ports_form(FormMode::Edit(original), None);
    let mut buffer = Buffer::empty(screen);
    let rendered = render(&mut buffer, &shell.ports, &palette, sidebar).expect("edit");
    let text = rows(&buffer).join("\n");
    assert!(text.contains("Edit Forward"));
    assert!(text.contains("Save"));
    assert!(!rendered.hits.dismiss.is_empty());
}

#[test]
fn host_picker_and_local_follow_preserve_identity_boundaries() {
    let mut shell = shell();
    let saved = SavedSshEndpoint::new("Saved", "saved-host", "default").expect("profile");
    shell.ports.set_profiles(&[saved]);
    shell
        .ports
        .rules
        .push(rule(1, "existing-host", 3000, false));
    shell.ports.direct_target = Some("current-host".into());
    shell.ports.direct_identity = Some(PathBuf::from("current-key"));
    shell.ports.direct_context_known = true;
    shell.ports_form(FormMode::Add, None);
    let hosts = shell.ports.host_candidates();
    assert_eq!(hosts.first().map(String::as_str), Some("current-host"));
    assert!(hosts.iter().any(|host| host == "existing-host"));
    assert!(hosts.iter().any(|host| host == "saved-host"));
    shell.ports.remote = TextEditor::from("8080");
    let spec = shell.ports.form_spec(true).expect("default ports");
    assert_eq!((spec.local, spec.remote), (8080, 8080));
    shell.ports.identity = TextEditor::from("explicit-key");
    shell.ports.choose_host("saved-host");
    assert!(shell.ports.identity.is_empty());
    shell.ports.local = TextEditor::from("9090");
    let spec = shell.ports.form_spec(true).expect("overridden port");
    assert_eq!((spec.local, spec.remote), (9090, 8080));
    assert!(spec.identity.is_none());
}

#[test]
fn failed_submission_retains_draft_and_refresh_never_replays_it() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.remote = TextEditor::from("3000");
    shell.ports.local = TextEditor::from("3001");
    shell.ports_submit_form(popup_form(&shell));
    assert!(matches!(shell.ports.jobs.pop(), Some(Job::Apply(_))));
    shell.ports.accept_reply(Reply {
        rules: None,
        error: Some("Request timed out; its result may be unknown.".into()),
        action: true,
    });
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Form(FormMode::Add))
    ));
    assert_eq!(
        (shell.ports.remote.as_str(), shell.ports.local.as_str()),
        ("3000", "3001")
    );
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|text| text.contains("unknown")));
    shell.ports_submit_form(popup_form(&shell));
    assert!(shell.ports.jobs.is_empty());
    shell.ports.accept_reply(Reply {
        rules: Some(Vec::new()),
        error: None,
        action: false,
    });
    assert!(shell.ports.jobs.is_empty());
    assert_eq!(shell.ports.remote.as_str(), "3000");
}

#[test]
fn in_flight_form_does_not_mutate_the_submitted_draft() {
    let mut shell = shell();
    shell.ports.rules = vec![rule(1, "lab", 3000, false), rule(2, "mba", 4000, false)];
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.remote = TextEditor::from("8080");
    shell.ports.host_picker = true;
    paint_popup(&mut shell, 30, 16);
    let choice = shell.hits.ports.host_choices[1].0;
    shell.ports_submit_form(popup_form(&shell));
    assert!(!shell.ports.insert("9"));
    shell.ports_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: choice.x,
            row: choice.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
        &mut ClientShellInput::default(),
    );
    assert_eq!(shell.ports.target.as_str(), "lab");
    assert_eq!(shell.ports.remote.as_str(), "8080");
}

#[test]
fn refresh_error_does_not_overwrite_form_validation_or_draft() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports_submit_form(popup_form(&shell));
    let validation = shell.ports.form_message.clone();
    shell.ports.accept_reply(Reply {
        rules: None,
        error: Some("Could not read Ports state.".into()),
        action: false,
    });
    assert_eq!(shell.ports.form_message, validation);
    assert_eq!(shell.ports.target.as_str(), "lab");
    assert!(shell.ports.load_error.is_some());
}

#[test]
fn confirmed_edit_failure_restores_the_same_draft_and_stale_revision_is_rejected() {
    let mut shell = shell();
    let original = rule(1, "lab", 3000, true);
    shell.ports.rules.push(original.clone());
    shell.ports_form(FormMode::Edit(original), None);
    shell.ports.local = TextEditor::from("4000");
    shell.ports_submit_form(popup_form(&shell));
    assert!(matches!(shell.ports.popup, Some(Popup::Confirm { .. })));
    paint_popup(&mut shell, 100, 24);
    shell.ports_activate_choice(1, &mut ClientShellInput::default());
    let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
        panic!("expected confirmed edit");
    };
    assert!(matches!(actions.as_slice(), [Action::Edit(1, 11, spec)] if spec.local == 4000));
    shell.ports.accept_reply(Reply {
        rules: Some(vec![rule(1, "lab", 3000, true)]),
        error: Some("Local port is already in use.".into()),
        action: true,
    });
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Form(FormMode::Edit(_)))
    ));
    assert_eq!(shell.ports.local.as_str(), "4000");
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|text| text.contains("in use")));
    shell.ports.rules[0].revision += 1;
    shell.ports_submit_form(popup_form(&shell));
    assert!(shell.ports.jobs.is_empty());
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|text| text.contains("changed")));
}

#[test]
fn cancelling_edit_confirmation_returns_to_the_draft() {
    let mut shell = shell();
    let original = rule(1, "lab", 3000, true);
    shell.ports.rules.push(original.clone());
    shell.ports_form(FormMode::Edit(original), None);
    shell.ports.local = TextEditor::from("4000");
    shell.ports_submit_form(popup_form(&shell));
    let escape =
        crate::input::TerminalKey::new(KeyCode::Esc, crossterm::event::KeyModifiers::empty());
    shell.ports_key(&escape, &mut ClientShellInput::default());
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Form(FormMode::Edit(_)))
    ));
    assert_eq!(shell.ports.local.as_str(), "4000");
    assert!(shell.ports.jobs.is_empty());
}

#[test]
fn choosing_a_host_with_keyboard_and_mouse_uses_visible_choices() {
    let mut shell = shell();
    shell.ports.rules = vec![rule(1, "lab", 3000, false), rule(2, "mba", 4000, false)];
    shell.ports_form(FormMode::Add, None);
    let key = |code| crate::input::TerminalKey::new(code, crossterm::event::KeyModifiers::empty());
    shell.ports.focus = 0;
    shell.ports_key(&key(KeyCode::Down), &mut ClientShellInput::default());
    assert!(shell.ports.host_picker);
    shell.ports_key(&key(KeyCode::Down), &mut ClientShellInput::default());
    shell.ports_key(&key(KeyCode::Enter), &mut ClientShellInput::default());
    assert_eq!(shell.ports.target.as_str(), "mba");
    shell.ports.host_picker = true;
    paint_popup(&mut shell, 30, 16);
    let (choice, host) = shell.hits.ports.host_choices[0].clone();
    shell.ports_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: choice.x,
            row: choice.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
        &mut ClientShellInput::default(),
    );
    assert_eq!(shell.ports.target.as_str(), host);
    assert!(!shell.ports.host_picker);
}

#[test]
fn clicking_a_field_closes_host_choices_and_keeps_field_focus() {
    for index in 0..4 {
        let mut shell = shell();
        shell.ports.rules = vec![rule(1, "lab", 3000, false), rule(2, "mba", 4000, false)];
        shell.ports_form(FormMode::Add, Some("lab"));
        shell.ports.remote = TextEditor::from("3000");
        shell.ports.advanced = true;
        shell.ports.host_picker = true;
        paint_popup(&mut shell, 40, 24);
        let field = shell.hits.ports.fields[index];
        assert!(!field.is_empty());
        shell.ports_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: field.x,
                row: field.y,
                modifiers: crossterm::event::KeyModifiers::empty(),
            },
            &mut ClientShellInput::default(),
        );
        assert!(!shell.ports.host_picker);
        assert_eq!(shell.ports.focus, index);

        let palette = crate::app::client_palette_from_config(&Config::default());
        let area = Rect::new(0, 0, 40, 24);
        let mut buffer = Buffer::empty(area);
        let rendered = render(&mut buffer, &shell.ports, &palette, area).expect("form");
        let cursor = rendered.cursor.expect("focused editor cursor");
        assert!(contains(rendered.hits.fields[index], (cursor.x, cursor.y)));

        let enter =
            crate::input::TerminalKey::new(KeyCode::Enter, crossterm::event::KeyModifiers::empty());
        shell.ports_key(&enter, &mut ClientShellInput::default());
        let Some(Job::Apply(actions)) = shell.ports.jobs.pop() else {
            panic!("Enter should submit the form");
        };
        assert!(matches!(actions.as_slice(), [Action::Add(spec)] if spec.target == "lab"));
    }
}

#[test]
fn form_buttons_close_host_choices_before_acting() {
    let mut shell = shell();
    shell.ports.rules = vec![rule(1, "lab", 3000, false), rule(2, "mba", 4000, false)];
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.host_picker = true;
    paint_popup(&mut shell, 40, 24);
    let advanced = shell.hits.ports.advanced;
    assert!(!advanced.is_empty());
    shell.ports_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: advanced.x,
            row: advanced.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
        &mut ClientShellInput::default(),
    );
    assert!(!shell.ports.host_picker && shell.ports.advanced);
    assert_eq!(shell.ports.focus, 5);
    let enter =
        crate::input::TerminalKey::new(KeyCode::Enter, crossterm::event::KeyModifiers::empty());
    shell.ports_key(&enter, &mut ClientShellInput::default());
    assert!(!shell.ports.advanced && shell.ports.jobs.is_empty());

    shell.ports.host_picker = true;
    shell.ports.remote = TextEditor::from("3000");
    paint_popup(&mut shell, 40, 24);
    let forward = shell.hits.ports.start;
    shell.ports_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: forward.x,
            row: forward.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
        &mut ClientShellInput::default(),
    );
    assert!(!shell.ports.host_picker);
    assert!(matches!(shell.ports.jobs.pop(), Some(Job::Apply(_))));

    let mut cancelled = self::shell();
    cancelled.ports_form(FormMode::Add, Some("lab"));
    cancelled.ports.host_picker = true;
    paint_popup(&mut cancelled, 40, 24);
    let cancel = cancelled.hits.ports.close;
    cancelled.ports_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: cancel.x,
            row: cancel.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
        &mut ClientShellInput::default(),
    );
    assert!(!cancelled.ports.host_picker && cancelled.ports.popup.is_none());
}

#[test]
fn confirmation_displays_request_errors_and_retains_draft_after_failure() {
    let mut shell = shell();
    let original = rule(1, "lab", 3000, true);
    shell.ports.rules.push(original.clone());
    shell.ports_form(FormMode::Edit(original.clone()), None);
    shell.ports.local = TextEditor::from("4000");
    shell.ports_submit_form(popup_form(&shell));
    let (_sender, receiver) = std::sync::mpsc::sync_channel(1);
    shell.ports.pending = Some(Pending {
        receiver,
        action: false,
        affected: Vec::new(),
    });
    paint_popup(&mut shell, 100, 24);
    shell.ports_activate_choice(1, &mut ClientShellInput::default());

    let palette = crate::app::client_palette_from_config(&Config::default());
    let area = Rect::new(0, 0, 100, 24);
    let mut buffer = Buffer::empty(area);
    render(&mut buffer, &shell.ports, &palette, area).expect("confirmation");
    assert!(rows(&buffer).join("\n").contains("Ports is busy"));
    assert!(matches!(shell.ports.popup, Some(Popup::Confirm { .. })));
    assert!(shell.ports.return_form.is_some());
    assert_eq!(shell.ports.local.as_str(), "4000");
    assert!(shell.ports.jobs.is_empty());

    shell.ports.request_error("Ports worker failed to start.");
    let mut worker_error = Buffer::empty(area);
    render(&mut worker_error, &shell.ports, &palette, area).expect("confirmation");
    assert!(rows(&worker_error)
        .join("\n")
        .contains("Ports worker failed to start"));
    shell.ports.pending = None;
    paint_popup(&mut shell, 100, 24);
    shell.ports_activate_choice(1, &mut ClientShellInput::default());
    assert!(matches!(shell.ports.jobs.pop(), Some(Job::Apply(_))));
    shell.ports.accept_reply(Reply {
        rules: Some(vec![original]),
        error: Some("Local port is already in use.".into()),
        action: true,
    });
    assert!(matches!(
        shell.ports.popup,
        Some(Popup::Form(FormMode::Edit(_)))
    ));
    assert_eq!(shell.ports.local.as_str(), "4000");
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|text| text.contains("in use")));
}

#[test]
fn centered_form_stays_inside_small_screens_and_prevents_blind_submission() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.remote = TextEditor::from("3000");
    let palette = crate::app::client_palette_from_config(&Config::default());
    for width in [3, 8, 18, 28, 44] {
        for height in [2, 3, 6, 12, 24] {
            let screen = Rect::new(0, 0, width, height);
            let mut buffer = Buffer::empty(screen);
            let rendered = render(&mut buffer, &shell.ports, &palette, screen).expect("form");
            let area = rendered.hits.area;
            assert!(area.x >= screen.x && area.right() <= screen.right());
            assert!(area.y >= screen.y && area.bottom() <= screen.bottom());
            for field in rendered.hits.fields {
                assert!(
                    field.is_empty()
                        || (field.x >= area.x
                            && field.right() <= area.right()
                            && field.y >= area.y
                            && field.bottom() <= area.bottom())
                );
            }
            if height <= 6 {
                assert!(!rendered.hits.form_ready);
                assert!(rendered.hits.start.is_empty());
            }
        }
    }
    paint_popup(&mut shell, 18, 6);
    let enter =
        crate::input::TerminalKey::new(KeyCode::Enter, crossterm::event::KeyModifiers::empty());
    shell.ports_key(&enter, &mut ClientShellInput::default());
    assert!(shell.ports.jobs.is_empty());
    assert!(shell
        .ports
        .form_message
        .as_deref()
        .is_some_and(|s| s.contains("review") || s.contains("Review")));
    assert_eq!(shell.ports.remote.as_str(), "3000");
}

#[test]
fn header_controls_hover_independently_and_restore_on_leave() {
    use ratatui::style::Color;

    for (background, width) in [
        (Color::Rgb(25, 30, 40), 7),
        (Color::Rgb(25, 30, 40), 24),
        (Color::Rgb(240, 240, 240), 24),
    ] {
        let mut shell = shell();
        let mut palette = crate::app::client_palette_from_config(&Config::default());
        palette.sidebar_bg = background;
        palette.surface0 = background;
        palette.accent = Color::Rgb(60, 120, 200);
        let area = Rect::new(2, 1, width, 8);
        let mut baseline = Buffer::empty(Rect::new(0, 0, 30, 10));
        shell.hits.ports_sidebar = render_sidebar(&mut baseline, area, &shell.ports, &palette);
        let header = |wanted: SidebarHit| {
            shell
                .hits
                .ports_sidebar
                .entries
                .iter()
                .find_map(|(rect, hit)| (*hit == wanted && rect.y == area.y).then_some(*rect))
                .expect("header control")
        };
        let controls = [
            header(SidebarHit::Add),
            header(SidebarHit::Menu),
            header(SidebarHit::Close),
        ];
        for (active, rect) in controls.iter().enumerate() {
            let mut outcome = ClientShellInput::default();
            shell.ports_sidebar_mouse(
                MouseEvent {
                    kind: MouseEventKind::Moved,
                    column: rect.x,
                    row: rect.y,
                    modifiers: crossterm::event::KeyModifiers::empty(),
                },
                &mut outcome,
            );
            assert!(outcome.repaint);
            let mut hovered = Buffer::empty(baseline.area);
            render_sidebar(&mut hovered, area, &shell.ports, &palette);
            for (index, other) in controls.iter().enumerate() {
                for x in other.x..other.right() {
                    assert_eq!(
                        hovered[(x, other.y)].symbol(),
                        baseline[(x, other.y)].symbol()
                    );
                    assert_eq!(
                        hovered[(x, other.y)].bg,
                        if index == active {
                            palette.accent
                        } else {
                            background
                        }
                    );
                }
            }
        }
        let mut outcome = ClientShellInput::default();
        shell.ports_sidebar_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: area.right(),
                row: area.y,
                modifiers: crossterm::event::KeyModifiers::empty(),
            },
            &mut outcome,
        );
        assert!(outcome.repaint);
        let mut restored = Buffer::empty(baseline.area);
        render_sidebar(&mut restored, area, &shell.ports, &palette);
        for rect in controls {
            for x in rect.x..rect.right() {
                assert_eq!(restored[(x, rect.y)], baseline[(x, rect.y)]);
            }
        }

        // The empty-state Add and header Add share an action, but are
        // different targets and must repaint when moving between them.
        let empty_add = shell
            .hits
            .ports_sidebar
            .entries
            .iter()
            .find_map(|(rect, hit)| {
                (matches!(hit, SidebarHit::Add) && rect.y > area.y).then_some(*rect)
            })
            .expect("empty add");
        for rect in [controls[0], empty_add] {
            let mut outcome = ClientShellInput::default();
            shell.ports_sidebar_mouse(
                MouseEvent {
                    kind: MouseEventKind::Moved,
                    column: rect.x,
                    row: rect.y,
                    modifiers: crossterm::event::KeyModifiers::empty(),
                },
                &mut outcome,
            );
            assert!(outcome.repaint);
        }
    }
}

#[test]
fn focus_loss_clears_ports_hover_and_repaints() {
    let mut shell = shell();
    let palette = crate::app::client_palette_from_config(&Config::default());
    let area = Rect::new(0, 0, 24, 8);
    let mut normal = Buffer::empty(area);
    shell.hits.ports_sidebar = render_sidebar(&mut normal, area, &shell.ports, &palette);
    let header = shell
        .hits
        .ports_sidebar
        .entries
        .iter()
        .find_map(|(rect, hit)| matches!(hit, SidebarHit::Menu).then_some(*rect))
        .expect("header menu");
    shell.ports_sidebar_mouse(
        MouseEvent {
            kind: MouseEventKind::Moved,
            column: header.x,
            row: header.y,
            modifiers: crossterm::event::KeyModifiers::empty(),
        },
        &mut ClientShellInput::default(),
    );
    let mut hovered = Buffer::empty(area);
    render_sidebar(&mut hovered, area, &shell.ports, &palette);
    assert_eq!(hovered[(header.x, header.y)].bg, palette.accent);

    let lost = shell.handle_raw_events(vec![crate::raw_input::RawInputEvent::OuterFocusLost]);
    assert!(lost.repaint);
    assert!(shell.ports.pointer.is_none());
    let mut restored = Buffer::empty(area);
    render_sidebar(&mut restored, area, &shell.ports, &palette);
    assert_eq!(restored[(header.x, header.y)], normal[(header.x, header.y)]);
    shell.handle_raw_events(vec![crate::raw_input::RawInputEvent::OuterFocusGained]);
    let mut regained = Buffer::empty(area);
    render_sidebar(&mut regained, area, &shell.ports, &palette);
    assert_eq!(regained[(header.x, header.y)], normal[(header.x, header.y)]);
}

#[test]
fn forwarding_form_orders_fields_and_previews_the_effective_route() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, None);
    assert_eq!(shell.ports.focus, 0);
    shell.ports_form(FormMode::Add, Some("lab-aio"));
    assert_eq!(shell.ports.focus, 1);
    let palette = crate::app::client_palette_from_config(&Config::default());
    let screen = Rect::new(0, 0, 100, 30);
    let mut buffer = Buffer::empty(screen);
    let hits = render(&mut buffer, &shell.ports, &palette, screen)
        .expect("form")
        .hits;
    assert!(hits.fields[0].y < hits.fields[1].y && hits.fields[1].y < hits.fields[2].y);
    let lines = rows(&buffer);
    assert!(lines[usize::from(hits.fields[0].y)].contains("SSH host"));
    assert!(lines[usize::from(hits.fields[1].y)].contains("Remote port"));
    assert!(lines[usize::from(hits.fields[2].y)].contains("Local port"));
    let text = lines.join("\n");
    assert!(text.contains("Same as remote"));
    assert!(!text.contains("This computer") && !text.contains("Remote server"));
    assert!(!text.contains('→'));
    assert!(!text.contains("<port>") && !text.contains("<host>"));

    assert!(shell.ports.insert("3000"));
    let mut buffer = Buffer::empty(screen);
    render(&mut buffer, &shell.ports, &palette, screen).expect("followed preview");
    let text = rows(&buffer).join("\n");
    assert!(text.contains("127.0.0.1:3000") && text.contains("lab-aio:3000") && text.contains('→'));
    let key = |code| crate::input::TerminalKey::new(code, crossterm::event::KeyModifiers::empty());
    shell.ports_key(&key(KeyCode::Tab), &mut ClientShellInput::default());
    assert_eq!(shell.ports.focus, 2);
    assert!(shell.ports.insert("8080"));
    let mut buffer = Buffer::empty(screen);
    render(&mut buffer, &shell.ports, &palette, screen).expect("overridden preview");
    let text = rows(&buffer).join("\n");
    assert!(text.contains("127.0.0.1:8080") && text.contains("lab-aio:3000"));
    for _ in 0..4 {
        shell.ports_key(&key(KeyCode::Backspace), &mut ClientShellInput::default());
    }
    let mut buffer = Buffer::empty(screen);
    render(&mut buffer, &shell.ports, &palette, screen).expect("restored preview");
    assert!(rows(&buffer).join("\n").contains("127.0.0.1:3000"));
    shell.ports_key(&key(KeyCode::BackTab), &mut ClientShellInput::default());
    assert_eq!(shell.ports.focus, 1);
    shell.ports_key(&key(KeyCode::BackTab), &mut ClientShellInput::default());
    assert_eq!(shell.ports.focus, 0);
    for _ in 0..3 {
        shell.ports_key(&key(KeyCode::Tab), &mut ClientShellInput::default());
    }
    assert_eq!(shell.ports.focus, 5);
    shell.ports_key(&key(KeyCode::Enter), &mut ClientShellInput::default());
    shell.ports_key(&key(KeyCode::Tab), &mut ClientShellInput::default());
    assert!(shell.ports.advanced);
    assert_eq!(shell.ports.focus, 3);
}

#[test]
fn form_height_tracks_content_and_advanced_without_empty_footer_space() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab"));
    let palette = crate::app::client_palette_from_config(&Config::default());
    let screen = Rect::new(0, 0, 100, 30);
    let mut buffer = Buffer::empty(screen);
    let empty = render(&mut buffer, &shell.ports, &palette, screen).expect("empty form");
    assert_eq!(empty.hits.area.height, 14);
    assert_eq!(empty.hits.start.y - empty.hits.advanced.y, 2);
    shell.ports.remote = TextEditor::from("3000");
    let mut buffer = Buffer::empty(screen);
    let filled = render(&mut buffer, &shell.ports, &palette, screen).expect("filled form");
    assert_eq!(filled.hits.area.height, empty.hits.area.height + 3);
    shell.ports.advanced = true;
    let mut buffer = Buffer::empty(screen);
    let expanded = render(&mut buffer, &shell.ports, &palette, screen).expect("expanded form");
    assert_eq!(expanded.hits.area.height, filled.hits.area.height + 2);

    let compact = Rect::new(0, 0, 40, 20);
    let mut buffer = Buffer::empty(compact);
    let area = render(&mut buffer, &shell.ports, &palette, compact)
        .expect("compact form")
        .hits
        .area;
    assert!(area.right() <= compact.right() && area.bottom() <= compact.bottom());
    assert!(area.x.abs_diff(compact.right() - area.right()) <= 1);
    assert!(area.y.abs_diff(compact.bottom() - area.bottom()) <= 1);
}

#[test]
fn forwarding_preview_wraps_and_compact_mode_keeps_route_reviewable() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab-aio"));
    shell.ports.remote = TextEditor::from("3000");
    shell.ports.local = TextEditor::from("8080");
    let palette = crate::app::client_palette_from_config(&Config::default());
    for width in [28, 40, 100] {
        let screen = Rect::new(0, 0, width, 28);
        let mut buffer = Buffer::empty(screen);
        let rendered = render(&mut buffer, &shell.ports, &palette, screen).expect("form");
        assert!(rendered.hits.form_ready);
        let text = rows(&buffer).join("\n");
        assert!(text.contains("This computer") && text.contains("Remote server"));
        assert!(text.contains("127.0.0.1:8080") && text.contains("lab-aio:3000"));
        assert!(text.contains('→'));
    }
    let screen = Rect::new(0, 0, 28, 8);
    let mut buffer = Buffer::empty(screen);
    let rendered = render(&mut buffer, &shell.ports, &palette, screen).expect("short form");
    assert!(!rendered.hits.form_ready && rendered.hits.start.is_empty());
}

#[test]
fn ssh_uri_preview_separates_connection_and_service_ports() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("ssh://user@[::1]:2222"));
    shell.ports.remote = TextEditor::from("3000");
    shell.ports.local = TextEditor::from("8080");
    let palette = crate::app::client_palette_from_config(&Config::default());
    for width in [40, 100] {
        let screen = Rect::new(0, 0, width, 30);
        let mut buffer = Buffer::empty(screen);
        let rendered = render(&mut buffer, &shell.ports, &palette, screen).expect("URI form");
        let lines = rows(&buffer);
        let first = usize::from(rendered.hits.fields[2].y + 1);
        let end = usize::from(rendered.hits.advanced.y);
        let preview = lines[first..end]
            .iter()
            .map(|line| line.trim())
            .collect::<String>();
        assert!(preview.contains("127.0.0.1:8080"));
        assert!(preview.contains("ssh://user@[::1]:2222"));
        assert!(preview.contains("service port 3000"));
        assert!(lines[first..end]
            .iter()
            .any(|line| line.contains("service port 3000")));
        assert!(!preview.contains("[ssh://"));
    }
}

#[test]
fn validation_is_shown_next_to_the_field_and_preserves_the_draft() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.remote = TextEditor::from("70000");
    shell.ports.local = TextEditor::from("8080");
    assert!(shell.ports.form_spec(true).is_none());
    assert_eq!(shell.ports.focus, 1);
    let palette = crate::app::client_palette_from_config(&Config::default());
    let screen = Rect::new(0, 0, 100, 30);
    let mut buffer = Buffer::empty(screen);
    let rendered = render(&mut buffer, &shell.ports, &palette, screen).expect("form");
    let field = rendered.hits.fields[1];
    let error_y = field.y + 1;
    assert!(rows(&buffer)[usize::from(error_y)].contains("Remote port must"));
    assert_ne!(
        buffer[(rendered.hits.field_rows[1].x, field.y)].bg,
        palette.accent
    );
    assert_eq!(
        buffer[(rendered.hits.fields[1].x, field.y)].bg,
        palette.accent
    );
    assert_eq!(shell.ports.remote.as_str(), "70000");
    assert_eq!(shell.ports.local.as_str(), "8080");
}

#[test]
fn route_captions_use_distinct_theme_colors() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.remote = TextEditor::from("3000");
    let palette = crate::app::client_palette_from_config(&Config::default());
    let screen = Rect::new(0, 0, 100, 30);
    let mut buffer = Buffer::empty(screen);
    render(&mut buffer, &shell.ports, &palette, screen).expect("form");
    let lines = rows(&buffer);
    let y = lines
        .iter()
        .position(|line| line.contains("This computer") && line.contains("Remote server"))
        .expect("route captions") as u16;
    let local = (screen.x..screen.right())
        .find(|x| buffer[(*x, y)].symbol() == "T")
        .expect("local caption");
    let remote = (local + 1..screen.right())
        .find(|x| buffer[(*x, y)].symbol() == "R")
        .expect("remote caption");
    assert_eq!(buffer[(local, y)].fg, palette.teal);
    assert_eq!(buffer[(remote, y)].fg, palette.blue);
}

#[test]
fn an_old_form_hit_cannot_submit_a_replacement_draft() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.remote = TextEditor::from("3000");
    paint_popup(&mut shell, 100, 30);
    assert!(shell.hits.ports.form_ready);
    shell.ports.begin_form(FormMode::Add, Some("other"));
    shell.ports.remote = TextEditor::from("4000");
    let enter =
        crate::input::TerminalKey::new(KeyCode::Enter, crossterm::event::KeyModifiers::empty());
    shell.ports_key(&enter, &mut ClientShellInput::default());
    assert!(shell.ports.jobs.is_empty());
    assert_eq!(shell.ports.target.as_str(), "other");
    assert_eq!(shell.ports.remote.as_str(), "4000");
}

#[test]
fn current_draft_and_geometry_are_rechecked_for_keyboard_and_mouse() {
    let key = |code| crate::input::TerminalKey::new(code, crossterm::event::KeyModifiers::empty());
    let mut narrow = shell();
    narrow.ports_form(FormMode::Add, None);
    paint_popup(&mut narrow, 28, 13);
    assert!(narrow.hits.ports.form_ready);
    let host = "long-hostname-for-staging-with-many-subdomains.example.local";
    assert!(narrow.ports.insert(host));
    narrow.ports_key(&key(KeyCode::Tab), &mut ClientShellInput::default());
    assert!(narrow.ports.insert("3000"));
    narrow.ports_key(&key(KeyCode::Enter), &mut ClientShellInput::default());
    assert!(narrow.ports.jobs.is_empty());
    assert_eq!(narrow.ports.target.as_str(), host);
    assert!(narrow
        .ports
        .form_message
        .as_deref()
        .is_some_and(|s| s.contains("review")));

    // A normal typed value can still be submitted by Enter without waiting for
    // another frame, when its complete route fits the current geometry.
    let mut keyboard = shell();
    keyboard.ports_form(FormMode::Add, Some("lab"));
    paint_popup(&mut keyboard, 100, 30);
    assert!(keyboard.ports.insert("3000"));
    keyboard.ports_key(&key(KeyCode::Enter), &mut ClientShellInput::default());
    assert!(matches!(keyboard.ports.jobs.pop(), Some(Job::Apply(_))));

    // A mouse press belongs to the draft for which its button was painted.
    let mut mouse = shell();
    mouse.ports_form(FormMode::Add, Some("lab"));
    mouse.ports.remote = TextEditor::from("3000");
    paint_popup(&mut mouse, 100, 30);
    let old_button = mouse.hits.ports.start;
    assert!(mouse.ports.insert("1"));
    let click = |rect: Rect| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::empty(),
    };
    mouse.ports_mouse(click(old_button), &mut ClientShellInput::default());
    assert!(mouse.ports.jobs.is_empty());
    paint_popup(&mut mouse, 100, 30);
    let new_button = mouse.hits.ports.start;
    mouse.ports_mouse(click(new_button), &mut ClientShellInput::default());
    assert!(matches!(mouse.ports.jobs.pop(), Some(Job::Apply(_))));
}

#[test]
fn short_forms_show_field_errors_next_to_the_focused_input() {
    let key =
        crate::input::TerminalKey::new(KeyCode::Enter, crossterm::event::KeyModifiers::empty());
    let palette = crate::app::client_palette_from_config(&Config::default());
    let screen = Rect::new(0, 0, 40, 8);
    for batch in [false, true] {
        let mut shell = shell();
        let mut rule = rule(1, "lab", 3000, false);
        rule.needs_identity = true;
        shell.ports.rules.push(rule.clone());
        let mode = if batch {
            FormMode::BatchIdentity(rule)
        } else {
            FormMode::Start(rule, false)
        };
        shell.ports_form(mode, None);
        paint_popup(&mut shell, 40, 8);
        shell.ports_key(&key, &mut ClientShellInput::default());
        let mut buffer = Buffer::empty(screen);
        let hits = render(&mut buffer, &shell.ports, &palette, screen)
            .expect("identity error")
            .hits;
        assert!(!hits.fields[3].is_empty());
        assert!(rows(&buffer)[usize::from(hits.fields[3].y + 1)].contains("required identity"));
        assert!(shell.ports.jobs.is_empty());
    }

    let mut shell = shell();
    shell.ports_form(FormMode::Add, Some("lab"));
    shell.ports.remote = TextEditor::from("70000");
    paint_popup(&mut shell, 40, 8);
    shell.ports_key(&key, &mut ClientShellInput::default());
    let mut buffer = Buffer::empty(screen);
    let hits = render(&mut buffer, &shell.ports, &palette, screen)
        .expect("port error")
        .hits;
    assert!(!hits.fields[1].is_empty());
    assert!(rows(&buffer)[usize::from(hits.fields[1].y + 1)].contains("Remote port must"));
    assert_eq!(shell.ports.remote.as_str(), "70000");
    assert!(shell.ports.jobs.is_empty());
}

#[test]
fn forwarding_preview_redacts_mistyped_credentials() {
    let mut shell = shell();
    shell.ports_form(FormMode::Add, None);
    shell.ports.remote = TextEditor::from("3000");
    let palette = crate::app::client_palette_from_config(&Config::default());
    for target in [
        "ssh://user:SeCrEt@host:2222",
        "ssh://user:SeCrEt@[::1]:2222",
        "ssh://user%3ASeCrEt@host:2222",
        "ssh://user:SeCrEt",
        "ssh://user@host:SeCrEt",
        "ssh://user@host?password=SeCrEt",
        "ssh://host/SeCrEt",
        "user:SeCrEt@host",
    ] {
        shell.ports.target = TextEditor::from(target);
        let screen = Rect::new(0, 0, 100, 30);
        let mut buffer = Buffer::empty(screen);
        let rendered = render(&mut buffer, &shell.ports, &palette, screen).expect("form");
        let lines = rows(&buffer);
        let first = usize::from(rendered.hits.fields[2].y + 1);
        let end = usize::from(rendered.hits.advanced.y);
        let preview = lines[first..end].join("");
        assert!(preview.contains("Check SSH host."));
        assert!(!preview.contains("This computer") && !preview.contains("Remote server"));
        assert!(!preview.contains('→'));
        assert!(!preview.contains("SeCrEt"));
        assert!(rendered.hits.form_ready);
        assert!(shell.ports.form_spec(true).is_none());
        assert_eq!(shell.ports.form_error_field, Some(0));
        shell.ports.form_message = None;
        shell.ports.form_error_field = None;
    }
}

#[test]
fn ports_context_menu_anchors_to_right_click_and_targets_that_rule() {
    let mut shell = shell();
    shell.ports.rules = vec![rule(1, "lab", 3001, true), rule(2, "lab", 3002, true)];
    shell.ports.selected = Some(1);
    let palette = crate::app::client_palette_from_config(&Config::default());
    let mut buffer = Buffer::empty(Rect::new(0, 0, 90, 30));
    shell.hits.ports_sidebar =
        render_sidebar(&mut buffer, Rect::new(3, 2, 28, 12), &shell.ports, &palette);
    let row = shell
        .hits
        .ports_sidebar
        .entries
        .iter()
        .find_map(|(rect, hit)| matches!(hit, SidebarHit::Rule(2, 12)).then_some(*rect))
        .expect("second rule");
    let point = (row.x + 2, row.y);
    let mut outcome = ClientShellInput::default();
    shell.ports_sidebar_mouse(
        menu_mouse(MouseEventKind::Down(MouseButton::Right), point),
        &mut outcome,
    );
    assert!(matches!(
        &shell.ports.popup,
        Some(Popup::Menu { target: MenuTarget::Rule(2, 12), anchor, .. }) if *anchor == point
    ));
    assert!(shell.ports_mouse_release(menu_mouse(MouseEventKind::Up(MouseButton::Right), point)));
    assert!(outcome.actions.is_empty());
    assert!(shell.ports.jobs.is_empty());

    let screen = buffer.area;
    shell.hits.ports = render(&mut buffer, &shell.ports, &palette, screen)
        .expect("menu")
        .hits;
    assert_eq!((shell.hits.ports.area.x, shell.hits.ports.area.y), point);
    let copy = match &shell.ports.popup {
        Some(Popup::Menu { items, .. }) => items
            .iter()
            .position(|item| *item == MenuAction::CopyAddress)
            .expect("copy"),
        _ => panic!("expected menu"),
    };
    let first = shell.hits.ports.choices[0].0;
    let copy_row = shell
        .hits
        .ports
        .choices
        .iter()
        .find_map(|(rect, index)| (*index == copy).then_some(*rect))
        .expect("copy row");
    assert_eq!(copy_row.y, first.y + 2, "groups are separated");
    let copy_point = (copy_row.x, copy_row.y);
    shell.ports_mouse(menu_mouse(MouseEventKind::Moved, copy_point), &mut outcome);
    assert!(matches!(&shell.ports.popup, Some(Popup::Menu { selected, .. }) if *selected == copy));
    let mut hovered = Buffer::empty(screen);
    shell.hits.ports = render(&mut hovered, &shell.ports, &palette, screen)
        .expect("hovered menu")
        .hits;
    assert_eq!(hovered[(copy_point.0, copy_point.1)].bg, palette.accent);
    shell.ports_mouse(
        menu_mouse(MouseEventKind::Down(MouseButton::Left), copy_point),
        &mut outcome,
    );
    assert!(
        matches!(&outcome.actions[..], [ClientShellAction::ClipboardWrite(text)] if text.as_slice() == b"127.0.0.1:3002")
    );
    assert!(shell.ports.popup.is_none());
}

#[test]
fn ports_context_menu_scrolls_clamps_and_consumes_outside_release() {
    let mut shell = shell();
    shell.ports.rules.push(rule(1, "lab", 3000, true));
    shell.ports_menu_at(MenuTarget::Rule(1, 11), (39, 7));
    paint_popup(&mut shell, 40, 8);
    let area = shell.hits.ports.area;
    assert_eq!(area.right(), 40);
    assert_eq!(area.bottom(), 8);
    let key = |code| crate::input::TerminalKey::new(code, crossterm::event::KeyModifiers::empty());
    let mut outcome = ClientShellInput::default();
    shell.ports_key(&key(KeyCode::End), &mut outcome);
    let last = match &shell.ports.popup {
        Some(Popup::Menu {
            selected, items, ..
        }) => {
            assert_eq!(*selected, items.len() - 1);
            *selected
        }
        _ => panic!("expected menu"),
    };
    paint_popup(&mut shell, 40, 8);
    assert!(shell
        .hits
        .ports
        .choices
        .iter()
        .any(|(_, index)| *index == last));
    shell.ports_key(&key(KeyCode::Home), &mut outcome);
    assert!(matches!(
        &shell.ports.popup,
        Some(Popup::Menu { selected: 0, .. })
    ));
    paint_popup(&mut shell, 40, 8);
    let inside = (area.x + 1, area.y + 1);
    shell.ports_mouse(menu_mouse(MouseEventKind::ScrollDown, inside), &mut outcome);
    assert!(matches!(
        &shell.ports.popup,
        Some(Popup::Menu {
            selected: 2,
            first: 3,
            ..
        })
    ));
    paint_popup(&mut shell, 40, 8);
    assert!(shell
        .hits
        .ports
        .choices
        .iter()
        .any(|(_, index)| *index == 2));
    let outside = (0, 0);
    assert!(!contains(shell.hits.ports.area, outside));
    shell.ports_mouse(
        menu_mouse(MouseEventKind::Down(MouseButton::Right), outside),
        &mut outcome,
    );
    assert!(shell.ports.popup.is_none());
    assert!(shell.ports_mouse_release(menu_mouse(MouseEventKind::Up(MouseButton::Right), outside)));
    assert!(outcome.actions.is_empty());
}

#[test]
fn ports_context_menu_keeps_the_painted_action_and_rejects_changed_targets() {
    let mut shell = shell();
    shell.ports.rules.push(rule(1, "lab", 3000, false));
    shell.ports_menu_at(MenuTarget::Rule(1, 11), (0, 0));
    paint_popup(&mut shell, 80, 24);
    let start = match &shell.ports.popup {
        Some(Popup::Menu { items, .. }) => items
            .iter()
            .position(|item| *item == MenuAction::Start)
            .expect("start"),
        _ => panic!("expected menu"),
    };
    let start_row = shell
        .hits
        .ports
        .choices
        .iter()
        .find_map(|(rect, index)| (*index == start).then_some(*rect))
        .expect("start row");
    shell.ports.rules[0].listening = true;
    let mut outcome = ClientShellInput::default();
    shell.ports_mouse(
        menu_mouse(
            MouseEventKind::Down(MouseButton::Left),
            (start_row.x, start_row.y),
        ),
        &mut outcome,
    );
    assert!(shell.ports.popup.is_none());
    assert!(shell.ports.jobs.is_empty());
    assert!(outcome.actions.is_empty());
    assert!(shell
        .ports
        .message
        .as_deref()
        .is_some_and(|message| message.contains("changed")));

    shell.ports.rules[0].listening = false;
    shell.ports_menu_at(MenuTarget::Rule(1, 11), (0, 0));
    paint_popup(&mut shell, 80, 24);
    let copy = match &shell.ports.popup {
        Some(Popup::Menu { items, .. }) => items
            .iter()
            .position(|item| *item == MenuAction::CopyAddress)
            .expect("copy"),
        _ => panic!("expected menu"),
    };
    let copy_row = shell
        .hits
        .ports
        .choices
        .iter()
        .find_map(|(rect, index)| (*index == copy).then_some(*rect))
        .expect("copy row");
    shell.ports.rules[0].error = Some("new error".into());
    shell.ports_mouse(
        menu_mouse(
            MouseEventKind::Down(MouseButton::Left),
            (copy_row.x, copy_row.y),
        ),
        &mut outcome,
    );
    assert!(
        matches!(&outcome.actions[..], [ClientShellAction::ClipboardWrite(text)] if text.as_slice() == b"127.0.0.1:3000")
    );

    shell.ports_menu_at(MenuTarget::Group("lab".into()), (0, 0));
    paint_popup(&mut shell, 80, 24);
    let start_all = match &shell.ports.popup {
        Some(Popup::Menu { items, .. }) => items
            .iter()
            .position(|item| *item == MenuAction::StartAll)
            .expect("start all"),
        _ => panic!("expected menu"),
    };
    let start_row = shell
        .hits
        .ports
        .choices
        .iter()
        .find_map(|(rect, index)| (*index == start_all).then_some(*rect))
        .expect("batch row");
    shell.ports.rules.push(rule(2, "lab", 3001, false));
    shell.ports_mouse(
        menu_mouse(
            MouseEventKind::Down(MouseButton::Left),
            (start_row.x, start_row.y),
        ),
        &mut ClientShellInput::default(),
    );
    assert!(shell.ports.popup.is_none());
    assert!(shell.ports.jobs.is_empty());
    assert!(shell
        .ports
        .message
        .as_deref()
        .is_some_and(|message| message.contains("changed")));
}
