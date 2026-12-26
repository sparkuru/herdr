//! Remote-host side of the SSH stdio bridge.

use std::io;
use std::time::Duration;

pub(super) const PROBE_OPTION: &str = "--probe-endpoint-v1";

// Private setup result, independent of the frozen endpoint codecs. Send the
// live lists so the launching client still applies its own federation policy.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct EndpointProbe {
    pub generation: u32,
    pub session: String,
    pub methods: Vec<String>,
    pub capabilities: Vec<String>,
}

fn probe_running_endpoint() -> io::Result<()> {
    // Never ensure/start a daemon or register an agent for a metadata query.
    let path = crate::server::socket_paths::client_socket_path();
    let mut stream = crate::ipc::connect_local_stream(&path)?;
    let live = crate::client::probe_endpoint_negotiation(&mut stream)?;
    let probe = EndpointProbe {
        generation: crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION,
        session: crate::session::active_name()
            .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned()),
        methods: live.methods(),
        capabilities: live.capabilities(),
    };
    serde_json::to_writer(io::stdout().lock(), &probe).map_err(io::Error::other)
}

pub(crate) fn run_remote_client_bridge(args: &[String]) -> io::Result<()> {
    let idle_timeout = match args {
        [option] if option == PROBE_OPTION => return probe_running_endpoint(),
        [] => false,
        [option]
            if option == "--idle-timeout-v1"
                && crate::platform::REMOTE_BRIDGE_IDLE_TIMEOUT_SUPPORTED =>
        {
            true
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported remote client bridge option",
            ))
        }
    };
    ensure_remote_server_running()?;
    #[cfg(unix)]
    let _ssh_agent = super::ssh_agent::Registration::start();

    let socket_path = crate::server::socket_paths::client_socket_path();
    let stream = crate::ipc::connect_local_stream(&socket_path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "failed to connect to remote Herdr client socket {}: {err}",
                socket_path.display()
            ),
        )
    })?;

    crate::platform::forward_remote_bridge_stdio(stream, idle_timeout)
}

fn ensure_remote_server_running() -> io::Result<()> {
    let socket_path = crate::server::socket_paths::client_socket_path();
    if crate::server::autodetect::is_server_listening()? {
        let status = crate::api::read_runtime_status_at(
            &crate::api::socket_path(),
            Duration::from_millis(500),
        )?
        .ok_or_else(|| io::Error::other("remote server status API is unavailable"))?;
        if status
            .capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.endpoint_protocol_generation)
            == Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION)
        {
            return Ok(());
        }
        return Err(io::Error::other(
            "remote herdr server needs one final update before this bridge can attach; rerun `herdr --remote` from an interactive terminal to approve it",
        ));
    }

    crate::server::autodetect::spawn_server_daemon()?;
    crate::server::autodetect::wait_for_server_socket(&socket_path, Duration::from_secs(5))
}
