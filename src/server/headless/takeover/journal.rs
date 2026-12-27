//! The source owns the home coordinator until both checkpoints are durable.
//! Reconcile only decisions involving the requested session. A failed pair
//! must not prevent independent sessions in the same home from starting.
use super::*;
use crate::platform::{self, private_draft};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

mod reboot;
mod rollback;

const JOURNAL: &str = "takeover-v1";
const LIMIT: usize = 16 * 1024 * 1024;

fn sync(dir: &Path, phase: &str) -> io::Result<()> {
    if cfg!(debug_assertions)
        && std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok(phase)
    {
        return Err(io::Error::other("injected takeover directory sync failure"));
    }
    platform::sync_parent_directory(dir)
}

pub(super) fn write(name: &str, value: &impl Serialize) -> io::Result<()> {
    sync(&replace(name, value)?, "takeover_record_sync")
}

pub(super) fn ready(exchange: &Exchange, value: &impl Serialize) -> io::Result<()> {
    let dir = replace(&exchange.file("ready"), value)?;
    // Ready is a transient signal. Once visible it cannot be cancelled:
    // even on sync failure the target must wait behind the coordinator.
    if let Err(error) = sync(&dir, "takeover_ready_sync") {
        tracing::warn!(%error, "ready visible, awaiting durable takeover decision");
    }
    Ok(())
}

fn replace(name: &str, value: &impl Serialize) -> io::Result<PathBuf> {
    let dir = batch::directory()?;
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > LIMIT * 2 + 65536 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let tmp = format!("takeover-{}.tmp", TerminalId::alloc());
    private_draft::create(&dir, &tmp, &bytes)?;
    let path = dir.join(tmp);
    platform::replace_file(&path, &dir.join(name)).inspect_err(|_| {
        let _ = fs::remove_file(&path);
    })?;
    Ok(dir)
}

pub(super) fn read<T: serde::de::DeserializeOwned>(name: &str) -> io::Result<T> {
    let file = private_draft::read(&batch::directory()?, name)?;
    let mut data = Vec::new();
    file.take((LIMIT * 2 + 65537) as u64)
        .read_to_end(&mut data)?;
    if data.len() > LIMIT * 2 + 65536 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&data).map_err(|_| io::Error::other("invalid private takeover record"))
}

pub(super) fn remove(name: &str) -> io::Result<()> {
    let dir = batch::directory()?;
    match fs::remove_file(dir.join(name)) {
        Ok(()) if name.starts_with(JOURNAL) => sync(&dir, "takeover_remove_sync"),
        Ok(()) => platform::sync_parent_directory(&dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Progress {
    // Never use a filename supplied by the record.
    #[serde(skip)]
    name: String,
    before: Option<[[u8; 32]; 2]>,
    confirmed: bool,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Member {
    pub terminal: TerminalId,
    pub ticket: Ticket,
    pub connection: u64,
}

// Keep single-terminal journals readable in both directions. An older
// coordinator must reject a group before interpreting its first member.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Connections {
    Single(u64),
    Group { first: u64, rest: Vec<Member> },
}

#[derive(Serialize, Deserialize)]
pub(super) struct Decision {
    #[serde(default)]
    pub progress: Progress,
    pub request: Reservation,
    pub ticket: Ticket,
    pub connection: Connections,
    pub source: HandoffManifest,
    pub target: HandoffManifest,
}

impl Decision {
    pub fn prepare(&mut self) -> io::Result<()> {
        self.validate()?;
        let dir = batch::directory()?;
        // Both participants have reconciled under the coordinator. A remaining
        // journal belongs to another pair and must never be overwritten.
        let name = if dir.join(JOURNAL).try_exists()? {
            format!("{JOURNAL}-{}", self.request.transaction)
        } else {
            JOURNAL.to_owned()
        };
        if dir.join(&name).try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.progress.before = Some(reboot::fingerprints(&self.request)?);
        let dir = replace(&name, self)?;
        self.progress.name = name;
        sync(&dir, "takeover_prepare_sync")
    }

    // Before rename a rejected preflight can resume its original readers.
    // After rename only a fenced replay may retire the visible decision.
    pub fn published(&self) -> bool {
        !self.progress.name.is_empty()
    }

    fn validate(&self) -> io::Result<()> {
        let source = self.request.source_api()?;
        let target = self.request.target_api()?;
        for (path, manifest) in [(&source, &self.source), (&target, &self.target)] {
            let identity = manifest
                .recovery
                .as_ref()
                .ok_or(io::ErrorKind::InvalidData)?;
            if identity.boot != self.request.boot
                || identity.scope != Some(registration::scope(path)?)
                || serde_json::to_vec(manifest)?.len() > LIMIT
            {
                return Err(io::Error::other(
                    "invalid takeover checkpoint scope or size",
                ));
            }
            if !manifest.supervisors.is_empty() {
                reattach::validate_mapping(manifest)?;
            }
        }
        if source == target {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut seen = HashSet::new();
        for (id, ticket, _) in self.members() {
            if !seen.insert(id) {
                return Err(io::Error::other("duplicate takeover terminal"));
            }
            self.validate_member(id, ticket)?;
        }
        Ok(())
    }

    fn members(&self) -> impl Iterator<Item = (&TerminalId, &Ticket, u64)> {
        let (first, rest) = match &self.connection {
            Connections::Single(peer) => (*peer, &[][..]),
            Connections::Group { first, rest } => (*first, rest.as_slice()),
        };
        std::iter::once((&self.request.terminal, &self.ticket, first))
            .chain(rest.iter().map(|m| (&m.terminal, &m.ticket, m.connection)))
    }

    fn validate_member(&self, id: &TerminalId, original: &Ticket) -> io::Result<()> {
        let ticket = self.next_ticket(id)?;
        if !id.valid()
            || !self.target.snapshot.workspaces.iter().any(|ws| {
                ws.id.as_ref() == Some(&self.request.workspace)
                    && ws.tabs.iter().any(|tab| {
                        tab.panes
                            .values()
                            .any(|p| p.terminal_id.as_ref() == Some(id))
                    })
            })
            || !ticket.same_host(original)
            || Some(ticket.generation) != original.generation.checked_add(1)
            || ticket.pid != original.pid
            || ticket.cursor != original.cursor
            || self
                .source
                .supervisors
                .values()
                .any(|t| t.same_host(ticket))
            || self
                .source
                .recovery
                .as_ref()
                .is_some_and(|r| r.bindings.contains_key(id))
        {
            return Err(io::Error::other("conflicting takeover identity"));
        }
        Ok(())
    }

    fn next_ticket(&self, id: &TerminalId) -> io::Result<&Ticket> {
        let raw = self
            .target
            .recovery
            .as_ref()
            .and_then(|r| r.bindings.get(id))
            .copied()
            .flatten()
            .ok_or(io::ErrorKind::InvalidData)?;
        self.target
            .supervisors
            .get(&raw)
            .ok_or(io::ErrorKind::InvalidData.into())
    }

    pub fn finish(&mut self, committed: bool) -> io::Result<()> {
        if !committed && self.progress.confirmed {
            return Err(io::Error::other("takeover generation regressed"));
        }
        if committed {
            if !self.progress.confirmed {
                self.progress.confirmed = true;
                let dir = replace(&self.progress.name, self)?;
                sync(&dir, "takeover_confirm_sync")?;
            }
            let target = self.request.target_api()?;
            for (id, _, _) in self.members() {
                self.next_ticket(id)?.publish_owner(&target)?;
            }
            persist(&self.request.target, &self.target)?;
            persist(&self.request.source, &self.source)?;
        }
        remove(&self.progress.name)
    }
}

// Both servers have joined their background writers before prepare. Never
// copy the manifest (which contains tickets) into cold session storage.
fn persist(name: &str, manifest: &HandoffManifest) -> io::Result<()> {
    let session = session::parse_target_name(name).map_err(io::Error::other)?;
    let socket = session::api_socket_path_for(session.as_deref());
    save_layout(name, &manifest.snapshot)?;
    let data = (!manifest.supervisors.is_empty())
        .then(|| serde_json::to_vec(manifest))
        .transpose()?;
    runtime::save_for(&socket, data.as_deref())?;
    // Removal of the last supervisor checkpoint also needs a directory fence.
    if data.is_none() {
        let dir = runtime::records_dir(&socket)?.ok_or(io::ErrorKind::NotFound)?;
        sync(&dir, "takeover_source_sync")?;
    }
    Ok(())
}

fn layout_path(name: &str) -> io::Result<PathBuf> {
    let session = session::parse_target_name(name).map_err(io::Error::other)?;
    let dir = session::data_dir_for(session.as_deref());
    platform::workspace_files::upload::directory(&dir)?;
    let path = dir.join("session.json");
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(io::Error::other("takeover requires a regular session file"));
    }
    Ok(path)
}

fn save_layout(name: &str, snapshot: &crate::persist::SessionSnapshot) -> io::Result<()> {
    let path = layout_path(name)?;
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let tmp = dir.join(format!("takeover-{}.tmp", TerminalId::alloc()));
    let mut out = platform::create_private_state_file(&tmp)?;
    let result = (|| {
        out.write_all(&serde_json::to_vec_pretty(snapshot)?)?;
        out.sync_all()?;
        drop(out);
        platform::replace_file(&tmp, &path)?;
        sync(dir, "takeover_layout_sync")
    })();
    result.inspect_err(|_| {
        let _ = fs::remove_file(tmp);
    })
}

#[derive(Deserialize)]
struct Header {
    request: Participants,
    #[serde(default)]
    rollback: bool,
}

#[derive(Deserialize)]
struct Participants {
    source: String,
    target: String,
}

impl Participants {
    fn includes(&self, path: &Path) -> io::Result<bool> {
        for name in [&self.source, &self.target] {
            let session = session::parse_target_name(name).map_err(io::Error::other)?;
            if session::api_socket_path_for(session.as_deref()) == path {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

// The caller holds the coordinator. Read only the participants before checking
// socket ancestors or decoding tickets, which may fail for an unrelated pair.
pub(in crate::server) fn reconcile_takeover(path: &Path) -> io::Result<()> {
    // Another participant may have renamed a decision or unlinked it
    // before failing its directory sync. Fence that view before reuse.
    let dir = batch::directory()?;
    platform::sync_parent_directory(&dir)?;
    let mut pending = None;
    for item in fs::read_dir(dir)? {
        let name = item?.file_name();
        let Some(name) = name.to_str() else { continue };
        if name != JOURNAL && !name.starts_with("takeover-v1-term_") {
            continue;
        }
        if read::<Header>(name)?.request.includes(path)? {
            if pending.is_some() {
                return Err(io::Error::other("overlapping takeover decisions"));
            }
            pending = Some(name.to_owned());
        }
    }
    let Some(name) = pending else { return Ok(()) };
    if read::<Header>(&name)?.rollback {
        return rollback::resume(&name);
    }
    let mut decision: Decision = read(&name)?;
    decision.validate()?;
    if name != JOURNAL && name != format!("{JOURNAL}-{}", decision.request.transaction) {
        return Err(io::Error::other("takeover transaction mismatch"));
    }
    let _exchange = Exchange::new(decision.request.transaction.clone())?;
    let boot = batch::boot_id()?;
    if decision.request.boot != boot {
        decision.recover_cold()?;
        return remove(&name);
    }
    decision.progress.name = name;
    let committed = decision.committed()?;
    decision.finish(committed)
}
