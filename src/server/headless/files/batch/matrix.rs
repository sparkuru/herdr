//! A single simulated focused pane. Use the production root, grant, channel,
//! staging and editor implementations without starting a shell or IPC server.

use super::*;
use crate::file_matrix_common::*;
use crate::protocol::files::{edit::Step, Query};
use crate::protocol::{read_message, write_message, ClientMessage};
use std::fs as disk;

struct Matrix {
    session: Session,
    target: Target,
    root: PathBuf,
    staged: Option<PathBuf>,
    commits: usize,
    confirmations: usize,
    cancelled: bool,
    conflict: bool,
}

impl Matrix {
    fn batch(
        &mut self,
        batch: u64,
        operation: u64,
        request: BatchRequest,
    ) -> Result<Payload, String> {
        let batches = &mut self.session.batches;
        let roots = &self.session.roots;
        assert!(!self.session.transfer.busy());
        if matches!(request, BatchRequest::Release) {
            assert_eq!(batches.last, batch);
            batches.release(batch);
            verify_tree(&self.root);
            return Ok(Payload::BatchAccepted);
        }
        if let BatchRequest::Select {
            token: Some(token), ..
        } = &request
        {
            batches.open(
                &mut roots.lock().unwrap(),
                self.target.clone(),
                *token,
                batch,
            )?;
        }
        let grant = batches
            .grant
            .as_ref()
            .filter(|_| batches.last == batch)
            .unwrap();
        grant.binding.check(roots, Some(self.root.clone()))?;
        let mut state = grant.state.try_lock().unwrap();
        match request {
            BatchRequest::Select {
                token,
                item,
                remaining,
            } => {
                assert_eq!(token.is_some(), state.remaining.is_none());
                let path = match &item {
                    BatchItem::Directory(p) | BatchItem::UploadDirectory(p) => p,
                    BatchItem::File(p, size) | BatchItem::UploadFile(p, size, _) => {
                        assert!(*size <= binary().len() as u64);
                        p
                    }
                    _ => panic!("unexpected batch item"),
                };
                assert!([TREE, "目录 1/深", EMPTY, ZERO, EDGE, LARGE].contains(&path.as_str()));
                let accepted = state.select(operation, item, remaining)?;
                state.prepare(&self.root)?;
                Ok(accepted)
            }
            BatchRequest::CreateDirectory => state.create_directory(&self.root, operation),
            BatchRequest::Step(step) => state.step(&self.root, batch, operation, step),
            BatchRequest::Release => unreachable!(),
        }
    }

    fn request(&mut self, action: Action) -> Result<Payload, String> {
        assert!(self.session.accept_provider(&action, false));
        let roots = &self.session.roots;
        let cwd = Some(self.root.clone());
        let current = roots.lock().unwrap().token;
        match action {
            Action::Context if current == 0 => {
                let (_, context) =
                    roots
                        .lock()
                        .unwrap()
                        .select(self.target.clone(), cwd, &Action::Context)?;
                Ok(context)
            }
            Action::Batch {
                batch,
                operation,
                request,
            } if current != 0 => self.batch(batch, operation, request),
            Action::Fetch {
                token,
                query: Query::DownloadManifest { paths },
            } if token == current && token != 0 => {
                assert_eq!(paths, [TREE, LARGE]);
                let query = Query::DownloadManifest { paths };
                crate::remote_files::execute(&self.root, query, &AtomicBool::new(false))
                    .map(Payload::Data)
            }
            Action::Transfer {
                token,
                operation,
                step,
            } if current == token && token != 0 => {
                assert!(!self.session.batches.active());
                match &step {
                    Transfer::Stage { name, size } => {
                        assert_eq!(name, STAGE);
                        assert_eq!(*size, binary().len() as u64);
                        assert!(self.staged.is_none());
                    }
                    Transfer::Upload { path, size } if operation == CANCEL_UPLOAD => {
                        assert_eq!(path, STAGE);
                        assert_eq!(*size, binary().len() as u64);
                    }
                    Transfer::Upload { path, size } => {
                        assert_eq!(path, DOC);
                        assert!(*size <= 64);
                    }
                    Transfer::Download { path } => assert_eq!(path, DOC),
                    _ => {}
                }
                let channel = &mut self.session.transfer;
                let Some(mut slot) = channel.admit(token, operation, &step)? else {
                    assert_eq!(operation, CANCEL_UPLOAD);
                    assert!(matches!(step, Transfer::Cancel));
                    assert!(!channel.busy());
                    assert_eq!(disk::read_dir(&self.root).unwrap().count(), 2);
                    self.cancelled = true;
                    return Ok(Payload::Transfer(Receipt::Cancelled));
                };
                let result = slot.step(&self.root, token, operation, step);
                if operation == 2 {
                    let error = result.unwrap_err();
                    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
                    verify(&self.root.join(DOC), ORIGINAL);
                    self.conflict = true;
                    return Err(error.to_string());
                }
                let receipt = result.map_err(|e| e.to_string())?;
                if operation == CANCEL_UPLOAD {
                    assert!(!self.root.join(STAGE).try_exists().unwrap());
                }
                if let Receipt::Staged { path } = &receipt {
                    let paths = channel.staging.paths(token, &[operation])?;
                    assert_eq!(paths.as_slice(), std::slice::from_ref(path));
                    assert!(channel.staging.paths(token + 1, &[operation]).is_err());
                    let staged = PathBuf::from(path);
                    assert_eq!(
                        staged.parent().unwrap().parent(),
                        Some(std::env::temp_dir().as_path())
                    );
                    verify(&staged, &binary());
                    self.staged = Some(staged);
                }
                Ok(Payload::Transfer(receipt))
            }
            Action::Edit { token, step } if current == token && token != 0 => {
                match &step {
                    Step::Open { path } | Step::Begin { path, .. } => assert_eq!(path, DOC),
                    Step::Commit { .. } => {
                        self.commits += 1;
                        verify(&self.root.join(DOC), ORIGINAL);
                    }
                    Step::Result { path, .. } => {
                        assert_eq!(path, DOC);
                        self.confirmations += 1;
                    }
                    Step::Append { .. } => {}
                }
                let (binding, _) = edit::Binding::resolve(
                    roots,
                    self.target.clone(),
                    token,
                    false,
                    None,
                    cwd,
                    BOOT.into(),
                )?;
                self.session
                    .edits
                    .lock()
                    .unwrap()
                    .run(binding, token, step, || {
                        roots.lock().unwrap().token == token
                    })
                    .map(Payload::Edit)
            }
            _ => panic!("request outside matrix scope"),
        }
    }
}

#[tokio::test]
#[ignore = "requires a one-use key and a matrix client over loopback"]
async fn server() {
    let mut socket = connect(true);
    let scratch = Scratch::new();
    let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
    let mut matrix = Matrix {
        session: Session::default(),
        target: Target {
            space: "space".into(),
            pane: crate::layout::PaneId::from_raw(7),
            runtime: runtime.runtime_identity(),
        },
        root: scratch.0.clone(),
        staged: None,
        commits: 0,
        confirmations: 0,
        cancelled: false,
        conflict: false,
    };
    let mut last = 0;
    for index in 0..256 {
        let message: ClientMessage = read_message(&mut socket, files::REQUEST_LIMIT + 256).unwrap();
        if matches!(message, ClientMessage::Detach) {
            assert_eq!((matrix.commits, matrix.confirmations), (1, 1));
            assert!(matrix.cancelled && matrix.conflict);
            assert!(!matrix.session.batches.active());
            assert!(!matrix.session.transfer.busy());
            verify_tree(&scratch.0);
            verify(&scratch.0.join(DOC), &edited());
            assert_eq!(disk::read_dir(&scratch.0).unwrap().count(), 2);
            let staged = matrix.staged.take().expect("missing staged file");
            drop(matrix);
            assert!(!staged.parent().unwrap().try_exists().unwrap());
            println!("{index} requests, one edit commit, one confirmation, conflict and cancel verified, Stage cleaned");
            return;
        }
        let ClientMessage::EndpointControl { kind, data } = message else {
            panic!("expected Files request");
        };
        assert_eq!(kind, files::REQUEST);
        assert!(data.len() <= files::REQUEST_LIMIT);
        let Request { boot, id, action } = serde_json::from_str(&data).unwrap();
        assert_eq!(boot, BOOT);
        assert!(id > last);
        last = id;
        let result = matrix.request(action);
        if let Err(reason) = &result {
            println!("request {id} rejected: {reason}");
        }
        let data = serde_json::to_string(&Reply { id, result }).unwrap();
        assert!(data.len() <= files::LIMIT);
        let message = ServerMessage::EndpointControl {
            kind: files::RESPONSE.into(),
            data,
        };
        write_message(&mut socket, &message).unwrap();
    }
    panic!("matrix request limit exceeded");
}
