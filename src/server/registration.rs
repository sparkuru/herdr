//! Write-ahead registration for the interval before a layout checkpoint.
//! No command, environment or history is needed to reconnect a new host.
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::batch::{self, Recovery};
use super::handoff::{self, HandoffManifest};
use crate::handoff_runtime::HandoffRuntimeState;
use crate::persist::{LayoutSnapshot, TabSnapshot, WorkspaceSnapshot};
use crate::platform::{
    private_draft,
    pty_supervisor::runtime::{self, Ticket},
};
use crate::terminal::TerminalId;

const LIMIT: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
pub(crate) struct Launch {
    boot: String,
    scope: [u8; 32],
    pub(super) terminal: TerminalId,
    raw: u32,
    pub(super) binding: Option<(String, String, String)>,
    cwd: PathBuf,
}

pub(super) fn scope(socket: &Path) -> io::Result<[u8; 32]> {
    Ok(Sha256::digest(std::path::absolute(socket)?.as_os_str().as_encoded_bytes()).into())
}

pub(super) fn check_scope(socket: &Path, manifest: &HandoffManifest) -> io::Result<()> {
    if let Some(saved) = manifest.recovery.as_ref().and_then(|r| r.scope) {
        if saved != scope(socket)? {
            return Err(io::Error::other(
                "supervisor checkpoint belongs to another session",
            ));
        }
    }
    Ok(())
}

impl Launch {
    pub(crate) fn new(
        pane: crate::layout::PaneId,
        cwd: &Path,
        env: &crate::pane::PaneLaunchEnv,
    ) -> io::Result<Self> {
        Ok(Self {
            boot: batch::boot_id()?,
            scope: scope(&crate::api::socket_path())?,
            terminal: env
                .terminal_id
                .clone()
                .ok_or_else(|| io::Error::other("missing terminal identity"))?,
            raw: pane.raw(),
            binding: env.registration_binding(),
            cwd: cwd.to_owned(),
        })
    }

    pub(crate) fn publish(&self, dir: &Path, ticket: &Ticket, suffix: &str) -> io::Result<()> {
        let data = serde_json::to_vec(&(self, ticket))?;
        if data.len() > LIMIT as usize {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        private_draft::create(dir, &format!("{}.{suffix}", ticket.host_key()), &data)
    }
}

pub(super) fn checkpointed(manifest: &HandoffManifest) -> io::Result<()> {
    let dir = runtime::records_dir(&crate::api::socket_path())?.ok_or(io::ErrorKind::NotFound)?;
    for ticket in manifest.supervisors.values() {
        remove(&dir.join(format!("{}.launch", ticket.host_key())))?;
    }
    Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn key<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    name.strip_suffix(suffix)
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn records(socket: &Path, boot: &str) -> io::Result<Vec<(Launch, Ticket)>> {
    let Some(dir) = runtime::records_dir(socket)? else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    #[cfg(windows)]
    let markers = fs::read_dir(&dir)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<io::Result<std::collections::HashSet<_>>>()?;
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(host) = key(name, ".launch") else {
            continue;
        };
        #[cfg(windows)]
        if !markers.contains(std::ffi::OsStr::new(&format!("host-{host}"))) {
            continue;
        }
        let mut bytes = Vec::new();
        private_draft::read(&dir, name)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > LIMIT as usize {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // A previous boot may have used a different credential format.
        #[derive(Deserialize)]
        struct Header {
            #[cfg_attr(
                windows,
                serde(deserialize_with = "crate::platform::handoff::read_boot")
            )]
            boot: String,
        }
        let (header, _): (Header, serde::de::IgnoredAny) = serde_json::from_slice(&bytes)
            .map_err(|_| io::Error::other("invalid launch header"))?;
        if !batch::valid_boot(&header.boot) {
            return Err(io::Error::other("invalid launch boot identity"));
        }
        if header.boot != boot {
            continue;
        }
        let (launch, ticket): (Launch, Ticket) = serde_json::from_slice(&bytes)
            .map_err(|_| io::Error::other("invalid launch record"))?;
        if launch.scope != scope(socket)? || !launch.terminal.valid() || host != ticket.host_key() {
            return Err(io::Error::other("invalid launch registration"));
        }
        result.push((launch, ticket));
    }
    result.sort_by_key(|(launch, _)| launch.raw);
    Ok(result)
}

// Called under the startup/stop coordinator lock only. An old helper must win
// the atomic pending -> launch rename before it can start a child.
pub(super) fn merge(
    socket: &Path,
    saved: Option<Vec<u8>>,
    boot: &str,
) -> io::Result<Option<Vec<u8>>> {
    let Some(dir) = runtime::records_dir(socket)? else {
        return Ok(saved);
    };
    #[cfg(unix)]
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        if key(&entry.file_name().to_string_lossy(), ".pending").is_some() {
            remove(&entry.path())?;
        }
    }
    let records = records(socket, boot)?;
    if records.is_empty() {
        return Ok(saved);
    }
    let mut manifest = if let Some(bytes) = saved {
        if batch::runtime_boot(&bytes)?.as_deref() != Some(boot) {
            return Err(io::Error::other("inconsistent launch and checkpoint boot"));
        }
        let manifest = serde_json::from_slice(&bytes)
            .map_err(|_| io::Error::other("invalid private checkpoint"))?;
        check_scope(socket, &manifest)?;
        super::headless::validate_supervisors(&manifest)?;
        manifest
    } else {
        let snapshot = crate::persist::capture(
            &[],
            &HashMap::new(),
            &crate::terminal::TerminalRuntimeRegistry::new(),
            Some(0),
            0,
        );
        let mut manifest = handoff::manifest_for(snapshot, Vec::new(), None, None, None, None);
        manifest.version = super::headless::SUPERVISED_VERSION;
        manifest.recovery = Some(Recovery {
            boot: boot.to_owned(),
            scope: Some(scope(socket)?),
            batch: None,
            bindings: HashMap::new(),
            dormant: Default::default(),
            detached: HashMap::new(),
            observed_at: None,
            observed_states: HashMap::new(),
        });
        manifest
    };
    for (launch, mut ticket) in records {
        let identity = manifest
            .recovery
            .as_mut()
            .ok_or(io::ErrorKind::InvalidData)?;
        let existing = identity
            .bindings
            .get(&launch.terminal)
            .copied()
            .flatten()
            .or_else(|| {
                identity
                    .detached
                    .iter()
                    .find_map(|(key, (id, _))| (id == &launch.terminal).then_some(*key))
            });
        if let Some((raw, prior)) = manifest
            .supervisors
            .iter()
            .find(|(_, t)| t.same_host(&ticket))
        {
            if Some(*raw) != existing || prior.host_key() != ticket.host_key() {
                return Err(io::Error::other("conflicting launch registration"));
            }
            // The checkpoint is durable but cleanup had not finished. Never
            // use an initial claim to bypass a newer generation.
            continue;
        }
        let status = ticket.resolve_launch(&dir)?;
        let raw = match existing {
            Some(raw) if identity.dormant.remove(&raw).is_some() => raw,
            Some(_) => return Err(io::Error::other("terminal already has a live host")),
            None if launch.binding.is_none() => {
                let slot = (0..=u32::MAX)
                    .rev()
                    .find(|key| {
                        !manifest.supervisors.contains_key(key)
                            && !identity.dormant.contains_key(key)
                    })
                    .ok_or(io::ErrorKind::InvalidData)?;
                identity.bindings.insert(launch.terminal.clone(), None);
                identity
                    .detached
                    .insert(slot, (launch.terminal, launch.cwd));
                slot
            }
            None => {
                let raw = launch.attach(&mut manifest.snapshot, status.rows, status.cols)?;
                if manifest.supervisors.contains_key(&raw) {
                    return Err(io::Error::other("duplicate terminal import slot"));
                }
                identity.bindings.insert(launch.terminal, Some(raw));
                raw
            }
        };
        manifest.supervisors.insert(raw, ticket);
        manifest.panes.push(HandoffRuntimeState {
            pane_id: raw,
            child_pid: status.pid,
            rows: status.rows,
            cols: status.cols,
            cell_width_px: 0,
            cell_height_px: 0,
            keyboard_protocol_flags: 0,
            keyboard_protocol_ansi: None,
            input_state: None,
            terminal_title: None,
            initial_history_ansi: None,
            agent_state: None,
            program_status: None,
        });
    }
    super::headless::validate_supervisors(&manifest)?;
    Ok(Some(serde_json::to_vec(&manifest)?))
}

impl Launch {
    // Before the first checkpoint the exact split ratio is unknown. Preserve
    // public callback IDs and add the surviving pane to its original tab.
    fn attach(
        &self,
        snapshot: &mut crate::persist::SessionSnapshot,
        rows: u16,
        cols: u16,
    ) -> io::Result<u32> {
        use crate::workspace::{
            decode_public_number, public_pane_id_for_number, public_tab_id_for_number,
        };
        let (workspace, tab, pane) = self.binding.as_ref().ok_or(io::ErrorKind::InvalidData)?;
        let number = |value: &str, prefix: &str| {
            value
                .strip_prefix(workspace)?
                .strip_prefix(prefix)
                .and_then(decode_public_number)
        };
        let p = number(pane, ":p").ok_or(io::ErrorKind::InvalidData)?;
        let t = number(tab, ":t").ok_or(io::ErrorKind::InvalidData)?;
        if p == 0
            || t == 0
            || public_pane_id_for_number(workspace, p) != *pane
            || public_tab_id_for_number(workspace, t) != *tab
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut raw = self.raw;
        while snapshot
            .workspaces
            .iter()
            .flat_map(|ws| &ws.tabs)
            .any(|tab| tab.panes.contains_key(&raw))
        {
            raw = raw.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
        }
        let ws = if let Some(i) = snapshot
            .workspaces
            .iter()
            .position(|ws| ws.id.as_ref() == Some(workspace))
        {
            &mut snapshot.workspaces[i]
        } else {
            snapshot.workspaces.push(WorkspaceSnapshot {
                id: Some(workspace.clone()),
                state_nonce: None,
                custom_name: None,
                identity_cwd: self.cwd.clone(),
                worktree_space: None,
                public_pane_numbers: HashMap::new(),
                next_public_pane_number: 1,
                public_tab_numbers: Vec::new(),
                next_public_tab_number: 1,
                tabs: Vec::new(),
                active_tab: 0,
            });
            snapshot
                .workspaces
                .last_mut()
                .ok_or(io::ErrorKind::InvalidData)?
        };
        if ws.public_pane_numbers.values().any(|&n| n == p) {
            return Err(io::Error::other("public pane binding already in use"));
        }
        ws.public_pane_numbers.insert(raw, p);
        ws.next_public_pane_number = ws.next_public_pane_number.max(p.saturating_add(1));
        ws.next_public_tab_number = ws.next_public_tab_number.max(t.saturating_add(1));
        let tab = if let Some(i) = ws.public_tab_numbers.iter().position(|&n| n == t) {
            let tab = ws.tabs.get_mut(i).ok_or(io::ErrorKind::InvalidData)?;
            let first = std::mem::replace(&mut tab.layout, LayoutSnapshot::Pane(raw));
            tab.layout = LayoutSnapshot::Split {
                direction: crate::persist::DirectionSnapshot::Horizontal,
                ratio: 0.5,
                first: Box::new(first),
                second: Box::new(LayoutSnapshot::Pane(raw)),
            };
            tab
        } else {
            ws.public_tab_numbers.push(t);
            ws.tabs.push(TabSnapshot {
                custom_name: None,
                layout: LayoutSnapshot::Pane(raw),
                panes: HashMap::new(),
                zoomed: false,
                focused: Some(raw),
                root_pane: Some(raw),
            });
            ws.tabs.last_mut().ok_or(io::ErrorKind::InvalidData)?
        };
        tab.panes.insert(
            raw,
            crate::persist::snapshot::PaneSnapshot {
                dormant: None,
                terminal_id: Some(self.terminal.clone()),
                cwd: self.cwd.clone(),
                label: None,
                agent_name: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                launch_argv: None,
                terminal_size: Some((rows, cols)),
                last_agent: None,
            },
        );
        Ok(raw)
    }
}
