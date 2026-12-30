//! Notes request queue, timed transport and endpoint-local reconciliation.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::Session;
use crate::client::endpoint::{ClientEndpointId, EndpointRegistry, EndpointSendOutcome};
use crate::client::shell::ClientShellState;
use crate::protocol::files::notes as wire;
use crate::protocol::files::{self, Action, Payload, Request};
use crate::protocol::ClientMessage;

pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const RETRY_DELAY: Duration = Duration::from_millis(500);
const CAPABILITY_STATUS: &str = "Notes unavailable on this server";
const UNAVAILABLE_STATUS: &str = "Endpoint unavailable — draft kept";
const DISCONNECTED_STATUS: &str = "Disconnected — draft kept";
const BUSY_ERROR: &str = "Notes busy; retry";
const MAX_BUSY_READ_RETRIES: u8 = 3;

#[derive(Clone, Debug)]
pub(super) enum OpKind {
    Read { scope: wire::Scope },
    Write { scope: wire::Scope },
    Transfer { remove: bool },
    Trash,
    Restore { scope: wire::Scope, id: String },
    Delete,
    Insert,
}

impl OpKind {
    fn replay_on_uncertain(&self) -> bool {
        matches!(
            self,
            Self::Read { .. } | Self::Write { .. } | Self::Transfer { .. }
        )
    }
}

pub(super) struct PendingOp {
    pub(super) command: wire::Command,
    pub(super) kind: OpKind,
}

struct InFlight {
    id: u64,
    generation: u64,
    op: PendingOp,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Sync {
    queue: VecDeque<PendingOp>,
    in_flight: Option<InFlight>,
    retry_at: Option<Instant>,
    wake: bool,
    needs_resync: bool,
    busy_read_retries: u8,
    busy_read_wait: bool,
}

impl Sync {
    pub(super) fn enqueue(&mut self, op: PendingOp) {
        self.queue.push_back(op);
        if !self.busy_read_wait {
            self.wake = true;
            self.retry_at = None;
        }
    }

    pub(super) fn enqueue_read(&mut self, scope: wire::Scope) {
        let op = PendingOp {
            command: wire::Command::Read(scope.clone()),
            kind: OpKind::Read { scope },
        };
        self.enqueue(op);
    }

    pub(super) fn enqueue_write(&mut self, note: wire::Note) -> bool {
        let scope = note.scope.clone();
        if self.in_flight.as_ref().is_some_and(
            |flight| matches!(&flight.op.kind, OpKind::Write { scope: active } if active == &scope),
        ) {
            return false;
        }
        let pending = PendingOp {
            command: wire::Command::Write(note),
            kind: OpKind::Write {
                scope: scope.clone(),
            },
        };
        if let Some(existing) = self
            .queue
            .iter_mut()
            .find(|op| matches!(&op.kind, OpKind::Write { scope: queued } if queued == &scope))
        {
            *existing = pending;
        } else {
            self.queue.push_back(pending);
        }
        if !self.busy_read_wait {
            self.wake = true;
            self.retry_at = None;
        }
        true
    }

    pub(super) fn remove_writes(&mut self, scope: &wire::Scope) {
        self.queue
            .retain(|op| !matches!(&op.kind, OpKind::Write { scope: queued } if queued == scope));
    }

    pub(super) fn in_flight_write_scope(&self) -> Option<wire::Scope> {
        self.in_flight
            .as_ref()
            .and_then(|flight| match &flight.op.kind {
                OpKind::Write { scope } => Some(scope.clone()),
                _ => None,
            })
    }

    pub(super) fn has_pending_write(&self, scope: &wire::Scope) -> bool {
        self.queue
            .iter()
            .any(|op| matches!(&op.kind, OpKind::Write { scope: queued } if queued == scope))
            || self.in_flight.as_ref().is_some_and(|flight| {
                matches!(&flight.op.kind, OpKind::Write { scope: queued } if queued == scope)
            })
    }

    #[cfg(test)]
    pub(super) fn queued_commands(&self) -> Vec<wire::Command> {
        self.queue.iter().map(|op| op.command.clone()).collect()
    }

    fn after_finish(&mut self) {
        if !self.queue.is_empty() {
            self.wake = true;
            self.retry_at = None;
        }
    }

    #[cfg(test)]
    pub(super) fn queued_write_note(&self, scope: &wire::Scope) -> Option<wire::Note> {
        self.queue.iter().find_map(|op| match &op.command {
            wire::Command::Write(note) if &note.scope == scope => Some(note.clone()),
            _ => None,
        })
    }

    #[cfg(test)]
    pub(super) fn queued_write_text(&self, scope: &wire::Scope) -> Option<String> {
        self.queued_write_note(scope).map(|note| note.text)
    }
}

fn session_has_work(session: &Session) -> bool {
    !session.sync.queue.is_empty()
        || session.sync.in_flight.is_some()
        || session.docs.values().any(|document| {
            document.loading || document.dirty || !document.pending_append.is_empty()
        })
}

fn detach_session(session: &mut Session, now: Instant) -> Option<String> {
    let mut status = None;
    if let Some(in_flight) = session.sync.in_flight.take() {
        if in_flight.op.kind.replay_on_uncertain() {
            session.sync.queue.push_front(in_flight.op);
        } else {
            status = Some(uncertain_status(&in_flight.op.kind, "connection lost"));
        }
    }
    if status.is_none() && session_has_work(session) {
        status = Some(DISCONNECTED_STATUS.to_owned());
    }
    session.sync.needs_resync = true;
    session.sync.wake = false;
    session.sync.retry_at = Some(now + RETRY_DELAY);
    status
}

fn replay_status(kind: &OpKind, stale: bool, reason: &str) -> String {
    if stale {
        match kind {
            OpKind::Read { .. } => "Connection changed — reloading note…".to_owned(),
            OpKind::Write { .. } => "Connection changed — draft kept".to_owned(),
            OpKind::Transfer { .. } => "Connection changed — retrying transfer".to_owned(),
            _ => format!("{reason} — retrying"),
        }
    } else {
        match kind {
            OpKind::Read { .. } => "Note load timed out — retrying".to_owned(),
            OpKind::Write { .. } => "Save timed out — draft kept; retrying".to_owned(),
            OpKind::Transfer { .. } => "Transfer timed out — retrying".to_owned(),
            _ => format!("{reason} — retrying"),
        }
    }
}

fn uncertain_status(kind: &OpKind, reason: &str) -> String {
    match kind {
        OpKind::Insert => {
            format!("Insert result unknown ({reason}); text ready to copy")
        }
        OpKind::Restore { .. } => {
            format!("Restore result unknown ({reason}); check the target note")
        }
        OpKind::Trash => format!("Trash result unknown ({reason}); check the list"),
        OpKind::Delete => format!("Delete result unknown ({reason}); check the list"),
        _ => format!("{reason}; check the note before retrying"),
    }
}

impl ClientShellState {
    fn set_panel_status(&mut self, status: &str) -> bool {
        if self.notes.status == status {
            false
        } else {
            self.notes.status = status.to_owned();
            true
        }
    }

    pub(crate) fn notes_expects(
        &self,
        endpoint: &ClientEndpointId,
        generation: u64,
        id: u64,
    ) -> bool {
        self.notes.endpoint.as_ref() == Some(endpoint)
            && self
                .notes
                .session
                .sync
                .in_flight
                .as_ref()
                .is_some_and(|flight| flight.id == id && flight.generation == generation)
    }

    pub(crate) fn notes_receive(
        &mut self,
        endpoint: &ClientEndpointId,
        generation: u64,
        id: u64,
        result: Result<Payload, String>,
    ) {
        let now = Instant::now();
        if !self.notes_expects(endpoint, generation, id) {
            return;
        }
        let Some(in_flight) = self.notes.session.sync.in_flight.take() else {
            return;
        };
        // The editor can change after this command was sent.
        let result = match result {
            Ok(Payload::Notes(reply)) => match (&in_flight.op.command, &reply) {
                (wire::Command::Write(sent), wire::Reply::Current(received))
                    if sent.scope != received.scope
                        || sent.key != received.key
                        || sent.version.checked_add(1) != Some(received.version)
                        || sent.text != received.text =>
                {
                    Err("Notes server returned a mismatched write receipt".to_owned())
                }
                _ => Ok(reply),
            },
            Ok(_) => Err("Notes server returned an unexpected reply".to_owned()),
            Err(error) => Err(error),
        };
        let is_read = matches!(&in_flight.op.kind, OpKind::Read { .. });
        let busy = matches!(&result, Err(error) if error == BUSY_ERROR);
        if is_read && busy {
            let sync = &mut self.notes.session.sync;
            if sync.busy_read_retries < MAX_BUSY_READ_RETRIES {
                sync.busy_read_retries += 1;
                sync.busy_read_wait = true;
                sync.queue.push_front(in_flight.op);
                sync.wake = false;
                sync.retry_at = Some(now + RETRY_DELAY);
                return;
            }
            sync.busy_read_retries = 0;
            sync.busy_read_wait = false;
        }
        self.notes.session.sync.after_finish();
        if is_read {
            self.notes.session.sync.busy_read_retries = 0;
            self.notes.session.sync.busy_read_wait = false;
        }
        self.notes.apply_result(in_flight.op.kind, result, now);
    }

    pub(crate) fn notes_disconnected(&mut self, endpoint: &ClientEndpointId) {
        let now = Instant::now();
        if self.notes.endpoint.as_ref() == Some(endpoint) {
            if let Some(status) = detach_session(&mut self.notes.session, now) {
                self.notes.status = status;
            }
        } else if let Some(stored) = self.notes.endpoints.get_mut(endpoint) {
            if let Some(status) = detach_session(&mut stored.session, now) {
                stored.status = status;
            }
        }
    }

    pub(crate) fn notes_deadline(&self, now: Instant) -> Option<Instant> {
        if self.notes.session.sync.wake {
            return Some(now);
        }
        let mut next: Option<Instant> = None;
        for document in self.notes.session.docs.values() {
            if let Some(deadline) = document.save_deadline {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        let sync = &self.notes.session.sync;
        if let Some(in_flight) = &sync.in_flight {
            let deadline = in_flight.deadline;
            next = Some(next.map_or(deadline, |current| current.min(deadline)));
        }
        if let Some(retry) = sync.retry_at {
            next = Some(next.map_or(retry, |current| current.min(retry)));
        }
        next
    }

    pub(crate) fn notes_pump(&mut self, endpoints: &mut EndpointRegistry, now: Instant) -> bool {
        let active = endpoints.active_id().clone();
        self.notes.bind(&active);
        let mut changed = self.notes.collect_due_writes(now);
        let Some(endpoint) = self.notes.endpoint.clone() else {
            return changed;
        };
        let connection = endpoints.connection(&endpoint).map(|connection| {
            (
                connection.generation,
                connection.negotiation.supports_capability(wire::CAPABILITY),
            )
        });
        let Some((generation, supported)) = connection else {
            let active_work = self.notes.visible || session_has_work(&self.notes.session);
            if active_work {
                if self.set_panel_status(UNAVAILABLE_STATUS) {
                    changed = true;
                }
                self.notes.session.sync.wake = false;
                self.notes.session.sync.retry_at = Some(now + RETRY_DELAY);
            } else {
                self.notes.session.sync.wake = false;
                self.notes.session.sync.retry_at = None;
            }
            return changed;
        };
        if !supported {
            let active_work = self.notes.visible || session_has_work(&self.notes.session);
            if active_work {
                if self.set_panel_status(CAPABILITY_STATUS) {
                    changed = true;
                }
            } else if self.notes.status == CAPABILITY_STATUS {
                self.notes.status.clear();
                changed = true;
            }
            self.notes.session.sync.wake = false;
            self.notes.session.sync.retry_at = None;
            return changed;
        }
        if self.notes.status == CAPABILITY_STATUS || self.notes.status == UNAVAILABLE_STATUS {
            self.notes.status.clear();
            changed = true;
        }
        if self.notes.session.sync.needs_resync {
            self.notes.session.sync.needs_resync = false;
            if self.notes.prepare_reconnect(now) {
                changed = true;
            }
            if self.notes.collect_due_writes(now) {
                changed = true;
            }
        }
        if self.notes.session.sync.wake {
            self.notes.session.sync.wake = false;
            self.notes.session.sync.retry_at = None;
        } else if let Some(retry) = self.notes.session.sync.retry_at {
            if now < retry {
                return changed;
            }
            self.notes.session.sync.retry_at = None;
        }
        let mut status = None;
        if self.notes.session.sync.in_flight.is_some() {
            let expired = self
                .notes
                .session
                .sync
                .in_flight
                .as_ref()
                .is_some_and(|flight| now >= flight.deadline);
            let stale = self
                .notes
                .session
                .sync
                .in_flight
                .as_ref()
                .is_some_and(|flight| flight.generation != generation);
            if !expired && !stale {
                return changed;
            }
            let Some(in_flight) = self.notes.session.sync.in_flight.take() else {
                return changed;
            };
            let replay = in_flight.op.kind.replay_on_uncertain();
            let reason = if stale {
                "connection changed"
            } else {
                "request timed out"
            };
            if replay {
                let next_status = replay_status(&in_flight.op.kind, stale, reason);
                self.notes.session.sync.queue.push_front(in_flight.op);
                if stale {
                    self.notes.session.sync.wake = true;
                    self.notes.session.sync.retry_at = None;
                } else {
                    self.notes.session.sync.wake = false;
                    self.notes.session.sync.retry_at = Some(now + RETRY_DELAY);
                }
                status = Some(next_status);
            } else {
                status = Some(uncertain_status(&in_flight.op.kind, reason));
                if !self.notes.session.sync.queue.is_empty() {
                    self.notes.session.sync.wake = true;
                    self.notes.session.sync.retry_at = None;
                }
            }
        }
        if let Some(status) = status {
            if self.set_panel_status(&status) {
                changed = true;
            }
            if self.notes.session.sync.in_flight.is_some() {
                return changed;
            }
            if !self.notes.session.sync.wake
                && self
                    .notes
                    .session
                    .sync
                    .retry_at
                    .is_some_and(|retry| now < retry)
            {
                return changed;
            }
        }
        if self.notes.session.sync.in_flight.is_some() {
            return changed;
        }
        if self.notes.session.sync.queue.is_empty() {
            return changed;
        }
        let Some((boot, _)) = self.endpoint_snapshot_identity(&endpoint, generation) else {
            self.notes.session.sync.wake = false;
            self.notes.session.sync.retry_at = Some(now + RETRY_DELAY);
            return changed;
        };
        let boot = boot.to_owned();
        self.notes.session.sync.wake = false;
        self.notes.session.sync.busy_read_wait = false;
        let Some(op) = self.notes.session.sync.queue.pop_front() else {
            return changed;
        };
        let id = crate::client::file_connection::next_id();
        let request = Request {
            boot,
            id,
            action: Action::Notes(op.command.clone()),
        };
        let data = match serde_json::to_string(&request) {
            Ok(data) => data,
            Err(_) => {
                self.notes.apply_result(
                    op.kind,
                    Err("Could not encode notes request".to_owned()),
                    now,
                );
                return true;
            }
        };
        if data.len() > files::LIMIT {
            self.notes.apply_result(
                op.kind,
                Err("Notes request exceeds transport limit".to_owned()),
                now,
            );
            return true;
        }
        let message = ClientMessage::EndpointControl {
            kind: files::REQUEST.into(),
            data,
        };
        if endpoints.send_to(&endpoint, &message) == EndpointSendOutcome::Sent {
            let write_status = matches!(&op.kind, OpKind::Write { .. });
            self.notes.session.sync.in_flight = Some(InFlight {
                id,
                generation,
                op,
                deadline: now + REQUEST_TIMEOUT,
            });
            if write_status && self.set_panel_status("Saving…") {
                changed = true;
            }
        } else {
            self.notes.session.sync.queue.push_front(op);
            self.notes.session.sync.wake = false;
            self.notes.session.sync.retry_at = Some(now + RETRY_DELAY);
            if self.set_panel_status(UNAVAILABLE_STATUS) {
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(scope: wire::Scope, version: u64, text: &str) -> wire::Note {
        wire::Note {
            scope,
            key: "stable-key".to_owned(),
            version,
            text: text.to_owned(),
        }
    }

    #[test]
    fn write_queue_coalesces_and_uncertain_side_effects_are_not_replayed() {
        let mut sync = Sync::default();
        let scope = wire::Scope::Global;
        assert!(sync.enqueue_write(note(scope.clone(), 1, "a")));
        assert!(sync.enqueue_write(note(scope.clone(), 1, "ab")));
        assert_eq!(sync.queue.len(), 1);
        assert_eq!(sync.queued_write_text(&scope).as_deref(), Some("ab"));

        let pending = sync.queue.pop_front().expect("queued write");
        sync.in_flight = Some(InFlight {
            id: 1,
            generation: 1,
            op: pending,
            deadline: Instant::now(),
        });
        sync.wake = false;
        assert!(!sync.enqueue_write(note(scope.clone(), 1, "abc")));
        assert!(!sync.wake);

        assert!(OpKind::Read {
            scope: scope.clone()
        }
        .replay_on_uncertain());
        assert!(OpKind::Write {
            scope: scope.clone()
        }
        .replay_on_uncertain());
        assert!(OpKind::Transfer { remove: true }.replay_on_uncertain());
        assert!(!OpKind::Insert.replay_on_uncertain());
        assert!(!OpKind::Restore {
            scope: scope.clone(),
            id: "trash-1".to_owned(),
        }
        .replay_on_uncertain());
        assert!(!OpKind::Trash.replay_on_uncertain());
    }

    #[test]
    fn disconnect_keeps_draft_and_does_not_replay_uncertain_insert() {
        let mut panel = super::super::Panel::default();
        panel.bind(&ClientEndpointId::Local);
        let scope = wire::Scope::Global;
        let now = Instant::now();
        panel.load(scope.clone());
        panel.apply_result(
            OpKind::Read {
                scope: scope.clone(),
            },
            Ok(wire::Reply::Current(note(scope.clone(), 1, "base"))),
            now,
        );
        if let Some(editor) = panel.editor(&scope) {
            editor.note_replace("draft".to_owned());
        }
        panel.changed(&scope);
        let status = detach_session(&mut panel.session, now);
        assert_eq!(status.as_deref(), Some(DISCONNECTED_STATUS));
        let document = panel.session.docs.get(&scope).expect("document");
        assert!(document.dirty);
        assert_eq!(document.editor.note_text(), "draft");
        assert!(panel.session.sync.needs_resync);

        let op = PendingOp {
            command: wire::Command::Insert {
                pane_id: "pane_1".to_owned(),
                text: "echo ok".to_owned(),
            },
            kind: OpKind::Insert,
        };
        panel.session.sync.in_flight = Some(InFlight {
            id: 9,
            generation: 1,
            op,
            deadline: now + REQUEST_TIMEOUT,
        });
        let status = detach_session(&mut panel.session, now).expect("status");
        assert!(status.contains("Insert result unknown"));
        assert!(panel
            .session
            .sync
            .queue
            .iter()
            .all(|op| !matches!(op.kind, OpKind::Insert)));
    }

    fn shell(endpoint: &ClientEndpointId) -> ClientShellState {
        use crate::client::shell::ClientShellConfig;
        use crate::config::Config;

        let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        state.notes.bind(endpoint);
        state
    }

    fn install_in_flight(state: &mut ClientShellState, id: u64) {
        let sync = &mut state.notes.session.sync;
        let op = sync.queue.pop_front().expect("queued notes op");
        sync.in_flight = Some(InFlight {
            id,
            generation: 1,
            op,
            deadline: Instant::now() + REQUEST_TIMEOUT,
        });
        sync.wake = false;
    }

    fn load_ok(state: &mut ClientShellState, endpoint: &ClientEndpointId, scope: wire::Scope) {
        state.notes.load(scope.clone());
        install_in_flight(state, 1);
        state.notes_receive(
            endpoint,
            1,
            1,
            Ok(Payload::Notes(wire::Reply::Current(note(scope, 1, "base")))),
        );
    }

    fn write_in_flight(scope: &wire::Scope, version: u64) -> ClientShellState {
        let endpoint = ClientEndpointId::Local;
        let mut state = shell(&endpoint);
        state.notes.load(scope.clone());
        install_in_flight(&mut state, 1);
        state.notes_receive(
            &endpoint,
            1,
            1,
            Ok(Payload::Notes(wire::Reply::Current(note(
                scope.clone(),
                version,
                "base",
            )))),
        );
        state
            .notes
            .editor(scope)
            .expect("loaded editor")
            .note_replace("sent".to_owned());
        state.notes.changed(scope);
        state.notes.save(scope);
        install_in_flight(&mut state, 2);
        state
    }

    #[test]
    fn write_receipts_match_the_sent_snapshot_before_reporting_saved() {
        let endpoint = ClientEndpointId::Local;
        let scope = wire::Scope::Global;
        let valid = note(scope.clone(), 2, "sent");
        let cases = [
            (
                "scope",
                1,
                wire::Note {
                    scope: wire::Scope::Workspace("other".to_owned()),
                    ..valid.clone()
                },
            ),
            (
                "key",
                1,
                wire::Note {
                    key: "other-key".to_owned(),
                    ..valid.clone()
                },
            ),
            ("version", 1, note(scope.clone(), 1, "sent")),
            ("text", 1, note(scope.clone(), 2, "newer draft")),
            ("overflow", u64::MAX, note(scope.clone(), 0, "sent")),
        ];
        for (case, version, received) in cases {
            let mut state = write_in_flight(&scope, version);
            state
                .notes
                .editor(&scope)
                .expect("loaded editor")
                .note_replace("newer draft".to_owned());
            state.notes.changed(&scope);
            state.notes_receive(
                &endpoint,
                1,
                2,
                Ok(Payload::Notes(wire::Reply::Current(received))),
            );

            let document = state.notes.session.docs.get(&scope).expect("document");
            assert_eq!(document.editor.note_text(), "newer draft", "{case}");
            assert!(document.dirty, "{case}");
            assert_eq!(document.baseline, "base", "{case}");
            assert_eq!(
                document.server.as_ref(),
                Some(&note(scope.clone(), version, "base")),
                "{case}"
            );
            assert!(document.save_deadline.is_none(), "{case}");
            assert_eq!(
                state.notes.status, "Save failed: Notes server returned a mismatched write receipt",
                "{case}"
            );
            assert!(state.notes.session.sync.in_flight.is_none(), "{case}");
            assert!(state.notes.session.sync.queue.is_empty(), "{case}");
        }

        let mut state = write_in_flight(&scope, 1);
        let other_endpoint = ClientEndpointId::Ssh(
            crate::client::endpoint::ProfileId::parse("0123456789abcdef0123456789abcdef")
                .expect("profile"),
        );
        for (source, generation, id) in [
            (&other_endpoint, 1, 2),
            (&endpoint, 2, 2),
            (&endpoint, 1, 3),
        ] {
            state.notes_receive(
                source,
                generation,
                id,
                Ok(Payload::Notes(wire::Reply::Current(note(
                    scope.clone(),
                    2,
                    "wrong receipt",
                )))),
            );
            assert!(state.notes.session.sync.in_flight.is_some());
            assert_eq!(state.notes.status, "Saving…");
        }
        state.notes_receive(
            &endpoint,
            1,
            2,
            Ok(Payload::Notes(wire::Reply::Current(valid.clone()))),
        );
        let document = state.notes.session.docs.get(&scope).expect("document");
        assert_eq!(state.notes.status, "Saved");
        assert_eq!(document.server.as_ref(), Some(&valid));
        assert_eq!(document.baseline, "sent");
        assert!(!document.dirty);

        let mut state = write_in_flight(&scope, 1);
        state
            .notes
            .editor(&scope)
            .expect("loaded editor")
            .note_replace("newer draft".to_owned());
        state.notes.changed(&scope);
        state.notes_receive(
            &endpoint,
            1,
            2,
            Ok(Payload::Notes(wire::Reply::Current(valid.clone()))),
        );
        let document = state.notes.session.docs.get(&scope).expect("document");
        assert_eq!(state.notes.status, "Unsaved changes");
        assert_eq!(document.server.as_ref(), Some(&valid));
        assert_eq!(document.baseline, "sent");
        assert_eq!(document.editor.note_text(), "newer draft");
        assert!(document.dirty);
        assert!(document.save_deadline.is_some());
    }

    #[test]
    fn busy_read_retries_three_times_then_fails_without_losing_loading_state() {
        let endpoint = ClientEndpointId::Local;
        let mut state = shell(&endpoint);
        let scope = wire::Scope::Global;
        state.notes.load(scope.clone());
        let other = wire::Scope::Workspace("ws_other".to_owned());

        for id in 1..=4 {
            install_in_flight(&mut state, id);
            let before = Instant::now();
            state.notes_receive(&endpoint, 1, id, Err(BUSY_ERROR.to_owned()));
            let after = Instant::now();
            if id < 4 {
                let retry = {
                    let document = state.notes.session.docs.get(&scope).expect("document");
                    let sync = &state.notes.session.sync;
                    assert!(document.loading);
                    assert_eq!(sync.busy_read_retries, id as u8);
                    assert!(sync.in_flight.is_none());
                    assert!(matches!(
                        sync.queue.front().map(|op| &op.command),
                        Some(wire::Command::Read(queued)) if queued == &scope
                    ));
                    let retry = sync.retry_at.expect("retry deadline");
                    assert!(retry >= before + RETRY_DELAY);
                    assert!(retry <= after + RETRY_DELAY);
                    assert!(!sync.wake);
                    assert_eq!(state.notes.status, "Loading note…");
                    retry
                };
                if id == 1 {
                    state.notes.load(other.clone());
                    assert!(state
                        .notes
                        .session
                        .sync
                        .enqueue_write(note(other.clone(), 1, "x")));
                    let sync = &state.notes.session.sync;
                    assert_eq!(sync.busy_read_retries, 1);
                    assert_eq!(sync.retry_at, Some(retry));
                    assert!(!sync.wake);
                    assert_eq!(sync.queue.len(), 3);
                    assert!(matches!(
                        sync.queue.front().map(|op| &op.command),
                        Some(wire::Command::Read(queued)) if queued == &scope
                    ));
                }
            } else {
                let document = state.notes.session.docs.get(&scope).expect("document");
                let sync = &state.notes.session.sync;
                assert!(!document.loading);
                assert!(document.load_failed_at.is_some());
                assert_eq!(sync.busy_read_retries, 0);
                assert_eq!(sync.queue.len(), 2);
                assert!(matches!(
                    sync.queue.front().map(|op| &op.command),
                    Some(wire::Command::Read(queued)) if queued == &other
                ));
                assert!(sync.in_flight.is_none());
                assert_eq!(state.notes.status, "Load failed: Notes busy; retry");
            }
        }
    }

    #[test]
    fn normal_read_resets_busy_retry_count() {
        let endpoint = ClientEndpointId::Local;
        let mut state = shell(&endpoint);
        let scope = wire::Scope::Global;
        state.notes.load(scope.clone());

        for id in 1..=2 {
            install_in_flight(&mut state, id);
            state.notes_receive(&endpoint, 1, id, Err(BUSY_ERROR.to_owned()));
        }
        assert_eq!(state.notes.session.sync.busy_read_retries, 2);

        install_in_flight(&mut state, 3);
        state.notes_receive(
            &endpoint,
            1,
            3,
            Ok(Payload::Notes(wire::Reply::Current(note(
                scope.clone(),
                1,
                "ok",
            )))),
        );
        let sync = &state.notes.session.sync;
        assert_eq!(sync.busy_read_retries, 0);
        assert!(sync.queue.is_empty());
        assert!(!state.notes.session.docs[&scope].loading);
    }

    #[test]
    fn non_busy_read_error_is_not_retried() {
        let endpoint = ClientEndpointId::Local;
        let mut state = shell(&endpoint);
        let scope = wire::Scope::Global;
        state.notes.load(scope.clone());
        install_in_flight(&mut state, 1);
        state.notes_receive(&endpoint, 1, 1, Err("disk full".to_owned()));

        let document = state.notes.session.docs.get(&scope).expect("document");
        let sync = &state.notes.session.sync;
        assert!(!document.loading);
        assert!(document.load_failed_at.is_some());
        assert!(sync.queue.is_empty());
        assert!(sync.in_flight.is_none());
        assert!(sync.retry_at.is_none());
        assert_eq!(state.notes.status, "Load failed: disk full");
    }

    #[test]
    fn busy_error_does_not_replay_write_or_insert() {
        let endpoint = ClientEndpointId::Local;
        let mut state = shell(&endpoint);
        let scope = wire::Scope::Global;
        load_ok(&mut state, &endpoint, scope.clone());

        if let Some(editor) = state.notes.editor(&scope) {
            editor.note_replace("draft".to_owned());
        }
        state.notes.changed(&scope);
        state.notes.save(&scope);
        assert_eq!(state.notes.session.sync.queue.len(), 1);
        install_in_flight(&mut state, 2);
        state.notes_receive(&endpoint, 1, 2, Err(BUSY_ERROR.to_owned()));
        assert_eq!(state.notes.status, "Save failed: Notes busy; retry");
        assert!(state.notes.session.sync.queue.is_empty());
        assert!(state.notes.session.sync.in_flight.is_none());
        assert!(state.notes.session.sync.retry_at.is_none());
        let document = state.notes.session.docs.get(&scope).expect("document");
        assert!(document.dirty);
        assert_eq!(document.editor.note_text(), "draft");

        state.notes.request(wire::Command::Insert {
            pane_id: "pane_1".to_owned(),
            text: "echo ok".to_owned(),
        });
        install_in_flight(&mut state, 3);
        state.notes_receive(&endpoint, 1, 3, Err(BUSY_ERROR.to_owned()));
        assert_eq!(state.notes.status, "Insert failed: Notes busy; retry");
        assert!(state.notes.session.sync.queue.is_empty());
        assert!(state.notes.session.sync.in_flight.is_none());
        assert!(state.notes.session.sync.retry_at.is_none());
    }

    #[test]
    fn busy_read_retry_state_is_isolated_per_endpoint() {
        use crate::client::endpoint::ProfileId;

        let local = ClientEndpointId::Local;
        let remote = ClientEndpointId::Ssh(
            ProfileId::parse("0123456789abcdef0123456789abcdef").expect("profile"),
        );
        let mut state = shell(&local);
        let scope = wire::Scope::Global;
        state.notes.load(scope.clone());
        install_in_flight(&mut state, 1);
        state.notes_receive(&local, 1, 1, Err(BUSY_ERROR.to_owned()));
        assert_eq!(state.notes.session.sync.busy_read_retries, 1);
        assert_eq!(state.notes.session.sync.queue.len(), 1);

        state.notes.bind(&remote);
        assert_eq!(state.notes.session.sync.busy_read_retries, 0);
        assert!(state.notes.session.sync.queue.is_empty());
        assert!(state.notes.session.sync.retry_at.is_none());
        let remote_scope = wire::Scope::Workspace("ws_1".to_owned());
        state.notes.load(remote_scope);
        assert_eq!(state.notes.session.sync.queue.len(), 1);

        state.notes.bind(&local);
        assert_eq!(state.notes.session.sync.busy_read_retries, 1);
        assert_eq!(state.notes.session.sync.queue.len(), 1);
        assert!(state
            .notes
            .session
            .docs
            .get(&scope)
            .is_some_and(|document| document.loading));
    }
}
