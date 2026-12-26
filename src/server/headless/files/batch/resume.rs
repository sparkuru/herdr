use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use files::resume::{Command, OpenRequest, Point, Response};
use fs::resume::{changed, fingerprint, unknown, Store, Stream};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Serialize, Deserialize)]
struct Plan {
    scope: Commitment,
    operation: u64,
    head: Commitment,
    remaining: Commitment,
    peer: Option<Commitment>,
    tree: Option<Tree>,
    directory: Option<(PathBuf, Option<fs::upload::Identity>)>,
    finished: bool,
}

pub(super) struct Session {
    id: Commitment,
    store: Store,
    stream: Option<Stream>,
    point: Option<Point>,
    confirmed: bool,
    plan: Plan,
}

impl Session {
    fn load(
        store: Store,
        id: Commitment,
        scope: Commitment,
        operation: u64,
        recover: bool,
    ) -> io::Result<Self> {
        let plan = match store.get::<Plan>("plan")? {
            Some(plan) if recover && plan.scope == scope => plan,
            None if !recover && operation == 1 => Plan {
                scope,
                operation: 0,
                head: [0; 32],
                remaining: [0; 32],
                tree: None,
                directory: None,
                peer: None,
                finished: false,
            },
            _ => return Err(changed()),
        };
        Ok(Self {
            id,
            store,
            plan,
            stream: None,
            point: None,
            confirmed: false,
        })
    }

    pub(super) fn discard(self) {
        if let Err(error) = self.store.clear() {
            tracing::warn!(%error, "transfer journal cleanup failed");
        }
    }

    fn open(&mut self, root: &Path, operation: u64, request: OpenRequest) -> io::Result<Response> {
        let OpenRequest {
            key,
            recover,
            item,
            remaining,
            local,
            previous,
            ..
        } = request;
        let head = item.commit(operation, remaining);
        let plan = &mut self.plan;
        let same = operation == plan.operation;
        if operation == 0
            || operation > files::UPLOAD_ITEMS as u64
            || fingerprint(&key)? != self.id
            || (same && (!recover || head != plan.head || local.map(|v| v.object) != plan.peer))
            || (!same
                && (operation != plan.operation + 1
                    || (plan.operation != 0
                        && (!plan.finished
                            || head != plan.remaining
                            || plan.remaining == [0; 32]))))
        {
            return Err(changed());
        }
        let (path, upload, directory) = match &item {
            BatchItem::Download(path) | BatchItem::File(path, _) => (path, false, false),
            BatchItem::Directory(path) => (path, false, true),
            BatchItem::UploadFile(path, ..) => (path, true, false),
            BatchItem::UploadDirectory(path) => (path, true, true),
            BatchItem::Upload(_) => return Err(changed()),
        };
        if !crate::remote_files::valid(path)
            || (plan.operation > 0 && upload != plan.tree.is_some())
        {
            return Err(changed());
        }
        if !same {
            if upload {
                let size = match &item {
                    BatchItem::UploadFile(_, size, _) => *size,
                    _ => 0,
                };
                plan.tree
                    .get_or_insert_with(Tree::default)
                    .select(root, path, size)
                    .map_err(io::Error::other)?;
            }
            plan.operation = operation;
            plan.head = head;
            plan.remaining = remaining;
            plan.peer = local.map(|v| v.object);
            plan.finished = false;
            plan.directory = None;
        }
        if let Some(tree) = &plan.tree {
            tree.check(root).map_err(io::Error::other)?;
        }
        self.stream = None;
        self.confirmed = false;
        self.point = None;
        let remote = if !directory && !upload && local.is_none() && previous.is_none() {
            // The client already has a destination. Consume exactly this
            // selection without opening a stream or granting a sibling path.
            plan.finished = true;
            None
        } else if directory {
            if local.is_some() || previous.is_some() {
                return Err(changed());
            }
            let relative = Path::new(path);
            if !same {
                let identity = if upload {
                    None
                } else {
                    Some(folder(root, relative).map_err(io::Error::other)?)
                };
                plan.directory = Some((relative.to_owned(), identity));
            }
            if let Some((_, Some(expected))) = plan.directory.as_ref() {
                if folder(root, relative).map_err(io::Error::other)? != *expected {
                    return Err(unknown());
                }
            }
            self.confirmed = true;
            None
        } else {
            let peer = local.ok_or_else(changed)?;
            let mut stream = Stream::open(&self.store, operation, root.join(path), !upload, same)?;
            let proof = stream.proof();
            if previous.is_some_and(|object| object != proof.object) {
                return Err(changed());
            }
            self.point = Some(stream.align(&self.store, peer)?);
            let data = stream.proof().content.ok_or_else(changed)?;
            match &item {
                BatchItem::File(_, size) if *size != data.size => return Err(changed()),
                BatchItem::UploadFile(_, size, digest)
                    if *size != data.size || *digest != data.digest =>
                {
                    return Err(changed())
                }
                _ => {}
            }
            plan.finished = stream.finished();
            self.stream = Some(stream);
            Some(proof)
        };
        self.store.put("plan", plan)?;
        Ok(Response::Opened {
            remote,
            finished: plan.finished,
        })
    }

    fn step(
        &mut self,
        binding: &Binding,
        operation: u64,
        command: Command,
    ) -> io::Result<Response> {
        if let Command::Open(open) = command {
            return self.open(&binding.root, operation, *open);
        }
        if matches!(command, Command::Inspect) {
            if operation != self.plan.operation || !self.plan.finished {
                return Err(unknown());
            }
            if let Some((path, Some(id))) = self.plan.directory.as_ref() {
                if folder(&binding.root, path).map_err(io::Error::other)? != *id {
                    return Err(unknown());
                }
                return Ok(Response::Finished(None));
            }
            let stream = self.stream.as_mut().ok_or_else(unknown)?;
            return Ok(Response::Finished(Some(stream.receipt(&self.store)?)));
        }
        if operation != self.plan.operation || self.plan.finished {
            return Err(changed());
        }
        if let Command::Confirm(point) = command {
            if self.point.take() != Some(point) {
                return Err(changed());
            }
            self.confirmed = true;
            return Ok(Response::Confirmed);
        }
        if !self.confirmed {
            return Err(changed());
        }
        match command {
            Command::Read(offset) => {
                let bytes = self
                    .stream
                    .as_mut()
                    .ok_or_else(changed)?
                    .read(&self.store, offset)?;
                Ok(Response::Chunk(offset, STANDARD.encode(bytes)))
            }
            Command::Write(offset, bytes) => {
                let bytes = STANDARD.decode(bytes).map_err(|_| changed())?;
                Ok(Response::Written(
                    self.stream
                        .as_mut()
                        .ok_or_else(changed)?
                        .write(&self.store, offset, &bytes)?,
                ))
            }
            Command::Finish(expected) => {
                if binding.revoked.load(Ordering::Acquire) {
                    return Err(changed());
                }
                if let Some(tree) = self.plan.tree.as_ref() {
                    tree.check(&binding.root).map_err(io::Error::other)?;
                }
                if let Some(data) = expected {
                    self.stream
                        .as_mut()
                        .ok_or_else(changed)?
                        .finish(&self.store, data, || {
                            !binding.revoked.load(Ordering::Acquire)
                        })?;
                } else {
                    let (path, identity) = self.plan.directory.as_mut().ok_or_else(changed)?;
                    if let Some(tree) = self.plan.tree.as_mut() {
                        tree.create(&binding.root, path).map_err(io::Error::other)?;
                        *identity = tree.folders.get(path).copied();
                    } else if Some(folder(&binding.root, path).map_err(io::Error::other)?)
                        != *identity
                    {
                        return Err(changed());
                    }
                }
                self.plan.finished = true;
                self.store.put("plan", &self.plan).map_err(|_| unknown())?;
                Ok(Response::Finished(expected))
            }
            _ => Err(changed()),
        }
    }
}

pub(super) fn execute(
    session: &mut Option<Session>,
    binding: &Binding,
    pid: Option<u32>,
    operation: u64,
    command: Command,
) -> Result<Payload, String> {
    let run = || -> io::Result<Response> {
        if session.is_none() {
            let Command::Open(open) = &command else {
                return Err(changed());
            };
            if open.token.is_none() {
                return Err(changed());
            }
            let pid = pid.ok_or_else(changed)?;
            let scope = fingerprint(&(
                crate::server::socket_paths::client_socket_path(),
                &binding.owner.space,
                pid,
                crate::platform::process_start_token(pid).ok_or_else(changed)?,
                &binding.root,
                binding.pinned,
                folder(&binding.root, Path::new("")).map_err(io::Error::other)?,
            ))?;
            let id = fingerprint(&open.key)?;
            let store = Store::open(true, id, !open.recover)?;
            *session = Some(Session::load(store, id, scope, operation, open.recover)?);
        }
        session
            .as_mut()
            .ok_or_else(changed)?
            .step(binding, operation, command)
    };
    run()
        .map(|response| Payload::Resumed(Box::new(response)))
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use files::{resume::Content, CHUNK};
    use sha2::{Digest, Sha256};

    #[tokio::test]
    async fn workspace_files_transfer_resume_reopens_both_peers_without_replaying_finish() {
        if !fs::resume::SUPPORTED {
            return;
        }
        for upload in [false, true] {
            let root =
                std::env::temp_dir().join(format!("herdr-resume-{}-{upload}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let (runtime, _receiver) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
            let binding = Binding {
                owner: Target {
                    space: "A".into(),
                    pane: crate::layout::PaneId::from_raw(4),
                    runtime: runtime.runtime_identity(),
                },
                root: root.clone(),
                pinned: false,
                revoked: AtomicBool::new(false),
                #[cfg(unix)]
                directory: Default::default(),
            };
            let client_path = root.join("client");
            let remote_path = root.join("server");
            let (source, destination) = if upload {
                (&client_path, &remote_path)
            } else {
                (&remote_path, &client_path)
            };
            let mut bytes = vec![42; CHUNK];
            bytes.extend_from_slice(b"tail");
            std::fs::write(source, &bytes).unwrap();
            let data = Content {
                size: bytes.len() as u64,
                digest: Sha256::digest(&bytes).into(),
            };
            let item = if upload {
                BatchItem::UploadFile("server".into(), data.size, data.digest)
            } else {
                BatchItem::File("server".into(), data.size)
            };
            let key = [3u8; 32];
            let scope = [4u8; 32];
            let id = fingerprint(&key).unwrap();
            let load = |recover: bool, scope: Commitment| {
                let store = Store::test_open(&root.join("remote-state"), !recover).unwrap();
                Session::load(store, id, scope, 1, recover)
            };
            let mut client_object = None;
            let mut remote_object = None;
            let mut committed = None;
            for phase in 0..3 {
                let recover = phase > 0;
                let store = Store::test_open(&root.join("local-state"), !recover).unwrap();
                let mut client =
                    Stream::open(&store, 1, client_path.clone(), upload, recover).unwrap();
                if recover {
                    assert!(load(true, [7; 32]).is_err());
                    assert_eq!(client_object, Some(client.proof().object));
                }
                client_object = Some(client.proof().object);
                let mut server = load(recover, scope).unwrap();
                let open = |item| {
                    Command::Open(Box::new(OpenRequest {
                        token: Some(41 + phase),
                        key,
                        recover,
                        item,
                        remaining: [0; 32],
                        local: Some(client.proof()),
                        previous: remote_object,
                    }))
                };
                if recover {
                    assert!(server
                        .step(&binding, 1, open(BatchItem::Download("other".into())))
                        .is_err());
                }
                let Response::Opened {
                    remote: Some(peer),
                    finished,
                } = server.step(&binding, 1, open(item.clone())).unwrap()
                else {
                    panic!("missing proof")
                };
                remote_object = Some(peer.object);
                let point = client.align(&store, peer).unwrap();
                if phase == 2 {
                    assert!(finished);
                    assert_eq!(point.offset, data.size);
                    assert!(server
                        .step(&binding, 1, Command::Finish(Some(data)))
                        .is_err());
                    assert!(
                        matches!(server.step(&binding, 1, Command::Inspect).unwrap(),
                        Response::Finished(Some(value)) if value == data)
                    );
                    if !upload {
                        client.finish(&store, data, || true).unwrap();
                    }
                    assert_eq!(std::fs::read(destination).unwrap(), bytes);
                    if let Some(id) = committed {
                        assert_eq!(
                            fs::upload::identity(&std::fs::File::open(destination).unwrap())
                                .unwrap(),
                            id
                        );
                    }
                    server.discard();
                    store.clear().unwrap();
                    continue;
                }
                assert!(!finished);
                let offset = phase * CHUNK as u64;
                assert_eq!(point.offset, offset);
                server.step(&binding, 1, Command::Confirm(point)).unwrap();
                if upload {
                    let chunk = client.read(&store, offset).unwrap();
                    server
                        .step(&binding, 1, Command::Write(offset, STANDARD.encode(chunk)))
                        .unwrap();
                } else {
                    let Response::Chunk(at, chunk) =
                        server.step(&binding, 1, Command::Read(offset)).unwrap()
                    else {
                        panic!("missing chunk")
                    };
                    assert_eq!(at, offset);
                    client
                        .write(&store, at, &STANDARD.decode(chunk).unwrap())
                        .unwrap();
                }
                assert!(!destination.exists());
                if phase == 1 {
                    // Lose the receipt, drop every descriptor and start a new session.
                    server
                        .step(&binding, 1, Command::Finish(Some(data)))
                        .unwrap();
                    if upload {
                        committed = Some(
                            fs::upload::identity(&std::fs::File::open(destination).unwrap())
                                .unwrap(),
                        );
                    }
                }
            }
            assert!(load(true, scope).is_err());
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
