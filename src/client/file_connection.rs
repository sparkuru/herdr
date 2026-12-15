//! Single-flight file requests for a directly attached SSH client.
use super::{
    endpoint::{EndpointRegistry, EndpointSendOutcome},
    remote_browser::RemoteBrowser,
    shell::{ClientShellInput, ClientShellState},
};
use crate::protocol::{
    files::{self, Action, Payload, Query, Reply, Request},
    ClientMessage,
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct FileConnection {
    pub(super) browser: RemoteBrowser,
    identity: Option<(u64, String)>,
    focus: Option<String>,
    snapshot_cwd: Option<String>,
    hidden_token: Option<u64>,
    serial: u64,
    token: Option<u64>,
    pinned: bool,
    pending: Option<(Request, u64, Instant)>,
    poll: Option<Instant>,
    search: Option<(u64, Instant, Query)>,
}

impl FileConnection {
    // Called only for a newly projected snapshot, before the next compose.
    pub(super) fn snapshot_changed(&mut self, shell: &mut ClientShellState) {
        if !self.browser.visible() || self.pinned {
            self.snapshot_cwd = None;
            return;
        }
        let cwd = shell.remote_dock_snapshot().and_then(|s| {
            let pane = s.panes.iter().find(|p| p.focused)?;
            pane.cwd.as_deref()
        });
        if self.snapshot_cwd.as_deref() != cwd {
            self.snapshot_cwd = cwd.map(str::to_owned);
            self.token = None;
            self.poll = None;
            self.browser.reset(false);
            shell.invalidate_dock_context();
        }
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        if let Some((_, _, deadline)) = &self.pending {
            return now >= *deadline;
        }
        self.search.as_ref().map_or_else(
            || self.poll.is_some_and(|time| now >= time),
            |(_, deadline, _)| now >= *deadline,
        )
    }

    fn send(&mut self, endpoints: &mut EndpointRegistry, action: Action) {
        let Some((_, boot)) = &self.identity else {
            return;
        };
        self.serial = self.serial.wrapping_add(1);
        let request = Request {
            boot: boot.clone(),
            id: self.serial,
            action,
        };
        let Ok(data) = serde_json::to_string(&request) else {
            return;
        };
        let cancel = matches!(request.action, Action::Cancel);
        let message = ClientMessage::EndpointControl {
            kind: files::REQUEST.into(),
            data,
        };
        if endpoints.send(&message) != EndpointSendOutcome::Sent {
            if !cancel {
                self.browser.error("File connection unavailable".into());
            }
            return;
        }
        if !cancel {
            self.pending = Some((
                request,
                self.browser.revision(),
                Instant::now() + Duration::from_secs(8),
            ));
        }
    }

    fn cancel(&mut self, endpoints: &mut EndpointRegistry) {
        if self.pending.take().is_some() {
            self.send(endpoints, Action::Cancel);
        }
    }

    pub(super) fn receive(&mut self, generation: u64, reply: Reply) {
        let Some((request, revision, _)) = &self.pending else {
            return;
        };
        if self.identity.as_ref().map(|v| v.0) != Some(generation)
            || request.id != reply.id
            || *revision != self.browser.revision()
        {
            return;
        }
        let Some((request, _, _)) = self.pending.take() else {
            return;
        };
        match (request.action, reply.result) {
            (Action::Fetch { query, .. }, Ok(Payload::Data(data))) => {
                self.browser.receive(query, Ok(data))
            }
            (Action::Fetch { query, .. }, Err(message)) => {
                if message == "Folder changed" {
                    self.token = None;
                    self.poll = None;
                    self.browser.reset(false);
                }
                self.browser.receive(query, Err(message));
            }
            (
                Action::Context | Action::Pin { .. },
                Ok(Payload::Context {
                    token,
                    root,
                    pinned,
                }),
            ) => {
                if self.hidden_token.take() == Some(token) && self.browser.pinned() == pinned {
                    self.browser.refresh();
                } else if self.token != Some(token)
                    || self.pinned != pinned
                    || self.browser.pinned() != pinned
                {
                    self.browser.reset(pinned);
                    self.browser.set_root(root);
                }
                self.token = Some(token);
                self.pinned = pinned;
                if pinned {
                    self.poll = None;
                }
            }
            (_, Err(message)) => {
                self.token = None;
                self.browser.error(message);
            }
            _ => self.browser.error("Invalid file response".into()),
        }
    }

    pub(super) fn reconcile(
        &mut self,
        shell: &mut ClientShellState,
        endpoints: &mut EndpointRegistry,
        size: (u16, u16),
        blocked: bool,
    ) -> ClientShellInput {
        let endpoint = endpoints.active_id();
        let mut flags = [false; 4];
        let identity = endpoints.connection(endpoint).and_then(|connection| {
            if blocked || !endpoint.is_local() || !endpoints.active_surface_available() {
                return None;
            }
            let (boot, _) = shell.endpoint_snapshot_identity(endpoint, connection.generation)?;
            flags =
                files::CAPABILITIES.map(|name| connection.negotiation.supports_capability(name));
            Some((connection.generation, boot.to_owned()))
        });
        let focus = shell
            .remote_dock_snapshot()
            .and_then(|s| s.focused_pane_id.clone());
        if identity != self.identity || focus != self.focus {
            if identity == self.identity {
                self.cancel(endpoints);
            }
            self.pending = None;
            self.search = None;
            self.hidden_token = None;
            self.identity = identity;
            self.focus = focus;
            self.browser.reset(false);
            self.token = None;
            self.poll = None;
            self.pinned = false;
        }
        let now = Instant::now();
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, _, deadline)| now >= *deadline)
        {
            self.cancel(endpoints);
            self.browser.error("File request timed out".into());
        }
        let mut result = ClientShellInput::default();
        let files = flags[0];
        self.browser.reconcile(shell, size, flags, &mut result);
        if self
            .search
            .as_ref()
            .is_some_and(|(rev, _, _)| *rev != self.browser.revision())
        {
            self.search = None;
        }
        if !files || !self.browser.visible() {
            self.search = None;
            self.cancel(endpoints);
            self.poll = None;
            if self.token.is_some() {
                self.hidden_token = self.token.take();
            }
            return result;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, rev, _)| *rev != self.browser.revision())
        {
            self.cancel(endpoints);
        }
        if self.pending.is_some() {
            return result;
        }
        let action = if let Some(token) = self.token {
            if self.browser.pinned() != self.pinned {
                Action::Pin {
                    token,
                    pinned: self.browser.pinned(),
                }
            } else if self.search.is_some() {
                if !self.due(now) {
                    return result;
                }
                let Some((_, _, query)) = self.search.take() else {
                    return result;
                };
                Action::Fetch { token, query }
            } else if let Some(query) = self.browser.next_query() {
                if matches!(query, Query::Search { .. }) {
                    self.search = Some((
                        self.browser.revision(),
                        now + Duration::from_millis(150),
                        query,
                    ));
                    return result;
                }
                Action::Fetch { token, query }
            } else if !self.pinned && self.due(now) {
                Action::Context
            } else {
                return result;
            }
        } else if self.poll.is_none() || self.due(now) {
            Action::Context
        } else {
            return result;
        };
        self.poll = (!self.pinned).then_some(now + Duration::from_secs(1));
        self.send(endpoints, action);
        result
    }
}
