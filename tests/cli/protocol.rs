use super::harness::*;

fn read_fake_request(stream: &mut UnixStream) -> serde_json::Value {
    let mut line = String::new();
    BufReader::new(stream.try_clone().unwrap())
        .read_line(&mut line)
        .unwrap();
    serde_json::from_str(&line).unwrap()
}

fn write_fake_response(stream: &mut UnixStream, response: serde_json::Value) {
    writeln!(stream, "{response}").unwrap();
    stream.flush().unwrap();
}

fn fake_pong(
    request: &serde_json::Value,
    version: &str,
    protocol: u32,
    capabilities: serde_json::Value,
) -> serde_json::Value {
    serde_json::json!({
        "id": request["id"],
        "result": {
            "type": "pong",
            "version": version,
            "protocol": protocol,
            "capabilities": capabilities
        }
    })
}

fn wait_for_second_request(listener: &UnixListener) -> Option<serde_json::Value> {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => return Some(read_fake_request(&mut stream)),
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(err) => panic!("second accept failed: {err}"),
        }
    }
    None
}

#[test]
fn cli_allows_same_protocol_different_version_and_preserves_server_error() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut ping_stream, _) = listener.accept().unwrap();
        let mut ping_line = String::new();
        BufReader::new(ping_stream.try_clone().unwrap())
            .read_line(&mut ping_line)
            .unwrap();
        let ping: serde_json::Value = serde_json::from_str(&ping_line).unwrap();
        assert_eq!(ping["method"], "ping");
        write_fake_pong(
            &mut ping_stream,
            &ping,
            "0.7.1-compatible-build",
            CURRENT_PROTOCOL,
        );

        let (mut operation_stream, _) = listener.accept().unwrap();
        let mut operation_line = String::new();
        BufReader::new(operation_stream.try_clone().unwrap())
            .read_line(&mut operation_line)
            .unwrap();
        let operation: serde_json::Value = serde_json::from_str(&operation_line).unwrap();
        assert_eq!(operation["method"], "agent.wait");
        operation_stream
            .write_all(
                br#"{"id":"cli:agent:wait","error":{"code":"not_implemented","message":"compatible server error"}}"#,
            )
            .unwrap();
        operation_stream.write_all(b"\n").unwrap();
        operation_stream.flush().unwrap();
    });

    let waited = run_cli(
        &socket_path,
        &[
            "agent",
            "wait",
            "1-1",
            "--until",
            "idle",
            "--timeout",
            "5000",
        ],
    );

    assert_eq!(waited.status.code(), Some(1));
    assert!(waited.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&waited.stderr).unwrap();
    assert_eq!(error["id"], "cli:agent:wait");
    assert_eq!(error["error"]["code"], "not_implemented");
    assert_eq!(error["error"]["message"], "compatible server error");
    server.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn server_live_handoff_checks_capability_and_bypasses_protocol_guard() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut probe_stream, _) = listener.accept().unwrap();
        let probe = read_fake_request(&mut probe_stream);
        assert_eq!(probe["id"], "cli:server:live-handoff-probe");
        assert_eq!(probe["method"], "ping");
        write_fake_response(
            &mut probe_stream,
            fake_pong(
                &probe,
                "0.7.1-compatible-build",
                14,
                serde_json::json!({
                    "live_handoff": true,
                    "live_handoff_preflight_v1": true
                }),
            ),
        );

        let (mut handoff_stream, _) = listener.accept().unwrap();
        let handoff = read_fake_request(&mut handoff_stream);
        assert_eq!(handoff["id"], "cli:server:live-handoff");
        assert_eq!(handoff["method"], "server.live_handoff_checked");
        assert_eq!(handoff["params"], serde_json::json!({}));
        write_fake_response(
            &mut handoff_stream,
            serde_json::json!({
                "id": handoff["id"],
                "result": {"type": "ok"}
            }),
        );
    });

    let handoff = run_cli(&socket_path, &["server", "live-handoff"]);
    assert!(
        handoff.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&handoff.stderr)
    );
    server.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn server_live_handoff_uses_mixed_method_only_for_unknown_target_unconfirmed() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut probe_stream, _) = listener.accept().unwrap();
        let probe = read_fake_request(&mut probe_stream);
        assert_eq!(probe["method"], "ping");
        write_fake_response(
            &mut probe_stream,
            fake_pong(
                &probe,
                "0.7.1-compatible-build",
                22,
                serde_json::json!({
                    "live_handoff": true,
                    "live_handoff_preflight_v1": true,
                    "live_handoff_mixed_v1": true
                }),
            ),
        );

        let (mut preflight_stream, _) = listener.accept().unwrap();
        let preflight = read_fake_request(&mut preflight_stream);
        assert_eq!(preflight["id"], "cli:server:live-handoff-preflight");
        assert_eq!(preflight["method"], "server.live_handoff_preflight");
        assert_eq!(preflight["params"], serde_json::json!({}));
        write_fake_response(
            &mut preflight_stream,
            serde_json::json!({
                "id": preflight["id"],
                "result": {"state": "unknown", "reason": "target_unconfirmed"}
            }),
        );

        let (mut handoff_stream, _) = listener.accept().unwrap();
        let handoff = read_fake_request(&mut handoff_stream);
        assert_eq!(handoff["id"], "cli:server:live-handoff");
        assert_eq!(handoff["method"], "server.live_handoff_mixed");
        assert_eq!(handoff["params"], serde_json::json!({}));
        write_fake_response(
            &mut handoff_stream,
            serde_json::json!({
                "id": handoff["id"],
                "result": {"type": "ok"}
            }),
        );
    });

    let handoff = run_cli(&socket_path, &["server", "live-handoff"]);
    assert!(
        handoff.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&handoff.stderr)
    );
    server.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn server_live_handoff_mixed_endpoint_error_never_falls_back_to_checked_or_stop() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut probe_stream, _) = listener.accept().unwrap();
        let probe = read_fake_request(&mut probe_stream);
        write_fake_response(
            &mut probe_stream,
            fake_pong(
                &probe,
                "0.7.1-compatible-build",
                22,
                serde_json::json!({
                    "live_handoff_preflight_v1": true,
                    "live_handoff_mixed_v1": true
                }),
            ),
        );

        let (mut preflight_stream, _) = listener.accept().unwrap();
        let preflight = read_fake_request(&mut preflight_stream);
        write_fake_response(
            &mut preflight_stream,
            serde_json::json!({
                "id": preflight["id"],
                "result": {"state": "unknown", "reason": "target_unconfirmed"}
            }),
        );

        let (mut handoff_stream, _) = listener.accept().unwrap();
        let handoff = read_fake_request(&mut handoff_stream);
        assert_eq!(handoff["method"], "server.live_handoff_mixed");
        write_fake_response(
            &mut handoff_stream,
            serde_json::json!({
                "id": handoff["id"],
                "error": {
                    "code": "handoff_failed",
                    "message": "mixed PTY handoff target is unsupported"
                }
            }),
        );
        wait_for_second_request(&listener)
    });

    let handoff = run_cli(&socket_path, &["server", "live-handoff"]);
    assert_eq!(handoff.status.code(), Some(1));
    let error: serde_json::Value = serde_json::from_slice(&handoff.stderr).unwrap();
    assert_eq!(error["error"]["code"], "handoff_failed");
    assert_eq!(
        error["error"]["message"],
        "mixed PTY handoff target is unsupported"
    );
    let extra = server.join().unwrap();
    assert!(
        extra.is_none(),
        "mixed failure sent a fallback request: {extra:?}"
    );
    cleanup_test_base(&base);
}

#[test]
fn server_live_handoff_new_capability_ready_uses_checked_method() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut probe_stream, _) = listener.accept().unwrap();
        let probe = read_fake_request(&mut probe_stream);
        write_fake_response(
            &mut probe_stream,
            fake_pong(
                &probe,
                "0.7.1-compatible-build",
                22,
                serde_json::json!({
                    "live_handoff_preflight_v1": true,
                    "live_handoff_mixed_v1": true
                }),
            ),
        );
        let (mut preflight_stream, _) = listener.accept().unwrap();
        let preflight = read_fake_request(&mut preflight_stream);
        assert_eq!(preflight["method"], "server.live_handoff_preflight");
        write_fake_response(
            &mut preflight_stream,
            serde_json::json!({
                "id": preflight["id"],
                "result": {"state": "ready", "reason": null}
            }),
        );
        let (mut handoff_stream, _) = listener.accept().unwrap();
        let handoff = read_fake_request(&mut handoff_stream);
        assert_eq!(handoff["method"], "server.live_handoff_checked");
        write_fake_response(
            &mut handoff_stream,
            serde_json::json!({
                "id": handoff["id"],
                "result": {"type": "ok"}
            }),
        );
    });

    let handoff = run_cli(&socket_path, &["server", "live-handoff"]);
    assert!(
        handoff.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&handoff.stderr)
    );
    server.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn server_live_handoff_new_capability_preflight_failures_never_fallback() {
    for preflight_response in [
        serde_json::json!({"result": {"state": "blocked", "reason": "mixed_pty_ownership"}}),
        serde_json::json!({"result": {"state": "unknown", "reason": "query_failed"}}),
        serde_json::json!({"result": {}}),
        serde_json::json!({"error": {"code": "failed", "message": "busy"}}),
    ] {
        let base = unique_test_dir();
        fs::create_dir_all(&base).unwrap();
        let socket_path = base.join("herdr.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();

        let server_preflight_response = preflight_response.clone();
        let server = thread::spawn(move || {
            let (mut probe_stream, _) = listener.accept().unwrap();
            let probe = read_fake_request(&mut probe_stream);
            write_fake_response(
                &mut probe_stream,
                fake_pong(
                    &probe,
                    "0.7.1-compatible-build",
                    22,
                    serde_json::json!({
                        "live_handoff_preflight_v1": true,
                        "live_handoff_mixed_v1": true
                    }),
                ),
            );
            let (mut preflight_stream, _) = listener.accept().unwrap();
            let preflight = read_fake_request(&mut preflight_stream);
            assert_eq!(preflight["method"], "server.live_handoff_preflight");
            let mut response = server_preflight_response.clone();
            response["id"] = preflight["id"].clone();
            write_fake_response(&mut preflight_stream, response);
            wait_for_second_request(&listener)
        });

        let handoff = run_cli(&socket_path, &["server", "live-handoff"]);
        assert_eq!(handoff.status.code(), Some(1), "{preflight_response}");
        let error: serde_json::Value = serde_json::from_slice(&handoff.stderr).unwrap();
        assert!(
            error["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("no handoff was attempted")),
            "{preflight_response}: {error}"
        );
        let extra = server.join().unwrap();
        assert!(
            extra.is_none(),
            "{preflight_response}: fallback request sent: {extra:?}"
        );
        cleanup_test_base(&base);
    }
}

#[test]
fn server_live_handoff_refuses_old_server_without_sending_unchecked_handoff() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut probe_stream, _) = listener.accept().unwrap();
        let probe = read_fake_request(&mut probe_stream);
        assert_eq!(probe["id"], "cli:server:live-handoff-probe");
        assert_eq!(probe["method"], "ping");
        write_fake_response(
            &mut probe_stream,
            fake_pong(
                &probe,
                "0.7.0",
                22,
                serde_json::json!({
                    "live_handoff": true,
                    "detached_server_daemon": true
                }),
            ),
        );
        wait_for_second_request(&listener)
    });

    let handoff = run_cli(&socket_path, &["server", "live-handoff"]);
    assert_eq!(handoff.status.code(), Some(1));
    assert!(handoff.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&handoff.stderr).unwrap();
    assert_eq!(error["id"], "cli:server:live-handoff");
    assert_eq!(error["error"]["code"], "live_handoff_preflight_unsupported");
    let message = error["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("does not support live handoff preflight"),
        "message: {message}"
    );
    let second = server.join().unwrap();
    assert!(
        second.is_none(),
        "old server received a handoff request after capability refusal: {second:?}"
    );
    cleanup_test_base(&base);
}

#[test]
fn status_json_reports_live_handoff_readiness_in_both_scopes() {
    for args in [
        &["status", "server", "--json"][..],
        &["status", "--json"][..],
    ] {
        let base = unique_test_dir();
        fs::create_dir_all(&base).unwrap();
        let socket_path = base.join("herdr.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();

        let server_thread = thread::spawn(move || {
            let (mut ping_stream, _) = listener.accept().unwrap();
            let ping = read_fake_request(&mut ping_stream);
            assert_eq!(ping["method"], "ping");
            write_fake_response(
                &mut ping_stream,
                fake_pong(
                    &ping,
                    "test",
                    CURRENT_PROTOCOL,
                    serde_json::json!({
                        "live_handoff": true,
                        "live_handoff_preflight_v1": true,
                        "live_handoff_mixed_v1": true,
                        "detached_server_daemon": true
                    }),
                ),
            );

            let (mut preflight_stream, _) = listener.accept().unwrap();
            let preflight = read_fake_request(&mut preflight_stream);
            assert_eq!(preflight["id"], "cli:status:live-handoff-preflight");
            assert_eq!(preflight["method"], "server.live_handoff_preflight");
            assert_eq!(preflight["params"], serde_json::json!({}));
            write_fake_response(
                &mut preflight_stream,
                serde_json::json!({
                    "id": preflight["id"],
                    "result": {
                        "state": "blocked",
                        "reason": "mixed_pty_ownership"
                    }
                }),
            );
        });

        let output = run_cli(&socket_path, args);
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let (server_json, capabilities) = if args[1] == "server" {
            (&json, &json["capabilities"])
        } else {
            (&json["server"], &json["server"]["capabilities"])
        };
        assert_eq!(
            server_json["live_handoff_readiness"],
            serde_json::json!({
                "state": "blocked",
                "reason": "mixed_pty_ownership"
            })
        );
        assert_eq!(capabilities["live_handoff"], true);
        assert_eq!(capabilities["live_handoff_preflight_v1"], true);
        assert_eq!(capabilities["live_handoff_mixed_v1"], true);

        server_thread.join().unwrap();
        cleanup_test_base(&base);
    }
}

#[test]
fn status_reports_mixed_target_unconfirmed_without_starting_handoff() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server_thread = thread::spawn(move || {
        let (mut ping_stream, _) = listener.accept().unwrap();
        let ping = read_fake_request(&mut ping_stream);
        write_fake_response(
            &mut ping_stream,
            fake_pong(
                &ping,
                "test",
                CURRENT_PROTOCOL,
                serde_json::json!({
                    "live_handoff": true,
                    "live_handoff_preflight_v1": true,
                    "live_handoff_mixed_v1": true
                }),
            ),
        );

        let (mut preflight_stream, _) = listener.accept().unwrap();
        let preflight = read_fake_request(&mut preflight_stream);
        assert_eq!(preflight["method"], "server.live_handoff_preflight");
        write_fake_response(
            &mut preflight_stream,
            serde_json::json!({
                "id": preflight["id"],
                "result": {"state": "unknown", "reason": "target_unconfirmed"}
            }),
        );
        wait_for_second_request(&listener)
    });

    let output = run_cli(&socket_path, &["status", "server", "--json"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["capabilities"]["live_handoff_mixed_v1"], true);
    assert_eq!(
        json["live_handoff_readiness"],
        serde_json::json!({
            "state": "unknown",
            "reason": "target_unconfirmed"
        })
    );
    let extra = server_thread.join().unwrap();
    assert!(
        extra.is_none(),
        "status query sent an execution request: {extra:?}"
    );
    cleanup_test_base(&base);
}

#[test]
fn status_json_marks_old_server_readiness_unknown_without_querying_preflight() {
    for args in [
        &["status", "server", "--json"][..],
        &["status", "--json"][..],
    ] {
        let base = unique_test_dir();
        fs::create_dir_all(&base).unwrap();
        let socket_path = base.join("herdr.sock");
        let listener = UnixListener::bind(&socket_path).unwrap();

        let server_thread = thread::spawn(move || {
            let (mut ping_stream, _) = listener.accept().unwrap();
            let ping = read_fake_request(&mut ping_stream);
            assert_eq!(ping["method"], "ping");
            write_fake_response(
                &mut ping_stream,
                fake_pong(
                    &ping,
                    "0.7.0",
                    CURRENT_PROTOCOL,
                    serde_json::json!({
                        "live_handoff": true,
                        "detached_server_daemon": true
                    }),
                ),
            );
            wait_for_second_request(&listener)
        });

        let output = run_cli(&socket_path, args);
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let (server_json, capabilities) = if args[1] == "server" {
            (&json, &json["capabilities"])
        } else {
            (&json["server"], &json["server"]["capabilities"])
        };
        assert_eq!(
            server_json["live_handoff_readiness"],
            serde_json::json!({
                "state": "unknown",
                "reason": "unsupported"
            })
        );
        assert_eq!(capabilities["live_handoff_preflight_v1"], false);
        let second = server_thread.join().unwrap();
        assert!(
            second.is_none(),
            "old server was queried for preflight without advertising it: {second:?}"
        );
        cleanup_test_base(&base);
    }
}

#[test]
fn status_json_degrades_failed_preflight_query_to_unknown() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut ping_stream, _) = listener.accept().unwrap();
        let ping = read_fake_request(&mut ping_stream);
        write_fake_response(
            &mut ping_stream,
            fake_pong(
                &ping,
                "test",
                CURRENT_PROTOCOL,
                serde_json::json!({
                    "live_handoff": true,
                    "live_handoff_preflight_v1": true
                }),
            ),
        );
        let (mut preflight_stream, _) = listener.accept().unwrap();
        let preflight = read_fake_request(&mut preflight_stream);
        assert_eq!(preflight["method"], "server.live_handoff_preflight");
        write_fake_response(
            &mut preflight_stream,
            serde_json::json!({
                "id": preflight["id"],
                "error": {
                    "code": "preflight_failed",
                    "message": "session busy"
                }
            }),
        );
    });

    let output = run_cli(&socket_path, &["status", "server", "--json"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        json["live_handoff_readiness"],
        serde_json::json!({
            "state": "unknown",
            "reason": "query_failed"
        })
    );
    server.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn status_server_json_reports_unknown_readiness_when_not_running() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");

    let output = run_cli(&socket_path, &["status", "server", "--json"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["running"], false);
    assert_eq!(
        json["live_handoff_readiness"],
        serde_json::json!({
            "state": "unknown",
            "reason": "server_not_running"
        })
    );
    assert!(
        !socket_path.exists(),
        "status query created the server socket: {}",
        socket_path.display()
    );
    cleanup_test_base(&base);
}

#[test]
fn status_text_explains_live_handoff_capability_and_block_reason() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut ping_stream, _) = listener.accept().unwrap();
        let ping = read_fake_request(&mut ping_stream);
        write_fake_response(
            &mut ping_stream,
            fake_pong(
                &ping,
                "test",
                CURRENT_PROTOCOL,
                serde_json::json!({
                    "live_handoff": true,
                    "live_handoff_preflight_v1": true
                }),
            ),
        );
        let (mut preflight_stream, _) = listener.accept().unwrap();
        let preflight = read_fake_request(&mut preflight_stream);
        assert_eq!(preflight["method"], "server.live_handoff_preflight");
        write_fake_response(
            &mut preflight_stream,
            serde_json::json!({
                "id": preflight["id"],
                "result": {
                    "state": "blocked",
                    "reason": "mixed_pty_ownership"
                }
            }),
        );
    });

    let output = run_cli(&socket_path, &["status", "server"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("live_handoff: yes\n"), "{text}");
    assert!(text.contains("live_handoff_preflight: yes\n"), "{text}");
    assert!(text.contains("live_handoff_mixed: no\n"), "{text}");
    assert!(
        text.contains(
            "live_handoff_readiness: blocked (mixed_pty_ownership: live handoff cannot proceed for this session)\n"
        ),
        "{text}"
    );
    server.join().unwrap();
    cleanup_test_base(&base);
}

#[test]
fn plugin_list_preserves_protocol_mismatch_envelope() {
    let base = unique_test_dir();
    fs::create_dir_all(&base).unwrap();
    let socket_path = base.join("herdr.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], "ping");
        write_fake_pong(&mut stream, &request, "0.7.1", 14);
    });

    let listed = run_cli(&socket_path, &["plugin", "list", "--json"]);
    assert_eq!(listed.status.code(), Some(1));
    assert!(listed.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&listed.stderr).unwrap();
    assert_eq!(error["id"], "cli:plugin");
    assert_eq!(error["error"]["code"], "protocol_mismatch");
    server.join().unwrap();
    cleanup_test_base(&base);
}
