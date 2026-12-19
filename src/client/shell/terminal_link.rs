//! A terminal click belongs to its source connection, independently of the dock.
use super::*;
use crate::app::actions::file_link::{parse, FileLink};
use crate::client::endpoint::{EndpointRegistry, EndpointSendOutcome};
use crate::protocol::files::{self, Action, Data, Payload};
use std::time::{Duration, Instant};

pub(super) struct PendingLink {
    id: u64,
    generation: u64,
    endpoint: ClientEndpointId,
    deadline: Instant,
    file: FileLink,
}

impl ClientShellState {
    pub(crate) fn open_terminal_link(
        &mut self,
        endpoints: &mut EndpointRegistry,
        params: crate::api::schema::PaneLinkActivateParams,
        url: String,
        remote_process: bool,
    ) {
        let endpoint = endpoints.active_id().clone();
        let Some(connection) = endpoints.connection(&endpoint) else {
            return;
        };
        if !self.endpoint_is_active(&endpoint)
            || !endpoints.active_surface_available()
            || !connection
                .negotiation
                .supports_capability(files::LINK_PREVIEW)
        {
            return;
        }
        let generation = connection.generation;
        let Some((boot, _)) = self.endpoint_snapshot_identity(&endpoint, generation) else {
            return;
        };
        let Some(file) = parse(&url) else { return };
        let request = files::Request {
            boot: boot.into(),
            id: crate::client::file_connection::next_id(),
            action: Action::LinkPreview { params, url },
        };
        self.clear_link_hover();
        self.clear_file_preview();
        if std::path::Path::new(&file.path)
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg"))
        {
            if crate::client::server_graphics_files_allowed(&endpoint, remote_process) {
                self.show_link_image(file.path);
            } else {
                self.show_link_message(file.path, "Remote image preview unavailable".into());
            }
            return;
        }
        let Ok(data) = serde_json::to_string(&request) else {
            return;
        };
        if data.len() > 16 * 1024
            || endpoints.send_to(
                &endpoint,
                &ClientMessage::EndpointControl {
                    kind: files::REQUEST.into(),
                    data,
                },
            ) != EndpointSendOutcome::Sent
        {
            self.show_link_message(file.path, "Cannot send file preview request".into());
            return;
        }
        self.show_link_message(file.path.clone(), "Loading…".into());
        self.terminal_link = Some(PendingLink {
            id: request.id,
            generation,
            endpoint,
            deadline: Instant::now() + Duration::from_secs(8),
            file,
        });
    }

    pub(crate) fn expects_terminal_link(
        &self,
        endpoint: &ClientEndpointId,
        generation: u64,
        id: u64,
    ) -> bool {
        self.link_preview_visible()
            && self.endpoint_is_active(endpoint)
            && self.terminal_link.as_ref().is_some_and(|p| {
                p.id == id && p.generation == generation && &p.endpoint == endpoint
            })
    }

    pub(crate) fn expire_terminal_link(&mut self, now: Instant) -> bool {
        if self
            .terminal_link
            .as_ref()
            .is_some_and(|p| now >= p.deadline)
        {
            self.finish_terminal_link(Err("File preview timed out".into()));
            return true;
        }
        false
    }

    pub(crate) fn finish_terminal_link(&mut self, result: Result<Payload, String>) {
        let Some(PendingLink { file, .. }) = self.terminal_link.take() else {
            return;
        };
        if !self.link_preview_visible() {
            return;
        }
        match result {
            Ok(Payload::Data(Data::Text { lines, truncated })) => {
                let title = if truncated {
                    format!("[truncated] {}", file.path)
                } else {
                    file.path
                };
                let mut text = lines.join("\n");
                text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
                self.show_link_text(title, text, file.line, file.column);
            }
            Err(error) => self.show_link_message(
                file.path,
                error
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(240)
                    .collect(),
            ),
            _ => self.show_link_message(file.path, "Unexpected preview response".into()),
        }
    }
}
