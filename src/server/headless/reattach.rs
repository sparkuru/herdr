//! The live manifest is separate from cold session persistence. Never fall
//! through to cold spawn on an authentication or ownership failure.
use super::*;
use crate::platform::pty_supervisor::runtime::{self, Controller};
use crate::server::handoff::HandoffManifest;

pub(super) const VERSION: u32 = 2;

pub(super) fn prepare(manifest: &mut HandoffManifest, crash: bool) -> io::Result<Vec<i32>> {
    if manifest.version != VERSION
        || !runtime::enabled()
        || manifest.supervisors.len() != manifest.panes.len()
        || manifest.panes.is_empty()
    {
        return Err(io::Error::other("invalid supervised handoff manifest"));
    }
    let stored = manifest
        .snapshot
        .workspaces
        .iter()
        .flat_map(|ws| &ws.tabs)
        .flat_map(|tab| tab.panes.keys().copied())
        .collect::<HashSet<_>>();
    if stored.len() != manifest.panes.len()
        || !stored
            .iter()
            .all(|id| manifest.supervisors.contains_key(id))
    {
        return Err(io::Error::other("incomplete supervisor mapping"));
    }
    let mut ids = HashSet::new();
    let mut fds = Vec::new();
    for state in &mut manifest.panes {
        let ticket = manifest
            .supervisors
            .get(&state.pane_id)
            .ok_or_else(|| io::Error::other("missing supervisor ticket"))?;
        if ticket.pid != state.child_pid || !ids.insert(state.child_pid) {
            return Err(io::Error::other("supervisor pane identity mismatch"));
        }
        let controller = if crash {
            Some(Controller::recover(ticket.clone(), state)?)
        } else {
            let status = ticket.inspect()?;
            if status.owner.is_none()
                || status.generation != ticket.generation
                || !(status.retained..=status.end).contains(&ticket.cursor)
            {
                return Err(io::Error::other("source lost supervisor ownership"));
            }
            None
        };
        fds.push(runtime::stage(ticket.clone(), controller)?);
    }
    Ok(fds)
}

pub(super) fn recover() -> io::Result<Option<HandoffManifest>> {
    if !runtime::enabled() {
        return Ok(None);
    }
    runtime::load()?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(io::Error::other))
        .transpose()
}

impl HeadlessServer {
    pub(super) fn checkpoint_supervisors(&self) -> io::Result<()> {
        if self.handoff_in_progress || !runtime::DIRTY.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let mut panes = Vec::new();
        let mut supervisors = HashMap::new();
        for ws in &self.app.state.workspaces {
            for tab in &ws.tabs {
                for (id, pane) in &tab.panes {
                    let Some(terminal) = self.app.terminal_runtimes.get(&pane.attached_terminal_id)
                    else {
                        continue;
                    };
                    let Some(link) = terminal.supervisor() else {
                        continue;
                    };
                    let mut state = terminal.handoff_runtime_state(id.raw());
                    if let Some(metadata) = self.app.state.terminals.get(&pane.attached_terminal_id)
                    {
                        state.agent_state = metadata.handoff_agent_state();
                        state.program_status = metadata
                            .handoff_program_status(terminal.latest_program_status_report());
                    }
                    supervisors.insert(id.raw(), link.ticket()?);
                    panes.push(state);
                }
            }
        }
        if supervisors.is_empty() {
            return runtime::save(None);
        }
        let snapshot = crate::persist::capture(
            &self.app.state.workspaces,
            &self.app.state.terminals,
            &self.app.terminal_runtimes,
            self.app.state.active,
            self.app.state.selected,
        );
        let mut manifest = crate::server::handoff::manifest_for(
            snapshot,
            panes,
            None,
            None,
            self.api_window_title.clone(),
            self.host_shutdown_intent.get(),
        );
        manifest.version = VERSION;
        manifest.supervisors = supervisors;
        runtime::save(Some(
            &serde_json::to_vec(&manifest).map_err(io::Error::other)?,
        ))
    }
}
