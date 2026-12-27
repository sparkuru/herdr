use serde::Serialize;
use std::io::IsTerminal;

use crate::api;
use crate::api::client::ApiClientError;
use crate::extension_capabilities::{Capability, Node, Workspace};

pub(super) fn run_status_command(args: &[String]) -> std::io::Result<i32> {
    let Some((scope, json)) = parse_status_args(args) else {
        return Ok(2);
    };

    match scope {
        StatusScope::Full => print_full_status(json),
        StatusScope::Server => print_server_status(json),
        StatusScope::Client => {
            print_client_status(json)?;
            Ok(0)
        }
        StatusScope::Help => {
            print_status_help();
            Ok(0)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusScope {
    Full,
    Server,
    Client,
    Help,
}

fn parse_status_args(args: &[String]) -> Option<(StatusScope, bool)> {
    match args.first().map(|arg| arg.as_str()) {
        None => Some((StatusScope::Full, false)),
        Some("--json") if args.len() == 1 => Some((StatusScope::Full, true)),
        Some("server") => {
            parse_status_scope_args(args, StatusScope::Server, "herdr status server [--json]")
        }
        Some("client") => {
            parse_status_scope_args(args, StatusScope::Client, "herdr status client [--json]")
        }
        Some("help" | "--help" | "-h") => {
            if args.len() > 1 {
                print_status_help();
                return None;
            }
            Some((StatusScope::Help, false))
        }
        Some(_) => {
            print_status_help();
            None
        }
    }
}

fn parse_status_scope_args(
    args: &[String],
    scope: StatusScope,
    usage: &str,
) -> Option<(StatusScope, bool)> {
    match args.get(1).map(|arg| arg.as_str()) {
        None => Some((scope, false)),
        Some("--json") if args.len() == 2 => Some((scope, true)),
        _ => {
            eprintln!("usage: {usage}");
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ServerRuntimeStatus {
    Running {
        version: Option<String>,
        protocol: Option<u32>,
        capabilities: Option<crate::api::schema::ServerCapabilities>,
    },
    NotRunning,
}

#[derive(Serialize)]
struct StatusTarget<'a> {
    host: &'a str,
    os: &'a str,
    arch: &'a str,
    session: String,
    version: Option<String>,
    compatible: bool,
}

pub(crate) fn run_remote_status(
    target: &str,
    args: &[String],
    identity: Option<&std::path::Path>,
) -> std::io::Result<super::CommandOutcome> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        [flag] if matches!(flag.as_str(), "--help" | "-h" | "help") => {
            print_status_help();
            return Ok(super::CommandOutcome::Handled(0));
        }
        _ => {
            eprintln!(
                "usage: herdr --remote <target> [--session <name>] [-i <identity>] status [--json]"
            );
            return Ok(super::CommandOutcome::Handled(2));
        }
    };
    let session = crate::session::active_name()
        .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned());
    let remote = match crate::remote::remote_status(target, &session, identity) {
        Ok(status) => status,
        Err(error) => {
            if json {
                print_json(&serde_json::json!({
                    "target": {"host": target, "session": session},
                    "error": error.to_string(),
                }))?;
            } else {
                eprintln!("{}: {}", safe_label(target), safe_label(&error.to_string()));
                crate::remote::print_remote_error_hint(&error, target, identity);
            }
            return Ok(super::CommandOutcome::Handled(1));
        }
    };
    let server = if remote.server.running {
        ServerRuntimeStatus::Running {
            version: remote.server.version,
            protocol: remote.server.protocol,
            capabilities: remote.server.capabilities,
        }
    } else {
        ServerRuntimeStatus::NotRunning
    };
    let destination = StatusTarget {
        host: target,
        os: remote.os,
        arch: remote.arch,
        session,
        version: remote.version,
        compatible: remote.compatible,
    };
    print_report(json, &server, destination, true)?;
    Ok(super::CommandOutcome::Handled(0))
}

fn print_full_status(json: bool) -> std::io::Result<i32> {
    let server = read_server_runtime_status()?;
    let destination = StatusTarget {
        host: "local",
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        session: crate::session::active_name()
            .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned()),
        version: Some(crate::build_info::version()),
        compatible: true,
    };
    print_report(json, &server, destination, false)?;
    Ok(0)
}

fn safe_label(value: &str) -> String {
    value.chars().filter(|ch| !ch.is_control()).collect()
}

fn print_report(
    json: bool,
    server: &ServerRuntimeStatus,
    target: StatusTarget<'_>,
    remote: bool,
) -> std::io::Result<()> {
    let mut summary = server_status_json(server);
    if remote {
        summary.socket = format!("ssh://{}/{}", target.host, target.session);
        summary.session = Some(target.session.clone());
        summary.server_binary_stale = match server {
            ServerRuntimeStatus::Running { version, .. } => version
                .as_ref()
                .zip(target.version.as_ref())
                .map(|(running, installed)| running != installed),
            ServerRuntimeStatus::NotRunning => Some(false),
        };
    }
    let update = UpdateStatusJson {
        restart_needed: summary.restart_needed,
        server_binary_stale: summary.server_binary_stale,
    };
    let config = crate::config::Config::load().config;
    let mut workspace = Workspace::evaluate(
        summary.running,
        summary
            .capabilities
            .as_ref()
            .and_then(|c| c.workspace_files),
        remote || super::target::is_remote(),
        config.kitty_graphics_enabled(),
    );
    if config.kitty_graphics_enabled()
        && matches!(workspace.image, Capability::Limited(_))
        && matches!(crate::client::preview_status(), Some(Ok(())))
    {
        workspace.image = Capability::Available;
    }
    let extensions = vec![workspace.into_node()];
    if json {
        return print_json(&FullStatusJson {
            extensions,
            target,
            client: client_status_json(&config),
            server: summary,
            update,
        });
    }

    println!("client:");
    println!("  version: {}", crate::build_info::version());
    println!("  protocol: {}", crate::protocol::PROTOCOL_VERSION);
    println!(
        "  endpoint_protocol_generation: {}",
        crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION
    );
    println!();
    println!("target:");
    println!("  host: {}", safe_label(target.host));
    println!("  session: {}", target.session);
    println!("  platform: {}-{}", target.os, target.arch);
    if remote {
        println!(
            "  binary_version: {}",
            safe_label(option_label(target.version.as_deref()))
        );
        println!("  binary_compatible: {}", yes_no(Some(target.compatible)));
    }
    println!();
    println!("server:");
    print_server_status_body(server, "  ", &summary.socket);
    println!();
    let color = std::io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var("TERM").as_deref() != Ok("dumb");
    println!("{}", extension_tree(&extensions, color));
    println!("update:");
    println!("  restart_needed: {}", yes_no(update.restart_needed));
    println!(
        "  server_binary_stale: {}",
        yes_no(update.server_binary_stale)
    );
    Ok(())
}

pub(super) fn extension_tree(extensions: &[Node], color: bool) -> String {
    fn draw(output: &mut String, nodes: &[Node], prefix: &str, color: bool) {
        for (index, node) in nodes.iter().enumerate() {
            let last = index + 1 == nodes.len();
            output.push_str(prefix);
            output.push_str(if last { "└── " } else { "├── " });
            match node {
                Node::Group { name, children } => {
                    output.push_str(name);
                    output.push_str("/\n");
                    let indent = if last { "    " } else { "│   " };
                    draw(output, children, &format!("{prefix}{indent}"), color);
                }
                Node::Leaf { name, capability } => {
                    let (symbol, ansi, reason) = match capability {
                        Capability::Available => ("✓", "\x1b[32m", None),
                        Capability::Limited(why) => ("~", "\x1b[33m", Some(why)),
                        Capability::Unavailable(why) => ("✗", "\x1b[31m", Some(why)),
                        Capability::Disabled(why) => ("−", "\x1b[90m", Some(why)),
                        Capability::Unknown(why) => ("?", "\x1b[33m", Some(why)),
                    };
                    if color {
                        output.push_str(ansi);
                    }
                    output.push_str(symbol);
                    if color {
                        output.push_str("\x1b[0m");
                    }
                    output.push(' ');
                    output.push_str(name);
                    if let Some(reason) = reason {
                        output.push_str("  ");
                        output.push_str(reason);
                    }
                    output.push('\n');
                }
            }
        }
    }

    let mut output = String::from("extensions\n");
    draw(&mut output, extensions, "", color);
    output
}

fn print_server_status(json: bool) -> std::io::Result<i32> {
    let server = read_server_runtime_status()?;
    if json {
        print_json(&server_status_json(&server))?;
        return Ok(0);
    }
    print_server_status_body(&server, "", &super::target::socket_label());
    Ok(0)
}

fn print_client_status(json: bool) -> std::io::Result<()> {
    if json {
        print_json(&client_status_json(&crate::config::Config::load().config))?;
        return Ok(());
    }

    println!("version: {}", crate::build_info::version());
    println!("protocol: {}", crate::protocol::PROTOCOL_VERSION);
    println!(
        "endpoint_protocol_generation: {}",
        crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION
    );
    println!("binary: {}", current_exe_label());
    Ok(())
}

fn print_server_status_body(server: &ServerRuntimeStatus, indent: &str, socket: &str) {
    match server {
        ServerRuntimeStatus::Running {
            version,
            protocol,
            capabilities,
        } => {
            println!("{indent}status: running");
            println!(
                "{indent}version: {}",
                safe_label(option_label(version.as_deref()))
            );
            println!(
                "{indent}endpoint_compatible: {}",
                endpoint_compatibility_label(capabilities.as_ref())
            );
            println!("{indent}private_protocol: {}", protocol_label(*protocol));
            println!(
                "{indent}private_protocol_compatible: {}",
                compatibility_label(*protocol)
            );
            println!("{indent}socket: {}", safe_label(socket));
        }
        ServerRuntimeStatus::NotRunning => {
            println!("{indent}status: not running");
            println!("{indent}socket: {}", safe_label(socket));
        }
    }
}

fn read_server_runtime_status() -> std::io::Result<ServerRuntimeStatus> {
    match super::target::server_status(&super::target::api_client()?) {
        Ok(status) => Ok(ServerRuntimeStatus::Running {
            version: status.version,
            protocol: status.protocol,
            capabilities: status.capabilities,
        }),
        Err(err) if super::target::is_remote() => Err(super::target::remote_error(
            super::api_client_error_to_io(err),
        )),
        Err(ApiClientError::Io(err)) if super::server_not_running_error(&err) => {
            Ok(ServerRuntimeStatus::NotRunning)
        }
        Err(err) => Err(super::api_client_error_to_io(err)),
    }
}

fn option_label(value: Option<&str>) -> &str {
    value.unwrap_or("unknown")
}

fn protocol_label(protocol: Option<u32>) -> String {
    protocol
        .map(|value| value.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

fn compatibility_label(protocol: Option<u32>) -> &'static str {
    match protocol {
        Some(protocol) if protocol == crate::protocol::PROTOCOL_VERSION => "yes",
        Some(_) => "no",
        None => "unknown",
    }
}

fn endpoint_compatibility_label(
    capabilities: Option<&crate::api::schema::ServerCapabilities>,
) -> &'static str {
    match capabilities.and_then(|value| value.endpoint_protocol_generation) {
        Some(generation)
            if generation == crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION =>
        {
            "yes"
        }
        Some(_) => "no",
        None => "unknown",
    }
}

fn yes_no(flag: Option<bool>) -> &'static str {
    match flag {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
}

#[derive(Serialize)]
struct FullStatusJson<'a> {
    target: StatusTarget<'a>,
    extensions: Vec<Node>,
    client: ClientStatusJson,
    server: ServerStatusJson,
    update: UpdateStatusJson,
}

#[derive(Serialize)]
struct ClientStatusJson {
    version: String,
    channel: &'static str,
    protocol: u32,
    endpoint_protocol_generation: u32,
    endpoint_capabilities: Vec<&'static str>,
    remote_host_bridge: bool,
    remote_bridge_idle_timeout: bool,
    remote_endpoint_probe_v1: bool,
    binary: String,
    session: Option<String>,
}

#[derive(Serialize)]
struct ServerStatusJson {
    status: &'static str,
    running: bool,
    version: Option<String>,
    protocol: Option<u32>,
    capabilities: Option<ServerCapabilitiesJson>,
    compatible: Option<bool>,
    endpoint_compatible: Option<bool>,
    socket: String,
    session: Option<String>,
    restart_needed: Option<bool>,
    server_binary_stale: Option<bool>,
}

#[derive(Serialize)]
struct ServerCapabilitiesJson {
    terminal_discovery_v1: bool,
    deferred_handoff_v1: bool,
    live_handoff: bool,
    detached_server_daemon: bool,
    endpoint_protocol_generation: Option<u32>,
    surface_interest: bool,
    health_check: bool,
    ssh_agent_registration: bool,
    workspace_files: Option<api::schema::WorkspaceFileCapabilities>,
}

#[derive(Serialize)]
struct UpdateStatusJson {
    restart_needed: Option<bool>,
    server_binary_stale: Option<bool>,
}

fn client_status_json(config: &crate::config::Config) -> ClientStatusJson {
    ClientStatusJson {
        version: crate::build_info::version(),
        channel: config.update.channel.as_str(),
        protocol: crate::protocol::PROTOCOL_VERSION,
        endpoint_protocol_generation: crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION,
        endpoint_capabilities: vec![
            crate::protocol::endpoint::SURFACE_INTEREST_CAPABILITY,
            crate::protocol::endpoint::PRESENTATION_EFFECTS_FENCE_CAPABILITY,
            crate::protocol::endpoint::HEALTH_CHECK_CAPABILITY,
        ],
        remote_host_bridge: true,
        remote_bridge_idle_timeout: crate::platform::REMOTE_BRIDGE_IDLE_TIMEOUT_SUPPORTED,
        remote_endpoint_probe_v1: true,
        binary: current_exe_label(),
        session: crate::session::active_name(),
    }
}

fn server_status_json(server: &ServerRuntimeStatus) -> ServerStatusJson {
    let mut status = match server {
        ServerRuntimeStatus::Running {
            version,
            protocol,
            capabilities,
        } => ServerStatusJson {
            status: "running",
            running: true,
            version: version.clone(),
            protocol: *protocol,
            capabilities: capabilities
                .as_ref()
                .map(|capabilities| ServerCapabilitiesJson {
                    terminal_discovery_v1: capabilities.terminal_discovery_v1,
                    deferred_handoff_v1: capabilities.deferred_handoff_v1,
                    live_handoff: capabilities.live_handoff,
                    detached_server_daemon: capabilities.detached_server_daemon,
                    endpoint_protocol_generation: capabilities.endpoint_protocol_generation,
                    surface_interest: capabilities.surface_interest,
                    health_check: capabilities.health_check,
                    ssh_agent_registration: capabilities.ssh_agent_registration,
                    workspace_files: capabilities.workspace_files,
                }),
            compatible: protocol.map(|value| value == crate::protocol::PROTOCOL_VERSION),
            endpoint_compatible: capabilities.as_ref().and_then(|capabilities| {
                capabilities.endpoint_protocol_generation.map(|generation| {
                    generation == crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION
                })
            }),
            socket: api::socket_path().display().to_string(),
            session: crate::session::active_name(),
            restart_needed: restart_needed_bool(server),
            server_binary_stale: server_binary_stale_bool(server),
        },
        ServerRuntimeStatus::NotRunning => ServerStatusJson {
            status: "not_running",
            running: false,
            version: None,
            protocol: None,
            capabilities: None,
            compatible: None,
            endpoint_compatible: None,
            socket: api::socket_path().display().to_string(),
            session: crate::session::active_name(),
            restart_needed: Some(false),
            server_binary_stale: Some(false),
        },
    };
    if let Some((_, session)) = super::target::remote_identity() {
        status.socket = super::target::socket_label();
        status.session = Some(session);
        status.server_binary_stale = None;
    }
    status
}

fn restart_needed_bool(server: &ServerRuntimeStatus) -> Option<bool> {
    match server {
        ServerRuntimeStatus::Running { capabilities, .. } => Some(
            capabilities
                .as_ref()
                .and_then(|value| value.endpoint_protocol_generation)
                != Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
        ),
        ServerRuntimeStatus::NotRunning => Some(false),
    }
}

fn server_binary_stale_bool(server: &ServerRuntimeStatus) -> Option<bool> {
    match server {
        ServerRuntimeStatus::Running { version, .. } => version
            .as_deref()
            .map(|version| version != crate::build_info::version()),
        ServerRuntimeStatus::NotRunning => Some(false),
    }
}

fn print_json(value: &impl Serialize) -> std::io::Result<()> {
    println!("{}", serde_json::to_string(value)?);
    Ok(())
}

fn current_exe_label() -> String {
    std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|err| format!("unknown ({err})"))
}

fn print_status_help() {
    eprintln!("herdr status commands:");
    eprintln!(
        "  herdr --remote <target> [-i <identity>] status [--json]  inspect without installing or starting Herdr"
    );
    eprintln!("  herdr status [--json]         show local client and running server status");
    eprintln!("  herdr status server [--json]  show running server status");
    eprintln!("  herdr status client [--json]  show local client binary status");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running_server(
        version: Option<&str>,
        endpoint_generation: Option<u32>,
    ) -> ServerRuntimeStatus {
        ServerRuntimeStatus::Running {
            version: version.map(str::to_owned),
            protocol: Some(crate::protocol::PROTOCOL_VERSION),
            capabilities: Some(crate::api::schema::ServerCapabilities {
                terminal_discovery_v1: false,
                deferred_handoff_v1: false,
                live_handoff: true,
                detached_server_daemon: true,
                endpoint_protocol_generation: endpoint_generation,
                surface_interest: true,
                health_check: true,
                ssh_agent_registration: false,
                workspace_files: None,
            }),
        }
    }

    #[test]
    fn status_tree_separates_client_limits_from_target_reports() {
        let features = api::schema::WorkspaceFileCapabilities {
            files: true,
            preview: true,
            git: false,
            search: true,
            literal_search: Some(true),
            image: Some(true),
        };
        let local = Workspace::evaluate(true, Some(features), false, true);
        assert_eq!(local.plain_text, Capability::Available);
        assert_eq!(local.highlight, Capability::Available);
        assert!(matches!(local.image, Capability::Limited(_)));
        let text = extension_tree(&[local.into_node()], false);
        assert!(text.contains("extensions\n└── workspace/\n    ├── ✓ files\n"));
        assert!(text.contains("    ├── preview/\n    │   ├── ✓ plain_text\n"));
        assert!(text.ends_with("    ├── ✗ git  requires git on target\n    └── ✓ search\n"));
        assert!(!text.contains('\x1b'));

        let disabled = Workspace::evaluate(true, Some(features), false, false);
        assert!(matches!(disabled.image, Capability::Limited(_)));
        assert!(matches!(
            Workspace::evaluate(true, Some(features), true, true).image,
            Capability::Limited(_)
        ));
        assert!(matches!(
            Workspace::evaluate(false, Some(features), true, true).image,
            Capability::Unknown(_)
        ));
        let mut opted_out = features;
        opted_out.image = Some(false);
        let opted_out = Workspace::evaluate(true, Some(opted_out), true, true);
        assert!(matches!(opted_out.image, Capability::Disabled(_)));
        let old = Workspace::evaluate(true, None, true, true);
        assert_eq!(
            old.files,
            Capability::Unknown("server did not report capabilities")
        );
        let colored = extension_tree(
            &[disabled.into_node(), old.into_node(), opted_out.into_node()],
            true,
        );
        for mark in [
            "\x1b[32m✓",
            "\x1b[31m✗",
            "\x1b[33m?",
            "\x1b[33m~",
            "\x1b[90m−",
        ] {
            assert!(colored.contains(&format!("{mark}\x1b[0m")));
        }
    }

    #[test]
    fn status_limited_search_requires_explicit_target_support() {
        let old = serde_json::json!({
            "files": true, "preview": true, "git": false, "search": false
        });
        let mut features: api::schema::WorkspaceFileCapabilities =
            serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(features).unwrap(), old);
        let old_server = Workspace::evaluate(true, Some(features), true, true);
        assert!(matches!(old_server.search, Capability::Unavailable(_)));

        features.literal_search = Some(true);
        let fallback = Workspace::evaluate(true, Some(features), true, true);
        assert_eq!(fallback.files, Capability::Available);
        assert_eq!(fallback.plain_text, Capability::Available);
        assert!(matches!(fallback.git, Capability::Unavailable(_)));
        let node = fallback.into_node();
        let json = serde_json::to_value(&node).unwrap();
        let search = &json["children"][3];
        assert_eq!(search["status"], "limited");
        assert!(search["reason"].as_str().unwrap().contains("literal"));
        assert!(extension_tree(&[node], false).contains("~ search  rg unavailable"));

        features.search = true;
        let preferred = Workspace::evaluate(true, Some(features), true, true);
        assert_eq!(preferred.search, Capability::Available);
    }

    #[test]
    fn status_exposes_ssh_agent_registration() {
        let server = running_server(Some("test"), None);
        let value = serde_json::to_value(server_status_json(&server)).unwrap();
        assert_eq!(value["capabilities"]["ssh_agent_registration"], false);
    }

    #[test]
    fn stale_compatible_server_does_not_require_restart() {
        let server = running_server(
            Some("0.0.0-old"),
            Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
        );

        assert_eq!(restart_needed_bool(&server), Some(false));
        assert_eq!(server_binary_stale_bool(&server), Some(true));
    }

    #[test]
    fn server_without_endpoint_baseline_requires_restart() {
        let server = running_server(Some(crate::build_info::version().as_str()), None);

        assert_eq!(restart_needed_bool(&server), Some(true));
        assert_eq!(server_binary_stale_bool(&server), Some(false));
    }
}
