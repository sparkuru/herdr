//! Per-connection workspace access. Only an opted-in local host can
//! change a persistent pin. Workers never hold the roots lock during I/O.
use super::{HeadlessServer, ServerMessage};
use crate::protocol::files::{self, Action, PathSelection, Payload, Reply, Request};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

mod batch;
mod edit;
mod local_pin;
mod path_batch;
mod staging;
mod transfer;
mod watch;

struct ImageLink {
    params: crate::api::schema::PaneLinkActivateParams,
    url: String,
    runtime: crate::pane::RuntimeIdentity,
    gif: bool,
    next: u64,
    blocks: Arc<crate::remote_files::LinkBlocks>,
}

#[derive(Default)]
pub(crate) struct Session {
    watch: Option<watch::Subscription>,
    edits: Arc<Mutex<edit::Slot>>,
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
            Action::Cancel | Action::LinkPreview { .. } | Action::LinkImageChunk { .. } => {
                return true
            }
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

impl HeadlessServer {
    pub(super) fn file_request(&mut self, client_id: u64, data: String) {
        let Ok(Request { boot, id, action }) = serde_json::from_str(&data) else {
            return;
        };
        if boot != self.client_shell_boot_id {
            return;
        }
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
        if !client.is_active_shell_client() {
            return;
        }
        let Some(writer) = client.writer.as_ref().map(|w| w.control.clone()) else {
            return;
        };
        let send = move |result| {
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
            if let Ok(frame) = Self::frame_server_message(&message) {
                let _ = writer.send(frame);
            }
        };
        let editing = matches!(action, Action::Edit { .. });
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
                }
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
            Action::LinkPreview { .. } | Action::LinkImageChunk { .. }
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
            if matches!(action, Action::LinkPreview { .. }) {
                client.files.image_link = None;
            }
            if let Some(previous) = client.files.link_preview.replace(cancelled.clone()) {
                previous.store(true, Ordering::Release);
            }
        } else if transfer.is_none() && !saving && !watching {
            client.files.running = Some(cancelled.clone());
        }
        let staged = client.files.transfer.staging.clone();
        let roots = client.files.roots.clone();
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
        let target = target.and_then(|(owner, focused)| {
            // The browsing root follows the unzoomed first pane, but an
            // insertion always stays bound to the originally focused runtime.
            let source = if local {
                let tab_target = self.shell_target_for_client(client_id)?;
                let workspace = self.app.state.workspaces.get(tab_target.workspace_index)?;
                let tab = workspace.tabs.get(tab_target.tab_index)?;
                let mut node = tab.layout.root();
                let first = loop {
                    match node {
                        crate::layout::Node::Pane(id) => break *id,
                        crate::layout::Node::Split { first, .. } => node = first,
                    }
                };
                self.app.state.runtime_for_pane_in_workspace(
                    &self.app.terminal_runtimes,
                    tab_target.workspace_index,
                    first,
                )?
            } else {
                focused
            };
            Some((owner, source.reported_cwd(), source.child_pid()))
        });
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
