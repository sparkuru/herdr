#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};

// No real SSH connection or server is started. Stop at startup after recording setup actions.
const SSH: &str = r#"#!/bin/sh
for arg do
    last=$arg
    if [ "$arg" = 'StrictHostKeyChecking=yes' ]; then strict_host_key_check=yes; fi
done
if [ "$FAKE_INSTALLED" = unreachable ]; then echo "Connection refused" >&2; exit 255; fi
case "$last" in
    *'exec /bin/sh -c '*'powershell.exe'*)
        echo single >>"$FAKE_ROOT/command-order"
        printf 'herdr-posix-ready:1\n'
        while read -r op size body; do
            [ "$op" = run ] && [ "$size" = 0 ] || exit 1
            # Reuse the same fake host responses for each framed setup request.
            # Strip the old per-command preamble and retain binary output.
            printf '%s' "$body" | base64 -d | "$0" >"$FAKE_ROOT/reply" 2>"$FAKE_ROOT/err"
            code=$?
            tail -n +3 "$FAKE_ROOT/reply" >"$FAKE_ROOT/out"
            printf 'result %s %s %s\n' "$code" "$(wc -c <"$FAKE_ROOT/out")" "$(wc -c <"$FAKE_ROOT/err")"
            cat "$FAKE_ROOT/out" "$FAKE_ROOT/err"
        done
        exit 0 ;;
esac
case "$*" in
    *powershell.exe*) echo windows >>"$FAKE_ROOT/command-order" ;;
    *'/bin/sh -s'*) echo posix-probe >>"$FAKE_ROOT/command-order" ;;
esac
if [ "$FAKE_STRICT_HOST_KEY_FAILURE" = yes ] && [ "$strict_host_key_check" = yes ]; then
    echo 'No RSA host key is known for fake-host and you have requested strict checking.' >&2
    echo 'Host key verification failed.' >&2
    exit 255
fi
case "$*" in
    *powershell.exe*)
        if [ "$FAKE_WINDOWS_TRANSPORT_FAILURE" = yes ]; then echo 'ssh: connect to host fake-host port 22: Connection refused' >&2; exit 255; fi
        if [ "$FAKE_WINDOWS" = yes ]; then printf '\n%s\n%s\n' 'herdr-remote-output-ready:1' 'herdr-windows:AMD64'; exit 0; fi
        exit 1 ;;
esac
if [ "$last" = 'command -v herdr' ]; then
    if [ "$FAKE_INSTALLED" != missing ]; then echo /home/remote/.local/bin/herdr; fi
    exit 0
fi
case "$last" in
    'tee '*) cat >/dev/null; exit 0 ;;
esac
case "$last" in
    *'base64 --decode'*)
        encoded=${last#*echo }
        encoded=${encoded%% |*}
        decoded=$(printf '%s' "$encoded" | base64 -d 2>/dev/null)
        case "$decoded" in
            *'installation record'*)
                cat >/dev/null
                echo install >>"$FAKE_ROOT/actions"
                touch "$FAKE_ROOT/installed"
                printf '\n%s\n%s\000' 'herdr-remote-output-ready:1' "$FAKE_INSTALL_PATH"
                exit 0 ;;
        esac ;;
esac
case "$last" in
    *'herdr-remote-output-ready:1'*) script=$last ;;
    *) script=$(cat) ;;
esac
printf '\n%s\n' 'herdr-remote-output-ready:1'
case "$script" in
    *'$(hostname)'*)
        printf '%s\000%s\000%s\000%s\000' fake-host remote-user "$FAKE_INSTALL_PATH" "$FAKE_VERSION" ;;
    *'uname -s'*) echo platform >>"$FAKE_ROOT/probes"; uname -s; uname -m ;;
    *'version='*)
        echo candidates >>"$FAKE_ROOT/probes"
        if [ "$FAKE_INSTALLED" != missing ]; then echo /home/remote/.local/bin/herdr; fi ;;
    *'status --json'*)
        printf '%s\n' "$script" >>"$FAKE_ROOT/status-query"
        printf '%s\n' "$FAKE_STATUS" ;;
    *'status client --json'*)
        if [ "$FAKE_INSTALLED" = new ] || [ -f "$FAKE_ROOT/installed" ]; then
            printf '%s\n' "$FAKE_CLIENT_STATUS"
        else
            echo '{"version":"0.8.2","protocol":20}'
        fi ;;
    *'status server --json'*)
        if [ -f "$FAKE_ROOT/stopped" ]; then
            echo '{"running":false}'
        elif [ -n "$FAKE_SERVER_STATUS" ]; then
            printf '%s\n' "$FAKE_SERVER_STATUS"
        elif [ "$FAKE_STRICT_HOST_KEY_FAILURE" = yes ]; then
            echo '{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"detached_server_daemon":true,"endpoint_protocol_generation":1,"surface_interest":true,"health_check":true}}'
        else
            echo '{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"detached_server_daemon":true}}'
        fi ;;
    *'server live-handoff'*) echo handoff >>"$FAKE_ROOT/actions"; exit 1 ;;
    *'server stop'*) echo stop >>"$FAKE_ROOT/actions"; touch "$FAKE_ROOT/stopped" ;;
    *'session list --json'*)
        echo sessions >>"$FAKE_ROOT/probes"
        if [ "$FAKE_SESSIONS" = failed ]; then echo 'session query denied' >&2; exit 1; fi
        printf '%s\n' "$FAKE_SESSIONS" ;;
    *'remote-client-bridge'*)
        printf '%s\n' "$script" >"$FAKE_ROOT/start-command"
        echo start >>"$FAKE_ROOT/actions"; echo 'test startup failure' >&2; exit 1 ;;
    *'mkdir -p'*) printf '/fake/tmp\000/fake/herdr\000' ;;
    *'chmod 755'*) echo install >>"$FAKE_ROOT/actions"; touch "$FAKE_ROOT/installed" ;;
    *'command -v herdr'*) if [ "$FAKE_INSTALLED" != missing ]; then echo /home/remote/.local/bin/herdr; fi ;;
    *'test -x '*) exit 1 ;;
    *) echo "unexpected fake SSH script: $script" >&2; exit 1 ;;
esac
"#;

struct SetupResult {
    output: String,
    actions: String,
    prompts: usize,
    success: bool,
    probes: String,
    command_order: String,
    start_command: String,
}

#[derive(Default)]
struct SetupOptions<'a> {
    sessions: Option<&'a str>,
    selection: &'a [u8],
    explicit_session: Option<&'a str>,
    server_status: Option<&'a str>,
    noninteractive: bool,
    windows: bool,
    windows_transport_failure: bool,
}

fn setup(installed: &str, answer: &str, handoff: bool) -> SetupResult {
    setup_with_strict_host_key_failure(installed, answer, handoff, false)
}

fn setup_with_strict_host_key_failure(
    installed: &str,
    answer: &str,
    handoff: bool,
    strict_host_key_failure: bool,
) -> SetupResult {
    setup_options(
        installed,
        answer,
        handoff,
        strict_host_key_failure,
        SetupOptions::default(),
    )
}

fn setup_options(
    installed: &str,
    answer: &str,
    handoff: bool,
    strict_host_key_failure: bool,
    options: SetupOptions<'_>,
) -> SetupResult {
    let root = std::path::PathBuf::from(format!(
        "/var/tmp/herdr-machine-setup-{}-{}-{}-{}-{}-{}",
        std::process::id(),
        installed,
        answer.trim().is_empty(),
        handoff,
        strict_host_key_failure,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let app = if cfg!(debug_assertions) {
        "herdr-dev"
    } else {
        "herdr"
    };
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("config").join(app)).unwrap();
    fs::write(root.join("bin/ssh"), SSH).unwrap();
    fs::set_permissions(root.join("bin/ssh"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        root.join("config").join(app).join("config.toml"),
        "onboarding = false\n[remote]\nmanage_ssh_config = false\n",
    )
    .unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_herdr"))
        .args(["status", "client", "--json"])
        .output()
        .unwrap();
    assert!(status.status.success());

    let pair = native_pty_system().openpty(PtySize::default()).unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_herdr"));
    if handoff {
        command.env_remove("HERDR_REMOTE_POSIX_SINGLE_SSH");
        command.args(["--remote", "fake-host", "--handoff"]);
    } else {
        command.args(["machine", "add", "fake-host", "--label", "VPS"]);
        if let Some(session) = options.explicit_session {
            command.args(["--remote-session", session]);
        }
    }
    command.env(
        "PATH",
        format!("{}:/usr/bin:/bin", root.join("bin").display()),
    );
    command.env("HOME", &root);
    command.env("XDG_CONFIG_HOME", root.join("config"));
    command.env("XDG_STATE_HOME", root.join("state"));
    command.env("XDG_RUNTIME_DIR", &root);
    command.env("FAKE_ROOT", &root);
    command.env("FAKE_INSTALLED", installed);
    command.env(
        "FAKE_SESSIONS",
        options
            .sessions
            .unwrap_or(r#"{"sessions":[{"name":"default","running":true}]}"#),
    );
    command.env(
        "FAKE_STRICT_HOST_KEY_FAILURE",
        if strict_host_key_failure { "yes" } else { "no" },
    );
    command.env(
        "FAKE_SERVER_STATUS",
        options.server_status.unwrap_or_default(),
    );
    command.env("FAKE_WINDOWS", if options.windows { "yes" } else { "no" });
    let fake_version = serde_json::from_slice::<serde_json::Value>(&status.stdout)
        .ok()
        .and_then(|value| value["version"].as_str().map(str::to_owned))
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
    command.env("FAKE_VERSION", &fake_version);
    command.env(
        "FAKE_INSTALL_PATH",
        format!("/home/remote/.herdr/packages/installed/{fake_version}/herdr"),
    );
    command.env(
        "FAKE_WINDOWS_TRANSPORT_FAILURE",
        if options.windows_transport_failure {
            "yes"
        } else {
            "no"
        },
    );
    command.env(
        "FAKE_CLIENT_STATUS",
        String::from_utf8(status.stdout).unwrap(),
    );
    for name in [
        "HERDR_ENV",
        "HERDR_SESSION",
        "HERDR_SOCKET_PATH",
        "HERDR_CLIENT_SOCKET_PATH",
        "HERDR_REMOTE_BINARY",
        "HERDR_CONFIG_PATH",
    ] {
        command.env_remove(name);
    }
    if options.noninteractive {
        // A redirected stdin makes machine add non-interactive while retaining
        // the same isolated SSH fixture and captured terminal diagnostics.
        let mut shell = CommandBuilder::new("/bin/sh");
        shell.args(["-c", "exec \"$@\" </dev/null", "sh"]);
        shell.args(command.get_argv());
        shell.env_clear();
        for (key, value) in command.iter_full_env_as_str() {
            shell.env(key, value);
        }
        command = shell;
    }
    let mut child = pair.slave.spawn_command(command).unwrap();
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().unwrap();
    let mut writer = pair.master.take_writer().unwrap();
    let (tx, rx) = mpsc::channel();
    let reading = std::thread::spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(len) = reader.read(&mut buffer) {
            if len == 0 || tx.send(buffer[..len].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut output = String::new();
    let mut prompts = 0;
    let mut answers = answer.lines();
    let mut timed_out = false;
    let mut picked = false;
    loop {
        match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(bytes) => {
                output.push_str(&String::from_utf8_lossy(&bytes));
                if !picked && output.contains("Esc cancel") {
                    writer.write_all(options.selection).unwrap();
                    writer.flush().unwrap();
                    picked = true;
                }
                let count = output.matches("[y/N]").count() + output.matches("[Y/n]").count();
                if count > prompts {
                    let response = answers
                        .next()
                        .map(|line| format!("{line}\n"))
                        .unwrap_or_else(|| "n\n".to_string());
                    writer.write_all(response.as_bytes()).unwrap();
                    writer.flush().unwrap();
                    prompts = count;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timed_out = true;
                child.kill().unwrap();
                break;
            }
        }
    }
    let status = child.wait().unwrap();
    drop(writer);
    drop(pair.master);
    reading.join().unwrap();
    let actions = fs::read_to_string(root.join("actions")).unwrap_or_default();
    let probes = fs::read_to_string(root.join("probes")).unwrap_or_default();
    let command_order = fs::read_to_string(root.join("command-order")).unwrap_or_default();
    let start_command = fs::read_to_string(root.join("start-command")).unwrap_or_default();
    // Every scenario either cancels or reaches the intentionally failed startup.
    let saved = root
        .join("state")
        .join(app)
        .join("client/endpoints.json")
        .exists();
    fs::remove_dir_all(root).unwrap();
    assert!(
        !saved,
        "failed or cancelled setup saved the machine: {output}"
    );
    assert!(!timed_out, "setup timed out: {output}");
    SetupResult {
        output,
        actions,
        prompts,
        success: status.success(),
        probes,
        command_order,
        start_command,
    }
}

#[test]
fn remote_status_is_read_only_and_uses_the_requested_session() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("herdr-status-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("ssh"), SSH).unwrap();
    fs::set_permissions(root.join("ssh"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        root.join("config.toml"),
        "[remote]\nmanage_ssh_config = false\n",
    )
    .unwrap();

    let query = |installed: &str, status: &str, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_herdr"))
            .args(["--remote", "fake-host", "--session", "studio", "status"])
            .args(extra)
            .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
            .env("HOME", &root)
            .env("HERDR_CONFIG_PATH", root.join("config.toml"))
            .env("FAKE_ROOT", &root)
            .env("FAKE_INSTALLED", installed)
            .env("FAKE_STATUS", status)
            .output()
            .unwrap()
    };
    assert_eq!(query("new", "", &["client"]).status.code(), Some(2));
    assert_eq!(query("new", "", &["--handoff"]).status.code(), Some(2));
    assert!(!root.join("probes").exists());

    let unreachable = query("unreachable", "", &["--json"]);
    assert!(!unreachable.status.success());
    let error: serde_json::Value = serde_json::from_slice(&unreachable.stdout).unwrap();
    assert!(error["error"]
        .as_str()
        .unwrap()
        .contains("Connection refused"));
    assert!(error.get("server").is_none());

    let missing = query("missing", "", &["--json"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stdout).contains("Herdr not found"));
    assert!(!root.join("status-query").exists());

    let stopped = query(
        "new",
        r#"{"client":{"version":"0.8.1"},"server":{"running":false}}"#,
        &["--json"],
    );
    assert!(stopped.status.success(), "{stopped:?}");
    let json: serde_json::Value = serde_json::from_slice(&stopped.stdout).unwrap();
    assert_eq!(json["target"]["host"], "fake-host");
    assert_eq!(json["target"]["compatible"], false);
    assert_eq!(json["server"]["running"], false);
    assert_eq!(json["server"]["session"], "studio");
    assert_eq!(
        json["server"]["live_handoff_readiness"],
        serde_json::json!({
            "state": "unknown",
            "reason": "server_not_running"
        })
    );
    let files = &json["extensions"][0]["children"][0];
    assert_eq!(files["name"], "files");
    assert_eq!(files["status"], "unknown");
    assert_eq!(files["reason"], "server not running");
    assert!(fs::read_to_string(root.join("status-query"))
        .unwrap()
        .contains("--session studio status --json"));

    let live = query(
        "new",
        r#"{"client":{"version":"0.9.5","endpoint_protocol_generation":1},"server":{"running":true,"version":"test","capabilities":{"live_handoff":false,"endpoint_protocol_generation":1,"workspace_files":{"files":true,"preview":true,"git":true,"search":false}}}}"#,
        &[],
    );
    assert!(live.status.success(), "{live:?}");
    let text = String::from_utf8_lossy(&live.stdout);
    assert!(text.contains("✓ files\n"), "{text}");
    assert!(text.contains("✗ search  requires rg on target"), "{text}");
    assert!(
        text.contains("? image  server did not report image preview"),
        "{text}"
    );
    assert!(text.contains("live_handoff: no\n"), "{text}");
    assert!(text.contains("live_handoff_preflight: no\n"), "{text}");
    assert!(text.contains("live_handoff_mixed: no\n"), "{text}");
    assert!(
        text.contains(
            "live_handoff_readiness: unknown (unsupported: live handoff readiness could not be confirmed)\n"
        ),
        "{text}"
    );
    assert!(!text.contains('\x1b'));
    assert!(!text.contains("workspace_files:"));

    let blocked_status = r#"{"client":{"version":"0.9.5","endpoint_protocol_generation":1},"server":{"running":true,"version":"test","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"live_handoff_mixed_v1":true,"endpoint_protocol_generation":1,"workspace_files":{"files":true,"preview":true,"git":true,"search":false}},"live_handoff_readiness":{"state":"blocked","reason":"background_pool"}}}"#;
    let blocked = query("new", blocked_status, &["--json"]);
    assert!(blocked.status.success(), "{blocked:?}");
    let json: serde_json::Value = serde_json::from_slice(&blocked.stdout).unwrap();
    assert_eq!(
        json["server"]["live_handoff_readiness"],
        serde_json::json!({
            "state": "blocked",
            "reason": "background_pool"
        })
    );
    assert_eq!(
        json["server"]["capabilities"]["live_handoff_preflight_v1"],
        true
    );
    assert_eq!(json["server"]["capabilities"]["live_handoff"], true);
    assert_eq!(
        json["server"]["capabilities"]["live_handoff_mixed_v1"],
        true
    );
    let text = query("new", blocked_status, &[]);
    assert!(text.status.success(), "{text:?}");
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("live_handoff: yes\n"), "{text}");
    assert!(text.contains("live_handoff_preflight: yes\n"), "{text}");
    assert!(text.contains("live_handoff_mixed: yes\n"), "{text}");
    assert!(
        text.contains(
            "live_handoff_readiness: blocked (background_pool: live handoff cannot proceed for this session)\n"
        ),
        "{text}"
    );

    assert!(!root.join("actions").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn machine_add_accepts_help_argument_order() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "herdr-machine-add-order-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let app = if cfg!(debug_assertions) {
        "herdr-dev"
    } else {
        "herdr"
    };
    fs::create_dir_all(root.join("config").join(app)).unwrap();
    fs::write(
        root.join("config").join(app).join("config.toml"),
        "onboarding = false\n[remote]\nmanage_ssh_config = false\n",
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_herdr"));
    command.args(["machine", "add", "--label", "coder", "workstation.coder"]);
    // Reach remote preparation, but never execute SSH or start a server.
    command.env("PATH", root.join("no-executables"));
    command.env("HOME", &root);
    command.env("XDG_CONFIG_HOME", root.join("config"));
    command.env("XDG_STATE_HOME", root.join("state"));
    command.env("XDG_RUNTIME_DIR", &root);
    for name in [
        "HERDR_ENV",
        "HERDR_SESSION",
        "HERDR_SOCKET_PATH",
        "HERDR_CLIENT_SOCKET_PATH",
        "HERDR_REMOTE_BINARY",
        "HERDR_CONFIG_PATH",
    ] {
        command.env_remove(name);
    }
    let output = command.output().unwrap();
    let saved = root
        .join("state")
        .join(app)
        .join("client/endpoints.json")
        .exists();
    fs::remove_dir_all(root).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("machine was not saved"), "{stderr}");
    assert!(!saved, "failed preparation must not save a machine");
}

#[test]
fn machine_add_fresh_host_offers_installation_and_cancellation_saves_nothing() {
    let result = setup("missing", "n\n", false);
    assert_eq!(result.probes, "platform\ncandidates\n", "{}", result.output);
    assert_eq!(result.prompts, 1, "{}", result.output);
    assert!(
        result.output.contains("installation cancelled"),
        "{}",
        result.output
    );
    assert!(result.actions.is_empty(), "{}", result.output);
}

#[test]
fn machine_setup_accepts_a_native_windows_probe_without_a_posix_probe() {
    // A successful Windows probe must short-circuit so a native Windows host
    // never falls through to the POSIX `/bin/sh` probe.
    let result = setup_options(
        "new",
        "n\n",
        false,
        false,
        SetupOptions {
            windows: true,
            ..Default::default()
        },
    );
    let order: Vec<&str> = result.command_order.lines().collect();
    assert_eq!(order.first().copied(), Some("windows"), "{}", result.output);
    assert!(!order.contains(&"posix-probe"), "{}", result.output);
    assert!(!result.success, "{}", result.output);
    assert_eq!(result.prompts, 0, "{}", result.output);
    assert!(result.actions.is_empty(), "{}", result.output);
    assert!(
        result.output.contains("HERDR_REMOTE_BINARY")
            && result.output.contains("Windows fork ZIP")
            && result.output.contains("ConPTY"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_windows_transport_failure_is_not_retried() {
    let result = setup_options(
        "new",
        "",
        false,
        false,
        SetupOptions {
            windows_transport_failure: true,
            ..Default::default()
        },
    );
    assert!(!result.success, "{}", result.output);
    assert_eq!(result.prompts, 0, "{}", result.output);
    assert!(result.actions.is_empty(), "{}", result.output);
    assert_eq!(result.command_order, "windows\n", "{}", result.output);
    assert!(
        result.output.contains("Connection refused"),
        "{}",
        result.output
    );
}

#[test]
fn machine_add_discovers_sessions_once_and_prepares_the_selected_session() {
    for (sessions, selection, expected) in [
        (r#"{"sessions":[]}"#, &b""[..], "default"),
        (
            r#"{"extra":1,"sessions":[{"name":"stopped","running":false},{"name":"bad/name","running":true},{"name":"agents","running":true,"future":true}]}"#,
            &b""[..],
            "agents",
        ),
        (
            r#"{"sessions":[{"name":"default","running":true},{"name":"agents","running":true}]}"#,
            &b"\x1b[B\r"[..],
            "agents",
        ),
    ] {
        let result = setup_options(
            "new",
            "y\n",
            false,
            false,
            SetupOptions {
                sessions: Some(sessions),
                selection,
                ..Default::default()
            },
        );
        assert_eq!(
            result.probes, "platform\ncandidates\nsessions\n",
            "{}",
            result.output
        );
        assert_eq!(result.actions, "stop\nstart\n", "{}", result.output);
        if expected == "default" {
            assert!(
                !result.start_command.contains("--session"),
                "{}",
                result.start_command
            );
        } else {
            assert!(
                result.start_command.contains("--session agents"),
                "{}",
                result.start_command
            );
        }
        if !selection.is_empty() {
            let picker = result
                .output
                .split("Running sessions on fake-host:")
                .nth(1)
                .unwrap();
            assert!(
                picker.starts_with("\r\n"),
                "picker did not return to column zero: {picker:?}"
            );
            assert!(picker.contains("default\u{1b}[0m\r\n"), "{picker:?}");
            assert!(picker.contains("  agents\r\n"), "{picker:?}");
        }
    }
}

#[test]
fn machine_add_failed_discovery_and_cancel_never_prepare_or_save() {
    for (sessions, selection, expected) in [
        ("failed", &b""[..], "session query denied"),
        ("not json", &b""[..], "--remote-session"),
        (
            r#"{"sessions":[{"name":"agents"}]}"#,
            &b""[..],
            "--remote-session",
        ),
        (
            r#"{"sessions":[{"name":"default","running":true},{"name":"agents","running":true}]}"#,
            &b"\x1b"[..],
            "selection cancelled",
        ),
    ] {
        let result = setup_options(
            "new",
            "y\n",
            false,
            false,
            SetupOptions {
                sessions: Some(sessions),
                selection,
                ..Default::default()
            },
        );
        assert!(!result.success, "{}", result.output);
        assert!(result.actions.is_empty(), "{}", result.output);
        assert!(result.output.contains(expected), "{}", result.output);
        assert!(
            result.output.contains("machine was not saved"),
            "{}",
            result.output
        );
    }
}

#[test]
fn machine_add_skips_discovery_for_scripts_and_explicit_sessions() {
    for (noninteractive, explicit_session) in [
        (true, None),
        (true, Some("agents")),
        (false, Some("agents")),
    ] {
        let result = setup_options(
            "new",
            "y\n",
            false,
            false,
            SetupOptions {
                noninteractive,
                explicit_session,
                sessions: Some("failed"),
                ..Default::default()
            },
        );
        assert_eq!(result.probes, "platform\ncandidates\n", "{}", result.output);
        assert!(
            result.output.contains(if explicit_session.is_some() {
                "session agents"
            } else {
                "session default"
            }),
            "{}",
            result.output
        );
        if noninteractive {
            assert!(result.actions.is_empty(), "{}", result.output);
        } else {
            assert_eq!(result.actions, "stop\nstart\n", "{}", result.output);
        }
    }
}

#[test]
fn machine_add_reports_strict_host_key_failure() {
    let result = setup_with_strict_host_key_failure("new", "", false, true);
    assert!(!result.success, "{}", result.output);
    assert_eq!(result.prompts, 0, "{}", result.output);
    assert!(result.actions.is_empty(), "{}", result.output);
    assert!(
        result.output.contains("Host key verification failed"),
        "{}",
        result.output
    );
    assert!(
        result
            .output
            .contains("saved machines use strict host-key checking"),
        "{}",
        result.output
    );
    assert!(
        !result.output.contains("lost connection to server"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_old_install_requires_separate_stop_and_upload_approval() {
    let result = setup("old", "y\ny\n", false);
    assert_eq!(result.prompts, 2, "{}", result.output);
    assert!(
        result
            .output
            .contains("This stops active remote pane processes"),
        "{}",
        result.output
    );
    assert_eq!(
        result.actions, "install\nstop\nstart\n",
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_old_install_enter_cancels_without_remote_changes() {
    let result = setup("old", "\n", false);
    assert!(result.actions.is_empty(), "{}", result.output);
    assert!(
        result.output.contains("machine was not saved"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_refusing_upload_after_stop_approval_does_nothing() {
    let result = setup("old", "y\nn\n", false);
    assert_eq!(result.prompts, 2, "{}", result.output);
    assert!(result.actions.is_empty(), "{}", result.output);
    assert!(
        result
            .output
            .contains("remote herdr installation cancelled"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_new_install_old_server_enter_does_not_stop_or_handoff() {
    let result = setup("new", "\n", false);
    assert!(result.actions.is_empty(), "{}", result.output);
    assert!(
        result
            .output
            .contains("This stops active remote pane processes"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_new_install_old_server_approval_stops_then_starts_without_installing() {
    let result = setup("new", "y\n", false);
    assert_eq!(result.prompts, 1, "{}", result.output);
    assert_eq!(result.actions, "stop\nstart\n", "{}", result.output);
    assert!(
        result
            .output
            .contains("This stops active remote pane processes"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_update_without_handoff_keeps_stop_approval_for_ready_server() {
    let server_status = r#"{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"detached_server_daemon":true},"live_handoff_readiness":{"state":"ready","reason":null}}"#;
    let result = setup_options(
        "new",
        "y\n",
        false,
        false,
        SetupOptions {
            server_status: Some(server_status),
            ..Default::default()
        },
    );
    assert_eq!(result.prompts, 1, "{}", result.output);
    assert_eq!(result.actions, "stop\nstart\n", "{}", result.output);
    assert!(
        result
            .output
            .contains("This stops active remote pane processes"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_explicit_handoff_old_server_unknown_readiness_does_not_attempt_or_stop() {
    let result = setup("new", "y\n", true);
    assert!(!result.success, "{}", result.output);
    assert_eq!(result.prompts, 0, "{}", result.output);
    assert!(result.actions.is_empty(), "{}", result.output);
    assert_eq!(result.command_order, "single\n", "{}", result.output);
    assert!(
        result
            .output
            .contains("does not support live handoff preflight"),
        "{}",
        result.output
    );
    assert!(
        result
            .output
            .contains("was left untouched and was not stopped"),
        "{}",
        result.output
    );
    assert!(
        !result
            .output
            .contains("This stops active remote pane processes"),
        "{}",
        result.output
    );
    assert!(
        !result
            .output
            .contains("falling back to remote server restart"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_explicit_handoff_blocked_session_reports_reason_without_stop() {
    let server_status = r#"{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"detached_server_daemon":true},"live_handoff_readiness":{"state":"blocked","reason":"mixed_pty_ownership"}}"#;
    let result = setup_options(
        "new",
        "y\n",
        true,
        false,
        SetupOptions {
            server_status: Some(server_status),
            ..Default::default()
        },
    );
    assert!(!result.success, "{}", result.output);
    assert_eq!(result.prompts, 0, "{}", result.output);
    assert!(result.actions.is_empty(), "{}", result.output);
    assert_eq!(result.command_order, "single\n", "{}", result.output);
    assert!(
        result
            .output
            .contains("live handoff is blocked (mixed_pty_ownership)"),
        "{}",
        result.output
    );
    assert!(
        result
            .output
            .contains("was left untouched and was not stopped"),
        "{}",
        result.output
    );
    assert!(
        !result
            .output
            .contains("This stops active remote pane processes"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_explicit_handoff_mixed_capability_attempts_handoff_without_stop_fallback() {
    let server_status = r#"{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"live_handoff_mixed_v1":true,"detached_server_daemon":true},"live_handoff_readiness":{"state":"unknown","reason":"target_unconfirmed"}}"#;
    let result = setup_options(
        "new",
        "y\ny\n",
        true,
        false,
        SetupOptions {
            server_status: Some(server_status),
            ..Default::default()
        },
    );
    assert!(!result.success, "{}", result.output);
    assert_eq!(result.prompts, 0, "{}", result.output);
    assert_eq!(result.actions, "handoff\n", "{}", result.output);
    assert_eq!(result.command_order, "single\n", "{}", result.output);
    assert!(
        result.output.contains("remote live handoff failed"),
        "{}",
        result.output
    );
    assert!(
        result.output.contains("no stop request was sent afterward"),
        "{}",
        result.output
    );
    assert!(
        !result
            .output
            .contains("This stops active remote pane processes"),
        "{}",
        result.output
    );
}

#[test]
fn machine_setup_explicit_handoff_mixed_capability_keeps_other_blockers_and_old_endpoint_safe() {
    for server_status in [
        r#"{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"live_handoff_mixed_v1":true,"detached_server_daemon":true},"live_handoff_readiness":{"state":"blocked","reason":"mixed_pty_ownership"}}"#,
        r#"{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"live_handoff_mixed_v1":true,"detached_server_daemon":true},"live_handoff_readiness":{"state":"blocked","reason":"background_pool"}}"#,
        r#"{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"detached_server_daemon":true},"live_handoff_readiness":{"state":"unknown","reason":"target_unconfirmed"}}"#,
        r#"{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"live_handoff_mixed_v1":true,"detached_server_daemon":true},"live_handoff_readiness":{"state":"unknown","reason":"query_failed"}}"#,
        r#"{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"live_handoff_mixed_v1":true,"detached_server_daemon":true},"live_handoff_readiness":{"state":"unknown","reason":null}}"#,
    ] {
        let result = setup_options(
            "new",
            "y\n",
            true,
            false,
            SetupOptions {
                server_status: Some(server_status),
                ..Default::default()
            },
        );
        assert!(!result.success, "{}", result.output);
        assert_eq!(result.prompts, 0, "{}", result.output);
        assert!(result.actions.is_empty(), "{}", result.output);
        assert_eq!(result.command_order, "single\n", "{}", result.output);
        assert!(
            result
                .output
                .contains("was left untouched and was not stopped"),
            "{}",
            result.output
        );
        assert!(
            !result
                .output
                .contains("This stops active remote pane processes"),
            "{}",
            result.output
        );
    }
}

#[test]
fn machine_setup_explicit_handoff_ready_server_failure_never_stops_even_with_yes() {
    let server_status = r#"{"running":true,"version":"0.8.2","capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"detached_server_daemon":true},"live_handoff_readiness":{"state":"ready","reason":null}}"#;
    let result = setup_options(
        "new",
        "y\ny\n",
        true,
        false,
        SetupOptions {
            server_status: Some(server_status),
            ..Default::default()
        },
    );
    assert!(!result.success, "{}", result.output);
    assert_eq!(result.prompts, 0, "{}", result.output);
    assert_eq!(result.actions, "handoff\n", "{}", result.output);
    assert_eq!(result.command_order, "single\n", "{}", result.output);
    assert!(
        result.output.contains("remote live handoff failed"),
        "{}",
        result.output
    );
    assert!(
        result.output.contains("no stop request was sent afterward"),
        "{}",
        result.output
    );
    assert!(
        result
            .output
            .contains("Check `herdr --remote fake-host status`"),
        "{}",
        result.output
    );
    assert!(
        !result
            .output
            .contains("This stops active remote pane processes"),
        "{}",
        result.output
    );
    assert!(
        !result
            .output
            .contains("falling back to remote server restart"),
        "{}",
        result.output
    );
}
