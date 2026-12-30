use super::projection::{self, ParseError};
use crate::api::schema::server::ServerLiveHandoffProjection;
use crate::api::schema::{
    parse_handoff_readiness_value, EmptyParams, LiveHandoffReadinessState, Method, PingParams,
    Request, ServerLiveHandoffParams,
};

pub(super) fn run_server_command(args: &[String]) -> std::io::Result<Option<i32>> {
    #[cfg(windows)]
    if args == ["--allow-unelevated-clients"] {
        crate::platform::allow_unelevated_clients();
        return Ok(None);
    }
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        return Ok(None);
    };

    match subcommand {
        "terminals" => terminals(&args[1..]).map(Some),
        "handoff" => server_handoff(&args[1..]).map(Some),
        "stop" => server_stop(&args[1..]).map(Some),
        "live-handoff" => server_live_handoff(&args[1..]).map(Some),
        "--handoff-import" => Ok(None),
        #[cfg(herdr_pty_supervisor)]
        "--recover-batch" if args.len() == 2 => Ok(None),
        #[cfg(herdr_pty_supervisor)]
        "--stop-waiting" | "--inspect-waiting" if args.len() == 2 => {
            crate::server::batch::inspect_target(&args[1], subcommand == "--stop-waiting")?;
            Ok(Some(0))
        }
        "reload-config" => server_reload_config(&args[1..]).map(Some),
        "agent-manifests" => server_agent_manifests(&args[1..]).map(Some),
        "update-agent-manifests" => server_update_agent_manifests(&args[1..]).map(Some),
        "reload-agent-manifests" => server_reload_agent_manifests(&args[1..]).map(Some),
        "help" | "--help" | "-h" => {
            print_server_help();
            Ok(Some(0))
        }
        _ => {
            print_server_help();
            Ok(Some(2))
        }
    }
}

fn terminals(args: &[String]) -> std::io::Result<i32> {
    let all = args.iter().any(|s| s == "--all");
    let json = args.iter().any(|s| s == "--json");
    if args.len() != usize::from(all) + usize::from(json) || super::target::is_remote() {
        eprintln!("usage on the local host: herdr server terminals [--all] [--json]");
        return Ok(2);
    }
    #[cfg(herdr_pty_supervisor)]
    {
        crate::server::discovery::print(all, json)?;
        Ok(0)
    }
    #[cfg(not(herdr_pty_supervisor))]
    Err(std::io::ErrorKind::Unsupported.into())
}

fn server_handoff(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() && args != ["--all"] {
        eprintln!("usage: herdr server handoff [--all]");
        return Ok(2);
    }
    if super::target::is_remote()
        || std::env::var_os(crate::integration::HERDR_PANE_ID_ENV_VAR).is_some()
    {
        eprintln!("run server handoff outside Herdr on the server host");
        return Ok(1);
    }
    #[cfg(herdr_pty_supervisor)]
    match crate::server::batch::handoff(!args.is_empty()) {
        Ok(()) => return Ok(0),
        Err(error) => eprintln!("handoff failed: {error}"),
    }
    #[cfg(not(herdr_pty_supervisor))]
    eprintln!("deferred handoff is unsupported on this platform");
    eprintln!("Do not replace the installation yet.");
    Ok(1)
}

fn server_stop(args: &[String]) -> std::io::Result<i32> {
    if args == ["--all"] {
        if super::target::is_remote() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "remote server stop --all must be dispatched through SSH",
            ));
        }
        return super::stop_all::run(args);
    }
    if !args.is_empty() {
        eprintln!("usage: herdr server stop");
        return Ok(2);
    }

    if super::target::is_remote() {
        return super::send_ok_request(Method::ServerStop(EmptyParams::default()));
    }

    match crate::session::stop_active_server() {
        Ok(()) => Ok(0),
        Err(err) => {
            eprintln!("{err}");
            Ok(1)
        }
    }
}

fn server_reload_config(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: herdr server reload-config");
        return Ok(2);
    }

    super::print_response(&super::send_request(&Request {
        id: "cli:server:reload-config".into(),
        method: Method::ServerReloadConfig(EmptyParams::default()),
    })?)
}

fn server_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            eprintln!("usage: herdr server agent-manifests [--json]");
            return Ok(2);
        }
    };

    let response = super::send_request(&Request {
        id: "cli:server:agent-manifests".into(),
        method: Method::ServerAgentManifests(EmptyParams::default()),
    })?;
    if json || response.get("error").is_some() {
        return super::print_response(&response);
    }

    print_agent_manifest_status(&response);
    Ok(0)
}

fn server_reload_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: herdr server reload-agent-manifests");
        return Ok(2);
    }

    super::print_response(&super::send_request(&Request {
        id: "cli:server:reload-agent-manifests".into(),
        method: Method::ServerReloadAgentManifests(EmptyParams::default()),
    })?)
}

fn server_update_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            eprintln!("usage: herdr server update-agent-manifests [--json]");
            return Ok(2);
        }
    };

    let response = match update_agent_manifest_status(super::send_request, || {
        crate::detect::manifest_update::check_and_update().map(|_| ())
    })? {
        Ok(response) => response,
        Err(err) => {
            if json {
                return super::print_response(&agent_manifest_update_error_response(&err));
            }
            eprintln!("failed to update agent detection manifests: {err}");
            return Ok(1);
        }
    };
    if json || response.get("error").is_some() {
        return super::print_response(&response);
    }

    print_agent_manifest_status(&response);
    Ok(0)
}

fn update_agent_manifest_status(
    mut send_request: impl FnMut(&Request) -> std::io::Result<serde_json::Value>,
    update_manifests: impl FnOnce() -> Result<(), String>,
) -> std::io::Result<Result<serde_json::Value, String>> {
    if let Err(err) = update_manifests() {
        return Ok(Err(err));
    }

    let reload_response = send_request(&Request {
        id: "cli:server:reload-agent-manifests".into(),
        method: Method::ServerReloadAgentManifests(EmptyParams::default()),
    })?;
    if reload_response.get("error").is_some() {
        return Ok(Ok(reload_response));
    }

    send_request(&Request {
        id: "cli:server:agent-manifests".into(),
        method: Method::ServerAgentManifests(EmptyParams::default()),
    })
    .map(Ok)
}

fn agent_manifest_update_error_response(err: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "cli:server:update-agent-manifests",
        "error": {
            "code": "agent_manifest_update_failed",
            "message": err,
        }
    })
}

fn print_agent_manifest_status(response: &serde_json::Value) {
    let result = &response["result"];
    let last_check = result["last_check_unix"]
        .as_u64()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "never".to_string());
    let last_result = result["last_result"].as_str().unwrap_or("not checked");
    println!("last check: {last_check}");
    println!("result: {last_result}");
    println!();

    let Some(manifests) = result["manifests"].as_array() else {
        return;
    };
    for manifest in manifests {
        let agent = manifest["agent"].as_str().unwrap_or("-");
        let source = manifest["source_kind"].as_str().unwrap_or("-");
        let active_version = manifest["active_version"].as_str().unwrap_or("-");
        let remote_version = manifest["cached_remote_version"].as_str().unwrap_or("-");
        let remote_result = manifest["remote_update_result"]
            .as_str()
            .unwrap_or("not checked");
        let local_override_shadowing_remote = manifest["local_override_shadowing_remote"]
            .as_bool()
            .unwrap_or(false);
        let marker = if local_override_shadowing_remote {
            "!"
        } else if manifest["remote_update_error"].as_str().is_some() {
            "x"
        } else {
            " "
        };
        println!(
            "{marker} {agent:<9} {source:<14} active {active_version:<14} remote {remote_version:<14} {remote_result}"
        );
        if let Some(error) = manifest["remote_update_error"].as_str() {
            println!("  {error}");
        } else if local_override_shadowing_remote {
            println!("  local override shadows cached remote rules");
        } else if let Some(warning) = manifest["warning"].as_str() {
            println!("  {warning}");
        }
    }
}

pub(super) fn live_handoff_command() -> clap::Command {
    projection::command("live-handoff", ServerLiveHandoffProjection::arguments())
        .about("Hand off live panes to a new local server")
        .hide(true)
}

fn server_live_handoff(args: &[String]) -> std::io::Result<i32> {
    let params = match parse_live_handoff_params(args) {
        Ok(params) => params,
        Err(ParseError::Clap(error)) => return super::print_clap_error(&error),
        Err(ParseError::Usage(message)) => {
            eprintln!("{message}");
            return Ok(2);
        }
        Err(ParseError::Io(error)) => return Err(error),
    };

    #[cfg(all(windows, herdr_pty_supervisor))]
    if !super::target::is_remote() {
        return windows_live_handoff(&params);
    }

    // Live handoff is itself a protocol-mismatch recovery path, so it must
    // reach the running server without the normal CLI compatibility guard.
    let response = checked_live_handoff(&params, super::send_request_unchecked)?;
    if response.get("error").is_some() {
        let rendered = serde_json::to_string(&response).unwrap_or_else(|err| {
            format!(
                "{{\"error\":{{\"code\":\"render_failed\",\"message\":\"failed to render error response: {err}\"}}}}"
            )
        });
        eprintln!("{rendered}");
        return Ok(1);
    }

    eprintln!(
        "live handoff complete; server log: {}",
        crate::session::active_logs_dir()
            .join("herdr-server.log")
            .display()
    );
    Ok(0)
}

#[cfg(all(windows, herdr_pty_supervisor))]
fn windows_live_handoff(params: &ServerLiveHandoffParams) -> std::io::Result<i32> {
    use std::io;
    if std::env::var_os(crate::integration::HERDR_PANE_ID_ENV_VAR).is_some() {
        return Err(io::Error::other("run server live-handoff outside Herdr"));
    }
    // The Windows coordinator launches only its own pinned ConPTY package.
    // Never silently discard an explicit import target or version constraint.
    if let Some(path) = &params.import_exe {
        if std::fs::canonicalize(path)? != std::env::current_exe()?.canonicalize()? {
            return Err(io::Error::other(
                "run live-handoff from the target installation",
            ));
        }
    }
    if params
        .expected_protocol
        .is_some_and(|n| n != crate::protocol::PROTOCOL_VERSION)
        || params
            .expected_version
            .as_deref()
            .is_some_and(|v| v != crate::build_info::version())
    {
        return Err(io::Error::other("target protocol or version mismatch"));
    }
    let source = super::target::api_client()?
        .status_with_timeout(std::time::Duration::from_secs(2))
        .map_err(io::Error::other)?
        .version
        .ok_or_else(|| io::Error::other("server version unavailable"))?;
    crate::server::batch::windows_live_handoff(&source)?;
    eprintln!("live handoff complete");
    Ok(0)
}

fn checked_live_handoff(
    params: &ServerLiveHandoffParams,
    mut send_request: impl FnMut(&Request) -> std::io::Result<serde_json::Value>,
) -> std::io::Result<serde_json::Value> {
    let probe = send_request(&Request {
        id: "cli:server:live-handoff-probe".into(),
        method: Method::Ping(PingParams::default()),
    })?;
    if probe.get("error").is_some() {
        return Ok(probe);
    }
    let capabilities = &probe["result"]["capabilities"];
    let supported = capabilities["live_handoff_preflight_v1"].as_bool() == Some(true);
    if !supported {
        return Ok(serde_json::json!({
            "id": "cli:server:live-handoff",
            "error": {
                "code": "live_handoff_preflight_unsupported",
                "message": "the running server does not support live handoff preflight; no handoff was attempted and the running server and terminals were left unchanged"
            }
        }));
    }

    // Servers without the independent mixed capability keep the exact P0
    // Ping -> checked sequence. New servers are queried before execution so
    // failures or unknown readiness cannot silently fall back to the legacy
    // checked method. Only a ready session uses checked; only an explicitly
    // unconfirmed mixed target uses the mixed request.
    let mixed_supported = capabilities["live_handoff_mixed_v1"].as_bool() == Some(true);
    let method = if mixed_supported {
        match select_mixed_handoff_method(params, &mut send_request) {
            Ok(Some(method)) => method,
            Ok(None) => Method::ServerLiveHandoffChecked(params.clone()),
            Err(error) => return Ok(error),
        }
    } else {
        Method::ServerLiveHandoffChecked(params.clone())
    };
    send_request(&Request {
        id: "cli:server:live-handoff".into(),
        method,
    })
}

fn select_mixed_handoff_method(
    params: &ServerLiveHandoffParams,
    send_request: &mut impl FnMut(&Request) -> std::io::Result<serde_json::Value>,
) -> Result<Option<Method>, serde_json::Value> {
    let request = Request {
        id: "cli:server:live-handoff-preflight".into(),
        method: Method::ServerLiveHandoffPreflight(EmptyParams::default()),
    };
    let response = match send_request(&request) {
        Ok(response) => response,
        Err(_) => {
            return Err(live_handoff_cli_error(
                "live_handoff_preflight_failed",
                "could not query live handoff readiness; no handoff was attempted and the running server and terminals were left unchanged",
            ))
        }
    };
    if response.get("error").is_some() {
        return Err(live_handoff_cli_error(
            "live_handoff_preflight_failed",
            "live handoff preflight failed; no handoff was attempted and the running server and terminals were left unchanged",
        ));
    }
    let Some(result) = response.get("result") else {
        return Err(live_handoff_cli_error(
            "live_handoff_preflight_failed",
            "live handoff preflight response was missing its result; no handoff was attempted and the running server and terminals were left unchanged",
        ));
    };
    let readiness = parse_handoff_readiness_value(result);
    if readiness.reason.as_deref() == Some("invalid_response") {
        return Err(live_handoff_cli_error(
            "live_handoff_preflight_failed",
            "live handoff preflight response was invalid; no handoff was attempted and the running server and terminals were left unchanged",
        ));
    }
    match readiness.state {
        LiveHandoffReadinessState::Ready => Ok(None),
        LiveHandoffReadinessState::Unknown
            if readiness.reason.as_deref() == Some("target_unconfirmed") =>
        {
            Ok(Some(Method::ServerLiveHandoffMixed(params.clone())))
        }
        LiveHandoffReadinessState::Blocked => Err(live_handoff_cli_error(
            "live_handoff_blocked",
            &format!(
                "live handoff is blocked ({}); no handoff was attempted and the running server and terminals were left unchanged",
                readiness.reason.as_deref().unwrap_or("blocked")
            ),
        )),
        LiveHandoffReadinessState::Unknown => Err(live_handoff_cli_error(
            "live_handoff_readiness_unknown",
            &format!(
                "live handoff readiness is unknown ({}); no handoff was attempted and the running server and terminals were left unchanged",
                readiness.reason.as_deref().unwrap_or("unknown")
            ),
        )),
    }
}

fn live_handoff_cli_error(code: &str, message: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "cli:server:live-handoff",
        "error": {
            "code": code,
            "message": message,
        }
    })
}

fn parse_live_handoff_params(args: &[String]) -> Result<ServerLiveHandoffParams, ParseError> {
    projection::parse(
        live_handoff_command().bin_name("herdr server live-handoff"),
        args,
        ServerLiveHandoffProjection::from_matches,
    )
}

fn print_server_help() {
    eprintln!("herdr server commands:");
    eprintln!("  herdr server                run as headless server");
    #[cfg(windows)]
    eprintln!("  herdr server --allow-unelevated-clients  allow ordinary same-account clients to control an elevated server");
    eprintln!("  herdr server stop           stop the running server via the API socket");
    eprintln!("  herdr server stop --all     stop all sessions in the current Herdr home");
    eprintln!("  herdr server terminals [--all] [--json]  inspect terminal hosts");
    eprintln!("  herdr server handoff [--all]  keep supervised panes running until next launch");
    eprintln!("  herdr server reload-config  reload config.toml in the running server");
    eprintln!("  herdr server agent-manifests [--json]  show agent detection manifest status");
    eprintln!("  herdr server update-agent-manifests [--json]  fetch and reload agent detection manifests");
    eprintln!("  herdr server reload-agent-manifests  reload agent detection manifests in the running server");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_agent_manifest_status_fetches_reloads_then_reads_status() {
        let mut methods = Vec::new();
        let response = update_agent_manifest_status(
            |request| {
                methods.push(request.method.clone());
                match &request.method {
                    Method::ServerReloadAgentManifests(_) => Ok(serde_json::json!({
                        "id": request.id,
                        "result": { "type": "agent_manifest_reload", "manifests": [] }
                    })),
                    Method::ServerAgentManifests(_) => Ok(serde_json::json!({
                        "id": request.id,
                        "result": {
                            "type": "agent_manifest_status",
                            "last_result": "checked",
                            "manifests": []
                        }
                    })),
                    _ => panic!("unexpected request"),
                }
            },
            || Ok(()),
        )
        .unwrap()
        .unwrap();

        assert_eq!(response["result"]["type"], "agent_manifest_status");
        assert_eq!(
            methods,
            vec![
                Method::ServerReloadAgentManifests(EmptyParams::default()),
                Method::ServerAgentManifests(EmptyParams::default())
            ]
        );
    }

    #[test]
    fn update_agent_manifest_status_skips_server_when_fetch_fails() {
        let response = update_agent_manifest_status(
            |_request| panic!("server should not be called after fetch failure"),
            || Err("network unavailable".to_string()),
        )
        .unwrap();

        assert_eq!(response, Err("network unavailable".to_string()));
        assert_eq!(
            agent_manifest_update_error_response("network unavailable")["error"]["code"],
            "agent_manifest_update_failed"
        );
    }

    #[test]
    fn update_agent_manifest_status_stops_after_reload_error() {
        let mut methods = Vec::new();
        let response = update_agent_manifest_status(
            |request| {
                methods.push(request.method.clone());
                Ok(serde_json::json!({
                    "id": request.id,
                    "error": {
                        "code": "reload_failed",
                        "message": "reload failed"
                    }
                }))
            },
            || Ok(()),
        )
        .unwrap()
        .unwrap();

        assert_eq!(response["error"]["code"], "reload_failed");
        assert_eq!(
            methods,
            vec![Method::ServerReloadAgentManifests(EmptyParams::default())]
        );
    }

    #[test]
    fn live_handoff_projection_preserves_defaults_and_stays_hidden() {
        assert_eq!(
            serde_json::to_value(parse_live_handoff_params(&[]).unwrap()).unwrap(),
            serde_json::json!({})
        );
        assert!(live_handoff_command().is_hide_set());
        let args = vec!["--help".into()];
        assert!(
            matches!(parse_live_handoff_params(&args), Err(ParseError::Clap(error)) if error.exit_code() == 0)
        );
        for values in [
            vec!["--expected-protocol", "bad"],
            vec!["--expected-protocol", "4294967296"],
            vec!["--import-exe"],
            vec!["--other", "value"],
        ] {
            let args = values.into_iter().map(String::from).collect::<Vec<_>>();
            assert!(parse_live_handoff_params(&args).is_err());
        }
    }

    #[test]
    fn live_handoff_params_parse_remote_update_fields() {
        let args = vec![
            "--import-exe".to_string(),
            "/home/me/.local/bin/herdr".to_string(),
            "--expected-protocol=9".to_string(),
            "--expected-version".to_string(),
            "0.6.2".to_string(),
        ];

        let params = parse_live_handoff_params(&args).expect("params");

        assert_eq!(
            params.import_exe.as_deref(),
            Some("/home/me/.local/bin/herdr")
        );
        assert_eq!(params.expected_protocol, Some(9));
        assert_eq!(params.expected_version.as_deref(), Some("0.6.2"));
    }

    #[test]
    fn live_handoff_checks_running_capability_then_calls_checked_method() {
        let params = ServerLiveHandoffParams {
            import_exe: Some("/opt/herdr".into()),
            expected_protocol: Some(23),
            expected_version: Some("0.7.1".into()),
        };
        let mut requests = Vec::new();
        let response = checked_live_handoff(&params, |request| {
            requests.push(request.method.clone());
            match &request.method {
                Method::Ping(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "result": {
                        "type": "pong",
                        "version": "0.7.1",
                        "protocol": 22,
                        "capabilities": {"live_handoff_preflight_v1": true}
                    }
                })),
                Method::ServerLiveHandoffChecked(received) => {
                    assert_eq!(received, &params);
                    Ok(serde_json::json!({
                        "id": request.id,
                        "result": {"type": "ok"}
                    }))
                }
                other => panic!("unexpected live handoff request: {other:?}"),
            }
        })
        .unwrap();

        assert_eq!(response["result"]["type"], "ok");
        assert_eq!(
            requests,
            vec![
                Method::Ping(PingParams::default()),
                Method::ServerLiveHandoffChecked(params)
            ]
        );
    }

    #[test]
    fn live_handoff_refuses_running_old_server_without_unchecked_or_checked_call() {
        for capabilities in [
            serde_json::json!({}),
            serde_json::json!({"live_handoff": true}),
            serde_json::json!({"live_handoff_preflight_v1": false}),
        ] {
            let mut requests = Vec::new();
            let response = checked_live_handoff(&ServerLiveHandoffParams::default(), |request| {
                requests.push(request.method.clone());
                Ok(serde_json::json!({
                    "id": request.id,
                    "result": {
                        "type": "pong",
                        "version": "0.7.0",
                        "protocol": 22,
                        "capabilities": capabilities.clone()
                    }
                }))
            })
            .unwrap();

            assert_eq!(
                response["error"]["code"],
                "live_handoff_preflight_unsupported"
            );
            let message = response["error"]["message"]
                .as_str()
                .expect("error message");
            assert!(message.contains("no handoff was attempted"));
            assert!(!message.contains("restart"));
            assert_eq!(requests, vec![Method::Ping(PingParams::default())]);
        }
    }

    #[test]
    fn live_handoff_preserves_checked_server_error_and_probe_failure() {
        let checked_error =
            checked_live_handoff(
                &ServerLiveHandoffParams::default(),
                |request| match &request.method {
                    Method::Ping(_) => Ok(serde_json::json!({
                        "id": request.id,
                        "result": {
                            "type": "pong",
                            "version": "0.7.1",
                            "protocol": 22,
                            "capabilities": {"live_handoff_preflight_v1": true}
                        }
                    })),
                    Method::ServerLiveHandoffChecked(_) => Ok(serde_json::json!({
                        "id": request.id,
                        "error": {
                            "code": "handoff_failed",
                            "message": "mixed pty ownership"
                        }
                    })),
                    other => panic!("unexpected live handoff request: {other:?}"),
                },
            )
            .unwrap();
        assert_eq!(checked_error["error"]["code"], "handoff_failed");

        let probe_error = checked_live_handoff(&ServerLiveHandoffParams::default(), |request| {
            assert!(matches!(request.method, Method::Ping(_)));
            Ok(serde_json::json!({
                "id": request.id,
                "error": {"code": "unavailable", "message": "stopped"}
            }))
        })
        .unwrap();
        assert_eq!(probe_error["error"]["code"], "unavailable");
    }

    #[test]
    fn live_handoff_uses_mixed_method_only_for_unknown_target_unconfirmed() {
        let params = ServerLiveHandoffParams {
            import_exe: Some("/opt/herdr".into()),
            expected_protocol: Some(23),
            expected_version: Some("0.7.1".into()),
        };
        let mut requests = Vec::new();
        let response = checked_live_handoff(&params, |request| {
            requests.push(request.method.clone());
            match &request.method {
                Method::Ping(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "result": {
                        "type": "pong",
                        "version": "0.7.1",
                        "protocol": 22,
                        "capabilities": {
                            "live_handoff_preflight_v1": true,
                            "live_handoff_mixed_v1": true
                        }
                    }
                })),
                Method::ServerLiveHandoffPreflight(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "result": {"state": "unknown", "reason": "target_unconfirmed"}
                })),
                Method::ServerLiveHandoffMixed(received) => {
                    assert_eq!(received, &params);
                    Ok(serde_json::json!({
                        "id": request.id,
                        "result": {"type": "ok"}
                    }))
                }
                other => panic!("unexpected live handoff request: {other:?}"),
            }
        })
        .unwrap();

        assert_eq!(response["result"]["type"], "ok");
        assert_eq!(
            requests,
            vec![
                Method::Ping(PingParams::default()),
                Method::ServerLiveHandoffPreflight(EmptyParams::default()),
                Method::ServerLiveHandoffMixed(params)
            ]
        );
    }

    #[test]
    fn live_handoff_new_capability_ready_uses_checked_without_mixed() {
        let mut requests = Vec::new();
        let response = checked_live_handoff(&ServerLiveHandoffParams::default(), |request| {
            requests.push(request.method.clone());
            match &request.method {
                Method::Ping(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "result": {
                        "type": "pong",
                        "version": "0.7.1",
                        "protocol": 22,
                        "capabilities": {
                            "live_handoff_preflight_v1": true,
                            "live_handoff_mixed_v1": true
                        }
                    }
                })),
                Method::ServerLiveHandoffPreflight(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "result": {"state": "ready", "reason": null}
                })),
                Method::ServerLiveHandoffChecked(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "result": {"type": "ok"}
                })),
                other => panic!("unexpected live handoff request: {other:?}"),
            }
        })
        .unwrap();
        assert_eq!(response["result"]["type"], "ok");
        assert_eq!(
            requests,
            vec![
                Method::Ping(PingParams::default()),
                Method::ServerLiveHandoffPreflight(EmptyParams::default()),
                Method::ServerLiveHandoffChecked(ServerLiveHandoffParams::default())
            ]
        );
    }

    #[test]
    fn live_handoff_new_capability_never_falls_back_on_unconfirmed_readiness() {
        let cases = [
            serde_json::json!({"result": {"state": "blocked", "reason": "mixed_pty_ownership"}}),
            serde_json::json!({"result": {"state": "blocked", "reason": "background_pool"}}),
            serde_json::json!({"result": {"state": "unknown", "reason": "query_failed"}}),
            serde_json::json!({"result": {"state": "unknown", "reason": null}}),
            serde_json::json!({"result": {"state": "ready"}}),
            serde_json::json!({"result": {"state": "blocked"}}),
            serde_json::json!({"result": {}}),
            serde_json::json!({"result": null}),
            serde_json::json!({}),
            serde_json::json!({"error": {"code": "failed", "message": "busy"}}),
        ];
        for preflight_response in cases {
            let mut requests = Vec::new();
            let response = checked_live_handoff(&ServerLiveHandoffParams::default(), |request| {
                requests.push(request.method.clone());
                match &request.method {
                    Method::Ping(_) => Ok(serde_json::json!({
                        "id": request.id,
                        "result": {
                            "type": "pong",
                            "version": "0.7.1",
                            "protocol": 22,
                            "capabilities": {
                                "live_handoff_preflight_v1": true,
                                "live_handoff_mixed_v1": true
                            }
                        }
                    })),
                    Method::ServerLiveHandoffPreflight(_) => {
                        let mut value = preflight_response.clone();
                        value["id"] = serde_json::json!(request.id);
                        Ok(value)
                    }
                    other => panic!("unexpected fallback request: {other:?}"),
                }
            })
            .unwrap();
            assert!(
                response.get("error").is_some(),
                "{preflight_response}: {response}"
            );
            assert_eq!(
                requests,
                vec![
                    Method::Ping(PingParams::default()),
                    Method::ServerLiveHandoffPreflight(EmptyParams::default())
                ],
                "{preflight_response}"
            );
        }
    }

    #[test]
    fn live_handoff_new_capability_preflight_transport_error_never_falls_back() {
        let mut requests = Vec::new();
        let response = checked_live_handoff(&ServerLiveHandoffParams::default(), |request| {
            requests.push(request.method.clone());
            match &request.method {
                Method::Ping(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "result": {
                        "type": "pong",
                        "version": "0.7.1",
                        "protocol": 22,
                        "capabilities": {
                            "live_handoff_preflight_v1": true,
                            "live_handoff_mixed_v1": true
                        }
                    }
                })),
                Method::ServerLiveHandoffPreflight(_) => {
                    Err(std::io::Error::other("transport failed"))
                }
                other => panic!("unexpected fallback request: {other:?}"),
            }
        })
        .unwrap();
        assert_eq!(response["error"]["code"], "live_handoff_preflight_failed");
        assert_eq!(
            requests,
            vec![
                Method::Ping(PingParams::default()),
                Method::ServerLiveHandoffPreflight(EmptyParams::default())
            ]
        );
    }

    #[test]
    fn live_handoff_mixed_error_never_falls_back_to_checked_or_legacy() {
        let mut requests = Vec::new();
        let response = checked_live_handoff(&ServerLiveHandoffParams::default(), |request| {
            requests.push(request.method.clone());
            match &request.method {
                Method::Ping(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "result": {
                        "type": "pong",
                        "version": "0.7.1",
                        "protocol": 22,
                        "capabilities": {
                            "live_handoff_preflight_v1": true,
                            "live_handoff_mixed_v1": true
                        }
                    }
                })),
                Method::ServerLiveHandoffPreflight(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "result": {"state": "unknown", "reason": "target_unconfirmed"}
                })),
                Method::ServerLiveHandoffMixed(_) => Ok(serde_json::json!({
                    "id": request.id,
                    "error": {"code": "handoff_failed", "message": "target unsupported"}
                })),
                other => panic!("unexpected fallback request: {other:?}"),
            }
        })
        .unwrap();
        assert_eq!(response["error"]["code"], "handoff_failed");
        assert_eq!(response["error"]["message"], "target unsupported");
        assert_eq!(requests.len(), 3);
    }
}
