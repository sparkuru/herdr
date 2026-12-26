//! One blocking worker per client. Each chunk is consumed before the next
//! request is issued, independently of the browser's single-flight lane.
pub(in crate::client) mod upload;
use super::ownership::{destination, Claim};
use super::{next_id, ClientShellState, EndpointRegistry, EndpointSendOutcome, FileConnection};
use crate::client::endpoint::ClientEndpointId;
use crate::client::remote_browser::TransferAction;
use crate::platform::workspace_files::PendingFile;
use crate::protocol::{
    files::{self, Action, BatchRequest, Payload, Receipt, Reply, Request, Transfer, CHUNK},
    ClientMessage,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    io::{self, Read, Write},
    path::Path,
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};

pub(super) static READY: tokio::sync::Notify = tokio::sync::Notify::const_new();
static WORKER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
const TIMEOUT: Duration = Duration::from_secs(20);

struct Step {
    request: Transfer,
    offset: u64,
    size: u64,
}

enum Event {
    Next(Step),
    Done(io::Result<()>),
}

pub(super) fn rate_limit() -> Option<u64> {
    std::env::var("HERDR_TRANSFER_KIB_PER_SECOND")
        .ok()?
        .parse::<u64>()
        .ok()
        .filter(|rate| *rate >= 8)
        .map(|rate| rate.saturating_mul(1024))
}

struct Worker {
    events: SyncSender<Event>,
    replies: Receiver<Receipt>,
}

fn invalid() -> io::Error {
    io::Error::other("Invalid transfer response")
}

pub(super) fn local_path(value: &str) -> io::Result<(&Path, &Path)> {
    let path = Path::new(value);
    if !path.is_absolute() || value.chars().any(char::is_control) || path.file_name().is_none() {
        return Err(io::Error::other("Choose an absolute local file path"));
    }
    // Keep the drive or UNC share with the root. All remaining components
    // must pass through the platform's no-follow walker, including on Linux.
    let root = path.ancestors().last().ok_or(io::ErrorKind::InvalidInput)?;
    let relative = path
        .strip_prefix(root)
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    if !relative
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((root, relative))
}

impl Worker {
    fn emit(&self, event: Event) -> io::Result<()> {
        self.events
            .send(event)
            .map_err(|_| io::Error::other("Transfer stopped"))?;
        READY.notify_one();
        Ok(())
    }

    fn step(&self, request: Transfer, offset: u64, size: u64) -> io::Result<Receipt> {
        self.emit(Event::Next(Step {
            request,
            offset,
            size,
        }))?;
        self.replies
            .recv()
            .map_err(|_| io::Error::other("Transfer stopped"))
    }

    fn throttle(&self, since: Instant, offset: u64, rate: Option<u64>) -> io::Result<()> {
        if let Some(rate) = rate {
            let target = Duration::from_secs_f64(offset as f64 / rate as f64);
            let wait = target.saturating_sub(since.elapsed());
            if !wait.is_zero()
                && !matches!(
                    self.replies.recv_timeout(wait),
                    Err(mpsc::RecvTimeoutError::Timeout)
                )
            {
                return Err(io::Error::other("Transfer stopped"));
            }
        }
        Ok(())
    }

    fn finish(&self, size: u64) -> io::Result<()> {
        match self.step(Transfer::Finish { offset: size }, size, size)? {
            Receipt::Finished => Ok(()),
            _ => Err(invalid()),
        }
    }

    #[cfg(test)]
    fn run(&self, action: TransferAction) -> io::Result<()> {
        self.run_reviewed(action, None)
    }

    fn run_reviewed(
        &self,
        action: TransferAction,
        reviewed: Option<upload::Source>,
    ) -> io::Result<()> {
        let stage = matches!(action, TransferAction::Stage { .. });
        let action = match action {
            TransferAction::Stage { local } => TransferAction::Upload {
                directory: String::new(),
                local,
            },
            TransferAction::BatchDownload {
                remote,
                root,
                relative,
                dir,
            } => {
                if !crate::remote_files::valid(&relative)
                    || !crate::remote_files::valid(&remote)
                    || root.chars().any(char::is_control)
                {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                let root = Path::new(&root);
                let relative = Path::new(&relative);
                let directory = if dir {
                    relative
                } else {
                    relative.parent().ok_or(io::ErrorKind::InvalidInput)?
                };
                crate::platform::workspace_files::download_directory(root, directory)?;
                if dir {
                    return Ok(());
                }
                TransferAction::Download {
                    remote,
                    local: root
                        .join(relative)
                        .into_os_string()
                        .into_string()
                        .map_err(|_| io::ErrorKind::InvalidInput)?,
                }
            }
            other => other,
        };
        let rate = rate_limit();
        let since = Instant::now();
        match action {
            TransferAction::Download { remote, local } => {
                let (root, relative) = local_path(&local)?;
                let mut dest = PendingFile::create(root, relative)?;
                let Receipt::Ready { size } =
                    self.step(Transfer::Download { path: remote }, 0, 0)?
                else {
                    return Err(invalid());
                };
                let mut offset = 0;
                while offset < size {
                    let Receipt::Chunk {
                        offset: received,
                        bytes,
                    } = self.step(Transfer::Read { offset }, offset, size)?
                    else {
                        return Err(invalid());
                    };
                    if received != offset || bytes.len() > CHUNK.div_ceil(3) * 4 {
                        return Err(invalid());
                    }
                    let bytes = STANDARD.decode(bytes).map_err(|_| invalid())?;
                    if bytes.len() as u64 != (size - offset).min(CHUNK as u64) {
                        return Err(invalid());
                    }
                    dest.file.write_all(&bytes)?;
                    offset += bytes.len() as u64;
                    self.throttle(since, offset, rate)?;
                }
                self.finish(size)?;
                dest.commit()
            }
            TransferAction::Upload { directory, local } => {
                let (root, path) = local_path(&local)?;
                if let Some(entry) = &reviewed {
                    if destination(&directory, &local).as_ref() != Some(&entry.path) {
                        return Err(upload::changed());
                    }
                    if entry.directory {
                        entry.check(&local)?;
                        return self.finish(0);
                    }
                }
                let source_error = |err: io::Error| {
                    if err.kind() == io::ErrorKind::NotFound {
                        io::Error::new(err.kind(), "Local source not found")
                    } else {
                        io::Error::new(err.kind(), format!("Local source · {err}"))
                    }
                };
                let mut source =
                    crate::platform::workspace_files::read(root, path).map_err(source_error)?;
                let metadata = source.metadata()?;
                if !metadata.is_file() {
                    return Err(io::Error::other("Expected a regular file"));
                }
                let size = metadata.len();
                let modified = metadata.modified().ok();
                let unchanged = || {
                    crate::platform::workspace_files::same_staged_file(&source, Path::new(&local))
                };
                if let Some(entry) = &reviewed {
                    entry.check(&local)?;
                    if entry.size != size || !unchanged() {
                        return Err(upload::changed());
                    }
                }
                let path = destination(&directory, &local).ok_or(io::ErrorKind::InvalidInput)?;
                if !crate::remote_files::valid(&path) {
                    return Err(io::Error::other("Unsupported destination path"));
                }
                let step = if stage {
                    Transfer::Stage { name: path, size }
                } else {
                    Transfer::Upload { path, size }
                };
                if !matches!(self.step(step, 0, size)?, Receipt::Ready { size: n } if n == size) {
                    return Err(invalid());
                }
                let mut offset = 0;
                let mut buffer = [0; CHUNK];
                while offset < size {
                    let count = (size - offset).min(CHUNK as u64) as usize;
                    source.read_exact(&mut buffer[..count])?;
                    if let Some(entry) = &reviewed {
                        entry.check_chunk(offset, &buffer[..count])?;
                    }
                    self.throttle(since, offset + count as u64, rate)?;
                    let request = Transfer::Write {
                        offset,
                        bytes: STANDARD.encode(&buffer[..count]),
                    };
                    let next = offset + count as u64;
                    if !matches!(self.step(request, offset, size)?, Receipt::Written { offset: n } if n == next)
                    {
                        return Err(invalid());
                    }
                    offset = next;
                }
                let after = source.metadata()?;
                if after.len() != size
                    || after.modified().ok() != modified
                    || !crate::platform::workspace_files::same_staged_file(
                        &source,
                        Path::new(&local),
                    )
                {
                    return Err(upload::changed());
                }
                if let Some(entry) = &reviewed {
                    entry.check(&local)?;
                }
                if stage {
                    return match self.step(Transfer::Finish { offset: size }, size, size)? {
                        Receipt::Staged { .. } => Ok(()),
                        _ => Err(invalid()),
                    };
                }
                self.finish(size)
            }
            TransferAction::Cancel
            | TransferAction::Stage { .. }
            | TransferAction::BatchDownload { .. } => Err(io::Error::other("Transfer stopped")),
        }
    }
}

pub(super) fn dispatch(
    endpoints: &mut EndpointRegistry,
    identity: &(u64, String),
    action: Action,
) -> Option<u64> {
    if !endpoints.accepts(&ClientEndpointId::Local, identity.0) {
        return None;
    }
    let request = Request {
        boot: identity.1.clone(),
        id: next_id(),
        action,
    };
    let data = serde_json::to_string(&request).ok()?;
    if data.len() > files::REQUEST_LIMIT {
        return None;
    }
    let message = ClientMessage::EndpointControl {
        kind: files::REQUEST.into(),
        data,
    };
    (endpoints.send_to(&ClientEndpointId::Local, &message) == EndpointSendOutcome::Sent)
        .then_some(request.id)
}

pub(super) struct Active {
    batch: Option<u64>,
    directory: bool,
    gate: Option<SyncSender<()>>,
    identity: (u64, String),
    token: u64,
    operation: u64,
    upload: bool,
    stage: bool,
    saved: bool,
    retry: bool,
    staged_path: Option<String>,
    sample_time: Instant,
    sample_offset: u64,
    events: Receiver<Event>,
    replies: Option<SyncSender<Receipt>>,
    pending: Option<u64>,
    reply: Option<Result<Payload, String>>,
    pub(super) deadline: Instant,
    progress_at: Instant,
    started: bool,
    finishing: bool,
    uncertain: bool,
    cancelling: Option<String>,
}

impl Active {
    fn start(
        action: TransferAction,
        identity: (u64, String),
        token: u64,
        mut claim: Option<Claim>,
        endpoints: &mut EndpointRegistry,
        now: Instant,
    ) -> io::Result<Self> {
        let permit = WORKER
            .try_acquire()
            .map_err(|_| io::Error::other("Transfer worker busy"))?;
        let stage = matches!(action, TransferAction::Stage { .. });
        let upload = stage || matches!(action, TransferAction::Upload { .. });
        let (events, rx) = mpsc::sync_channel(1);
        let (tx, replies) = mpsc::sync_channel(1);
        let (gate, approved) = mpsc::sync_channel(1);
        let reviewed = claim.as_mut().and_then(|c| c.source.take());
        let directory = reviewed.as_ref().is_some_and(|entry| entry.directory);
        let batch = claim.as_ref().map(|c| c.batch);
        let operation = claim.as_ref().map_or_else(next_id, |c| c.operation);
        std::thread::Builder::new()
            .name("files-transfer".into())
            .spawn(move || {
                // Even empty directory creation waits for the scoped approval.
                if batch.is_some() && approved.recv().is_err() {
                    return;
                }
                let worker = Worker { events, replies };
                let result = worker.run_reviewed(action, reviewed);
                drop(permit);
                let _ = worker.emit(Event::Done(result));
            })?;
        let pending = if let Some(claim) = claim {
            let action = Action::Batch {
                batch: claim.batch,
                operation,
                request: claim.request,
            };
            Some(
                dispatch(endpoints, &identity, action)
                    .ok_or_else(|| io::Error::other("Transfer approval unavailable"))?,
            )
        } else {
            None
        };
        Ok(Self {
            batch,
            directory,
            gate: batch.map(|_| gate),
            identity,
            token,
            operation,
            upload,
            stage,
            saved: false,
            retry: true,
            staged_path: None,
            sample_time: now,
            sample_offset: 0,
            events: rx,
            replies: Some(tx),
            pending,
            reply: None,
            deadline: now + TIMEOUT,
            progress_at: now,
            started: false,
            finishing: false,
            uncertain: false,
            cancelling: None,
        })
    }

    pub(super) fn expects(&self, generation: u64, id: u64) -> bool {
        generation == self.identity.0 && self.pending == Some(id)
    }

    pub(super) fn receive(&mut self, reply: Reply) {
        self.pending = None;
        self.reply = Some(reply.result);
    }

    fn send(&mut self, endpoints: &mut EndpointRegistry, step: Transfer) -> bool {
        let action = match self.batch {
            Some(batch) => Action::Batch {
                batch,
                operation: self.operation,
                request: if self.directory && matches!(step, Transfer::Finish { offset: 0 }) {
                    BatchRequest::CreateDirectory
                } else {
                    BatchRequest::Step(step)
                },
            },
            None => Action::Transfer {
                token: self.token,
                operation: self.operation,
                step,
            },
        };
        self.pending = dispatch(endpoints, &self.identity, action);
        self.started |= self.pending.is_some();
        self.pending.is_some()
    }

    // A Finish already sent can have committed even if Cancel is acknowledged.
    fn stop(
        &mut self,
        endpoints: &mut EndpointRegistry,
        reason: String,
        now: Instant,
    ) -> Option<String> {
        self.replies = None;
        self.reply = None;
        if !self.started {
            return Some(reason);
        }
        self.uncertain = self.finishing;
        self.retry &= !self.finishing;
        let reason = if self.finishing {
            "Result unknown · check destination".into()
        } else {
            reason
        };
        if !self.send(endpoints, Transfer::Cancel) {
            self.retry = false;
            self.uncertain = true;
            return Some(format!("{reason} · cleanup unknown"));
        }
        self.cancelling = Some(reason);
        self.deadline = now + Duration::from_secs(4);
        None
    }

    fn poll(
        &mut self,
        endpoints: &mut EndpointRegistry,
        now: Instant,
        browser: &mut super::RemoteBrowser,
    ) -> Option<String> {
        if let Some(reason) = &self.cancelling {
            return match self.reply.take() {
                Some(Ok(Payload::Transfer(Receipt::Cancelled))) => Some(reason.clone()),
                None if now < self.deadline => None,
                _ => {
                    self.retry = false;
                    self.uncertain = true;
                    Some(format!("{reason} · cleanup unknown"))
                }
            };
        }
        if self.gate.is_some() {
            if now >= self.deadline {
                browser.stop_batch();
                return Some("Transfer approval timed out".into());
            }
            let reply = self.reply.take()?;
            let gate = self.gate.take()?;
            if !matches!(reply, Ok(Payload::BatchAccepted)) || gate.send(()).is_err() {
                browser.stop_batch();
                self.retry = false;
                return Some(
                    reply
                        .err()
                        .unwrap_or_else(|| "Transfer approval rejected".into()),
                );
            }
            self.deadline = now + TIMEOUT;
        }
        if let Some(reply) = self.reply.take() {
            match reply {
                Ok(Payload::Transfer(receipt)) => {
                    if let Receipt::Staged { path } = &receipt {
                        if !self.stage
                            || !self.finishing
                            || path.is_empty()
                            || path.len() > 8192
                            || path.chars().any(char::is_control)
                        {
                            return self.stop(endpoints, invalid().to_string(), now);
                        }
                        self.staged_path = Some(path.clone());
                    }
                    if self
                        .replies
                        .as_ref()
                        .is_none_or(|tx| tx.try_send(receipt).is_err())
                    {
                        return self.stop(endpoints, "Worker stopped".into(), now);
                    }
                    self.deadline = now + TIMEOUT;
                }
                Err(error) => {
                    self.finishing = false;
                    return self.stop(endpoints, format!("Remote · {error}"), now);
                }
                _ => return self.stop(endpoints, invalid().to_string(), now),
            }
        }
        if now >= self.deadline {
            return self.stop(endpoints, "Transfer timed out".into(), now);
        }
        if self.pending.is_some() {
            return None;
        }
        let step = match self.events.try_recv() {
            Ok(Event::Next(step)) => step,
            Ok(Event::Done(Ok(()))) => {
                self.saved = true;
                self.retry = false;
                return Some(
                    if self.stage {
                        "Staged · expires in 1h"
                    } else if self.upload {
                        "Upload complete"
                    } else {
                        "Download complete"
                    }
                    .into(),
                );
            }
            Ok(Event::Done(Err(e))) => {
                if !self.upload && e.kind() == io::ErrorKind::AlreadyExists {
                    self.retry = false;
                    return Some("Skipped: destination already exists".into());
                }
                if !self.upload && self.finishing {
                    return Some(e.to_string());
                }
                return self.stop(endpoints, e.to_string(), now);
            }
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => {
                return self.stop(endpoints, "Worker stopped".into(), now)
            }
        };
        if matches!(
            step.request,
            Transfer::Upload { .. } | Transfer::Stage { .. }
        ) && !browser.reserve_upload(step.size)
        {
            return self.stop(endpoints, "Batch exceeds 256 MiB".into(), now);
        }
        // Sample acknowledged bytes. A download's opening request has no size yet.
        // Always publish the final size, including for sub-150 ms transfers.
        if !matches!(step.request, Transfer::Download { .. })
            && (now >= self.progress_at || matches!(step.request, Transfer::Finish { .. }))
        {
            let elapsed = now
                .saturating_duration_since(self.sample_time)
                .as_secs_f64();
            let speed = step.offset.saturating_sub(self.sample_offset) as f64 / elapsed.max(0.001);
            browser.transfer_progress(step.offset, step.size, speed);
            self.sample_time = now;
            self.sample_offset = step.offset;
            self.progress_at = now + Duration::from_millis(150);
        }
        self.finishing = matches!(step.request, Transfer::Finish { .. });
        if !self.send(endpoints, step.request) {
            return self.stop(endpoints, "Transfer connection lost".into(), now);
        }
        self.deadline = now + TIMEOUT;
        None
    }
}

impl FileConnection {
    pub(super) fn drive_transfer(
        &mut self,
        endpoints: &mut EndpointRegistry,
        shell: &ClientShellState,
        download: bool,
        upload: bool,
        now: Instant,
    ) {
        if self.drive_recovery(endpoints, download, upload, now) {
            return;
        }
        let background = self.ownership.background();
        let action = if let Some(view) = background {
            if self.browser.take_transfer_action().is_some() {
                self.browser.stop_batch();
                self.browser.path_notice("Transfer busy in another pane");
            }
            view.take_transfer_action()
        } else {
            self.browser.take_transfer_action()
        };
        let revoked = self.ownership.batch.as_ref().is_some_and(|b| {
            b.revoked
                || (b.tree && !self.ownership.tree)
                || !self.ownership.supported
                || if b.upload { !upload } else { !download }
        });
        let Some(mut active) = self.transfer.take() else {
            let Some(action) = action else { return };
            let continuing = self.ownership.batch.is_some();
            let browser = self.ownership.background().unwrap_or(&mut self.browser);
            if revoked || matches!(action, TransferAction::Cancel) {
                browser.stop_batch();
                browser.path_notice(if revoked {
                    "Transfer target changed"
                } else {
                    "Cancelled"
                });
                self.release_batch(endpoints);
                return;
            }
            if !continuing {
                let stage = matches!(action, TransferAction::Stage { .. });
                let supported = match action {
                    TransferAction::Download { .. } | TransferAction::BatchDownload { .. } => {
                        download
                    }
                    TransferAction::Upload { .. } => upload,
                    TransferAction::Stage { .. } => browser.stage_supported(),
                    TransferAction::Cancel => return,
                };
                let background_download = browser.approved_batch()
                    && matches!(action, TransferAction::BatchDownload { .. });
                if !supported
                    || self.token.is_none()
                    || self.identity.is_none()
                    || (!shell.dock_is_focused() && !browser.approved_batch())
                    || (!browser.visible() && !background_download)
                {
                    browser.stop_batch();
                    browser.path_notice("Transfer unavailable");
                    return;
                }
                if self.ownership.supported && !stage {
                    if self
                        .ownership
                        .approve(self.token, &action, &self.browser)
                        .is_none()
                    {
                        self.browser.stop_batch();
                        self.browser.path_notice("Transfer source unavailable");
                        return;
                    }
                    self.browser.own_transfers(true);
                    if self.start_recovery(&action, now) {
                        return;
                    }
                }
            }
            let Some(identity) = self.identity.clone() else {
                return;
            };
            let claim = self.ownership.batch.as_mut().and_then(|b| b.claim(&action));
            let scoped = self.ownership.batch.is_some();
            let token = self
                .ownership
                .batch
                .as_ref()
                .map(|b| b.token)
                .or(self.token);
            let browser = self.ownership.background().unwrap_or(&mut self.browser);
            browser.begin_transfer(action.clone());
            let started = match token {
                Some(token) if !scoped || claim.is_some() => {
                    Active::start(action, identity, token, claim, endpoints, now)
                }
                _ => Err(io::Error::other("Transfer approval changed")),
            };
            match started {
                Ok(active) => self.transfer = Some(active),
                Err(error) => {
                    if scoped {
                        browser.stop_batch();
                    }
                    if browser.end_transfer(error.to_string(), false, true, None) {
                        READY.notify_one();
                    } else {
                        self.release_batch(endpoints);
                    }
                }
            }
            return;
        };
        let changed = self.identity.as_ref() != Some(&active.identity)
            || if let Some(id) = active.batch {
                revoked || self.ownership.batch.as_ref().is_none_or(|b| b.id != id)
            } else {
                self.token != Some(active.token)
                    || self.browser.pinned() != self.pinned
                    || if active.stage {
                        !self.browser.stage_supported()
                    } else if active.upload {
                        !upload
                    } else {
                        !download
                    }
            };
        let browser = self.ownership.background().unwrap_or(&mut self.browser);
        let outcome = if active.cancelling.is_none()
            && (changed || matches!(action, Some(TransferAction::Cancel)))
        {
            browser.stop_batch();
            active.retry = false;
            active.stop(
                endpoints,
                if changed && active.batch.is_none() && !active.stage {
                    "Transfer stopped · server requires original focus"
                } else if changed {
                    "Transfer target changed"
                } else {
                    "Cancelled"
                }
                .into(),
                now,
            )
        } else {
            active.poll(endpoints, now, browser)
        };
        if let Some(message) = outcome {
            if active.saved && active.upload && !active.stage && !changed {
                browser.refresh_uploaded_root();
            }
            if active.directory && !active.saved {
                // No descendant may fall through to an existing or substituted folder.
                browser.stop_batch();
            }
            if active.uncertain {
                active.retry = false;
                browser.stop_batch();
            }
            let staged = active
                .staged_path
                .filter(|_| active.saved)
                .map(|path| (active.operation, path));
            if browser.end_transfer(message, active.saved, active.retry, staged) {
                READY.notify_one();
            } else {
                self.release_batch(endpoints);
            }
        } else {
            if active.cancelling.is_some() {
                browser.set_transfer_status(Some("Cancelling…".into()));
            }
            self.transfer = Some(active);
        }
    }

    // Retire before switching generation. A temporarily unavailable endpoint
    // can still have a live server grant, so release using the old identity.
    pub(super) fn retire_transfers(&mut self, endpoints: &mut EndpointRegistry) {
        if self.recovery.detach() {
            self.ownership = Default::default();
            return;
        }
        if let Some(mut active) = self.transfer.take() {
            self.transfer_interruption = Some(if active.finishing {
                "Transfer result unknown · check destination"
            } else {
                "Transfer stopped · connection changed"
            });
            if active.batch.is_none() && active.started && active.cancelling.is_none() {
                let _ = active.send(endpoints, Transfer::Cancel);
            }
        } else if self.ownership.batch.is_some() {
            self.transfer_interruption = Some("Transfer stopped · connection changed");
        }
        self.release_batch(endpoints);
        self.ownership = Default::default();
    }

    pub(super) fn release_batch(&mut self, endpoints: &mut EndpointRegistry) {
        self.ownership
            .background()
            .unwrap_or(&mut self.browser)
            .own_transfers(false);
        if let (Some(batch), Some(identity)) = (self.ownership.batch.take(), &self.identity) {
            let _ = dispatch(
                endpoints,
                identity,
                Action::Batch {
                    batch: batch.id,
                    operation: 0,
                    request: BatchRequest::Release,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "herdr-transfer-{}-{}",
                std::process::id(),
                next_id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn run(
        action: TransferAction,
        mut respond: impl FnMut(Transfer) -> Option<Receipt>,
    ) -> io::Result<()> {
        let (events, rx) = mpsc::sync_channel(1);
        let (tx, replies) = mpsc::sync_channel(1);
        let worker = Worker { events, replies };
        let handle = std::thread::spawn(move || worker.run(action));
        while let Ok(Event::Next(step)) = rx.recv_timeout(Duration::from_secs(5)) {
            let Some(reply) = respond(step.request) else {
                break;
            };
            tx.send(reply).unwrap();
        }
        drop(tx);
        drop(rx);
        handle.join().unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn remote_workspace_transfer_keeps_local_drive_and_unc_roots() {
        for root in [r"C:\", r"\\?\C:\", r"\\host\share\", r"\\?\UNC\host\share\"] {
            let full = format!(r"{root}dir\file");
            let (anchor, tail) = local_path(&full).unwrap();
            assert_eq!(anchor, Path::new(root));
            assert_eq!(tail, Path::new(r"dir\file"));
        }
        for bad in [r"C:file", r"\file", r"C:\..\file"] {
            assert!(local_path(bad).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn remote_workspace_transfer_refuses_linked_upload_ancestors_before_sending() {
        let root = Fixture::new();
        let outside = Fixture::new();
        fs::write(outside.0.join("secret"), b"private").unwrap();
        std::os::unix::fs::symlink(&outside.0, root.0.join("link")).unwrap();
        let local = root.0.join("link/secret").to_str().unwrap().to_owned();
        for action in [
            TransferAction::Stage {
                local: local.clone(),
            },
            TransferAction::Upload {
                directory: String::new(),
                local,
            },
        ] {
            assert!(run(action, |_| panic!("unexpected transfer")).is_err());
        }
    }

    #[test]
    fn remote_workspace_transfer_upload_requires_ordered_receipts() {
        let tmp = Fixture::new();
        let path = tmp.0.join("二进制 file");
        let data: Vec<u8> = (0..70003).map(|n| n as u8).collect();
        fs::write(&path, &data).unwrap();
        let upload = || TransferAction::Upload {
            directory: "nested".into(),
            local: path.to_str().unwrap().into(),
        };
        let mut received = Vec::new();
        run(upload(), |step| {
            Some(match step {
                Transfer::Upload { path, size } => {
                    assert_eq!(path, "nested/二进制 file");
                    assert_eq!(size, data.len() as u64);
                    Receipt::Ready { size }
                }
                Transfer::Write { offset, bytes } => {
                    assert_eq!(offset, received.len() as u64);
                    let chunk = STANDARD.decode(bytes).unwrap();
                    assert!(chunk.len() <= CHUNK);
                    received.extend(chunk);
                    Receipt::Written {
                        offset: received.len() as u64,
                    }
                }
                Transfer::Finish { offset } => {
                    assert_eq!(offset, data.len() as u64);
                    Receipt::Finished
                }
                _ => panic!("unexpected upload step"),
            })
        })
        .unwrap();
        assert_eq!(received, data);
        assert!(run(upload(), |step| Some(match step {
            Transfer::Upload { size, .. } => Receipt::Ready { size },
            Transfer::Write { .. } => Receipt::Written { offset: 1 },
            _ => panic!("a bad receipt must stop the upload"),
        }))
        .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn remote_workspace_transfer_batch_download_preserves_empty_dirs_and_rejects_links() {
        if !crate::platform::workspace_files::CAN_RECEIVE {
            return;
        }
        let tmp = Fixture::new();
        let action = |relative: &str, dir| TransferAction::BatchDownload {
            remote: "nested/source".into(),
            root: tmp.0.to_str().unwrap().into(),
            relative: relative.into(),
            dir,
        };
        run(action("folder/empty", true), |_| panic!()).unwrap();
        assert!(tmp.0.join("folder/empty").is_dir());
        let outside = Fixture::new();
        std::os::unix::fs::symlink(&outside.0, tmp.0.join("folder/link")).unwrap();
        for path in ["folder/link/child", "../child", "/child"] {
            assert!(run(action(path, true), |_| panic!()).is_err());
        }
        assert!(!outside.0.join("child").exists());
        let file = || action("folder/sub/file", false);
        run(file(), |step| {
            Some(match step {
                Transfer::Download { path } if path == "nested/source" => {
                    Receipt::Ready { size: 1 }
                }
                Transfer::Read { offset: 0 } => Receipt::Chunk {
                    offset: 0,
                    bytes: STANDARD.encode([42]),
                },
                Transfer::Finish { offset: 1 } => Receipt::Finished,
                _ => panic!("unexpected download step"),
            })
        })
        .unwrap();
        assert_eq!(
            run(file(), |_| panic!()).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(tmp.0.join("folder/sub/file")).unwrap(), [42]);
    }

    #[test]
    fn remote_workspace_transfer_download_requires_finish_and_never_overwrites() {
        if !crate::platform::workspace_files::CAN_RECEIVE {
            return;
        }
        let tmp = Fixture::new();
        let path = tmp.0.join("download");
        let download = || TransferAction::Download {
            remote: "source".into(),
            local: path.to_str().unwrap().into(),
        };
        for invalid in [
            None,
            Some(Receipt::Chunk {
                offset: 1,
                bytes: STANDARD.encode([42]),
            }),
        ] {
            let mut invalid = invalid;
            assert!(run(download(), |step| match step {
                Transfer::Download { .. } => Some(Receipt::Ready { size: 1 }),
                Transfer::Read { .. } => invalid.take(),
                _ => panic!("unexpected finish"),
            })
            .is_err());
            assert!(!path.exists());
        }
        run(download(), |step| {
            Some(match step {
                Transfer::Download { .. } => Receipt::Ready { size: 0 },
                Transfer::Finish { offset: 0 } => Receipt::Finished,
                _ => panic!("empty files must go directly to finish"),
            })
        })
        .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        fs::remove_file(&path).unwrap();
        let data = vec![0xab; 70003];
        run(download(), |step| {
            Some(match step {
                Transfer::Download { .. } => Receipt::Ready {
                    size: data.len() as u64,
                },
                Transfer::Read { offset } => {
                    let start = offset as usize;
                    let end = (start + CHUNK).min(data.len());
                    Receipt::Chunk {
                        offset,
                        bytes: STANDARD.encode(&data[start..end]),
                    }
                }
                Transfer::Finish { offset } => {
                    assert_eq!(offset, data.len() as u64);
                    assert!(!path.exists());
                    Receipt::Finished
                }
                _ => panic!("unexpected download step"),
            })
        })
        .unwrap();
        assert!(run(download(), |_| panic!(
            "existing file should be detected locally"
        ))
        .is_err());
        assert_eq!(fs::read(path).unwrap(), data);
    }
}

#[cfg(test)]
mod ownership_tests;

#[cfg(test)]
mod matrix;
