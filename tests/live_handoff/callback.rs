use super::*;

#[test]
fn supervised_callback_survives_pool_handoff_and_reattach() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, _) = home.start("default", true);
    home.send(
        "default",
        &old,
        r#"printf '%s\n' "$HERDR_SOCKET_PATH" "$HERDR_PANE_ID" "$HERDR_TERMINAL_ID" > callback.env"#,
    );
    let env = wait_for_file_contains(&home.root.join("callback.env"), "term_", TIMEOUT);
    let mut lines = env.lines();
    let callback = PathBuf::from(lines.next().unwrap());
    assert_eq!(lines.next(), Some(old.as_str()));
    let terminal = lines.next().unwrap();
    let api = home.socket("default");
    assert_ne!(callback, api);
    let call = |path: &Path, method: &str, params: Value| {
        request(path, json!({"id":"test","method":method,"params":params}))
    };
    let result = call(&api, "agent.background.v1", json!({"pane_id":old}));
    assert_eq!(result["result"]["terminal_id"], terminal);
    let handoff = home.run(&["server", "handoff"]);
    assert!(handoff.status.success(), "{handoff:?}");
    let _client = home.launch();
    wait_for_api(&api, TIMEOUT);
    let report = |path: &Path, pane: &str| {
        call(
            path,
            "pane.report_agent",
            json!({
                "pane_id":pane,"agent":"fixture","source":"fixture","state":"working","seq":1
            }),
        )
    };
    assert_eq!(report(&api, terminal)["error"]["code"], "stale_callback");
    assert_eq!(
        report(&api, &format!("herdr-callback-v1:{terminal}:invalid"))["error"]["code"],
        "stale_callback"
    );
    assert_ok(report(&callback, &old));
    let pool = call(&callback, "agent.pool.v1", json!({}));
    assert_eq!(pool["result"]["terminals"][0]["agent_status"], "working");
    let created = call(
        &api,
        "workspace.create",
        json!({"cwd":home.root,"focus":true}),
    );
    let target = &created["result"]["root_pane"];
    let mounted = call(
        &api,
        "agent.attach.v1",
        json!({
            "terminal_id":terminal,"workspace_id":target["workspace_id"]
        }),
    );
    let pane = &mounted["result"]["pane"];
    assert_eq!(pane["terminal_id"], terminal);
    let output = home
        .command()
        .env("HERDR_SOCKET_PATH", &callback)
        .args([
            "pane",
            "report-agent",
            &old,
            "--source",
            "fixture",
            "--agent",
            "fixture",
            "--state",
            "blocked",
            "--seq",
            "2",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let get = |id: &Value| call(&api, "pane.get", json!({"pane_id":id}))["result"]["pane"].clone();
    assert_eq!(get(&pane["pane_id"])["agent_status"], "blocked");
    assert_ne!(get(&target["pane_id"])["agent_status"], "blocked");
}

#[test]
fn supervised_callback_follows_takeover_after_source_stop() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, _) = home.start("default", true);
    let (other, _) = home.start("receiver", true);
    home.send(
        "default",
        &old,
        r#"printf '%s\n' "$HERDR_SOCKET_PATH" "$HERDR_TERMINAL_ID" > takeover.env"#,
    );
    let env = wait_for_file_contains(&home.root.join("takeover.env"), "term_", TIMEOUT);
    let mut lines = env.lines();
    let callback = PathBuf::from(lines.next().unwrap());
    let terminal = lines.next().unwrap();
    let receiver = home.socket("receiver");
    let result = request(
        &receiver,
        json!({"id":"move","method":"agent.takeover.v1","params":{
            "from":"default","terminal_id":terminal,"workspace_id":other.split_once(':').unwrap().0
        }}),
    );
    assert_eq!(
        result["result"]["pane"]["terminal_id"], terminal,
        "{result}"
    );
    let moved = &result["result"]["pane"]["pane_id"];
    let stopped = home.run(&["server", "stop"]);
    assert!(stopped.status.success(), "{stopped:?}");
    assert_ok(request(
        &callback,
        json!({"id":"hook","method":"pane.report_agent","params":{
            "pane_id":old,"agent":"fixture","source":"fixture","state":"working","seq":1
        }}),
    ));
    let get = |pane: &Value| {
        request(
            &receiver,
            json!({"id":"verify","method":"pane.get","params":{"pane_id":pane}}),
        )["result"]["pane"]
            .clone()
    };
    assert_eq!(get(moved)["agent_status"], "working");
    assert_ne!(get(&json!(other))["agent_status"], "working");
}
