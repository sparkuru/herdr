//! Document reads share browser cancellation. Saves have one independent
//! exchange at a time and never fall back to a transfer or a local path.
pub(in crate::client) mod live;
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use files::edit::{digest, Response, Step, BLOCK, LIMIT};
use serde::{Deserialize, Serialize};

const UNKNOWN: &str = "Save result unknown. Reopen and compare before retrying";
const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Source {
    local: bool,
    boot: String,
    workspace: String,
    pane: String,
    root: String,
    path: String,
    generation: u64,
    token: u64,
}

struct Opened {
    revision: u64,
    source: Source,
    bytes: Vec<u8>,
    version: String,
}

#[derive(Default)]
pub(super) struct Editor {
    attached: bool,
    opened: Option<Opened>,
    active: Option<Save>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Begin,
    Append(u64, usize),
    Commit(u64),
    Confirm(u64),
}

struct Save {
    source: Source,
    bytes: Vec<u8>,
    hash: [u8; 32],
    phase: Phase,
    id: u64,
    deadline: Instant,
    reply: Option<Result<Payload, String>>,
}

impl Editor {
    pub(super) fn due(&self, now: Instant) -> bool {
        self.opened.is_some()
            || self
                .active
                .as_ref()
                .is_some_and(|s| s.reply.is_some() || now >= s.deadline)
    }

    pub(super) fn expects(&self, generation: u64, id: u64) -> bool {
        self.active
            .as_ref()
            .is_some_and(|s| s.id == id && s.source.generation == generation && s.reply.is_none())
    }

    pub(super) fn receive(&mut self, reply: Reply) {
        if let Some(save) = self.active.as_mut() {
            save.reply = Some(reply.result);
        }
    }
}

impl Source {
    fn same_origin(&self, files: &FileConnection) -> bool {
        files
            .identity
            .as_ref()
            .is_some_and(|(_, boot)| boot == &self.boot)
            && files.token.is_some()
            && files.browser.local == self.local
            && files.workspace.as_ref() == Some(&self.workspace)
            && files.focus.as_ref() == Some(&self.pane)
            && files.browser.document_root() == self.root
            && files.browser.pinned() == files.pinned
            && crate::remote_files::valid(&self.path)
    }

    // Replies and in-flight writes stay bound to the exact issued grant.
    fn matches(&self, files: &FileConnection) -> bool {
        files.token == Some(self.token)
            && files.identity.as_ref().map(|v| v.0) == Some(self.generation)
            && self.same_origin(files)
    }

    fn reauthorize(&mut self, files: &FileConnection) -> Result<(), String> {
        if !self.same_origin(files) {
            return Err("Folder or server changed. Return to the original file and compare".into());
        }
        self.generation = files.identity.as_ref().ok_or("Disconnected")?.0;
        self.token = files.token.ok_or("Folder changed")?;
        Ok(())
    }
}

impl FileConnection {
    pub(super) fn receive_document(
        &mut self,
        token: u64,
        path: String,
        result: Result<Payload, String>,
    ) {
        let (Some((generation, boot)), Some(workspace), Some(pane)) =
            (&self.identity, &self.workspace, &self.focus)
        else {
            self.browser
                .read_only_fallback(path, "Document source unavailable".into());
            return;
        };
        let response = match result {
            Ok(Payload::Edit(response)) => response,
            Err(e) if e == "Folder changed" => return self.folder_changed(),
            Err(e) => return self.browser.read_only_fallback(path, e),
            _ => return self.browser.error("Invalid document reply".into()),
        };
        let source = Source {
            local: self.browser.local,
            boot: boot.clone(),
            workspace: workspace.clone(),
            pane: pane.clone(),
            root: self.browser.document_root().to_owned(),
            path,
            generation: *generation,
            token,
        };
        match Opened::decode(source, self.browser.revision(), response) {
            Ok(opened) => self.editor.opened = Some(opened),
            Err(e) => self.browser.error(e),
        }
    }

    pub(super) fn drive_editor(
        &mut self,
        shell: &mut ClientShellState,
        endpoints: &mut EndpointRegistry,
        supported: bool,
        now: Instant,
        outcome: &mut ClientShellInput,
    ) {
        // Local host retirement can drop the entire FileConnection. The
        // shell ignores this callback unless its request was dispatched by
        // a previous adapter. Never adopt or replay that lost writer.
        if !std::mem::replace(&mut self.editor.attached, true)
            && shell.document_dirty()
            && !shell.linked_save_pending()
        {
            shell.finish_document_save(Err(UNKNOWN.into()));
            outcome.repaint = true;
        }
        if let Some(opened) = self.editor.opened.take() {
            if supported
                && self.browser.visible()
                && shell.dock_is_focused()
                && opened.revision == self.browser.revision()
                && opened.source.matches(self)
            {
                if let Err(e) = opened.install(shell, &mut self.browser) {
                    self.browser.error(e);
                }
                outcome.repaint = true;
            }
        }
        if let Some(mut active) = self.editor.active.take() {
            if !shell.document_dirty() {
                return;
            }
            let result = match active.advance(self, supported, now, endpoints) {
                Ok(None) => {
                    self.editor.active = Some(active);
                    return;
                }
                Ok(Some(version)) => {
                    self.browser.document_saved(&active.source.path);
                    Ok(version)
                }
                Err(e) => Err(e),
            };
            shell.finish_document_save(result);
            outcome.repaint = true;
        } else if let Some((source, version, bytes)) = shell.take_document_save() {
            match Save::start(self, supported, source, version, bytes, now, endpoints) {
                Ok(save) => self.editor.active = Some(save),
                Err(e) => shell.finish_document_save(Err(e)),
            }
            outcome.repaint = true;
        }
    }
}

impl Opened {
    fn decode(source: Source, revision: u64, response: Response) -> Result<Self, String> {
        let (path, bytes, version) = decode_document(response)?;
        if path != source.path {
            return Err("Invalid document identity or size".into());
        }
        Ok(Self {
            source,
            revision,
            bytes,
            version,
        })
    }

    fn install(
        self,
        shell: &mut ClientShellState,
        browser: &mut RemoteBrowser,
    ) -> Result<(), String> {
        let (line, column) = browser.document_position(&self.bytes)?;
        let source = serde_json::to_string(&self.source).map_err(|e| e.to_string())?;
        shell.open_document(
            browser.document_title(self.source.path),
            self.bytes,
            source,
            self.version,
            line,
            column,
        )
    }
}

/// Validate complete bytes and their identity for both Files and link opens.
pub(in crate::client) fn decode_document(
    response: Response,
) -> Result<(String, Vec<u8>, String), String> {
    let Response::Document {
        path,
        version,
        base64,
        size,
        digest: hash,
    } = response
    else {
        return Err("Unexpected edit reply".into());
    };
    if !crate::remote_files::valid(&path)
        || version.trim().is_empty()
        || size > LIMIT
        || base64.len() != size.div_ceil(3) * 4
    {
        return Err("Invalid document identity or size".into());
    }
    let bytes = STANDARD
        .decode(base64)
        .map_err(|_| "Invalid document bytes")?;
    if bytes.len() != size || digest(&bytes) != hash {
        return Err("Incomplete document".into());
    }
    Ok((path, bytes, version))
}

impl Save {
    fn start(
        files: &FileConnection,
        supported: bool,
        source: String,
        version: String,
        bytes: Vec<u8>,
        now: Instant,
        endpoints: &mut EndpointRegistry,
    ) -> Result<Self, String> {
        if !supported {
            return Err("Disconnected or read-only server".into());
        }
        if bytes.len() > LIMIT {
            return Err("Edit exceeds 64 KiB".into());
        }
        let mut source: Source = serde_json::from_str(&source).map_err(|_| "Invalid source")?;
        // Returning to the original pane can rotate its token within one
        // connection. Only an explicit save starts a fresh Begin, which
        // reopens the path and checks the original version before any bytes.
        source.reauthorize(files)?;
        let hash = digest(&bytes);
        let begin = Step::Begin {
            path: source.path.clone(),
            version,
            size: bytes.len(),
            digest: hash,
        };
        let mut save = Self {
            source,
            bytes,
            hash,
            phase: Phase::Begin,
            id: 0,
            deadline: now,
            reply: None,
        };
        save.send(begin, now, endpoints)?;
        Ok(save)
    }

    fn send(
        &mut self,
        step: Step,
        now: Instant,
        endpoints: &mut EndpointRegistry,
    ) -> Result<(), String> {
        self.id = next_id();
        self.deadline = now + TIMEOUT;
        self.reply = None;
        let request = Request {
            id: self.id,
            boot: self.source.boot.clone(),
            action: Action::Edit {
                token: self.source.token,
                step,
            },
        };
        let data = serde_json::to_string(&request).map_err(|e| e.to_string())?;
        if data.len() > files::REQUEST_LIMIT {
            return Err("Save request too large".into());
        }
        if endpoints.send(&ClientMessage::EndpointControl {
            kind: files::REQUEST.into(),
            data,
        }) != EndpointSendOutcome::Sent
        {
            return Err("File connection unavailable".into());
        }
        Ok(())
    }

    fn advance(
        &mut self,
        files: &FileConnection,
        supported: bool,
        now: Instant,
        endpoints: &mut EndpointRegistry,
    ) -> Result<Option<String>, String> {
        let same_connection = files.identity.as_ref().map(|v| v.0) == Some(self.source.generation);
        if !supported || !self.source.matches(files) {
            if let Phase::Commit(operation) | Phase::Confirm(operation) = self.phase {
                // Reconnect can only ask about the old operation, never resume writes.
                if !same_connection && supported && self.source.same_origin(files) {
                    self.source.reauthorize(files)?;
                    self.confirm(operation, now, endpoints)?;
                    return Ok(None);
                }
                if (files.identity.is_none() || files.token.is_none()) && now < self.deadline {
                    self.reply = None;
                    return Ok(None);
                }
                return Err(UNKNOWN.into());
            }
            return Err("Disconnected or folder changed. Changes retained".into());
        }
        if self.reply.is_none() && now < self.deadline {
            return Ok(None);
        }
        let response = match self.reply.take() {
            Some(Ok(Payload::Edit(response))) => Some(response),
            Some(Err(e)) if !matches!(self.phase, Phase::Confirm(_)) => return Err(e),
            _ => None,
        };
        match self.phase {
            Phase::Commit(operation) | Phase::Confirm(operation) => {
                if let Some(Response::Saved {
                    operation: id,
                    version,
                    digest,
                }) = response
                {
                    if id == operation && self.hash == digest && !version.trim().is_empty() {
                        return Ok(Some(version));
                    }
                }
                if matches!(self.phase, Phase::Confirm(_)) {
                    return Err(UNKNOWN.into());
                }
                self.confirm(operation, now, endpoints)?;
            }
            Phase::Begin | Phase::Append(..) => {
                let step = self.next_step(response)?;
                if let Err(error) = self.send(step, now, endpoints) {
                    // A broken stream can report an error after the final
                    // frame reached the server. Keep only the result path.
                    if !matches!(self.phase, Phase::Commit(_)) {
                        return Err(error);
                    }
                }
            }
        }
        Ok(None)
    }

    fn confirm(
        &mut self,
        operation: u64,
        now: Instant,
        endpoints: &mut EndpointRegistry,
    ) -> Result<(), String> {
        self.phase = Phase::Confirm(operation);
        self.send(
            Step::Result {
                operation,
                path: self.source.path.clone(),
            },
            now,
            endpoints,
        )
        .map_err(|_| UNKNOWN.to_owned())
    }

    fn next_step(&mut self, response: Option<Response>) -> Result<Step, String> {
        let Some(Response::Accepted { operation, offset }) = response else {
            return Err("Missing save acknowledgement".into());
        };
        if operation == 0
            || !(self.phase == Phase::Begin && offset == 0
                || self.phase == Phase::Append(operation, offset))
        {
            return Err("Invalid save acknowledgement".into());
        }
        if offset == self.bytes.len() {
            self.phase = Phase::Commit(operation);
            return Ok(Step::Commit { operation });
        }
        let end = (offset + BLOCK).min(self.bytes.len());
        self.phase = Phase::Append(operation, end);
        Ok(Step::Append {
            operation,
            offset,
            base64: STANDARD.encode(&self.bytes[offset..end]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::endpoint::{EndpointNegotiation, EndpointTransport};
    use std::sync::{Arc, Mutex};

    #[derive(Default, Clone)]
    struct Capture(Arc<Mutex<Vec<Request>>>);

    impl EndpointTransport for Capture {
        fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
            if matches!(message, ClientMessage::Detach) {
                return Ok(());
            }
            let ClientMessage::EndpointControl { kind, data } = message else {
                panic!("unexpected message");
            };
            assert_eq!(kind, files::REQUEST);
            assert!(data.len() <= files::REQUEST_LIMIT);
            self.0
                .lock()
                .unwrap()
                .push(serde_json::from_str(data).unwrap());
            Ok(())
        }
    }

    fn source() -> Source {
        Source {
            boot: "boot".into(),
            local: false,
            workspace: "space".into(),
            pane: "pane".into(),
            root: "/project".into(),
            path: "doc".into(),
            generation: 1,
            token: 42,
        }
    }

    fn fixture() -> (FileConnection, EndpointRegistry, Capture) {
        let capture = Capture::default();
        let endpoints = EndpointRegistry::new(capture.clone(), 1, EndpointNegotiation::default());
        let mut files = FileConnection {
            identity: Some((1, "boot".into())),
            token: Some(42),
            focus: Some("pane".into()),
            workspace: Some("space".into()),
            ..Default::default()
        };
        files.browser.set_root("/project".into());
        (files, endpoints, capture)
    }

    #[test]
    fn editor_live_refresh_uses_document_lane_without_reopening_browser() {
        let (mut files, mut endpoints, capture) = fixture();
        let mut shell = ClientShellState::new(crate::client::ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        shell
            .open_document(
                files.browser.document_title("doc".into()),
                b"before".to_vec(),
                serde_json::to_string(&source()).unwrap(),
                "v1".into(),
                0,
                0,
            )
            .unwrap();
        let mut outcome = ClientShellInput::default();
        let now = Instant::now();
        files.drive_live(&mut shell, &mut endpoints, now, true, true, &mut outcome);
        let request = capture.0.lock().unwrap().pop().unwrap();
        assert!(matches!(
            request.action,
            Action::Edit {
                token: 42,
                step: Step::Open { path },
            } if path == "doc"
        ));
        assert!(files.pending.is_none());
        files.receive(
            1,
            Reply {
                id: request.id,
                result: Ok(Payload::Edit(Response::Document {
                    path: "doc".into(),
                    version: "v2".into(),
                    digest: digest(b"after"),
                    size: 5,
                    base64: STANDARD.encode(b"after"),
                })),
            },
        );
        let now = Instant::now();
        files.drive_live(&mut shell, &mut endpoints, now, true, true, &mut outcome);
        assert!(outcome.repaint);
        assert_eq!(shell.live_editor_targets()[0].version, "v2");
        assert!(!files.live.due(now));
        shell.clear_file_preview();
        files.drive_live(
            &mut shell,
            &mut endpoints,
            now + Duration::from_secs(2),
            true,
            true,
            &mut outcome,
        );
        assert!(capture.0.lock().unwrap().is_empty());
    }

    #[test]
    fn remote_workspace_edit_open_rejects_stale_generation_revision_and_token() {
        let (mut files, mut endpoints, _) = fixture();
        let request = |files: &mut FileConnection, endpoints: &mut EndpointRegistry| {
            files.send(
                endpoints,
                Action::Edit {
                    token: 42,
                    step: Step::Open { path: "doc".into() },
                },
            );
            files.pending.as_ref().unwrap().0.id
        };
        let reply = |id| Reply {
            id,
            result: Ok(Payload::Edit(Response::Document {
                path: "doc".into(),
                version: "v".into(),
                digest: digest(b"line"),
                size: 4,
                base64: STANDARD.encode(b"line"),
            })),
        };
        let id = request(&mut files, &mut endpoints);
        files.receive(2, reply(id));
        assert!(files.editor.opened.is_none());
        files.browser.refresh();
        files.receive(1, reply(id));
        assert!(files.editor.opened.is_none());
        let id = request(&mut files, &mut endpoints);
        files.token = Some(43);
        files.receive(1, reply(id));
        assert!(files.editor.opened.is_none());
        files.token = Some(42);
        let id = request(&mut files, &mut endpoints);
        files.receive(1, reply(id));
        assert_eq!(files.editor.opened.unwrap().bytes, b"line");
    }

    #[test]
    fn remote_workspace_edit_complete_only_and_no_provider_substitution() {
        let (mut files, mut endpoints, sent) = fixture();
        let document = |path: &str, size| Response::Document {
            path: path.into(),
            version: "v".into(),
            base64: STANDARD.encode(b"a\r\n"),
            size,
            digest: digest(b"a\r\n"),
        };
        assert!(Opened::decode(source(), 1, document("doc", 2)).is_err());
        assert!(Opened::decode(source(), 1, document("other", 3)).is_err());
        let opened = Opened::decode(source(), 1, document("doc", 3)).unwrap();
        assert_eq!(opened.bytes, b"a\r\n");
        let start = |files: &FileConnection, supported, endpoints: &mut EndpointRegistry| {
            Save::start(
                files,
                supported,
                serde_json::to_string(&source()).unwrap(),
                "v".into(),
                Vec::new(),
                Instant::now(),
                endpoints,
            )
        };
        assert!(start(&files, false, &mut endpoints).is_err());
        files.token = None;
        assert!(start(&files, true, &mut endpoints).is_err());
        files.token = Some(42);
        files.browser.set_root("/changed".into());
        assert!(start(&files, true, &mut endpoints).is_err());
        files.browser.set_root("/project".into());
        files.browser.local = true;
        assert!(start(&files, true, &mut endpoints).is_err());
        files.browser.local = false;
        files.identity = Some((2, "other boot".into()));
        assert!(start(&files, true, &mut endpoints).is_err());
        assert!(sent.0.lock().unwrap().is_empty());
    }

    #[test]
    fn remote_workspace_edit_return_to_original_pane_starts_fresh_version_check() {
        for local in [true, false] {
            let (mut files, mut endpoints, sent) = fixture();
            files.browser.local = local;
            let original = Source { local, ..source() };
            let now = Instant::now();
            let start = |files: &FileConnection, endpoints: &mut EndpointRegistry| {
                Save::start(
                    files,
                    true,
                    serde_json::to_string(&original).unwrap(),
                    "original-version".into(),
                    b"edited".to_vec(),
                    now,
                    endpoints,
                )
            };
            let accepted = |operation| {
                Ok(Payload::Edit(Response::Accepted {
                    operation,
                    offset: 0,
                }))
            };
            let mut old = start(&files, &mut endpoints).unwrap();
            let old_id = old.id;
            files.token = Some(43);
            files.workspace = Some("other".into());
            assert!(start(&files, &mut endpoints).is_err());
            files.workspace = Some(original.workspace.clone());
            files.focus = Some("other-pane".into());
            assert!(start(&files, &mut endpoints).is_err());
            files.focus = Some(original.pane.clone());
            files.browser.set_root("/other".into());
            assert!(start(&files, &mut endpoints).is_err());

            files.browser.set_root(original.root.clone());
            files.token = Some(44);
            old.reply = Some(accepted(7));
            assert!(old.advance(&files, true, now, &mut endpoints).is_err());
            let fresh = start(&files, &mut endpoints).unwrap();
            let id = fresh.id;
            assert_ne!(old_id, id);
            files.editor.active = Some(fresh);
            files.receive(
                1,
                Reply {
                    id: old_id,
                    result: accepted(7),
                },
            );
            assert!(files.editor.active.as_ref().unwrap().reply.is_none());
            files.receive(
                1,
                Reply {
                    id,
                    result: accepted(8),
                },
            );
            let mut fresh = files.editor.active.take().unwrap();
            fresh.advance(&files, true, now, &mut endpoints).unwrap();
            assert_eq!(fresh.phase, Phase::Append(8, 6));

            // A second rotation must not let the old block trigger Commit.
            files.token = Some(45);
            fresh.reply = Some(Ok(Payload::Edit(Response::Accepted {
                operation: 8,
                offset: 6,
            })));
            assert!(fresh.advance(&files, true, now, &mut endpoints).is_err());
            let requests = sent.0.lock().unwrap();
            assert_eq!(requests.len(), 3);
            assert!(matches!(
                &requests[1].action,
                Action::Edit {
                    token: 44,
                    step: Step::Begin { path, version, .. },
                } if path == "doc" && version == "original-version"
            ));
            assert!(matches!(
                requests[2].action,
                Action::Edit {
                    token: 44,
                    step: Step::Append { operation: 8, .. },
                }
            ));
        }
    }

    #[test]
    fn remote_workspace_edit_maximum_blocks_and_lost_receipt_never_replay() {
        let (mut files, mut endpoints, sent) = fixture();
        let now = Instant::now();
        let data = vec![b'x'; LIMIT];
        let mut save = Save::start(
            &files,
            true,
            serde_json::to_string(&source()).unwrap(),
            "v".into(),
            data.clone(),
            now,
            &mut endpoints,
        )
        .unwrap();
        for offset in (0..=LIMIT).step_by(BLOCK) {
            save.reply = Some(Ok(Payload::Edit(Response::Accepted {
                operation: 11,
                offset,
            })));
            assert_eq!(
                save.advance(&files, true, now, &mut endpoints).unwrap(),
                None
            );
        }
        assert_eq!(save.phase, Phase::Commit(11));
        let commit_id = save.id;
        assert_eq!(
            save.advance(&files, true, now + TIMEOUT, &mut endpoints)
                .unwrap(),
            None
        );
        assert_eq!(save.phase, Phase::Confirm(11));
        let id = save.id;
        files.editor.active = Some(save);
        let reply = |id| Reply {
            id,
            result: Ok(Payload::Edit(Response::Saved {
                operation: 11,
                version: "verified".into(),
                digest: digest(&data),
            })),
        };
        files.receive(1, reply(commit_id));
        files.receive(2, reply(id));
        assert!(files.editor.active.as_ref().unwrap().reply.is_none());
        files.receive(1, reply(id));
        let mut save = files.editor.active.take().unwrap();
        assert_eq!(
            save.advance(&files, true, now + TIMEOUT, &mut endpoints)
                .unwrap(),
            Some("verified".into())
        );
        let requests = sent.0.lock().unwrap();
        assert_eq!(requests.len(), LIMIT / BLOCK + 3);
        let mut recovered = Vec::new();
        for request in &requests[1..=LIMIT / BLOCK] {
            let Action::Edit {
                token: 42,
                step: Step::Append { offset, base64, .. },
            } = &request.action
            else {
                panic!("missing block");
            };
            assert_eq!(*offset, recovered.len());
            recovered.extend(STANDARD.decode(base64).unwrap());
        }
        assert_eq!(recovered, data);
        assert!(matches!(
            requests.last().unwrap().action,
            Action::Edit {
                step: Step::Result { operation: 11, .. },
                ..
            }
        ));
    }

    #[test]
    fn remote_workspace_edit_disconnect_only_reauthorizes_result() {
        let (mut files, mut endpoints, sent) = fixture();
        let now = Instant::now();
        let mut save = Save::start(
            &files,
            true,
            serde_json::to_string(&source()).unwrap(),
            "v".into(),
            Vec::new(),
            now,
            &mut endpoints,
        )
        .unwrap();
        save.reply = Some(Ok(Payload::Edit(Response::Accepted {
            operation: 3,
            offset: 0,
        })));
        save.advance(&files, true, now, &mut endpoints).unwrap();
        files.identity = None;
        files.token = None;
        assert_eq!(
            save.advance(&files, false, now, &mut endpoints).unwrap(),
            None
        );
        files.identity = Some((2, "boot".into()));
        files.token = Some(99);
        let mut fresh = EndpointRegistry::new(sent.clone(), 2, EndpointNegotiation::default());
        save.advance(&files, true, now, &mut fresh).unwrap();
        assert!(save
            .advance(&files, true, now + TIMEOUT, &mut fresh)
            .is_err());
        let requests = sent.0.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(matches!(
            requests[2].action,
            Action::Edit {
                token: 99,
                step: Step::Result { operation: 3, .. }
            }
        ));
    }
}

#[cfg(test)]
pub(super) mod matrix;
