//! Per-connection workspace access. Only an opted-in local host can
//! change a persistent pin. Workers never hold the roots lock during I/O.
use super::{HeadlessServer, ServerMessage};
use crate::protocol::files::{self, Action, PathSelection, Payload, Reply, Request};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};

static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
static NEXT_LINK_EDIT: AtomicU64 = AtomicU64::new(1);

mod batch;
mod edit;
mod local_pin;
mod notes;
mod notes_queue;
pub(in crate::server::headless) use notes_queue::NotesQueue;
mod path_batch;
mod staging;
mod transfer;
mod watch;

struct ImageLink {
    params: crate::api::schema::PaneLinkActivateParams,
    url: String,
    path: String,
    runtime: crate::pane::RuntimeIdentity,
    gif: bool,
    next: u64,
    blocks: Arc<crate::remote_files::LinkBlocks>,
}

#[derive(Clone)]
struct LinkEditGrant {
    binding: edit::Binding,
    path: String,
    pane_id: String,
}

#[derive(Clone)]
struct LinkPreviewSource {
    ticket: u64,
    path: String,
    owner: Target,
    params: crate::api::schema::PaneLinkActivateParams,
    url: String,
}

impl LinkPreviewSource {
    fn matches(
        &self,
        ticket: u64,
        path: &str,
        owner: &Target,
        params: &crate::api::schema::PaneLinkActivateParams,
        url: &str,
    ) -> bool {
        self.ticket == ticket
            && self.path == path
            && &self.owner == owner
            && &self.params == params
            && self.url == url
    }
}

impl LinkEditGrant {
    fn allows_step(&self, step: &files::edit::Step) -> bool {
        match step {
            files::edit::Step::Open { .. } => false,
            files::edit::Step::Begin { path, .. } | files::edit::Step::Result { path, .. } => {
                path == &self.path
            }
            _ => true,
        }
    }
}

#[derive(Default)]
pub(crate) struct Session {
    watch: Option<watch::Subscription>,
    edits: Arc<Mutex<edit::Slot>>,
    link_edits: Arc<Mutex<HashMap<u64, LinkEditGrant>>>,
    link_source: Arc<Mutex<Option<LinkPreviewSource>>>,
    edit_closed: Arc<AtomicBool>,
    transfer: transfer::Channel,
    batches: batch::Batches,
    running: Option<Arc<AtomicBool>>,
    image_link: Option<ImageLink>,
    link_preview: Option<Arc<AtomicBool>>,
    roots: Arc<Mutex<Roots>>,
    local: Option<bool>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.edit_closed.store(true, Ordering::Release);
        self.cancel();
        if let Some(previous) = self.link_preview.take() {
            previous.store(true, Ordering::Release);
        }
    }
}
impl Session {
    fn accept_provider(&mut self, action: &Action, local_host: bool) -> bool {
        let local = match action {
            Action::Watch { .. } => {
                return crate::platform::workspace_files::CAN_WATCH
                    && self.local.is_some_and(|v| !v || local_host);
            }
            Action::Edit { .. } => {
                return files::edit::SUPPORTED && self.local.is_some_and(|v| !v || local_host);
            }
            Action::LinkPreviewBound { .. }
            | Action::LinkEditOpen { .. }
            | Action::LinkEdit { .. } => {
                return files::edit::SUPPORTED;
            }
            Action::LocalContext | Action::LocalPin { .. } | Action::LocalFetch { .. } => true,
            Action::ResumeContext | Action::Context | Action::Pin { .. } | Action::Fetch { .. } => {
                false
            }
            Action::Command { .. }
            | Action::Resume { .. }
            | Action::Batch { .. }
            | Action::Transfer { .. }
            | Action::CopyStaged { .. }
            | Action::InsertStaged { .. } => return self.local == Some(false),
            Action::Path { .. } | Action::PathBatch { .. } => {
                return self.local.is_some_and(|local| !local || local_host);
            }
            Action::Cancel
            | Action::LinkPreview { .. }
            | Action::LinkImageChunk { .. }
            | Action::Notes(_) => return true,
        };
        if local && !local_host {
            return false;
        }
        *self.local.get_or_insert(local) == local
    }

    fn cancel(&mut self) {
        if let Some(previous) = self.running.take() {
            previous.store(true, Ordering::Release);
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    space: String,
    pane: crate::layout::PaneId,
    runtime: crate::pane::RuntimeIdentity,
}

#[derive(Default)]
struct Roots {
    grant: std::sync::Weak<batch::Binding>,
    pins: HashMap<String, PathBuf>,
    current: Option<(Target, PathBuf)>,
    token: u64,
}

impl Roots {
    fn path(
        &self,
        target: &Target,
        token: u64,
        selection: &PathSelection,
    ) -> Result<String, String> {
        let (owner, root) = self.current.as_ref().ok_or("Folder changed")?;
        if owner != target || self.token != token {
            return Err("Folder changed".into());
        }
        let path = &selection.path;
        if !crate::remote_files::valid(path) {
            return Err("Invalid path".into());
        }
        if !selection.absolute {
            return Ok(path.clone());
        }
        let absolute = root.join(path);
        let text = absolute.to_str().ok_or("Path is not UTF-8")?;
        if text.chars().any(char::is_control) || text.len() > 8192 {
            return Err("Invalid path".into());
        }
        Ok(text.to_owned())
    }

    fn select(
        &mut self,
        target: Target,
        cwd: Option<PathBuf>,
        action: &Action,
    ) -> Result<(PathBuf, Payload), String> {
        if let Action::Pin { token, pinned } = action {
            let Some((owner, path)) = &self.current else {
                return Err("Folder changed".into());
            };
            if owner != &target || *token != self.token {
                return Err("Folder changed".into());
            }
            if *pinned {
                self.pins.insert(target.space.clone(), path.clone());
            } else {
                self.pins.remove(&target.space);
            }
        }
        let pin = self.pins.get(&target.space);
        let path = pin
            .cloned()
            .or(cwd)
            .filter(|p| p.is_absolute())
            .ok_or("No working directory")?;
        if let Some(grant) = self.grant.upgrade() {
            grant.observe(&target, &path, pin.is_some());
        }
        let root = path.to_str().ok_or("Folder is not UTF-8")?.to_owned();
        let next = (target, path.clone());
        if self.current.as_ref() != Some(&next) {
            self.current = Some(next);
            self.token = self.token.wrapping_add(1);
        }
        if matches!(action,Action::Fetch{token,..} | Action::LocalFetch{token,..} if *token!=self.token)
        {
            return Err("Folder changed".into());
        }
        Ok((
            path.clone(),
            Payload::Context {
                token: self.token,
                root,
                pinned: pin.is_some(),
            },
        ))
    }
}

fn queue_path(runtime: &crate::terminal::TerminalRuntime, path: &str) -> Result<Payload, String> {
    queue_paths(runtime, &[path])
}

fn queue_paths(
    runtime: &crate::terminal::TerminalRuntime,
    paths: &[impl AsRef<str>],
) -> Result<Payload, String> {
    if !cfg!(unix) {
        return Err("Insert requires a POSIX shell".into());
    }
    let quoted = paths
        .iter()
        .map(|path| format!("'{}'", path.as_ref().replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ");
    runtime
        .try_send_paste(quoted)
        .map_err(|_| "Pane input unavailable")?;
    Ok(Payload::PathQueued)
}

fn send_file_reply(
    writer: &crate::server::client_transport::ClientControlWriter,
    id: u64,
    result: Result<Payload, String>,
) {
    let Ok(mut data) = serde_json::to_string(&Reply { id, result }) else {
        return;
    };
    if data.len() > files::LIMIT {
        data = serde_json::to_string(&Reply {
            id,
            result: Err("Result too large".into()),
        })
        .unwrap_or_default();
    }
    let message = ServerMessage::EndpointControl {
        kind: files::RESPONSE.into(),
        data,
    };
    if let Ok(frame) = HeadlessServer::frame_server_message(&message) {
        let _ = writer.send(frame);
    }
}

impl HeadlessServer {
    fn file_link_target(&self, pane_id: &str) -> Option<Target> {
        let (index, pane) = self.app.parse_pane_id(pane_id)?;
        let workspace = self.app.state.workspaces.get(index)?;
        let runtime = self.app.state.runtime_for_pane_in_workspace(
            &self.app.terminal_runtimes,
            index,
            pane,
        )?;
        Some(Target {
            space: workspace.state_identity.key.clone(),
            pane,
            runtime: runtime.runtime_identity(),
        })
    }

    pub(super) fn file_request(&mut self, client_id: u64, data: String) {
        let Ok(Request { boot, id, action }) = serde_json::from_str(&data) else {
            return;
        };
        if boot != self.client_shell_boot_id {
            return;
        }
        let (active, writer) = {
            let Some(client) = self.clients.get_mut(&client_id) else {
                return;
            };
            (
                client.is_active_shell_client(),
                client.writer.as_ref().map(|w| w.control.clone()),
            )
        };
        if !active {
            return;
        }
        let Some(writer) = writer else {
            return;
        };
        let reply_writer = writer.clone();
        let send = move |result| send_file_reply(&writer, id, result);
        let action = match action {
            Action::Notes(command) => {
                self.notes_file_request(id, command, data.len(), reply_writer);
                return;
            }
            action => action,
        };
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        // The SSH bridge also ends in a local socket. Only the local desktop
        // opts into the host contract by listing installed terminal surfaces.
        let local_host = client.terminal_host_enabled && client.terminal_host.is_none();
        if !client.files.accept_provider(&action, local_host) {
            return;
        }
        let local = client.files.local == Some(true);
        let editing = matches!(
            action,
            Action::Edit { .. } | Action::LinkEditOpen { .. } | Action::LinkEdit { .. }
        );
        if editing
            && (data.len() > files::REQUEST_LIMIT
                || self.handoff_in_progress
                || self.app.state.popup_pane.is_some())
        {
            send(Err("Editing unavailable".into()));
            return;
        }
        let saving = editing
            && !matches!(
                action,
                Action::Edit {
                    step: files::edit::Step::Open { .. },
                    ..
                } | Action::LinkEditOpen { .. }
            );
        let edits = editing.then(|| client.files.edits.clone());
        if let Action::Resume {
            batch,
            operation,
            command,
        } = action
        {
            if !crate::platform::workspace_files::resume::SUPPORTED
                || data.len() > files::REQUEST_LIMIT
            {
                send(Err("Transfer recovery unavailable".into()));
                return;
            }
            self.batch_request(
                client_id,
                batch,
                operation,
                batch::Operation::Resume(command),
                send,
            );
            return;
        }
        if let Action::Batch {
            batch,
            operation,
            request,
        } = action
        {
            self.batch_request(
                client_id,
                batch,
                operation,
                batch::Operation::Legacy(request),
                send,
            );
            return;
        }
        // A terminal link can be opened while the dock is closed or fetching a page.
        // Its requests never change the workspace provider, token or pending job.
        let link_preview = matches!(
            action,
            Action::LinkPreview { .. }
                | Action::LinkPreviewBound { .. }
                | Action::LinkImageChunk { .. }
                | Action::LinkEditOpen { .. }
        );
        let watching = matches!(action, Action::Watch { .. });
        let transfer = if let Action::Transfer {
            token,
            operation,
            ref step,
        } = action
        {
            if client.files.batches.active() {
                send(Err("Transfer busy".into()));
                return;
            }
            Some(client.files.transfer.admit(token, operation, step))
        } else {
            if !link_preview && !saving && !watching {
                client.files.cancel();
            }
            if matches!(action, Action::Cancel) {
                return;
            }
            None
        };
        let cancelled = if saving {
            client.files.edit_closed.clone()
        } else {
            Arc::new(AtomicBool::new(false))
        };
        if link_preview {
            if let Some(previous) = client.files.link_preview.replace(cancelled.clone()) {
                previous.store(true, Ordering::Release);
            }
            if !matches!(action, Action::LinkEditOpen { .. }) {
                if let Ok(mut source) = client.files.link_source.lock() {
                    *source = None;
                }
            }
            if matches!(
                action,
                Action::LinkPreview { .. } | Action::LinkPreviewBound { .. }
            ) {
                client.files.image_link = None;
            }
        } else if transfer.is_none() && !saving && !watching {
            client.files.running = Some(cancelled.clone());
        }
        let staged = client.files.transfer.staging.clone();
        let roots = client.files.roots.clone();
        let link_edits = client.files.link_edits.clone();
        let link_source = client.files.link_source.clone();
        let edit_closed = client.files.edit_closed.clone();
        let target = self.shell_focus_target(client_id).and_then(|focus| {
            let workspace = self.app.state.workspaces.get(focus.workspace_index)?;
            let runtime = self.app.state.runtime_for_pane_in_workspace(
                &self.app.terminal_runtimes,
                focus.workspace_index,
                focus.pane_id,
            )?;
            Some((
                Target {
                    space: workspace.state_identity.key.clone(),
                    pane: focus.pane_id,
                    runtime: runtime.runtime_identity(),
                },
                runtime,
            ))
        });
        if let Action::Watch {
            token,
            subscription,
            directories,
        } = action
        {
            let owner = target.map(|(owner, _)| owner);
            if data.len() <= files::REQUEST_LIMIT {
                if let Some(client) = self.clients.get_mut(&client_id) {
                    client.files.watch_request(
                        owner,
                        token,
                        subscription,
                        directories,
                        Box::new(send),
                    );
                }
            }
            return;
        }
        if let Action::LinkImageChunk {
            params,
            url,
            offset,
            gif,
        } = action
        {
            if data.len() > files::REQUEST_LIMIT
                || self.handoff_in_progress
                || self.app.state.popup_pane.is_some()
            {
                send(Err("Pane unavailable".into()));
                return;
            }
            let Some((path, runtime)) = self.app.checked_image_link(&params, &url) else {
                send(Err("File link is invalid or has changed".into()));
                return;
            };
            let Some(client) = self.clients.get_mut(&client_id) else {
                return;
            };
            let slot = &mut client.files.image_link;
            if offset == 0 {
                *slot = Some(ImageLink {
                    params: params.clone(),
                    url: url.clone(),
                    path: path.clone(),
                    runtime: runtime.clone(),
                    gif,
                    next: 0,
                    blocks: Arc::default(),
                });
            }
            let Some(link) = slot.as_mut().filter(|s| {
                s.next == offset
                    && s.params == params
                    && s.url == url
                    && s.path == path
                    && s.runtime == runtime
                    && s.gif == gif
            }) else {
                send(Err("Image link expired".into()));
                return;
            };
            let Ok(permit) = READERS.try_acquire() else {
                send(Err("File reader busy".into()));
                return;
            };
            link.next = offset.saturating_add(files::IMAGE_CHUNK_SIZE as u64);
            let blocks = link.blocks.clone();
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let result =
                    crate::remote_files::link_image(&path, offset, gif, &blocks, &cancelled)
                        .map(Payload::Data);
                if !cancelled.load(Ordering::Acquire) {
                    send(result);
                }
            });
            return;
        }
        if let Action::LinkPreviewBound { params, url } = action {
            if data.len() > files::REQUEST_LIMIT
                || self.handoff_in_progress
                || self.app.state.popup_pane.is_some()
            {
                send(Err("Pane unavailable".into()));
                return;
            }
            let Some(path) = self.app.checked_file_link_path(&params, &url) else {
                send(Err("File link is invalid or has changed".into()));
                return;
            };
            let owner = self.file_link_target(&params.pane_id);
            let Some(owner) = owner else {
                send(Err("Source pane unavailable".into()));
                return;
            };
            let Ok(permit) = READERS.try_acquire() else {
                send(Err("File reader busy".into()));
                return;
            };
            let ticket = NEXT_LINK_EDIT.fetch_add(1, Ordering::Relaxed);
            if ticket == 0 {
                send(Err("File preview unavailable".into()));
                return;
            }
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let result = (|| {
                    let data = crate::remote_files::preview_link(&path, &cancelled)?;
                    let mut source = link_source.lock().map_err(|_| "File preview unavailable")?;
                    if cancelled.load(Ordering::Acquire) || edit_closed.load(Ordering::Acquire) {
                        return Err("Source endpoint unavailable".into());
                    }
                    *source = Some(LinkPreviewSource {
                        ticket,
                        path,
                        owner,
                        params,
                        url,
                    });
                    Ok(Payload::BoundLinkPreview { ticket, data })
                })();
                if !cancelled.load(Ordering::Acquire) {
                    send(result);
                }
            });
            return;
        }
        if let Action::LinkPreview { params, url } = action {
            if self.handoff_in_progress || self.app.state.popup_pane.is_some() {
                send(Err("Pane unavailable".into()));
                return;
            }
            let Some(path) = self.app.checked_file_link_path(&params, &url) else {
                send(Err("File link is invalid or has changed".into()));
                return;
            };
            let Ok(permit) = READERS.try_acquire() else {
                send(Err("File reader busy".into()));
                return;
            };
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let result =
                    crate::remote_files::preview_link(&path, &cancelled).map(Payload::Data);
                if !cancelled.load(Ordering::Acquire) {
                    send(result);
                }
            });
            return;
        }
        if let Action::LinkEditOpen {
            params,
            url,
            ticket,
        } = action
        {
            let Some(path) = self.app.checked_file_link_path(&params, &url) else {
                send(Err("File link has changed. Open it again".into()));
                return;
            };
            let owner = self.file_link_target(&params.pane_id);
            let Some(owner) = owner else {
                send(Err("Source pane unavailable".into()));
                return;
            };
            let original = link_source.lock().ok().and_then(|source| source.clone());
            if !original.is_some_and(|source| source.matches(ticket, &path, &owner, &params, &url))
            {
                send(Err(
                    "Source file changed since preview. Open the link again".into(),
                ));
                return;
            }
            let pane_id = params.pane_id.clone();
            let (binding, path) = match edit::Binding::for_link(owner, &path, boot) {
                Ok(value) => value,
                Err(error) => {
                    send(Err(error));
                    return;
                }
            };
            let Ok(permit) = READERS.try_acquire() else {
                send(Err("File reader busy".into()));
                return;
            };
            let Some(edits) = edits else {
                send(Err("Editing unavailable".into()));
                return;
            };
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let result = (|| {
                    let mut slot = edits.try_lock().map_err(|_| "Editor busy")?;
                    let grant = NEXT_LINK_EDIT.fetch_add(1, Ordering::Relaxed);
                    if grant == 0 {
                        return Err("Editing unavailable".into());
                    }
                    let document = slot.run(
                        binding.clone(),
                        grant,
                        files::edit::Step::Open { path: path.clone() },
                        || {
                            !cancelled.load(Ordering::Acquire)
                                && !edit_closed.load(Ordering::Acquire)
                        },
                    )?;
                    let mut grants = link_edits.lock().map_err(|_| "Editing unavailable")?;
                    if cancelled.load(Ordering::Acquire) || edit_closed.load(Ordering::Acquire) {
                        return Err("Source endpoint unavailable".into());
                    }
                    // The client has one linked reader. A later successful
                    // open retires its previous grant without affecting Files.
                    grants.clear();
                    grants.insert(
                        grant,
                        LinkEditGrant {
                            binding,
                            path,
                            pane_id,
                        },
                    );
                    Ok(Payload::LinkEditOpened { grant, document })
                })();
                if !cancelled.load(Ordering::Acquire) {
                    send(result);
                }
            });
            return;
        }
        if let Action::LinkEdit { grant, step } = action {
            let selected = link_edits
                .lock()
                .ok()
                .and_then(|grants| grants.get(&grant).cloned());
            let Some(selected) = selected.filter(|selected| {
                self.file_link_target(&selected.pane_id)
                    .is_some_and(|owner| selected.binding.owned_by(&owner))
            }) else {
                send(Err("Source pane or editing authorization changed".into()));
                return;
            };
            if !selected.allows_step(&step) {
                send(Err("Invalid linked document".into()));
                return;
            }
            let Ok(permit) = READERS.try_acquire() else {
                send(Err("File reader busy".into()));
                return;
            };
            let Some(edits) = edits else {
                send(Err("Editing unavailable".into()));
                return;
            };
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let result = (|| {
                    let mut slot = edits.try_lock().map_err(|_| "Editor busy")?;
                    slot.run(selected.binding, grant, step, || {
                        !edit_closed.load(Ordering::Acquire)
                            && link_edits
                                .lock()
                                .is_ok_and(|grants| grants.contains_key(&grant))
                    })
                    .map(Payload::Edit)
                })();
                send(result);
            });
            return;
        }
        if let Action::Command {
            token,
            text,
            execute,
        } = action
        {
            send((|| {
                if !cfg!(unix)
                    || text.is_empty()
                    || text.len() > 4096
                    || text.chars().any(char::is_control)
                {
                    return Err("Invalid command or unsupported shell".into());
                }
                let (owner, runtime) = target.ok_or("No active pane")?;
                let state = roots.try_lock().map_err(|_| "Folder busy")?;
                if state.token != token
                    || state
                        .current
                        .as_ref()
                        .is_none_or(|(target, _)| *target != owner)
                    || self.handoff_in_progress
                    || self.app.state.popup_pane.is_some()
                {
                    return Err("Folder changed".into());
                }
                drop(state);
                let mut payload =
                    crate::server::terminal_attach::paste_payload_for_runtime(runtime, &text);
                if execute {
                    payload.push('\r');
                }
                runtime
                    .try_send_bytes(payload.into())
                    .map_err(|_| "Pane input unavailable")?;
                Ok(Payload::PathQueued)
            })());
            return;
        }
        if matches!(
            action,
            Action::CopyStaged { .. } | Action::InsertStaged { .. }
        ) {
            send((|| {
                let (owner, runtime) = target.ok_or("No active pane")?;
                let (token, operations, insert) = match action {
                    Action::CopyStaged { token, operation } => (token, vec![operation], false),
                    Action::InsertStaged { token, operations } => (token, operations, true),
                    _ => return Err("Invalid staging action".into()),
                };
                let state = roots.try_lock().map_err(|_| "Folder busy")?;
                if state.token != token
                    || state
                        .current
                        .as_ref()
                        .is_none_or(|(target, _)| *target != owner)
                    || self.handoff_in_progress
                    || self.app.state.popup_pane.is_some()
                {
                    return Err("Folder changed".into());
                }
                drop(state);
                let paths = staged.paths(token, &operations)?;
                if !insert {
                    return Ok(Payload::CopyPath(paths[0].clone()));
                }
                queue_paths(runtime, &paths)
            })());
            return;
        }
        if let Some(admission) = transfer {
            let mut slot = match admission {
                Ok(Some(slot)) => slot,
                Ok(None) => {
                    send(Ok(Payload::Transfer(files::Receipt::Cancelled)));
                    return;
                }
                Err(reason) => {
                    send(Err(reason.into()));
                    return;
                }
            };
            let Some((owner, _)) = target else {
                send(Err("No active pane".into()));
                return;
            };
            let Ok(permit) = READERS.try_acquire() else {
                send(Err("Transfer busy".into()));
                return;
            };
            let Action::Transfer {
                token,
                operation,
                step,
            } = action
            else {
                return;
            };
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let result = (|| {
                    let root = {
                        let state = roots.lock().map_err(|_| "Folder unavailable")?;
                        let Some((current, path)) = &state.current else {
                            return Err("No active folder".to_string());
                        };
                        if current != &owner || state.token != token {
                            *slot = transfer::Slot::default();
                            return Err("Folder changed".into());
                        }
                        path.clone()
                    };
                    slot.step(&root, token, operation, step)
                        .map(Payload::Transfer)
                        .map_err(|err| err.to_string())
                })();
                send(result);
            });
            return;
        }
        if let Action::PathBatch { token, paths } = action {
            if data.len() > files::REQUEST_LIMIT {
                send(Err("Path request too large".into()));
            } else if self.handoff_in_progress || self.app.state.popup_pane.is_some() {
                send(Err("Pane input unavailable".into()));
            } else {
                send(path_batch::insert(&roots, target, token, paths));
            }
            return;
        }
        if let Action::Path { token, selection } = action {
            let result = (|| {
                if self.handoff_in_progress || self.app.state.popup_pane.is_some() {
                    return Err("Pane input unavailable".into());
                }
                let (owner, runtime) = target.ok_or("No active pane")?;
                let state = roots.lock().map_err(|_| "Folder unavailable")?;
                let path = state.path(&owner, token, &selection)?;
                if selection.insert {
                    queue_path(runtime, &path)
                } else {
                    Ok(Payload::CopyPath(path))
                }
            })();
            send(result);
            return;
        }
        // Both native providers must resolve the directory from the runtime
        // that owns the grant. Only plugin contexts follow the first pane.
        let target = target.map(|(owner, rt)| (owner, rt.reported_cwd(), rt.child_pid()));
        let Ok(permit) = READERS.try_acquire() else {
            send(Err("File reader busy".into()));
            return;
        };
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let result = (|| {
                let (owner, reported, pid) = target.ok_or("No active pane")?;
                let probe_pid = pid.filter(|_| reported.is_none());
                let cwd =
                    reported.or_else(|| probe_pid.and_then(crate::platform::pane_process_cwd));
                let pin = if local {
                    local_pin::resolve(&roots, &owner, &action, &cancelled)?
                } else {
                    None
                };
                if let Action::Edit { token, step } = action {
                    let edits = edits.ok_or("Editing unavailable")?;
                    let mut slot = edits.try_lock().map_err(|_| "Editor busy")?;
                    let (binding, pinned) =
                        edit::Binding::resolve(&roots, owner, token, local, pin, cwd, boot)?;
                    let root = binding.root.clone();
                    return slot
                        .run(binding, token, step, || {
                            !cancelled.load(Ordering::Acquire)
                                && (pinned
                                    || probe_pid.is_none_or(|pid| {
                                        crate::platform::pane_process_cwd(pid).as_ref()
                                            == Some(&root)
                                    }))
                                && roots.lock().is_ok_and(|state| state.token == token)
                        })
                        .map(Payload::Edit);
                }
                let runtime = if matches!(action, Action::ResumeContext) {
                    pid.and_then(|pid| {
                        let start = crate::platform::process_start_token(pid)?;
                        crate::platform::workspace_files::resume::fingerprint(&(
                            &owner.space,
                            pid,
                            start,
                        ))
                        .ok()
                    })
                } else {
                    None
                };
                let (root, context) = {
                    let mut state = roots.lock().map_err(|_| "Folder unavailable")?;
                    if cancelled.load(Ordering::Acquire) {
                        return Err("Cancelled".into());
                    }
                    if local {
                        if let Some(pin) = pin {
                            state.pins.insert(owner.space.clone(), pin);
                        } else {
                            state.pins.remove(&owner.space);
                        }
                    }
                    state.select(owner, cwd, &action)?
                };
                match action {
                    Action::Fetch { query, .. } | Action::LocalFetch { query, .. } => {
                        let data = crate::remote_files::execute(&root, query, &cancelled)?;
                        if matches!(context, Payload::Context { pinned: false, .. })
                            && probe_pid.is_some_and(|pid| {
                                crate::platform::pane_process_cwd(pid).as_ref() != Some(&root)
                            })
                        {
                            return Err("Folder changed".into());
                        }
                        Ok(Payload::Data(data))
                    }
                    Action::ResumeContext => match context {
                        Payload::Context {
                            token,
                            root,
                            pinned,
                        } => Ok(Payload::ResumeContext {
                            token,
                            root,
                            pinned,
                            runtime,
                        }),
                        _ => Err("Transfer context unavailable".into()),
                    },
                    _ => Ok(context),
                }
            })();
            if !cancelled.load(Ordering::Acquire) {
                send(result);
            }
        });
    }

    fn notes_live(&self) -> notes::Live {
        let mut live = notes::Live::with_global();
        for workspace in &self.app.state.workspaces {
            live.add_workspace(&workspace.id, &workspace.state_identity.key);
            for (index, _) in workspace.tabs.iter().enumerate() {
                let Some(number) = workspace.public_tab_number(index) else {
                    continue;
                };
                let public_id = crate::workspace::public_tab_id_for_number(&workspace.id, number);
                live.add_tab(&workspace.state_identity.key, number, &public_id);
            }
        }
        live
    }

    pub(super) fn note_tab_key_for_public_tab_id(&self, tab_id: &str) -> Option<String> {
        let (workspace_index, tab_index) = self.app.parse_tab_id(tab_id)?;
        let workspace = self.app.state.workspaces.get(workspace_index)?;
        if self
            .app
            .public_tab_id(workspace_index, tab_index)
            .as_deref()
            != Some(tab_id)
        {
            return None;
        }
        let number = workspace.public_tab_number(tab_index)?;
        Some(notes::tab_key(&workspace.state_identity.key, number))
    }

    fn note_tab_move_identity(
        &self,
        workspace_id: &str,
        tab_id: &str,
    ) -> Option<(String, String, usize)> {
        let (workspace_index, tab_index) = self.app.parse_tab_id(tab_id)?;
        let workspace = self.app.state.workspaces.get(workspace_index)?;
        if workspace.id != workspace_id
            || self
                .app
                .public_tab_id(workspace_index, tab_index)
                .as_deref()
                != Some(tab_id)
        {
            return None;
        }
        let number = workspace.public_tab_number(tab_index)?;
        let key = notes::tab_key(&workspace.state_identity.key, number);
        Some((key, workspace.state_identity.key.clone(), number))
    }

    fn note_key_is_active(&self, key: &str) -> bool {
        self.app.state.workspaces.iter().any(|workspace| {
            workspace.state_identity.key == key
                || workspace.tabs.iter().enumerate().any(|(index, _)| {
                    workspace.public_tab_number(index).is_some_and(|number| {
                        notes::tab_key(&workspace.state_identity.key, number) == key
                    })
                })
        })
    }

    /// Consumes a successful TabMoveV1 response without altering the move or
    /// its response. The note key migration joins the server's FIFO queue.
    pub(super) fn schedule_notes_tab_move(&mut self, response: &str, source_key: Option<String>) {
        let Some(source) = source_key else {
            return;
        };
        let Ok(success) = serde_json::from_str::<crate::api::schema::SuccessResponse>(response)
        else {
            return;
        };
        let crate::api::schema::ResponseResult::Relocated {
            changed: true,
            workspace_id,
            tab_id,
            ..
        } = success.result
        else {
            return;
        };
        let Some((target, target_state_key, target_number)) =
            self.note_tab_move_identity(&workspace_id, &tab_id)
        else {
            tracing::warn!("notes tab move skipped: target tab unresolved");
            return;
        };
        if source == target {
            tracing::warn!("notes tab move skipped: ownership keys match");
            return;
        }
        if self.note_key_is_active(&source) {
            tracing::warn!("notes tab move skipped: source ownership still active");
            return;
        }
        if !self.note_key_is_active(&target) {
            tracing::warn!("notes tab move skipped: target ownership not active");
            return;
        }
        let root = self.notes_root.clone();
        let target_scope = crate::protocol::files::notes::Scope::Tab(tab_id.clone());
        if let Err(err) = self.notes_queue.submit_migration(move || {
            let mut live = notes::Live::with_global();
            live.add_tab(&target_state_key, target_number, &tab_id);
            if let Err(err) = notes::migrate_tab(&root, &source, &target, &target_scope, &live) {
                tracing::warn!(%err, "notes tab move did not complete");
            }
        }) {
            tracing::warn!(?err, "notes tab move was not queued");
        }
    }

    fn notes_file_request(
        &self,
        id: u64,
        command: crate::protocol::files::notes::Command,
        data_len: usize,
        writer: crate::server::client_transport::ClientControlWriter,
    ) {
        if data_len > files::LIMIT {
            send_file_reply(&writer, id, Err("Notes request too large".into()));
            return;
        }
        match command {
            crate::protocol::files::notes::Command::Insert { pane_id, text } => {
                let result = (|| {
                    if !notes::valid_insert_text(&text) {
                        return Err("Cannot safely insert this note".into());
                    }
                    let (workspace_index, pane_id) = self
                        .app
                        .parse_current_public_pane_id(&pane_id)
                        .ok_or("Pane unavailable")?;
                    if self.handoff_in_progress || self.app.state.popup_pane.is_some() {
                        return Err("Pane input unavailable".into());
                    }
                    let runtime = self
                        .app
                        .state
                        .runtime_for_pane_in_workspace(
                            &self.app.terminal_runtimes,
                            workspace_index,
                            pane_id,
                        )
                        .ok_or("Pane unavailable")?;
                    runtime
                        .try_send_paste(text)
                        .map_err(|_| "Pane input unavailable")?;
                    Ok(Payload::Notes(crate::protocol::files::notes::Reply::Done))
                })();
                send_file_reply(&writer, id, result);
            }
            command => {
                let live = self.notes_live();
                let root = self.notes_root.clone();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_secs())
                    .unwrap_or(0);
                let busy_writer = writer.clone();
                let queued = self.notes_queue.submit_ordinary(move || {
                    let result = notes::handle(&root, command, &live, now).map(Payload::Notes);
                    send_file_reply(&writer, id, result);
                });
                match queued {
                    Ok(()) => {}
                    Err(notes_queue::SubmitError::Full) => {
                        send_file_reply(&busy_writer, id, Err("Notes busy; retry".into()));
                    }
                    Err(notes_queue::SubmitError::Unavailable) => {
                        send_file_reply(&busy_writer, id, Err("Notes unavailable".into()));
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn wait_notes_idle_for_test(&self) {
        assert!(
            self.notes_queue
                .wait_idle(std::time::Duration::from_secs(5)),
            "notes queue did not become idle"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target(space: &str, runtime: &crate::terminal::TerminalRuntime) -> Target {
        Target {
            space: space.into(),
            pane: crate::layout::PaneId::from_raw(7),
            runtime: runtime.runtime_identity(),
        }
    }

    #[tokio::test]
    async fn linked_edit_grant_rejects_other_runtime_and_path() {
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let (other, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let owner = target("one", &runtime);
        let path = std::env::temp_dir().join("linked-grant-document");
        let (binding, relative) =
            edit::Binding::for_link(owner.clone(), path.to_str().unwrap(), "boot".into()).unwrap();
        let grant = LinkEditGrant {
            binding,
            path: relative.clone(),
            pane_id: "pane_1".into(),
        };
        assert!(grant.binding.owned_by(&owner));
        assert!(!grant.binding.owned_by(&target("one", &other)));
        assert!(grant.allows_step(&files::edit::Step::Result {
            operation: 1,
            path: relative
        }));
        assert!(!grant.allows_step(&files::edit::Step::Result {
            operation: 1,
            path: "other".into()
        }));
        assert!(!grant.allows_step(&files::edit::Step::Open {
            path: grant.path.clone()
        }));
    }

    #[tokio::test]
    async fn linked_preview_authorization_rejects_changed_cwd_and_pane() {
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let (replacement, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let owner = target("one", &runtime);
        let params = crate::api::schema::PaneLinkActivateParams {
            pane_id: "pane_1".into(),
            viewport_row: 0,
            col: 1,
            content_revision: Some(2),
            offset_from_bottom: Some(0),
        };
        let source = LinkPreviewSource {
            ticket: 8,
            path: "/original/doc".into(),
            owner: owner.clone(),
            params: params.clone(),
            url: "./doc".into(),
        };
        assert!(source.matches(8, "/original/doc", &owner, &params, "./doc"));
        assert!(!source.matches(8, "/new-cwd/doc", &owner, &params, "./doc"));
        assert!(!source.matches(
            8,
            "/original/doc",
            &target("one", &replacement),
            &params,
            "./doc"
        ));
        assert!(!source.matches(9, "/original/doc", &owner, &params, "./doc"));
        assert!(!source.matches(8, "/original/doc", &owner, &params, "./other"));
    }

    #[tokio::test]
    async fn workspace_files_path_binds_runtime_and_queues_one_quoted_argument() {
        let (runtime, mut rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let (replacement, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let owner = target("one", &runtime);
        let other = target("one", &replacement);
        let mut roots = Roots::default();
        let base = std::env::temp_dir();
        roots
            .select(owner.clone(), Some(base.clone()), &Action::Context)
            .unwrap();
        let token = roots.token;
        let mut selection = PathSelection {
            path: "d/中文 a'b".into(),
            absolute: true,
            insert: false,
        };
        assert_eq!(
            roots.path(&owner, token, &selection).unwrap(),
            base.join(&selection.path).to_str().unwrap()
        );
        assert!(roots.path(&other, token, &selection).is_err());
        selection.absolute = false;
        let relative = roots.path(&owner, token, &selection).unwrap();
        assert_eq!(relative, selection.path);
        if cfg!(unix) {
            queue_path(&runtime, &relative).unwrap();
            assert_eq!(&rx.try_recv().unwrap()[..], "'d/中文 a'\\''b'".as_bytes());
            drop(rx);
            assert!(queue_path(&runtime, &relative).is_err());
        }
        for bad in [
            "", "../a", "/a", "a//b", "a/.", "a\nb", "a\rb", "a\x1bb", "a\\b",
        ] {
            selection.path = bad.into();
            assert!(roots.path(&owner, token, &selection).is_err());
        }
        roots.select(other, Some(base), &Action::Context).unwrap();
        assert_ne!(roots.token, token);
    }

    #[tokio::test]
    async fn workspace_files_pins_and_tokens_are_scoped_to_the_space() {
        let mut roots = Roots::default();
        let base = std::env::temp_dir();
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let a = base.join("a");
        let b = base.join("b");
        roots
            .select(target("one", &runtime), Some(a.clone()), &Action::Context)
            .unwrap();
        let pin = Action::Pin {
            token: roots.token,
            pinned: true,
        };
        assert_eq!(
            roots
                .select(target("one", &runtime), Some(b.clone()), &pin)
                .unwrap()
                .0,
            a
        );
        assert!(roots
            .select(target("two", &runtime), Some(b.clone()), &pin)
            .is_err());
        assert_eq!(
            roots
                .select(target("two", &runtime), Some(b.clone()), &Action::Context)
                .unwrap()
                .0,
            b
        );
        assert_eq!(
            roots
                .select(target("one", &runtime), None, &Action::Context)
                .unwrap()
                .0,
            a
        );
        assert!(roots
            .select(target("one", &runtime), Some(b), &pin)
            .is_err());
    }
}
