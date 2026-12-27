//! No PTY survives an OS reboot. Reconcile the two *cold* layouts before
//! either can start a shell. Never restore a controller, cursor or callback.
use super::*;
use crate::persist::SessionSnapshot;
use sha2::{Digest, Sha256};

pub(super) fn load(name: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let path = layout_path(name)?;
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    platform::workspace_files::read(dir, Path::new("session.json"))?
        .take((LIMIT * 2 + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT * 2 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

pub(super) fn fingerprints(request: &Reservation) -> io::Result<[[u8; 32]; 2]> {
    Ok([
        Sha256::digest(load(&request.source)?).into(),
        Sha256::digest(load(&request.target)?).into(),
    ])
}

// A private checkpoint may have disappeared with the runtime directory.
// A newer checkpoint or an unexplained live host vetoes cold recovery.
pub(super) fn previous(api: &Path, expected: &str) -> io::Result<()> {
    batch::active::verify_previous(api, expected)?;
    if let Some(bytes) = runtime::read_checkpoint(api)? {
        if batch::runtime_boot(&bytes)?.as_deref() != Some(expected) {
            return Err(io::Error::other("takeover supervisor boot changed"));
        }
    }
    if runtime::records_dir(api)?.is_some() {
        runtime::verify_hosts(api, None, true)?;
    }
    Ok(())
}

fn copies(snapshot: &SessionSnapshot, id: &TerminalId) -> usize {
    usize::from(snapshot.pool.contains_key(id))
        + snapshot
            .workspaces
            .iter()
            .flat_map(|ws| &ws.tabs)
            .flat_map(|tab| tab.panes.values())
            .filter(|pane| pane.terminal_id.as_ref() == Some(id))
            .count()
}

pub(super) fn matches_layout(
    actual: &SessionSnapshot,
    expected: &SessionSnapshot,
) -> io::Result<bool> {
    // Map and set iteration order can change between processes.
    fn normalized(snapshot: &SessionSnapshot) -> io::Result<serde_json::Value> {
        let mut value = serde_json::to_value(snapshot)?;
        if let Some(keys) = value["collapsed_space_keys"].as_array_mut() {
            keys.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        Ok(value)
    }
    Ok(normalized(actual)? == normalized(expected)?)
}

// Older journals lack preimage hashes. Before retiring a duplicate, prove
// that removing just this binding produces the precise staged source.
fn legacy_source(mut snapshot: SessionSnapshot, id: &TerminalId) -> io::Result<SessionSnapshot> {
    if snapshot.pool.remove(id).is_none() {
        let raw = snapshot
            .workspaces
            .iter()
            .flat_map(|ws| &ws.tabs)
            .flat_map(|tab| &tab.panes)
            .find_map(|(raw, pane)| (pane.terminal_id.as_ref() == Some(id)).then_some(*raw))
            .ok_or(io::ErrorKind::InvalidData)?;
        // Legacy journals retained the old workspace identity after detach.
        layout::detach(&mut snapshot, raw, false)?;
    }
    Ok(snapshot)
}

impl Decision {
    pub(super) fn recover_cold(&self) -> io::Result<()> {
        let request = &self.request;
        previous(&request.source_api()?, &request.boot)?;
        previous(&request.target_api()?, &request.boot)?;

        let id = &request.terminal;
        let source_bytes = load(&request.source)?;
        let target_bytes = load(&request.target)?;
        let source: SessionSnapshot = serde_json::from_slice(&source_bytes)?;
        let target: SessionSnapshot = serde_json::from_slice(&target_bytes)?;
        let conflict = || io::Error::other("conflicting takeover layouts after reboot");
        let source_before = match copies(&source, id) {
            0 if matches_layout(&source, &self.source.snapshot)? => false,
            1 => true,
            _ => return Err(conflict()),
        };
        let target_before = match copies(&target, id) {
            0 if source_before => true,
            1 if matches_layout(&target, &self.target.snapshot)? => false,
            _ => return Err(conflict()),
        };
        for (member, _, _) in self.members() {
            if copies(&self.source.snapshot, member) != 0
                || copies(&self.target.snapshot, member) != 1
                || copies(&source, member) != usize::from(source_before)
                || copies(&target, member) != usize::from(!target_before)
            {
                return Err(conflict());
            }
        }
        if matches!(self.connection, Connections::Group { .. })
            && (self.progress.before.is_none() || (!target_before && !self.progress.confirmed))
        {
            return Err(conflict());
        }
        if let Some([a, b]) = self.progress.before {
            if (source_before && a != <[u8; 32]>::from(Sha256::digest(source_bytes)))
                || (target_before && b != <[u8; 32]>::from(Sha256::digest(target_bytes)))
            {
                return Err(conflict());
            }
        } else if source_before
            && !matches_layout(&legacy_source(source, id)?, &self.source.snapshot)?
        {
            return Err(conflict());
        }
        // The target is always published first. Its durable postimage also
        // proves commitment for journals predating the confirmation field.
        if target_before {
            if !self.progress.confirmed {
                return Ok(());
            }
            if self.progress.before.is_none() {
                return Err(conflict());
            }
        }
        // A visible postimage may be the result of a failed directory sync.
        // Fence both replacements before retiring the only journal.
        for (name, before, snapshot) in [
            (&request.target, target_before, &self.target.snapshot),
            (&request.source, source_before, &self.source.snapshot),
        ] {
            if before {
                save_layout(name, snapshot)?;
            } else {
                let path = layout_path(name)?;
                platform::sync_parent_directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            }
        }
        Ok(())
    }
}
