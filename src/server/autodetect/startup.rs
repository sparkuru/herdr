//! Only the foreground, local launch path may initiate an upgrade. Keep a
//! session lock across socket discovery: during transfer both sockets can vanish.
use std::fs::{self, File};
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::api::client::{ApiClient, ConnectionTarget};
use crate::api::schema::{
    parse_handoff_readiness_value, EmptyParams, LiveHandoffReadinessState, Method, Request,
};
use crate::api::RuntimeStatus;

const WAIT: Duration = Duration::from_secs(60);

// Give the terminal a chance to present the last line before the alternate
// screen replaces it. Ordinary launches and redirected logs never wait.
fn outcome(message: std::fmt::Arguments<'_>) {
    eprintln!("{message}");
    if io::stderr().is_terminal() {
        std::thread::sleep(Duration::from_millis(850));
    }
}

fn revision(version: &str) -> Option<u16> {
    let (base, suffix) = version.strip_prefix('v')?.split_once("-sparkuru-patch-v")?;
    if base != crate::build_info::BASE_VERSION {
        return None;
    }
    let (fork, digits) = suffix.rsplit_once('-')?;
    let number = digits.parse::<u16>().ok()?;
    let major = number / 1000;
    let minor = number / 10 % 100;
    let patch = number % 10;
    (major <= 9 && digits == format!("{number:04}") && fork == format!("{major}.{minor}.{patch}"))
        .then_some(number)
}

fn is_upgrade(source: &str, target: &str) -> bool {
    matches!((revision(source), revision(target)), (Some(old), Some(new)) if old < new)
}

pub(crate) fn transfer_in_progress() -> bool {
    let dir = crate::session::data_dir();
    dir.join("startup-handoff.pending").exists()
        && File::options()
            .read(true)
            .write(true)
            .open(dir.join("startup.lock"))
            .is_ok_and(|lock| matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)))
}

pub(super) struct Launch {
    _lock: File,
    pending: PathBuf,
    target: String,
    waited: bool,
}

impl Launch {
    pub(super) fn acquire() -> io::Result<Option<Self>> {
        let target = crate::build_info::version();
        let name = crate::session::active_name();
        let socket = crate::session::api_socket_path_for(name.as_deref());
        if !cfg!(any(unix, all(windows, herdr_pty_supervisor)))
            || revision(&target).is_none()
            || !io::stdin().is_terminal()
            || !io::stdout().is_terminal()
            || std::env::var_os(crate::HERDR_ENV_VAR).is_some()
            || std::env::var_os(crate::integration::HERDR_PANE_ID_ENV_VAR).is_some()
            || socket != crate::api::socket_path()
            || super::client_socket_path()
                != crate::session::client_socket_path_for(name.as_deref())
        {
            return Ok(None);
        }
        // Use the session state directory, separate from the daemon and batch
        // locks which the source and importer must acquire independently.
        let dir = crate::session::data_dir();
        fs::create_dir_all(&dir)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("startup.lock"))?;
        let deadline = Instant::now() + WAIT;
        let mut waited = false;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    waited = true;
                    std::thread::sleep(super::SOCKET_POLL_INTERVAL);
                }
                Err(error) => {
                    return Err(io::Error::other(format!(
                        "session launch lock unavailable ({error}); check herdr status"
                    )));
                }
            }
        }
        Ok(Some(Self {
            _lock: lock,
            pending: dir.join("startup-handoff.pending"),
            target,
            waited,
        }))
    }

    pub(super) fn pending(&self) -> io::Result<bool> {
        self.pending.try_exists()
    }

    pub(super) fn allow_spawn(&self) -> io::Result<()> {
        if self.pending()? {
            return Err(uncertain());
        }
        Ok(())
    }

    pub(super) fn attach(&self, status: RuntimeStatus) -> io::Result<RuntimeStatus> {
        let Some(source) = status.version.as_deref() else {
            return Ok(status);
        };
        if self.pending()? {
            outcome(format_args!(
                "Previous handoff unconfirmed. Attaching without another transfer."
            ));
            return Ok(status);
        }
        if self.waited || !is_upgrade(source, &self.target) {
            return Ok(status);
        }
        let Some(caps) = status.capabilities.as_ref().filter(|caps| {
            caps.live_handoff_preflight_v1
                && if cfg!(windows) {
                    caps.deferred_handoff_v1 && caps.live_handoff_conpty_v1
                } else {
                    caps.live_handoff
                }
        }) else {
            outcome(format_args!(
                "Herdr {source} lacks safe transfer support. Keeping the running server."
            ));
            return Ok(status);
        };
        let session = crate::session::active_name().unwrap_or_else(|| "default".into());
        eprintln!("Herdr · {session} · {source} → {}", self.target);
        eprintln!("Checking terminal ownership…");
        let client = ApiClient::for_target(ConnectionTarget::SocketPath(crate::api::socket_path()));
        let probe = Request {
            id: "startup:preflight".into(),
            method: Method::ServerLiveHandoffPreflight(EmptyParams::default()),
        };
        let response = client.request_value_with_deadline(&probe, super::STATUS_REQUEST_TIMEOUT);
        let Ok(value) = response else {
            outcome(format_args!(
                "Preflight unavailable. Keeping the running server."
            ));
            return Ok(status);
        };
        let result = &value["result"];
        if value["id"] != probe.id
            || value.get("error").is_some()
            || result["type"] != "live_handoff_readiness"
        {
            outcome(format_args!(
                "Invalid preflight response. Keeping the running server."
            ));
            return Ok(status);
        }
        let readiness = parse_handoff_readiness_value(result);
        let mixed = cfg!(unix)
            && caps.live_handoff_mixed_v1
            && readiness.state == LiveHandoffReadinessState::Unknown
            && readiness.reason.as_deref() == Some("target_unconfirmed");
        if !mixed && readiness.state != LiveHandoffReadinessState::Ready {
            let reason = readiness.reason.as_deref().unwrap_or("unknown");
            outcome(format_args!(
                "Transfer unavailable ({reason}). Keeping the running server."
            ));
            return Ok(status);
        }
        // A public socket may have been replaced since the first ping.
        if client
            .status_with_timeout(super::STATUS_REQUEST_TIMEOUT)
            .ok()
            .as_ref()
            != Some(&status)
        {
            return Err(io::Error::other(
                "Server changed during preflight. Check herdr status.",
            ));
        }
        // If the launcher dies after sending the request, a later invocation
        // must never turn an ambiguous transfer into a cold start or replay.
        File::create_new(&self.pending)?.sync_all()?;
        eprintln!("Requesting terminal transfer…");
        let transfer = transfer(&client, source, &self.target, mixed);
        eprintln!("Reconnecting to {session}…");
        let deadline = Instant::now() + super::SERVER_READY_TIMEOUT;
        loop {
            if let Ok(current) = client.status_with_timeout(super::STATUS_REQUEST_TIMEOUT) {
                let version = current.version.as_deref();
                let target = version == Some(self.target.as_str())
                    && current.protocol == Some(crate::protocol::PROTOCOL_VERSION);
                if (target || (transfer.is_err() && version == Some(source)))
                    && super::is_server_listening()?
                {
                    match transfer {
                        Ok(()) if target => {
                            fs::remove_file(&self.pending)?;
                            outcome(format_args!(
                                "Herdr {} · Server transfer confirmed. Connecting…",
                                self.target
                            ));
                        }
                        Err(ref error) => {
                            if version == Some(source)
                                && error.kind() == io::ErrorKind::ConnectionRefused
                            {
                                fs::remove_file(&self.pending)?;
                            }
                            outcome(format_args!("Transfer not confirmed ({error}). Attaching to the responding server."));
                        }
                        _ => return Err(uncertain()),
                    }
                    return Ok(current);
                }
            }
            if Instant::now() >= deadline {
                return Err(uncertain());
            }
            std::thread::sleep(super::SOCKET_POLL_INTERVAL);
        }
    }
}

fn uncertain() -> io::Error {
    io::Error::other("Terminal ownership is unconfirmed. No new server started. Check herdr status and herdr server terminals before recovery.")
}

#[cfg(unix)]
fn transfer(client: &ApiClient, _: &str, target: &str, mixed: bool) -> io::Result<()> {
    use crate::api::schema::ServerLiveHandoffParams;

    let exe = std::env::current_exe()?;
    let params = ServerLiveHandoffParams {
        import_exe: Some(
            exe.to_str()
                .ok_or_else(|| io::Error::other("invalid executable path"))?
                .to_owned(),
        ),
        expected_protocol: Some(crate::protocol::PROTOCOL_VERSION),
        expected_version: Some(target.to_owned()),
    };
    let request = Request {
        id: "startup:transfer".into(),
        method: if mixed {
            Method::ServerLiveHandoffMixed(params)
        } else {
            Method::ServerLiveHandoffChecked(params)
        },
    };
    let value = client
        .request_value_with_deadline(&request, WAIT)
        .map_err(io::Error::other)?;
    if value["id"] != request.id {
        return Err(uncertain());
    }
    if value["error"]["code"] == "handoff_failed" {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "server declined transfer",
        ));
    }
    if value.get("error").is_some() || value["result"]["type"] != "ok" {
        return Err(uncertain());
    }
    Ok(())
}

#[cfg(all(windows, herdr_pty_supervisor))]
fn transfer(_: &ApiClient, source: &str, _: &str, _: bool) -> io::Result<()> {
    crate::server::batch::windows_live_handoff(source)
}

#[cfg(not(any(unix, all(windows, herdr_pty_supervisor))))]
fn transfer(_: &ApiClient, _: &str, _: &str, _: bool) -> io::Result<()> {
    Err(io::Error::other("unsupported platform"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_order_canonical_forks_of_this_upstream() {
        let base = crate::build_info::BASE_VERSION;
        let tag = |suffix: &str| format!("v{base}-sparkuru-patch-v{suffix}");
        let old = tag("0.8.0-0080");
        let new = tag("0.8.1-0081");
        assert!(is_upgrade(&old, &new));
        assert!(!is_upgrade(&new, &old));
        assert!(!is_upgrade(&new, &new));
        assert!(!is_upgrade(base, &new));
        assert_eq!(revision(&tag("0.8.1-0081")), Some(81));
        for suffix in ["0.08.1-0081", "0.8.1-0080", "0.8.1-81", "0.8.1-0081-dev"] {
            assert_eq!(revision(&tag(suffix)), None);
        }
        assert_eq!(revision("v99.0.0-sparkuru-patch-v0.8.1-0081"), None);
        assert_eq!(revision(base), None);
    }
}
