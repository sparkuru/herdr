//! Blocking local session operations shared by CLI and background TUI jobs.
//! A move is always a single request to the destination. Never replay it.
mod command;
mod sidebar;

pub(super) use sidebar::agent_takeover;

use std::path::Path;
use std::time::{Duration, Instant};

use crate::api::client::{parse_response_value, ApiClient, ConnectionTarget};
use crate::api::schema::{
    GroupTakeoverParams, Method, PaneInfo, PoolMember, Request, ResponseResult, WorkspaceInfo,
};
use crate::client::SidebarMigration;
use crate::ipc::SocketFileIdentity;
use crate::server::socket_paths;
use crate::session;
use crate::terminal::TerminalId;

pub(crate) use command::Family;

const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const MOVE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Terminal(String),
    // A pool selection must never follow the terminal into an attached pane.
    Background(String),
    Tab(String),
    Workspace(String),
}

fn active_session() -> Result<String, String> {
    if super::target::is_remote()
        || std::env::var_os(crate::remote::REMOTE_KEYBINDINGS_ENV_VAR).is_some()
    {
        return Err("Cross-session operations require a local connection".into());
    }
    // A relative or empty explicit home would silently resolve to a different home.
    if std::env::var_os(crate::home::HERDR_HOME_ENV_VAR)
        .is_some_and(|root| !Path::new(&root).is_absolute())
    {
        return Err("Cross-session operations require an absolute HERDR_HOME".into());
    }
    let active = match std::env::var(session::SESSION_ENV_VAR) {
        Ok(name) => name,
        Err(std::env::VarError::NotPresent) => session::DEFAULT_SESSION_NAME.to_owned(),
        Err(_) => return Err("Invalid HERDR_SESSION".into()),
    };
    let name = session::parse_target_name(&active)?;
    // Reject custom sockets before enumerating or probing the local home.
    if !session::explicit_session_requested()
        && [
            crate::api::SOCKET_PATH_ENV_VAR,
            socket_paths::CLIENT_SOCKET_PATH_ENV_VAR,
        ]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|path| path.to_str().is_none()))
    {
        return Err("Invalid local socket override".into());
    }
    if session::api_socket_path_for(name.as_deref()) != crate::api::socket_path()
        || session::client_socket_path_for(name.as_deref()) != socket_paths::client_socket_path()
    {
        return Err("Cross-session operations require standard local session sockets".into());
    }
    super::stop_all::raw_session_paths(name.as_deref())?;
    Ok(active)
}

fn require_active(active: &str) -> Result<(), String> {
    if active != active_session()? {
        return Err("The selected session is no longer active".into());
    }
    Ok(())
}

fn client(name: &str) -> Result<ApiClient, String> {
    let session = session::parse_target_name(name)?;
    let (path, _) = super::stop_all::raw_session_paths(session.as_deref())?;
    Ok(ApiClient::for_target(ConnectionTarget::SocketPath(path)))
}

// Pipe timeouts are best-effort on Windows. Bound the caller's wait even there.
fn bounded<T: Send + 'static>(
    timeout: Duration,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    crate::thread_spawn::spawn_named("herdr-organization", move || {
        let _ = tx.send(work());
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(timeout).map_err(|e| e.to_string())?
}

fn request(client: &ApiClient, method: Method) -> Result<serde_json::Value, String> {
    let mutation = matches!(
        method,
        Method::GroupTakeover(_) | Method::TabMoveV1(_) | Method::PaneRelocate(_)
    );
    let timeout = if mutation {
        MOVE_TIMEOUT
    } else {
        QUERY_TIMEOUT
    };
    let client = client.clone();
    let request = Request {
        id: format!("cli:{}", method.operation().name),
        method,
    };
    let deadline = Instant::now() + timeout;
    bounded(timeout, move || {
        let status = client
            .status_with_timeout(QUERY_TIMEOUT)
            .map_err(|e| e.to_string())?;
        if status.protocol != Some(crate::protocol::PROTOCOL_VERSION) {
            return Err("Incompatible server protocol".into());
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("Session request timed out before dispatch")?;
        let value = client
            .request_value_with_timeout(&request, remaining)
            .map_err(|e| e.to_string())?;
        if value.get("id").and_then(|id| id.as_str()) != Some(request.id.as_str()) {
            return Err("Mismatched session reply".into());
        }
        Ok(value)
    })
    .map_err(|e| {
        if mutation {
            format!("{e}. Check the source and destination before retrying.")
        } else {
            e
        }
    })
}

fn query(name: &str, method: Method) -> Result<ResponseResult, String> {
    let value = request(&client(name)?, method).map_err(|e| format!("Session {name}: {e}"))?;
    parse_response_value(value)
        .map(|reply| reply.result)
        .map_err(|e| format!("Session {name}: {e}"))
}

pub(crate) fn sessions(active: &str) -> Result<Vec<String>, String> {
    require_active(active)?;
    let active = active.to_owned();
    bounded(QUERY_TIMEOUT, move || {
        let mut errors = Vec::new();
        let names = super::stop_all::session_names(&mut errors);
        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }
        let mut running = Vec::new();
        for name in names {
            let name = name.unwrap_or_else(|| session::DEFAULT_SESSION_NAME.to_owned());
            if name != active && super::stop_all::socket_reachable(&client(&name)?.socket_path()) {
                running.push(name);
            }
        }
        Ok(running)
    })
}

pub(crate) fn workspaces(name: &str) -> Result<Vec<WorkspaceInfo>, String> {
    active_session()?;
    match query(name, Method::WorkspaceList(Default::default()))? {
        ResponseResult::WorkspaceList { workspaces } => Ok(workspaces),
        _ => Err("Expected workspace.list response".into()),
    }
}

pub(crate) fn pool(name: &str) -> Result<Vec<PoolMember>, String> {
    active_session()?;
    match query(name, Method::AgentPool(Default::default()))? {
        ResponseResult::AgentPool { terminals } => Ok(terminals),
        _ => Err("Expected agent.pool.v1 response".into()),
    }
}

fn panes(name: &str) -> Result<Vec<PaneInfo>, String> {
    match query(name, Method::PaneList(Default::default()))? {
        ResponseResult::PaneList { panes } => Ok(panes),
        _ => Err("Expected pane.list response".into()),
    }
}

/// This is the same boot identity as the client-shell snapshot, including
/// servers without any mounted plugin panels.
pub(crate) fn boot_id(name: &str) -> Result<String, String> {
    active_session()?;
    match query(name, Method::TerminalInstanceList(Default::default()))? {
        ResponseResult::TerminalInstanceList { boot_id, .. } if !boot_id.is_empty() => Ok(boot_id),
        _ => Err(format!(
            "Cannot verify the running server for session {name}"
        )),
    }
}

#[derive(PartialEq, Eq)]
struct Binding {
    socket: SocketFileIdentity,
    boot: String,
}

fn identity(name: &str) -> Result<Binding, String> {
    let socket = crate::ipc::socket_file_identity(&client(name)?.socket_path())
        .map_err(|e| format!("Session {name} unavailable: {e}"))?;
    Ok(Binding {
        socket,
        boot: boot_id(name)?,
    })
}

fn probe(name: &str) -> Result<Binding, String> {
    let binding = identity(name)?;
    match query(name, Method::AgentTakeoverProbe(Default::default()))? {
        ResponseResult::Ok {} => Ok(binding),
        _ => Err(format!("Takeover unavailable in session {name}")),
    }
}

fn start_new(name: &str) -> Result<(), String> {
    let session = session::parse_target_name(name)?.ok_or("Cannot create the default session")?;
    let (api, socket) = super::stop_all::raw_session_paths(Some(&session))?;
    let dir = session::data_dir_for(Some(&session));
    super::stop_all::reject_socket_symlink_ancestors(&dir)?;
    let run = socket.parent().ok_or("Missing session run directory")?;
    if run.try_exists().map_err(|e| e.to_string())? {
        return Err(format!("Session {name} already has a runtime directory"));
    }

    // Reserve the name atomically. Never start a stopped session with saved state.
    let parent = dir.parent().ok_or("Missing session data directory")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    std::fs::create_dir(&dir).map_err(|e| format!("Cannot create session {name}: {e}"))?;
    let mut command = new_session_command(name)?;
    crate::platform::launch_server_daemon_command(&mut command).map_err(|e| e.to_string())?;

    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if api.exists() && socket.exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!(
        "Session {name} startup timed out. Check 'herdr session list'."
    ))
}

fn new_session_command(name: &str) -> Result<std::process::Command, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = crate::server::autodetect::build_server_daemon_command(exe);
    command
        // The import supplies the first workspace. Do not seed a separate shell.
        .env_remove(crate::server::autodetect::STARTUP_CWD_ENV_VAR)
        .env_remove(crate::api::SOCKET_PATH_ENV_VAR)
        .env_remove(socket_paths::CLIENT_SOCKET_PATH_ENV_VAR)
        .env_remove(session::SESSION_ENV_VAR)
        .args(["--session", name]);
    Ok(command)
}

fn takeover(
    from: &str,
    source: Source,
    workspace_id: Option<String>,
    expected_source_server: String,
) -> Method {
    let mut params = GroupTakeoverParams {
        expected_source_server,
        require_pooled: matches!(source, Source::Background(_)),
        from: from.to_owned(),
        source_workspace_id: None,
        tab_id: None,
        terminal_id: None,
        workspace_id,
    };
    match source {
        Source::Terminal(id) | Source::Background(id) => params.terminal_id = Some(id),
        Source::Tab(id) => params.tab_id = Some(id),
        Source::Workspace(id) => params.source_workspace_id = Some(id),
    }
    Method::GroupTakeover(params)
}

fn transfer(
    from: &str,
    binding: Binding,
    source: Source,
    target: &str,
    workspace: Option<String>,
    selected: &[PaneInfo],
) -> Result<PaneInfo, String> {
    let destination = probe(target)?;
    if let Some(id) = &workspace {
        if !workspaces(target)?.iter().any(|ws| ws.workspace_id == *id) {
            return Err(format!("No current workspace {id} in session {target}"));
        }
    }
    let migration = (!selected.is_empty()).then(|| {
        let whole = match &source {
            Source::Workspace(id) if workspace.is_none() => Some(id.as_str()),
            _ => None,
        };
        SidebarMigration::capture(from, target, whole, selected)
    });
    if identity(from)? != binding || identity(target)? != destination {
        return Err("Session changed during selection. Refresh both sessions.".into());
    }
    let method = takeover(from, source, workspace, binding.boot);
    match query(target, method)? {
        ResponseResult::PaneInfo { pane } => {
            if let Some(migration) = migration {
                sidebar::finish(migration, target, &destination, &pane);
            }
            Ok(pane)
        }
        _ => Err("Unexpected takeover result. Check both sessions before retrying.".into()),
    }
}

pub(crate) fn move_to(
    active: &str,
    source: Source,
    target: &str,
    create: bool,
    workspace: Option<String>,
) -> Result<PaneInfo, String> {
    require_active(active)?;
    validate_destination(active, target, create, workspace.as_deref())?;
    let binding = probe(active)?;
    let selected: Vec<_> = if matches!(source, Source::Background(_)) {
        Vec::new()
    } else {
        panes(active)?
            .into_iter()
            .filter(|pane| match &source {
                Source::Terminal(id) => TerminalId::valid_str(id) && pane.terminal_id == *id,
                Source::Tab(id) => pane.tab_id == *id,
                Source::Workspace(id) => pane.workspace_id == *id,
                Source::Background(_) => false,
            })
            .collect()
    };
    let source = match source {
        Source::Background(id) | Source::Terminal(id) if selected.is_empty() => {
            require_pooled(active, &id)?;
            Source::Background(id)
        }
        _ if selected.is_empty() => {
            return Err(format!("Source no longer attached in session {active}"));
        }
        attached => attached,
    };
    if create {
        start_new(target)?;
    }
    transfer(active, binding, source, target, workspace, &selected)
}

fn validate_destination(
    active: &str,
    target: &str,
    create: bool,
    workspace: Option<&str>,
) -> Result<(), String> {
    let name = session::parse_target_name(target)?;
    if active == target {
        return Err("Choose a different session".into());
    }
    if create && (name.is_none() || workspace.is_some()) {
        return Err("A new named session requires a new workspace".into());
    }
    Ok(())
}

pub(crate) fn import_background(
    active: &str,
    from: &str,
    terminal_id: String,
    workspace: Option<String>,
) -> Result<PaneInfo, String> {
    require_active(active)?;
    validate_destination(active, from, false, None)?;
    let binding = probe(from)?;
    require_pooled(from, &terminal_id)?;
    transfer(
        from,
        binding,
        Source::Background(terminal_id),
        active,
        workspace,
        &[],
    )
}

fn require_pooled(from: &str, id: &str) -> Result<(), String> {
    if !TerminalId::valid_str(id) || !pool(from)?.iter().any(|member| member.terminal_id == id) {
        return Err(format!(
            "Terminal no longer in the background in session {from}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn takeover_keeps_source_session_and_exactly_one_selector() {
        for (source, workspace, mut params) in [
            (
                Source::Tab("w1:t2".into()),
                Some("w3".into()),
                json!({"from":"review","tab_id":"w1:t2","workspace_id":"w3"}),
            ),
            (
                Source::Workspace("w1".into()),
                None,
                json!({"from":"review","source_workspace_id":"w1"}),
            ),
            (
                Source::Terminal("term_12345678abc".into()),
                None,
                json!({"from":"review","terminal_id":"term_12345678abc"}),
            ),
            (
                Source::Background("term_12345678abc".into()),
                None,
                json!({"from":"review","terminal_id":"term_12345678abc","require_pooled":true}),
            ),
            (
                Source::Background("term_12345678abc".into()),
                Some("w3".into()),
                json!({"from":"review","terminal_id":"term_12345678abc","workspace_id":"w3","require_pooled":true}),
            ),
        ] {
            let method = takeover("review", source, workspace, "server-a".into());
            params["expected_source_server"] = json!("server-a");
            assert_eq!(
                serde_json::to_value(method).unwrap(),
                json!({"method":"group.takeover.v1","params":params})
            );
        }
    }

    #[test]
    fn destination_validation_distinguishes_default_from_a_new_named_session() {
        assert!(validate_destination("review", "default", false, Some("w1")).is_ok());
        assert!(validate_destination("review", "default", true, None).is_err());
        assert!(validate_destination("review", "review", false, None).is_err());
        assert!(validate_destination("review", "../default", false, None).is_err());
        assert!(validate_destination("default", "review", true, Some("w1")).is_err());
        assert!(validate_destination("default", "review", true, None).is_ok());
    }

    #[test]
    fn new_session_does_not_inherit_the_source_endpoints_or_start_a_shell() {
        let command = new_session_command("review").unwrap();
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert_eq!(args, ["server", "--session", "review"]);
        for key in [
            crate::api::SOCKET_PATH_ENV_VAR,
            socket_paths::CLIENT_SOCKET_PATH_ENV_VAR,
            session::SESSION_ENV_VAR,
            crate::server::autodetect::STARTUP_CWD_ENV_VAR,
        ] {
            assert!(command.get_envs().any(|(k, v)| k == key && v.is_none()));
        }
    }

    #[cfg(unix)]
    #[test]
    fn outdated_server_receives_only_a_probe() {
        use interprocess::local_socket::traits::Listener as _;
        use std::io::{BufRead, BufReader, Write};

        let path = std::env::temp_dir().join(format!("{}.sock", TerminalId::alloc()));
        let listener = crate::ipc::bind_private_local_listener(&path).unwrap();
        let server = std::thread::spawn(move || {
            let mut stream = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream).read_line(&mut line).unwrap();
            let ping: Request = serde_json::from_str(&line).unwrap();
            assert!(matches!(ping.method, Method::Ping(_)));
            let reply = json!({
                "id": ping.id,
                "result": {"type":"pong", "protocol":0, "version":"old"}
            });
            writeln!(stream, "{reply}").unwrap();
        });
        let client = ApiClient::for_target(ConnectionTarget::SocketPath(path.clone()));
        let method = takeover("review", Source::Workspace("w1".into()), None, "old".into());
        let error = request(&client, method).unwrap_err();
        assert!(error.contains("Incompatible server protocol"), "{error}");
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
