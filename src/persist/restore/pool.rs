//! Unbound terminals have an event source, never a layout or public pane.
use super::*;
use crate::persist::snapshot::PaneSnapshot;

impl PaneSnapshot {
    fn pool_session(&self) -> Option<&PaneAgentSessionSnapshot> {
        self.agent_session.as_ref().filter(|session| {
            self.last_agent
                .as_ref()
                .is_none_or(|last| last.agent == session.agent)
        })
    }

    pub(crate) fn pool_terminal(&self, id: TerminalId) -> TerminalState {
        let mut terminal = TerminalState::new(id, self.cwd.clone());
        terminal.manual_label = self.label.clone();
        if let Some(session) = self
            .pool_session()
            .and_then(persisted_agent_session_from_snapshot)
        {
            terminal.set_persisted_agent_session(session);
        }
        if let Some(resume) = saved_reported_resume(self) {
            terminal.restore_reported_resume(reported_resume_from_snapshot(resume));
        }
        if let Some(name) = &self.agent_name {
            if let Some(kind) = self
                .managed_agent_kind
                .as_deref()
                .and_then(crate::detect::parse_canonical_agent_label)
            {
                terminal.restore_managed_agent(name.clone(), kind);
            } else {
                terminal.set_agent_name(name.clone());
            }
        }
        terminal
    }

    fn pool_startup(
        &self,
        resumed: &mut ResumeReservations,
    ) -> Option<crate::agent_resume::AgentResumePlan> {
        let session = self.pool_session();
        let resume = saved_reported_resume(self);
        if !self.cwd.is_absolute()
            || !self.cwd.is_dir()
            || (resume.is_none()
                && session.is_some_and(|s| {
                    s.kind == crate::agent_resume::AgentSessionRefKind::Path
                        && !std::path::Path::new(&s.value).is_file()
                }))
        {
            return None;
        }
        pane_restore_startup(
            session,
            resume,
            &self.cwd,
            None,
            &mut AgentRestoreState {
                enabled: true,
                resumed_sessions: resumed,
            },
        )
        .restore_plan
    }
}

pub(super) fn restore(
    snapshot: &SessionSnapshot,
    context: &RestoreRuntimeContext<'_>,
    resumed: &mut ResumeReservations,
    terminals: &mut HashMap<TerminalId, TerminalState>,
    runtimes: &mut HashMap<TerminalId, TerminalRuntime>,
) {
    // Visible panes reserve first. Keep the winner stable for duplicate
    // conversation references within the pool too.
    let mut entries: Vec<_> = snapshot.pool.iter().collect();
    entries.sort_unstable_by(|(a, _), (b, _)| a.as_str().cmp(b.as_str()));
    for (id, member) in entries {
        let saved = &member.terminal;
        if !id.valid() || saved.terminal_id.as_ref() != Some(id) || terminals.contains_key(id) {
            warn!("skipping invalid or already attached background terminal");
            continue;
        }
        let Some(plan) = saved.pool_startup(resumed) else {
            warn!(terminal = %id, "no unique usable background Agent resume plan");
            continue;
        };
        let (rows, cols) = saved
            .terminal_size
            .filter(|size| valid_saved_size(*size))
            .unwrap_or((24, 80));
        // Execute only validated resume arguments. Never restore launch
        // arguments, shell input, or saved presentation history.
        let runtime = TerminalRuntime::spawn_argv_command(
            PaneId::alloc(),
            rows,
            cols,
            saved.cwd.clone(),
            &plan.argv,
            &PaneLaunchEnv::default()
                .without_pane_identity()
                .for_terminal(id),
            crate::pane::AgentDetection::Enabled,
            None,
            context.scrollback_limit_bytes,
            crate::terminal_theme::TerminalTheme::default(),
            None,
            context.events.clone(),
            context.render_notify.clone(),
            context.render_dirty.clone(),
        );
        match runtime {
            Ok(runtime) => {
                let terminal = saved.pool_terminal(id.clone());
                runtime.sync_detection_authority(&terminal);
                terminals.insert(id.clone(), terminal);
                runtimes.insert(id.clone(), runtime);
            }
            Err(err) => {
                // The launch may have reached the supervisor. Keep the
                // conversation reserved for this restore pass.
                warn!(terminal = %id, kind = ?err.kind(), "background Agent resume failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::TerminalRuntimeRegistry;

    #[test]
    fn pool_and_pane_resume_linked_conversation_once_in_every_order() {
        use crate::persist::snapshot::PoolSnapshot;

        let session = PaneAgentSessionSnapshot {
            source: "herdr:codex".into(),
            agent: "codex".into(),
            kind: crate::agent_resume::AgentSessionRefKind::Id,
            value: "saved".into(),
        };
        let command = PaneAgentResumeSnapshot {
            source: session.source.clone(),
            agent: session.agent.clone(),
            argv: vec!["codex".into(), "resume".into(), "saved".into()],
        };
        let records = [
            (Some(session.clone()), None),
            (Some(session), Some(command.clone())),
            (None, Some(command.clone())),
        ];
        let workspaces = ["a", "b", "c"].map(Workspace::test_new);
        // The record linking the two keys may be last, on either side of
        // the layout boundary. Count plans without launching any process.
        for order in [
            [0usize, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            for visible in 0..=records.len() {
                let mut snapshot = crate::persist::capture(
                    &workspaces,
                    &HashMap::new(),
                    &TerminalRuntimeRegistry::new(),
                    None,
                    0,
                );
                for (ws, kind) in snapshot.workspaces.iter_mut().zip(order) {
                    let pane = ws.tabs[0].panes.values_mut().next().unwrap();
                    (pane.agent_session, pane.agent_resume) = records[kind].clone();
                }
                let mut ids = Vec::new();
                for mut ws in snapshot.workspaces.drain(visible..) {
                    let terminal = ws.tabs[0].panes.drain().next().unwrap().1;
                    let id = terminal.terminal_id.clone().unwrap();
                    ids.push(id.clone());
                    snapshot.pool.insert(
                        id,
                        PoolSnapshot {
                            terminal,
                            origin_workspace: None,
                            origin_tab: None,
                            aliases: Vec::new(),
                        },
                    );
                }
                let mut reserved = ResumeReservations::default();
                reserved.link_snapshot(&snapshot);
                let mut plans = Vec::new();
                for ws in &snapshot.workspaces {
                    let pane = ws.tabs[0].panes.values().next().unwrap();
                    let startup = pane_restore_startup(
                        pane.agent_session.as_ref(),
                        saved_reported_resume(pane),
                        &pane.cwd,
                        None,
                        &mut AgentRestoreState {
                            enabled: true,
                            resumed_sessions: &mut reserved,
                        },
                    );
                    plans.extend(startup.restore_plan);
                }
                for id in ids {
                    plans.extend(snapshot.pool[&id].terminal.pool_startup(&mut reserved));
                }
                assert_eq!(plans.len(), 1, "order {order:?}, visible {visible}");
                assert_eq!(plans[0].argv, command.argv);
            }
        }
    }

    #[tokio::test]
    async fn pool_only_snapshot_round_trips_without_layout_or_launch_command() {
        let id = TerminalId::alloc();
        let cwd = std::env::current_dir().unwrap();
        let mut terminal = TerminalState::new(id.clone(), cwd.clone());
        terminal.launch_argv = Some(vec!["never-repeat-this-task".into()]);
        terminal.set_detected_state(Some(crate::detect::Agent::Codex), AgentState::Blocked);
        terminal.set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
            source: "herdr:codex".into(),
            agent: "codex".into(),
            session_ref: crate::agent_resume::AgentSessionRef::id("saved").unwrap(),
        });
        let mut runtimes = TerminalRuntimeRegistry::new();
        runtimes.insert(id.clone(), TerminalRuntime::test_with_channel(97, 31).0);
        let terminals = HashMap::from([(id.clone(), terminal)]);
        let snapshot = crate::persist::capture(&[], &terminals, &runtimes, None, 0);
        let encoded = serde_json::to_string(&snapshot).unwrap();
        assert!(!encoded.contains("never-repeat-this-task"));
        let mut parsed = crate::persist::snapshot::parse_snapshot(&encoded).unwrap();
        assert!(parsed.workspaces.is_empty());
        let saved = &parsed.pool[&id].terminal;
        assert_eq!(saved.cwd, cwd);
        assert_eq!(saved.terminal_size, Some((31, 97)));
        assert_eq!(
            saved.last_agent.as_ref().unwrap().state,
            AgentState::Blocked
        );
        let restored = saved.pool_terminal(id.clone());
        assert_eq!(restored.id, id);
        assert_eq!(restored.state, AgentState::Unknown);
        assert!(restored.persisted_agent_session.is_some());
        let mut reserved = ResumeReservations::default();
        let plan = saved.pool_startup(&mut reserved).unwrap();
        assert_eq!(plan.argv, ["codex", "resume", "saved"]);
        assert!(saved.pool_startup(&mut reserved).is_none());

        #[cfg(any(unix, herdr_pty_supervisor))]
        {
            let (ws, state, live) = restore_handoff(
                &parsed,
                0,
                "",
                crate::config::ShellModeConfig::NonLogin,
                true,
                &mut HashMap::new(),
                mpsc::channel(4).0,
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            )
            .unwrap();
            assert!(ws.is_empty() && state.is_empty() && live.is_empty());
        }

        let saved = &mut parsed.pool.get_mut(&id).unwrap().terminal;
        saved.agent_session.as_mut().unwrap().source = "untrusted".into();
        assert!(saved
            .pool_startup(&mut ResumeReservations::default())
            .is_none());
        saved.agent_session = None;
        saved.launch_argv = Some(vec!["never-repeat-this-task".into()]);
        assert!(saved
            .pool_startup(&mut ResumeReservations::default())
            .is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pool_cold_restore_starts_one_unbound_runtime_per_conversation() {
        let cwd = std::env::current_dir().unwrap();
        let mut terminals = HashMap::new();
        let mut runtimes = TerminalRuntimeRegistry::new();
        for _ in 0..2 {
            let id = TerminalId::alloc();
            let mut terminal = TerminalState::new(id.clone(), cwd.clone());
            terminal.restore_reported_resume(crate::agent_resume::ReportedAgentResume {
                source: "probe".into(),
                agent: "probe".into(),
                argv: vec!["cat".into()],
            });
            terminals.insert(id.clone(), terminal);
            runtimes.insert(id, TerminalRuntime::test_with_channel(102, 35).0);
        }
        let snapshot = crate::persist::capture(&[], &terminals, &runtimes, None, 0);
        let (events, _rx) = mpsc::channel(16);
        let restore = |enabled| {
            crate::persist::restore(
                &snapshot,
                None,
                24,
                80,
                0,
                "",
                crate::config::ShellModeConfig::NonLogin,
                enabled,
                events.clone(),
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            )
        };
        let (_, disabled, live) = restore(false);
        assert!(disabled.is_empty() && live.is_empty());
        let (ws, state, live) = restore(true);
        assert!(ws.is_empty());
        assert_eq!(state.len(), 1);
        assert_eq!(live.len(), 1);
        let (id, runtime) = live.into_iter().next().unwrap();
        assert!(snapshot.pool.contains_key(&id));
        assert_eq!(state[&id].cwd, cwd);
        assert_eq!(runtime.current_size(), (35, 102));
        assert!(state[&id].pending_agent_resume_plan.is_none());
        runtime.shutdown();
    }
}
