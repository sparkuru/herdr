use super::*;

fn cli(home: &Home, args: &[&str]) -> Value {
    let output = home.run(args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    response["result"].clone()
}

fn call(home: &Home, method: &str, params: Value) -> Value {
    request(
        &home.socket("default"),
        json!({"id":"pool-test", "method":method, "params":params}),
    )
}

fn create(home: &Home) -> Value {
    call(
        home,
        "workspace.create",
        json!({"cwd":home.root,"focus":true}),
    )["result"]["root_pane"]
        .clone()
}

fn background(home: &Home, pane: &str) -> String {
    cli(home, &["agent", "background", pane])["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn pool(home: &Home) -> Vec<Value> {
    call(home, "agent.pool.v1", json!({}))["result"]["terminals"]
        .as_array()
        .unwrap()
        .clone()
}

fn wait_dead(pid: u32) {
    let process = PathBuf::from(format!("/proc/{pid}"));
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(25),
        || !process.exists()
    ));
}

#[test]
fn agent_pool_last_pane_survives_handoff_and_crash_with_one_input_owner() {
    for crash in [false, true] {
        let _guard = test_lock();
        let mut home = Home::new();
        let (old, pid) = home.start("default", true);
        let info = call(&home, "pane.get", json!({"pane_id":old}));
        let pane = &info["result"]["pane"];
        assert_ok(call(
            &home,
            "workspace.rename",
            json!({"workspace_id":pane["workspace_id"],"label":"Source WS"}),
        ));
        assert_ok(call(
            &home,
            "tab.rename",
            json!({"tab_id":pane["tab_id"],"label":"Build 日志"}),
        ));
        home.send(
            "default",
            &old,
            "echo $$ > ready; while [ ! -f go ]; do sleep 0.05; done; echo $$ > progress",
        );
        assert_eq!(wait_for_pid_marker(&home.root.join("ready"), TIMEOUT), pid);
        let terminal = background(&home, &old);
        let check_origin = |member: &Value| {
            assert_eq!(member["origin_workspace"], "Source WS");
            assert_eq!(member["origin_tab"], "Build 日志");
            assert_eq!(member["cwd"], json!(home.root));
        };
        check_origin(&pool(&home)[0]);
        assert_eq!(
            call(&home, "workspace.list", json!({}))["result"]["workspaces"],
            json!([])
        );
        assert_eq!(
            cli(&home, &["agent", "pool"])["terminals"][0]["terminal_id"],
            terminal
        );
        assert!(
            call(&home, "pane.send_text", json!({"pane_id":old,"text":"no"}))["error"].is_object()
        );
        if crash {
            home.servers[0].kill().unwrap();
            home.servers[0].wait().unwrap();
        } else {
            let result = home.run(&["server", "handoff"]);
            assert!(result.status.success(), "{result:?}");
        }
        fs::write(home.root.join("go"), "").unwrap();
        assert_eq!(
            wait_for_pid_marker(&home.root.join("progress"), TIMEOUT),
            pid
        );
        let _client = home.launch();
        wait_for_api(&home.socket("default"), TIMEOUT);
        let restored = pool(&home);
        assert_eq!(restored[0]["terminal_id"], terminal);
        check_origin(&restored[0]);
        assert_ok(call(
            &home,
            "pane.report_agent",
            json!({
                "pane_id":old,"source":"fixture","agent":"fixture","state":"working","seq":1
            }),
        ));
        let member = &pool(&home)[0];
        assert_eq!(member["agent_status"], "working");
        assert_eq!(member["status_source"], "hook");
        assert!(member["observed_at_ms"].is_number());
        let target = create(&home);
        let ws = target["workspace_id"].as_str().unwrap();
        assert_ne!(old, target["pane_id"].as_str().unwrap());
        let attached = cli(&home, &["agent", "attach", &terminal, "--workspace", ws]);
        let pane = &attached["pane"];
        assert_eq!(pane["terminal_id"], terminal);
        assert_eq!(pane["workspace_id"], ws);
        assert_eq!(pane["focused"], true);
        assert!(pool(&home).is_empty());
        assert!(!home
            .run(&["agent", "terminate", &terminal])
            .status
            .success());
        assert!(!home
            .run(&["agent", "attach", &terminal, "--workspace", ws])
            .status
            .success());
        assert_eq!(
            call(&home, "pane.get", json!({"pane_id":old}))["result"]["pane"]["terminal_id"],
            terminal
        );
        home.verify(
            "default",
            &(pane["pane_id"].as_str().unwrap().to_owned(), pid),
        );
    }
}

#[test]
fn agent_pool_direct_stop_waits_for_shell_exit() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (pane, pid) = home.start("default", false);
    let terminal = background(&home, &pane);
    cli(&home, &["agent", "terminate", &terminal]);
    assert!(!PathBuf::from(format!("/proc/{pid}")).exists());
    assert!(pool(&home).is_empty());
}

#[test]
fn agent_pool_workspace_close_retry_and_selective_termination() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (old, pid) = home.start("default", true);
    let ws = old.split_once(':').unwrap().0;
    let second = call(
        &home,
        "tab.create",
        json!({"workspace_id":ws,"cwd":home.root,"focus":true}),
    );
    let second = second["result"]["root_pane"]["pane_id"].as_str().unwrap();
    home.send("default", second, "echo $$ > attached.pid");
    let attached_pid = wait_for_pid_marker(&home.root.join("attached.pid"), TIMEOUT);
    let terminal = background(&home, &old);
    assert_eq!(pool(&home)[0]["origin_tab"], "1");
    assert_ok(call(&home, "workspace.close", json!({"workspace_id":ws})));
    wait_dead(attached_pid);
    assert!(!home
        .run(&["agent", "attach", &terminal, "--workspace", ws])
        .status
        .success());
    assert_eq!(pool(&home)[0]["terminal_id"], terminal);
    let other = create(&home);
    let other_pane = other["pane_id"].as_str().unwrap();
    home.send("default", other_pane, "echo $$ > other.pid");
    let other_pid = wait_for_pid_marker(&home.root.join("other.pid"), TIMEOUT);
    let other_id = background(&home, other_pane);
    assert_eq!(pool(&home).len(), 2);
    cli(&home, &["agent", "terminate", &other_id]);
    assert!(!PathBuf::from(format!("/proc/{other_pid}")).exists());
    assert!(!home
        .run(&["agent", "terminate", &other_id])
        .status
        .success());
    assert_eq!(pool(&home).len(), 1);
    let target = create(&home);
    let ws = target["workspace_id"].as_str().unwrap();
    let result = cli(&home, &["agent", "attach", &terminal, "--workspace", ws]);
    let mounted = result["pane"]["pane_id"].as_str().unwrap();
    home.verify("default", &(mounted.to_owned(), pid));
    home.send(
        "default",
        mounted,
        "while [ ! -f quit ]; do sleep 0.05; done; exit",
    );
    assert_eq!(background(&home, mounted), terminal);
    fs::write(home.root.join("quit"), "").unwrap();
    wait_dead(pid);
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(25),
        || pool(&home).is_empty()
    ));
    assert!(call(&home, "pane.get", json!({"pane_id":old}))["error"].is_object());
}
