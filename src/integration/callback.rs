//! A supervised child keeps one local API address for its lifetime. Only the
//! authenticated controller may set its destination. Reports carry a separate,
//! generation-specific target so a queued request cannot hit a recycled pane.
use crate::api::schema::Method;
use crate::ipc::{self, LocalStream, LocalStreamReadCount};
use portable_pty::CommandBuilder;
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PREFIX: &str = "herdr-callback-v1:";

pub(crate) fn home() -> String {
    let root = crate::config::state_dir();
    format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()))
}

fn target(method: &mut Method) -> Option<&mut String> {
    match method {
        Method::PaneReportAgent(p) => Some(&mut p.pane_id),
        Method::PaneReportAgentSession(p) => Some(&mut p.pane_id),
        Method::PaneReportMetadata(p) => Some(&mut p.pane_id),
        Method::PaneClearAgentAuthority(p) => Some(&mut p.pane_id),
        Method::PaneReleaseAgent(p) => Some(&mut p.pane_id),
        _ => None,
    }
}

pub(crate) fn address(instance: &[u8; 16], generation: u64, terminal: &str) -> String {
    let digest = Sha256::new()
        .chain_update(PREFIX)
        .chain_update(generation.to_le_bytes())
        .chain_update(terminal)
        .chain_update(instance)
        .finalize();
    format!("{PREFIX}{terminal}:{digest:x}")
}

// Resolve at dispatch, after any queueing and layout changes. Never fall back
// to a public pane alias when a scoped report cannot be verified.
pub(crate) fn resolve(app: &crate::app::App, method: &mut Method) -> bool {
    let Some(value) = target(method) else {
        return true;
    };
    let Some(rest) = value.strip_prefix(PREFIX) else {
        // Legacy hooks address panes. A discovery ID by itself is not a
        // scoped callback from a supervised terminal.
        return app
            .state
            .terminals
            .get(value.as_str())
            .and_then(|t| app.terminal_runtimes.get(&t.id))
            .is_none_or(|r| r.supervisor().is_none());
    };
    let Some((id, _)) = rest.split_once(':') else {
        return false;
    };
    let Some(terminal) = app.state.terminals.get(id) else {
        return false;
    };
    let Some(runtime) = app.terminal_runtimes.get(&terminal.id) else {
        return false;
    };
    if app.integration_event_source(id) != Some(runtime.event_source())
        || runtime
            .supervisor()
            .is_none_or(|link| !link.accepts_callback(id, value))
    {
        return false;
    }
    *value = terminal.id.to_string();
    true
}

#[derive(Clone)]
struct Route {
    socket: PathBuf,
    address: String,
}

#[derive(Default)]
pub(crate) struct Host {
    launch: Option<(String, String, [u8; 16])>,
    route: Arc<Mutex<Option<Route>>>,
    endpoint: crate::platform::pty_supervisor::runtime::callback::Endpoint,
}

impl Host {
    pub(crate) fn start(
        cmd: &mut CommandBuilder,
        instance: [u8; 16],
        control: &std::path::Path,
    ) -> io::Result<Self> {
        let get = |name: &str| {
            cmd.get_env(name)
                .and_then(|s| s.to_str())
                .map(str::to_owned)
        };
        let terminal = get("HERDR_TERMINAL_ID").ok_or(io::ErrorKind::InvalidInput)?;
        let home = get("HERDR_CALLBACK_HOME").ok_or(io::ErrorKind::InvalidInput)?;
        let pane = get(super::HERDR_PANE_ID_ENV_VAR);
        cmd.env_remove("HERDR_CALLBACK_HOME");
        if pane.is_none() {
            // A cold pool resume has no public pane. Existing integrations
            // require a non-empty target. Only the report path accepts it.
            cmd.env(super::HERDR_PANE_ID_ENV_VAR, &terminal);
        }
        let mut host = Self {
            launch: Some((home, terminal.clone(), instance)),
            ..Self::default()
        };
        let key = Sha256::new()
            .chain_update(b"herdr-callback-socket")
            .chain_update(instance)
            .finalize();
        let (listener, path) = host.endpoint.listen(&format!("{key:x}"), control)?;
        cmd.env(crate::api::SOCKET_PATH_ENV_VAR, path);
        let routes = host.route.clone();
        crate::thread_spawn::spawn_named("herdr-callback", move || {
            let slots = Arc::new(tokio::sync::Semaphore::new(32));
            while let Ok(stream) = listener() {
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                let routes = routes.clone();
                let pane = pane.clone();
                let terminal = terminal.clone();
                let _ = crate::thread_spawn::spawn_named("herdr-callback-request", move || {
                    let _permit = permit;
                    let _ = forward(stream, routes, pane.as_deref(), &terminal);
                });
            }
        })?;
        Ok(host)
    }

    pub(crate) fn clear(&self) {
        *self.route.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(crate) fn bind(&self, generation: u64, home: &str, socket: String) -> bool {
        let Some((expected, terminal, instance)) = &self.launch else {
            return false;
        };
        let socket = PathBuf::from(socket);
        if home != expected || !socket.is_absolute() || generation == 0 {
            return false;
        }
        *self.route.lock().unwrap_or_else(|e| e.into_inner()) = Some(Route {
            socket,
            address: address(instance, generation, terminal),
        });
        true
    }
}

fn rewrite(line: String, pane: Option<&str>, terminal: &str, route: &Route) -> io::Result<String> {
    // Preserve unknown methods, parameters, and regular child API commands.
    // A newer controller may understand report fields this host does not.
    // Keep those fields, and never pass an unrecognized report shape through
    // with the old pane ID.
    let mut request = serde_json::from_str::<serde_json::Value>(&line)?;
    if !matches!(
        request["method"].as_str(),
        Some(
            "pane.report_agent"
                | "pane.report_agent_session"
                | "pane.report_metadata"
                | "pane.clear_agent_authority"
                | "pane.release_agent"
        )
    ) {
        return Ok(line);
    }
    let id = request["params"]["pane_id"]
        .as_str()
        .ok_or(io::ErrorKind::InvalidInput)?;
    if Some(id) != pane && id != terminal {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    request["params"]["pane_id"] = serde_json::Value::String(route.address.clone());
    Ok(serde_json::to_string(&request)? + "\n")
}

fn forward(
    mut client: LocalStream,
    routes: Arc<Mutex<Option<Route>>>,
    pane: Option<&str>,
    terminal: &str,
) -> io::Result<()> {
    use interprocess::local_socket::traits::Stream as _;
    let Some(line) = crate::api::read_initial_request_line(&mut client)? else {
        return Ok(());
    };
    // The child can report before its first controller has finished claiming.
    let deadline = Instant::now() + Duration::from_millis(300);
    let route = loop {
        if let Some(route) = routes.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            break route;
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::NotConnected.into());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let message = rewrite(line, pane, terminal, &route)?;
    let mut server = ipc::connect_local_stream(&route.socket)?;
    let timeout = Some(Duration::from_secs(5));
    let _ = server.set_send_timeout(timeout);
    let _ = client.set_send_timeout(timeout);
    server.write_all(message.as_bytes())?;
    // One JSON request, possibly many replies. Propagate cancellation of
    // subscriptions and waiters even when the service produces no output.
    ipc::set_local_stream_polling(&mut server, true)?;
    let mut bytes = [0; 16384];
    let mut idle = 1;
    loop {
        match ipc::poll_local_stream_read_count(&mut server, &mut bytes)? {
            LocalStreamReadCount::Data(n) => {
                client.write_all(&bytes[..n])?;
                idle = 1;
            }
            LocalStreamReadCount::Closed => return Ok(()),
            LocalStreamReadCount::Pending => {
                if ipc::local_stream_peer_closed(&mut client)?
                    || routes
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .is_none_or(|current| current.address != route.address)
                {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(idle));
                idle = (idle * 2).min(100);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn callback_rebind_requires_home_and_separates_generations() {
        let terminal = crate::terminal::TerminalId::alloc();
        let host = Host {
            launch: Some(("scope".into(), terminal.to_string(), [1; 16])),
            ..Host::default()
        };
        let socket = std::env::temp_dir()
            .join("api")
            .to_string_lossy()
            .into_owned();
        assert!(!host.bind(1, "another", socket.clone()));
        assert!(!host.bind(0, "scope", socket.clone()));
        assert!(host.route.lock().unwrap().is_none());
        assert!(host.bind(1, "scope", socket.clone()));
        let first = host.route.lock().unwrap().clone().unwrap();
        host.clear();
        assert!(host.route.lock().unwrap().is_none());
        assert!(host.bind(2, "scope", socket));
        let second = host.route.lock().unwrap().clone().unwrap();
        assert_ne!(first.address, second.address);
        assert_ne!(second.address, address(&[2; 16], 2, terminal.as_str()));
    }

    #[test]
    fn callback_preserves_general_api_and_scopes_only_launch_reports() {
        let route = Route {
            socket: PathBuf::new(),
            address: address(&[1; 16], 1, "term_aa"),
        };
        let map = |line: String| rewrite(line, Some("w1:p1"), "term_aa", &route);
        let general =
            json!({"id":"1","method":"pane.get","params":{"pane_id":"w1:p1"}}).to_string();
        assert_eq!(map(general.clone()).unwrap(), general);
        let mut request = json!({"id":"2","method":"pane.report_agent_session","params":{
            "pane_id":"w1:p1","source":"herdr:codex","agent":"codex","agent_session_id":"demo"
        }});
        let scoped: serde_json::Value =
            serde_json::from_str(&map(request.to_string()).unwrap()).unwrap();
        assert_eq!(scoped["params"]["pane_id"], route.address);
        assert_eq!(scoped["params"]["agent_session_id"], "demo");
        request["params"]["pane_id"] = json!("w2:p2");
        assert!(map(request.to_string()).is_err());
    }
}
