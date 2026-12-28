//! Private v3 mixed-PTY handoff messages and durable commit evidence.
//!
//! The manifest keeps its existing shape. A v3 manifest uses `version == 3`,
//! stores tickets only for supervised panes, and relies on `panes` order for
//! the direct-pane descriptor sequence. Everything in this module is private
//! to the local Unix handoff channel and run directory.
use super::*;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PROBE_PREFIX: &str = "herdr-mixed-handoff-v3-probe ";
const HELLO_PREFIX: &str = "herdr-mixed-handoff-v3-hello ";

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct MixedProbe {
    #[serde(default)]
    pub expected_protocol: Option<u32>,
    #[serde(default)]
    pub expected_version: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct MixedHello {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub version: String,
    pub protocol: u32,
    pub mixed_v3: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MixedPaneIdentity {
    pub pane_id: u32,
    pub child_pid: u32,
    pub supervised: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MixedOwnedAck {
    pub handoff: String,
    pub panes: Vec<MixedPaneIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MixedCommitRecord {
    pub handoff: String,
    pub destination_pid: u32,
    pub ready: bool,
    pub panes: Vec<MixedPaneIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MixedPendingState {
    pub handoff: String,
    pub source_pid: u32,
    pub reason: String,
    pub panes: Vec<MixedPaneIdentity>,
}

/// Keeps an unconfirmed source isolated while it continues to track complete
/// destination evidence. The owned descriptors remain alive until that
/// evidence is complete; only then are they closed and the source released.
pub(crate) struct MixedHandoffIsolation {
    resolved: Arc<AtomicBool>,
    _fds: Arc<Mutex<Option<Vec<OwnedFd>>>>,
}

impl MixedHandoffIsolation {
    pub(crate) fn start(
        handoff: String,
        destination_pid: u32,
        panes: Vec<MixedPaneIdentity>,
        tickets: Vec<crate::platform::pty_supervisor::runtime::Ticket>,
        targets: std::collections::HashMap<u32, u64>,
        direct_fds: Vec<OwnedFd>,
    ) -> Self {
        let resolved = Arc::new(AtomicBool::new(false));
        let fds = Arc::new(Mutex::new(Some(direct_fds)));
        let thread_resolved = resolved.clone();
        let thread_fds = fds.clone();
        let spawned = std::thread::Builder::new()
            .name("herdr-handoff-verify".into())
            .spawn(move || loop {
                let record_ok = crate::platform::process_exists(destination_pid)
                    && read_mixed_commit_record(&handoff)
                        .ok()
                        .flatten()
                        .is_some_and(|record| {
                            commit_record_matches_identities(
                                &record,
                                &handoff,
                                destination_pid,
                                &panes,
                            )
                        });
                if record_ok && supervisors_confirmed(&tickets, &targets) {
                    remove_mixed_commit_record(&handoff);
                    remove_mixed_pending_state(&handoff);
                    let mut slot = thread_fds
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    drop(slot.take());
                    drop(slot);
                    thread_resolved.store(true, Ordering::Release);
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            });
        if let Err(err) = spawned {
            tracing::warn!(%err, "could not start mixed handoff confirmation monitor");
        }
        Self {
            resolved,
            _fds: fds,
        }
    }

    pub(crate) fn is_resolved(&self) -> bool {
        self.resolved.load(Ordering::Acquire)
    }
}

pub(crate) fn mixed_v3_supported() -> bool {
    #[cfg(herdr_pty_supervisor)]
    {
        crate::platform::pty_supervisor::runtime::enabled()
    }
    #[cfg(not(herdr_pty_supervisor))]
    {
        false
    }
}

fn hello_for(probe: &MixedProbe) -> MixedHello {
    hello_for_support(probe, mixed_v3_supported())
}

fn hello_for_support(probe: &MixedProbe, supported: bool) -> MixedHello {
    let version = crate::build_info::version().to_owned();
    let protocol = crate::protocol::PROTOCOL_VERSION;
    let mut error = None;
    if !supported {
        error = Some("mixed v3 handoff is unavailable on this target".to_owned());
    } else if probe
        .expected_protocol
        .is_some_and(|expected| expected != protocol)
    {
        error = Some(format!(
            "handoff expected protocol {}, but this server speaks protocol {protocol}",
            probe.expected_protocol.unwrap_or_default()
        ));
    } else if probe
        .expected_version
        .as_deref()
        .is_some_and(|expected| expected != version)
    {
        error = Some(format!(
            "handoff expected herdr v{}, but this server is v{version}",
            probe.expected_version.as_deref().unwrap_or("unknown")
        ));
    }
    MixedHello {
        ok: error.is_none(),
        error,
        version,
        protocol,
        mixed_v3: supported,
    }
}

pub(super) fn parse_probe_line(line: &str) -> io::Result<Option<MixedProbe>> {
    let Some(payload) = line.trim_end().strip_prefix(PROBE_PREFIX) else {
        return Ok(None);
    };
    let probe = serde_json::from_str(payload)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok(Some(probe))
}

pub(super) fn reply_to_probe(stream: &mut UnixStream, probe: &MixedProbe) -> io::Result<()> {
    let hello = hello_for(probe);
    let payload = serde_json::to_string(&hello).map_err(io::Error::other)?;
    stream.write_all(HELLO_PREFIX.as_bytes())?;
    stream.write_all(payload.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    if hello.ok {
        Ok(())
    } else {
        Err(io::Error::other(hello.error.unwrap_or_else(|| {
            "handoff target refused mixed v3 probe".into()
        })))
    }
}

pub(super) fn send_probe_and_read_hello(
    stream: &mut UnixStream,
    expected_protocol: Option<u32>,
    expected_version: Option<String>,
) -> io::Result<MixedHello> {
    let probe = MixedProbe {
        expected_protocol,
        expected_version: expected_version.clone(),
    };
    let payload = serde_json::to_string(&probe).map_err(io::Error::other)?;
    stream.write_all(PROBE_PREFIX.as_bytes())?;
    stream.write_all(payload.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let line = read_line_unbuffered(&mut *stream)?;
    let Some(payload) = line.trim_end().strip_prefix(HELLO_PREFIX) else {
        return Err(io::Error::other(
            "handoff target did not identify mixed v3 support",
        ));
    };
    let hello: MixedHello = serde_json::from_str(payload)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    if !hello.ok {
        return Err(io::Error::other(
            hello
                .error
                .unwrap_or_else(|| "handoff target refused mixed v3 probe".into()),
        ));
    }
    if !hello.mixed_v3 {
        return Err(io::Error::other(
            "handoff target does not support mixed v3 import",
        ));
    }
    if expected_protocol.is_some_and(|expected| hello.protocol != expected) {
        return Err(io::Error::other("mixed handoff target protocol mismatch"));
    }
    if expected_version
        .as_deref()
        .is_some_and(|expected| hello.version != expected)
    {
        return Err(io::Error::other("mixed handoff target version mismatch"));
    }
    Ok(hello)
}

pub(super) fn mixed_pane_identities(
    panes: &[crate::handoff_runtime::HandoffRuntimeState],
    supervisors: &std::collections::HashMap<u32, crate::platform::pty_supervisor::runtime::Ticket>,
) -> Vec<MixedPaneIdentity> {
    let mut identities = panes
        .iter()
        .map(|pane| MixedPaneIdentity {
            pane_id: pane.pane_id,
            child_pid: pane.child_pid,
            supervised: supervisors.contains_key(&pane.pane_id),
        })
        .collect::<Vec<_>>();
    identities.sort_by_key(|pane| pane.pane_id);
    identities
}

pub(crate) fn manifest_pane_identities(manifest: &HandoffManifest) -> Vec<MixedPaneIdentity> {
    mixed_pane_identities(&manifest.panes, &manifest.supervisors)
}

pub(crate) fn ack_matches_manifest(
    ack: &MixedOwnedAck,
    handoff: &str,
    manifest: &HandoffManifest,
) -> bool {
    ack.handoff == handoff && ack.panes == manifest_pane_identities(manifest)
}

pub(crate) fn commit_record_matches_identities(
    record: &MixedCommitRecord,
    handoff: &str,
    destination_pid: u32,
    panes: &[MixedPaneIdentity],
) -> bool {
    record.handoff == handoff
        && record.destination_pid == destination_pid
        && record.ready
        && record.panes == panes
}

pub(crate) fn commit_record_matches(
    record: &MixedCommitRecord,
    handoff: &str,
    destination_pid: u32,
    manifest: &HandoffManifest,
) -> bool {
    commit_record_matches_identities(
        record,
        handoff,
        destination_pid,
        &manifest_pane_identities(manifest),
    )
}

pub(crate) fn supervisors_confirmed(
    tickets: &[crate::platform::pty_supervisor::runtime::Ticket],
    targets: &std::collections::HashMap<u32, u64>,
) -> bool {
    tickets.iter().all(|ticket| {
        targets.get(&ticket.pid).copied().is_some_and(|target| {
            ticket.inspect().is_ok_and(|status| {
                status.pid == ticket.pid
                    && ticket.generation.checked_add(1) == Some(status.generation)
                    && status.owner == Some(target)
                    && status.exit.is_none()
            })
        })
    })
}

pub(crate) fn report_mixed_owned(stream: &mut UnixStream, ack: &MixedOwnedAck) -> io::Result<()> {
    serde_json::to_writer(&mut *stream, ack).map_err(io::Error::other)?;
    stream.write_all(b"\n")?;
    stream.flush()
}

pub(crate) fn wait_mixed_owned(stream: &mut UnixStream) -> Option<MixedOwnedAck> {
    // A retryable partial claim can delay the ack while the destination keeps
    // the handoff alive. Do not turn that legitimate delay into a rollback.
    const MIXED_OWNED_ACK_TIMEOUT: Duration = Duration::from_secs(10);
    if let Err(err) = stream.set_read_timeout(Some(MIXED_OWNED_ACK_TIMEOUT)) {
        tracing::warn!(err = %err, "failed to set mixed handoff ownership ack timeout");
        return None;
    }
    match read_line_unbuffered(&mut *stream) {
        Ok(line) => match serde_json::from_str::<MixedOwnedAck>(line.trim_end()) {
            Ok(ack) => Some(ack),
            Err(err) => {
                tracing::warn!(%err, "mixed handoff import sent an invalid ownership ack");
                None
            }
        },
        Err(err) => {
            tracing::warn!(%err, "mixed handoff ownership ack was not received");
            None
        }
    }
}

fn record_path(token: &str, suffix: &str) -> io::Result<PathBuf> {
    if token.is_empty()
        || token.len() > 128
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid mixed handoff token",
        ));
    }
    Ok(crate::config::run_dir().join(format!("herdr-handoff-mixed-{token}.{suffix}")))
}

fn write_json_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;

    let parent = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    std::fs::create_dir_all(parent)?;
    let tmp = path.with_extension(format!(
        "{}.{}.tmp",
        path.extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("state"),
        std::process::id()
    ));
    let result = (|| -> io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub(crate) fn write_mixed_commit_record(record: &MixedCommitRecord) -> io::Result<()> {
    let path = record_path(&record.handoff, "commit")?;
    let bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
    write_json_atomic(&path, &bytes)
}

pub(crate) fn read_mixed_commit_record(token: &str) -> io::Result<Option<MixedCommitRecord>> {
    let path = record_path(token, "commit")?;
    read_json(&path)
}

pub(crate) fn remove_mixed_commit_record(token: &str) {
    if let Ok(path) = record_path(token, "commit") {
        let _ = std::fs::remove_file(path);
    }
}

pub(crate) fn write_mixed_pending_state(state: &MixedPendingState) -> io::Result<()> {
    let path = record_path(&state.handoff, "pending")?;
    let bytes = serde_json::to_vec(state).map_err(io::Error::other)?;
    write_json_atomic(&path, &bytes)
}

pub(crate) fn remove_mixed_pending_state(token: &str) {
    if let Ok(path) = record_path(token, "pending") {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_hello_carries_version_protocol_and_mixed_support() {
        let probe = MixedProbe {
            expected_protocol: Some(crate::protocol::PROTOCOL_VERSION),
            expected_version: Some(crate::build_info::version().to_owned()),
        };
        let hello = hello_for_support(&probe, true);
        assert_eq!(hello.version, crate::build_info::version());
        assert_eq!(hello.protocol, crate::protocol::PROTOCOL_VERSION);
        assert!(hello.ok);
        assert!(hello.mixed_v3);

        let mismatch = MixedProbe {
            expected_protocol: Some(crate::protocol::PROTOCOL_VERSION.wrapping_add(1)),
            expected_version: None,
        };
        let hello = hello_for_support(&mismatch, true);
        assert!(!hello.ok);
        assert!(hello
            .error
            .as_deref()
            .is_some_and(|e| e.contains("protocol")));

        let version_mismatch = MixedProbe {
            expected_protocol: None,
            expected_version: Some("different-version".into()),
        };
        let hello = hello_for_support(&version_mismatch, true);
        assert!(!hello.ok);
        assert!(hello
            .error
            .as_deref()
            .is_some_and(|e| e.contains("herdr v")));

        let unavailable = hello_for_support(&probe, false);
        assert!(!unavailable.ok);
        assert!(!unavailable.mixed_v3);
        assert!(unavailable
            .error
            .as_deref()
            .is_some_and(|e| e.contains("unavailable")));
    }

    #[test]
    fn probe_parser_ignores_manifest_lines_and_rejects_bad_probe_json() {
        assert!(parse_probe_line("{\"version\":1}\n").unwrap().is_none());
        assert!(parse_probe_line("herdr-mixed-handoff-v3-probe {bad\n").is_err());
        let parsed = parse_probe_line(
            "herdr-mixed-handoff-v3-probe {\"expected_protocol\":4,\"expected_version\":\"v1\"}\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(parsed.expected_protocol, Some(4));
        assert_eq!(parsed.expected_version.as_deref(), Some("v1"));
    }

    #[test]
    fn commit_record_and_ack_bind_the_complete_pane_set() {
        let record = MixedCommitRecord {
            handoff: "123-456".into(),
            destination_pid: 77,
            ready: true,
            panes: vec![
                MixedPaneIdentity {
                    pane_id: 2,
                    child_pid: 22,
                    supervised: true,
                },
                MixedPaneIdentity {
                    pane_id: 1,
                    child_pid: 11,
                    supervised: false,
                },
            ],
        };
        let bytes = serde_json::to_vec(&record).unwrap();
        let decoded: MixedCommitRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded, record);
        assert!(!commit_record_matches(
            &decoded,
            "123-457",
            77,
            &crate::server::handoff::manifest_for(
                crate::persist::SessionSnapshot {
                    version: 0,
                    workspaces: Vec::new(),
                    pool: Default::default(),
                    active: None,
                    selected: 0,
                    sidebar_width: None,
                    sidebar_section_split: None,
                    collapsed_space_keys: Default::default(),
                },
                Vec::new(),
                None,
                None,
                None,
                None,
            )
        ));
    }

    #[test]
    fn record_paths_reject_path_components() {
        assert!(record_path("../escape", "commit").is_err());
        assert!(record_path("", "commit").is_err());
        assert!(record_path("123-456", "commit").is_ok());
    }
}
