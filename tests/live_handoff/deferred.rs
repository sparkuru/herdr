use super::*;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::process::{Command, Output, Stdio};

const TIMEOUT: Duration = Duration::from_secs(15);

struct Home {
    root: PathBuf,
    servers: Vec<std::process::Child>,
}

impl Home {
    fn new() -> Self {
        let root = unique_test_dir();
        fs::create_dir_all(root.join("config")).unwrap();
        fs::write(root.join("config/config.toml"), "onboarding = false\n").unwrap();
        Self {
            root,
            servers: vec![],
        }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_herdr"));
        cmd.env("HERDR_HOME", &self.root)
            .env("HOME", &self.root)
            .env("SHELL", "/bin/sh")
            .env("HERDR_PTY_SUPERVISOR", "1")
            .env_remove("HERDR_SESSION")
            .env_remove("HERDR_SOCKET_PATH")
            .env_remove("HERDR_CLIENT_SOCKET_PATH")
            .env_remove("HERDR_STARTUP_CWD")
            .env_remove("HERDR_PANE_ID");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }

    fn socket(&self, name: &str) -> PathBuf {
        let mut path = self.root.join("run");
        if name != "default" {
            path = path.join("sessions").join(name);
        }
        path.join("herdr.sock")
    }

    fn start(&mut self, name: &str, supervised: bool) -> (String, u32) {
        let child = self
            .command()
            .args(["--session", name, "server"])
            .env("HERDR_PTY_SUPERVISOR", if supervised { "1" } else { "0" })
            .env(
                "HERDR_TEST_HANDOFF_IMPORT_FAIL",
                match name {
                    "lost-ack" => "lost_wait_ack",
                    "before-transfer" => "takeover_before_transfer",
                    "before-reconcile" => "takeover_before_reconcile",
                    "sync-source" => "takeover_source_sync",
                    "sync-remove" => "takeover_remove_sync",
                    "sync-ready" => "takeover_ready_sync",
                    "sync-prepare" => "takeover_prepare_sync",
                    "sync-confirm" => "takeover_confirm_sync",
                    "sync-layout" => "takeover_layout_sync",
                    "group-reject" => "group_second_standby",
                    "group-source-crash" => "group_after_first_transfer",
                    "group-target-crash" => "group_after_first_claim",
                    "source-crash" => "takeover_after_transfer",
                    "target-crash" => "takeover_before_claim",
                    _ => "",
                },
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        self.servers.push(child);
        let api = self.socket(name);
        wait_for_api(&api, TIMEOUT);
        let created = request(
            &api,
            json!({"id":"new","method":"workspace.create",
            "params":{"cwd":self.root,"focus":true}}),
        );
        let pane = created["result"]["root_pane"]["pane_id"]
            .as_str()
            .unwrap()
            .to_owned();
        self.send(
            name,
            &pane,
            &format!("secret=before-$$; echo $$ > {name}.pid"),
        );
        let pid = wait_for_pid_marker(&self.root.join(format!("{name}.pid")), TIMEOUT);
        (pane, pid)
    }

    fn send(&self, name: &str, pane: &str, text: &str) {
        assert_ok(request(
            &self.socket(name),
            json!({"id":"send","method":"pane.send_input",
            "params":{"pane_id":pane,"text":text,"keys":["Enter"]}}),
        ));
    }

    fn verify(&self, name: &str, (pane, pid): &(String, u32)) {
        wait_for_api(&self.socket(name), TIMEOUT);
        self.send(name, pane, &format!("echo $$:$secret >> {name}.out"));
        let marker = self.root.join(format!("{name}.out"));
        assert_eq!(
            wait_for_file_contains(&marker, "before-", TIMEOUT),
            format!("{pid}:before-{pid}\n")
        );
    }

    fn launch(&self) -> SpawnedHerdr {
        self.launch_for(None)
    }

    fn launch_for(&self, session: Option<&str>) -> SpawnedHerdr {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 90,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_herdr"));
        support::isolate_herdr_test_process(&mut cmd);
        if let Some(name) = session {
            cmd.arg("--session");
            cmd.arg(name);
        }
        for key in [
            "HERDR_PANE_ID",
            "HERDR_SOCKET_PATH",
            "HERDR_CLIENT_SOCKET_PATH",
            "HERDR_ENV",
        ] {
            cmd.env_remove(key);
        }
        cmd.env("HOME", &self.root);
        cmd.env("HERDR_HOME", &self.root);
        cmd.env("HERDR_PTY_SUPERVISOR", "1");
        cmd.env("TERM", "xterm-256color");
        let child = pair.slave.spawn_command(cmd).unwrap();
        register_spawned_herdr_pid(child.process_id());
        SpawnedHerdr {
            _master: pair.master,
            child,
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let stopped = self.run(&["server", "stop", "--all"]);
        for child in &mut self.servers {
            let _ = child.try_wait();
        }
        if stopped.status.success() {
            let _ = fs::remove_dir_all(&self.root);
        } else {
            eprintln!(
                "retaining failed supervisor cleanup at {:?}: {stopped:?}",
                self.root
            );
        }
    }
}

#[test]
fn deferred_handoff_preflight_keeps_connected_clients_and_all_panes() {
    let _guard = test_lock();
    let mut home = Home::new();
    let a = home.start("default", true);
    let b = home.start("work", true);
    let c = home.start("zzz", false);
    let mut client = UnixStream::connect(home.root.join("run/herdr-client.sock")).unwrap();
    assert_eq!(
        client_shell_handshake(&mut client, 1, 80, 24).unwrap(),
        (1, None)
    );
    let failure = home.run(&["server", "handoff", "--all"]);
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("zzz"));
    support::send_client_shell_focus(&mut client, true).unwrap();
    assert!(
        wait_for_message_variant(&mut client, TIMEOUT, SERVER_MESSAGE_ENDPOINT_CONTROL).unwrap()
    );
    home.verify("default", &a);
    home.verify("work", &b);
    home.verify("zzz", &c);
}

#[test]
fn deferred_handoff_concurrent_launch_reclaims_batch_once_and_excludes_stopped() {
    let _guard = test_lock();
    let mut home = Home::new();
    let names = ["default", "project-a", "project-b"];
    let panes = names.map(|name| home.start(name, true));
    fs::create_dir_all(home.root.join("data/sessions/old")).unwrap();
    let output = home.run(&["server", "handoff", "--all"]);
    assert!(output.status.success(), "{output:?}");
    for name in names {
        assert!(UnixStream::connect(home.socket(name)).is_err());
    }
    let index = home.root.join("state/handoff-v1/index");
    assert_eq!(
        fs::metadata(&index).unwrap().permissions().mode() & 0o077,
        0
    );
    assert!(!fs::read_to_string(index).unwrap().contains("instance"));
    let _first = home.launch();
    let _second = home.launch();
    for (name, pane) in names.into_iter().zip(&panes) {
        home.verify(name, pane);
    }
    assert!(!home.socket("old").exists());
}

#[test]
fn deferred_handoff_stop_during_wait_revokes_automatic_recovery() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (_, pid) = home.start("work", true);
    let result = home.run(&["--session", "work", "server", "handoff"]);
    assert!(result.status.success(), "{result:?}");
    assert!(Path::new(&format!("/proc/{pid}")).exists());
    let result = home.run(&["--session", "work", "server", "stop"]);
    assert!(result.status.success(), "{result:?}");
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert!(!home
        .root
        .join("run/sessions/work/herdr.sock.pty-v1/session")
        .exists());
    let index: Value =
        serde_json::from_slice(&fs::read(home.root.join("state/handoff-v1/index")).unwrap())
            .unwrap();
    assert_eq!(index["entries"], json!([]));
}

// A synthetic last peer deliberately rejects commit. The first two sessions
// are real servers with real supervisors. Optionally hide one private record
// during rollback to exercise the no-cold-start boundary.
fn third_session_failure(lose_record: bool) {
    let _guard = test_lock();
    let mut home = Home::new();
    let a = home.start("default", true);
    let b = home.start("work", true);
    let path = home.socket("zzz");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let record = home.root.join("run/herdr.sock.pty-v1/session");
    let backup = home.root.join("held");
    let saved = record.clone();
    let held = backup.clone();
    let reserved_api = home.socket("default");
    let peer = thread::spawn(move || {
        let deadline = Instant::now() + TIMEOUT;
        let mut committed = false;
        loop {
            assert!(Instant::now() < deadline);
            let Ok((mut socket, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            let mut line = String::new();
            if BufReader::new(&socket).read_line(&mut line).unwrap() == 0 {
                continue;
            }
            let query: Value = serde_json::from_str(&line).unwrap();
            let id = &query["id"];
            let phase = query["params"]["phase"].as_str();
            let reply = match phase {
                None => json!({"id":id,"result":{"type":"pong","version":"test","protocol":22,
                    "capabilities":{"live_handoff":false,"deferred_handoff_v1":true}}}),
                Some("check") => {
                    // JSON stop normally bypasses the event loop. It must
                    // respect the outstanding reservation too.
                    let denied = request(
                        &reserved_api,
                        json!({
                            "id":"racing-stop","method":"server.stop","params":{}
                        }),
                    );
                    assert_eq!(denied["error"]["code"], "handoff_reserved");
                    json!({"id":id,"result":{"type":"server_handoff","pid":std::process::id(),"boot":"123-1"}})
                }
                Some("commit") => {
                    committed = true;
                    if lose_record {
                        fs::rename(&saved, &held).unwrap();
                    }
                    json!({"id":id,"error":{"code":"rejected","message":"third failure"}})
                }
                _ => {
                    json!({"id":id,"result":{"type":"server_handoff","pid":std::process::id(),"boot":"123-1"}})
                }
            };
            writeln!(socket, "{reply}").unwrap();
            if phase == Some("cancel") {
                return committed;
            }
        }
    });
    let output = home.run(&["server", "handoff", "--all"]);
    assert!(peer.join().unwrap(), "{output:?}");
    assert!(!output.status.success());
    let report = String::from_utf8_lossy(&output.stderr);
    assert!(
        report.contains("third failure") && report.contains("Do not replace"),
        "{report}"
    );
    home.verify("work", &b);
    if lose_record {
        assert!(report.contains("rollback failed"), "{report}");
        assert!(UnixStream::connect(home.socket("default")).is_err());
        assert!(Path::new(&format!("/proc/{}", a.1)).exists());
        fs::rename(backup, record).unwrap();
    }
    let _client = lose_record.then(|| home.launch());
    home.verify("default", &a);
}

#[test]
fn deferred_handoff_third_failure_restores_released_sessions() {
    third_session_failure(false);
}

#[test]
fn deferred_handoff_failed_rollback_retains_supervisor_without_cold_spawn() {
    third_session_failure(true);
}

#[test]
fn deferred_handoff_lost_ack_reconciles_then_stop_all_reaps_waiting_panes() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (_, pid) = home.start("lost-ack", true);
    let result = home.run(&["server", "handoff", "--all"]);
    assert!(result.status.success(), "{result:?}");
    assert!(Path::new(&format!("/proc/{pid}")).exists());
    assert!(UnixStream::connect(home.socket("lost-ack")).is_err());
    let result = home.run(&["server", "stop", "--all"]);
    assert!(result.status.success(), "{result:?}");
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
}

#[test]
fn deferred_handoff_refuses_missing_crash_record_while_supervisor_survives() {
    let _guard = test_lock();
    let mut home = Home::new();
    let original = home.start("default", true);
    home.servers[0].kill().unwrap();
    home.servers[0].wait().unwrap();
    let record = home.root.join("run/herdr.sock.pty-v1/session");
    let held = home.root.join("held");
    fs::rename(&record, &held).unwrap();
    let mut rejected = home.command().arg("server").spawn().unwrap();
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(25),
        || { rejected.try_wait().unwrap().is_some() }
    ));
    assert!(!rejected.wait().unwrap().success());
    assert!(Path::new(&format!("/proc/{}", original.1)).exists());
    fs::rename(&held, &record).unwrap();
    let _client = home.launch();
    home.verify("default", &original);
}

// Exercise the real launcher and background shells without rebooting or
// changing a live host's identity. Only restore old records after stop has
// terminated every test supervisor.
#[test]
fn agent_reboot_recovers_running_and_single_wait_once_without_named_clients() {
    let _guard = test_lock();
    let mut home = Home::new();
    let dir = home.root.join("state/handoff-v1");
    let index = dir.join("index");
    let ticket = home
        .root
        .join("run/sessions/wait/herdr.sock.pty-v1/session");
    let old = "00112233-4455-6677-8899-aabbccddeeff";
    home.start("stopped", true);
    assert!(home
        .run(&["--session", "stopped", "server", "stop"])
        .status
        .success());
    let work = home.start("work", true);
    let wait = home.start("wait", true);
    let output = home.run(&["--session", "wait", "server", "handoff"]);
    assert!(output.status.success(), "{output:?}");
    let mut batch: Value = serde_json::from_slice(&fs::read(&index).unwrap()).unwrap();
    let mut runtime: Value = serde_json::from_slice(&fs::read(&ticket).unwrap()).unwrap();
    let mut markers = Vec::new();
    for item in fs::read_dir(&dir).unwrap() {
        let file = item.unwrap().path();
        if file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("active-")
        {
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
            let mut record: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_ne!(record["name"], "stopped");
            record["boot"] = json!(old);
            markers.push((file, record));
        }
    }
    assert_eq!(markers.len(), 2);
    let output = home.run(&["server", "stop", "--all"]);
    assert!(output.status.success(), "{output:?}");
    for child in &mut home.servers {
        child.wait().unwrap();
    }
    for (file, record) in markers {
        assert!(!file.exists());
        fs::write(file, record.to_string()).unwrap();
    }
    batch["entries"][0]["boot"] = json!(old);
    runtime["recovery"]["boot"] = json!(old);
    fs::write(&index, batch.to_string()).unwrap();
    fs::write(&ticket, runtime.to_string()).unwrap();
    fs::set_permissions(&ticket, fs::Permissions::from_mode(0o600)).unwrap();
    for name in ["work", "wait"] {
        let path = home.root.join(format!("data/sessions/{name}/session.json"));
        let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let pane = saved["workspaces"][0]["tabs"][0]["panes"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        pane["terminal_size"] = json!([31, 97]);
        pane["agent_resume"] = json!({
            "agent": "probe", "source": "probe",
            "argv": ["sh", "-c", format!("stty size >> {name}.resume")]
        });
        // Cold recovery must never replay the original command.
        pane["launch_argv"] = json!(["touch", "replayed"]);
        fs::write(path, saved.to_string()).unwrap();
    }
    let _first = home.launch();
    let _second = home.launch();
    for name in ["work", "wait", "default"] {
        wait_for_api(&home.socket(name), TIMEOUT);
    }
    for name in ["work", "wait"] {
        let marker = home.root.join(format!("{name}.resume"));
        assert_eq!(wait_for_file_contains(&marker, "31 97", TIMEOUT), "31 97\n");
    }
    // Probe the running shells again over the API without attaching a UI.
    for (name, pane) in [("work", &work.0), ("wait", &wait.0)] {
        home.send(name, pane, &format!("stty size > {name}.later"));
        let marker = home.root.join(format!("{name}.later"));
        assert_eq!(wait_for_file_contains(&marker, "31 97", TIMEOUT), "31 97\n");
    }
    assert!(!home.socket("stopped").exists());
    let stopped = home.run(&["server", "stop", "--all"]);
    assert!(stopped.status.success(), "{stopped:?}");
    for name in ["work", "wait"] {
        assert_eq!(
            fs::read_to_string(home.root.join(format!("{name}.resume"))).unwrap(),
            "31 97\n"
        );
    }
    assert!(!home.root.join("replayed").exists());
    let index: Value = serde_json::from_slice(&fs::read(index).unwrap()).unwrap();
    assert_eq!(index["entries"], json!([]));
}

fn expect_rejected_recovery(home: &Home, fault: &str) {
    let mut child = home
        .command()
        .arg("server")
        .env("HERDR_TEST_HANDOFF_IMPORT_FAIL", fault)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    if !support::wait_until(TIMEOUT, Duration::from_millis(25), || {
        child.try_wait().unwrap().is_some()
    }) {
        let _ = child.kill();
        let _ = child.wait();
        panic!("unverified supervisor recovery succeeded");
    }
    assert!(!child.wait().unwrap().success());
}

#[test]
fn deferred_handoff_stale_generation_cannot_claim_or_stop() {
    let _guard = test_lock();
    let mut home = Home::new();
    let pane = home.start("default", true);
    let path = home.root.join("run/herdr.sock.pty-v1/session");
    assert!(home.run(&["server", "handoff"]).status.success());
    let old: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let _client = home.launch();
    home.verify("default", &pane);
    assert!(home.run(&["server", "handoff"]).status.success());
    let current = fs::read(&path).unwrap();
    let mut stale: Value = serde_json::from_slice(&current).unwrap();
    // Keep the new batch identity. Only the authenticated ticket is stale.
    assert_ne!(old["supervisors"], stale["supervisors"]);
    stale["supervisors"] = old["supervisors"].clone();
    fs::write(&path, stale.to_string()).unwrap();
    expect_rejected_recovery(&home, "");
    let stop = home.run(&["server", "stop", "--all"]);
    fs::write(&path, current).unwrap();
    assert!(!stop.status.success(), "{stop:?}");
    assert!(Path::new(&format!("/proc/{}", pane.1)).exists());
    assert!(home.run(&["server", "stop", "--all"]).status.success());
}

#[test]
fn deferred_handoff_crashed_named_session_requires_stop_before_delete() {
    let _guard = test_lock();
    let mut home = Home::new();
    let (_, pid) = home.start("orphan", true);
    let saved = home
        .root
        .join("run/sessions/orphan/herdr.sock.pty-v1/session");
    let data = home.root.join("data/sessions/orphan");
    fs::create_dir_all(&data).unwrap();
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(25),
        || saved.exists()
    ));
    home.servers[0].kill().unwrap();
    home.servers[0].wait().unwrap();
    assert!(!home.run(&["session", "delete", "orphan"]).status.success());
    assert!(data.exists() && Path::new(&format!("/proc/{pid}")).exists());
    let result = home.run(&["server", "stop", "--all"]);
    assert!(result.status.success(), "{result:?}");
    assert!(!saved.exists() && !Path::new(&format!("/proc/{pid}")).exists());
    assert!(home.run(&["session", "delete", "orphan"]).status.success());
}

#[cfg(debug_assertions)]
#[test]
fn deferred_handoff_second_claim_failure_rearms_first_wait_and_retries() {
    let _guard = test_lock();
    let mut home = Home::new();
    let first = home.start("default", true);
    let created = request(
        &home.socket("default"),
        json!({"id":"another","method":"workspace.create",
        "params":{"cwd":home.root,"focus":true}}),
    );
    let second = created["result"]["root_pane"]["pane_id"].as_str().unwrap();
    for (i, pane) in [first.0.as_str(), second].into_iter().enumerate() {
        home.send("default", pane, &format!(
            "echo ready > ready{i}; while [ ! -f go ]; do sleep 0.05; done; head -c 3145728 /dev/zero | tr '\\000' x; echo done > done{i}"
        ));
        wait_for_file_contains(&home.root.join(format!("ready{i}")), "ready", TIMEOUT);
    }
    assert!(home.run(&["server", "handoff"]).status.success());
    let path = home.root.join("run/herdr.sock.pty-v1/session");
    let before: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    expect_rejected_recovery(&home, "second_claim");
    let after: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let changed = before["supervisors"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(id, ticket)| {
            after["supervisors"][id.as_str()]["generation"] != ticket["generation"]
        })
        .count();
    assert_eq!(changed, 1);
    fs::write(home.root.join("go"), "").unwrap();
    for i in 0..2 {
        wait_for_file_contains(&home.root.join(format!("done{i}")), "done", TIMEOUT);
    }
    let _client = home.launch();
    home.verify("default", &first);
}

#[test]
fn deferred_handoff_obsolete_ticket_and_dead_socket_do_not_block_reboot() {
    let _guard = test_lock();
    let home = Home::new();
    let dir = home.root.join("run/herdr.sock.pty-v1");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = dir.join("0123456789abcdef0123456789abcdef");
    drop(UnixListener::bind(&socket).unwrap());
    let record = dir.join("session");
    fs::write(
        &record,
        r#"{"recovery":{"boot":"unknown"},"supervisors":"obsolete"}"#,
    )
    .unwrap();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
    expect_rejected_recovery(&home, "");
    assert!(socket.exists() && record.exists());
    fs::write(
        &record,
        r#"{"recovery":{"boot":"00112233-4455-6677-8899-aabbccddeeff"},"supervisors":"obsolete"}"#,
    )
    .unwrap();
    let _client = home.launch();
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(25),
        || !socket.exists()
    ));
    wait_for_api(&home.socket("default"), TIMEOUT);
}

#[test]
fn deferred_handoff_legacy_checkpoint_requires_authenticated_live_host() {
    let _guard = test_lock();
    let mut home = Home::new();
    let pane = home.start("default", true);
    let path = home.root.join("run/herdr.sock.pty-v1/session");
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(25),
        || path.exists()
    ));
    home.servers[0].kill().unwrap();
    home.servers[0].wait().unwrap();
    let mut legacy: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("recovery");
    let valid = legacy.to_string();
    let ticket = legacy["supervisors"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap();
    ticket["instance"][0] = json!(ticket["instance"][0].as_u64().unwrap() ^ 1);
    fs::write(&path, legacy.to_string()).unwrap();
    expect_rejected_recovery(&home, "");
    fs::write(&path, valid).unwrap();
    let _client = home.launch();
    home.verify("default", &pane);
}

fn discovered(home: &Home) -> Vec<Value> {
    let out = home.run(&["server", "terminals", "--all", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = value["terminals"].as_array().unwrap();
    for row in rows {
        assert!(row.as_object().unwrap().keys().all(|key| matches!(
            key.as_str(),
            "session"
                | "pane_id"
                | "terminal_id"
                | "host_id"
                | "generation"
                | "child_pid"
                | "state"
        )));
    }
    rows.clone()
}

#[cfg(debug_assertions)]
#[test]
fn terminal_launch_registration_recovers_before_first_and_second_checkpoint() {
    let _guard = test_lock();
    for (count, fault) in [
        (1, "before_first_checkpoint"),
        (2, "before_second_checkpoint"),
    ] {
        let mut home = Home::new();
        let api = home.socket("default");
        let dir = home.root.join("run/herdr.sock.pty-v1");
        let server = home
            .command()
            .arg("server")
            .env("HERDR_TEST_HANDOFF_IMPORT_FAIL", fault)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        home.servers.push(server);
        wait_for_api(&api, TIMEOUT);
        for n in 0..count {
            let created = request(
                &api,
                json!({"id":"new","method":"workspace.create",
                "params":{"cwd":home.root,"focus":true}}),
            );
            let pane = created["result"]["root_pane"]["pane_id"].as_str().unwrap();
            home.send(
                "default",
                pane,
                &format!("secret=before-$$; echo $$ > {n}.pid"),
            );
            wait_for_pid_marker(&home.root.join(format!("{n}.pid")), TIMEOUT);
            if count == 2 && n == 0 {
                assert!(support::wait_until(
                    TIMEOUT,
                    Duration::from_millis(25),
                    || dir.join("session").exists()
                ));
            }
        }
        let online = discovered(&home);
        assert_eq!(online.len(), count);
        assert!(online.iter().all(|r| r["state"] == "online"));
        assert_eq!(dir.join("session").exists(), count == 2);
        let launch = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|v| v == "launch"))
            .unwrap();
        assert_eq!(
            fs::metadata(&launch).unwrap().permissions().mode() & 0o077,
            0
        );
        home.servers[0].kill().unwrap();
        home.servers[0].wait().unwrap();
        assert!(support::wait_until(
            TIMEOUT,
            Duration::from_millis(25),
            || {
                let rows = discovered(&home);
                rows.len() == count && rows.iter().all(|r| r["state"] == "waiting")
            }
        ));
        let waiting = discovered(&home);
        assert_eq!(discovered(&home), waiting);
        assert!(launch.exists());
        let _client = home.launch();
        wait_for_api(&api, TIMEOUT);
        let restored = discovered(&home);
        assert_eq!(restored.len(), count);
        for (n, (old, new)) in online.iter().zip(&restored).enumerate() {
            for key in ["terminal_id", "host_id", "pane_id", "child_pid"] {
                assert_eq!(old[key], new[key]);
                assert!(!new[key].is_null());
            }
            assert_eq!(
                new["generation"].as_u64(),
                Some(old["generation"].as_u64().unwrap() + 1)
            );
            let pid = old["child_pid"].as_u64().unwrap();
            home.send(
                "default",
                new["pane_id"].as_str().unwrap(),
                &format!("echo $$:$secret >> {n}.out"),
            );
            assert_eq!(
                wait_for_file_contains(&home.root.join(format!("{n}.out")), "before-", TIMEOUT),
                format!("{pid}:before-{pid}\n")
            );
        }
    }
}

#[test]
fn terminal_discovery_does_not_claim_waiting_or_reused_pid() {
    let _guard = test_lock();
    let mut home = Home::new();
    let original = home.start("default", true);
    let online = discovered(&home);
    assert!(home.run(&["server", "handoff"]).status.success());
    let path = home.root.join("run/herdr.sock.pty-v1/session");
    let saved = fs::read(&path).unwrap();
    let waiting = discovered(&home);
    assert_eq!(waiting[0]["state"], "waiting");
    assert_eq!(waiting[0]["generation"], online[0]["generation"]);
    assert_eq!(waiting[0]["terminal_id"], online[0]["terminal_id"]);
    assert_eq!(discovered(&home), waiting);
    assert_eq!(fs::read(&path).unwrap(), saved);
    let mut wrong: Value = serde_json::from_slice(&saved).unwrap();
    let ticket = wrong["supervisors"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap();
    let host_socket = path.with_file_name(ticket["name"].as_str().unwrap());
    assert!(host_socket.exists());
    ticket["pid"] = json!(std::process::id());
    wrong["panes"][0]["child_pid"] = json!(std::process::id());
    fs::write(&path, wrong.to_string()).unwrap();
    let rejected = discovered(&home);
    fs::write(&path, saved).unwrap();
    assert_eq!(rejected[0]["state"], "unreachable");
    assert_eq!(rejected[0]["child_pid"], Value::Null);
    let _client = home.launch();
    home.verify("default", &original);
    assert!(home.run(&["server", "stop"]).status.success());
    // The server sockets can disappear before the supervisor reaps its
    // children and unlinks its own socket. Discovery must flag that gap.
    let child = PathBuf::from(format!("/proc/{}", original.1));
    assert!(support::wait_until(
        TIMEOUT,
        Duration::from_millis(25),
        || {
            !home.socket("default").exists()
                && !path.exists()
                && !host_socket.exists()
                && !child.exists()
        }
    ));
    let cold = discovered(&home);
    assert_eq!(cold.len(), 1);
    assert_eq!(cold[0]["state"], "snapshot_only");
    assert_eq!(cold[0]["terminal_id"], online[0]["terminal_id"]);
    assert_eq!(cold[0]["host_id"], Value::Null);
}

#[test]
fn terminal_recovery_keeps_detached_host_and_dormant_pane_distinct() {
    let _guard = test_lock();
    let mut home = Home::new();
    let first = home.start("default", true);
    let api = home.socket("default");
    let created = request(
        &api,
        json!({"id":"second","method":"workspace.create",
        "params":{"cwd":home.root,"focus":true}}),
    );
    assert_ok(created);
    let online = discovered(&home);
    assert_eq!(online.len(), 2);
    assert!(home.run(&["server", "handoff"]).status.success());
    let path = home.root.join("run/herdr.sock.pty-v1/session");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    // Model a binding transaction without introducing a background-pool command.
    let ws = &mut saved["snapshot"]["workspaces"][1];
    let panes = ws["tabs"][0]["panes"].as_object().unwrap();
    let key = panes.keys().next().unwrap().clone();
    let terminal = panes.get(&key).unwrap()["terminal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let previous = online
        .iter()
        .find(|r| r["terminal_id"] == terminal)
        .unwrap();
    let dormant = "term_abcdef123";
    let pane = ws["tabs"][0]["panes"]
        .as_object_mut()
        .unwrap()
        .remove(&key)
        .unwrap();
    let mut unavailable = pane;
    unavailable["terminal_id"] = json!(dormant);
    let new_raw = 998877u32;
    ws["tabs"][0]["panes"] = json!({(new_raw.to_string()):unavailable});
    ws["tabs"][0]["layout"] = json!({"Pane":new_raw});
    ws["tabs"][0]["focused"] = json!(new_raw);
    ws["tabs"][0]["root_pane"] = json!(new_raw);
    ws["public_pane_numbers"] = json!({(new_raw.to_string()):1});
    saved["recovery"]["bindings"][&terminal] = Value::Null;
    saved["recovery"]["bindings"][dormant] = json!(new_raw);
    saved["recovery"]["detached"] = json!({(key):[terminal, home.root]});
    saved["recovery"]["dormant"] = json!({(new_raw.to_string()):false});
    fs::write(&path, saved.to_string()).unwrap();
    let waiting = discovered(&home);
    assert!(waiting.iter().any(|r| r["pane_id"].is_null()
        && r["state"] == "waiting"
        && r["host_id"] == previous["host_id"]));
    let _client = home.launch();
    home.verify("default", &first);
    let recovered = discovered(&home);
    assert_eq!(recovered.len(), 3);
    assert!(recovered.iter().any(|r| r["pane_id"].is_null()
        && r["state"] == "online"
        && r["child_pid"] == previous["child_pid"]
        && r["host_id"] == previous["host_id"]));
    assert!(recovered
        .iter()
        .any(|r| r["terminal_id"] == dormant && r["state"] == "snapshot_only"));
    assert!(home.run(&["server", "handoff"]).status.success());
    let again = discovered(&home);
    assert!(again
        .iter()
        .any(|r| r["pane_id"].is_null() && r["host_id"] == previous["host_id"]));
}

#[path = "pool.rs"]
mod pool;

#[path = "callback.rs"]
mod callback;

#[path = "takeover.rs"]
mod takeover;
