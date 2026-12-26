//! Client half of the opt-in cross-device Files matrix.

use super::*;
use crate::client::endpoint::{EndpointNegotiation, EndpointTransport};
use crate::file_matrix_common::*;
use crate::protocol::files::{BatchItem, Data, Query};
use crate::protocol::{read_message, write_message, ServerMessage};
use std::fs;
use std::net::TcpStream;

struct Writer(TcpStream);

impl EndpointTransport for Writer {
    fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
        if matches!(message, ClientMessage::Detach) {
            return Ok(());
        }
        write_message(&mut self.0, message).map_err(|e| io::Error::other(e.to_string()))
    }
}

fn receive(socket: &mut TcpStream) -> Reply {
    let ServerMessage::EndpointControl { kind, data } =
        read_message(socket, files::LIMIT + 256).unwrap()
    else {
        panic!("expected endpoint control");
    };
    assert_eq!(kind, files::RESPONSE);
    assert!(data.len() <= files::LIMIT);
    serde_json::from_str(&data).unwrap()
}

struct Peer {
    endpoints: EndpointRegistry,
    socket: TcpStream,
    token: u64,
}

impl Peer {
    fn request(&mut self, action: Action) -> Result<Payload, String> {
        let id = dispatch(&mut self.endpoints, &(1, BOOT.into()), action).unwrap();
        let reply = receive(&mut self.socket);
        assert_eq!(reply.id, id);
        reply.result
    }

    fn run(
        &mut self,
        operation: u64,
        action: TransferAction,
        batch: Option<u64>,
        source: Option<upload::Source>,
    ) -> Result<(), String> {
        let directory = source.as_ref().is_some_and(|s| s.directory);
        let staging = matches!(action, TransferAction::Stage { .. });
        let cancel = batch.is_none() && operation == CANCEL_UPLOAD;
        let (events, rx) = mpsc::sync_channel(1);
        let (tx, replies) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            let worker = Worker { events, replies };
            let result = worker.run_reviewed(action, source);
            let _ = worker.emit(Event::Done(result));
        });
        let mut rejection = None;
        let mut staged = false;
        let result = loop {
            let step = match rx.recv_timeout(WAIT).unwrap() {
                Event::Done(result) => break result,
                Event::Next(step) => step.request,
            };
            let action = match batch {
                Some(batch) => Action::Batch {
                    batch,
                    operation,
                    request: if directory && matches!(step, Transfer::Finish { offset: 0 }) {
                        BatchRequest::CreateDirectory
                    } else {
                        BatchRequest::Step(step)
                    },
                },
                None => Action::Transfer {
                    token: self.token,
                    operation,
                    step,
                },
            };
            match self.request(action) {
                Ok(Payload::Transfer(receipt)) => {
                    if cancel && matches!(receipt, Receipt::Written { .. }) {
                        assert!(
                            matches!(receipt, Receipt::Written { offset } if offset == CHUNK as u64)
                        );
                        drop(tx);
                        let reply = self
                            .request(Action::Transfer {
                                token: self.token,
                                operation,
                                step: Transfer::Cancel,
                            })
                            .unwrap();
                        assert!(matches!(reply, Payload::Transfer(Receipt::Cancelled)));
                        assert!(matches!(rx.recv_timeout(WAIT), Ok(Event::Done(Err(_)))));
                        thread.join().unwrap();
                        return Ok(());
                    }
                    if let Receipt::Staged { path } = &receipt {
                        assert!(!path.is_empty());
                        staged = true;
                    }
                    tx.send(receipt).unwrap();
                }
                Ok(other) => panic!("unexpected receipt {other:?}"),
                Err(e) => {
                    rejection = Some(e);
                    drop(tx);
                    let Event::Done(result) = rx.recv_timeout(WAIT).unwrap() else {
                        panic!("worker continued after rejection");
                    };
                    break result;
                }
            }
        };
        thread.join().unwrap();
        if let Some(reason) = rejection {
            assert!(result.is_err());
            return Err(format!("server: {reason}"));
        }
        assert!(!cancel, "upload completed before cancellation");
        assert_eq!(staged, staging);
        result.map_err(|e| format!("worker: {:?}: {e}", e.kind()))
    }

    fn batch(
        &mut self,
        batch: u64,
        jobs: Vec<(BatchItem, TransferAction, Option<upload::Source>)>,
    ) {
        let mut remaining = [0; 32];
        let mut tails = Vec::new();
        for (index, (item, ..)) in jobs.iter().enumerate().rev() {
            tails.push(remaining);
            remaining = item.commit(index as u64 + 1, remaining);
        }
        for (index, (item, action, source)) in jobs.into_iter().enumerate() {
            let operation = index as u64 + 1;
            let request = BatchRequest::Select {
                token: (index == 0).then_some(self.token),
                item,
                remaining: tails.pop().unwrap(),
            };
            assert!(matches!(
                self.request(Action::Batch {
                    batch,
                    operation,
                    request
                })
                .unwrap(),
                Payload::BatchAccepted
            ));
            self.run(operation, action, Some(batch), source).unwrap();
        }
        assert!(matches!(
            self.request(Action::Batch {
                batch,
                operation: 0,
                request: BatchRequest::Release
            })
            .unwrap(),
            Payload::BatchAccepted
        ));
    }

    fn tree(&mut self, root: &Path) {
        fs::create_dir_all(root.join(EMPTY)).unwrap();
        fs::write(root.join(ZERO), []).unwrap();
        fs::write(root.join(EDGE), &binary()[..CHUNK]).unwrap();
        fs::write(root.join(LARGE), binary()).unwrap();
        verify_tree(root);
        let scan = upload::Scan::start(String::new(), vec![local(root, TREE)]).unwrap();
        let start = Instant::now();
        let sources = loop {
            if let Some(result) = scan.poll() {
                break result.unwrap();
            }
            assert!(start.elapsed() < WAIT);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(sources.len(), 6);
        self.batch(
            1,
            sources
                .into_iter()
                .map(|s| (s.item(), s.action.clone(), Some(s)))
                .collect(),
        );

        let query = Query::DownloadManifest {
            paths: vec![TREE.into(), LARGE.into()],
        };
        let Payload::Data(Data::DownloadManifest { items }) = self
            .request(Action::Fetch {
                token: self.token,
                query,
            })
            .unwrap()
        else {
            panic!("missing download manifest");
        };
        let out = root.join("out");
        fs::create_dir(&out).unwrap();
        let mut expected = vec![TREE, "目录 1/深", EMPTY, ZERO, EDGE, LARGE];
        let mut jobs = Vec::new();
        for item in items {
            let path = item.path;
            let index = expected
                .iter()
                .position(|p| *p == path)
                .expect("unexpected path");
            expected.swap_remove(index);
            let meta = root.join(&path).metadata().unwrap();
            assert_eq!(item.dir, meta.is_dir());
            assert_eq!(item.size, if item.dir { 0 } else { meta.len() });
            let selected = if item.dir {
                BatchItem::Directory(path.clone())
            } else {
                BatchItem::File(path.clone(), item.size)
            };
            let action = TransferAction::BatchDownload {
                remote: path.clone(),
                relative: path,
                root: out.to_str().unwrap().into(),
                dir: item.dir,
            };
            jobs.push((selected, action, None));
        }
        assert!(expected.is_empty());
        self.batch(2, jobs);
        verify_tree(&out);
    }
}

fn local(root: &Path, name: &str) -> String {
    root.join(name).to_str().unwrap().into()
}

#[test]
#[ignore = "requires a one-use key and a matrix server over loopback"]
fn client() {
    let socket = connect(false);
    let writer = Writer(socket.try_clone().unwrap());
    let mut peer = Peer {
        endpoints: EndpointRegistry::new(writer, 1, EndpointNegotiation::default()),
        socket,
        token: 0,
    };
    let Payload::Context { token, root, .. } = peer.request(Action::Context).unwrap() else {
        panic!("missing context");
    };
    peer.token = token;
    let scratch = Scratch::new();
    let dir = &scratch.0;
    fs::write(dir.join(DOC), ORIGINAL).unwrap();
    verify(&dir.join(DOC), ORIGINAL);
    let upload = || TransferAction::Upload {
        directory: String::new(),
        local: local(dir, DOC),
    };
    peer.run(1, upload(), None, None).unwrap();
    fs::write(dir.join(DOC), b"must not replace").unwrap();
    let error = peer.run(2, upload(), None, None).unwrap_err();
    assert!(error.starts_with("server:"), "{error}");
    println!("upload conflict {error}");
    fs::write(dir.join(STAGE), binary()).unwrap();
    verify(&dir.join(STAGE), &binary());
    peer.run(
        3,
        TransferAction::Stage {
            local: local(dir, STAGE),
        },
        None,
        None,
    )
    .unwrap();
    peer.tree(dir);
    super::super::edit::matrix::save(
        &mut peer.endpoints,
        || receive(&mut peer.socket),
        (BOOT, token, root),
        DOC,
        ORIGINAL,
        edited(),
    );
    let download = || TransferAction::Download {
        remote: DOC.into(),
        local: local(dir, "saved"),
    };
    peer.run(4, download(), None, None).unwrap();
    verify(&dir.join("saved"), &edited());
    fs::write(dir.join("saved"), b"keep").unwrap();
    let error = peer.run(5, download(), None, None).unwrap_err();
    assert!(error.starts_with("worker: AlreadyExists:"), "{error}");
    verify(&dir.join("saved"), b"keep");
    println!("download conflict {error}");
    let cancelled = TransferAction::Upload {
        directory: String::new(),
        local: local(dir, STAGE),
    };
    peer.run(CANCEL_UPLOAD, cancelled, None, None).unwrap();
    assert_eq!(fs::read_dir(dir).unwrap().count(), 5);
    write_message(&mut peer.socket, &ClientMessage::Detach).unwrap();
}
