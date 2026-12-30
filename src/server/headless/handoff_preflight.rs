use super::*;
use crate::api::schema::LiveHandoffReadiness;
#[cfg(unix)]
use crate::api::schema::LiveHandoffReadinessState;

/// Stable reason codes returned by `server.live_handoff_preflight` and
/// consumed by status and update clients. Keep them free of paths, credentials
/// and tickets.
#[cfg(not(all(windows, herdr_pty_supervisor)))]
pub(super) const REASON_UNSUPPORTED_PLATFORM: &str = "unsupported_platform";
pub(super) const REASON_NOTES_BUSY: &str = "notes_busy";
#[cfg(unix)]
pub(super) const REASON_BACKGROUND_POOL: &str = "background_pool";
#[cfg(unix)]
pub(super) const REASON_MIXED_PTY_OWNERSHIP: &str = "mixed_pty_ownership";
#[cfg(unix)]
pub(super) const REASON_UNBOUND_TERMINAL: &str = "unbound_terminal";
#[cfg(unix)]
pub(super) const REASON_MISSING_MAPPING: &str = "missing_mapping";
#[cfg(unix)]
pub(super) const REASON_DUPLICATE_MAPPING: &str = "duplicate_mapping";
#[cfg(unix)]
pub(super) const REASON_HANDOFF_IN_PROGRESS: &str = "handoff_in_progress";
#[cfg(unix)]
pub(super) const REASON_TARGET_UNCONFIRMED: &str = "target_unconfirmed";

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct LiveHandoffObservations {
    pub(super) background_pool: bool,
    pub(super) duplicate_mapping: bool,
    pub(super) missing_mapping: bool,
    pub(super) unbound_terminal: bool,
    pub(super) direct_terminals: usize,
    pub(super) supervised_terminals: usize,
}

#[cfg(unix)]
impl LiveHandoffObservations {
    fn blockers_present(&self) -> Option<LiveHandoffReadiness> {
        if self.background_pool {
            return Some(LiveHandoffReadiness::blocked(REASON_BACKGROUND_POOL));
        }
        if self.duplicate_mapping {
            return Some(LiveHandoffReadiness::blocked(REASON_DUPLICATE_MAPPING));
        }
        if self.missing_mapping {
            return Some(LiveHandoffReadiness::blocked(REASON_MISSING_MAPPING));
        }
        if self.unbound_terminal {
            return Some(LiveHandoffReadiness::blocked(REASON_UNBOUND_TERMINAL));
        }
        None
    }

    fn is_mixed(&self) -> bool {
        self.direct_terminals > 0 && self.supervised_terminals > 0
    }

    /// Legacy v1/v2 requests keep rejecting mixed ownership.
    pub(super) fn readiness(&self) -> LiveHandoffReadiness {
        if let Some(blocked) = self.blockers_present() {
            return blocked;
        }
        if self.is_mixed() {
            return LiveHandoffReadiness::blocked(REASON_MIXED_PTY_OWNERSHIP);
        }
        LiveHandoffReadiness::ready()
    }

    /// Read-only preflight. Mixed session shape is eligible for v3, but the
    /// target build and support are only proven by the actual import child
    /// during execution, so the status stays explicitly unconfirmed here.
    pub(super) fn session_readiness(&self) -> LiveHandoffReadiness {
        if let Some(blocked) = self.blockers_present() {
            return blocked;
        }
        if self.is_mixed() {
            return LiveHandoffReadiness::unknown(REASON_TARGET_UNCONFIRMED);
        }
        LiveHandoffReadiness::ready()
    }

    /// Execution readiness for the mixed v3 path. Mixed ownership is allowed;
    /// target support is checked separately over the private channel.
    pub(super) fn execution_readiness(&self) -> LiveHandoffReadiness {
        if let Some(blocked) = self.blockers_present() {
            return blocked;
        }
        LiveHandoffReadiness::ready()
    }
}

#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LiveHandoffPlan {
    pub(super) pane_by_terminal: HashMap<crate::terminal::TerminalId, u32>,
    pub(super) ownership_by_terminal: HashMap<crate::terminal::TerminalId, bool>,
}

#[cfg(unix)]
pub(super) fn live_handoff_refusal_message(readiness: &LiveHandoffReadiness) -> String {
    let message = match readiness.reason.as_deref() {
        Some(REASON_BACKGROUND_POOL) => "use server handoff for background terminals",
        Some(REASON_UNBOUND_TERMINAL) => "use deferred handoff for unbound terminals",
        Some(REASON_MIXED_PTY_OWNERSHIP) => "mixed PTY handoff is unavailable",
        Some(REASON_MISSING_MAPPING) => "live handoff mapping is missing a pane or terminal",
        Some(REASON_DUPLICATE_MAPPING) => {
            "live handoff mapping has duplicate pane-to-terminal bindings"
        }
        Some(REASON_UNSUPPORTED_PLATFORM) => "live handoff is only supported on Unix",
        Some(REASON_NOTES_BUSY) => "notes are busy; retry",
        Some(REASON_HANDOFF_IN_PROGRESS) => "server is already stopping or transferring",
        Some(REASON_TARGET_UNCONFIRMED) => {
            "mixed PTY handoff is eligible but the target build is not confirmed"
        }
        _ => "live handoff is blocked for this session",
    };
    match readiness.reason.as_deref() {
        Some(reason) => format!("{message} ({reason})"),
        None => message.to_string(),
    }
}

impl HeadlessServer {
    #[cfg(all(windows, herdr_pty_supervisor))]
    pub(super) fn live_handoff_readiness(&self) -> LiveHandoffReadiness {
        if !self.notes_queue.is_idle() {
            return LiveHandoffReadiness::blocked(REASON_NOTES_BUSY);
        }
        if self.shutting_down || self.handoff_in_progress || self.server_stop.is_requested() {
            return LiveHandoffReadiness::blocked("handoff_in_progress");
        }
        if self.clients.values().any(|c| c.terminal_host.is_some()) {
            return LiveHandoffReadiness::blocked("independent_terminal");
        }
        let mut count = 0;
        for runtime in self.app.terminal_runtimes.values() {
            let Some(link) = runtime.supervisor() else {
                return LiveHandoffReadiness::blocked("direct_conpty");
            };
            if link.check_live_wait().is_err() {
                return LiveHandoffReadiness::blocked("conpty_live_wait_unavailable");
            }
            count += 1;
        }
        if count == 0 {
            return LiveHandoffReadiness::blocked("no_supervised_terminals");
        }
        LiveHandoffReadiness::ready()
    }

    #[cfg(not(any(unix, all(windows, herdr_pty_supervisor))))]
    pub(super) fn live_handoff_readiness(&self) -> LiveHandoffReadiness {
        LiveHandoffReadiness::blocked(REASON_UNSUPPORTED_PLATFORM)
    }

    #[cfg(unix)]
    pub(super) fn live_handoff_readiness(&self) -> LiveHandoffReadiness {
        if self.handoff_in_progress
            || self.shutting_down
            || self.app.state.should_quit
            || self.server_stop.is_requested()
            || self.host_shutdown_requested()
        {
            return LiveHandoffReadiness::blocked(REASON_HANDOFF_IN_PROGRESS);
        }
        if !self.notes_queue.is_idle() {
            return LiveHandoffReadiness::blocked(REASON_NOTES_BUSY);
        }
        let (observations, _, _) = self.live_handoff_observations();
        observations.session_readiness()
    }

    #[cfg(unix)]
    pub(super) fn live_handoff_plan(&self) -> Result<LiveHandoffPlan, LiveHandoffReadiness> {
        self.live_handoff_plan_with(false)
    }

    #[cfg(unix)]
    pub(super) fn mixed_live_handoff_plan(&self) -> Result<LiveHandoffPlan, LiveHandoffReadiness> {
        let plan = self.live_handoff_plan_with(true)?;
        let has_supervised = plan.ownership_by_terminal.values().any(|value| *value);
        let has_direct = plan.ownership_by_terminal.values().any(|value| !*value);
        if !has_supervised || !has_direct {
            return Err(LiveHandoffReadiness::blocked(REASON_MIXED_PTY_OWNERSHIP));
        }
        Ok(plan)
    }

    #[cfg(unix)]
    fn live_handoff_plan_with(
        &self,
        allow_mixed: bool,
    ) -> Result<LiveHandoffPlan, LiveHandoffReadiness> {
        if self.shutting_down
            || self.app.state.should_quit
            || self.server_stop.is_requested()
            || self.host_shutdown_requested()
            || self.handoff_in_progress
        {
            return Err(LiveHandoffReadiness::blocked(REASON_HANDOFF_IN_PROGRESS));
        }
        if !self.notes_queue.is_idle() {
            return Err(LiveHandoffReadiness::blocked(REASON_NOTES_BUSY));
        }
        let (observations, pane_by_terminal, ownership_by_terminal) =
            self.live_handoff_observations();
        let readiness = if allow_mixed {
            observations.execution_readiness()
        } else {
            observations.readiness()
        };
        if readiness.state != LiveHandoffReadinessState::Ready {
            return Err(readiness);
        }
        Ok(LiveHandoffPlan {
            pane_by_terminal,
            ownership_by_terminal,
        })
    }

    #[cfg(unix)]
    fn live_handoff_observations(
        &self,
    ) -> (
        LiveHandoffObservations,
        HashMap<crate::terminal::TerminalId, u32>,
        HashMap<crate::terminal::TerminalId, bool>,
    ) {
        let mut observations = LiveHandoffObservations {
            background_pool: !self.app.state.pool_routes.is_empty(),
            ..LiveHandoffObservations::default()
        };
        let mut pane_by_terminal = HashMap::new();
        let mut ownership_by_terminal = HashMap::new();
        for workspace in &self.app.state.workspaces {
            for tab in &workspace.tabs {
                for (pane_id, pane) in &tab.panes {
                    let terminal_id = &pane.attached_terminal_id;
                    if pane_by_terminal
                        .insert(terminal_id.clone(), pane_id.raw())
                        .is_some()
                    {
                        observations.duplicate_mapping = true;
                    }
                    match self.app.state.terminals.get(terminal_id) {
                        None => observations.missing_mapping = true,
                        Some(terminal) => {
                            if self.app.terminal_runtimes.get(terminal_id).is_none()
                                && terminal.pending_agent_resume_plan.is_none()
                            {
                                observations.missing_mapping = true;
                            }
                        }
                    }
                }
            }
        }
        for (terminal_id, runtime) in self.app.terminal_runtimes.iter() {
            if !pane_by_terminal.contains_key(terminal_id) {
                observations.unbound_terminal = true;
            }
            if !self.app.state.terminals.contains_key(terminal_id) {
                observations.missing_mapping = true;
            }
            #[cfg(herdr_pty_supervisor)]
            if runtime.supervisor().is_some() {
                observations.supervised_terminals += 1;
                ownership_by_terminal.insert(terminal_id.clone(), true);
            } else {
                observations.direct_terminals += 1;
                ownership_by_terminal.insert(terminal_id.clone(), false);
            }
            #[cfg(not(herdr_pty_supervisor))]
            {
                let _ = runtime;
                observations.direct_terminals += 1;
                ownership_by_terminal.insert(terminal_id.clone(), false);
            }
        }
        (observations, pane_by_terminal, ownership_by_terminal)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn direct_and_supervised_sessions_are_ready() {
        let direct = LiveHandoffObservations {
            direct_terminals: 2,
            ..LiveHandoffObservations::default()
        };
        assert_eq!(direct.readiness(), LiveHandoffReadiness::ready());

        let supervised = LiveHandoffObservations {
            supervised_terminals: 3,
            ..LiveHandoffObservations::default()
        };
        assert_eq!(supervised.readiness(), LiveHandoffReadiness::ready());
    }

    #[test]
    fn blockers_use_stable_reason_codes() {
        let cases = [
            (
                LiveHandoffObservations {
                    background_pool: true,
                    ..LiveHandoffObservations::default()
                },
                REASON_BACKGROUND_POOL,
            ),
            (
                LiveHandoffObservations {
                    duplicate_mapping: true,
                    ..LiveHandoffObservations::default()
                },
                REASON_DUPLICATE_MAPPING,
            ),
            (
                LiveHandoffObservations {
                    missing_mapping: true,
                    ..LiveHandoffObservations::default()
                },
                REASON_MISSING_MAPPING,
            ),
            (
                LiveHandoffObservations {
                    unbound_terminal: true,
                    ..LiveHandoffObservations::default()
                },
                REASON_UNBOUND_TERMINAL,
            ),
            (
                LiveHandoffObservations {
                    direct_terminals: 1,
                    supervised_terminals: 1,
                    ..LiveHandoffObservations::default()
                },
                REASON_MIXED_PTY_OWNERSHIP,
            ),
        ];
        for (observations, reason) in cases {
            let readiness = observations.readiness();
            assert_eq!(readiness.state, LiveHandoffReadinessState::Blocked);
            assert_eq!(readiness.reason.as_deref(), Some(reason));
            assert!(live_handoff_refusal_message(&readiness).contains(reason));
        }
    }

    #[test]
    fn mixed_session_reports_target_unconfirmed_and_legacy_plan_blocks_it() {
        let mixed = LiveHandoffObservations {
            direct_terminals: 1,
            supervised_terminals: 1,
            ..LiveHandoffObservations::default()
        };
        assert_eq!(
            mixed.readiness(),
            LiveHandoffReadiness::blocked(REASON_MIXED_PTY_OWNERSHIP)
        );
        assert_eq!(
            mixed.session_readiness(),
            LiveHandoffReadiness::unknown(REASON_TARGET_UNCONFIRMED)
        );
        assert_eq!(mixed.execution_readiness(), LiveHandoffReadiness::ready());
        assert!(live_handoff_refusal_message(&mixed.session_readiness())
            .contains(REASON_TARGET_UNCONFIRMED));
    }

    #[test]
    fn background_pool_takes_precedence_over_other_blockers() {
        let observations = LiveHandoffObservations {
            background_pool: true,
            duplicate_mapping: true,
            missing_mapping: true,
            unbound_terminal: true,
            direct_terminals: 1,
            supervised_terminals: 1,
        };
        assert_eq!(
            observations.readiness().reason.as_deref(),
            Some(REASON_BACKGROUND_POOL)
        );
        assert_eq!(
            observations.session_readiness().reason.as_deref(),
            Some(REASON_BACKGROUND_POOL)
        );
        assert_eq!(
            observations.execution_readiness().reason.as_deref(),
            Some(REASON_BACKGROUND_POOL)
        );
    }
}
