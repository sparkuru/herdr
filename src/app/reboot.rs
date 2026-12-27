//! Reboot observations are historical. Never install them as live Agent state
//! or use them to synthesize a resume plan.
use std::collections::{HashMap, VecDeque};

use crate::detect::AgentState;
use crate::terminal::{TerminalId, TerminalState};
use crate::workspace::Workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reboot {
    Running,
    Waiting,
}

#[derive(Default)]
pub(crate) struct State {
    // A headless render also populates terminal_area, even before a client connects.
    pub(crate) has_client_geometry: bool,
    pub(super) sizes: HashMap<TerminalId, (u16, u16)>,
    pub(crate) observations: VecDeque<Observation>,
}

pub(crate) struct Observation {
    pub pane: String,
    pub agent: String,
    pub state: AgentState,
    pub at: time::OffsetDateTime,
    pub waiting: bool,
}

impl State {
    pub(super) fn restore(
        snapshot: &crate::persist::SessionSnapshot,
        workspaces: &[Workspace],
        terminals: &HashMap<TerminalId, TerminalState>,
        reboot: Reboot,
    ) -> Self {
        let mut result = Self::default();
        // Raw pane IDs are reallocated by restore. Join only on the saved
        // workspace and its stable public pane number, never on row order.
        for workspace in workspaces {
            let Some(saved) = snapshot
                .workspaces
                .iter()
                .find(|ws| ws.id.as_ref() == Some(&workspace.id))
            else {
                continue;
            };
            let panes: HashMap<_, _> = saved
                .tabs
                .iter()
                .flat_map(|tab| &tab.panes)
                .filter_map(|(id, pane)| Some((*saved.public_pane_numbers.get(id)?, pane)))
                .collect();
            for tab in &workspace.tabs {
                for id in tab.layout.pane_ids() {
                    let Some(number) = workspace.public_pane_number(id) else {
                        continue;
                    };
                    let Some(pane) = panes.get(&number) else {
                        continue;
                    };
                    let Some(terminal) = workspace.terminal_id(id).and_then(|id| terminals.get(id))
                    else {
                        continue;
                    };
                    if terminal.pending_agent_resume_plan.is_some() {
                        if let Some(size) = pane
                            .terminal_size
                            .filter(|size| crate::persist::valid_saved_size(*size))
                        {
                            result.sizes.insert(terminal.id.clone(), size);
                        }
                    }
                    result.observe(
                        crate::workspace::public_pane_id_for_number(&workspace.id, number),
                        pane,
                        reboot,
                    );
                }
            }
        }
        for (id, member) in &snapshot.pool {
            let saved = &member.terminal;
            if id.valid() && saved.terminal_id.as_ref() == Some(id) {
                result.observe(format!("pool {id}"), saved, reboot);
            }
        }
        result
    }

    fn observe(
        &mut self,
        pane: String,
        saved: &crate::persist::snapshot::PaneSnapshot,
        reboot: Reboot,
    ) {
        let Some(last) = saved.last_agent.as_ref() else {
            return;
        };
        if !matches!(last.state, AgentState::Working | AgentState::Blocked) {
            return;
        }
        let Ok(at) = time::OffsetDateTime::from_unix_timestamp(last.unix_seconds) else {
            return;
        };
        self.observations.push_back(Observation {
            pane,
            agent: last.agent.clone(),
            state: last.state,
            at,
            waiting: reboot == Reboot::Waiting,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn agent_reboot_preserves_observation_without_creating_resume_authority() {
        let mut state = crate::app::AppState::test_new();
        state.workspaces = vec![Workspace::test_new("observed")];
        state.ensure_test_terminals();
        let ws = &state.workspaces[0];
        let id = ws.tabs[0].root_pane;
        let terminal = ws.terminal_id(id).unwrap();
        for status in [
            AgentState::Idle,
            AgentState::Unknown,
            AgentState::Blocked,
            AgentState::Working,
        ] {
            let t = state.terminals.get_mut(terminal).unwrap();
            t.detected_agent = Some(crate::detect::Agent::Codex);
            t.state = status;
            let snapshot = crate::persist::capture(
                &state.workspaces,
                &state.terminals,
                &crate::terminal::TerminalRuntimeRegistry::new(),
                Some(0),
                0,
            );
            let encoded = serde_json::to_vec(&snapshot).unwrap();
            let saved = serde_json::from_slice(&encoded).unwrap();
            let restored =
                State::restore(&saved, &state.workspaces, &state.terminals, Reboot::Waiting);
            assert!(restored.sizes.is_empty());
            if matches!(status, AgentState::Working | AgentState::Blocked) {
                let observation = restored.observations.front().unwrap();
                assert_eq!(observation.state, status);
                assert!(observation.waiting);
                assert_eq!(observation.agent, "codex");
            } else {
                assert!(restored.observations.is_empty());
            }
            assert!(state.terminals[terminal]
                .pending_agent_resume_plan
                .is_none());
        }
    }
}
