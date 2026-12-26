use super::*;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

fn sh_command() -> std::process::Command {
    let mut command = std::process::Command::new("/bin/sh");
    command.arg("-c");
    command
}

fn session() -> Session {
    Session::start(sh_command()).expect("start local /bin/sh control session")
}

fn saved_status(
    ssh: &super::super::RemoteSsh,
    reply: &str,
    saved: bool,
) -> io::Result<super::super::RemoteServerStatus> {
    use super::super::{
        remote_server_status, shell_quote, ManagedSshConfigDirectory, RemoteHerdr, RemotePlatform,
    };
    use std::os::unix::fs::PermissionsExt;

    let dir = ManagedSshConfigDirectory(crate::platform::create_remote_ssh_config_dir("ctl")?);
    let path = dir.0.join("helper");
    let remote = RemoteHerdr::for_platform(RemotePlatform {
        os: "linux",
        arch: "x86_64",
    })
    .with_posix_path(path.to_str().expect("fixture path"));
    let helper = r#"
        case "$*" in
            'status client --json')
                case "$reply" in
                    legacy) echo '{"version":"0050","endpoint_protocol_generation":1}' ;;
                    disabled) echo '{"version":"0050","remote_endpoint_probe_v1":false}' ;;
                    invalid-status) echo '{}' ;;
                    *) echo '{"endpoint_protocol_generation":1,"remote_endpoint_probe_v1":true}' ;;
                esac ;;
            '--session work status server --json')
                echo '{"running":true,"capabilities":{"live_handoff":false,"endpoint_protocol_generation":1,"surface_interest":true,"health_check":true}}' ;;
            '--session work remote-client-bridge --probe-endpoint-v1')
                test "$reply" != unsupported || exit 2
                printf '%s' "$reply" ;;
            *) exit 3 ;;
        esac
    "#;
    let script = format!("#!/bin/sh\nreply={}\n{helper}", shell_quote(reply));
    std::fs::write(&path, script)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    remote_server_status(ssh, &remote, saved)
}

#[test]
fn saved_endpoint_probe_selects_legacy_batch_bridge_only_without_advertisement() {
    use super::super::{shell_quote, write_managed_ssh_config, RemoteSsh};

    let mut ssh = RemoteSsh::new("probe.invalid".into(), false, "work".into());
    let config = write_managed_ssh_config("probe.invalid", None).expect("isolated config");
    let path = &config.options.config_path;
    let marker = path.with_file_name("bridge-attempt");
    let proxy = format!("touch {}; exit 1", shell_quote(&marker.to_string_lossy()));
    std::fs::write(
        path,
        format!(
            "Host *\n  ProxyCommand /bin/sh -c {}\n",
            shell_quote(&proxy)
        ),
    )
    .expect("configure refusing bridge");
    ssh.managed_config = Some(config);
    ssh.single = Some(std::cell::RefCell::new(session()));
    for reply in ["legacy", "disabled"] {
        saved_status(&ssh, reply, true).expect_err("proxy refuses bridge");
        std::fs::remove_file(&marker).expect("legacy helper must use the SSH bridge");
    }
    for reply in ["unsupported", "invalid", "invalid-status"] {
        saved_status(&ssh, reply, true).expect_err("probe must fail closed");
        assert!(!marker.exists(), "unexpected second SSH for {reply}");
    }
}

#[test]
fn saved_endpoint_probe_uses_live_features_and_keeps_the_bridge_child() {
    use super::super::{RemoteServerStatus, RemoteSsh};

    let mut ssh = RemoteSsh::new("test.invalid".into(), false, "work".into());
    let channel = session();
    let pid = channel.child.0.id();
    ssh.single = Some(std::cell::RefCell::new(channel));
    for (missing, surface, health) in [
        ("client_shell.surface.set", false, true),
        ("surface_interest", false, true),
        ("presentation_effects_fence", false, true),
        ("health_check", true, false),
        ("", true, true),
    ] {
        let mut methods = vec!["client_shell.surface.set"];
        let mut capabilities = vec![
            "surface_interest",
            "presentation_effects_fence",
            "health_check",
        ];
        methods.retain(|name| *name != missing);
        capabilities.retain(|name| *name != missing);
        let live = serde_json::json!({
            "session": "work",
            "generation": 1,
            "methods": methods,
            "capabilities": capabilities
        });
        let status = saved_status(&ssh, &live.to_string(), true).expect("probe");
        assert!(matches!(
            status,
            RemoteServerStatus::Running { surface_interest, health_check, .. }
                if surface_interest == surface && health_check == health
        ));
    }
    let channel = ssh
        .single
        .take()
        .expect("authenticated channel")
        .into_inner();
    let mut child = channel.into_bridge("printf first").expect("bridge");
    assert_eq!(child.0.id(), pid);
    let mut first = [0; 5];
    let mut stdout = child.0.stdout.take().expect("bridge stdout");
    stdout.read_exact(&mut first).expect("first bridge frame");
    assert_eq!(&first, b"first");
}

#[test]
fn saved_endpoint_probe_fails_closed_only_when_required() {
    use super::super::{is_ssh_connection_failure, RemoteSsh};

    let mut ssh = RemoteSsh::new("test.invalid".into(), false, "work".into());
    ssh.single = Some(std::cell::RefCell::new(session()));
    saved_status(&ssh, "unsupported", false).expect("ordinary attach skips the probe");
    for reply in [
        "unsupported",
        "invalid",
        r#"{"generation":1,"session":"work","methods":[]}"#,
        r#"{"generation":2,"session":"work","methods":[],"capabilities":[]}"#,
        r#"{"generation":1,"session":"other","methods":[],"capabilities":[]}"#,
    ] {
        let error = saved_status(&ssh, reply, true).expect_err("must stop before install");
        assert!(is_ssh_connection_failure(&error));
    }
}

/// `tempfile` is not a dependency of this project, so an unlinked std file
/// provides the same anonymous, automatically reclaimed payload storage on the
/// Unix-only test target.
fn payload_file(bytes: &[u8]) -> std::fs::File {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "herdr-single-ssh-payload-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("create payload file");
    std::fs::remove_file(&path).expect("unlink payload file");
    file.write_all(bytes).expect("write payload");
    file.seek(SeekFrom::Start(0)).expect("rewind payload");
    file
}

#[test]
fn commands_keep_their_own_output_boundaries() {
    let mut session = session();

    for (script, expected) in [
        ("printf 'first\\n'", &b"first\n"[..]),
        ("printf 'second'", b"second"),
        ("printf 'third\\n'", b"third\n"),
    ] {
        let output = session.execute(script, None).expect("execute command");
        assert!(
            output.status.success(),
            "{script} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, expected, "{script}");
    }

    let empty = session.execute(":", None).expect("execute empty command");
    assert!(empty.status.success());
    assert!(empty.stdout.is_empty());

    let next = session.execute("printf 'next\\n'", None).expect("execute");
    assert_eq!(next.stdout, b"next\n");
}

#[test]
fn commands_cannot_consume_the_control_stream() {
    let mut session = session();

    let read = session
        .execute(
            "if read line; then printf 'read:%s\\n' \"$line\"; else printf 'eof\\n'; fi",
            None,
        )
        .expect("execute stdin probe");
    assert_eq!(read.stdout, b"eof\n");

    let cat = session.execute("cat", None).expect("execute cat");
    assert!(cat.status.success());
    assert!(cat.stdout.is_empty());

    let next = session.execute("printf 'next\\n'", None).expect("execute");
    assert_eq!(next.stdout, b"next\n");
}

#[test]
fn nonzero_status_and_stderr_are_preserved() {
    let mut session = session();

    let failed = session
        .execute("printf 'out'; printf 'err' >&2; exit 7", None)
        .expect("execute failing command");
    assert_eq!(failed.status.code(), Some(7));
    assert_eq!(failed.stdout, b"out");
    assert_eq!(failed.stderr, b"err");

    let next = session.execute("printf 'alive'", None).expect("execute");
    assert!(next.status.success());
    assert_eq!(next.stdout, b"alive");
}

#[test]
fn install_payload_reaches_fd3_exactly() {
    let mut session = session();
    let payload = (0..=255u8)
        .chain([0, b'\n', b'\r', 0x1b])
        .cycle()
        .take(4096)
        .collect::<Vec<_>>();
    let mut file = payload_file(&payload);

    let output = session
        .execute("cat <&3", Some(&mut file))
        .expect("execute install simulation");
    assert!(
        output.status.success(),
        "install simulation failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, payload);

    // The payload must be consumed exactly; the next command may not inherit
    // leftover install bytes as part of its own frame.
    let next = session.execute("printf 'after'", None).expect("execute");
    assert_eq!(next.stdout, b"after");
}

#[test]
fn bridge_keeps_the_first_frame_and_streams_binary() {
    let session = session();
    let mut child = session
        .into_bridge("printf 'first-frame'; exec cat")
        .expect("switch to bridge");
    let mut stdin = child.0.stdin.take().expect("bridge stdin is piped");
    let mut stdout = child.0.stdout.take().expect("bridge stdout is piped");

    // The remote side may already have emitted this before the local reader
    // starts; the handoff must not lose it.
    let mut first = [0_u8; 11];
    stdout.read_exact(&mut first).expect("first bridge frame");
    assert_eq!(&first, b"first-frame");

    let payload = (0..=255u8).chain([b'\n', 0, b'\r']).collect::<Vec<_>>();
    stdin.write_all(&payload).expect("write bridge input");
    stdin.flush().expect("flush bridge input");
    let mut echoed = vec![0_u8; payload.len()];
    stdout.read_exact(&mut echoed).expect("read bridge echo");
    assert_eq!(echoed, payload);

    drop(stdin);
    let mut rest = Vec::new();
    stdout.read_to_end(&mut rest).expect("drain bridge output");
    assert!(
        rest.is_empty(),
        "unexpected trailing bridge bytes: {rest:?}"
    );
}

#[test]
fn malformed_or_truncated_results_do_not_become_discovery_misses() {
    for frame in [
        "result 0 1 0\n",
        "result 0 1 1\nx",
        "result 256 0 0\n",
        "result 0 16777216 1\n",
        "result 0 0 0",
        "result 0 0 0 extra\n",
    ] {
        assert!(read_result(frame.as_bytes()).is_err(), "{frame:?}");
    }
}

#[test]
fn expired_exchange_retires_the_child_and_prevents_reuse() {
    let mut session = Session {
        windows_arch: None,
        child: OwnedSshChild(
            Command::new("cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("start cat"),
        ),
    };
    let error = session
        .exchange(Duration::from_millis(100), |_, output| {
            output.read_exact(&mut [0])
        })
        .expect_err("no data on idle pipe");
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(session.execute("true", None).is_err());
    assert!(!session.child.0.wait().expect("reap child").success());
}

#[test]
fn bootstrap_fits_cmd_and_keeps_the_posix_branch_quoted_on_windows() {
    let command = bootstrap_command();
    assert!(command.encode_utf16().count() < 8000);
    let parts: Vec<_> = command.split('"').collect();
    assert_eq!(parts.len(), 3);
    assert!(!parts[1].contains(['$', '`']));
    assert_eq!(parts[2].matches('&').count(), 1);
}

#[test]
fn early_ssh_exit_is_not_an_installation_or_password_error() {
    let mut command = sh_command();
    command.arg("exit 255");
    let Err(error) = Session::start(command) else {
        panic!("the transport did not start");
    };
    assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
    assert!(error.to_string().contains("SSH exit 255"));
}
