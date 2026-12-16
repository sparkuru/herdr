use std::path::PathBuf;

use tracing::{info, warn};

#[cfg(windows)]
use crate::protocol::ClientInputEvent;
use crate::protocol::MAX_CLIPBOARD_IMAGE_PAYLOAD;
use crate::protocol::{ClientClipboardImageTarget, ClientMessage};

use super::{write_to_server, ClientError};

pub(super) fn write_remote_image_to_server(
    stream: &mut impl super::ClientMessageSink,
    target: ClientClipboardImageTarget,
    image: crate::platform::ClipboardImage,
    source: &'static str,
) -> Result<(), ClientError> {
    if image.bytes.len() > MAX_CLIPBOARD_IMAGE_PAYLOAD {
        warn!(
            bytes = image.bytes.len(),
            max = MAX_CLIPBOARD_IMAGE_PAYLOAD,
            source,
            "local image is too large to bridge"
        );
        return Ok(());
    }

    info!(
        bytes = image.bytes.len(),
        extension = image.extension,
        source,
        "bridging local image to remote server"
    );
    write_to_server(
        stream,
        &ClientMessage::ClipboardImage {
            target,
            extension: image.extension.to_owned(),
            data: image.bytes,
        },
    )
    .map_err(ClientError::ConnectionLost)
}

pub(super) fn client_remote_image_paste_key(
    config: &crate::config::Config,
) -> Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)> {
    match config.remote_image_paste_key() {
        Ok(key) => key,
        Err(diagnostic) => {
            warn!(diagnostic = %diagnostic, "local remote image paste key config diagnostic");
            None
        }
    }
}

pub(super) fn endpoint_accepts_local_images(
    remote_client_process: bool,
    endpoint_id: &super::endpoint::ClientEndpointId,
    active_surface_available: bool,
) -> bool {
    active_surface_available && (remote_client_process || !endpoint_id.is_local())
}

#[cfg(unix)]
pub(super) fn should_bridge_clipboard_image_paste(
    data: &[u8],
    is_remote_client: bool,
    remote_image_paste_key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
) -> bool {
    if !is_remote_client {
        return false;
    }
    if data == b"\x1b[200~\x1b[201~" {
        return true;
    }

    let Some(remote_image_paste_key) = remote_image_paste_key else {
        return false;
    };

    let events = crate::raw_input::parse_framed_input(data);
    matches!(
        events.as_slice(),
        [crate::raw_input::RawInputEvent::Key(key)]
            if key.kind == crossterm::event::KeyEventKind::Press
                && crate::config::terminal_key_matches_combo(key, remote_image_paste_key)
    )
}

#[cfg(windows)]
pub(super) fn should_bridge_clipboard_image_events(
    events: &[ClientInputEvent],
    is_remote_client: bool,
    remote_image_paste_key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
) -> bool {
    if !is_remote_client {
        return false;
    }
    if matches!(events, [ClientInputEvent::Paste { text }] if text.is_empty()) {
        return true;
    }

    let Some(remote_image_paste_key) = remote_image_paste_key else {
        return false;
    };
    matches!(
        events,
        [event]
            if matches!(
                event.to_raw_input_event(),
                crate::raw_input::RawInputEvent::Key(key)
                    if key.kind == crossterm::event::KeyEventKind::Press
                        && crate::config::terminal_key_matches_combo(
                            &key,
                            remote_image_paste_key,
                        )
            )
    )
}

#[cfg(unix)]
pub(super) fn read_image_file_from_terminal_drop(
    data: &[u8],
    is_remote_client: bool,
) -> Option<crate::platform::ClipboardImage> {
    let (path, extension) = image_path_from_terminal_drop(data, is_remote_client)?;
    read_image_file(path, extension)
}

#[cfg(windows)]
pub(super) fn read_image_file_from_client_events(
    events: &[ClientInputEvent],
    is_remote_client: bool,
) -> Option<crate::platform::ClipboardImage> {
    let [ClientInputEvent::Paste { text }] = events else {
        return None;
    };
    let text = normalized_terminal_drop_text(text)?;
    let (path, extension) =
        image_path_from_drop_text(strip_matching_path_quotes(text), is_remote_client)?;
    read_image_file(path, extension)
}

fn read_image_file(
    path: PathBuf,
    extension: &'static str,
) -> Option<crate::platform::ClipboardImage> {
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }

    let file = std::fs::File::open(&path).ok()?;
    let bytes =
        match crate::platform::read_limited_reader(file, MAX_CLIPBOARD_IMAGE_PAYLOAD).ok()? {
            crate::platform::LimitedRead::Complete(bytes) => bytes,
            crate::platform::LimitedRead::Empty => return None,
            crate::platform::LimitedRead::Oversized => {
                warn!(
                    max = MAX_CLIPBOARD_IMAGE_PAYLOAD,
                    "local image file drop is too large to bridge"
                );
                return None;
            }
        };

    Some(crate::platform::ClipboardImage { bytes, extension })
}

#[cfg(unix)]
pub(super) fn image_path_from_terminal_drop(
    data: &[u8],
    is_remote_client: bool,
) -> Option<(PathBuf, &'static str)> {
    let bytes = bracketed_paste_payload(data).unwrap_or(data);
    let text = std::str::from_utf8(bytes).ok()?;
    let text = normalized_terminal_drop_text(text)?;
    let text = unescape_terminal_drop_path(strip_matching_path_quotes(text));
    image_path_from_drop_text(&text, is_remote_client)
}

fn normalized_terminal_drop_text(text: &str) -> Option<&str> {
    let text = text.trim_end_matches(['\r', '\n']);
    (!text.is_empty() && !text.contains(['\r', '\n'])).then_some(text)
}

fn image_path_from_drop_text(
    text: &str,
    is_remote_client: bool,
) -> Option<(PathBuf, &'static str)> {
    if !is_remote_client {
        return None;
    }
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return None;
    }
    let extension = recognized_image_extension(path.extension()?.to_str()?)?;
    Some((path, extension))
}

#[cfg(unix)]
fn bracketed_paste_payload(data: &[u8]) -> Option<&[u8]> {
    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";
    data.strip_prefix(START)?.strip_suffix(END)
}

fn strip_matching_path_quotes(text: &str) -> &str {
    if text.len() < 2 {
        return text;
    }

    let bytes = text.as_bytes();
    match (bytes.first(), bytes.last()) {
        (Some(b'\''), Some(b'\'')) | (Some(b'"'), Some(b'"')) => &text[1..text.len() - 1],
        _ => text,
    }
}

#[cfg(unix)]
fn unescape_terminal_drop_path(text: &str) -> String {
    let mut unescaped = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                unescaped.push(escaped);
            } else {
                unescaped.push(ch);
            }
        } else {
            unescaped.push(ch);
        }
    }
    unescaped
}

fn recognized_image_extension(extension: &str) -> Option<&'static str> {
    if extension.eq_ignore_ascii_case("png") {
        Some("png")
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        Some("jpg")
    } else if extension.eq_ignore_ascii_case("gif") {
        Some("gif")
    } else if extension.eq_ignore_ascii_case("webp") {
        Some("webp")
    } else if extension.eq_ignore_ascii_case("bmp") {
        Some("bmp")
    } else {
        None
    }
}

use super::endpoint::{ClientEndpointId, EndpointRegistry, EndpointSendOutcome};
use super::shell::{ImageRecovery, StagedPaneImage};
use super::ClientState;
use crate::protocol::image_receipt::{self, Action, Outcome, Reply, Request};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Receipts {
    serial: u64,
    pending: Option<Pending>,
    latest: Option<Receipt>,
}

struct Receipt {
    endpoint: ClientEndpointId,
    boot: String,
    generation: u64,
    target: ClientClipboardImageTarget,
    image: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Paste,
    Copy,
    Reinsert,
}

struct Pending {
    id: u64,
    operation: Operation,
    deadline: Instant,
}

fn notice(state: &mut ClientState, title: &str, body: &str) {
    if let Some(shell) = state.shell.as_mut() {
        shell.image_notice(title, body);
        state.request_repaint();
    }
}

fn control(endpoints: &mut EndpointRegistry, request: &Request) -> bool {
    let Ok(data) = serde_json::to_string(request) else {
        return false;
    };
    data.len() <= image_receipt::LIMIT
        && endpoints.send(&ClientMessage::EndpointControl {
            kind: image_receipt::REQUEST.into(),
            data,
        }) == EndpointSendOutcome::Sent
}

impl Receipts {
    fn start(&mut self, operation: Operation) {
        self.serial = self.serial.saturating_add(1);
        self.pending = Some(Pending {
            id: self.serial,
            operation,
            deadline: Instant::now() + Duration::from_secs(15),
        });
    }

    fn clear_image(&mut self, state: &mut ClientState) {
        self.latest = None;
        if let Some(shell) = state.shell.as_mut() {
            shell.staged_image = None;
        }
    }

    fn unknown(&mut self, state: &mut ClientState) {
        self.pending = None;
        self.clear_image(state);
        notice(
            state,
            "Image paste result unknown",
            "No receipt · check the target before retrying",
        );
    }

    pub(super) fn send(
        &mut self,
        state: &mut ClientState,
        endpoints: &mut EndpointRegistry,
        target: ClientClipboardImageTarget,
        image: crate::platform::ClipboardImage,
        source: &'static str,
    ) -> Result<(), ClientError> {
        if image.bytes.len() > MAX_CLIPBOARD_IMAGE_PAYLOAD {
            notice(state, "Image not sent", "Image exceeds the clipboard limit");
            return Ok(());
        }
        if self.pending.is_some() {
            notice(
                state,
                "Image not sent",
                "Waiting for the previous image receipt",
            );
            return Ok(());
        }
        let endpoint = endpoints.active_id().clone();
        let Some(connection) = endpoints.connection(&endpoint) else {
            self.unknown(state);
            return Ok(());
        };
        if !connection
            .negotiation
            .supports_capability(image_receipt::CAPABILITY)
        {
            write_remote_image_to_server(endpoints, target, image, source)?;
            self.unknown(state);
            return Ok(());
        }
        let generation = connection.generation;
        let Some((boot, _)) = state
            .shell
            .as_ref()
            .and_then(|s| s.endpoint_snapshot_identity(&endpoint, generation))
        else {
            notice(
                state,
                "Image not sent",
                "Waiting for a current server snapshot",
            );
            return Ok(());
        };
        self.start(Operation::Paste);
        let request = Request {
            boot: boot.into(),
            id: self.serial,
            action: Action::Begin {
                target: target.clone(),
            },
        };
        self.clear_image(state);
        self.latest = Some(Receipt {
            endpoint,
            boot: request.boot.clone(),
            generation,
            target: target.clone(),
            image: self.serial,
        });
        if !control(endpoints, &request)
            || endpoints.send(&ClientMessage::ClipboardImage {
                target,
                extension: image.extension.into(),
                data: image.bytes,
            }) != EndpointSendOutcome::Sent
        {
            self.unknown(state);
            return Ok(());
        }
        notice(
            state,
            "Staging image…",
            "Temporary until disconnect · use Upload to keep",
        );
        Ok(())
    }

    pub(super) fn tick(
        &mut self,
        state: &mut ClientState,
        endpoints: &EndpointRegistry,
        now: Instant,
        delay: Duration,
    ) -> Duration {
        let Some(receipt) = self.latest.as_ref() else {
            return delay;
        };
        if endpoints.active_id() != &receipt.endpoint
            || !endpoints.accepts(&receipt.endpoint, receipt.generation)
            || (self.pending.is_some()
                && state
                    .shell
                    .as_ref()
                    .and_then(|s| {
                        s.endpoint_snapshot_identity(&receipt.endpoint, receipt.generation)
                    })
                    .is_none_or(|(boot, _)| boot != receipt.boot))
        {
            if self.pending.is_some() {
                self.unknown(state);
            } else {
                self.clear_image(state);
            }
            return delay;
        }
        let Some(pending) = self.pending.as_ref() else {
            return delay;
        };
        if pending.deadline <= now {
            self.unknown(state);
            return delay;
        }
        delay.min(pending.deadline.duration_since(now))
    }

    pub(super) fn recover(
        &mut self,
        state: &mut ClientState,
        endpoints: &mut EndpointRegistry,
        target: &ClientClipboardImageTarget,
        key: &crate::input::TerminalKey,
    ) -> bool {
        use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
        if key.modifiers != (KeyModifiers::CONTROL | KeyModifiers::ALT) {
            return false;
        }
        let request = match key.code {
            KeyCode::Char('y') => ImageRecovery::Copy,
            KeyCode::Char('i') => ImageRecovery::Reinsert,
            _ => return false,
        };
        if self.latest.is_none() {
            return false;
        }
        if key.kind == KeyEventKind::Press {
            self.recover_image(state, endpoints, target, request);
        }
        true
    }

    pub(super) fn recover_from_menu(
        &mut self,
        state: &mut ClientState,
        endpoints: &mut EndpointRegistry,
        remote_client_process: bool,
        activation_pending: bool,
    ) {
        let Some(shell) = state.shell.as_mut() else {
            return;
        };
        let Some(staged) = shell.staged_image.as_mut() else {
            return;
        };
        let Some(request) = staged.request.take() else {
            return;
        };
        if activation_pending
            || self.latest.as_ref().is_none_or(|r| r.image != staged.image)
            || !endpoint_accepts_local_images(
                remote_client_process,
                endpoints.active_id(),
                endpoints.active_surface_available(),
            )
        {
            return;
        }
        if let Some(target) = shell.clipboard_image_target() {
            self.recover_image(state, endpoints, &target, request);
        }
    }

    fn recover_image(
        &mut self,
        state: &mut ClientState,
        endpoints: &mut EndpointRegistry,
        target: &ClientClipboardImageTarget,
        request: ImageRecovery,
    ) {
        let Some(receipt) = self.latest.as_ref() else {
            return;
        };
        if self.pending.is_some() {
            return;
        }
        if &receipt.target != target
            || endpoints.active_id() != &receipt.endpoint
            || !endpoints.accepts(&receipt.endpoint, receipt.generation)
            || state
                .shell
                .as_ref()
                .and_then(|s| s.endpoint_snapshot_identity(&receipt.endpoint, receipt.generation))
                .is_none_or(|(boot, _)| boot != receipt.boot)
        {
            notice(
                state,
                "Image action unavailable",
                "Return to the original terminal",
            );
            return;
        }
        let image = receipt.image;
        let (operation, action) = match request {
            ImageRecovery::Copy => (Operation::Copy, Action::Copy { image }),
            ImageRecovery::Reinsert => (Operation::Reinsert, Action::Reinsert { image }),
        };
        let boot = receipt.boot.clone();
        self.start(operation);
        if !control(
            endpoints,
            &Request {
                boot,
                id: self.serial,
                action,
            },
        ) {
            self.unknown(state);
        }
    }

    pub(super) fn receive(
        &mut self,
        state: &mut ClientState,
        endpoint: &ClientEndpointId,
        generation: u64,
        data: &str,
    ) {
        let (Some(receipt), Some(pending)) = (&self.latest, &self.pending) else {
            return;
        };
        if data.len() > image_receipt::LIMIT
            || &receipt.endpoint != endpoint
            || generation != receipt.generation
        {
            return;
        }
        let Ok(Reply { boot, id, result }) = serde_json::from_str(data) else {
            return;
        };
        if id != pending.id || boot != receipt.boot {
            return;
        }
        let operation = pending.operation;
        self.pending = None;
        match result {
            Outcome::StageFailed if operation == Operation::Paste => {
                self.clear_image(state);
                notice(
                    state,
                    "Image staging failed",
                    "Path not queued · check remote storage",
                );
            }
            Outcome::Rejected => {
                if operation == Operation::Paste {
                    self.clear_image(state);
                }
                notice(
                    state,
                    "Image request rejected",
                    "Check the target · no path queued",
                );
            }
            Outcome::Expired => {
                self.clear_image(state);
                notice(state, "Image expired", "Temporary file unavailable");
            }
            Outcome::Staged { queued } if operation != Operation::Copy => {
                if let (Some(shell), ClientClipboardImageTarget::Pane(pane_id)) =
                    (state.shell.as_mut(), &receipt.target)
                {
                    shell.staged_image = Some(StagedPaneImage {
                        pane_id: pane_id.clone(),
                        image: receipt.image,
                        request: None,
                    });
                }
                let title = if queued {
                    "Image staged · path queued"
                } else {
                    "Image staged · path not queued"
                };
                let hint = match &receipt.target {
                    ClientClipboardImageTarget::Pane(_) => "Temporary · right-click pane for path",
                    ClientClipboardImageTarget::Popup(_)
                    | ClientClipboardImageTarget::DirectTerminal => {
                        "Ctrl+Alt+Y copy · Ctrl+Alt+I reinsert · temporary"
                    }
                };
                notice(state, title, hint);
            }
            Outcome::CopyPath(path)
                if operation == Operation::Copy
                    && !path.is_empty()
                    && path.len() <= 8192
                    && !path.chars().any(char::is_control)
                    && state
                        .shell
                        .as_ref()
                        .and_then(|s| s.clipboard_image_target())
                        .as_ref()
                        == Some(&receipt.target) =>
            {
                let title = if crate::selection::write_osc52_bytes(path.as_bytes()) {
                    "Image path sent to clipboard"
                } else {
                    "Clipboard unavailable"
                };
                notice(
                    state,
                    title,
                    "Disconnect removes the image · use Upload to keep",
                );
            }
            _ => self.unknown(state),
        }
    }
}

#[cfg(test)]
mod receipt_tests {
    use super::*;

    #[test]
    fn stale_receipts_cannot_authorize_recovery_and_expiry_revokes_it() {
        let mut state = ClientState::test_new();
        let endpoint = ClientEndpointId::Local;
        let mut receipts = Receipts {
            latest: Some(Receipt {
                endpoint: endpoint.clone(),
                generation: 4,
                boot: "current".into(),
                target: ClientClipboardImageTarget::Pane("1".into()),
                image: 1,
            }),
            ..Default::default()
        };
        receipts.start(Operation::Paste);
        let reply = |boot: &str, id, result| {
            serde_json::to_string(&Reply {
                boot: boot.into(),
                id,
                result,
            })
            .unwrap()
        };
        for (boot, generation, id) in [("old", 4, 1), ("current", 3, 1), ("current", 4, 2)] {
            receipts.receive(
                &mut state,
                &endpoint,
                generation,
                &reply(boot, id, Outcome::Expired),
            );
            assert!(receipts.pending.is_some());
        }
        receipts.receive(
            &mut state,
            &endpoint,
            4,
            &reply("current", 1, Outcome::Staged { queued: false }),
        );
        assert!(receipts.pending.is_none());
        assert_eq!(receipts.latest.as_ref().unwrap().image, 1);
        let staged = state.shell.as_ref().unwrap().staged_image.as_ref().unwrap();
        assert_eq!(staged.pane_id, "1");
        assert_eq!(staged.image, 1);
        receipts.start(Operation::Reinsert);
        receipts.receive(
            &mut state,
            &endpoint,
            4,
            &reply("current", 2, Outcome::Expired),
        );
        assert!(receipts.latest.is_none());
        assert!(state.shell.as_ref().unwrap().staged_image.is_none());
        assert!(receipts.pending.is_none());
    }
}
