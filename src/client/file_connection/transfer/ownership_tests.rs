use super::*;
use crate::client::endpoint::{EndpointNegotiation, EndpointTransport};
use crate::protocol::files::{BatchItem, Query};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Capture(mpsc::Sender<Request>);

impl EndpointTransport for Capture {
    fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
        if matches!(message, ClientMessage::Detach) {
            return Ok(());
        }
        let ClientMessage::EndpointControl { kind, data } = message else {
            panic!("expected file control")
        };
        assert_eq!(kind, files::REQUEST);
        self.0.send(serde_json::from_str(data).unwrap()).unwrap();
        Ok(())
    }
}

fn focus(connection: &mut FileConnection, name: &str, token: u64) {
    connection.folder_changed();
    connection.browser.reset(false);
    connection.focus = Some(name.into());
    connection.workspace = Some(name.into());
    connection.transfer_context("/shared".into(), false);
    connection.token = Some(token);
}

#[tokio::test]
async fn remote_workspace_transfer_ownership_keeps_upload_and_browse_replies_separate() {
    let _serial = SERIAL.lock().await;
    let shell = ClientShellState::new(crate::client::ClientShellConfig::from_config(
        &crate::config::Config::default(),
    ));
    let (tx, rx) = mpsc::channel();
    let mut endpoints = EndpointRegistry::new(Capture(tx), 7, EndpointNegotiation::default());
    let mut connection = FileConnection {
        identity: Some((7, "boot".into())),
        ..Default::default()
    };
    connection.ownership.supported = true;
    focus(&mut connection, "A", 42);
    let root =
        std::env::temp_dir().join(format!("herdr-owner-{}-{}", std::process::id(), next_id()));
    std::fs::create_dir(&root).unwrap();
    let paths: Vec<_> = ["first", "second"]
        .map(|name| {
            let path = root.join(name);
            std::fs::write(&path, name).unwrap();
            path.to_str().unwrap().to_owned()
        })
        .into();
    connection.browser.test_upload_review(paths.clone());
    let mut selected = Vec::new();
    let mut finished = 0;
    let mut batch_id = None;
    let mut tail = None;
    let mut switched = false;
    loop {
        connection.drive_transfer(&mut endpoints, &shell, true, true, Instant::now());
        let Ok(request) = rx.try_recv() else {
            tokio::time::timeout(Duration::from_secs(5), READY.notified())
                .await
                .unwrap();
            continue;
        };
        let Action::Batch {
            batch,
            operation,
            request: command,
        } = request.action
        else {
            panic!("legacy or browser action on the transfer lane")
        };
        assert_eq!(*batch_id.get_or_insert(batch), batch);
        let result = match command {
            BatchRequest::Select {
                token,
                item,
                remaining,
            } => {
                assert_eq!(token, (operation == 1).then_some(42));
                if let Some(expected) = tail {
                    assert_eq!(item.commit(operation, remaining), expected);
                }
                tail = Some(remaining);
                let BatchItem::Upload(path) = item else {
                    panic!()
                };
                selected.push(path);
                Payload::BatchAccepted
            }
            BatchRequest::Step(Transfer::Upload { path, size }) => {
                assert_eq!(Some(&path), selected.last());
                Payload::Transfer(Receipt::Ready { size })
            }
            BatchRequest::Step(Transfer::Write { offset, bytes }) => {
                assert_eq!(offset, 0);
                let bytes = STANDARD.decode(bytes).unwrap();
                assert_eq!(
                    bytes,
                    if operation == 1 {
                        &b"first"[..]
                    } else {
                        &b"second"[..]
                    }
                );
                if !switched {
                    focus(&mut connection, "B", 43);
                    connection.send(
                        &mut endpoints,
                        Action::Fetch {
                            token: 43,
                            query: Query::Search {
                                query: "needle".into(),
                            },
                        },
                    );
                    let browse = rx.try_recv().unwrap();
                    connection.cancel(&mut endpoints);
                    assert!(matches!(rx.try_recv().unwrap().action, Action::Cancel));
                    for (generation, id) in [(7, browse.id), (6, request.id)] {
                        connection.receive(
                            generation,
                            Reply {
                                id,
                                result: Err("late".into()),
                            },
                        );
                    }
                    assert!(connection.transfer.as_ref().unwrap().expects(7, request.id));
                    switched = true;
                }
                Payload::Transfer(Receipt::Written {
                    offset: bytes.len() as u64,
                })
            }
            BatchRequest::Step(Transfer::Finish { .. }) => {
                finished += 1;
                Payload::Transfer(Receipt::Finished)
            }
            BatchRequest::Release => break,
            _ => panic!("unexpected batch request"),
        };
        connection.receive(
            7,
            Reply {
                id: request.id,
                result: Ok(result),
            },
        );
    }
    assert!(switched);
    assert_eq!(selected, ["target/first", "target/second"]);
    assert_eq!(finished, 2);
    assert_eq!(tail, Some([0; 32]));
    assert!(connection.browser.test_transfer_results().is_empty());
    let refresh = |browser: &mut crate::client::remote_browser::RemoteBrowser| {
        std::iter::from_fn(|| browser.next_query())
            .take(4)
            .any(|query| matches!(query, Query::List { path, .. } if path == "target"))
    };
    assert!(!refresh(&mut connection.browser));
    focus(&mut connection, "A", 44);
    assert_eq!(
        connection.browser.test_transfer_results(),
        [("Upload complete", false), ("Upload complete", false)]
    );
    assert!(refresh(&mut connection.browser));

    // Cancel before approval. A late acceptance cannot start local I/O.
    connection.browser.test_upload_review(paths);
    connection.drive_transfer(&mut endpoints, &shell, true, true, Instant::now());
    let pending = rx.try_recv().unwrap();
    connection.browser.test_cancel_transfer();
    connection.drive_transfer(&mut endpoints, &shell, true, true, Instant::now());
    assert!(matches!(
        rx.try_recv().unwrap().action,
        Action::Batch {
            request: BatchRequest::Release,
            ..
        }
    ));
    connection.receive(
        7,
        Reply {
            id: pending.id,
            result: Ok(Payload::BatchAccepted),
        },
    );
    assert_eq!(
        connection.browser.test_transfer_results()[0],
        ("Cancelled", false)
    );
    assert!(connection.transfer.is_none() && connection.ownership.batch.is_none());
    assert!(connection.browser.take_transfer_action().is_none());
    drop(WORKER.acquire().await.unwrap());
    std::fs::remove_dir_all(root).unwrap();
}
#[tokio::test]
async fn remote_workspace_transfer_download_ownership_survives_focus_only_when_negotiated() {
    if !crate::platform::workspace_files::CAN_RECEIVE {
        return;
    }
    let _serial = SERIAL.lock().await;
    let shell = ClientShellState::new(crate::client::ClientShellConfig::from_config(
        &crate::config::Config::default(),
    ));
    for supported in [true, false] {
        let (tx, rx) = mpsc::channel();
        let mut endpoints = EndpointRegistry::new(Capture(tx), 7, EndpointNegotiation::default());
        let mut connection = FileConnection {
            identity: Some((7, "boot".into())),
            ..Default::default()
        };
        connection.ownership.supported = supported;
        focus(&mut connection, "A", 42);
        let root = std::env::temp_dir().join(format!(
            "herdr-download-{}-{}",
            std::process::id(),
            next_id()
        ));
        std::fs::create_dir(&root).unwrap();
        connection
            .browser
            .test_download_review(root.to_str().unwrap());
        let mut starts = 0;
        loop {
            connection.drive_transfer(&mut endpoints, &shell, true, false, Instant::now());
            let Ok(request) = rx.try_recv() else {
                if !supported && connection.transfer.is_none() {
                    break;
                }
                tokio::time::timeout(Duration::from_secs(5), READY.notified())
                    .await
                    .unwrap();
                continue;
            };
            let payload = match request.action {
                Action::Batch {
                    operation,
                    request: command,
                    ..
                } if supported => match command {
                    BatchRequest::Select { token, item, .. } => {
                        assert_eq!(token, (operation == 1).then_some(42));
                        assert!(matches!(item, BatchItem::File(_, 1)));
                        Payload::BatchAccepted
                    }
                    BatchRequest::Step(Transfer::Download { .. }) => {
                        starts += 1;
                        if starts == 1 {
                            focus(&mut connection, "B", 43);
                        }
                        Payload::Transfer(Receipt::Ready { size: 1 })
                    }
                    BatchRequest::Step(Transfer::Read { offset: 0 }) => {
                        Payload::Transfer(Receipt::Chunk {
                            offset: 0,
                            bytes: STANDARD.encode([operation as u8]),
                        })
                    }
                    BatchRequest::Step(Transfer::Finish { offset: 1 }) => {
                        Payload::Transfer(Receipt::Finished)
                    }
                    BatchRequest::Release => break,
                    _ => panic!("unexpected download command"),
                },
                Action::Transfer {
                    token: 42,
                    step: Transfer::Download { .. },
                    ..
                } if !supported => {
                    starts += 1;
                    focus(&mut connection, "B", 43);
                    Payload::Transfer(Receipt::Ready { size: 1 })
                }
                Action::Transfer {
                    token: 42,
                    step: Transfer::Cancel,
                    ..
                } if !supported => Payload::Transfer(Receipt::Cancelled),
                _ => panic!("unexpected transfer method"),
            };
            connection.receive(
                7,
                Reply {
                    id: request.id,
                    result: Ok(payload),
                },
            );
        }
        drop(WORKER.acquire().await.unwrap());
        if supported {
            focus(&mut connection, "A", 44);
            assert_eq!(starts, 2);
            assert_eq!(std::fs::read(root.join("a")).unwrap(), [1]);
            assert_eq!(std::fs::read(root.join("b")).unwrap(), [2]);
            assert_eq!(connection.browser.test_transfer_results().len(), 2);
        } else {
            assert_eq!(starts, 1);
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[tokio::test]
async fn remote_workspace_transfer_revocation_after_finish_never_replays_or_advances() {
    let _serial = SERIAL.lock().await;
    let shell = ClientShellState::new(crate::client::ClientShellConfig::from_config(
        &crate::config::Config::default(),
    ));
    let (tx, rx) = mpsc::channel();
    let mut endpoints = EndpointRegistry::new(Capture(tx), 7, EndpointNegotiation::default());
    let mut connection = FileConnection {
        identity: Some((7, "boot".into())),
        ..Default::default()
    };
    connection.ownership.supported = true;
    focus(&mut connection, "A", 42);
    let path =
        std::env::temp_dir().join(format!("herdr-finish-{}-{}", std::process::id(), next_id()));
    std::fs::File::create_new(&path).unwrap();
    let source = path.to_str().unwrap().to_owned();
    connection
        .browser
        .test_upload_review(vec![source.clone(), source]);
    let finish = loop {
        connection.drive_transfer(&mut endpoints, &shell, true, true, Instant::now());
        let Ok(request) = rx.try_recv() else {
            tokio::time::timeout(Duration::from_secs(5), READY.notified())
                .await
                .unwrap();
            continue;
        };
        let Action::Batch {
            operation: 1,
            request: command,
            ..
        } = request.action
        else {
            panic!("unexpected operation")
        };
        let result = match command {
            BatchRequest::Select { .. } => Payload::BatchAccepted,
            BatchRequest::Step(Transfer::Upload { size: 0, .. }) => {
                Payload::Transfer(Receipt::Ready { size: 0 })
            }
            BatchRequest::Step(Transfer::Finish { offset: 0 }) => break request.id,
            _ => panic!("unexpected request"),
        };
        connection.receive(
            7,
            Reply {
                id: request.id,
                result: Ok(result),
            },
        );
    };
    connection.drive_transfer(&mut endpoints, &shell, true, false, Instant::now());
    let cancel = rx.try_recv().unwrap();
    assert!(matches!(
        cancel.action,
        Action::Batch {
            request: BatchRequest::Step(Transfer::Cancel),
            ..
        }
    ));
    for (id, receipt) in [(finish, Receipt::Finished), (cancel.id, Receipt::Cancelled)] {
        connection.receive(
            7,
            Reply {
                id,
                result: Ok(Payload::Transfer(receipt)),
            },
        );
    }
    connection.drive_transfer(&mut endpoints, &shell, true, false, Instant::now());
    assert!(matches!(
        rx.try_recv().unwrap().action,
        Action::Batch {
            request: BatchRequest::Release,
            ..
        }
    ));
    assert_eq!(
        connection.browser.test_transfer_results(),
        [("Result unknown · check destination", false)]
    );
    assert!(connection.browser.take_transfer_action().is_none());
    drop(WORKER.acquire().await.unwrap());
    std::fs::remove_file(path).unwrap();
}
