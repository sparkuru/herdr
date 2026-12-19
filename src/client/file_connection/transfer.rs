//! One blocking worker per client. Each chunk is consumed before the next
//! request is issued, independently of the browser's single-flight lane.
use super::{next_id, ClientShellState, EndpointRegistry, EndpointSendOutcome, FileConnection};
use crate::client::endpoint::ClientEndpointId;
use crate::client::remote_browser::TransferAction;
use crate::platform::workspace_files::PendingFile;
use crate::protocol::{
    files::{self, Action, Payload, Receipt, Reply, Request, Transfer, CHUNK},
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

fn rate_limit() -> Option<u64> {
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

fn local_path(value: &str) -> io::Result<&Path> {
    let path = Path::new(value);
    if !path.is_absolute() || value.chars().any(char::is_control) || path.file_name().is_none() {
        return Err(io::Error::other("Choose an absolute local file path"));
    }
    Ok(path)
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

    fn run(&self, action: TransferAction) -> io::Result<()> {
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
                let path = local_path(&local)?;
                // Keep every parent component inside the no-follow walker.
                let relative = path
                    .strip_prefix("/")
                    .map_err(|_| io::ErrorKind::InvalidInput)?;
                let mut dest = PendingFile::create(Path::new("/"), relative)?;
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
                let path = local_path(&local)?;
                let source_error = |err: io::Error| {
                    if err.kind() == io::ErrorKind::NotFound {
                        io::Error::new(err.kind(), "Local source not found")
                    } else {
                        io::Error::new(err.kind(), format!("Local source · {err}"))
                    }
                };
                if !path.symlink_metadata().map_err(source_error)?.is_file() {
                    return Err(io::Error::other("Choose a regular file without links"));
                }
                let mut source = crate::platform::open_preview_file(path).map_err(source_error)?;
                let metadata = source.metadata()?;
                if !metadata.is_file() {
                    return Err(io::Error::other("Expected a regular file"));
                }
                let size = metadata.len();
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or(io::ErrorKind::InvalidInput)?;
                let path = if directory.is_empty() {
                    name.to_owned()
                } else {
                    format!("{directory}/{name}")
                };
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
                if source.metadata()?.len() != size {
                    return Err(io::Error::other("Upload source changed"));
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

pub(super) struct Active {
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
    cancelling: Option<String>,
}

impl Active {
    fn start(
        action: TransferAction,
        identity: (u64, String),
        token: u64,
        now: Instant,
    ) -> io::Result<Self> {
        let permit = WORKER
            .try_acquire()
            .map_err(|_| io::Error::other("Transfer worker busy"))?;
        let stage = matches!(action, TransferAction::Stage { .. });
        let upload = stage || matches!(action, TransferAction::Upload { .. });
        let (events, rx) = mpsc::sync_channel(1);
        let (tx, replies) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("files-transfer".into())
            .spawn(move || {
                let worker = Worker { events, replies };
                let result = worker.run(action);
                drop(permit);
                let _ = worker.emit(Event::Done(result));
            })?;
        Ok(Self {
            identity,
            token,
            operation: next_id(),
            upload,
            stage,
            saved: false,
            retry: true,
            staged_path: None,
            sample_time: now,
            sample_offset: 0,
            events: rx,
            replies: Some(tx),
            pending: None,
            reply: None,
            deadline: now + TIMEOUT,
            progress_at: now,
            started: false,
            finishing: false,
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
        if !endpoints.accepts(&ClientEndpointId::Local, self.identity.0) {
            return false;
        }
        let request = Request {
            boot: self.identity.1.clone(),
            id: next_id(),
            action: Action::Transfer {
                token: self.token,
                operation: self.operation,
                step,
            },
        };
        let Ok(data) = serde_json::to_string(&request) else {
            return false;
        };
        let message = ClientMessage::EndpointControl {
            kind: files::REQUEST.into(),
            data,
        };
        if endpoints.send_to(&ClientEndpointId::Local, &message) != EndpointSendOutcome::Sent {
            return false;
        }
        self.pending = Some(request.id);
        self.started = true;
        true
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
        self.retry &= !self.finishing;
        let reason = if self.finishing {
            "Result unknown · check destination".into()
        } else {
            reason
        };
        if !self.send(endpoints, Transfer::Cancel) {
            self.retry = false;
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
                    Some(format!("{reason} · cleanup unknown"))
                }
            };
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
        let action = self.browser.take_transfer_action();
        let Some(mut active) = self.transfer.take() else {
            let Some(action) = action else { return };
            let supported = match action {
                TransferAction::Download { .. } | TransferAction::BatchDownload { .. } => download,
                TransferAction::Upload { .. } => upload,
                TransferAction::Stage { .. } => self.browser.stage_supported(),
                TransferAction::Cancel => return,
            };
            let (Some(token), Some(identity)) = (self.token, self.identity.clone()) else {
                self.browser.stop_batch();
                self.browser.path_notice("Folder changed");
                return;
            };
            let background_download = self.browser.approved_batch()
                && matches!(action, TransferAction::BatchDownload { .. });
            if !supported
                || (!shell.dock_is_focused() && !self.browser.approved_batch())
                || (!self.browser.visible() && !background_download)
            {
                self.browser.stop_batch();
                self.browser.path_notice("Transfer unavailable");
                return;
            }
            self.browser.begin_transfer(action.clone());
            match Active::start(action, identity, token, now) {
                Ok(active) => {
                    self.transfer = Some(active);
                }
                Err(error) => {
                    if self
                        .browser
                        .end_transfer(error.to_string(), false, true, None)
                    {
                        READY.notify_one();
                    }
                }
            }
            return;
        };
        let changed = self.identity.as_ref() != Some(&active.identity)
            || self.token != Some(active.token)
            || self.browser.pinned() != self.pinned
            || if active.stage {
                !self.browser.stage_supported()
            } else if active.upload {
                !upload
            } else {
                !download
            };
        let outcome = if active.cancelling.is_none()
            && (changed || matches!(action, Some(TransferAction::Cancel)))
        {
            self.browser.stop_batch();
            active.retry = false;
            active.stop(
                endpoints,
                if changed {
                    "Transfer target changed"
                } else {
                    "Cancelled"
                }
                .into(),
                now,
            )
        } else {
            active.poll(endpoints, now, &mut self.browser)
        };
        if let Some(message) = outcome {
            if active.saved && active.upload && !active.stage && !changed {
                self.browser.upload_saved();
            }
            let staged = active
                .staged_path
                .filter(|_| active.saved)
                .map(|path| (active.operation, path));
            if self
                .browser
                .end_transfer(message, active.saved, active.retry, staged)
            {
                READY.notify_one();
            }
        } else {
            if active.cancelling.is_some() {
                self.browser.set_transfer_status(Some("Cancelling…".into()));
            }
            self.transfer = Some(active);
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
