use std::sync::Arc;

#[cfg(herdr_pty_supervisor)]
use crate::platform::pty_supervisor::runtime as supervised;

use crate::render_signal::RenderSignal;

use bytes::Bytes;
use ratatui::{layout::Rect, Frame};
use tokio::sync::{mpsc, Notify};

use crate::events::AppEvent;
use crate::layout::PaneId;

/// Live runtime for a server-owned terminal.
///
/// The PTY implementation still delegates to the legacy pane runtime while the
/// migration proceeds, but production code now depends on this terminal-layer
/// type instead of the pane module's implementation detail.
pub struct TerminalRuntime(
    crate::pane::PaneRuntime,
    #[cfg(herdr_pty_supervisor)] Option<supervised::Link>,
);

impl TerminalRuntime {
    fn direct(runtime: crate::pane::PaneRuntime) -> Self {
        Self(
            runtime,
            #[cfg(herdr_pty_supervisor)]
            None,
        )
    }

    #[cfg(herdr_pty_supervisor)]
    pub(crate) fn supervisor(&self) -> Option<&supervised::Link> {
        self.1.as_ref()
    }

    pub(crate) fn prepare_wait(&self) -> std::io::Result<()> {
        #[cfg(herdr_pty_supervisor)]
        if let Some(link) = self.supervisor() {
            return link.prepare_wait();
        }
        Err(std::io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn enter_wait(&self) -> std::io::Result<()> {
        #[cfg(herdr_pty_supervisor)]
        if let Some(link) = self.supervisor() {
            return link.enter_wait();
        }
        Err(std::io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn cancel_wait(&self) -> std::io::Result<()> {
        #[cfg(herdr_pty_supervisor)]
        if let Some(link) = self.supervisor() {
            return link.cancel_wait();
        }
        Err(std::io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn event_source(&self) -> PaneId {
        self.0.event_source()
    }

    pub(crate) fn runtime_identity(&self) -> crate::pane::RuntimeIdentity {
        self.0.runtime_identity()
    }

    pub(crate) fn pool_exit_confirmed(&self, reason: crate::platform::ChildExitReason) -> bool {
        #[cfg(herdr_pty_supervisor)]
        if let Some(link) = self.supervisor() {
            return link.pool_exit_confirmed();
        }
        reason != crate::platform::ChildExitReason::WaitFailed
    }

    pub(crate) fn stop_pool_member(&mut self) -> std::io::Result<()> {
        #[cfg(herdr_pty_supervisor)]
        if let Some(link) = self.1.as_mut() {
            return link.stop();
        }
        self.0.stop_pool_member()
    }

    pub fn shutdown(self) {
        #[cfg(herdr_pty_supervisor)]
        if self.1.is_some() {
            self.0.preserve_for_handoff();
            return;
        }
        self.0.shutdown();
    }

    #[cfg(unix)]
    pub fn duplicate_handoff_fd(&self) -> std::io::Result<std::os::fd::RawFd> {
        self.0.duplicate_handoff_fd()
    }

    #[cfg(any(unix, herdr_pty_supervisor))]
    pub fn preserve_for_handoff(self) {
        #[cfg(herdr_pty_supervisor)]
        if let Some(mut link) = self.1 {
            link.release();
        }
        self.0.preserve_for_handoff()
    }

    #[cfg(any(unix, herdr_pty_supervisor))]
    pub fn assume_handoff_ownership(&mut self) {
        #[cfg(herdr_pty_supervisor)]
        if let Some(link) = self.1.as_mut() {
            link.own();
            return;
        }
        self.0.assume_handoff_ownership();
    }

    #[cfg(any(unix, herdr_pty_supervisor))]
    pub fn set_handoff_reader_paused(&self, paused: bool) {
        #[cfg(herdr_pty_supervisor)]
        if let Some(link) = self.supervisor() {
            if !paused {
                link.resume();
            }
        }
        self.0.set_handoff_reader_paused(paused);
    }

    #[cfg(any(unix, herdr_pty_supervisor))]
    pub fn pause_handoff_reader(&self, timeout: std::time::Duration) -> std::io::Result<()> {
        #[cfg(all(windows, herdr_pty_supervisor))]
        if let Some(link) = self.supervisor() {
            link.freeze_reads(timeout)?;
        }
        #[cfg(all(windows, herdr_pty_supervisor))]
        self.0.pause_handoff_reader(timeout).inspect_err(|_| {
            if let Some(link) = self.supervisor() {
                link.resume();
            }
        })?;
        #[cfg(unix)]
        self.0.pause_handoff_reader(timeout)?;
        #[cfg(herdr_pty_supervisor)]
        if let Some(link) = self.supervisor() {
            if let Err(err) = link.pause() {
                #[cfg(windows)]
                link.resume();
                self.0.set_handoff_reader_paused(false);
                return Err(err);
            }
        }
        Ok(())
    }

    #[cfg(any(unix, herdr_pty_supervisor))]
    pub fn handoff_runtime_state(
        &self,
        pane_id: u32,
    ) -> crate::handoff_runtime::HandoffRuntimeState {
        self.0.handoff_runtime_state(pane_id)
    }

    #[cfg(any(unix, herdr_pty_supervisor))]
    pub(crate) fn latest_program_status_report(&self) -> Option<crate::pane::ProgramStatusReport> {
        self.0.latest_program_status_report()
    }

    #[cfg(unix)]
    pub fn handoff_history_ansi(&self) -> Option<String> {
        self.0.handoff_history_ansi()
    }

    #[cfg(unix)]
    pub fn from_handoff_fd(
        import: crate::handoff_runtime::ImportedHandoffRuntime,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        #[cfg(herdr_pty_supervisor)]
        let link = supervised::take(import.master_fd);
        crate::pane::PaneRuntime::from_handoff_fd(
            import,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
        )
        .map(|runtime| {
            Self(
                runtime,
                #[cfg(herdr_pty_supervisor)]
                link,
            )
        })
    }

    #[cfg(all(windows, herdr_pty_supervisor))]
    pub fn from_handoff_fd(
        import: crate::handoff_runtime::ImportedHandoffRuntime,
        scrollback_limit_bytes: usize,
        theme: crate::terminal_theme::TerminalTheme,
        appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        notify: Arc<Notify>,
        dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        let link = supervised::take(import.master_fd)
            .ok_or_else(|| std::io::Error::other("missing ConPTY import"))?;
        let runtime = crate::pane::PaneRuntime::from_conpty(
            link.spawned(),
            import.state,
            link.powershell(),
            scrollback_limit_bytes,
            theme,
            appearance,
            events,
            notify,
            dirty,
        )?;
        Ok(Self(runtime, Some(link)))
    }

    // Wrapper mirrors pane runtime construction arguments.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        shell_config: crate::pane::PaneShellConfig<'_>,
        launch_env: &crate::pane::PaneLaunchEnv,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        #[cfg(herdr_pty_supervisor)]
        if supervised::enabled() {
            return Self::spawn_with_initial_history(
                pane_id,
                rows,
                cols,
                cwd,
                scrollback_limit_bytes,
                host_terminal_theme,
                host_terminal_appearance,
                shell_config,
                launch_env,
                None,
                events,
                render_notify,
                render_dirty,
            );
        }
        crate::pane::PaneRuntime::spawn(
            pane_id,
            rows,
            cols,
            cwd,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            shell_config,
            launch_env,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self::direct)
    }

    // Wrapper mirrors pane runtime construction arguments.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_initial_history(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        shell_config: crate::pane::PaneShellConfig<'_>,
        launch_env: &crate::pane::PaneLaunchEnv,
        initial_history_ansi: Option<&str>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        #[cfg(herdr_pty_supervisor)]
        if supervised::enabled() {
            #[cfg(unix)]
            let argv = {
                let shell = shell_config.default_shell.trim();
                let shell = if shell.is_empty() {
                    std::env::var("SHELL")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "/bin/sh".into())
                } else {
                    shell.to_owned()
                };
                let mut argv = vec![shell];
                if matches!(shell_config.mode, crate::config::ShellModeConfig::Login) {
                    argv.push("-l".into());
                }
                argv
            };
            return Self::spawn_supervised(
                pane_id,
                rows,
                cols,
                cwd,
                #[cfg(unix)]
                &argv,
                #[cfg(windows)]
                crate::pane::pane_shell_command_builder(shell_config)?,
                #[cfg(windows)]
                crate::pane::uses_windows_powershell_pane_shell(shell_config),
                launch_env,
                scrollback_limit_bytes,
                host_terminal_theme,
                host_terminal_appearance,
                initial_history_ansi,
                events,
                render_notify,
                render_dirty,
            );
        }
        crate::pane::PaneRuntime::spawn_with_initial_history(
            pane_id,
            rows,
            cols,
            cwd,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            shell_config,
            launch_env,
            initial_history_ansi,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self::direct)
    }

    // Wrapper mirrors pane runtime construction arguments.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_shell_command(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        command: &str,
        launch_env: &crate::pane::PaneLaunchEnv,
        agent_detection: crate::pane::AgentDetection,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        #[cfg(herdr_pty_supervisor)]
        if supervised::enabled() && agent_detection == crate::pane::AgentDetection::Enabled {
            let cmd = crate::platform::pane_custom_command_pty_builder(command);
            #[cfg(unix)]
            let argv = cmd
                .get_argv()
                .iter()
                .map(|s| {
                    s.to_str()
                        .map(str::to_owned)
                        .ok_or(std::io::ErrorKind::InvalidInput)
                })
                .collect::<Result<Vec<_>, _>>()?;
            return Self::spawn_supervised(
                pane_id,
                rows,
                cols,
                cwd,
                #[cfg(unix)]
                &argv,
                #[cfg(windows)]
                cmd,
                #[cfg(windows)]
                false,
                launch_env,
                scrollback_limit_bytes,
                host_terminal_theme,
                host_terminal_appearance,
                None,
                events,
                render_notify,
                render_dirty,
            );
        }
        crate::pane::PaneRuntime::spawn_shell_command(
            pane_id,
            rows,
            cols,
            cwd,
            command,
            launch_env,
            agent_detection,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self::direct)
    }

    // Wrapper mirrors pane runtime construction arguments, including detection policy.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_argv_command(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        argv: &[String],
        launch_env: &crate::pane::PaneLaunchEnv,
        agent_detection: crate::pane::AgentDetection,
        host_context_ack: Option<Arc<crate::pane::HostContextAck>>,
        scrollback_limit_bytes: usize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
        events: mpsc::Sender<AppEvent>,
        render_notify: Arc<Notify>,
        render_dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        #[cfg(herdr_pty_supervisor)]
        if supervised::enabled()
            && agent_detection == crate::pane::AgentDetection::Enabled
            && host_context_ack.is_none()
            && !argv.is_empty()
        {
            return Self::spawn_supervised(
                pane_id,
                rows,
                cols,
                cwd,
                #[cfg(unix)]
                argv,
                #[cfg(windows)]
                portable_pty::CommandBuilder::from_argv(argv.iter().map(Into::into).collect()),
                #[cfg(windows)]
                false,
                launch_env,
                scrollback_limit_bytes,
                host_terminal_theme,
                host_terminal_appearance,
                None,
                events,
                render_notify,
                render_dirty,
            );
        }
        crate::pane::PaneRuntime::spawn_argv_command(
            pane_id,
            rows,
            cols,
            cwd,
            argv,
            launch_env,
            agent_detection,
            host_context_ack,
            scrollback_limit_bytes,
            host_terminal_theme,
            host_terminal_appearance,
            events,
            render_notify,
            render_dirty,
        )
        .map(Self::direct)
    }

    #[cfg(herdr_pty_supervisor)]
    // Mirrors the existing terminal constructors, keeping the real actor and parser.
    #[allow(clippy::too_many_arguments)]
    fn spawn_supervised(
        pane_id: PaneId,
        rows: u16,
        cols: u16,
        cwd: std::path::PathBuf,
        #[cfg(unix)] argv: &[String],
        #[cfg(windows)] command: portable_pty::CommandBuilder,
        #[cfg(windows)] powershell: bool,
        launch_env: &crate::pane::PaneLaunchEnv,
        scrollback_limit_bytes: usize,
        theme: crate::terminal_theme::TerminalTheme,
        appearance: Option<crate::terminal_theme::HostAppearance>,
        history: Option<&str>,
        events: mpsc::Sender<AppEvent>,
        notify: Arc<Notify>,
        dirty: Arc<RenderSignal>,
    ) -> std::io::Result<Self> {
        let registration = crate::server::registration::Launch::new(pane_id, &cwd, launch_env)?;
        #[cfg(windows)]
        let controller = {
            let command = crate::pane::windows_pane_command(command, &cwd, launch_env);
            supervised::Controller::launch(command, rows, cols, powershell, &registration)?
        };
        #[cfg(unix)]
        let controller = supervised::Controller::launch(argv, rows, cols, &registration, |args| {
            let (tx, _rx) = mpsc::channel(4);
            crate::pane::PaneRuntime::spawn_argv_command(
                pane_id,
                rows,
                cols,
                cwd,
                args,
                launch_env,
                crate::pane::AgentDetection::Disabled,
                None,
                0,
                Default::default(),
                None,
                tx,
                Arc::new(Notify::new()),
                Arc::new(RenderSignal::new()),
            )
        })?;
        let state = crate::handoff_runtime::HandoffRuntimeState {
            pane_id: pane_id.raw(),
            child_pid: controller.ticket.pid,
            rows,
            cols,
            cell_width_px: 0,
            cell_height_px: 0,
            keyboard_protocol_flags: 0,
            keyboard_protocol_ansi: None,
            input_state: None,
            terminal_title: None,
            initial_history_ansi: history.map(str::to_owned),
            agent_state: None,
            program_status: None,
        };
        let master_fd = supervised::stage(controller.ticket.clone(), Some(controller))?;
        let mut runtime = Self::from_handoff_fd(
            crate::handoff_runtime::ImportedHandoffRuntime { state, master_fd },
            scrollback_limit_bytes,
            theme,
            appearance,
            events,
            notify,
            dirty,
        )?;
        runtime.assume_handoff_ownership();
        runtime.set_handoff_reader_paused(false);
        Ok(runtime)
    }

    pub fn apply_host_terminal_theme(&self, theme: crate::terminal_theme::TerminalTheme) {
        self.0.apply_host_terminal_theme(theme);
    }

    pub fn apply_host_terminal_appearance(
        &self,
        appearance: Option<crate::terminal_theme::HostAppearance>,
    ) {
        self.0.apply_host_terminal_appearance(appearance);
    }

    pub fn begin_graceful_release(&self, agent: crate::detect::Agent) {
        self.0.begin_graceful_release(agent);
    }

    pub fn reset_agent_detection(&self) {
        self.0.reset_agent_detection();
    }

    #[cfg(test)]
    pub(crate) fn agent_detection_reset_notify_for_test(
        &self,
    ) -> std::sync::Arc<tokio::sync::Notify> {
        self.0.agent_detection_reset_notify_for_test()
    }

    pub(crate) fn sync_detection_authority(&self, terminal: &super::TerminalState) {
        use crate::pane::DetectionAuthority;
        let authority = if terminal.program_status_active() {
            DetectionAuthority::Program
        } else if terminal.full_lifecycle_hook_authority_active() {
            DetectionAuthority::Hook
        } else {
            DetectionAuthority::Process
        };
        self.0
            .set_self_reported_agent_active(terminal.self_reported_agent_active());
        self.0.set_question_detection_enabled(
            terminal.effective_known_agent() == Some(crate::detect::Agent::Codex)
                && terminal.state == crate::detect::AgentState::Working,
            terminal.pending_question_session_generation(),
        );
        self.0.set_detection_authority(authority);
    }

    pub(crate) fn question_detection_epoch(&self) -> u64 {
        self.0.question_detection_epoch()
    }

    pub(crate) fn accept_reported_shell_return(&self, observed_at: std::time::Instant) -> bool {
        self.0.accept_reported_shell_return(observed_at)
    }

    pub fn resize(&self, rows: u16, cols: u16, cell_width_px: u32, cell_height_px: u32) {
        #[cfg(all(unix, herdr_pty_supervisor))]
        if let Some(link) = self.supervisor() {
            if self.0.current_size() != (rows, cols) {
                link.resize(rows, cols, false, None);
            }
        }
        self.0.resize(rows, cols, cell_width_px, cell_height_px);
    }

    pub(crate) fn resize_with_completion(
        &self,
        rows: u16,
        cols: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> tokio::sync::oneshot::Receiver<std::io::Result<()>> {
        #[cfg(all(unix, herdr_pty_supervisor))]
        if let Some(link) = self.supervisor() {
            self.0.resize(rows, cols, cell_width_px, cell_height_px);
            let (tx, rx) = tokio::sync::oneshot::channel();
            link.resize(rows, cols, false, Some(tx));
            return rx;
        }
        self.0
            .resize_with_completion(rows, cols, cell_width_px, cell_height_px)
    }

    #[cfg(any(unix, herdr_pty_supervisor))]
    pub fn nudge_child_redraw_after_handoff(&self) {
        #[cfg(herdr_pty_supervisor)]
        if let Some(link) = self.supervisor() {
            let (rows, cols) = self.0.current_size();
            link.resize(rows, cols, true, None);
            #[cfg(unix)]
            return;
        }
        #[cfg(unix)]
        self.0.nudge_child_redraw_after_handoff();
    }

    pub fn scroll_up(&self, lines: usize) {
        self.0.scroll_up(lines);
    }

    pub fn scroll_down(&self, lines: usize) {
        self.0.scroll_down(lines);
    }

    pub fn scroll_reset(&self) {
        self.0.scroll_reset();
    }

    pub fn clear_screen(&self) -> Result<(), String> {
        self.0.clear_screen()
    }

    pub fn set_scroll_offset_from_bottom(&self, lines: usize) {
        self.0.set_scroll_offset_from_bottom(lines);
    }

    pub fn scroll_metrics(&self) -> Option<crate::pane::ScrollMetrics> {
        self.0.scroll_metrics()
    }

    pub(crate) fn search_text_window(
        &self,
        query: &str,
        case_sensitive: bool,
        direction: crate::pane::TerminalSearchDirection,
        cursor: crate::pane::TerminalTextPoint,
        previous: Option<(
            crate::pane::TerminalTextPoint,
            crate::pane::TerminalTextPoint,
        )>,
        limit: usize,
    ) -> crate::pane::TerminalSearchWindow {
        self.0
            .search_text_window(query, case_sensitive, direction, cursor, previous, limit)
    }

    pub(crate) fn word_motion_target(
        &self,
        row: u32,
        col: u16,
        motion: crate::pane::TerminalWordMotion,
    ) -> Option<crate::pane::TerminalTextPoint> {
        self.0.word_motion_target(row, col, motion)
    }

    pub(crate) fn terminal_dimensions(&self) -> Option<(u16, u16)> {
        self.0.terminal_dimensions()
    }

    pub(crate) fn paragraph_motion_target(
        &self,
        row: u32,
        direction: i8,
    ) -> Option<crate::pane::TerminalTextPoint> {
        self.0.paragraph_motion_target(row, direction)
    }

    pub fn bracketed_paste_enabled(&self) -> bool {
        self.0.bracketed_paste_enabled()
    }

    pub fn mouse_reporting_enabled(&self) -> bool {
        self.0.mouse_reporting_enabled()
    }

    pub fn sgr_pixel_mouse_enabled(&self) -> bool {
        self.0.sgr_pixel_mouse_enabled()
    }

    pub fn plain_page_keys_use_host_scrollback(&self) -> Option<bool> {
        self.0.plain_page_keys_use_host_scrollback()
    }

    /// Reads only whether the alternate screen is active.
    pub fn alternate_screen_active(&self) -> bool {
        self.0.alternate_screen_active()
    }

    pub fn cursor_state(
        &self,
        area: Rect,
        show_cursor: bool,
    ) -> Option<crate::pane::TerminalCursorState> {
        self.0.cursor_state(area, show_cursor)
    }

    pub fn synchronized_output_active(&self) -> bool {
        self.0.synchronized_output_active()
    }

    pub(crate) fn synchronized_output_state(&self) -> (bool, u64) {
        self.0.synchronized_output_state()
    }

    pub fn visible_text(&self) -> String {
        self.0.visible_text()
    }

    pub fn visible_ansi(&self) -> String {
        self.0.visible_ansi()
    }

    pub fn detection_text(&self) -> String {
        self.0.detection_text()
    }

    pub fn terminal_title(&self) -> Option<String> {
        self.0.terminal_title()
    }

    pub fn agent_osc_title(&self) -> String {
        self.0.agent_osc_title()
    }

    pub fn agent_osc_progress(&self) -> String {
        self.0.agent_osc_progress()
    }

    pub(crate) fn recent_text_snapshot(&self, lines: usize) -> crate::pane::TerminalReadSnapshot {
        self.0.recent_text_snapshot(lines)
    }

    pub(crate) fn recent_ansi_snapshot(&self, lines: usize) -> crate::pane::TerminalReadSnapshot {
        self.0.recent_ansi_snapshot(lines)
    }

    #[cfg(test)]
    pub fn recent_unwrapped_text(&self, lines: usize) -> String {
        self.0.recent_unwrapped_text_snapshot(lines).text
    }

    pub(crate) fn recent_unwrapped_text_snapshot(
        &self,
        lines: usize,
    ) -> crate::pane::TerminalReadSnapshot {
        self.0.recent_unwrapped_text_snapshot(lines)
    }

    pub(crate) fn recent_unwrapped_ansi_snapshot(
        &self,
        lines: usize,
    ) -> crate::pane::TerminalReadSnapshot {
        self.0.recent_unwrapped_ansi_snapshot(lines)
    }

    pub fn snapshot_history(&self) -> Option<String> {
        self.0.snapshot_history()
    }

    pub fn extract_selection(&self, selection: &crate::selection::Selection) -> Option<String> {
        self.0.extract_selection(selection)
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, show_cursor: bool) {
        self.0.render(frame, area, show_cursor);
    }

    pub(crate) fn collect_dirty_patch_snapshot(
        &self,
        area_width: u16,
        area_height: u16,
    ) -> Option<crate::pane::TerminalDirtyPatchSnapshot> {
        self.0.collect_dirty_patch_snapshot(area_width, area_height)
    }

    pub fn visible_hyperlinks(&self, area: Rect) -> Vec<((u16, u16), String, String)> {
        self.0.visible_hyperlinks(area)
    }

    pub(crate) fn link_regions_at(
        &self,
        col: u16,
        row: u16,
        resolve: fn(&str, usize) -> Option<std::ops::Range<usize>>,
    ) -> Vec<crate::api::schema::PaneLinkRegion> {
        self.0.link_regions_at(col, row, resolve)
    }

    pub(crate) fn link_target_at(&self, col: u16, row: u16) -> Option<crate::ghostty::LinkTarget> {
        self.0.link_target_at(col, row)
    }

    pub fn kitty_image_placements_with_data_filter<F>(
        &self,
        needs_data: F,
    ) -> Vec<crate::ghostty::KittyImagePlacement>
    where
        F: FnMut(crate::ghostty::KittyImageDescriptor) -> bool,
    {
        self.0.kitty_image_placements_with_data_filter(needs_data)
    }

    pub(crate) fn kitty_image_fingerprints(&self, image_ids: &[u32]) -> Vec<Option<u64>> {
        self.0.kitty_image_fingerprints(image_ids)
    }

    pub fn keyboard_protocol(&self) -> crate::input::KeyboardProtocol {
        self.0.keyboard_protocol()
    }

    pub fn modify_other_keys_level(&self) -> u8 {
        self.0.modify_other_keys_level()
    }

    pub fn encode_terminal_key(&self, key: crate::input::TerminalKey) -> Vec<u8> {
        self.0.encode_terminal_key(key)
    }

    pub fn try_send_bytes(&self, bytes: Bytes) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.0.try_send_bytes(bytes)
    }

    pub(crate) fn validate_input_submission(&self, bytes: &[u8]) -> std::io::Result<()> {
        self.0.validate_input_submission(bytes)
    }

    pub fn queue_user_input_submission(
        &self,
        text: Bytes,
        enter: Bytes,
        delay: std::time::Duration,
        deadline: Option<std::time::Instant>,
    ) -> std::io::Result<std::sync::mpsc::Receiver<std::io::Result<()>>> {
        self.0
            .queue_user_input_submission(text, enter, delay, deadline)
    }

    pub fn try_send_paste(&self, text: String) -> Result<(), mpsc::error::TrySendError<Bytes>> {
        self.0.try_send_paste(text)
    }

    pub fn try_send_focus_event(&self, event: crate::ghostty::FocusEvent) -> bool {
        self.0.try_send_focus_event(event)
    }

    pub fn wheel_routing(&self) -> Option<crate::pane::WheelRouting> {
        self.0.wheel_routing()
    }

    pub(crate) fn screen_text_snapshot(
        &self,
    ) -> Option<(
        crate::ghostty::ActiveScreen,
        crate::terminal::ScreenSnapshot,
    )> {
        let (screen, cols, rows) = self.0.screen_text_snapshot()?;
        Some((screen, crate::terminal::ScreenSnapshot { cols, rows }))
    }

    pub(crate) fn screen_text_snapshot_with_seq(
        &self,
    ) -> Option<(
        crate::ghostty::ActiveScreen,
        crate::terminal::ScreenSnapshot,
        u64,
    )> {
        for _ in 0..3 {
            let before = self.content_seq();
            if !before.is_multiple_of(2) {
                continue;
            }
            let (screen, snapshot) = self.screen_text_snapshot()?;
            let after = self.content_seq();
            if before == after {
                return Some((screen, snapshot, after));
            }
        }
        None
    }

    pub fn encode_mouse_button(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        self.0.encode_mouse_button(kind, position, modifiers)
    }

    pub(crate) fn encode_mouse_motion(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        self.0.encode_mouse_motion(kind, position, modifiers)
    }

    pub(crate) fn encode_mouse_wheel(
        &self,
        kind: crossterm::event::MouseEventKind,
        position: crate::input::mouse::Position,
        modifiers: crossterm::event::KeyModifiers,
    ) -> Option<Vec<u8>> {
        self.0.encode_mouse_wheel(kind, position, modifiers)
    }

    pub(crate) fn pixel_size(&self) -> Option<(u32, u32)> {
        self.0.pixel_size()
    }

    pub fn encode_alternate_scroll(
        &self,
        kind: crossterm::event::MouseEventKind,
    ) -> Option<Vec<u8>> {
        self.0.encode_alternate_scroll(kind)
    }

    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        self.0.cwd()
    }

    pub(crate) fn reported_cwd(&self) -> Option<std::path::PathBuf> {
        self.0.reported_cwd()
    }

    pub fn cwd_for_persistence(&self) -> Option<std::path::PathBuf> {
        self.0.cwd_for_persistence()
    }

    pub fn follow_cwd(&self) -> Option<std::path::PathBuf> {
        self.0.follow_cwd()
    }

    pub fn foreground_cwd(&self) -> Option<std::path::PathBuf> {
        self.0.foreground_cwd()
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.0.child_pid()
    }

    pub(crate) fn current_size(&self) -> (u16, u16) {
        self.0.current_size()
    }

    pub(crate) fn content_seq(&self) -> u64 {
        self.0.content_seq()
    }
}

#[cfg(test)]
impl TerminalRuntime {
    #[cfg(unix)]
    pub(crate) fn test_start_basic_detection(&mut self) -> mpsc::Receiver<crate::events::AppEvent> {
        self.0.test_start_basic_detection()
    }

    #[cfg(unix)]
    pub(crate) async fn test_wait_for_detection_reads(&self, expected: usize) {
        self.0.test_wait_for_detection_reads(expected).await;
    }

    pub(crate) fn test_scroll_metrics_reads(&self) -> usize {
        self.0.test_scroll_metrics_reads()
    }

    #[cfg(unix)]
    pub(crate) fn test_enable_kitty_source_forwarding(&self) {
        self.0.test_enable_kitty_source_forwarding();
    }

    pub(crate) fn test_contend_during_dirty_collection(
        &self,
        bytes: Vec<u8>,
    ) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<bool>) {
        self.0.test_contend_during_dirty_collection(bytes)
    }

    pub(crate) fn test_with_channel(cols: u16, rows: u16) -> (Self, mpsc::Receiver<Bytes>) {
        let (runtime, rx) = crate::pane::PaneRuntime::test_with_channel(cols, rows);
        (Self::direct(runtime), rx)
    }

    #[cfg(unix)]
    pub(crate) fn test_with_actor(actor: crate::pty::actor::PtyIoActorHandle) -> Self {
        Self::direct(crate::pane::PaneRuntime::test_with_actor(actor))
    }

    pub(crate) fn test_with_channel_capacity(
        cols: u16,
        rows: u16,
        capacity: usize,
    ) -> (Self, mpsc::Receiver<Bytes>) {
        let (runtime, rx) =
            crate::pane::PaneRuntime::test_with_channel_capacity(cols, rows, capacity);
        (Self::direct(runtime), rx)
    }

    pub(crate) fn test_with_screen_bytes(cols: u16, rows: u16, bytes: &[u8]) -> Self {
        Self::direct(crate::pane::PaneRuntime::test_with_screen_bytes(
            cols, rows, bytes,
        ))
    }

    #[cfg(unix)]
    pub(crate) fn test_set_child_pid(&self, pid: u32) {
        self.0.test_set_child_pid(pid);
    }

    pub(crate) fn test_process_pty_bytes(&self, bytes: &[u8]) -> Vec<Bytes> {
        self.0.test_process_pty_bytes(bytes)
    }

    pub(crate) fn test_with_scrollback_bytes(
        cols: u16,
        rows: u16,
        scrollback_limit_bytes: usize,
        bytes: &[u8],
    ) -> Self {
        Self::direct(crate::pane::PaneRuntime::test_with_scrollback_bytes(
            cols,
            rows,
            scrollback_limit_bytes,
            bytes,
        ))
    }

    pub(crate) fn test_with_channel_and_scrollback_bytes(
        cols: u16,
        rows: u16,
        scrollback_limit_bytes: usize,
        bytes: &[u8],
        channel_capacity: usize,
    ) -> (Self, mpsc::Receiver<Bytes>) {
        let (runtime, rx) = crate::pane::PaneRuntime::test_with_channel_and_scrollback_bytes(
            cols,
            rows,
            scrollback_limit_bytes,
            bytes,
            channel_capacity,
        );
        (Self::direct(runtime), rx)
    }
}
