//! Explicit, versioned editing of a link on its original endpoint.
use super::*;
use crate::protocol::files::edit::{digest, Response, Step, BLOCK, LIMIT};
use base64::{engine::general_purpose::STANDARD, Engine};

const UNKNOWN: &str = "Save result unknown. Reopen and compare before retrying";

fn diagnostic(value: &str) -> String {
    let clean: String = value
        .chars()
        .filter(|ch| !ch.is_control())
        .take(240)
        .collect();
    if clean.is_empty() {
        "Linked file request failed".into()
    } else {
        clean
    }
}

#[derive(Clone)]
pub(in crate::client::shell) struct Origin {
    boot: String,
    endpoint: ClientEndpointId,
    generation: u64,
    params: crate::api::schema::PaneLinkActivateParams,
    url: String,
    preview_missing_target: Option<(usize, usize)>,
    preview_ticket: Option<u64>,
}

#[derive(Clone)]
struct Grant {
    id: u64,
    path: String,
}

#[derive(Clone, Copy)]
enum Queued {
    Open,
    Save,
}

struct Save {
    grant: Grant,
    bytes: Vec<u8>,
    hash: [u8; 32],
}

enum Phase {
    Open,
    Begin(Save),
    Append(Save, u64, usize),
    Commit(Save, u64),
}

struct Pending {
    id: u64,
    deadline: Instant,
    phase: Phase,
}

#[derive(Default)]
pub(in crate::client::shell) struct State {
    origin: Option<Origin>,
    grant: Option<Grant>,
    queued: Option<Queued>,
    pending: Option<Pending>,
    uncertain: bool,
}

impl State {
    pub(in crate::client::shell) fn has_grant(&self) -> bool {
        self.grant.is_some()
    }

    pub(super) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }
}

impl ClientShellState {
    pub(super) fn remember_link_origin(
        &mut self,
        pending: &PendingLink,
        preview_missing_target: Option<(usize, usize)>,
    ) {
        self.reader_route.link_edit.origin = Some(Origin {
            boot: pending.boot.clone(),
            endpoint: pending.endpoint.clone(),
            generation: pending.generation,
            params: pending.params.clone(),
            url: pending.url.clone(),
            preview_missing_target,
            preview_ticket: pending.preview_ticket,
        });
    }

    pub(in crate::client::shell) fn queue_link_open(
        &mut self,
    ) -> Option<(crate::api::schema::PaneLinkActivateParams, String)> {
        self.queue_link(Queued::Open)
    }

    pub(in crate::client::shell) fn queue_link_save(
        &mut self,
    ) -> Option<(crate::api::schema::PaneLinkActivateParams, String)> {
        self.queue_link(Queued::Save)
    }

    fn queue_link(
        &mut self,
        action: Queued,
    ) -> Option<(crate::api::schema::PaneLinkActivateParams, String)> {
        let state = &mut self.reader_route.link_edit;
        if state.pending.is_some() || state.queued.is_some() {
            return None;
        }
        let origin = state.origin.as_ref()?;
        if matches!(action, Queued::Save) && state.grant.is_none() {
            return None;
        }
        state.queued = Some(action);
        Some((origin.params.clone(), origin.url.clone()))
    }

    fn link_origin_available(&self, origin: &Origin, endpoints: &EndpointRegistry) -> bool {
        self.link_preview_visible()
            && self.endpoint_is_active(&origin.endpoint)
            && self.endpoint_is_online(&origin.endpoint)
            && self
                .endpoint_snapshot_identity(&origin.endpoint, origin.generation)
                .is_some_and(|(boot, _)| boot == origin.boot)
            && endpoints.accepts(&origin.endpoint, origin.generation)
            && endpoints.active_surface_available()
    }

    /// Reuse the existing shell action so input routing dispatches immediately,
    /// even when the Files dock is hidden or supplied by a local plugin.
    pub(super) fn dispatch_link_edit(
        &mut self,
        endpoints: &mut EndpointRegistry,
        params: &crate::api::schema::PaneLinkActivateParams,
        url: &str,
    ) -> bool {
        let state = &mut self.reader_route.link_edit;
        let Some(origin) = state.origin.clone() else {
            return false;
        };
        if &origin.params != params || origin.url != url || state.queued.is_none() {
            return false;
        }
        let Some(queued) = state.queued.take() else {
            return false;
        };
        let saving = matches!(queued, Queued::Save);
        if !self.link_origin_available(&origin, endpoints) {
            self.fail_link_edit(saving, "Source endpoint unavailable");
            return true;
        }
        let missing = endpoints
            .connection(&origin.endpoint)
            .and_then(|connection| {
                [files::LINK_EDIT, files::edit::CAPABILITY]
                    .into_iter()
                    .find(|capability| !connection.negotiation.supports_capability(capability))
            });
        if let Some(capability) = missing {
            self.fail_link_edit(
                saving,
                &format!("Editing unavailable: source server lacks {capability}"),
            );
            return true;
        }
        match queued {
            Queued::Open => {
                let Some(ticket) = origin.preview_ticket else {
                    self.link_edit_error("Source authorization unavailable. Open the link again");
                    return true;
                };
                let action = Action::LinkEditOpen {
                    params: origin.params.clone(),
                    url: origin.url.clone(),
                    ticket,
                };
                self.send_link_edit(endpoints, &origin, action, Phase::Open);
            }
            Queued::Save => {
                let Some((source, version, bytes)) = self.take_link_document_save() else {
                    return true;
                };
                if self.reader_route.link_edit.uncertain {
                    self.finish_document_save(Err(UNKNOWN.into()));
                    return true;
                }
                let Some(grant) = self.reader_route.link_edit.grant.clone() else {
                    self.finish_document_save(Err("Linked file authorization unavailable".into()));
                    return true;
                };
                if source != format!("terminal-link:{}", grant.id) || bytes.len() > LIMIT {
                    self.finish_document_save(Err("Linked file authorization changed".into()));
                    return true;
                }
                let hash = digest(&bytes);
                let step = Step::Begin {
                    path: grant.path.clone(),
                    version,
                    size: bytes.len(),
                    digest: hash,
                };
                let save = Save { grant, bytes, hash };
                let action = Action::LinkEdit {
                    grant: save.grant.id,
                    step,
                };
                self.send_link_edit(endpoints, &origin, action, Phase::Begin(save));
            }
        }
        true
    }

    fn fail_link_edit(&mut self, saving: bool, reason: &str) {
        if saving {
            let _ = self.take_link_document_save();
            self.finish_document_save(Err(reason.into()));
        } else {
            self.link_edit_error(reason);
        }
    }

    fn send_link_edit(
        &mut self,
        endpoints: &mut EndpointRegistry,
        origin: &Origin,
        action: Action,
        phase: Phase,
    ) {
        let saving = !matches!(&phase, Phase::Open);
        let ambiguous = matches!(&phase, Phase::Commit(..));
        let id = crate::client::file_connection::next_id();
        let request = files::Request {
            boot: origin.boot.clone(),
            id,
            action,
        };
        let sent = self.link_origin_available(origin, endpoints)
            && serde_json::to_string(&request).is_ok_and(|data| {
                data.len() <= files::REQUEST_LIMIT
                    && endpoints.send_to(
                        &origin.endpoint,
                        &ClientMessage::EndpointControl {
                            kind: files::REQUEST.into(),
                            data,
                        },
                    ) == EndpointSendOutcome::Sent
            });
        if !sent {
            if ambiguous {
                self.reader_route.link_edit.uncertain = true;
            }
            self.fail_link_edit(
                saving,
                if ambiguous {
                    UNKNOWN
                } else {
                    "Source endpoint unavailable"
                },
            );
            return;
        }
        self.reader_route.link_edit.pending = Some(Pending {
            id,
            deadline: Instant::now() + Duration::from_secs(8),
            phase,
        });
    }

    pub(super) fn expects_link_edit(
        &self,
        endpoint: &ClientEndpointId,
        generation: u64,
        id: u64,
    ) -> bool {
        let state = &self.reader_route.link_edit;
        self.link_preview_visible()
            && self.endpoint_is_active(endpoint)
            && state.origin.as_ref().is_some_and(|origin| {
                &origin.endpoint == endpoint && origin.generation == generation
            })
            && state
                .pending
                .as_ref()
                .is_some_and(|pending| pending.id == id)
    }

    pub(super) fn expire_link_edit(&mut self, now: Instant) -> bool {
        let state = &self.reader_route.link_edit;
        let Some(pending) = state.pending.as_ref() else {
            return false;
        };
        let available = state.origin.as_ref().is_some_and(|origin| {
            self.link_preview_visible()
                && self.endpoint_is_active(&origin.endpoint)
                && self.endpoint_is_online(&origin.endpoint)
                && self
                    .endpoint_snapshot_identity(&origin.endpoint, origin.generation)
                    .is_some_and(|(boot, _)| boot == origin.boot)
        });
        if now < pending.deadline && available {
            return false;
        }
        let Some(pending) = self.reader_route.link_edit.pending.take() else {
            return false;
        };
        let saving = !matches!(&pending.phase, Phase::Open);
        let message = if matches!(&pending.phase, Phase::Commit(..)) {
            self.reader_route.link_edit.uncertain = true;
            UNKNOWN
        } else if available {
            "Linked file request timed out"
        } else {
            "Source endpoint unavailable"
        };
        self.fail_link_edit(saving, message);
        true
    }

    pub(super) fn finish_link_edit(
        &mut self,
        endpoints: &mut EndpointRegistry,
        result: Result<Payload, String>,
    ) {
        let Some(pending) = self.reader_route.link_edit.pending.take() else {
            return;
        };
        let Some(origin) = self.reader_route.link_edit.origin.clone() else {
            return;
        };
        if !self.link_origin_available(&origin, endpoints) {
            let saving = !matches!(&pending.phase, Phase::Open);
            let message = if matches!(&pending.phase, Phase::Commit(..)) {
                self.reader_route.link_edit.uncertain = true;
                UNKNOWN
            } else {
                "Source endpoint unavailable"
            };
            self.fail_link_edit(saving, message);
            return;
        }
        match pending.phase {
            Phase::Open => {
                let (grant, document) = match result {
                    Ok(Payload::LinkEditOpened { grant, document }) if grant != 0 => {
                        (grant, document)
                    }
                    Err(error) => {
                        self.link_edit_error(&diagnostic(&error));
                        return;
                    }
                    _ => {
                        self.link_edit_error("Invalid linked document reply");
                        return;
                    }
                };
                let (path, bytes, version) =
                    match crate::client::file_connection::edit::decode_document(document) {
                        Ok(document) => document,
                        Err(error) => {
                            self.link_edit_error(&error);
                            return;
                        }
                    };
                match self.install_link_document(
                    bytes,
                    format!("terminal-link:{grant}"),
                    version,
                    origin.preview_missing_target,
                ) {
                    Ok(()) => self.reader_route.link_edit.grant = Some(Grant { id: grant, path }),
                    Err(error) => self.link_edit_error(&error),
                }
            }
            Phase::Begin(save) => self.advance_link_save(endpoints, &origin, save, None, result),
            Phase::Append(save, operation, offset) => {
                self.advance_link_save(endpoints, &origin, save, Some((operation, offset)), result);
            }
            Phase::Commit(save, operation) => {
                let outcome = match result {
                    Ok(Payload::Edit(Response::Saved {
                        operation: received,
                        version,
                        digest,
                    })) if received == operation
                        && digest == save.hash
                        && !version.trim().is_empty() =>
                    {
                        Ok(version)
                    }
                    Err(error) => {
                        self.reader_route.link_edit.uncertain = true;
                        Err(diagnostic(&error))
                    }
                    _ => {
                        self.reader_route.link_edit.uncertain = true;
                        Err(UNKNOWN.into())
                    }
                };
                self.finish_document_save(outcome);
            }
        }
    }

    fn advance_link_save(
        &mut self,
        endpoints: &mut EndpointRegistry,
        origin: &Origin,
        save: Save,
        expected: Option<(u64, usize)>,
        result: Result<Payload, String>,
    ) {
        let (operation, offset) = match result {
            Ok(Payload::Edit(Response::Accepted { operation, offset }))
                if operation != 0 && expected.map_or(offset == 0, |v| v == (operation, offset)) =>
            {
                (operation, offset)
            }
            Err(error) => {
                self.finish_document_save(Err(diagnostic(&error)));
                return;
            }
            _ => {
                self.finish_document_save(Err("Invalid save acknowledgement".into()));
                return;
            }
        };
        if offset > save.bytes.len() {
            self.finish_document_save(Err("Invalid save offset".into()));
            return;
        }
        let (step, phase) = if offset == save.bytes.len() {
            (Step::Commit { operation }, Phase::Commit(save, operation))
        } else {
            let end = (offset + BLOCK).min(save.bytes.len());
            let step = Step::Append {
                operation,
                offset,
                base64: STANDARD.encode(&save.bytes[offset..end]),
            };
            (step, Phase::Append(save, operation, end))
        };
        let grant = match &phase {
            Phase::Append(save, ..) | Phase::Commit(save, ..) => save.grant.id,
            _ => return,
        };
        self.send_link_edit(endpoints, origin, Action::LinkEdit { grant, step }, phase);
    }
}
