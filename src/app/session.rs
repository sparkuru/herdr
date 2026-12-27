use std::time::{Duration, Instant};

use super::{App, SESSION_SAVE_DEBOUNCE};

enum SessionSaveJob {
    Clear,
    Save {
        snapshot: Box<crate::persist::SessionSnapshot>,
        history: Option<crate::persist::SessionHistorySnapshot>,
    },
}

impl App {
    pub(super) fn schedule_session_save(&mut self) {
        // Explicit layout mutations (including pool transitions) schedule
        // directly before the API reply. The debounced path clears the flag
        // first, so ordinary status updates still coalesce.
        #[cfg(herdr_pty_supervisor)]
        if self.state.session_dirty && crate::platform::pty_supervisor::runtime::enabled() {
            crate::platform::pty_supervisor::runtime::DIRTY
                .store(true, std::sync::atomic::Ordering::Release);
        }
        if self.policy.persist_session {
            self.pane_exit_checkpoint_pending = false;
            self.session_save_deadline = Some(Instant::now() + SESSION_SAVE_DEBOUNCE);
        }
    }

    pub(crate) fn sync_session_save_schedule(&mut self) {
        if self.state.session_dirty {
            self.state.session_dirty = false;
            self.schedule_session_save();
        }
    }

    fn reap_finished_session_save(&mut self) {
        if self
            .session_save_thread
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
        {
            if let Some(thread) = self.session_save_thread.take() {
                let _ = thread.join();
            }
        }
    }

    pub(crate) fn capture_session_snapshot(&self) -> crate::persist::SessionSnapshot {
        let mut snapshot = crate::persist::capture(
            &self.state.workspaces,
            &self.state.terminals,
            &self.terminal_runtimes,
            self.state.active,
            self.state.selected,
        );
        // Popups also have a runtime outside the workspace layout.
        snapshot.pool.retain(|id, saved| {
            let Some(route) = self.pool_route(id) else {
                return false;
            };
            saved.origin_workspace.clone_from(&route.origin_workspace);
            saved.origin_tab.clone_from(&route.origin_tab);
            true
        });
        #[cfg(herdr_pty_supervisor)]
        self.preserve_pending_sizes(&mut snapshot);
        snapshot
    }

    fn capture_session_save_job(&self) -> SessionSaveJob {
        let snapshot = self.capture_session_snapshot();
        if snapshot.workspaces.is_empty() && snapshot.pool.is_empty() {
            return SessionSaveJob::Clear;
        }
        let history = self.persist_pane_history.then(|| {
            crate::persist::capture_history(
                &snapshot,
                &self.state.workspaces,
                &self.terminal_runtimes,
            )
        });
        SessionSaveJob::Save {
            snapshot: Box::new(snapshot),
            history,
        }
    }

    pub(crate) fn start_background_session_save(&mut self) {
        if !self.policy.persist_session {
            self.session_save_deadline = None;
            return;
        }

        if self.pane_exit_checkpoint_pending && !self.state.session_dirty {
            self.session_save_deadline = None;
            return;
        }

        self.reap_finished_session_save();
        if self.session_save_thread.is_some() {
            self.session_save_deadline = Some(Instant::now() + Duration::from_millis(250));
            return;
        }

        let job = self.capture_session_save_job();
        self.pane_exit_checkpoint_pending = false;
        self.session_save_deadline = None;
        let writer = self.session_writer.clone();
        match std::thread::Builder::new()
            .name("herdr-session-save".into())
            .spawn(move || run_session_save_job(job, &writer))
        {
            Ok(thread) => self.session_save_thread = Some(thread),
            Err(err) => {
                tracing::warn!(err = %err, "failed to spawn session save thread; saving inline");
                run_session_save_job(self.capture_session_save_job(), &self.session_writer);
            }
        }
    }

    #[cfg(herdr_pty_supervisor)]
    pub(crate) fn save_for_handoff(
        &mut self,
        snapshot: &crate::persist::SessionSnapshot,
    ) -> std::io::Result<()> {
        if let Some(thread) = self.session_save_thread.take() {
            thread
                .join()
                .map_err(|_| std::io::Error::other("session writer failed"))?;
        }
        let history = self.persist_pane_history.then(|| {
            crate::persist::capture_history(
                snapshot,
                &self.state.workspaces,
                &self.terminal_runtimes,
            )
        });
        self.session_writer
            .lock()
            .map_err(|_| std::io::Error::other("session writer poisoned"))?
            .try_save(snapshot, history.as_ref())
    }

    pub(crate) fn save_session_now(&mut self) {
        if let Some(thread) = self.session_save_thread.take() {
            let _ = thread.join();
        }

        if !self.policy.persist_session {
            self.session_save_deadline = None;
            return;
        }

        run_session_save_job(self.capture_session_save_job(), &self.session_writer);
        self.pane_exit_checkpoint_pending = false;
        self.session_save_deadline = None;
    }

    pub(crate) fn checkpoint_session_before_pane_exit(&mut self) {
        if !self.policy.persist_session
            || (self.pane_exit_checkpoint_pending && !self.state.session_dirty)
        {
            return;
        }
        self.save_session_now();
        self.pane_exit_checkpoint_pending = true;
        self.state.session_dirty = false;
    }

    pub(crate) fn finish_checkpointed_pane_exit(&mut self) {
        if self.pane_exit_checkpoint_pending {
            self.state.session_dirty = false;
            self.session_save_deadline = None;
        }
    }

    /// Capture before PTY shutdown. Bound the disk flush, including any
    /// preceding autosave, while the platform shutdown monitor is still held.
    #[cfg(herdr_pty_supervisor)]
    pub(crate) fn save_for_host_shutdown(&mut self) {
        if !self.policy.persist_session
            || (self.pane_exit_checkpoint_pending && !self.state.session_dirty)
        {
            return;
        }
        let job = self.capture_session_save_job();
        let previous = self.session_save_thread.take();
        let writer = self.session_writer.clone();
        let (done, wait) = std::sync::mpsc::channel();
        let result = std::thread::Builder::new()
            .name("herdr-shutdown-save".into())
            .spawn(move || {
                if let Some(previous) = previous {
                    let _ = previous.join();
                }
                run_session_save_job(job, &writer);
                let _ = done.send(());
            });
        match result {
            Err(err) => tracing::warn!(%err, "could not start shutdown save"),
            Ok(_) => {
                if let Err(err) = wait.recv_timeout(Duration::from_secs(2)) {
                    tracing::warn!(%err, "shutdown save not confirmed");
                }
            }
        }
    }

    pub(crate) fn save_session_on_shutdown(&mut self) {
        if self.pane_exit_checkpoint_pending && !self.state.session_dirty {
            self.session_save_deadline = None;
            return;
        }
        self.save_session_now();
    }
}

fn run_session_save_job(
    job: SessionSaveJob,
    writer: &std::sync::Mutex<crate::persist::SessionWriter>,
) {
    let mut writer = match writer.lock() {
        Ok(writer) => writer,
        Err(err) => {
            tracing::warn!(err = %err, "session writer is poisoned; refusing to modify session");
            return;
        }
    };
    match job {
        SessionSaveJob::Clear => writer.clear(),
        SessionSaveJob::Save { snapshot, history } => writer.save(&snapshot, history.as_ref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{TerminalId, TerminalRuntime, TerminalState};

    #[tokio::test]
    async fn pool_only_save_excludes_unregistered_runtimes_and_clears_after_exit() {
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            tokio::sync::mpsc::unbounded_channel().1,
            crate::api::EventHub::default(),
        );
        let id = TerminalId::alloc();
        let mut terminal = TerminalState::new(id.clone(), std::env::current_dir().unwrap());
        terminal.set_detected_state(
            Some(crate::detect::Agent::Codex),
            crate::detect::AgentState::Working,
        );
        app.state.terminals.insert(id.clone(), terminal);
        app.terminal_runtimes
            .insert(id.clone(), TerminalRuntime::test_with_channel(80, 24).0);
        assert!(matches!(
            app.capture_session_save_job(),
            SessionSaveJob::Clear
        ));
        app.register_pool_runtime(&id, None).unwrap();
        assert!(!app.ensure_default_workspace());
        let SessionSaveJob::Save { snapshot, .. } = app.capture_session_save_job() else {
            panic!("empty layout lost its background terminal");
        };
        assert!(snapshot.workspaces.is_empty());
        assert!(snapshot.pool.contains_key(&id));
        #[cfg(herdr_pty_supervisor)]
        {
            let reboot = crate::app::reboot::State::restore(
                &snapshot,
                &[],
                &app.state.terminals,
                crate::app::Reboot::Waiting,
            );
            let observation = reboot.observations.front().unwrap();
            assert!(observation.waiting);
            assert_eq!(observation.pane, format!("pool {id}"));
            assert_eq!(observation.state, crate::detect::AgentState::Working);
        }
        app.terminal_runtimes.remove(&id);
        assert!(matches!(
            app.capture_session_save_job(),
            SessionSaveJob::Clear
        ));
    }
}
