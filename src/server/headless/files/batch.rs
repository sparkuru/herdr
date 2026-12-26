//! One grant per SSH file session. The browser token authorizes only the
//! initial selection. Later steps resolve the original runtime independently.
use super::*;
mod resume;

pub(super) enum Operation {
    Legacy(BatchRequest),
    Resume(Box<files::resume::Command>),
}
use crate::platform::workspace_files as fs;
use files::{BatchItem, BatchRequest, Commitment, Receipt, Transfer};
use std::path::Path;

#[derive(Default)]
pub(super) struct Batches {
    last: u64,
    grant: Option<Grant>,
}

struct Grant {
    binding: Arc<Binding>,
    state: Arc<tokio::sync::Mutex<State>>,
}

pub(super) struct Binding {
    owner: Target,
    root: PathBuf,
    pinned: bool,
    revoked: AtomicBool,
    // On Unix the existing identity helper compares device and inode without
    // reading contents. Its Windows implementation reads a socket marker.
    #[cfg(unix)]
    directory: std::sync::OnceLock<crate::ipc::SocketFileIdentity>,
}

impl Binding {
    pub(super) fn observe(&self, target: &Target, path: &Path, pinned: bool) {
        // A pin applies to the whole Space. An unpinned cwd belongs to one pane.
        if target.space == self.owner.space
            && (pinned != self.pinned
                || ((pinned || target.pane == self.owner.pane) && path != self.root)
                || (target.pane == self.owner.pane && target.runtime != self.owner.runtime))
        {
            self.revoked.store(true, Ordering::Release);
        }
    }

    fn check(&self, roots: &Mutex<Roots>, cwd: Option<PathBuf>) -> Result<(), String> {
        let pin = roots
            .lock()
            .map_err(|_| "Folder unavailable")?
            .pins
            .get(&self.owner.space)
            .cloned();
        if pin.is_some() != self.pinned
            || pin.or(cwd).as_ref() != Some(&self.root)
            || self.revoked.load(Ordering::Acquire)
        {
            self.revoked.store(true, Ordering::Release);
            return Err("Transfer folder changed".into());
        }
        #[cfg(unix)]
        {
            let current = crate::ipc::socket_file_identity(&self.root);
            if !current.is_ok_and(|id| self.directory.get_or_init(|| id.clone()) == &id) {
                self.revoked.store(true, Ordering::Release);
                return Err("Transfer directory replaced".into());
            }
        }
        Ok(())
    }
}

fn folder(root: &Path, path: &Path) -> Result<fs::upload::Identity, String> {
    fs::upload::directory(&root.join(path))
        .and_then(|dir| fs::upload::identity(&dir))
        .map_err(|err| err.to_string())
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Tree {
    folders: HashMap<PathBuf, fs::upload::Identity>,
    parent: PathBuf,
    bytes: u64,
}

impl Tree {
    fn select(&mut self, root: &Path, path: &str, size: u64) -> Result<(), String> {
        self.parent = Path::new(path)
            .parent()
            .ok_or("Invalid upload path")?
            .to_owned();
        if self.folders.is_empty() {
            self.folders
                .insert(self.parent.clone(), folder(root, &self.parent)?);
        }
        self.check(root)?;
        self.bytes = self
            .bytes
            .checked_add(size)
            .filter(|n| *n <= files::UPLOAD_LIMIT)
            .ok_or("Batch exceeds 256 MiB")?;
        Ok(())
    }

    fn check(&self, root: &Path) -> Result<(), String> {
        let expected = self
            .folders
            .get(&self.parent)
            .ok_or("Unapproved upload parent")?;
        if &folder(root, &self.parent)? != expected {
            return Err("Upload destination replaced".into());
        }
        Ok(())
    }

    fn create(&mut self, root: &Path, path: &Path) -> Result<(), String> {
        if path.parent() != Some(self.parent.as_path()) {
            return Err("Unapproved upload parent".into());
        }
        let expected = self
            .folders
            .get(&self.parent)
            .ok_or("Unapproved upload parent")?;
        let created = fs::upload::create_directory(&root.join(path), *expected)
            .map_err(|err| err.to_string())?;
        self.folders.insert(path.to_owned(), created);
        Ok(())
    }
}

#[derive(Default)]
struct State {
    recovery: Option<resume::Session>,
    tree: Option<Tree>,
    remaining: Option<Commitment>,
    operation: u64,
    opening: Option<BatchItem>,
    slot: transfer::Slot,
}

impl State {
    fn select(
        &mut self,
        operation: u64,
        item: BatchItem,
        remaining: Commitment,
    ) -> Result<Payload, String> {
        let path = match &item {
            BatchItem::Download(path) | BatchItem::File(path, _) | BatchItem::Directory(path) => {
                path
            }
            BatchItem::Upload(path)
            | BatchItem::UploadDirectory(path)
            | BatchItem::UploadFile(path, ..) => {
                if !fs::CAN_RECEIVE {
                    return Err("Upload unavailable".into());
                }
                path
            }
        };
        if !crate::remote_files::valid(path)
            || operation != self.operation.saturating_add(1)
            || operation > files::UPLOAD_ITEMS as u64
            || (self.remaining.is_some()
                && self.tree.is_some()
                    != matches!(
                        item,
                        BatchItem::UploadDirectory(_) | BatchItem::UploadFile(..)
                    ))
            || self.remaining.is_some_and(|expected| {
                expected == [0; 32] || expected != item.commit(operation, remaining)
            })
        {
            return Err("Unapproved transfer item".into());
        }
        // Selecting the next approved item also retires a local skip/failure.
        self.slot = Default::default();
        self.remaining = Some(remaining);
        self.operation = operation;
        self.opening = Some(item);
        Ok(Payload::BatchAccepted)
    }

    fn prepare(&mut self, root: &Path) -> Result<(), String> {
        match &self.opening {
            Some(BatchItem::Directory(path)) => {
                fs::list(root, Path::new(path)).map_err(|err| err.to_string())?;
            }
            Some(BatchItem::UploadDirectory(path)) => {
                self.tree
                    .get_or_insert_with(Tree::default)
                    .select(root, path, 0)?;
            }
            Some(BatchItem::UploadFile(path, size, digest)) => {
                self.tree
                    .get_or_insert_with(Tree::default)
                    .select(root, path, *size)?;
                self.slot.expect_upload(*digest);
            }
            _ => {}
        }
        Ok(())
    }

    fn create_directory(&mut self, root: &Path, operation: u64) -> Result<Payload, String> {
        if operation != self.operation {
            return Err("Stale directory upload".into());
        }
        let Some(BatchItem::UploadDirectory(path)) = self.opening.take() else {
            return Err("Unapproved directory".into());
        };
        self.tree
            .as_mut()
            .ok_or("Missing upload approval")?
            .create(root, Path::new(&path))?;
        Ok(Payload::Transfer(Receipt::Finished))
    }

    fn step(
        &mut self,
        root: &Path,
        batch: u64,
        operation: u64,
        step: Transfer,
    ) -> Result<Payload, String> {
        if operation != self.operation || self.remaining.is_none() {
            return Err("Stale transfer".into());
        }
        match &step {
            Transfer::Cancel => {
                self.opening = None;
                self.slot = Default::default();
                return Ok(Payload::Transfer(Receipt::Cancelled));
            }
            Transfer::Download { path } if matches!(&self.opening, Some(BatchItem::Download(p) | BatchItem::File(p, _)) if p == path) =>
                {}
            Transfer::Upload { path, size } if matches!(&self.opening, Some(BatchItem::UploadFile(p, n, _)) if p == path && n == size) =>
                {}
            Transfer::Upload { path, .. } if matches!(&self.opening, Some(BatchItem::Upload(p)) if p == path) =>
                {}
            Transfer::Read { .. } | Transfer::Write { .. } | Transfer::Finish { .. }
                if self.opening.is_none() => {}
            _ => return Err("Unapproved transfer step".into()),
        }
        if let Some(tree) = &self.tree {
            if matches!(step, Transfer::Upload { .. } | Transfer::Finish { .. }) {
                tree.check(root)?;
            }
        }
        let opening = self.opening.take();
        let receipt = match (&self.tree, &opening) {
            (Some(tree), Some(BatchItem::UploadFile(..))) => {
                let expected = tree
                    .folders
                    .get(&tree.parent)
                    .ok_or("Unapproved upload parent")?;
                fs::upload::with_parent(*expected, || self.slot.step(root, batch, operation, step))
            }
            _ => self.slot.step(root, batch, operation, step),
        }
        .map_err(|err| err.to_string())?;
        if let (Some(BatchItem::File(_, expected)), Receipt::Ready { size }) = (opening, &receipt) {
            if expected != *size {
                self.slot = Default::default();
                return Err("Download size changed since review".into());
            }
        }
        Ok(Payload::Transfer(receipt))
    }
}

impl Drop for Batches {
    fn drop(&mut self) {
        self.release(self.last);
    }
}

impl Batches {
    pub(super) fn active(&self) -> bool {
        self.grant.is_some()
    }

    fn release(&mut self, batch: u64) {
        if batch == self.last {
            if let Some(grant) = self.grant.take() {
                grant.binding.revoked.store(true, Ordering::Release);
            }
        }
    }

    // Unlike transport loss, explicit cancellation must retire the durable
    // record even if a blocking write currently holds the slot.
    fn discard(&mut self, batch: u64) {
        if batch != self.last {
            return;
        }
        if let Some(grant) = self.grant.take() {
            grant.binding.revoked.store(true, Ordering::Release);
            if grant
                .state
                .try_lock()
                .is_ok_and(|state| state.recovery.is_none())
            {
                return;
            }
            tokio::task::spawn_blocking(move || {
                if let Some(session) = grant.state.blocking_lock().recovery.take() {
                    session.discard();
                }
            });
        }
    }

    fn open(
        &mut self,
        roots: &mut Roots,
        owner: Target,
        token: u64,
        batch: u64,
    ) -> Result<(), &'static str> {
        let (current, path) = roots.current.as_ref().ok_or("No active folder")?;
        if current != &owner || roots.token != token || batch <= self.last {
            return Err("Stale transfer approval");
        }
        let binding = Arc::new(Binding {
            pinned: roots.pins.contains_key(&owner.space),
            owner,
            root: path.clone(),
            revoked: AtomicBool::new(false),
            #[cfg(unix)]
            directory: Default::default(),
        });
        if self.active() {
            return Err("Transfer busy");
        }
        self.last = batch;
        roots.grant = Arc::downgrade(&binding);
        self.grant = Some(Grant {
            binding,
            state: Default::default(),
        });
        Ok(())
    }
}

impl HeadlessServer {
    pub(super) fn batch_request(
        &mut self,
        client_id: u64,
        batch: u64,
        operation: u64,
        request: Operation,
        send: impl FnOnce(Result<Payload, String>) + Send + 'static,
    ) {
        let opening = match &request {
            Operation::Legacy(BatchRequest::Select { token, .. }) => *token,
            Operation::Resume(command) => match command.as_ref() {
                files::resume::Command::Open(open) => open.token,
                _ => None,
            },
            _ => None,
        };
        let focused = if opening.is_some() {
            self.shell_focus_target(client_id)
        } else {
            None
        };
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        if client.files.transfer.busy()
            && !matches!(request, Operation::Legacy(BatchRequest::Release))
        {
            send(Err("Transfer busy".into()));
            return;
        }
        let roots = client.files.roots.clone();
        let batches = &mut client.files.batches;
        if matches!(request, Operation::Legacy(BatchRequest::Release)) {
            batches.discard(batch);
            send(Ok(Payload::BatchAccepted));
            return;
        }
        if matches!(&request, Operation::Resume(command)
            if matches!(command.as_ref(), files::resume::Command::Cancel))
        {
            batches.discard(batch);
            send(Ok(Payload::Transfer(Receipt::Cancelled)));
            return;
        }
        let prepared = (|| {
            if self.handoff_in_progress {
                return Err("Transfer unavailable during handoff");
            }
            if let Some(token) = opening {
                let focus = focused.ok_or("No active pane")?;
                let workspace = self
                    .app
                    .state
                    .workspaces
                    .get(focus.workspace_index)
                    .ok_or("No workspace")?;
                let runtime = self
                    .app
                    .state
                    .runtime_for_pane_in_workspace(
                        &self.app.terminal_runtimes,
                        focus.workspace_index,
                        focus.pane_id,
                    )
                    .ok_or("No active pane")?;
                let owner = Target {
                    space: workspace.state_identity.key.clone(),
                    pane: focus.pane_id,
                    runtime: runtime.runtime_identity(),
                };
                let mut state = roots.try_lock().map_err(|_| "Folder busy")?;
                batches.open(&mut state, owner, token, batch)?;
            }
            let grant = batches
                .grant
                .as_ref()
                .filter(|_| batches.last == batch)
                .ok_or("Stale transfer approval")?;
            let owner = &grant.binding.owner;
            let index = self
                .app
                .state
                .workspaces
                .iter()
                .position(|ws| ws.state_identity.key == owner.space)
                .ok_or("Transfer workspace closed")?;
            let runtime = self
                .app
                .state
                .runtime_for_pane_in_workspace(&self.app.terminal_runtimes, index, owner.pane)
                .filter(|runtime| runtime.runtime_identity() == owner.runtime)
                .ok_or("Transfer pane changed")?;
            let state = grant
                .state
                .clone()
                .try_lock_owned()
                .map_err(|_| "Transfer busy")?;
            let permit = READERS.try_acquire().map_err(|_| "Transfer busy")?;
            Ok((
                grant.binding.clone(),
                state,
                permit,
                runtime.reported_cwd(),
                runtime.child_pid(),
            ))
        })();
        let (binding, mut state, permit, reported, pid) = match prepared {
            Ok(value) => value,
            Err(reason) => {
                if self.handoff_in_progress {
                    batches.release(batch);
                } else {
                    batches.discard(batch);
                }
                send(Err(reason.into()));
                return;
            }
        };
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let cwd = reported.or_else(|| pid.and_then(crate::platform::pane_process_cwd));
            let checked = binding.check(&roots, cwd);
            if checked.is_err() {
                if let Some(session) = state.recovery.take() {
                    session.discard();
                }
            }
            let result = checked.and_then(|()| {
                let request = match request {
                    Operation::Resume(command) if state.remaining.is_none() => {
                        return resume::execute(
                            &mut state.recovery,
                            &binding,
                            pid,
                            operation,
                            *command,
                        );
                    }
                    Operation::Legacy(request) if state.recovery.is_none() => request,
                    _ => return Err("Transfer protocol changed".into()),
                };
                match request {
                    BatchRequest::Select {
                        token,
                        item,
                        remaining,
                    } if token.is_some() == state.remaining.is_none() => {
                        let accepted = state.select(operation, item, remaining)?;
                        if let Err(error) = state.prepare(&binding.root) {
                            binding.revoked.store(true, Ordering::Release);
                            return Err(error);
                        }
                        Ok(accepted)
                    }
                    BatchRequest::CreateDirectory => {
                        state.create_directory(&binding.root, operation)
                    }
                    BatchRequest::Step(step) => state.step(&binding.root, batch, operation, step),
                    _ => Err("Stale transfer".into()),
                }
            });
            if binding.revoked.load(Ordering::Acquire) && state.recovery.is_none() {
                *state = State::default();
            }
            drop(state);
            send(result);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn workspace_files_transfer_batch_browsing_does_not_grant_or_revoke_access() {
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let (other, _rx2) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let a = Target {
            space: "A".into(),
            pane: crate::layout::PaneId::from_raw(7),
            runtime: runtime.runtime_identity(),
        };
        let b = Target {
            space: "B".into(),
            runtime: other.runtime_identity(),
            ..a.clone()
        };
        let mut roots = Roots::default();
        let path = std::env::temp_dir();
        roots
            .select(a.clone(), Some(path.clone()), &Action::Context)
            .unwrap();
        let token = roots.token;
        let mut batches = Batches::default();
        let replacement = Target {
            runtime: other.runtime_identity(),
            ..a.clone()
        };
        assert!(batches.open(&mut roots, replacement, token, 1).is_err());
        batches.open(&mut roots, a.clone(), token, 1).unwrap();
        let grant = batches.grant.as_ref().unwrap().binding.clone();
        roots
            .select(b.clone(), Some(path.clone()), &Action::Context)
            .unwrap();
        assert!(batches.open(&mut roots, b, token, 2).is_err());
        let roots = Mutex::new(roots);
        grant.check(&roots, Some(path.clone())).unwrap();
        roots
            .lock()
            .unwrap()
            .select(a.clone(), Some(path.join("changed")), &Action::Context)
            .unwrap();
        // Seeing the original path again must not resurrect a revoked grant.
        assert!(grant.check(&roots, Some(path.clone())).is_err());
        let mut roots = roots.into_inner().unwrap();
        roots
            .select(a.clone(), Some(path.clone()), &Action::Context)
            .unwrap();
        let token = roots.token;
        batches.release(1);
        batches.open(&mut roots, a.clone(), token, 2).unwrap();
        batches.release(1);
        let grant = batches.grant.as_ref().unwrap().binding.clone();
        batches.release(2);
        assert!(batches.grant.is_none());
        assert!(batches.open(&mut roots, a, token, 2).is_err());
        assert!(grant.check(&Mutex::new(roots), Some(path)).is_err());
    }

    #[test]
    fn workspace_files_transfer_batch_enforces_order_direction_size_and_single_use() {
        let root = std::env::temp_dir().join(format!("herdr-batch-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a"), b"ab").unwrap();
        std::fs::write(root.join("b"), b"").unwrap();
        let mut state = State::default();
        let next = BatchItem::File("b".into(), 0);
        state
            .select(1, BatchItem::File("a".into(), 1), next.commit(2, [0; 32]))
            .unwrap();
        let download = |path: &str| Transfer::Download { path: path.into() };
        assert!(state.step(&root, 7, 1, download("b")).is_err());
        assert!(state
            .step(
                &root,
                7,
                1,
                Transfer::Upload {
                    path: "a".into(),
                    size: 0
                }
            )
            .is_err());
        assert!(state.step(&root, 7, 1, download("a")).is_err());
        assert!(state
            .step(&root, 7, 1, Transfer::Read { offset: 0 })
            .is_err());
        for wrong in [
            BatchItem::Download("b".into()),
            BatchItem::File("b".into(), 9),
            BatchItem::File("c".into(), 0),
            BatchItem::Upload("b".into()),
            BatchItem::Directory("b".into()),
        ] {
            assert!(state.select(2, wrong, [0; 32]).is_err());
        }
        assert!(state
            .select(2, BatchItem::File("b".into(), 0), [1; 32])
            .is_err());
        state.select(2, next, [0; 32]).unwrap();
        assert!(state.step(&root, 7, 1, Transfer::Cancel).is_err());
        assert!(matches!(
            state.step(&root, 7, 2, download("b")),
            Ok(Payload::Transfer(Receipt::Ready { size: 0 }))
        ));
        assert!(state.step(&root, 7, 2, download("b")).is_err());
        assert!(matches!(
            state.step(&root, 7, 2, Transfer::Finish { offset: 0 }),
            Ok(Payload::Transfer(Receipt::Finished))
        ));
        assert!(state
            .step(&root, 7, 2, Transfer::Finish { offset: 0 })
            .is_err());
        assert!(state
            .select(3, BatchItem::Download("c".into()), [0; 32])
            .is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod upload_tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use sha2::{Digest, Sha256};

    #[test]
    fn workspace_files_transfer_upload_tree_checks_parent_size_and_digest_before_publish() {
        if !fs::CAN_RECEIVE {
            return;
        }
        let root = std::env::temp_dir().join(format!("herdr-upload-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = "目录 a/file".to_owned();
        let digest: Commitment = Sha256::digest(b"ok").into();
        let file = || BatchItem::UploadFile(path.clone(), 2, digest);
        let dir = || BatchItem::UploadDirectory("目录 a".into());
        for bytes in [b"no", b"ok"] {
            let mut state = State::default();
            state.select(1, dir(), file().commit(2, [0; 32])).unwrap();
            state.prepare(&root).unwrap();
            assert!(!root.join("目录 a").exists());
            assert!(state.create_directory(&root, 2).is_err());
            state.create_directory(&root, 1).unwrap();
            assert!(root.join("目录 a").is_dir());
            assert!(state.create_directory(&root, 1).is_err());
            for wrong in [
                BatchItem::UploadFile(path.clone(), 2, [0; 32]),
                BatchItem::UploadFile("other".into(), 2, digest),
                BatchItem::UploadFile(path.clone(), 1, digest),
                BatchItem::Upload(path.clone()),
            ] {
                assert!(state.select(2, wrong, [0; 32]).is_err());
            }
            state.select(2, file(), [0; 32]).unwrap();
            state.prepare(&root).unwrap();
            let open = |size| Transfer::Upload {
                path: path.clone(),
                size,
            };
            assert!(state.step(&root, 1, 2, open(3)).is_err());
            state.step(&root, 1, 2, open(2)).unwrap();
            state
                .step(
                    &root,
                    1,
                    2,
                    Transfer::Write {
                        offset: 0,
                        bytes: STANDARD.encode(bytes),
                    },
                )
                .unwrap();
            let result = state.step(&root, 1, 2, Transfer::Finish { offset: 2 });
            if bytes == b"no" {
                assert!(result.is_err());
                assert!(!root.join(&path).exists());
                std::fs::remove_dir(root.join("目录 a")).unwrap();
            } else {
                result.unwrap();
                assert_eq!(std::fs::read(root.join(&path)).unwrap(), b"ok");
            }
        }
        let mut cancelled = State::default();
        cancelled
            .select(1, BatchItem::UploadDirectory("cancel".into()), [0; 32])
            .unwrap();
        cancelled.prepare(&root).unwrap();
        cancelled.step(&root, 1, 1, Transfer::Cancel).unwrap();
        assert!(cancelled.create_directory(&root, 1).is_err());
        assert!(!root.join("cancel").exists());

        let mut conflict = State::default();
        conflict.select(1, dir(), [0; 32]).unwrap();
        conflict.prepare(&root).unwrap();
        assert!(conflict.create_directory(&root, 1).is_err());
        assert_eq!(std::fs::read(root.join(path)).unwrap(), b"ok");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod matrix;
