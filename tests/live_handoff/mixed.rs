use super::*;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;

const TIMEOUT: Duration = Duration::from_secs(15);

struct Pane {
    id: String,
    shell_pid: u32,
    helper_pid: Option<u32>,
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn write_import_wrapper(base: &Path, name: &str, env: &[(&str, &str)]) -> PathBuf {
    let path = base.join(name);
    let mut script = String::from("#!/bin/sh\n");
    for (key, value) in env {
        script.push_str(&format!("export {key}={}\n", shell_quote(value)));
    }
    script.push_str(&format!(
        "exec {} \"$@\"\n",
        shell_quote(env!("CARGO_BIN_EXE_herdr"))
    ));
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn environ_has(pid: u32, key: &str, value: &str) -> bool {
    let Ok(environ) = fs::read(format!("/proc/{pid}/environ")) else {
        return false;
    };
    let expected = format!("{key}={value}");
    environ
        .split(|byte| *byte == 0)
        .any(|entry| entry == expected.as_bytes())
}

fn parent_pid(pid: u32) -> u32 {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let Some((_, after_comm)) = stat.rsplit_once(')') else {
        return 0;
    };
    after_comm
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

fn is_internal_pane_helper(pid: u32) -> bool {
    fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|cmdline| {
        cmdline
            .split(|byte| *byte == 0)
            .any(|arg| arg == &b"--internal-pty-pane-v1"[..])
    })
}

fn wait_for_child_exit(spawned: &mut SpawnedHerdr) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match spawned.child.try_wait().unwrap() {
            Some(_) => return,
            None => {
                assert!(
                    Instant::now() < deadline,
                    "old server did not exit after handoff"
                );
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

fn create_shell_pane(api_socket: &Path, base: &Path, name: &str) -> Pane {
    let created = request(
        api_socket,
        json!({
            "id": format!("create-{name}"),
            "method": "workspace.create",
            "params": {"cwd": base, "label": name, "focus": false}
        }),
    );
    assert_ok(created.clone());
    let pane_id = created["result"]["root_pane"]["pane_id"]
        .as_str()
        .expect("root pane id")
        .to_string();
    let pid_marker = base.join(format!("{name}.pid"));
    assert_ok(request(
        api_socket,
        json!({
            "id": format!("pid-{name}"),
            "method": "pane.send_input",
            "params": {
                "pane_id": pane_id,
                "text": format!("echo $$ > {}", shell_quote(&pid_marker.display().to_string())),
                "keys": ["Enter"]
            }
        }),
    ));
    Pane {
        id: pane_id,
        shell_pid: wait_for_pid_marker(&pid_marker, TIMEOUT),
        helper_pid: None,
    }
}

fn create_supervised_pane(api_socket: &Path, base: &Path, name: &str) -> Pane {
    let mut pane = create_shell_pane(api_socket, base, name);
    let helper = parent_pid(pane.shell_pid);
    assert!(
        is_internal_pane_helper(helper),
        "{name}: shell {} parent {helper} is not an internal PTY pane helper",
        pane.shell_pid
    );
    pane.helper_pid = Some(helper);
    pane
}

fn assert_mixed_readiness(api_socket: &Path) {
    let response = request(
        api_socket,
        json!({
            "id": "preflight",
            "method": "server.live_handoff_preflight",
            "params": {}
        }),
    );
    assert_ok(response.clone());
    assert_eq!(
        response["result"]["type"], "live_handoff_readiness",
        "{response}"
    );
    assert_eq!(response["result"]["state"], "unknown", "{response}");
    assert_eq!(
        response["result"]["reason"], "target_unconfirmed",
        "{response}"
    );
}

fn start_synthetic_agent(api_socket: &Path, base: &Path, pane_id: &str, old_session: &Path) -> u32 {
    let started_marker = base.join("agent-started");
    let fake_pi = base.join("pi");
    fs::write(
        &fake_pi,
        format!(
            "#!/bin/sh\nexport HERDR_AGENT=pi\necho started $$ > {}\n/bin/sleep 120\n:\n",
            shell_quote(&started_marker.display().to_string())
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_pi, fs::Permissions::from_mode(0o755)).unwrap();
    assert_ok(request(
        api_socket,
        json!({
            "id": "agent-start",
            "method": "pane.send_input",
            "params": {
                "pane_id": pane_id,
                "text": fake_pi.display().to_string(),
                "keys": ["Enter"]
            }
        }),
    ));
    let agent_pid = wait_for_pid_marker(&started_marker, TIMEOUT);

    let old_session = old_session.display().to_string();
    assert_ok(request(
        api_socket,
        json!({
            "id": "agent-session",
            "method": "pane.report_agent_session",
            "params": {
                "pane_id": pane_id,
                "source": "herdr:pi",
                "agent": "pi",
                "seq": 1,
                "agent_session_path": old_session,
                "session_start_source": "startup"
            }
        }),
    ));
    assert_ok(request(
        api_socket,
        json!({
            "id": "agent-report",
            "method": "pane.report_agent",
            "params": {
                "pane_id": pane_id,
                "source": "herdr:pi",
                "agent": "pi",
                "state": "idle",
                "seq": 2,
                "agent_session_path": old_session
            }
        }),
    ));
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let response = request(
            api_socket,
            json!({"id":"agent-wait","method":"agent.get","params":{"target":pane_id}}),
        );
        if response.get("result").is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "agent process was not detected: {response}"
        );
        thread::sleep(Duration::from_millis(25));
    }
    let renamed = request(
        api_socket,
        json!({
            "id": "agent-rename",
            "method": "agent.rename",
            "params": {"target": pane_id, "name": "reviewer"}
        }),
    );
    assert_ok(renamed.clone());
    assert_eq!(renamed["result"]["agent"]["name"], "reviewer");
    agent_pid
}

fn assert_agent_binding(api_socket: &Path, pane_id: &str, old_session: &Path) {
    let deadline = Instant::now() + TIMEOUT;
    let agent = loop {
        let response = request(
            api_socket,
            json!({"id":"agent-by-name","method":"agent.get","params":{"target":"reviewer"}}),
        );
        if response.get("result").is_some() {
            break response["result"]["agent"].clone();
        }
        assert!(
            Instant::now() < deadline,
            "agent session name was not restored: {response}"
        );
        thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(agent["name"], "reviewer", "{agent}");
    assert_eq!(agent["pane_id"], pane_id, "{agent}");
    assert_eq!(agent["agent"], "pi", "{agent}");
    assert_eq!(agent["agent_session"]["source"], "herdr:pi", "{agent}");
    assert_eq!(
        agent["agent_session"]["value"],
        old_session.display().to_string(),
        "{agent}"
    );
}

fn verify_panes(api_socket: &Path, panes: &[Pane]) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let response = request(
            api_socket,
            json!({"id":"panes","method":"pane.list","params":{}}),
        );
        let listed = response["result"]["panes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let all_present = panes.iter().all(|pane| {
            listed
                .iter()
                .any(|listed| listed["pane_id"].as_str() == Some(pane.id.as_str()))
        });
        if all_present && listed.len() == panes.len() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "panes were not restored: {response}"
        );
        thread::sleep(Duration::from_millis(25));
    }

    for pane in panes {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let response = request(
                api_socket,
                json!({
                    "id": format!("process-{}", pane.id),
                    "method": "pane.process_info",
                    "params": {"pane_id": pane.id}
                }),
            );
            if response["result"]["process_info"]["shell_pid"].as_u64()
                == Some(u64::from(pane.shell_pid))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "pane {} shell pid was not restored: {response}",
                pane.id
            );
            thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            unsafe { libc::kill(pane.shell_pid as libc::pid_t, 0) },
            0,
            "pane {} shell {} exited",
            pane.id,
            pane.shell_pid
        );
        if let Some(helper) = pane.helper_pid {
            assert_eq!(parent_pid(pane.shell_pid), helper);
            assert_eq!(unsafe { libc::kill(helper as libc::pid_t, 0) }, 0);
            assert!(is_internal_pane_helper(helper));
        } else {
            assert!(
                !is_internal_pane_helper(parent_pid(pane.shell_pid)),
                "direct pane {} gained a helper parent",
                pane.id
            );
        }
    }
}

fn assert_shell_input(api_socket: &Path, pane: &Pane, base: &Path, name: &str) {
    let marker = base.join(format!("{name}.input"));
    let token = format!("MIXED-{name}-OK");
    assert_ok(request(
        api_socket,
        json!({
            "id": format!("input-{name}"),
            "method": "pane.send_input",
            "params": {
                "pane_id": pane.id,
                "text": format!(
                    "printf '%s' {} > {}",
                    shell_quote(&token),
                    shell_quote(&marker.display().to_string())
                ),
                "keys": ["Enter"]
            }
        }),
    ));
    assert_eq!(
        wait_for_file_contains(&marker, &token, TIMEOUT),
        token,
        "pane {} shell input failed",
        pane.id
    );
}

fn assert_new_session_clears_name(api_socket: &Path, pane_id: &str, new_session: &Path) {
    let new_session = new_session.display().to_string();
    assert_ok(request(
        api_socket,
        json!({
            "id": "agent-new-session",
            "method": "pane.report_agent_session",
            "params": {
                "pane_id": pane_id,
                "source": "herdr:pi",
                "agent": "pi",
                "seq": 3,
                "agent_session_path": new_session,
                "session_start_source": "new"
            }
        }),
    ));
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let response = request(
            api_socket,
            json!({"id":"agent-old-name","method":"agent.get","params":{"target":"reviewer"}}),
        );
        if response["error"]["code"] == "agent_not_found" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "old session alias was not cleared: {response}"
        );
        thread::sleep(Duration::from_millis(25));
    }
    let updated: Value = request(
        api_socket,
        json!({"id":"agent-by-pane","method":"agent.get","params":{"target":pane_id}}),
    );
    assert_eq!(
        updated["result"]["agent"]["agent_session"]["value"], new_session,
        "{updated}"
    );
}

fn exercise(fault: Option<&str>) {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let api_socket = runtime_dir.join("herdr.sock");
    fs::create_dir_all(&base).unwrap();

    let first_wrapper = write_import_wrapper(
        &base,
        "import-supervisor.sh",
        &[("HERDR_PTY_SUPERVISOR", "1")],
    );
    let mut spawned = spawn_direct_server(&config_home, &runtime_dir, &api_socket);
    wait_for_socket(&api_socket, Duration::from_secs(10));
    register_runtime_dir(&runtime_dir);
    let direct_server_pid = spawned.child.process_id().expect("direct server pid");

    let direct_shell = create_shell_pane(&api_socket, &base, "direct-shell");
    let direct_agent = create_shell_pane(&api_socket, &base, "direct-agent");
    assert_eq!(parent_pid(direct_shell.shell_pid), direct_server_pid);
    assert_eq!(parent_pid(direct_agent.shell_pid), direct_server_pid);

    assert_ok(request(
        &api_socket,
        json!({
            "id": "setup-handoff",
            "method": "server.live_handoff",
            "params": {"import_exe": first_wrapper.display().to_string()}
        }),
    ));
    wait_for_child_exit(&mut spawned);
    drop(spawned);
    let mixed_server_pid =
        wait_for_replacement_server_pid(&runtime_dir, direct_server_pid, TIMEOUT);
    wait_for_api(&api_socket, TIMEOUT);
    assert!(
        environ_has(mixed_server_pid, "HERDR_PTY_SUPERVISOR", "1"),
        "replacement server did not enable supervisor"
    );

    let supervised_one = create_supervised_pane(&api_socket, &base, "supervised-1");
    let supervised_two = create_supervised_pane(&api_socket, &base, "supervised-2");
    let helper_one = supervised_one.helper_pid.unwrap();
    let helper_two = supervised_two.helper_pid.unwrap();
    assert_ne!(helper_one, helper_two, "expected two supervisors");
    assert_ne!(helper_one, mixed_server_pid);
    assert_ne!(helper_two, mixed_server_pid);

    let old_session = base.join("old-session.jsonl");
    let new_session = base.join("new-session.jsonl");
    let agent_pid = start_synthetic_agent(&api_socket, &base, &direct_agent.id, &old_session);
    assert_agent_binding(&api_socket, &direct_agent.id, &old_session);
    assert_mixed_readiness(&api_socket);

    let mut env = vec![("HERDR_PTY_SUPERVISOR", "1")];
    if let Some(fault) = fault {
        env.push(("HERDR_TEST_HANDOFF_IMPORT_FAIL", fault));
    }
    let second_wrapper = write_import_wrapper(&base, "mixed-import.sh", &env);
    assert_ok(request(
        &api_socket,
        json!({
            "id": "mixed-handoff",
            "method": "server.live_handoff_mixed",
            "params": {"import_exe": second_wrapper.display().to_string()}
        }),
    ));
    let final_pid = wait_for_replacement_server_pid(&runtime_dir, mixed_server_pid, TIMEOUT);
    wait_for_api(&api_socket, TIMEOUT);
    assert!(
        environ_has(final_pid, "HERDR_PTY_SUPERVISOR", "1"),
        "mixed replacement server did not enable supervisor"
    );
    if let Some(fault) = fault {
        assert!(
            environ_has(final_pid, "HERDR_TEST_HANDOFF_IMPORT_FAIL", fault),
            "mixed replacement server lost fault injection {fault:?}"
        );
    }

    let panes = [direct_shell, direct_agent, supervised_one, supervised_two];
    verify_panes(&api_socket, &panes);
    assert_mixed_readiness(&api_socket);
    assert_eq!(unsafe { libc::kill(agent_pid as libc::pid_t, 0) }, 0);
    assert_eq!(parent_pid(agent_pid), panes[1].shell_pid);
    assert_agent_binding(&api_socket, &panes[1].id, &old_session);
    for (pane, name) in [
        (&panes[0], "direct-shell"),
        (&panes[2], "supervised-1"),
        (&panes[3], "supervised-2"),
    ] {
        assert_shell_input(&api_socket, pane, &base, name);
    }
    assert_new_session_clears_name(&api_socket, &panes[1].id, &new_session);

    let _ = request(
        &api_socket,
        json!({"id":"stop","method":"server.stop","params":{}}),
    );
    let deadline = Instant::now() + TIMEOUT;
    while Path::new(&format!("/proc/{final_pid}")).exists() {
        assert!(Instant::now() < deadline, "replacement server did not stop");
        thread::sleep(Duration::from_millis(25));
    }
    cleanup_test_base(&base);
}

#[test]
fn mixed_live_handoff_preserves_direct_and_supervised_panes_and_agent_identity() {
    exercise(None);
}

#[test]
fn mixed_live_handoff_recovers_partial_supervisor_claim() {
    exercise(Some("partial_claim"));
}
