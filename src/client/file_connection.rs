//! Single-flight browsing and an independent stop-and-wait file transfer.
pub(super) mod edit;
mod ownership;
mod path_batch;
mod recovery;
mod transfer;
pub(super) use transfer::upload::{Scan, Source};
mod watch;

use std::sync::atomic::{AtomicU64, Ordering};
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub(super) fn wake_files() {
    transfer::READY.notify_one();
}

pub(super) async fn transfer_ready() {
    transfer::READY.notified().await;
}
use super::{
    endpoint::{EndpointRegistry, EndpointSendOutcome},
    remote_browser::RemoteBrowser,
    shell::{ClientShellInput, ClientShellState},
};
use crate::protocol::{
    files::{self, Action, Payload, Query, Reply, Request},
    ClientMessage,
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct FileConnection {
    subscription: Option<watch::Subscription>,
    editor: edit::Editor,
    live: edit::live::Live,
    pub(super) browser: RemoteBrowser,
    identity: Option<(u64, String)>,
    focus: Option<String>,
    workspace: Option<String>,
    ownership: ownership::Ownership,
    snapshot_cwd: Option<String>,
    hidden_token: Option<u64>,
    // A hidden dock may request Context and Tools once, never directory data.
    probe_started: bool,
    probe_token: Option<u64>,
    clipboard: Option<(u64, u64, String)>,
    recovery: recovery::Recovery,
    transfer: Option<transfer::Active>,
    transfer_interruption: Option<&'static str>,
    token: Option<u64>,
    pinned: bool,
    pending: Option<(Request, u64, Instant)>,
    poll: Option<Instant>,
    search: Option<(u64, Instant, Query)>,
}

impl FileConnection {
    // Called only for a newly projected snapshot, before the next compose.
    pub(super) fn snapshot_changed(&mut self, shell: &mut ClientShellState) {
        let snapshot = shell.remote_dock_snapshot();
        // Even a pinned or identical directory needs a new runtime grant.
        // Retire visible replies before compose. Reconcile resets the rest.
        let focus_changed = snapshot.and_then(|s| s.focused_pane_id.as_ref())
            != self.focus.as_ref()
            || snapshot.and_then(|s| s.focused_workspace_id.as_ref()) != self.workspace.as_ref();
        if self.pinned && !focus_changed {
            self.snapshot_cwd = None;
            return;
        }
        let cwd = snapshot.and_then(|s| {
            let pane = s.panes.iter().find(|p| p.focused)?;
            pane.cwd.as_deref()
        });
        if focus_changed || self.snapshot_cwd.as_deref() != cwd {
            self.snapshot_cwd = cwd.map(str::to_owned);
            if !self.browser.visible() {
                if self.browser.downloading_batch() {
                    self.folder_changed();
                }
                if !self.browser.tools_known() {
                    self.probe_started = false;
                    self.probe_token = None;
                    self.pending = None;
                }
                return;
            }
            self.folder_changed();
            shell.invalidate_dock_context();
        }
    }

    fn folder_changed(&mut self) {
        self.ownership.park(&mut self.browser);
        self.token = None;
        self.poll = None;
        // A cwd snapshot may arrive after the first Search keystrokes.
        // Retire the old revision immediately, but keep the editor until
        // Context resolves the new root. A focus or identity change in
        // reconcile still resets the entire browser.
        self.browser.resume_root(false, String::new(), true);
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        self.recovery.due(now)
            || self.subscription.as_ref().is_some_and(|s| s.due(now))
            || self.editor.due(now)
            || self.live.due(now)
            || self.transfer.as_ref().is_some_and(|t| now >= t.deadline)
            || self.browser.editor_batch_due(now)
            || self.browser.copy_due(now)
            || self.browser_due(now)
            || (self.pending.is_none() && self.browser.diff_due(now))
    }

    fn browser_due(&self, now: Instant) -> bool {
        if let Some((_, _, deadline)) = &self.pending {
            return now >= *deadline;
        }
        self.search.as_ref().map_or_else(
            || self.poll.is_some_and(|time| now >= time),
            |(_, deadline, _)| now >= *deadline,
        )
    }

    fn send(&mut self, endpoints: &mut EndpointRegistry, action: Action) {
        let Some((_, boot)) = &self.identity else {
            return;
        };
        self.live.preempt();
        let action = match action {
            Action::Context if self.browser.local => Action::LocalContext,
            Action::Context if self.recovery.enabled => Action::ResumeContext,
            Action::Pin { token, pinned } if self.browser.local => Action::LocalPin {
                token,
                pinned,
                path: None,
            },
            Action::Fetch { token, query } if self.browser.local => {
                Action::LocalFetch { token, query }
            }
            other => other,
        };
        let request = Request {
            boot: boot.clone(),
            id: next_id(),
            action,
        };
        let Ok(data) = serde_json::to_string(&request) else {
            return;
        };
        if data.len() > files::REQUEST_LIMIT {
            self.browser
                .error("Request too large, select fewer paths".into());
            return;
        }
        let cancel = matches!(request.action, Action::Cancel);
        let message = ClientMessage::EndpointControl {
            kind: files::REQUEST.into(),
            data,
        };
        if endpoints.send(&message) != EndpointSendOutcome::Sent {
            if !cancel {
                self.browser.error("File connection unavailable".into());
            }
            return;
        }
        if !cancel {
            self.pending = Some((
                request,
                self.browser.revision(),
                Instant::now() + Duration::from_secs(8),
            ));
        }
    }

    fn cancel(&mut self, endpoints: &mut EndpointRegistry) {
        if let Some((request, _, _)) = self.pending.take() {
            self.browser.copy_request_failed(request.id);
            self.send(endpoints, Action::Cancel);
        }
    }

    pub(super) fn receive(&mut self, generation: u64, reply: Reply) {
        if self.recovery.expects(generation, reply.id) {
            self.recovery.receive(reply);
            return;
        }
        if self.receive_watch(generation, &reply) {
            return;
        }
        if self.live.expects(generation, reply.id) {
            self.live.receive(reply);
            return;
        }
        if self.editor.expects(generation, reply.id) {
            self.editor.receive(reply);
            return;
        }
        if let Some(active) = self.transfer.as_mut() {
            if active.expects(generation, reply.id) {
                active.receive(reply);
                return;
            }
        }
        let Some((request, revision, _)) = &self.pending else {
            return;
        };
        if self.identity.as_ref().map(|v| v.0) != Some(generation)
            || request.id != reply.id
            || *revision != self.browser.revision()
        {
            return;
        }
        let Some((request, _, _)) = self.pending.take() else {
            return;
        };
        let response = match (request.action, reply.result) {
            (
                Action::ResumeContext,
                Ok(Payload::ResumeContext {
                    token,
                    root,
                    pinned,
                    runtime,
                }),
            ) => {
                self.recovery.runtime = runtime;
                (
                    Action::Context,
                    Ok(Payload::Context {
                        token,
                        root,
                        pinned,
                    }),
                )
            }
            pair => pair,
        };
        match response {
            (
                Action::Edit {
                    token,
                    step: files::edit::Step::Open { path },
                },
                result,
            ) => {
                if self.token == Some(token)
                    && self
                        .identity
                        .as_ref()
                        .is_some_and(|(_, boot)| *boot == request.boot)
                {
                    self.receive_document(token, path, result);
                }
            }
            (Action::CopyStaged { token, .. }, Ok(Payload::CopyPath(path)))
                if self.token == Some(token)
                    && !path.is_empty()
                    && path.len() <= 8192
                    && !path.chars().any(char::is_control) =>
            {
                self.clipboard = Some((token, self.browser.revision(), path));
            }
            (Action::InsertStaged { token, .. }, Ok(Payload::PathQueued))
                if self.token == Some(token) =>
            {
                self.browser.path_notice("Staged paths queued");
            }
            (Action::CopyStaged { .. } | Action::InsertStaged { .. }, Err(error)) => {
                self.browser.path_notice(&error);
            }
            (Action::Command { token, .. }, Ok(Payload::PathQueued))
                if self.token == Some(token) =>
            {
                self.browser.path_notice("Command queued")
            }
            (Action::Command { .. }, Err(message)) => self.browser.path_notice(&message),
            (Action::Path { token, selection }, Ok(Payload::CopyPath(path)))
                if !selection.insert
                    && self.token == Some(token)
                    && !path.is_empty()
                    && path.len() <= 8192
                    && !path.chars().any(char::is_control)
                    && ((!selection.absolute && path == selection.path)
                        || (selection.absolute
                            && path
                                .strip_suffix(&selection.path)
                                .is_some_and(|base| base.ends_with(['/', '\\'])))) =>
            {
                self.clipboard = Some((token, self.browser.revision(), path));
            }
            (Action::Path { token, selection }, Ok(Payload::PathQueued))
                if selection.insert && self.token == Some(token) =>
            {
                self.browser.path_notice("Path queued");
            }
            (Action::PathBatch { token, .. }, Ok(Payload::PathQueued))
                if self.token == Some(token) =>
            {
                self.browser.path_notice("Paths queued");
            }
            (Action::Path { .. } | Action::PathBatch { .. }, Err(message)) => {
                if message == "Folder changed" {
                    self.folder_changed();
                }
                self.browser.path_notice(&message);
            }
            (
                Action::Fetch { token, query } | Action::LocalFetch { token, query },
                Ok(Payload::Data(data)),
            ) => {
                self.browser.diff_source = self.diff_origin(token, &query);
                self.browser.receive(query, Ok(data));
            }
            (Action::Fetch { query, .. } | Action::LocalFetch { query, .. }, Err(message)) => {
                if message == "Folder changed" {
                    self.folder_changed();
                    return;
                }
                self.browser.receive(query, Err(message));
            }
            (
                Action::Context
                | Action::LocalContext
                | Action::Pin { .. }
                | Action::LocalPin { .. },
                Ok(Payload::Context {
                    token,
                    root,
                    pinned,
                }),
            ) => {
                if !self.browser.visible() {
                    self.probe_token = Some(token);
                    self.hidden_token = Some(token);
                    return;
                }
                self.browser
                    .copy_context_reply(request.id, token, &root, pinned);
                if let Some(hidden) = self.hidden_token.take() {
                    // A hidden tools probe can describe the directory before
                    // the user's first cd. Preserve the new search, never its
                    // previous folder's queued transfers or selection.
                    if hidden == token && !self.ownership.needs_context() {
                        self.browser.resume_root(pinned, root, false);
                    } else {
                        self.transfer_context(root, pinned);
                    }
                } else if self.token != Some(token)
                    || self.pinned != pinned
                    || self.browser.pinned() != pinned
                {
                    self.transfer_context(root, pinned);
                }
                self.token = Some(token);
                self.pinned = pinned;
                if let Some(notice) = self.transfer_interruption.take() {
                    self.browser.path_notice(notice);
                }
                if pinned && !self.browser.local {
                    self.poll = None;
                }
            }
            (_, Err(message)) => {
                self.token = None;
                self.browser.error(message);
            }
            _ => {
                self.browser.copy_request_failed(request.id);
                self.browser.error("Invalid file response".into());
            }
        }
    }

    fn transfer_context(&mut self, root: String, pinned: bool) {
        if self.ownership.supported {
            self.ownership.context(
                &mut self.browser,
                self.workspace.as_deref(),
                self.focus.as_deref(),
                root,
                pinned,
            );
        } else {
            self.browser.resume_root(pinned, root, true);
        }
    }

    pub(super) fn reconcile(
        &mut self,
        shell: &mut ClientShellState,
        endpoints: &mut EndpointRegistry,
        size: (u16, u16),
        blocked: bool,
    ) -> ClientShellInput {
        let endpoint = endpoints.active_id();
        let mut flags = [false; 4];
        let mut watching = false;
        let mut paths = false;
        let mut path_batch = false;
        let mut commands = false;
        let mut options = false;
        let mut literal = false;
        let mut diff = false;
        let mut editing = false;
        let mut images = false;
        let mut image_chunks = false;
        let mut gif = false;
        let mut manifest = false;
        let mut download = false;
        let mut upload = false;
        let mut stage = false;
        let mut batch = false;
        let mut resumable = false;
        let mut upload_tree = false;
        let identity = endpoints.connection(endpoint).and_then(|connection| {
            if blocked || !endpoint.is_local() || !endpoints.active_surface_available() {
                return None;
            }
            let (boot, _) = shell.endpoint_snapshot_identity(endpoint, connection.generation)?;
            options = connection
                .negotiation
                .supports_capability(files::SEARCH_OPTIONS);
            diff = connection.negotiation.supports_capability(files::GIT_DIFF);
            watching = connection.negotiation.supports_capability(files::WATCH);
            editing = connection
                .negotiation
                .supports_capability(files::edit::CAPABILITY);
            gif = connection.negotiation.supports_capability(files::GIF);
            images = connection.negotiation.supports_capability(files::IMAGE);
            image_chunks = connection
                .negotiation
                .supports_capability(files::IMAGE_CHUNK);
            literal = connection
                .negotiation
                .supports_capability(files::SEARCH_LITERAL);
            if self.browser.local
                && !connection
                    .negotiation
                    .supports_capability(files::LOCAL_CAPABILITY)
            {
                return None;
            }
            if !self.browser.local {
                download = crate::platform::workspace_files::CAN_RECEIVE
                    && connection.negotiation.supports_capability(files::DOWNLOAD);
                manifest = download
                    && connection
                        .negotiation
                        .supports_capability(files::DOWNLOAD_MANIFEST);
                upload = connection.negotiation.supports_capability(files::UPLOAD);
                batch = connection.negotiation.supports_capability(files::BATCH);
                resumable = batch
                    && crate::platform::workspace_files::resume::SUPPORTED
                    && connection
                        .negotiation
                        .supports_capability(files::resume::CAPABILITY);
                upload_tree = upload
                    && batch
                    && crate::platform::workspace_files::CAN_RECEIVE
                    && connection
                        .negotiation
                        .supports_capability(files::UPLOAD_TREE);
                stage = connection.negotiation.supports_capability(files::STAGE);
            }
            commands =
                !self.browser.local && connection.negotiation.supports_capability(files::COMMAND);
            paths = connection
                .negotiation
                .supports_capability(files::PATH_CAPABILITY);
            path_batch = connection
                .negotiation
                .supports_capability(files::PATH_BATCH);
            flags =
                files::CAPABILITIES.map(|name| connection.negotiation.supports_capability(name));
            Some((connection.generation, boot.to_owned()))
        });
        let focus = shell
            .remote_dock_snapshot()
            .and_then(|s| s.focused_pane_id.clone());
        let workspace = shell
            .remote_dock_snapshot()
            .and_then(|s| s.focused_workspace_id.clone());
        if identity != self.identity || focus != self.focus || workspace != self.workspace {
            self.live = Default::default();
            self.stop_watch(endpoints);
            if identity == self.identity {
                self.cancel(endpoints);
                self.ownership.park(&mut self.browser);
            } else {
                self.retire_transfers(endpoints);
            }
            self.workspace = workspace;
            self.pending = None;
            self.search = None;
            self.hidden_token = None;
            self.clipboard = None;
            self.probe_started = false;
            self.probe_token = None;
            self.identity = identity;
            self.focus = focus;
            self.browser.reset(false);
            self.token = None;
            self.poll = None;
            self.pinned = false;
        }
        self.ownership.supported = batch;
        self.recovery.enabled = resumable;
        let now = Instant::now();
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, _, deadline)| now >= *deadline)
        {
            let insertion = self.pending.as_ref().is_some_and(|(request, _, _)| {
                matches!(&request.action, Action::InsertStaged { .. })
                    || matches!(
                        &request.action,
                        Action::Command { .. } | Action::PathBatch { .. }
                    )
                    || matches!(&request.action, Action::Path { selection, .. } if selection.insert)
            });
            self.cancel(endpoints);
            if insertion {
                self.browser.path_notice("Insert result unknown");
            } else {
                self.browser.error("File request timed out".into());
            }
        }
        let mut result = ClientShellInput::default();
        let files = flags[0];
        self.browser.set_paths_available(paths);
        self.browser.set_diff_support(diff);
        self.browser.images = images;
        self.browser.image_chunks = image_chunks;
        self.browser.gif = gif;
        self.browser
            .command_support(commands, self.focus.as_deref());
        self.browser.set_manifest_support(manifest);
        self.browser.set_transfer_support(download, upload);
        self.ownership.tree = upload_tree;
        self.browser.poll_upload_review(upload_tree, self.token);
        self.browser.set_stage_support(stage);
        self.drive_transfer(endpoints, shell, download, upload, now);
        self.browser.set_search_support(options, literal);
        flags[3] |= options;
        if let Some((token, revision, path)) = self.clipboard.take() {
            if (paths || stage)
                && files
                && self.token == Some(token)
                && self.browser.revision() == revision
                && shell.dock_is_focused()
            {
                self.browser
                    .path_notice(if crate::selection::write_osc52_bytes(path.as_bytes()) {
                        "Clipboard write sent"
                    } else {
                        "Clipboard unavailable"
                    });
            }
        }
        self.browser.watch_supported = watching && files;
        self.browser.copy_token = self.token.filter(|_| {
            files && self.hidden_token.is_none() && self.pinned == self.browser.pinned()
        });
        self.browser.reconcile(shell, size, flags, &mut result);
        self.drive_watch(endpoints, watching && files, now);
        self.drive_editor(
            shell,
            endpoints,
            files && flags[1] && editing,
            now,
            &mut result,
        );
        if files {
            self.drive_live(
                shell,
                endpoints,
                now,
                editing && flags[1],
                diff,
                &mut result,
            );
        }
        if self
            .search
            .as_ref()
            .is_some_and(|(rev, _, _)| *rev != self.browser.revision())
        {
            self.search = None;
        }
        if !files || !self.browser.visible() {
            self.search = None;
            self.poll = None;
            // Keep the approved transfer bound to its original server context.
            // A hidden tools probe must never replace that token.
            if files && self.browser.downloading_batch() {
                self.cancel(endpoints);
                self.hidden_token = self.token;
                return result;
            }
            if files && (flags[3] || literal) && !self.browser.tools_known() {
                if self.pending.as_ref().is_some_and(|(request, revision, _)| {
                    *revision == self.browser.revision()
                        && matches!(
                            request.action,
                            Action::Context
                                | Action::ResumeContext
                                | Action::LocalContext
                                | Action::Fetch {
                                    query: Query::Tools | Query::SearchTools,
                                    ..
                                }
                                | Action::LocalFetch {
                                    query: Query::Tools | Query::SearchTools,
                                    ..
                                }
                        )
                }) {
                    return result;
                }
                self.cancel(endpoints);
                if let Some(token) = self.probe_token.take() {
                    self.send(
                        endpoints,
                        Action::Fetch {
                            token,
                            query: self.browser.tools_query(),
                        },
                    );
                    return result;
                }
                if !self.probe_started {
                    self.probe_started = true;
                    self.send(endpoints, Action::Context);
                    return result;
                }
            }
            self.cancel(endpoints);
            if self.token.is_some() {
                self.hidden_token = self.token.take();
            }
            return result;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, rev, _)| *rev != self.browser.revision())
        {
            self.cancel(endpoints);
        }
        self.probe_token = None;
        if let Some(selections) = self.browser.take_path_batch() {
            self.send_path_batch(endpoints, shell, paths && path_batch, selections);
            return result;
        }
        // Reopen the tree through Context even when the transfer still owns
        // a live token. resume_root compares it before retaining the queue.
        if self.hidden_token.is_some() && self.token.is_some() {
            if self.pending.is_none() {
                self.send(endpoints, Action::Context);
                self.poll = Some(now + Duration::from_secs(1));
            }
            return result;
        }
        if let Some((text, execute)) = self.browser.take_command() {
            if let Some(token) = self
                .token
                .filter(|_| commands && shell.dock_is_focused() && self.pending.is_none())
            {
                self.send(
                    endpoints,
                    Action::Command {
                        token,
                        text,
                        execute,
                    },
                );
            } else {
                self.browser.path_notice("Target changed or busy");
            }
            return result;
        }
        if let Some(selection) = self.browser.take_path_action() {
            if paths && shell.dock_is_focused() {
                if let Some(token) = self.token.filter(|_| self.pending.is_none()) {
                    self.send(endpoints, Action::Path { token, selection });
                    return result;
                }
                self.browser.path_notice("Files busy · try again");
                self.browser.reconcile(shell, size, flags, &mut result);
            }
        }
        if self.pending.is_some() {
            return result;
        }
        if self.browser.copy_needs_context() {
            self.send(endpoints, Action::Context);
            self.browser
                .copy_context_sent(self.pending.as_ref().map(|(r, _, _)| r.id));
            return result;
        }
        if let Some((insert, operations)) = self.browser.take_staged_action() {
            if let Some(token) = self.token.filter(|_| stage && !operations.is_empty()) {
                let action = if insert {
                    Action::InsertStaged { token, operations }
                } else {
                    Action::CopyStaged {
                        token,
                        operation: operations[0],
                    }
                };
                self.send(endpoints, action);
                return result;
            }
            self.browser.path_notice("Staging unavailable");
        }
        let action = if let Some(token) = self.token {
            if let Some(path) = self
                .browser
                .take_local_pin_path()
                .filter(|_| self.browser.local)
            {
                Action::LocalPin {
                    token,
                    pinned: true,
                    path: Some(path),
                }
            } else if self.browser.pinned() != self.pinned {
                Action::Pin {
                    token,
                    pinned: self.browser.pinned(),
                }
            } else if self.search.is_some() {
                if !self.browser_due(now) {
                    return result;
                }
                let Some((_, _, query)) = self.search.take() else {
                    return result;
                };
                Action::Fetch { token, query }
            } else if self.browser.watch_queued() && self.browser_due(now) {
                Action::Context
            } else if let Some(query) = self.browser.next_query() {
                if let Query::Read { path } = &query {
                    if self.browser.take_editable_read(editing && flags[1]) {
                        self.send(
                            endpoints,
                            Action::Edit {
                                token,
                                step: files::edit::Step::Open { path: path.clone() },
                            },
                        );
                        return result;
                    }
                }
                if matches!(
                    query,
                    Query::Search { .. }
                        | Query::SearchOptions { .. }
                        | Query::SearchLiteral { .. }
                ) {
                    self.search = Some((
                        self.browser.revision(),
                        now + Duration::from_millis(150),
                        query,
                    ));
                    return result;
                }
                Action::Fetch { token, query }
            } else if let Some(query) = self.browser.diff_refresh(now) {
                // Keep the independent cwd poll on schedule for unpinned roots.
                self.send(endpoints, Action::Fetch { token, query });
                return result;
            } else if (!self.pinned || self.browser.local) && self.browser_due(now) {
                Action::Context
            } else {
                return result;
            }
        } else if self.poll.is_none() || self.browser_due(now) {
            Action::Context
        } else {
            return result;
        };
        // A stream of background pages must not postpone cwd discovery.
        if self.browser.watching_page() && matches!(action, Action::Fetch { .. }) {
            self.send(endpoints, action);
            return result;
        }
        self.poll = (!self.pinned || self.browser.local).then_some(now + Duration::from_secs(1));
        self.send(endpoints, action);
        result
    }
}
