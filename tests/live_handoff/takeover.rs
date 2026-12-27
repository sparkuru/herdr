use super::*;

fn call(home: &Home, name: &str, method: &str, params: Value) -> Value {
    request(
        &home.socket(name),
        json!({"id":"takeover-test", "method":method, "params":params}),
    )
}

fn terminal(home: &Home, session: &str, pane: &str) -> String {
    call(home, session, "pane.get", json!({"pane_id":pane}))["result"]["pane"]["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn takeover(home: &Home, from: &str, to: &str, terminal: &str, pane: &str) -> Output {
    let workspace = pane.split_once(':').unwrap().0;
    home.run(&[
        "--session",
        to,
        "agent",
        "takeover",
        terminal,
        "--from",
        from,
        "--workspace",
        workspace,
    ])
}

fn mounted(output: Output, terminal: &str) -> String {
    assert!(output.status.success(), "{output:?}");
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    let pane = &response["result"]["pane"];
    assert_eq!(pane["terminal_id"], terminal);
    assert_eq!(pane["focused"], true);
    pane["pane_id"].as_str().unwrap().to_owned()
}

fn restart(home: &mut Home, name: &str) {
    let child = home
        .command()
        .args(["--session", name, "server"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    home.servers.push(child);
    wait_for_api(&home.socket(name), TIMEOUT);
    assert_ok(call(home, name, "workspace.list", json!({})));
}

#[test]
fn handoff_takeover_pool_source_stop_restart_and_target_handoff() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("default", true);
    let (dest, _) = home.start("work", true);
    let tid = terminal(&home, "default", &old);
    home.send(
        "default",
        &old,
        r#"echo "$HERDR_SOCKET_PATH" > original.socket"#,
    );
    let path = wait_for_file_contains(&home.root.join("original.socket"), "/", TIMEOUT);
    assert_ok(call(
        &home,
        "default",
        "agent.background.v1",
        json!({"pane_id":old}),
    ));
    let pane = mounted(takeover(&home, "default", "work", &tid, &dest), &tid);
    assert!(
        call(&home, "default", "agent.pool.v1", json!({}))["result"]["terminals"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let stop = home.run(&["server", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
    assert_ok(request(
        Path::new(path.trim()),
        json!({
            "id":"hook", "method":"pane.report_agent", "params":{
                "pane_id":old, "source":"fixture","agent":"fixture","state":"working","seq":1
            }
        }),
    ));
    assert_eq!(
        call(&home, "work", "pane.get", json!({"pane_id":pane}))["result"]["pane"]["agent_status"],
        "working"
    );
    restart(&mut home, "default");
    let rows = discovered(&home);
    assert_eq!(rows.iter().filter(|r| r["terminal_id"] == tid).count(), 1);
    assert!(!rows
        .iter()
        .any(|r| r["session"] == "default" && r["child_pid"] == pid));
    let handoff = home.run(&["--session", "work", "server", "handoff"]);
    assert!(handoff.status.success(), "{handoff:?}");
    // A same-boot single-session handoff resumes on launch of that session.
    let _client = home.launch_for(Some("work"));
    home.verify("work", &(pane, pid));
    let stop = home.run(&["--session", "work", "server", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(20),
        || !Path::new(&format!("/proc/{pid}")).exists()
    ));
}

#[test]
fn handoff_takeover_bound_concurrent_claims_and_reverse() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("a", true);
    let (b, _) = home.start("b", true);
    let (default, _) = home.start("default", true);
    let tid = terminal(&home, "a", &old);
    assert!(!takeover(&home, "a", "b", &tid, "missing:p1")
        .status
        .success());
    assert!(!takeover(&home, "a", "a", &tid, &old).status.success());
    assert_eq!(terminal(&home, "a", &old), tid);
    let (one, two) = thread::scope(|scope| {
        let first = scope.spawn(|| takeover(&home, "a", "b", &tid, &b));
        let second = scope.spawn(|| takeover(&home, "a", "default", &tid, &default));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_ne!(
        one.status.success(),
        two.status.success(),
        "{one:?} {two:?}"
    );
    let (winner, next, target, result) = if one.status.success() {
        ("b", "default", &default, one)
    } else {
        ("default", "b", &b, two)
    };
    let pane = mounted(result, &tid);
    assert!(call(
        &home,
        "a",
        "pane.send_input",
        json!({"pane_id":old,"text":"false"})
    )["error"]
        .is_object());
    home.verify(winner, &(pane, pid));
    let moved = mounted(takeover(&home, winner, next, &tid, target), &tid);
    home.verify(next, &(moved, pid));
    let rows = discovered(&home);
    assert_eq!(rows.iter().filter(|r| r["terminal_id"] == tid).count(), 1);
    assert!(rows
        .iter()
        .any(|r| r["session"] == next && r["child_pid"] == pid));
    let created = call(
        &home,
        "a",
        "workspace.create",
        json!({"cwd":home.root,"focus":true}),
    );
    let back = created["result"]["root_pane"]["pane_id"].as_str().unwrap();
    let returned = mounted(takeover(&home, next, "a", &tid, back), &tid);
    home.verify("a", &(returned, pid));
}

#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_crash_between_promotion_and_claim_recovers_once() {
    for (source, target, crashed, exit) in [
        ("source-crash", "work", 0, 86),
        ("work", "target-crash", 1, 87),
    ] {
        let _guard = test_lock();
        let mut home = Home::new();
        let (old, pid) = home.start(source, true);
        let (dest, _) = home.start(target, true);
        let tid = terminal(&home, source, &old);
        let output = takeover(&home, source, target, &tid, &dest);
        assert_eq!(output.status.success(), crashed == 0, "{output:?}");
        assert!(support::wait_until(
            TIMEOUT,
            Duration::from_millis(20),
            || home.servers[crashed].try_wait().unwrap().is_some()
        ));
        assert_eq!(home.servers[crashed].wait().unwrap().code(), Some(exit));
        restart(&mut home, if crashed == 0 { source } else { target });
        let rows = discovered(&home);
        let owners: Vec<_> = rows.iter().filter(|r| r["terminal_id"] == tid).collect();
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0]["session"], target);
        let pane = owners[0]["pane_id"].as_str().unwrap().to_owned();
        home.verify(target, &(pane, pid));
        assert!(!home.root.join("state/handoff-v1/takeover-v1").exists());
    }
}

#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_crash_before_transfer_leaves_original_binding_recoverable() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("before-transfer", true);
    let (dest, _) = home.start("default", true);
    let tid = terminal(&home, "before-transfer", &old);
    let output = takeover(&home, "before-transfer", "default", &tid, &dest);
    assert!(!output.status.success(), "{output:?}");
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(20),
        || home.servers[0].try_wait().unwrap().is_some()
    ));
    assert_eq!(home.servers[0].wait().unwrap().code(), Some(85));
    restart(&mut home, "before-transfer");
    assert_eq!(terminal(&home, "before-transfer", &old), tid);
    home.verify("before-transfer", &(old, pid));
    assert_eq!(
        discovered(&home)
            .iter()
            .filter(|r| r["terminal_id"] == tid)
            .count(),
        1
    );
}

#[test]
fn handoff_takeover_unresolved_pair_does_not_block_independent_sessions() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (a, _) = home.start("a", true);
    let journal = home.root.join("state/handoff-v1/takeover-v1");
    // The participant header is readable even if an old payload cannot be decoded.
    let record = json!({"request":{"source":"broken","target":"other"}}).to_string();
    fs::write(&journal, &record).unwrap();
    fs::set_permissions(&journal, fs::Permissions::from_mode(0o600)).unwrap();
    let (b, _) = home.start("b", true);
    let tid = terminal(&home, "a", &a);
    mounted(takeover(&home, "a", "b", &tid, &b), &tid);
    let stopped = home.run(&["--session", "a", "server", "stop"]);
    assert!(stopped.status.success(), "{stopped:?}");
    assert_eq!(fs::read_to_string(&journal).unwrap(), record);
    fs::remove_file(journal).unwrap();
}

// Leave a real prepared record by interrupting both event loops. Stop every
// supervisor before simulating an earlier boot, as in the deferred reboot tests.
#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_reboot_reconciles_each_durable_stage_once() {
    reboot_stages(false);
}

#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_group_reboot_reconciles_both_panes_at_every_stage() {
    reboot_stages(true);
}

#[cfg(debug_assertions)]
fn reboot_stages(group: bool) {
    let _guard = test_lock();
    let mut home = Home::new();
    let source = "before-transfer";
    let target = "work";
    let (old, _) = home.start(source, true);
    let tid = terminal(&home, source, &old);
    let child = home
        .command()
        .args(["--session", target, "server"])
        .env("HERDR_TEST_HANDOFF_IMPORT_FAIL", "takeover_after_ready")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    home.servers.push(child);
    wait_for_api(&home.socket(target), TIMEOUT);
    let created = call(
        &home,
        target,
        "workspace.create",
        json!({"cwd":home.root,"focus":true}),
    );
    let pane = created["result"]["root_pane"]["pane_id"].as_str().unwrap();
    let mut members = vec![tid.clone()];
    if group {
        let split = split_group(&home, source, &old);
        members.push(split["terminal_id"].as_str().unwrap().to_owned());
        let interrupted = try_request(
            &home.socket(target),
            json!({"id":"reboot","method":"group.takeover.v1","params":{
                "from":source,"expected_source_server":source_server(&home,source), "tab_id":split["tab_id"]
            }}),
        );
        assert!(interrupted.is_err());
    } else {
        assert!(!takeover(&home, source, target, &tid, pane).status.success());
    }
    for (server, code) in home.servers.iter_mut().zip([85, 88]) {
        assert!(support::wait_until(
            TIMEOUT,
            Duration::from_millis(20),
            || { server.try_wait().unwrap().is_some() }
        ));
        assert_eq!(server.wait().unwrap().code(), Some(code));
    }
    let dir = home.root.join("state/handoff-v1");
    let journal = dir.join("takeover-v1");
    let boot = "00112233-4455-6677-8899-aabbccddeeff";
    let mut record: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    assert_eq!(record["progress"]["confirmed"], false);
    record["request"]["boot"] = json!(boot);
    for side in ["source", "target"] {
        record[side]["recovery"]["boot"] = json!(boot);
    }
    let mut markers = Vec::new();
    for item in fs::read_dir(&dir).unwrap() {
        let file = item.unwrap().path();
        if file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("active-")
        {
            let mut active: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            active["boot"] = json!(boot);
            markers.push((file, active.to_string()));
        }
    }
    assert_eq!(markers.len(), 2);
    let layout = |name: &str| home.root.join(format!("data/sessions/{name}/session.json"));
    let a = layout(source);
    let b = layout(target);
    let before_a = fs::read(&a).unwrap();
    let before_b = fs::read(&b).unwrap();
    fs::remove_file(&journal).unwrap();
    let stopped = home.run(&["server", "stop", "--all"]);
    assert!(stopped.status.success(), "{stopped:?}");

    let last = if group { "launch" } else { "legacy" };
    for stage in ["prepared", "confirmed", "published", "complete", last] {
        for (path, active) in &markers {
            fs::write(path, active).unwrap();
        }
        fs::write(&a, &before_a).unwrap();
        fs::write(&b, &before_b).unwrap();
        let mut saved = record.clone();
        saved["progress"]["confirmed"] = json!(stage != "prepared");
        if stage == "legacy" {
            saved.as_object_mut().unwrap().remove("progress");
        }
        if matches!(stage, "published" | "complete") || stage == last {
            fs::write(&b, saved["target"]["snapshot"].to_string()).unwrap();
        }
        if stage == "complete" {
            fs::write(&a, saved["source"]["snapshot"].to_string()).unwrap();
        }
        fs::write(&journal, saved.to_string()).unwrap();
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o600)).unwrap();
        if stage == "confirmed" {
            // A newer layout must not be overwritten. Restore it and retry
            // the exact same journal to prove failure was non-destructive.
            let mut changed: Value = serde_json::from_slice(&before_a).unwrap();
            changed["sidebar_width"] = json!(53);
            fs::write(&a, changed.to_string()).unwrap();
            let _unrelated = home.launch();
            wait_for_api(&home.socket("default"), TIMEOUT);
            for name in [source, target] {
                assert!(std::os::unix::net::UnixStream::connect(home.socket(name)).is_err());
            }
            let refused = home.run(&["--session", target, "server", "stop"]);
            assert!(!refused.status.success());
            assert!(journal.exists());
            assert_eq!(fs::read(&b).unwrap(), before_b);
            fs::write(&a, &before_a).unwrap();
        }
        if stage == last {
            break;
        }
        let stopped = home.run(&["--session", target, "server", "stop"]);
        assert!(stopped.status.success(), "{stage}: {stopped:?}");
        assert!(!journal.exists());
        let source_saved = fs::read_to_string(&a).unwrap();
        let target_saved = fs::read_to_string(&b).unwrap();
        for member in &members {
            assert_eq!(source_saved.contains(member), stage == "prepared");
            assert_eq!(target_saved.contains(member), stage != "prepared");
        }
    }

    let _first = home.launch();
    let _second = home.launch();
    for name in [source, target, "default"] {
        wait_for_api(&home.socket(name), TIMEOUT);
    }
    assert!(!journal.exists());
    let rows = discovered(&home);
    for member in members {
        let owners: Vec<_> = rows
            .iter()
            .filter(|row| row["terminal_id"] == member)
            .collect();
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0]["session"], target);
    }
}

fn source_server(home: &Home, name: &str) -> Value {
    let result = call(home, name, "terminal.instance.list", json!({}));
    let server = &result["result"]["boot_id"];
    assert!(server.is_string(), "{result}");
    server.clone()
}

fn split_group(home: &Home, source: &str, pane: &str) -> Value {
    let result = call(
        home,
        source,
        "pane.split",
        json!({"target_pane_id":pane,"direction":"right","ratio":0.375,
               "focus":true,"cwd":home.root}),
    );
    assert!(result["result"]["pane"]["pane_id"].is_string(), "{result}");
    result["result"]["pane"].clone()
}

#[test]
fn handoff_takeover_group_tab_preserves_split_focus_callback_and_pid() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("default", true);
    let (dest, _) = home.start("work", true);
    let first = terminal(&home, "default", &old);
    let second = split_group(&home, "default", &old);
    let tab = &second["tab_id"];
    assert_ok(call(
        &home,
        "default",
        "tab.rename",
        json!({"tab_id":tab,"label":"Pair"}),
    ));
    home.send(
        "default",
        &old,
        r#"echo "$HERDR_SOCKET_PATH" > group.socket"#,
    );
    let socket = wait_for_file_contains(&home.root.join("group.socket"), "/", TIMEOUT);
    let workspace = dest.split_once(':').unwrap().0;
    assert_ok(call(
        &home,
        "work",
        "workspace.rename",
        json!({
            "workspace_id":workspace,"label":"Existing"
        }),
    ));
    let mut params = json!({
        "from":"default","expected_source_server":source_server(&home,"default"),
        "tab_id":tab,"workspace_id":workspace
    });
    params["source_workspace_id"] = second["workspace_id"].clone();
    assert!(call(&home, "work", "group.takeover.v1", params.clone())["error"].is_object());
    assert_eq!(terminal(&home, "default", &old), first);
    params["source_workspace_id"] = Value::Null;
    let response = call(&home, "work", "group.takeover.v1", params);
    let focus = &response["result"]["pane"];
    assert_eq!(focus["terminal_id"], second["terminal_id"], "{response}");
    assert_eq!(focus["workspace_id"], workspace);
    assert_eq!(focus["focused"], true);
    let tabs = call(&home, "work", "tab.list", json!({"workspace_id":workspace}));
    assert_eq!(tabs["result"]["tabs"][1]["label"], "Pair");
    let saved: Value = serde_json::from_slice(
        &fs::read(home.root.join("data/sessions/work/session.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["workspaces"][0]["custom_name"], "Existing");
    assert_eq!(saved["workspaces"][0]["identity_cwd"], json!(home.root));
    let layout = call(
        &home,
        "work",
        "pane.layout",
        json!({"pane_id":focus["pane_id"]}),
    );
    let layout = &layout["result"]["layout"];
    assert_eq!(layout["splits"][0]["ratio"], 0.375);
    assert_eq!(layout["focused_pane_id"], focus["pane_id"]);
    let pane = layout["panes"][0]["pane_id"].as_str().unwrap();
    assert_eq!(terminal(&home, "work", pane), first);
    assert!(home.run(&["server", "stop"]).status.success());
    home.verify("work", &(pane.to_owned(), pid));
    assert_ok(request(
        Path::new(socket.trim()),
        json!({
            "id":"hook","method":"pane.report_agent","params":{
                "pane_id":old,"source":"fixture","agent":"fixture","state":"working","seq":1
            }
        }),
    ));
    let status = |id: &str| {
        call(&home, "work", "pane.get", json!({"pane_id":id}))["result"]["pane"]["agent_status"]
            .clone()
    };
    assert_eq!(status(pane), "working");
    assert_ne!(status(&dest), "working");
}

#[test]
fn handoff_takeover_group_workspace_keeps_tab_order_and_excludes_pool() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("a", true);
    home.start("b", true);
    let first = terminal(&home, "a", &old);
    let ws = old.split_once(':').unwrap().0;
    assert_ok(call(
        &home,
        "a",
        "workspace.rename",
        json!({
            "workspace_id":ws,"label":"Source identity"
        }),
    ));
    let pooled = split_group(&home, "a", &old);
    assert_ok(call(
        &home,
        "a",
        "agent.background.v1",
        json!({"pane_id":pooled["pane_id"]}),
    ));
    let created = call(
        &home,
        "a",
        "tab.create",
        json!({"workspace_id":ws,"label":"Second","cwd":home.root.join("config"),"focus":true}),
    );
    let response = call(
        &home,
        "b",
        "group.takeover.v1",
        json!({"from":"a","expected_source_server":source_server(&home,"a"),"source_workspace_id":ws}),
    );
    let focus = &response["result"]["pane"];
    assert!(focus["terminal_id"].is_string(), "{response}");
    assert_eq!(
        focus["terminal_id"],
        created["result"]["root_pane"]["terminal_id"]
    );
    let tabs = call(
        &home,
        "b",
        "tab.list",
        json!({"workspace_id":focus["workspace_id"]}),
    );
    assert_eq!(tabs["result"]["tabs"][1]["label"], "Second");
    let saved: Value =
        serde_json::from_slice(&fs::read(home.root.join("data/sessions/b/session.json")).unwrap())
            .unwrap();
    let moved = saved["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ws| ws["id"] == focus["workspace_id"])
        .unwrap();
    assert_eq!(moved["custom_name"], "Source identity");
    assert_eq!(moved["identity_cwd"], json!(home.root));
    let pool = call(&home, "a", "agent.pool.v1", json!({}));
    assert_eq!(
        pool["result"]["terminals"][0]["terminal_id"],
        pooled["terminal_id"]
    );
    let rows = discovered(&home);
    let row = rows.iter().find(|row| row["terminal_id"] == first).unwrap();
    assert_eq!(row["session"], "b");
    home.verify("b", &(row["pane_id"].as_str().unwrap().to_owned(), pid));
}

#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_group_crash_recovers_every_member_on_one_side() {
    for (source, target, crashed, code) in [
        ("group-source-crash", "b", 0, 89),
        ("a", "group-target-crash", 1, 90),
    ] {
        let _guard = test_lock();
        let mut home = Home::new();
        let (old, pid) = home.start(source, true);
        home.start(target, true);
        let first = terminal(&home, source, &old);
        let second = split_group(&home, source, &old);
        let result = try_request(
            &home.socket(target),
            json!({
                "id":"crash","method":"group.takeover.v1",
                "params":{"from":source,"expected_source_server":source_server(&home,source),"tab_id":second["tab_id"]}
            }),
        );
        if crashed == 0 {
            assert!(result.is_ok_and(|value| value["error"].is_object()));
        } else {
            assert!(result.is_err());
        }
        assert!(support::wait_until(
            TIMEOUT,
            Duration::from_millis(20),
            || { home.servers[crashed].try_wait().unwrap().is_some() }
        ));
        assert_eq!(home.servers[crashed].wait().unwrap().code(), Some(code));
        let owner = if crashed == 0 { source } else { target };
        restart(&mut home, owner);
        let rows = discovered(&home);
        for id in [json!(first), second["terminal_id"].clone()] {
            let owners: Vec<_> = rows.iter().filter(|row| row["terminal_id"] == id).collect();
            assert_eq!(owners.len(), 1, "{rows:?}");
            assert_eq!(owners[0]["session"], owner);
            if id == first {
                home.verify(
                    owner,
                    &(owners[0]["pane_id"].as_str().unwrap().to_owned(), pid),
                );
            }
        }
        assert!(!home.root.join("state/handoff-v1/takeover-v1").exists());
    }
}

#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_group_second_standby_failure_resumes_both_originals() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("a", true);
    let (other, other_pid) = home.start("group-reject", true);
    let second = split_group(&home, "a", &old);
    let second_pane = second["pane_id"].as_str().unwrap();
    let before = discovered(&home);
    let response = call(
        &home,
        "group-reject",
        "group.takeover.v1",
        json!({"from":"a","expected_source_server":source_server(&home,"a"),"tab_id":second["tab_id"]}),
    );
    assert_eq!(response["error"]["code"], "takeover_failed");
    home.verify("a", &(old, pid));
    home.verify("group-reject", &(other, other_pid));
    home.send("a", second_pane, "echo still-live > second.out");
    wait_for_file_contains(&home.root.join("second.out"), "still-live", TIMEOUT);
    let after = discovered(&home);
    assert_eq!(before.len(), after.len());
    for row in before {
        let same = after
            .iter()
            .find(|item| item["terminal_id"] == row["terminal_id"])
            .unwrap();
        for key in ["session", "pane_id", "host_id", "generation", "child_pid"] {
            assert_eq!(same[key], row[key], "{key} changed after rollback");
        }
    }
}

#[test]
fn handoff_takeover_group_rejects_replaced_source_with_reused_workspace_id() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("a", true);
    let (other, other_pid) = home.start("b", true);
    let server = source_server(&home, "a");
    let params = json!({
        "from":"a", "expected_source_server":server,
        "source_workspace_id":old.split_once(':').unwrap().0
    });
    home.servers[0].kill().unwrap();
    home.servers[0].wait().unwrap();
    restart(&mut home, "a");
    assert_ne!(source_server(&home, "a"), server);
    let response = call(&home, "b", "group.takeover.v1", params);
    assert_eq!(response["error"]["code"], "takeover_failed", "{response}");
    home.verify("a", &(old, pid));
    home.verify("b", &(other, other_pid));
}

#[test]
fn handoff_takeover_group_pool_selection_cannot_steal_remounted_terminal() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("a", true);
    let (other, other_pid) = home.start("b", true);
    let second = split_group(&home, "a", &old);
    let tid = terminal(&home, "a", &old);
    assert_ok(call(
        &home,
        "a",
        "agent.background.v1",
        json!({"pane_id":old}),
    ));
    let params = json!({
        "from":"a", "expected_source_server":source_server(&home, "a"),
        "terminal_id":tid, "require_pooled":true
    });
    let attached = call(
        &home,
        "a",
        "agent.attach.v1",
        json!({
            "terminal_id":tid, "workspace_id":second["workspace_id"]
        }),
    );
    let mounted = attached["result"]["pane"]["pane_id"].as_str().unwrap();
    let response = call(&home, "b", "group.takeover.v1", params);
    assert_eq!(response["error"]["code"], "takeover_failed", "{response}");
    assert_eq!(terminal(&home, "a", mounted), tid);
    home.verify("a", &(mounted.to_owned(), pid));
    home.verify("b", &(other, other_pid));
}

#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_group_directory_sync_failure_never_revives_old_layout() {
    for (source, target, committed) in [
        ("a", "sync-ready", true),
        ("sync-prepare", "b", false),
        ("sync-confirm", "b", true),
        ("sync-layout", "b", true),
        ("sync-source", "b", true),
        ("sync-remove", "b", true),
    ] {
        let _guard = test_lock();
        let mut home = Home::new();
        let (old, pid) = home.start(source, true);
        home.start(target, true);
        let first = terminal(&home, source, &old);
        let second = split_group(&home, source, &old);
        let reply = call(
            &home,
            target,
            "group.takeover.v1",
            json!({
                "from":source, "expected_source_server":source_server(&home, source),
                "tab_id":second["tab_id"]
            }),
        );
        assert_eq!(
            reply["result"]["pane"].is_object(),
            committed,
            "{source} {reply}"
        );
        if source != "a" {
            assert!(
                support::wait_until(TIMEOUT, Duration::from_millis(20), || {
                    home.servers[0].try_wait().unwrap().is_some()
                }),
                "{source} continued with stale state"
            );
        } else {
            home.servers[0].kill().unwrap();
            home.servers[0].wait().unwrap();
        }
        home.servers[1].kill().unwrap();
        home.servers[1].wait().unwrap();
        let owner = if committed { target } else { source };
        for name in [source, target] {
            let cold = home.root.join(format!("data/sessions/{name}/session.json"));
            let private = home
                .socket(name)
                .with_extension("sock.pty-v1")
                .join("session");
            for path in [cold, private] {
                let saved = match fs::read_to_string(&path) {
                    Ok(saved) => saved,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound && name != owner => {
                        String::new()
                    }
                    Err(e) => panic!("cannot read {path:?}: {e}"),
                };
                for id in [first.as_str(), second["terminal_id"].as_str().unwrap()] {
                    assert_eq!(saved.contains(id), name == owner, "{source} {path:?}");
                }
            }
        }
        restart(&mut home, source);
        restart(&mut home, target);
        let rows = discovered(&home);
        for tid in [json!(first), second["terminal_id"].clone()] {
            let found: Vec<_> = rows
                .iter()
                .filter(|row| row["terminal_id"] == tid)
                .collect();
            assert_eq!(found.len(), 1, "{source} {rows:?}");
            assert_eq!(found[0]["session"], owner);
            if tid == first {
                home.verify(
                    owner,
                    &(found[0]["pane_id"].as_str().unwrap().to_owned(), pid),
                );
            }
        }
        assert!(!home.root.join("state/handoff-v1/takeover-v1").exists());
    }
}

#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_group_exited_promoted_member_does_not_block_survivor() {
    let _guard = test_lock();
    let mut home = Home::new();
    let source = "group-source-crash";
    let target = "before-reconcile";
    let (old, pid) = home.start(source, true);
    let (other, other_pid) = home.start(target, true);
    let first = terminal(&home, source, &old);
    let second = split_group(&home, source, &old);
    let surviving = second["pane_id"].as_str().unwrap();
    home.send(
        source,
        surviving,
        "secret=before-$$; echo $$ > survivor.pid",
    );
    let survivor = wait_for_pid_marker(&home.root.join("survivor.pid"), TIMEOUT);
    home.send(
        source,
        &old,
        "echo $$ > armed; while [ ! -f go ]; do sleep 0.05; done; exit",
    );
    assert_eq!(wait_for_pid_marker(&home.root.join("armed"), TIMEOUT), pid);
    let interrupted = try_request(
        &home.socket(target),
        json!({
            "id":"exit", "method":"group.takeover.v1", "params":{
                "from":source, "expected_source_server":source_server(&home, source),
                "tab_id":second["tab_id"]
            }
        }),
    );
    assert!(interrupted.is_err());
    for (server, code) in home.servers.iter_mut().zip([89, 91]) {
        assert!(support::wait_until(
            TIMEOUT,
            Duration::from_millis(20),
            || { server.try_wait().unwrap().is_some() }
        ));
        assert_eq!(server.wait().unwrap().code(), Some(code));
    }
    let journal = home.root.join("state/handoff-v1/takeover-v1");
    let record: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    assert_eq!(record["request"]["terminal"], first);
    let host = home
        .socket(source)
        .with_extension("sock.pty-v1")
        .join(record["ticket"]["name"].as_str().unwrap());
    assert!(host.exists());
    fs::write(home.root.join("go"), "").unwrap();
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(50),
        || !host.exists()
    ));
    restart(&mut home, target);
    restart(&mut home, source);
    assert!(!journal.exists());
    let rows = discovered(&home);
    assert!(rows.iter().all(|row| row["terminal_id"] != first));
    let live: Vec<_> = rows
        .iter()
        .filter(|row| row["terminal_id"] == second["terminal_id"])
        .collect();
    assert_eq!(live.len(), 1, "{rows:?}");
    assert_eq!(live[0]["session"], source);
    home.verify(
        source,
        &(live[0]["pane_id"].as_str().unwrap().to_owned(), survivor),
    );
    home.verify(target, &(other, other_pid));
}

#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_group_replays_interrupted_rollback_after_layout_rename() {
    let _guard = test_lock();
    let mut home = Home::new();
    let source = "group-source-crash";
    let target = "sync-layout";
    let (old, pid) = home.start(source, true);
    let (dest, other_pid) = home.start(target, true);
    let second = split_group(&home, source, &old);
    let first = terminal(&home, source, &old);
    let _reply = try_request(
        &home.socket(target),
        json!({
            "id":"rollback", "method":"group.takeover.v1", "params":{
                "from":source, "expected_source_server":source_server(&home, source),
                "tab_id":second["tab_id"]
            }
        }),
    );
    for server in &mut home.servers {
        assert!(support::wait_until(
            TIMEOUT,
            Duration::from_millis(20),
            || { server.try_wait().unwrap().is_some() }
        ));
    }
    let journal = home.root.join("state/handoff-v1/takeover-v1");
    let record: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    assert_eq!(record["rollback"], true);
    restart(&mut home, source);
    restart(&mut home, target);
    assert!(!journal.exists());
    assert_eq!(terminal(&home, source, &old), first);
    let pane = second["pane_id"].as_str().unwrap();
    assert_eq!(terminal(&home, source, pane), second["terminal_id"]);
    home.verify(source, &(old, pid));
    home.verify(target, &(dest, other_pid));
}

#[cfg(debug_assertions)]
#[test]
fn handoff_takeover_single_visible_ready_waits_for_commit_on_sync_failure() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("a", true);
    let (dest, _) = home.start("sync-ready", true);
    let tid = terminal(&home, "a", &old);
    let pane = mounted(takeover(&home, "a", "sync-ready", &tid, &dest), &tid);
    home.verify("sync-ready", &(pane, pid));
    let rows = discovered(&home);
    assert_eq!(rows.iter().filter(|r| r["terminal_id"] == tid).count(), 1);
}
