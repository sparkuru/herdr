//! Same-user observations only. Never use the recovery or claim path here.
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::{batch, handoff::HandoffManifest, registration};
use crate::api::client::{ApiClient, ApiClientError, ConnectionTarget};
use crate::api::schema::{
    EmptyParams, Method, Request, ResponseResult, SuccessResponse, TerminalHostInfo as Info,
    TerminalHostState as State,
};
use crate::platform::pty_supervisor::runtime::{self, Ticket};
use crate::{api, session};

fn row(session: &str, terminal_id: Option<String>, pane_id: Option<String>) -> Info {
    Info {
        session: session.to_owned(),
        terminal_id,
        pane_id,
        host_id: None,
        child_pid: None,
        generation: None,
        state: State::SnapshotOnly,
    }
}

fn observe(mut info: Info, ticket: &Ticket) -> Info {
    info.state = State::Unreachable;
    // Neither a PID nor a cached controller is evidence of the current host.
    if let Ok(status) = ticket.inspect() {
        if status.generation == ticket.generation && status.exit.is_none() {
            info.host_id = Some(format!(
                "{:x}",
                Sha256::digest(ticket.host_key().as_bytes())
            ));
            info.child_pid = Some(status.pid);
            info.generation = Some(status.generation);
            info.state = if status.owner.is_some() {
                State::Online
            } else {
                State::Waiting
            };
        }
    }
    info
}

pub(super) fn reply(app: &crate::app::App, msg: api::ApiRequestMessage) {
    // Keep slow or unavailable control endpoints off the main server loop.
    static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let Ok(permit) = PROBES.try_acquire() else {
        let response = api::schema::ErrorResponse {
            id: msg.request.id,
            error: api::schema::ErrorBody {
                code: "busy".into(),
                message: "terminal discovery in progress".into(),
            },
        };
        let _ = msg
            .respond_to
            .send(serde_json::to_string(&response).unwrap_or_default());
        return;
    };
    let name = session::active_name().unwrap_or_else(|| session::DEFAULT_SESSION_NAME.into());
    let bindings = app.state.terminal_bindings();
    let mut probes = Vec::new();
    for id in app.state.terminals.keys() {
        let mut info = row(&name, Some(id.to_string()), bindings.get(id).cloned());
        let ticket = match app.terminal_runtimes.get(id) {
            None => None,
            Some(runtime) => {
                let Some(link) = runtime.supervisor() else {
                    continue;
                };
                info.state = State::Unreachable;
                link.ticket().ok()
            }
        };
        probes.push((info, ticket));
    }
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let terminals = probes
            .into_iter()
            .map(|(info, ticket)| match ticket {
                Some(ticket) => observe(info, &ticket),
                None => info,
            })
            .collect();
        let response = SuccessResponse {
            id: msg.request.id,
            result: ResponseResult::TerminalHostList { terminals },
        };
        let _ = msg
            .respond_to
            .send(serde_json::to_string(&response).unwrap_or_default());
    });
}

fn rows(name: &str, snapshot: &crate::persist::SessionSnapshot) -> Vec<(u32, Info)> {
    let mut result = Vec::new();
    for ws in &snapshot.workspaces {
        for tab in &ws.tabs {
            for (id, pane) in &tab.panes {
                let public = ws
                    .id
                    .as_deref()
                    .zip(ws.public_pane_numbers.get(id))
                    .map(|(ws, number)| crate::workspace::public_pane_id_for_number(ws, *number));
                let terminal = pane
                    .terminal_id
                    .as_ref()
                    .filter(|id| id.valid())
                    .map(ToString::to_string);
                result.push((*id, row(name, terminal, public)));
            }
        }
    }
    result
}

fn offline(name: Option<&str>, socket: &Path) -> io::Result<Vec<Info>> {
    let display = name.unwrap_or(session::DEFAULT_SESSION_NAME);
    let boot = batch::boot_id()?;
    let mut result = Vec::new();
    if let Some(dir) = runtime::records_dir(socket)? {
        let mut active = Vec::new();
        let mut checkpoint = None;
        let mut known = std::collections::HashSet::new();
        if let Some(bytes) = runtime::read_checkpoint(socket)? {
            if batch::runtime_boot(&bytes)?.is_none_or(|id| id == boot) {
                let mut manifest: HandoffManifest = serde_json::from_slice(&bytes)
                    .map_err(|_| io::Error::other("invalid private terminal checkpoint"))?;
                registration::check_scope(socket, &manifest)?;
                super::headless::validate_mapping(&manifest)?;
                let mut saved_rows = rows(display, &manifest.snapshot);
                if let Some(identity) = &manifest.recovery {
                    for (slot, (id, _)) in &identity.detached {
                        if !id.valid() || identity.bindings.get(id) != Some(&None) {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        saved_rows.push((*slot, row(display, Some(id.to_string()), None)));
                    }
                }
                for (raw, mut info) in saved_rows {
                    if let Some(identity) = &manifest.recovery {
                        if let Some((id, _)) =
                            identity.bindings.iter().find(|(_, p)| **p == Some(raw))
                        {
                            if !id.valid()
                                || info
                                    .terminal_id
                                    .as_deref()
                                    .is_some_and(|v| v != id.as_str())
                            {
                                return Err(io::ErrorKind::InvalidData.into());
                            }
                            info.terminal_id = Some(id.to_string());
                        }
                    }
                    if let Some(ticket) = manifest.supervisors.get_mut(&raw) {
                        #[cfg(unix)]
                        ticket.use_directory(&dir);
                        known.insert(ticket.host_key().to_owned());
                        info = observe(info, ticket);
                    } else if !manifest
                        .recovery
                        .as_ref()
                        .is_some_and(|r| r.dormant.contains_key(&raw))
                    {
                        info.state = State::Unreachable;
                    }
                    active.push(info);
                }
                checkpoint = Some(manifest);
            }
        }
        for (launch, mut ticket) in registration::records(socket, &boot)? {
            if !known.insert(ticket.host_key().to_owned()) {
                continue;
            }
            let mut info = row(
                display,
                Some(launch.terminal.to_string()),
                launch.binding.map(|b| b.2),
            );
            info.state = State::Unreachable;
            if ticket.resolve_launch(&dir).is_ok() {
                info = observe(info, &ticket);
            }
            active.retain(|r| r.terminal_id != info.terminal_id || r.state != State::SnapshotOnly);
            active.push(info);
        }
        // A transferred host keeps its original socket. Hide an apparent
        // orphan only when the supervisor confirms the ownership records.
        let mut accounted = None;
        for entry in std::fs::read_dir(dir)? {
            let name = entry?.file_name();
            let Some(host) = name.to_str() else { continue };
            #[cfg(windows)]
            let Some(host) = host.strip_prefix("host-") else {
                continue;
            };
            if host.len() == 32
                && host.bytes().all(|b| b.is_ascii_hexdigit())
                && !known.contains(host)
            {
                if *accounted.get_or_insert_with(|| {
                    runtime::verify_hosts(socket, checkpoint.as_mut(), false).is_ok()
                }) {
                    continue;
                }
                let mut info = row(display, None, None);
                info.state = State::Unreachable;
                active.push(info);
            }
        }
        result = active;
    }
    if result.is_empty() && session::api_socket_path_for(name) == socket {
        let path = session::data_dir_for(name).join("session.json");
        match std::fs::File::open(path) {
            Ok(file) => {
                let mut data = String::new();
                file.take(16 * 1024 * 1024).read_to_string(&mut data)?;
                let snapshot = crate::persist::snapshot::parse_snapshot(&data)
                    .map_err(|_| io::Error::other("invalid session snapshot"))?;
                result.extend(rows(display, &snapshot).into_iter().map(|(_, info)| info));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(result)
}

fn list(name: Option<&str>, socket: &Path) -> io::Result<Vec<Info>> {
    let client = ApiClient::for_target(ConnectionTarget::SocketPath(socket.to_owned()));
    match client.status_with_timeout(Duration::from_secs(2)) {
        Ok(status)
            if status
                .capabilities
                .as_ref()
                .is_some_and(|c| c.terminal_discovery_v1) => {}
        Ok(_) => return Err(io::Error::other("server lacks terminal discovery v1")),
        Err(ApiClientError::Io(e)) if crate::cli::server_not_running_error(&e) => {
            return offline(name, socket);
        }
        Err(e) => return Err(io::Error::other(e)),
    }
    let request = Request {
        id: "cli:server:terminals".into(),
        method: Method::TerminalHostList(EmptyParams {}),
    };
    let response = client
        .request_value_with_timeout(&request, Duration::from_secs(5))
        .and_then(api::client::parse_response_value)
        .map_err(io::Error::other)?;
    match response.result {
        ResponseResult::TerminalHostList { terminals } => Ok(terminals),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

pub(crate) fn print(all: bool, json: bool) -> io::Result<()> {
    use crate::cli::stop_all;
    let mut terminals = Vec::new();
    let mut errors = Vec::new();
    if all {
        for name in stop_all::session_names(&mut errors) {
            let result = stop_all::raw_session_paths(name.as_deref())
                .map_err(io::Error::other)
                .and_then(|(socket, _)| list(name.as_deref(), &socket));
            match result {
                Ok(rows) => terminals.extend(rows),
                Err(e) => errors.push(format!(
                    "{}: {e}",
                    name.as_deref().unwrap_or(session::DEFAULT_SESSION_NAME)
                )),
            }
        }
    } else {
        terminals = list(session::active_name().as_deref(), &api::socket_path())?;
    }
    terminals.sort_by(|a, b| (&a.session, &a.terminal_id).cmp(&(&b.session, &b.terminal_id)));
    if json {
        println!(
            "{}",
            serde_json::to_string(&ResponseResult::TerminalHostList { terminals })?
        );
    } else {
        for t in terminals {
            println!(
                "{} {} {} {:?} pid={} generation={}",
                t.session.escape_default(),
                t.terminal_id.as_deref().unwrap_or("-").escape_default(),
                t.pane_id.as_deref().unwrap_or("-").escape_default(),
                t.state,
                t.child_pid.map_or_else(|| "-".into(), |v| v.to_string()),
                t.generation.map_or_else(|| "-".into(), |v| v.to_string())
            );
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(errors.join("\n")))
    }
}
