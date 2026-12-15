//! Per-connection lifecycle for the optional independent terminal surface.

use crate::client::endpoint::{ClientEndpointId, EndpointRegistry, EndpointSendOutcome};
use crate::client::shell::{ClientShellInput, ClientShellState};
use crate::protocol::terminal_host::{
    self, Context, Entry, Frame, Request, RequestAction, Status, StatusEvent,
};
use crate::protocol::{ClientPaneInputEvent, ClientSurfaceSize};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Lease {
    endpoint: ClientEndpointId,
    generation: u64,
    boot_id: String,
}

fn is_search_entry(entry: &Entry) -> bool {
    entry.plugin_id == "fork.files" && entry.entrypoint == "search"
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum WorkspaceProvider {
    #[default]
    Auto,
    Native,
    Plugin,
}

/// Client-local presentation lease. Every server identity is checked against the
/// currently active connection before it can change the dock.
pub(super) struct TerminalHostClient {
    pub(super) remote: Option<Box<super::file_connection::FileConnection>>,
    provider: WorkspaceProvider,
    lease: Option<Lease>,
    next_request: u64,
    list_request: Option<u64>,
    open_request: Option<u64>,
    // Target of the current instance or outstanding Open, independent of rail clicks.
    opening_search: bool,
    entries: Vec<Entry>,
    instance: Option<String>,
    desired: Option<ClientSurfaceSize>,
    sent_geometry: Option<Option<ClientSurfaceSize>>,
    sent_focus: Option<bool>,
    preview_focus: Option<u64>,
    preview_serial: u64,
    pending_context: Option<(String, Context)>,
    pending_frame: Option<Frame>,
    attempted_open: bool,
    snapshot_focus: Option<(Option<String>, Option<String>)>,
}

impl TerminalHostClient {
    pub(super) fn for_launch(local: bool) -> Self {
        let mut host = Self::new(local);
        if local {
            host.provider = match std::env::var("HERDR_WORKSPACE_PROVIDER").as_deref() {
                Ok("plugin") => WorkspaceProvider::Plugin,
                Ok("native") => WorkspaceProvider::Native,
                _ => WorkspaceProvider::Auto,
            };
        }
        host
    }

    pub(super) fn new(allowed: bool) -> Self {
        Self {
            remote: (!allowed).then(Box::default),
            provider: WorkspaceProvider::Auto,
            lease: None,
            next_request: 1,
            list_request: None,
            open_request: None,
            opening_search: false,
            entries: Vec::new(),
            instance: None,
            desired: None,
            sent_geometry: None,
            sent_focus: None,
            preview_focus: None,
            preview_serial: 0,
            pending_context: None,
            pending_frame: None,
            attempted_open: false,
            snapshot_focus: None,
        }
    }

    fn send(&mut self, endpoints: &mut EndpointRegistry, action: RequestAction) -> Option<u64> {
        let lease = self.lease.as_ref()?;
        if !endpoints.accepts(&lease.endpoint, lease.generation) {
            return None;
        }
        let id = self.next_request;
        self.next_request = self.next_request.saturating_add(1);
        let request = Request {
            boot_id: lease.boot_id.clone(),
            request_id: id,
            action,
        };
        let message = terminal_host::request_message(&request).ok()?;
        if endpoints.send_to(&lease.endpoint, &message) != EndpointSendOutcome::Sent {
            return None;
        }
        if let RequestAction::Focus { focused, .. } = request.action {
            self.preview_focus = focused.then_some(id);
        }
        Some(id)
    }

    fn matches(&self, endpoint: &ClientEndpointId, generation: u64, boot: &str) -> bool {
        self.lease.as_ref().is_some_and(|lease| {
            &lease.endpoint == endpoint && lease.generation == generation && lease.boot_id == boot
        })
    }

    pub(super) fn owns_connection(&self, endpoint: &ClientEndpointId, generation: u64) -> bool {
        self.lease
            .as_ref()
            .is_some_and(|lease| &lease.endpoint == endpoint && lease.generation == generation)
    }

    pub(super) fn send_input(
        &mut self,
        endpoints: &mut EndpointRegistry,
        events: Vec<(String, ClientPaneInputEvent)>,
    ) {
        if let Some(remote) = self.remote.as_mut() {
            if !events.is_empty() {
                remote.browser.input(events);
            }
            return;
        }
        let Some(instance_id) = self.instance.clone() else {
            return;
        };
        let mut batch = Vec::new();
        for (target, event) in events {
            if target == instance_id {
                batch.push(event);
            }
            if batch.len() == terminal_host::MAX_INPUT_EVENTS {
                let _ = self.send(
                    endpoints,
                    RequestAction::Input {
                        instance_id: instance_id.clone(),
                        events: std::mem::take(&mut batch),
                    },
                );
            }
        }
        if !batch.is_empty() {
            let _ = self.send(
                endpoints,
                RequestAction::Input {
                    instance_id,
                    events: batch,
                },
            );
        }
    }

    pub(super) fn has_instance(&self) -> bool {
        self.instance.is_some() || self.remote.as_ref().is_some_and(|r| r.browser.visible())
    }

    /// Input can focus this host without a layout change. Avoid recomputing
    /// geometry for every key while still sending focus-in before that input.
    pub(super) fn focus_for_input(
        &mut self,
        endpoints: &mut EndpointRegistry,
        instance_id: &str,
        shell: &ClientShellState,
        captured_focus: Option<bool>,
    ) {
        if self.instance.as_deref() != Some(instance_id) || self.sent_focus == Some(true) {
            return;
        }
        // Motion and scroll can be forwarded while the pane keeps focus.
        if !captured_focus.unwrap_or_else(|| shell.dock_is_focused()) {
            return;
        }
        if self
            .send(
                endpoints,
                RequestAction::Focus {
                    instance_id: instance_id.to_owned(),
                    focused: true,
                },
            )
            .is_some()
        {
            self.sent_focus = Some(true);
        }
    }

    /// Context can race the independent shell snapshot. Invalidate the old
    /// picture on navigation while retaining an already-arrived new context.
    pub(super) fn snapshot_changed(
        &mut self,
        shell: &mut ClientShellState,
        workspace: Option<String>,
        tab: Option<String>,
    ) {
        if let Some(remote) = self.remote.as_mut() {
            remote.snapshot_changed(shell);
        }
        let focus = (workspace, tab);
        if self
            .snapshot_focus
            .as_ref()
            .is_some_and(|old| old != &focus)
        {
            shell.invalidate_dock_context();
            // A client may visit another tab and return before the server's
            // periodic context check. Explicitly request a fresh revision so
            // an unchanged final target can still recover from invalidation.
            self.sent_geometry = None;
            if self.pending_context.as_ref().is_some_and(|(_, context)| {
                context.workspace_id != focus.0 || context.tab_id != focus.1
            }) {
                self.pending_context = None;
                self.pending_frame = None;
            }
        }
        self.snapshot_focus = Some(focus);
    }

    /// Clear and release the old owner before endpoint handoff or disconnect.
    pub(super) fn retire(
        &mut self,
        shell: &mut ClientShellState,
        endpoints: &mut EndpointRegistry,
    ) -> ClientShellInput {
        let mut outcome = ClientShellInput::default();
        shell.set_search_available(false, &mut outcome);
        shell.set_dock_available(false, &mut outcome);
        self.send_input(endpoints, std::mem::take(&mut outcome.dock_events));
        if self
            .remote
            .as_ref()
            .is_some_and(|files| files.browser.local)
        {
            self.remote = None;
        }
        if let Some(instance_id) = self.instance.take() {
            let _ = self.send(endpoints, RequestAction::Close { instance_id });
        }
        self.lease = None;
        self.list_request = None;
        self.open_request = None;
        self.opening_search = false;
        self.entries.clear();
        self.desired = None;
        self.sent_geometry = None;
        self.sent_focus = None;
        self.pending_context = None;
        self.pending_frame = None;
        self.attempted_open = false;
        outcome
    }

    /// Reconcile only on input, connection, resize, or snapshot transitions.
    pub(super) fn reconcile(
        &mut self,
        shell: &mut ClientShellState,
        endpoints: &mut EndpointRegistry,
        size: (u16, u16),
        activation_pending: bool,
    ) -> ClientShellInput {
        let mut outcome = ClientShellInput::default();
        let endpoint = endpoints.active_id().clone();
        // Direct SSH uses the Local registry slot but never acquires a local
        // terminal host lease. Native local browsing must recheck that lease.
        if let Some(remote) = self.remote.as_mut().filter(|files| !files.browser.local) {
            return remote.reconcile(shell, endpoints, size, activation_pending);
        }
        let next =
            if endpoint.is_local() && !activation_pending && endpoints.active_surface_available() {
                endpoints.connection(&endpoint).and_then(|connection| {
                    if !connection
                        .negotiation
                        .supports_capability(terminal_host::CAPABILITY)
                    {
                        return None;
                    }
                    let (boot_id, _) =
                        shell.endpoint_snapshot_identity(&endpoint, connection.generation)?;
                    Some(Lease {
                        endpoint: endpoint.clone(),
                        generation: connection.generation,
                        boot_id: boot_id.to_owned(),
                    })
                })
            } else {
                None
            };
        if self.lease != next {
            let retired = self.retire(shell, endpoints);
            outcome.repaint |= retired.repaint;
            outcome.resize |= retired.resize;
            self.lease = next;
            if self.lease.is_some() {
                shell.set_dock_available(true, &mut outcome);
                shell.set_dock_layout_size(size.0, size.1, &mut outcome);
                self.list_request = self.send(endpoints, RequestAction::List);
            }
        } else if self.lease.is_some() && self.remote.is_none() {
            shell.set_dock_layout_size(size.0, size.1, &mut outcome);
        }
        if self.lease.is_none() {
            return outcome;
        }
        if let Some(local) = self.remote.as_mut() {
            return local.reconcile(shell, endpoints, size, activation_pending);
        }
        self.send_input(endpoints, std::mem::take(&mut outcome.dock_events));
        let desired = shell.dock_surface_size(size.0, size.1);
        if self.open_request.is_none() && self.opening_search != shell.dock_search_selected() {
            // Close and Open share the ordered connection. Never issue a second
            // Open while waiting for the first instance ID needed to close it.
            if let Some(instance_id) = self.instance.take() {
                let _ = self.send(endpoints, RequestAction::Close { instance_id });
            }
            self.pending_context = None;
            self.pending_frame = None;
            self.attempted_open = false;
            self.opening_search = shell.dock_search_selected();
        }
        let became_visible = desired.is_some() && self.desired.is_none();
        if became_visible {
            self.attempted_open = false;
            if self.instance.is_none() && self.list_request.is_none() {
                self.list_request = self.send(endpoints, RequestAction::List);
            }
        }
        self.desired = desired;
        if let Some(instance_id) = self.instance.clone() {
            if self.sent_geometry != Some(desired) {
                let size = desired
                    .or(self.sent_geometry.flatten())
                    .unwrap_or(ClientSurfaceSize { cols: 1, rows: 1 });
                if self
                    .send(
                        endpoints,
                        RequestAction::Update {
                            instance_id: instance_id.clone(),
                            visible: desired.is_some(),
                            cols: size.cols,
                            rows: size.rows,
                        },
                    )
                    .is_some()
                {
                    self.sent_geometry = Some(desired);
                }
            }
            let focused = desired.is_some() && shell.dock_is_focused();
            if self.sent_focus != Some(focused)
                && self
                    .send(
                        endpoints,
                        RequestAction::Focus {
                            instance_id,
                            focused,
                        },
                    )
                    .is_some()
            {
                self.sent_focus = Some(focused);
            }
        } else if let Some(size) = desired {
            if self.open_request.is_none() && self.list_request.is_none() && !self.attempted_open {
                self.attempted_open = true;
                if let Some(entry) = self
                    .entries
                    .iter()
                    .find(|entry| is_search_entry(entry) == self.opening_search)
                    .cloned()
                {
                    self.open_request = self.send(
                        endpoints,
                        RequestAction::Open {
                            plugin_id: entry.plugin_id,
                            entrypoint: entry.entrypoint,
                            cols: size.cols,
                            rows: size.rows,
                        },
                    );
                } else {
                    outcome.repaint |=
                        shell.set_dock_notice(Some("No plugin panel installed".into()));
                }
            }
        }
        outcome.repaint |= self.retry_pending(shell);
        outcome
    }

    fn retry_pending(&mut self, shell: &mut ClientShellState) -> bool {
        let mut repaint = false;
        if let Some((instance, context)) = self.pending_context.as_ref() {
            if shell.set_dock_context(instance, context) {
                self.pending_context = None;
                repaint = true;
            }
        }
        if let Some(frame) = self.pending_frame.as_ref() {
            if shell.set_dock_frame(frame.clone()) {
                // A host frame may be coalesced or repeated. Consume an
                // activation once, only after the shell accepts its context.
                if let Some(preview) = &frame.preview {
                    if self.preview_focus == Some(preview.focus_request_id)
                        && preview.serial > self.preview_serial
                        && preview
                            .path
                            .as_deref()
                            .is_none_or(terminal_host::FilePreview::valid_path)
                    {
                        self.preview_serial = preview.serial;
                        if shell.dock_is_focused() {
                            shell.set_file_preview(preview.path.as_deref().map(Into::into));
                        }
                    }
                }
                self.pending_frame = None;
                repaint = true;
            }
        }
        repaint
    }

    pub(super) fn status(
        &mut self,
        endpoint: &ClientEndpointId,
        generation: u64,
        status: Status,
        shell: &mut ClientShellState,
        endpoints: &mut EndpointRegistry,
    ) -> ClientShellInput {
        let mut outcome = ClientShellInput::default();
        if endpoints.active_id() != endpoint
            || !endpoints.accepts(endpoint, generation)
            || !self.matches(endpoint, generation, &status.boot_id)
        {
            return outcome;
        }
        // A broken third-party registry must not strand the native provider.
        let can_use_native = self.list_request == Some(status.request_id)
            && self.instance.is_none()
            && self.open_request.is_none()
            && endpoints.connection(endpoint).is_some_and(|connection| {
                let caps = &connection.negotiation;
                caps.supports_capability(crate::protocol::files::LOCAL_CAPABILITY)
                    && caps.supports_capability(crate::protocol::files::CAPABILITIES[0])
            });
        let event = match status.event {
            StatusEvent::Error { ref message, .. }
                if can_use_native && !matches!(self.provider, WorkspaceProvider::Plugin) =>
            {
                tracing::warn!(%message, "plugin listing failed, using native workspace");
                StatusEvent::Entries {
                    entries: Vec::new(),
                }
            }
            event => event,
        };
        match event {
            StatusEvent::Entries { entries } if self.list_request == Some(status.request_id) => {
                self.list_request = None;
                let native = match self.provider {
                    WorkspaceProvider::Auto => entries.is_empty(),
                    WorkspaceProvider::Plugin => false,
                    WorkspaceProvider::Native => true,
                };
                if native && can_use_native {
                    let mut files = Box::<super::file_connection::FileConnection>::default();
                    files.browser.set_local(true);
                    self.remote = Some(files);
                    self.entries = entries;
                    return outcome;
                }
                shell.set_search_available(entries.iter().any(is_search_entry), &mut outcome);
                self.entries = entries;
                self.attempted_open = false;
            }
            StatusEvent::Opened { instance_id, .. }
                if self.open_request == Some(status.request_id)
                    || (status.request_id == 0 && self.instance.is_none()) =>
            {
                self.open_request = None;
                if status.request_id != 0
                    && (self.desired.is_none()
                        || self.opening_search != shell.dock_search_selected())
                {
                    // Hidden or superseded while Open was in flight. Never
                    // present a stale instance or send it the new query.
                    let _ = self.send(endpoints, RequestAction::Close { instance_id });
                    self.attempted_open = self.desired.is_none();
                    return outcome;
                }
                if status.request_id == 0 {
                    // Explicit terminal.instance.open takes precedence over
                    // the automatic provider without launching a second host.
                    if self.remote.take().is_some() {
                        shell.invalidate_dock_context();
                        shell.set_search_available(
                            self.entries.iter().any(is_search_entry),
                            &mut outcome,
                        );
                        self.opening_search = shell.dock_search_selected();
                    }
                    shell.set_dock_visible(true, &mut outcome);
                }
                self.instance = Some(instance_id.clone());
                self.preview_focus = None;
                self.preview_serial = 0;
                self.sent_geometry = None;
                self.sent_focus = None;
                self.pending_context = None;
                self.pending_frame = None;
                shell.set_dock_instance(Some(instance_id), &mut outcome);
            }
            StatusEvent::Context {
                instance_id,
                context,
            } if self.instance.as_deref() == Some(instance_id.as_str()) => {
                if self
                    .pending_context
                    .as_ref()
                    .is_none_or(|(_, old)| context.revision >= old.revision)
                {
                    self.pending_context = Some((instance_id, context));
                    outcome.repaint |= self.retry_pending(shell);
                }
            }
            StatusEvent::Notice {
                instance_id,
                message,
            } if self.instance.as_deref() == Some(instance_id.as_str()) => {
                outcome.repaint |= shell.set_dock_notice(Some(message));
            }
            StatusEvent::Pending {
                instance_id,
                message,
                geometry_only,
            } if self.instance.as_deref() == Some(instance_id.as_str()) => {
                self.pending_context = None;
                self.pending_frame = None;
                if geometry_only {
                    shell.invalidate_dock_geometry();
                } else {
                    shell.invalidate_dock_context();
                }
                shell.set_dock_notice(Some(message));
                outcome.repaint = true;
            }
            StatusEvent::Closed { instance_id }
                if self.instance.as_deref() == Some(instance_id.as_str()) =>
            {
                self.instance = None;
                self.sent_geometry = None;
                self.sent_focus = None;
                self.pending_context = None;
                self.pending_frame = None;
                self.attempted_open = true;
                shell.set_dock_instance(None, &mut outcome);
                outcome.repaint |= shell.set_dock_notice(Some("Plugin panel closed".into()));
            }
            StatusEvent::Failed {
                instance_id,
                message,
            } if self.instance.as_deref() == Some(instance_id.as_str()) => {
                self.instance = None;
                self.sent_geometry = None;
                self.sent_focus = None;
                self.pending_context = None;
                self.pending_frame = None;
                self.attempted_open = true;
                shell.set_dock_instance(None, &mut outcome);
                outcome.repaint |= shell.set_dock_notice(Some(message));
            }
            StatusEvent::Error {
                instance_id,
                message,
            } if self.open_request == Some(status.request_id)
                || self.list_request == Some(status.request_id)
                || instance_id
                    .as_deref()
                    .is_some_and(|id| self.instance.as_deref() == Some(id)) =>
            {
                if self.open_request == Some(status.request_id) {
                    self.open_request = None;
                    if self.opening_search != shell.dock_search_selected() {
                        self.attempted_open = false;
                        return outcome;
                    }
                }
                if self.list_request == Some(status.request_id) {
                    self.list_request = None;
                }
                if instance_id
                    .as_deref()
                    .is_some_and(|id| self.instance.as_deref() == Some(id))
                {
                    self.pending_frame = None;
                    outcome.repaint |= shell.clear_dock_frame();
                }
                self.attempted_open = true;
                outcome.repaint |= shell.set_dock_notice(Some(message));
            }
            _ => {}
        }
        self.send_input(endpoints, std::mem::take(&mut outcome.dock_events));
        outcome
    }

    pub(super) fn frame(
        &mut self,
        endpoint: &ClientEndpointId,
        generation: u64,
        frame: Frame,
        shell: &mut ClientShellState,
        endpoints: &EndpointRegistry,
    ) -> bool {
        if endpoints.active_id() != endpoint
            || !endpoints.accepts(endpoint, generation)
            || !self.matches(endpoint, generation, &frame.boot_id)
            || self.instance.as_deref() != Some(frame.instance_id.as_str())
            || !terminal_host::valid_frame(&frame)
        {
            return false;
        }
        if self
            .pending_frame
            .as_ref()
            .is_none_or(|old| frame.revision > old.revision)
        {
            self.pending_frame = Some(frame);
        }
        self.retry_pending(shell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::endpoint::{EndpointNegotiation, EndpointTransport};
    use crate::protocol::{ClientMessage, ClientShellSnapshot};
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct Capture(Arc<Mutex<Vec<ClientMessage>>>);
    impl EndpointTransport for Capture {
        fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
            self.0.lock().expect("capture lock").push(message.clone());
            Ok(())
        }
    }

    fn snapshot(workspace: &str, tab: &str) -> ClientShellSnapshot {
        ClientShellSnapshot {
            boot_id: "boot-a".into(),
            revision: 1,
            config_diagnostic: None,
            product_announcement: None,
            update_available: None,
            update_install_command: String::new(),
            server_keybindings_toml: None,
            latest_release_notes_available: false,
            integration_updates_available: false,
            worktree_directory: String::new(),
            release_notes: None,
            focused_workspace_id: Some(workspace.into()),
            focused_tab_id: Some(tab.into()),
            focused_pane_id: None,
            tab_bar_right: Vec::new(),
            tab_bar_right_separator: String::new(),
            agent_view_label: None,
            agent_order: Vec::new(),
            workspaces: Vec::new(),
            tabs: Vec::new(),
            panes: Vec::new(),
            agents: Vec::new(),
            commands: Vec::new(),
        }
    }

    fn fixture() -> (
        TerminalHostClient,
        ClientShellState,
        EndpointRegistry,
        Arc<Mutex<Vec<ClientMessage>>>,
    ) {
        let capture = Arc::new(Mutex::new(Vec::new()));
        let mut shell = ClientShellState::new(crate::client::ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        shell.set_snapshot(Box::new(snapshot("w1", "t1")));
        shell.set_endpoint_status(
            &ClientEndpointId::Local,
            crate::client::endpoint::ClientEndpointStatus::Online,
        );
        let endpoints = EndpointRegistry::new(
            Capture(capture.clone()),
            7,
            EndpointNegotiation::new(Vec::new(), vec![terminal_host::CAPABILITY.into()]),
        );
        (TerminalHostClient::new(true), shell, endpoints, capture)
    }

    fn request(message: &ClientMessage) -> Request {
        let ClientMessage::EndpointControl { kind, data } = message else {
            panic!("expected host control")
        };
        assert_eq!(kind, terminal_host::REQUEST_KIND);
        serde_json::from_str(data).expect("host request")
    }

    #[test]
    fn local_workspace_uses_native_only_after_entry_and_capability_checks() {
        use crate::protocol::files;
        for (provider, installed, expected_native) in [
            (WorkspaceProvider::Auto, false, true),
            (WorkspaceProvider::Auto, true, false),
            (WorkspaceProvider::Plugin, false, false),
            (WorkspaceProvider::Native, true, true),
        ] {
            let (mut host, mut shell, _initial_endpoints, sent) = fixture();
            host.provider = provider;
            let mut caps = files::CAPABILITIES.map(String::from).to_vec();
            caps.extend([
                files::LOCAL_CAPABILITY.into(),
                terminal_host::CAPABILITY.into(),
            ]);
            let mut endpoints = EndpointRegistry::new(
                Capture(sent.clone()),
                7,
                EndpointNegotiation::new(Vec::new(), caps),
            );
            host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
            let list = request(&sent.lock().unwrap()[0]);
            assert!(matches!(list.action, RequestAction::List));
            let entries = installed
                .then(|| Entry {
                    plugin_id: "fork.files".into(),
                    entrypoint: "files".into(),
                    title: "Files".into(),
                })
                .into_iter()
                .collect();
            host.status(
                &ClientEndpointId::Local,
                7,
                Status {
                    boot_id: "boot-a".into(),
                    request_id: list.request_id,
                    event: StatusEvent::Entries { entries },
                },
                &mut shell,
                &mut endpoints,
            );
            host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
            assert_eq!(host.remote.is_some(), expected_native);
            if expected_native {
                let messages = sent.lock().unwrap();
                assert_eq!(messages.len(), 2);
                let ClientMessage::EndpointControl { kind, data } = &messages[1] else {
                    panic!("expected a file request")
                };
                assert_eq!(kind, files::REQUEST);
                assert!(matches!(
                    serde_json::from_str::<files::Request>(data).unwrap().action,
                    files::Action::LocalContext
                ));
                drop(messages);
                host.retire(&mut shell, &mut endpoints);
                assert!(host.remote.is_none());
            }
        }
    }

    #[test]
    fn local_capability_opens_installed_entry_and_rejects_old_connections() {
        let (mut host, mut shell, mut endpoints, sent) = fixture();
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let list = request(&sent.lock().unwrap()[0]);
        assert!(matches!(list.action, RequestAction::List));
        let _ = shell.handle_input_bytes(b"\x02u");
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let entries = Status {
            boot_id: "boot-a".into(),
            request_id: list.request_id,
            event: StatusEvent::Entries {
                entries: vec![Entry {
                    plugin_id: "demo".into(),
                    entrypoint: "main".into(),
                    title: "Demo".into(),
                }],
            },
        };
        host.status(
            &ClientEndpointId::Local,
            6,
            entries.clone(),
            &mut shell,
            &mut endpoints,
        );
        assert!(host.entries.is_empty());
        host.status(
            &ClientEndpointId::Local,
            7,
            entries,
            &mut shell,
            &mut endpoints,
        );
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let open = request(sent.lock().unwrap().last().unwrap());
        assert!(matches!(open.action, RequestAction::Open { .. }));
        host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "old-boot".into(),
                request_id: open.request_id,
                event: StatusEvent::Opened {
                    instance_id: "old".into(),
                    title: "Old".into(),
                },
            },
            &mut shell,
            &mut endpoints,
        );
        assert!(host.instance.is_none());
        host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: open.request_id,
                event: StatusEvent::Opened {
                    instance_id: "instance-a".into(),
                    title: "Demo".into(),
                },
            },
            &mut shell,
            &mut endpoints,
        );
        assert_eq!(host.instance.as_deref(), Some("instance-a"));
    }

    #[test]
    fn context_and_frame_wait_for_matching_snapshot() {
        let (mut host, mut shell, mut endpoints, sent) = fixture();
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let list = request(&sent.lock().unwrap()[0]);
        let _ = shell.handle_input_bytes(b"\x02u");
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: list.request_id,
                event: StatusEvent::Entries {
                    entries: vec![Entry {
                        plugin_id: "demo".into(),
                        entrypoint: "main".into(),
                        title: "Demo".into(),
                    }],
                },
            },
            &mut shell,
            &mut endpoints,
        );
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let open = request(sent.lock().unwrap().last().unwrap());
        host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: open.request_id,
                event: StatusEvent::Opened {
                    instance_id: "instance-a".into(),
                    title: "Demo".into(),
                },
            },
            &mut shell,
            &mut endpoints,
        );
        let size = shell.dock_surface_size(106, 30).expect("visible host");
        let context = Context {
            version: 1,
            revision: 3,
            endpoint: "local".into(),
            workspace_id: Some("w2".into()),
            workspace_key: None,
            tab_id: Some("t2".into()),
            first_pane_id: None,
            cwd: None,
            visible: true,
            cols: size.cols,
            rows: size.rows,
        };
        host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: 0,
                event: StatusEvent::Context {
                    instance_id: "instance-a".into(),
                    context: context.clone(),
                },
            },
            &mut shell,
            &mut endpoints,
        );
        let frame = Frame {
            boot_id: "boot-a".into(),
            instance_id: "instance-a".into(),
            revision: 1,
            context_revision: 3,
            preview: None,
            frame: crate::protocol::FrameData::from_ratatui_buffer(
                &ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(
                    0, 0, size.cols, size.rows,
                )),
                None,
            ),
            mouse_reporting: false,
            sgr_pixel_mouse: false,
            pixel_width: 0,
            pixel_height: 0,
        };
        assert!(!host.frame(&ClientEndpointId::Local, 7, frame, &mut shell, &endpoints));
        assert!(host.pending_context.is_some());
        assert!(host.pending_frame.is_some());
        shell.set_snapshot(Box::new(snapshot("w2", "t2")));
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert!(host.pending_context.is_none());
        assert!(host.pending_frame.is_none());
    }

    #[test]
    fn rapid_tab_round_trip_requests_fresh_context_and_rejects_late_frames() {
        let (mut host, mut shell, mut endpoints, sent) = fixture();
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        host.snapshot_changed(&mut shell, Some("w1".into()), Some("t1".into()));
        let mut outcome = ClientShellInput::default();
        shell.set_dock_visible(true, &mut outcome);
        shell.set_dock_instance(Some("instance-a".into()), &mut outcome);
        host.instance = Some("instance-a".into());
        let size = shell.dock_surface_size(106, 30).expect("visible host");
        host.desired = Some(size);
        host.sent_geometry = Some(Some(size));
        host.sent_focus = Some(true);
        host.preview_focus = Some(42);
        let context = Context {
            version: 1,
            revision: 1,
            endpoint: "local".into(),
            workspace_id: Some("w1".into()),
            workspace_key: None,
            tab_id: Some("t1".into()),
            first_pane_id: None,
            cwd: None,
            visible: true,
            cols: size.cols,
            rows: size.rows,
        };
        assert!(shell.set_dock_context("instance-a", &context));
        let frame = Frame {
            boot_id: "boot-a".into(),
            instance_id: "instance-a".into(),
            revision: 1,
            context_revision: 1,
            preview: Some(terminal_host::FilePreview {
                serial: 1,
                focus_request_id: 42,
                path: None,
            }),
            frame: crate::protocol::FrameData::from_ratatui_buffer(
                &ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(
                    0, 0, size.cols, size.rows,
                )),
                None,
            ),
            mouse_reporting: false,
            sgr_pixel_mouse: false,
            pixel_width: 0,
            pixel_height: 0,
        };
        assert!(host.frame(
            &ClientEndpointId::Local,
            7,
            frame.clone(),
            &mut shell,
            &endpoints
        ));
        assert_eq!(host.preview_serial, 1);
        sent.lock().unwrap().clear();

        for (workspace, tab) in [("w2", "t2"), ("w1", "t1")] {
            shell.set_snapshot(Box::new(snapshot(workspace, tab)));
            host.snapshot_changed(&mut shell, Some(workspace.into()), Some(tab.into()));
            host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        }
        let updates = sent.lock().unwrap();
        assert_eq!(updates.len(), 2);
        assert!(updates.iter().all(|message| matches!(
            request(message).action,
            RequestAction::Update { ref instance_id, .. } if instance_id == "instance-a"
        )));
        drop(updates);

        let mut late = frame.clone();
        late.revision = 2;
        late.preview.as_mut().unwrap().serial = 2;
        assert!(!host.frame(&ClientEndpointId::Local, 7, late, &mut shell, &endpoints));
        assert_eq!(host.preview_serial, 1);
        let mut fresh_context = context;
        fresh_context.revision = 2;
        host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: 0,
                event: StatusEvent::Context {
                    instance_id: "instance-a".into(),
                    context: fresh_context,
                },
            },
            &mut shell,
            &mut endpoints,
        );
        let mut fresh_frame = frame;
        fresh_frame.revision = 3;
        fresh_frame.preview.as_mut().unwrap().serial = 3;
        fresh_frame.preview.as_mut().unwrap().focus_request_id = 41;
        fresh_frame.context_revision = 2;
        assert!(host.frame(
            &ClientEndpointId::Local,
            7,
            fresh_frame,
            &mut shell,
            &endpoints
        ));
        assert!(host.pending_frame.is_none());
        assert_eq!(host.preview_serial, 1);
    }

    #[test]
    fn host_focus_is_synchronized_when_the_keyboard_returns_to_the_pane() {
        let (mut host, mut shell, mut endpoints, sent) = fixture();
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let mut outcome = ClientShellInput::default();
        shell.set_dock_visible(true, &mut outcome);
        shell.set_dock_instance(Some("instance-a".into()), &mut outcome);
        host.instance = Some("instance-a".into());
        let size = shell.dock_surface_size(106, 30).unwrap();
        host.desired = Some(size);
        host.sent_geometry = Some(Some(size));
        sent.lock().unwrap().clear();
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert!(
            matches!(request(sent.lock().unwrap().last().unwrap()).action,
            RequestAction::Focus { ref instance_id, focused: true } if instance_id == "instance-a")
        );
        shell.handle_input_bytes(b"\x02\t");
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert!(
            matches!(request(sent.lock().unwrap().last().unwrap()).action,
            RequestAction::Focus { ref instance_id, focused: false } if instance_id == "instance-a")
        );
    }

    #[test]
    fn remote_workspace_hidden_probe_enables_first_search_without_enumerating_files() {
        use crate::protocol::files::{self, Action, Data, Payload, Query, Reply};
        for literal in [false, true] {
            let (_, mut shell, _, sent) = fixture();
            let mut host = TerminalHostClient::new(false);
            let mut caps = files::CAPABILITIES.map(String::from).to_vec();
            if literal {
                caps.push(files::SEARCH_LITERAL.into());
            }
            let mut endpoints = EndpointRegistry::new(
                Capture(sent.clone()),
                7,
                EndpointNegotiation::new(Vec::new(), caps),
            );
            let controls = || {
                let messages = sent.lock().unwrap();
                messages
                    .iter()
                    .filter_map(|message| match message {
                        ClientMessage::EndpointControl { kind, data } => {
                            Some((kind.clone(), data.clone()))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            let request = |index: usize| {
                let messages = controls();
                let (kind, data) = &messages[index];
                assert_eq!(kind, files::REQUEST);
                serde_json::from_str::<files::Request>(data).unwrap()
            };
            host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
            let context = request(0);
            assert!(matches!(context.action, Action::Context));
            host.remote.as_mut().unwrap().receive(
                7,
                Reply {
                    id: context.id,
                    result: Ok(Payload::Context {
                        token: 45,
                        root: "/project".into(),
                        pinned: false,
                    }),
                },
            );
            host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
            let probe = request(1);
            let Action::Fetch { token: 45, query } = probe.action else {
                panic!("expected Tools probe")
            };
            assert_eq!(
                query,
                if literal {
                    Query::SearchTools
                } else {
                    Query::Tools
                }
            );
            let data = if literal {
                Data::SearchTools {
                    git: false,
                    search: false,
                    literal: true,
                }
            } else {
                Data::Tools {
                    git: false,
                    search: true,
                }
            };
            host.remote.as_mut().unwrap().receive(
                7,
                Reply {
                    id: probe.id,
                    result: Ok(Payload::Data(data)),
                },
            );
            for _ in 0..3 {
                host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
            }
            assert_eq!(controls().len(), 2);
            shell.toggle_dock_activity(true, &mut ClientShellInput::default());
            host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
            assert!(shell.dock_search_selected());
            assert!(matches!(request(2).action, Action::Context));
            host.remote.as_mut().unwrap().receive(
                7,
                Reply {
                    id: request(2).id,
                    result: Ok(Payload::Context {
                        token: 46,
                        root: "/project/after-cd".into(),
                        pinned: false,
                    }),
                },
            );
            host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
            assert!(shell.dock_search_selected());
            assert!(matches!(
                request(3).action,
                Action::Fetch {
                    token: 46,
                    query: Query::Tools | Query::SearchTools
                }
            ));
        }
    }

    #[test]
    fn remote_workspace_files_negotiate_without_launching_a_plugin() {
        use crate::protocol::files::{self, Action, Payload, Reply};
        let (_, mut shell, _, sent) = fixture();
        let mut host = TerminalHostClient::new(false);
        let mut endpoints = EndpointRegistry::new(
            Capture(sent.clone()),
            7,
            EndpointNegotiation::new(Vec::new(), files::CAPABILITIES.map(String::from).to_vec()),
        );
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let _ = shell.handle_input_bytes(b"\x02u");
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let last = || {
            let messages = sent.lock().unwrap();
            let ClientMessage::EndpointControl { kind, data } = messages.last().unwrap() else {
                panic!("expected file control")
            };
            assert_eq!(kind, files::REQUEST);
            serde_json::from_str::<files::Request>(data).unwrap()
        };
        let request = last();
        assert!(matches!(request.action, Action::Context));
        let reply = || Reply {
            id: request.id,
            result: Ok(Payload::Context {
                token: 12,
                root: "/srv/project".into(),
                pinned: false,
            }),
        };
        host.remote.as_mut().unwrap().receive(6, reply());
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert_eq!(last().id, request.id);
        host.remote.as_mut().unwrap().receive(7, reply());
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert!(matches!(
            last().action,
            Action::Fetch {
                token: 12,
                query: files::Query::List { .. }
            }
        ));
        let deliver = |host: &mut TerminalHostClient, result| {
            host.remote.as_mut().unwrap().receive(
                7,
                Reply {
                    id: last().id,
                    result: Ok(result),
                },
            );
        };
        deliver(
            &mut host,
            Payload::Data(files::Data::List {
                items: Vec::new(),
                more: false,
            }),
        );
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        deliver(
            &mut host,
            Payload::Data(files::Data::Tools {
                git: false,
                search: true,
            }),
        );
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let mut outcome = ClientShellInput::default();
        shell.set_dock_visible(false, &mut outcome);
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        shell.toggle_dock_activity(true, &mut outcome);
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert!(matches!(last().action, Action::Context));
        deliver(&mut host, reply().result.unwrap());
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert!(shell.dock_search_selected());
        shell.set_dock_visible(false, &mut outcome);
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert!(matches!(last().action, Action::Cancel));
    }

    #[test]
    fn old_server_and_remote_client_do_not_negotiate_host() {
        let (mut host, mut shell, mut endpoints, sent) = fixture();
        host.remote = Some(Box::default());
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert!(sent.lock().unwrap().is_empty());
        host.remote = None;
        let capture = Arc::new(Mutex::new(Vec::new()));
        let mut old = EndpointRegistry::new(
            Capture(capture.clone()),
            7,
            EndpointNegotiation::new(Vec::new(), Vec::new()),
        );
        host.reconcile(&mut shell, &mut old, (106, 30), false);
        assert!(capture.lock().unwrap().is_empty());
    }

    #[test]
    fn switching_surfaces_retires_the_old_instance_and_superseded_open() {
        let (mut host, mut shell, mut endpoints, sent) = fixture();
        let last = || request(sent.lock().unwrap().last().unwrap());
        let status = |request_id, event| Status {
            boot_id: "boot-a".into(),
            request_id,
            event,
        };
        let opened = |id: &str| StatusEvent::Opened {
            instance_id: id.into(),
            title: id.into(),
        };
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        shell.set_dock_visible(true, &mut ClientShellInput::default());
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let entries = ["files", "search"]
            .map(|entrypoint| Entry {
                plugin_id: "fork.files".into(),
                entrypoint: entrypoint.into(),
                title: entrypoint.into(),
            })
            .into();
        host.status(
            &ClientEndpointId::Local,
            7,
            status(last().request_id, StatusEvent::Entries { entries }),
            &mut shell,
            &mut endpoints,
        );
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let files = last();
        assert!(
            matches!(files.action, RequestAction::Open { entrypoint, .. } if entrypoint == "files")
        );
        host.status(
            &ClientEndpointId::Local,
            7,
            status(files.request_id, opened("a")),
            &mut shell,
            &mut endpoints,
        );
        shell.toggle_dock_activity(true, &mut ClientShellInput::default());
        sent.lock().unwrap().clear();
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let first = request(&sent.lock().unwrap()[0]);
        assert!(matches!(first.action, RequestAction::Close { instance_id } if instance_id == "a"));
        let search = last();
        assert!(
            matches!(search.action, RequestAction::Open { entrypoint, .. } if entrypoint == "search")
        );
        shell.toggle_dock_activity(false, &mut ClientShellInput::default());
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert_eq!(last().request_id, search.request_id);
        host.status(
            &ClientEndpointId::Local,
            7,
            status(search.request_id, opened("b")),
            &mut shell,
            &mut endpoints,
        );
        assert!(host.instance.is_none());
        assert!(
            matches!(last().action, RequestAction::Close { instance_id } if instance_id == "b")
        );
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        assert!(
            matches!(last().action, RequestAction::Open { entrypoint, .. } if entrypoint == "files")
        );
        host.status(
            &ClientEndpointId::Local,
            7,
            status(last().request_id, opened("c")),
            &mut shell,
            &mut endpoints,
        );
        host.status(
            &ClientEndpointId::Local,
            7,
            status(
                first.request_id,
                StatusEvent::Closed {
                    instance_id: "a".into(),
                },
            ),
            &mut shell,
            &mut endpoints,
        );
        assert_eq!(host.instance.as_deref(), Some("c"));
        assert!(shell.dock_is_focused());
    }

    #[test]
    fn hidden_during_open_closes_the_late_instance_and_public_open_shows_it() {
        let (mut host, mut shell, mut endpoints, sent) = fixture();
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let list = request(&sent.lock().unwrap()[0]);
        let _ = shell.handle_input_bytes(b"\x02u");
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: list.request_id,
                event: StatusEvent::Entries {
                    entries: vec![Entry {
                        plugin_id: "demo".into(),
                        entrypoint: "main".into(),
                        title: "Demo".into(),
                    }],
                },
            },
            &mut shell,
            &mut endpoints,
        );
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        let open = request(sent.lock().unwrap().last().unwrap());
        let _ = shell.handle_input_bytes(b"\x02u");
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: open.request_id,
                event: StatusEvent::Opened {
                    instance_id: "late".into(),
                    title: "Demo".into(),
                },
            },
            &mut shell,
            &mut endpoints,
        );
        assert!(
            matches!(request(sent.lock().unwrap().last().unwrap()).action, RequestAction::Close { instance_id } if instance_id == "late")
        );
        assert!(host.instance.is_none());
        let outcome = host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: 0,
                event: StatusEvent::Opened {
                    instance_id: "api".into(),
                    title: "Demo".into(),
                },
            },
            &mut shell,
            &mut endpoints,
        );
        assert!(outcome.resize);
        assert!(shell.dock_surface_size(106, 30).is_some());
        assert_eq!(host.instance.as_deref(), Some("api"));
    }

    #[test]
    fn dock_input_precedes_focus_loss_on_the_same_transport() {
        let (mut host, mut shell, mut endpoints, sent) = fixture();
        host.reconcile(&mut shell, &mut endpoints, (106, 30), false);
        host.instance = Some("instance-a".into());
        shell.set_dock_instance(Some("instance-a".into()), &mut ClientShellInput::default());
        let mut state = crate::client::state::ClientState::test_new();
        state.shell = Some(shell);
        state.terminal_host = host;
        sent.lock().unwrap().clear();
        let outcome = ClientShellInput {
            dock_events: vec![(
                "instance-a".into(),
                ClientPaneInputEvent::Mouse {
                    kind: crate::protocol::ClientMouseKind::Up(
                        crate::protocol::ClientMouseButton::Left,
                    ),
                    position: crate::protocol::ClientMousePosition::Cell { column: 0, row: 0 },
                    geometry: None,
                    modifiers: 0,
                    lines: 1,
                },
            )],
            requests: vec![ClientMessage::ClientShellFocus { focused: false }],
            ..ClientShellInput::default()
        };
        crate::client::shell_runtime::finish_client_shell_input(
            &mut state,
            outcome,
            None,
            &mut endpoints,
            &mut None,
            &mut crate::client::endpoint_commands::EndpointCommands::default(),
            &mut crate::platform::RealPrefixInputSource::default(),
            &mut None,
        )
        .expect("route input");
        let messages = sent.lock().unwrap();
        assert!(
            matches!(request(&messages[0]).action, RequestAction::Input { instance_id, .. } if instance_id == "instance-a")
        );
        assert!(matches!(
            messages[1],
            ClientMessage::ClientShellFocus { focused: false }
        ));
    }

    #[test]
    fn pending_host_invalidates_old_frames_but_keeps_input_focus() {
        let (mut host, mut shell, mut endpoints, _) = fixture();
        host.reconcile(&mut shell, &mut endpoints, (100, 30), false);
        let mut outcome = ClientShellInput::default();
        shell.set_dock_visible(true, &mut outcome);
        shell.set_dock_instance(Some("instance-a".into()), &mut outcome);
        host.instance = Some("instance-a".into());
        let size = shell.dock_surface_size(100, 30).unwrap();
        let context = Context {
            version: 1,
            revision: 2,
            endpoint: "local".into(),
            workspace_id: Some("w1".into()),
            workspace_key: None,
            tab_id: Some("t1".into()),
            first_pane_id: None,
            cwd: None,
            visible: true,
            cols: size.cols,
            rows: size.rows,
        };
        assert!(shell.set_dock_context("instance-a", &context));
        let frame = Frame {
            boot_id: "boot-a".into(),
            instance_id: "instance-a".into(),
            revision: 1,
            context_revision: 2,
            preview: None,
            frame: crate::protocol::FrameData::from_ratatui_buffer(
                &ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(
                    0, 0, size.cols, size.rows,
                )),
                None,
            ),
            mouse_reporting: false,
            sgr_pixel_mouse: false,
            pixel_width: 0,
            pixel_height: 0,
        };
        assert!(host.frame(
            &ClientEndpointId::Local,
            7,
            frame.clone(),
            &mut shell,
            &endpoints,
        ));
        shell.set_file_preview(Some("/repo/example.txt".into()));
        let pending = host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: 0,
                event: StatusEvent::Pending {
                    instance_id: "instance-a".into(),
                    message: "Waiting for terminal size".into(),
                    geometry_only: true,
                },
            },
            &mut shell,
            &mut endpoints,
        );
        assert!(pending.repaint);
        assert!(shell.dock_is_focused());
        // The old plugin frame is invalid, but preview scrolling must
        // still be consumed locally while waiting for the new size.
        let page_down = shell.handle_input_bytes(b"\x1b[6~");
        assert!(page_down.dock_events.is_empty() && page_down.requests.is_empty());
        assert!(shell.dock_is_focused());
        assert!(!shell.set_dock_context("instance-a", &context));
        let mut old_frame = frame.clone();
        old_frame.revision = 2;
        assert!(!host.frame(
            &ClientEndpointId::Local,
            7,
            old_frame,
            &mut shell,
            &endpoints,
        ));
        let mut next = context;
        next.revision = 3;
        host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: 0,
                event: StatusEvent::Context {
                    instance_id: "instance-a".into(),
                    context: next,
                },
            },
            &mut shell,
            &mut endpoints,
        );
        let mut next_frame = frame;
        next_frame.revision = 3;
        next_frame.context_revision = 3;
        assert!(host.frame(
            &ClientEndpointId::Local,
            7,
            next_frame.clone(),
            &mut shell,
            &endpoints,
        ));
        let mut delayed = next_frame.clone();
        delayed.revision = 4;
        host.pending_frame = Some(delayed);
        let error = host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: 0,
                event: StatusEvent::Error {
                    instance_id: Some("instance-a".into()),
                    message: "Plugin panel is too large".into(),
                },
            },
            &mut shell,
            &mut endpoints,
        );
        assert!(error.repaint);
        assert!(host.pending_frame.is_none());
        let mut recovered = next_frame;
        recovered.revision = 5;
        assert!(host.frame(
            &ClientEndpointId::Local,
            7,
            recovered,
            &mut shell,
            &endpoints,
        ));
        let failed = host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: 0,
                event: StatusEvent::Failed {
                    instance_id: "instance-a".into(),
                    message: "Terminal size failed".into(),
                },
            },
            &mut shell,
            &mut endpoints,
        );
        assert!(failed.repaint);
        assert!(host.instance.is_none());
        assert!(!shell.dock_is_focused());
    }

    #[test]
    fn one_input_batch_preserves_pane_dock_focus_and_paste_order() {
        use crate::protocol::{
            ClientMouseKind, ClientShellPane, PaneSurfaceFrame, PaneSurfacePane,
        };
        use crate::raw_input::RawInputEvent;
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        use ratatui::buffer::Buffer;
        use ratatui::layout::Rect;

        let (mut host, mut shell, mut endpoints, sent) = fixture();
        let mut current = snapshot("w1", "t1");
        current.focused_pane_id = Some("pane-a".into());
        current.panes.push(ClientShellPane {
            pane_id: "pane-a".into(),
            workspace_id: "w1".into(),
            tab_id: "t1".into(),
            label: None,
            cwd: None,
            foreground_cwd: None,
            focused: true,
            right_click_passthrough: false,
        });
        shell.set_snapshot(Box::new(current));
        host.reconcile(&mut shell, &mut endpoints, (100, 30), false);
        let mut setup = ClientShellInput::default();
        shell.set_dock_visible(true, &mut setup);
        shell.set_dock_instance(Some("instance-a".into()), &mut setup);
        host.instance = Some("instance-a".into());
        let size = shell.dock_surface_size(100, 30).unwrap();
        host.desired = Some(size);
        host.sent_geometry = Some(Some(size));
        // Exercise a batch whose initial focused input has not yet been sent.
        host.sent_focus = Some(false);
        let context = Context {
            version: 1,
            revision: 1,
            endpoint: "local".into(),
            workspace_id: Some("w1".into()),
            workspace_key: None,
            tab_id: Some("t1".into()),
            first_pane_id: Some("pane-a".into()),
            cwd: None,
            visible: true,
            cols: size.cols,
            rows: size.rows,
        };
        assert!(shell.set_dock_context("instance-a", &context));
        assert!(shell.set_dock_frame(Frame {
            boot_id: "boot-a".into(),
            instance_id: "instance-a".into(),
            revision: 1,
            context_revision: 1,
            preview: None,
            frame: crate::protocol::FrameData::from_ratatui_buffer(
                &Buffer::empty(Rect::new(0, 0, size.cols, size.rows)),
                None,
            ),
            mouse_reporting: true,
            sgr_pixel_mouse: false,
            pixel_width: 0,
            pixel_height: 0,
        }));
        let pane_rect = crate::protocol::SurfaceRect {
            x: 0,
            y: 0,
            width: 4,
            height: 2,
        };
        shell.set_pane_surface(PaneSurfaceFrame {
            boot_id: "boot-a".into(),
            projection_revision: 1,
            surface_revision: 1,
            frame: crate::protocol::FrameData::from_ratatui_buffer(
                &Buffer::empty(Rect::new(0, 0, 4, 2)),
                None,
            ),
            panes: vec![PaneSurfacePane {
                pane_id: "pane-a".into(),
                content_revision: 0,
                rect: pane_rect,
                inner_rect: pane_rect,
                scrollbar_rect: None,
                scroll: None,
                focused: true,
                mouse_reporting: true,
                sgr_pixel_mouse: false,
                alternate_screen_active: false,
                pixel_width: 0,
                pixel_height: 0,
            }],
            splits: Vec::new(),
            popup: None,
            graphics: crate::protocol::SurfaceGraphicsScene::default(),
        });
        shell.compose(100, 30).expect("matching shell surface");
        // One column of outer frame on the right, then target the second pane cell.
        let pane_column = 100 - shell.surface_size(100, 30).cols;
        let dock_column = pane_column - size.cols - 1;
        let mut state = crate::client::state::ClientState::test_new();
        state.shell = Some(shell);
        state.terminal_host = host;
        sent.lock().unwrap().clear();

        let mouse = |kind, column, row| {
            RawInputEvent::Mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::empty(),
            })
        };
        let text = |value| RawInputEvent::Text(crate::input::TextCommit::new(value));
        let events = vec![
            text("initial"),
            mouse(MouseEventKind::Down(MouseButton::Left), pane_column, 2),
            mouse(MouseEventKind::Up(MouseButton::Left), pane_column, 2),
            text("P1"),
            mouse(MouseEventKind::ScrollUp, dock_column, 1),
            mouse(MouseEventKind::Down(MouseButton::Left), dock_column, 1),
            mouse(MouseEventKind::Up(MouseButton::Left), dock_column, 1),
            text("D1"),
            mouse(MouseEventKind::Down(MouseButton::Left), pane_column, 2),
            mouse(MouseEventKind::Up(MouseButton::Left), pane_column, 2),
            text("P2"),
            mouse(MouseEventKind::Down(MouseButton::Left), dock_column, 1),
            mouse(MouseEventKind::Up(MouseButton::Left), dock_column, 1),
            RawInputEvent::Paste("D2".into()),
        ];
        crate::client::shell_runtime::finish_ordered_raw_events(
            &mut state,
            events,
            &mut endpoints,
            &mut None,
            &mut crate::client::endpoint_commands::EndpointCommands::default(),
            &mut crate::platform::RealPrefixInputSource::default(),
            &mut None,
        )
        .expect("route ordered batch");

        fn add_events(seen: &mut Vec<String>, target: &str, events: &[ClientPaneInputEvent]) {
            for event in events {
                let label = match event {
                    ClientPaneInputEvent::Mouse {
                        kind: ClientMouseKind::Down(_),
                        ..
                    } => "down".into(),
                    ClientPaneInputEvent::Mouse {
                        kind: ClientMouseKind::Up(_),
                        ..
                    } => "up".into(),
                    ClientPaneInputEvent::Mouse {
                        kind: ClientMouseKind::ScrollUp,
                        ..
                    } => "scroll".into(),
                    ClientPaneInputEvent::TextCommit(value) => format!("text:{value}"),
                    ClientPaneInputEvent::Paste(value) => format!("paste:{value}"),
                    _ => continue,
                };
                seen.push(format!("{target}:{label}"));
            }
        }
        let mut seen = Vec::new();
        for message in sent.lock().unwrap().iter() {
            match message {
                ClientMessage::EndpointControl { kind, .. }
                    if kind == terminal_host::REQUEST_KIND =>
                {
                    match request(message).action {
                        RequestAction::Focus { focused, .. } => {
                            seen.push(if focused { "focus:in" } else { "focus:out" }.into());
                        }
                        RequestAction::Input { events, .. } => {
                            add_events(&mut seen, "dock", &events)
                        }
                        _ => {}
                    }
                }
                ClientMessage::ClientShellPaneInput { events, .. } => {
                    add_events(&mut seen, "pane", events)
                }
                _ => {}
            }
        }
        assert_eq!(
            seen,
            [
                "focus:in",
                "dock:text:initial",
                "focus:out",
                "pane:down",
                "pane:up",
                "pane:text:P1",
                "dock:scroll",
                "focus:in",
                "dock:down",
                "dock:up",
                "dock:text:D1",
                "focus:out",
                "pane:down",
                "pane:up",
                "pane:text:P2",
                "focus:in",
                "dock:down",
                "dock:up",
                "dock:paste:D2",
            ]
        );
    }

    #[test]
    fn dock_focus_and_geometry_changes_are_ordered_with_mouse_input() {
        use crate::protocol::{ClientMouseButton, ClientMouseKind, ClientMousePosition};

        let (mut host, mut shell, mut endpoints, sent) = fixture();
        host.reconcile(&mut shell, &mut endpoints, (100, 30), false);
        let mut setup = ClientShellInput::default();
        shell.set_dock_visible(true, &mut setup);
        shell.set_dock_instance(Some("instance-a".into()), &mut setup);
        host.instance = Some("instance-a".into());
        let size = shell.dock_surface_size(100, 30).unwrap();
        host.desired = Some(size);
        host.sent_geometry = Some(Some(size));
        host.sent_focus = Some(false);
        let mut state = crate::client::state::ClientState::test_new();
        state.shell = Some(shell);
        state.terminal_host = host;
        sent.lock().unwrap().clear();

        let mouse = |kind| ClientPaneInputEvent::Mouse {
            kind,
            position: ClientMousePosition::Cell { column: 1, row: 1 },
            geometry: None,
            modifiers: 0,
            lines: 3,
        };
        let down = mouse(ClientMouseKind::Down(ClientMouseButton::Left));
        let up = mouse(ClientMouseKind::Up(ClientMouseButton::Left));
        let finish = |state: &mut crate::client::state::ClientState,
                      endpoints: &mut EndpointRegistry,
                      outcome: ClientShellInput| {
            crate::client::shell_runtime::finish_client_shell_input(
                state,
                outcome,
                None,
                endpoints,
                &mut None,
                &mut crate::client::endpoint_commands::EndpointCommands::default(),
                &mut crate::platform::RealPrefixInputSource::default(),
                &mut None,
            )
            .expect("route dock input");
        };
        let actions = || {
            sent.lock()
                .unwrap()
                .iter()
                .filter_map(|message| match message {
                    ClientMessage::EndpointControl { kind, .. }
                        if kind == terminal_host::REQUEST_KIND =>
                    {
                        Some(request(message).action)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        finish(
            &mut state,
            &mut endpoints,
            ClientShellInput {
                dock_events: vec![("instance-a".into(), down.clone())],
                ..ClientShellInput::default()
            },
        );
        assert!(matches!(
            actions().as_slice(),
            [RequestAction::Focus { focused: true, .. }, RequestAction::Input { events, .. }]
                if events.as_slice() == std::slice::from_ref(&down)
        ));

        sent.lock().unwrap().clear();
        state.reported_size = (100, 25);
        let mut resized = ClientShellInput::default();
        state
            .shell
            .as_mut()
            .unwrap()
            .set_dock_layout_size(100, 25, &mut resized);
        resized.dock_events = vec![
            ("instance-a".into(), up.clone()),
            ("instance-a".into(), down.clone()),
        ];
        finish(&mut state, &mut endpoints, resized);
        assert!(matches!(
            actions().as_slice(),
            [RequestAction::Input { events: releases, .. },
             RequestAction::Update { visible: true, .. },
             RequestAction::Input { events: presses, .. }]
                if releases.as_slice() == std::slice::from_ref(&up)
                    && presses.as_slice() == std::slice::from_ref(&down)
        ));

        sent.lock().unwrap().clear();
        let mut hidden = ClientShellInput::default();
        state
            .shell
            .as_mut()
            .unwrap()
            .set_dock_visible(false, &mut hidden);
        hidden.dock_events.push(("instance-a".into(), up.clone()));
        finish(&mut state, &mut endpoints, hidden);
        assert!(matches!(
            actions().as_slice(),
            [RequestAction::Input { events, .. },
             RequestAction::Update { visible: false, .. },
             RequestAction::Focus { focused: false, .. }]
                if events.as_slice() == std::slice::from_ref(&up)
        ));
    }

    #[test]
    fn unfocused_dock_motion_and_scroll_do_not_claim_focus() {
        use crate::protocol::{ClientMouseKind, ClientMousePosition};

        let (mut host, mut shell, mut endpoints, sent) = fixture();
        host.reconcile(&mut shell, &mut endpoints, (100, 30), false);
        let mut setup = ClientShellInput::default();
        shell.set_dock_visible(true, &mut setup);
        shell.set_dock_instance(Some("instance-a".into()), &mut setup);
        host.instance = Some("instance-a".into());
        let size = shell.dock_surface_size(100, 30).unwrap();
        host.desired = Some(size);
        host.sent_geometry = Some(Some(size));
        shell.handle_input_bytes(b"\x02\t");
        assert!(!shell.dock_is_focused());
        host.sent_focus = Some(false);
        let mut state = crate::client::state::ClientState::test_new();
        state.shell = Some(shell);
        state.terminal_host = host;
        sent.lock().unwrap().clear();

        let event = |kind| ClientPaneInputEvent::Mouse {
            kind,
            position: ClientMousePosition::Cell { column: 1, row: 1 },
            geometry: None,
            modifiers: 0,
            lines: 3,
        };
        let events = [
            event(ClientMouseKind::Moved),
            event(ClientMouseKind::ScrollUp),
        ];
        let outcome = ClientShellInput {
            dock_events: events
                .iter()
                .cloned()
                .map(|event| ("instance-a".into(), event))
                .collect(),
            ..ClientShellInput::default()
        };
        crate::client::shell_runtime::finish_client_shell_input(
            &mut state,
            outcome,
            None,
            &mut endpoints,
            &mut None,
            &mut crate::client::endpoint_commands::EndpointCommands::default(),
            &mut crate::platform::RealPrefixInputSource::default(),
            &mut None,
        )
        .expect("route background pointer input");
        let actions = sent
            .lock()
            .unwrap()
            .iter()
            .map(|message| request(message).action)
            .collect::<Vec<_>>();
        assert!(matches!(
            actions.as_slice(),
            [RequestAction::Input { events: actual, .. }] if actual.as_slice() == events.as_slice()
        ));
        assert_eq!(state.terminal_host.sent_focus, Some(false));
    }

    #[test]
    fn long_plain_input_is_batched_for_absent_hidden_and_visible_hosts() {
        for scenario in ["absent", "hidden", "visible"] {
            let (mut host, mut shell, mut endpoints, sent) = fixture();
            let mut current = snapshot("w1", "t1");
            current.focused_pane_id = Some("pane-a".into());
            shell.set_snapshot(Box::new(current));
            host.reconcile(&mut shell, &mut endpoints, (100, 30), false);
            if scenario != "absent" {
                let mut setup = ClientShellInput::default();
                shell.set_dock_visible(true, &mut setup);
                shell.set_dock_instance(Some("instance-a".into()), &mut setup);
                host.instance = Some("instance-a".into());
                let size = shell.dock_surface_size(100, 30).unwrap();
                host.desired = Some(size);
                host.sent_geometry = Some(Some(size));
                host.sent_focus = Some(true);
                if scenario == "hidden" {
                    shell.set_dock_visible(false, &mut setup);
                    host.desired = None;
                    host.sent_geometry = Some(None);
                    host.sent_focus = Some(false);
                }
            }
            let mut state = crate::client::state::ClientState::test_new();
            state.shell = Some(shell);
            state.terminal_host = host;
            sent.lock().unwrap().clear();
            let events = crate::raw_input::parse_framed_input(&[b'a'; 513]);
            assert_eq!(events.len(), 513);
            crate::client::shell_runtime::finish_ordered_raw_events(
                &mut state,
                events,
                &mut endpoints,
                &mut None,
                &mut crate::client::endpoint_commands::EndpointCommands::default(),
                &mut crate::platform::RealPrefixInputSource::default(),
                &mut None,
            )
            .expect("route long input");
            let sizes = sent
                .lock()
                .unwrap()
                .iter()
                .filter_map(|message| match message {
                    ClientMessage::ClientShellPaneInput { events, .. } => Some(events.len()),
                    ClientMessage::EndpointControl { kind, .. }
                        if kind == terminal_host::REQUEST_KIND =>
                    {
                        match request(message).action {
                            RequestAction::Input { events, .. } => Some(events.len()),
                            _ => None,
                        }
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                sizes,
                if scenario == "absent" {
                    vec![513]
                } else {
                    vec![256, 256, 1]
                },
                "{scenario} host"
            );
        }
    }

    #[test]
    fn large_text_pastes_and_repeats_keep_individually_valid_messages() {
        use crate::raw_input::RawInputEvent;
        use crossterm::event::{KeyCode, KeyModifiers};

        for scenario in ["hidden", "visible"] {
            let (mut host, mut shell, mut endpoints, sent) = fixture();
            let mut current = snapshot("w1", "t1");
            current.focused_pane_id = Some("pane-a".into());
            shell.set_snapshot(Box::new(current));
            host.reconcile(&mut shell, &mut endpoints, (100, 30), false);
            let mut setup = ClientShellInput::default();
            shell.set_dock_visible(true, &mut setup);
            shell.set_dock_instance(Some("instance-a".into()), &mut setup);
            host.instance = Some("instance-a".into());
            let size = shell.dock_surface_size(100, 30).unwrap();
            host.desired = Some(size);
            host.sent_geometry = Some(Some(size));
            host.sent_focus = Some(true);
            if scenario == "hidden" {
                shell.set_dock_visible(false, &mut setup);
                host.desired = None;
                host.sent_geometry = Some(None);
                host.sent_focus = Some(false);
            }
            let mut state = crate::client::state::ClientState::test_new();
            state.shell = Some(shell);
            state.terminal_host = host;
            sent.lock().unwrap().clear();
            let repeat = || {
                RawInputEvent::Key(
                    crate::input::TerminalKey::new(KeyCode::Left, KeyModifiers::empty())
                        .with_repeat_count(17),
                )
            };
            let events = vec![
                RawInputEvent::Text(crate::input::TextCommit::new("a".repeat(600_000))),
                RawInputEvent::Text(crate::input::TextCommit::new("b".repeat(600_000))),
                RawInputEvent::Paste("c".repeat(600_000)),
                RawInputEvent::Paste("d".repeat(600_000)),
                repeat(),
                repeat(),
            ];
            crate::client::shell_runtime::finish_ordered_raw_events(
                &mut state,
                events,
                &mut endpoints,
                &mut None,
                &mut crate::client::endpoint_commands::EndpointCommands::default(),
                &mut crate::platform::RealPrefixInputSource::default(),
                &mut None,
            )
            .expect("route bounded input");
            let messages = sent.lock().unwrap();
            let mut observed = Vec::new();
            for message in messages.iter() {
                let events = match message {
                    ClientMessage::ClientShellPaneInput { events, .. } => Some(events.clone()),
                    ClientMessage::EndpointControl { kind, .. }
                        if kind == terminal_host::REQUEST_KIND =>
                    {
                        match request(message).action {
                            RequestAction::Input { events, .. } => Some(events),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                let Some(events) = events else {
                    continue;
                };
                assert!(
                    bincode::serde::encode_to_vec(message, bincode::config::standard())
                        .unwrap()
                        .len()
                        <= crate::protocol::MAX_FRAME_SIZE
                );
                assert_eq!(events.len(), 1, "{scenario} input must be separate");
                observed.push(match &events[0] {
                    ClientPaneInputEvent::TextCommit(value) => {
                        format!("text:{}:{}", value.len(), &value[..1])
                    }
                    ClientPaneInputEvent::Paste(value) => {
                        format!("paste:{}:{}", value.len(), &value[..1])
                    }
                    ClientPaneInputEvent::Key { repeat_count, .. } => {
                        format!("key:{repeat_count}")
                    }
                    _ => panic!("unexpected input"),
                });
            }
            assert_eq!(
                observed,
                [
                    "text:600000:a",
                    "text:600000:b",
                    "paste:600000:c",
                    "paste:600000:d",
                    "key:17",
                    "key:17",
                ],
                "{scenario} input order"
            );
        }
    }

    #[test]
    fn opening_a_new_host_follows_earlier_pane_input_in_the_same_batch() {
        let (mut host, mut shell, mut endpoints, sent) = fixture();
        let mut current = snapshot("w1", "t1");
        current.focused_pane_id = Some("pane-a".into());
        shell.set_snapshot(Box::new(current));
        host.reconcile(&mut shell, &mut endpoints, (100, 30), false);
        host.list_request = None;
        host.entries = vec![Entry {
            plugin_id: "demo".into(),
            entrypoint: "main".into(),
            title: "Demo".into(),
        }];
        let mut state = crate::client::state::ClientState::test_new();
        state.shell = Some(shell);
        state.terminal_host = host;
        sent.lock().unwrap().clear();

        crate::client::shell_runtime::finish_ordered_raw_events(
            &mut state,
            crate::raw_input::parse_framed_input(b"a\x02u"),
            &mut endpoints,
            &mut None,
            &mut crate::client::endpoint_commands::EndpointCommands::default(),
            &mut crate::platform::RealPrefixInputSource::default(),
            &mut None,
        )
        .expect("route pane input and open shortcut");
        let (pane_position, list_position, list_id) = {
            let messages = sent.lock().unwrap();
            let pane_position = messages
                .iter()
                .position(|message| {
                    matches!(message,
                    ClientMessage::ClientShellPaneInput { pane_id, .. } if pane_id == "pane-a")
                })
                .expect("pane input");
            let (list_position, list) = messages
                .iter()
                .enumerate()
                .find_map(|(index, message)| match message {
                    ClientMessage::EndpointControl { kind, .. }
                        if kind == terminal_host::REQUEST_KIND =>
                    {
                        let request = request(message);
                        matches!(&request.action, RequestAction::List).then_some((index, request))
                    }
                    _ => None,
                })
                .expect("refresh entries before opening");
            (pane_position, list_position, list.request_id)
        };
        let shell = state.shell.as_mut().unwrap();
        state.terminal_host.status(
            &ClientEndpointId::Local,
            7,
            Status {
                boot_id: "boot-a".into(),
                request_id: list_id,
                event: StatusEvent::Entries {
                    entries: vec![Entry {
                        plugin_id: "demo".into(),
                        entrypoint: "main".into(),
                        title: "Demo".into(),
                    }],
                },
            },
            shell,
            &mut endpoints,
        );
        state
            .terminal_host
            .reconcile(shell, &mut endpoints, (100, 30), false);
        let messages = sent.lock().unwrap();
        let open_position = messages
            .iter()
            .position(|message| {
                matches!(message,
                ClientMessage::EndpointControl { kind, .. }
                    if kind == terminal_host::REQUEST_KIND
                        && matches!(request(message).action, RequestAction::Open { .. }))
            })
            .expect("open new instance");
        assert!(pane_position < list_position && list_position < open_position);
    }

    #[test]
    fn batched_input_respects_custom_prefix_and_key_release_order() {
        use crate::raw_input::RawInputEvent;
        use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};

        let (mut host, _, mut endpoints, sent) = fixture();
        let mut config = crate::config::Config::default();
        config.keys.prefix = crate::config::BindingConfig::one("ctrl+space");
        config.keys.cycle_pane_next = crate::config::BindingConfig::one("prefix+x");
        let mut shell =
            ClientShellState::new(crate::client::ClientShellConfig::from_config(&config));
        let mut current = snapshot("w1", "t1");
        current.focused_pane_id = Some("pane-a".into());
        shell.set_snapshot(Box::new(current));
        shell.set_endpoint_status(
            &ClientEndpointId::Local,
            crate::client::endpoint::ClientEndpointStatus::Online,
        );
        host.reconcile(&mut shell, &mut endpoints, (100, 30), false);
        let mut setup = ClientShellInput::default();
        shell.set_dock_visible(true, &mut setup);
        shell.set_dock_instance(Some("instance-a".into()), &mut setup);
        host.instance = Some("instance-a".into());
        let size = shell.dock_surface_size(100, 30).unwrap();
        host.desired = Some(size);
        host.sent_geometry = Some(Some(size));
        host.sent_focus = Some(true);
        let mut state = crate::client::state::ClientState::test_new();
        state.shell = Some(shell);
        state.terminal_host = host;
        sent.lock().unwrap().clear();
        let left = crate::input::TerminalKey::new(KeyCode::Left, KeyModifiers::empty());
        let events = vec![
            RawInputEvent::Key(left.clone()),
            RawInputEvent::Key(left.with_kind(KeyEventKind::Release)),
            RawInputEvent::Key(crate::input::TerminalKey::new(
                KeyCode::Char(' '),
                KeyModifiers::CONTROL,
            )),
            RawInputEvent::Key(crate::input::TerminalKey::new(
                KeyCode::Char('x'),
                KeyModifiers::empty(),
            )),
            RawInputEvent::Text(crate::input::TextCommit::new("after")),
        ];
        crate::client::shell_runtime::finish_ordered_raw_events(
            &mut state,
            events,
            &mut endpoints,
            &mut None,
            &mut crate::client::endpoint_commands::EndpointCommands::default(),
            &mut crate::platform::RealPrefixInputSource::default(),
            &mut None,
        )
        .expect("route prefix batch");
        let messages = sent.lock().unwrap();
        let actions = messages
            .iter()
            .filter_map(|message| match message {
                ClientMessage::EndpointControl { kind, .. }
                    if kind == terminal_host::REQUEST_KIND =>
                {
                    Some(request(message).action)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(matches!(
            actions.as_slice(),
            [RequestAction::Input { events, .. }, RequestAction::Focus { focused: false, .. }]
                if matches!(events.as_slice(),
                    [ClientPaneInputEvent::Key { kind: crate::protocol::ClientKeyKind::Press, .. },
                     ClientPaneInputEvent::Key { kind: crate::protocol::ClientKeyKind::Release, .. }])
        ));
        let pane_position = messages
            .iter()
            .position(|message| matches!(message,
                ClientMessage::ClientShellPaneInput { events, .. }
                    if matches!(events.as_slice(), [ClientPaneInputEvent::TextCommit(value)] if value == "after")))
            .expect("text reaches pane");
        let focus_position = messages
            .iter()
            .position(|message| matches!(message,
                ClientMessage::EndpointControl { kind, .. }
                    if kind == terminal_host::REQUEST_KIND
                        && matches!(request(message).action, RequestAction::Focus { focused: false, .. })))
            .expect("focus leaves dock");
        assert!(focus_position < pane_position);
    }
}
