use super::*;
use crate::{
    client::file_connection::transfer::{local_path, rate_limit},
    platform::workspace_files::{
        self as fs,
        resume::{changed, unknown, Stream},
    },
    protocol::files::{resume::OpenRequest, BatchItem},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::path::{Path, PathBuf};

pub(super) struct Worker {
    pub(super) events: SyncSender<Event>,
    pub(super) replies: Receiver<Result<Payload, String>>,
    pub(super) cancel: Arc<AtomicBool>,
}

impl Worker {
    pub(super) fn emit(&self, event: Event) -> io::Result<()> {
        self.events
            .send(event)
            .map_err(|_| io::ErrorKind::NotConnected)?;
        READY.notify_one();
        Ok(())
    }

    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    }

    fn rpc(
        &self,
        operation: u64,
        command: Command,
        progress: Option<(u64, u64)>,
    ) -> io::Result<Response> {
        self.check()?;
        self.emit(Event::Request(operation, Box::new(command), progress))?;
        let reply = self
            .replies
            .recv()
            .map_err(|_| io::ErrorKind::NotConnected)?;
        self.check()?;
        match reply {
            Ok(Payload::Resumed(response)) => Ok(*response),
            Ok(_) => Err(changed()),
            Err(message)
                if matches!(
                    message.as_str(),
                    "Transfer unavailable during handoff" | "Transfer in use"
                ) =>
            {
                Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "Transfer paused · reconnect",
                ))
            }
            Err(message) => Err(io::Error::other(format!("Remote · {message}"))),
        }
    }

    pub(super) fn run(&self, mut job: Job, token: u64) -> io::Result<()> {
        let first = job.cursor.completed;
        let result: io::Result<()> = (|| {
            for proof in &job.plan.jobs[first..] {
                self.check()?;
                let grant = (job.cursor.completed == first).then_some(token);
                self.transfer(&job.store, &mut job.cursor, proof, job.plan.key, grant)?;
                let saved = job.cursor.skipped.last() != Some(&job.cursor.completed);
                job.cursor.completed += 1;
                job.cursor.opened = false;
                job.cursor.remote = None;
                job.cursor.finishing = false;
                job.store.put("cursor", &job.cursor)?;
                self.emit(Event::Saved(saved))?;
            }
            Ok(())
        })();
        // Closing the reply channel means the transport vanished. An explicit
        // cancellation wins even when it races the same channel close.
        if self.cancel.load(Ordering::Acquire)
            || !matches!(&result, Err(e) if e.kind() == io::ErrorKind::NotConnected)
        {
            job.store.clear()?;
        }
        result
    }

    fn transfer(
        &self,
        store: &Store,
        cursor: &mut Cursor,
        proof: &Proof,
        key: Commitment,
        token: Option<u64>,
    ) -> io::Result<()> {
        let operation = proof.operation;
        if operation != cursor.completed as u64 + 1 {
            return Err(changed());
        }
        let (path, upload, directory) = match &proof.action {
            TransferAction::Upload { local, .. } => {
                let source = proof.source.as_ref().ok_or_else(changed)?;
                source.check(local)?;
                (PathBuf::from(local), true, source.directory)
            }
            TransferAction::Download { local, .. } => (PathBuf::from(local), false, false),
            TransferAction::BatchDownload {
                root,
                relative,
                dir,
                ..
            } => {
                if !crate::remote_files::valid(relative) || root.chars().any(char::is_control) {
                    return Err(changed());
                }
                let root = Path::new(root);
                let relative = Path::new(relative);
                if !*dir && !cursor.opened {
                    fs::download_directory(root, relative.parent().ok_or_else(changed)?)?;
                }
                (root.join(relative), false, *dir)
            }
            _ => return Err(changed()),
        };
        let local = path.to_str().ok_or_else(changed)?;
        local_path(local)?;
        if !upload && !directory && !cursor.opened && path.symlink_metadata().is_ok() {
            cursor.skipped.push(cursor.completed);
        }
        let skip = cursor.skipped.last() == Some(&cursor.completed);
        let mut stream = if directory || skip {
            None
        } else {
            Some(Stream::open(
                store,
                operation,
                path.clone(),
                upload,
                cursor.opened,
            )?)
        };
        let recover = cursor.opened || cursor.completed > 0;
        cursor.opened = true;
        store.put("cursor", cursor)?;
        let request = Command::Open(Box::new(OpenRequest {
            token,
            key,
            recover,
            item: proof.item.clone(),
            remaining: proof.remaining,
            local: stream.as_ref().map(Stream::proof),
            previous: cursor.remote,
        }));
        let Response::Opened { remote, finished } =
            self.rpc(operation, request, None).map_err(|e| {
                if cursor.finishing && e.kind() != io::ErrorKind::NotConnected {
                    unknown()
                } else {
                    e
                }
            })?
        else {
            return Err(changed());
        };
        if skip {
            return if finished && remote.is_none() {
                Ok(())
            } else {
                Err(changed())
            };
        }
        if cursor.finishing && !finished {
            return Err(unknown());
        }
        if finished && !cursor.finishing {
            return Err(changed());
        }
        let Some(stream) = stream.as_mut() else {
            if remote.is_some() {
                return Err(changed());
            }
            if !finished {
                cursor.finishing = true;
                store.put("cursor", cursor)?;
                if !matches!(
                    self.rpc(operation, Command::Finish(None), None)?,
                    Response::Finished(None)
                ) {
                    return Err(unknown());
                }
            }
            if let TransferAction::BatchDownload { root, relative, .. } = &proof.action {
                self.check()?;
                fs::download_directory(Path::new(root), Path::new(relative))?;
            }
            return Ok(());
        };
        let remote = remote.ok_or_else(changed)?;
        if cursor.remote.is_some_and(|id| id != remote.object) {
            return Err(changed());
        }
        cursor.remote = Some(remote.object);
        store.put("cursor", cursor)?;
        let point = stream.align(store, remote)?;
        let data = stream.proof().content.ok_or_else(changed)?;
        match &proof.item {
            BatchItem::File(_, size) if *size != data.size => return Err(changed()),
            BatchItem::UploadFile(_, size, digest)
                if *size != data.size || *digest != data.digest =>
            {
                return Err(changed())
            }
            _ => {}
        }
        if !finished {
            let progress = Some((point.offset, data.size));
            if !matches!(
                self.rpc(operation, Command::Confirm(point), progress)?,
                Response::Confirmed
            ) {
                return Err(changed());
            }
            let start = Instant::now();
            let rate = rate_limit();
            let mut offset = point.offset;
            while offset < data.size {
                self.check()?;
                let progress = Some((offset, data.size));
                if upload {
                    let bytes = stream.read(store, offset)?;
                    let source = proof.source.as_ref().ok_or_else(changed)?;
                    source.check_chunk(offset, &bytes)?;
                    let command = Command::Write(offset, STANDARD.encode(bytes));
                    if !matches!(self.rpc(operation, command, progress)?, Response::Written(p) if p == stream.proof().point)
                    {
                        return Err(changed());
                    }
                } else {
                    let Response::Chunk(at, bytes) =
                        self.rpc(operation, Command::Read(offset), progress)?
                    else {
                        return Err(changed());
                    };
                    if at != offset || bytes.len() > crate::protocol::files::CHUNK.div_ceil(3) * 4 {
                        return Err(changed());
                    }
                    stream.write(
                        store,
                        offset,
                        &STANDARD.decode(bytes).map_err(|_| changed())?,
                    )?;
                }
                offset = stream.proof().point.offset;
                if let Some(rate) = rate {
                    let due = Duration::from_secs_f64((offset - point.offset) as f64 / rate as f64);
                    let wait = due.saturating_sub(start.elapsed());
                    if !wait.is_zero()
                        && !matches!(
                            self.replies.recv_timeout(wait),
                            Err(mpsc::RecvTimeoutError::Timeout)
                        )
                    {
                        return Err(io::ErrorKind::NotConnected.into());
                    }
                }
            }
            stream.verify(store)?;
            cursor.finishing = true;
            store.put("cursor", cursor)?;
            let receipt = self.rpc(
                operation,
                Command::Finish(Some(data)),
                Some((data.size, data.size)),
            )?;
            if !matches!(receipt, Response::Finished(Some(value)) if value == data) {
                return Err(unknown());
            }
        } else if point.offset != data.size
            || point.digest != data.digest
            || remote.content != Some(data)
        {
            return Err(unknown());
        }
        self.check()?;
        if !upload && !stream.finished() {
            stream.finish(store, data, || self.check().is_ok())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::files::{
        resume::{Content, Point, Proof as Peer},
        CHUNK,
    };
    use sha2::{Digest, Sha256};

    #[test]
    fn remote_workspace_transfer_resume_worker_new_grant_queue_and_cancel() {
        if !resume::SUPPORTED {
            return;
        }
        let root = std::env::temp_dir().join(format!("herdr-worker-resume-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let base = root.join("state");
        let bytes = vec![9; CHUNK + 1];
        let data = Content {
            size: bytes.len() as u64,
            digest: Sha256::digest(&bytes).into(),
        };
        let second = BatchItem::File("second".into(), 0);
        let remaining = second.commit(2, [0; 32]);
        let job = |operation, name: &str, item, remaining| Proof {
            operation,
            action: TransferAction::Download {
                local: root.join(name).to_str().unwrap().into(),
                remote: name.into(),
            },
            item,
            remaining,
            source: None,
        };
        let plan = Plan {
            key: [4; 32],
            scope: [5; 32],
            upload: false,
            jobs: vec![
                job(
                    1,
                    "first",
                    BatchItem::File("first".into(), data.size),
                    remaining,
                ),
                job(2, "second", second, [0; 32]),
            ],
        };
        {
            let store = Store::test_open(&base, true).unwrap();
            store.put("plan", &plan).unwrap();
            store.put("cursor", &Cursor::default()).unwrap();
        }
        for attempt in 0..2u64 {
            let store = Store::test_open(&base, false).unwrap();
            let plan = store.get("plan").unwrap().unwrap();
            let cursor = store.get("cursor").unwrap().unwrap();
            let (events, rx) = mpsc::sync_channel(1);
            let (tx, replies) = mpsc::sync_channel(1);
            let cancel = Arc::new(AtomicBool::new(false));
            let worker = Worker {
                events,
                replies,
                cancel: cancel.clone(),
            };
            let thread = std::thread::spawn(move || {
                worker.run(
                    Job {
                        store,
                        plan,
                        cursor,
                    },
                    71 + attempt,
                )
            });
            let request = || {
                let Event::Request(operation, cmd, _) = rx.recv_timeout(WAIT).unwrap() else {
                    panic!("missing resume request")
                };
                (operation, *cmd)
            };
            let reply = |response| tx.send(Ok(Payload::Resumed(Box::new(response)))).unwrap();
            let (1, Command::Open(open)) = request() else {
                panic!("missing fresh grant")
            };
            assert_eq!(open.token, Some(71 + attempt));
            assert_eq!(open.recover, attempt != 0);
            assert_eq!(open.remaining, remaining);
            let local = open.local.expect("missing local proof");
            let offset = CHUNK * attempt as usize;
            let point = Point {
                offset: offset as u64,
                digest: Sha256::digest(&bytes[..offset]).into(),
            };
            assert_eq!(local.point, point);
            reply(Response::Opened {
                remote: Some(Peer {
                    object: [7; 32],
                    point,
                    content: Some(data),
                }),
                finished: false,
            });
            assert!(matches!(request(), (1, Command::Confirm(p)) if p == point));
            reply(Response::Confirmed);
            assert!(matches!(request(), (1, Command::Read(at)) if at == point.offset));
            let end = (offset + CHUNK).min(bytes.len());
            reply(Response::Chunk(
                point.offset,
                STANDARD.encode(&bytes[offset..end]),
            ));
            if attempt == 0 {
                assert!(matches!(request(), (1, Command::Read(at)) if at == CHUNK as u64));
                assert!(!root.join("first").exists());
            } else {
                assert!(matches!(request(), (1, Command::Finish(Some(value))) if value == data));
                reply(Response::Finished(Some(data)));
                assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Event::Saved(true)));
                assert!(matches!(request(), (2, Command::Open(open)) if open.token.is_none()));
                assert_eq!(std::fs::read(root.join("first")).unwrap(), bytes);
                cancel.store(true, Ordering::Release);
            }
            drop(tx);
            assert!(thread.join().unwrap().is_err());
        }
        let store = Store::test_open(&base, false).unwrap();
        assert!(store.get::<Plan>("plan").unwrap().is_none());
        assert!(store.get::<Cursor>("cursor").unwrap().is_none());
        assert!(!root.join("second").exists());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}
