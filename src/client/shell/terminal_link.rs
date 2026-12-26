//! A terminal click belongs to its source connection, independently of the dock.
use super::*;
use crate::app::actions::file_link::{parse, FileLink};
use crate::client::endpoint::{EndpointRegistry, EndpointSendOutcome};
use crate::protocol::files::{self, Action, Data, Payload};
use std::time::{Duration, Instant};

pub(super) struct PendingLink {
    boot: String,
    params: crate::api::schema::PaneLinkActivateParams,
    url: String,
    image: Option<crate::client::remote_browser::image::Loading>,
    id: Option<u64>,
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
            || self.document_dirty()
        {
            return;
        }
        let generation = connection.generation;
        let Some((boot, _)) = self.endpoint_snapshot_identity(&endpoint, generation) else {
            return;
        };
        let boot = boot.to_owned();
        let Some(file) = parse(&url) else { return };
        let image = preview::is_preview_path(&file.path);
        if !image
            && !connection
                .negotiation
                .supports_capability(files::LINK_PREVIEW)
        {
            return;
        }
        self.clear_link_hover();
        self.clear_file_preview();
        if image {
            if crate::client::server_graphics_files_allowed(&endpoint, remote_process) {
                self.show_link_image(file.path);
                return;
            }
            if !connection
                .negotiation
                .supports_capability(files::LINK_IMAGE)
            {
                self.show_link_message(file.path, "Remote image preview unavailable".into());
                return;
            }
            if preview::gif_path(&file.path)
                && !connection.negotiation.supports_capability(files::GIF)
            {
                self.show_link_message(file.path, "Remote GIF preview unavailable".into());
                return;
            }
        }
        let pending = PendingLink {
            boot,
            params,
            url,
            generation,
            endpoint,
            image: image
                .then(|| crate::client::remote_browser::image::Loading::new(file.path.clone())),
            id: None,
            deadline: Instant::now(),
            file,
        };
        self.send_link(endpoints, pending, "Loading…".into());
    }

    fn link_current(&self, p: &PendingLink) -> bool {
        self.endpoint_is_active(&p.endpoint)
            && self
                .endpoint_snapshot_identity(&p.endpoint, p.generation)
                .is_some_and(|(boot, _)| boot == p.boot)
            && (p.image.is_none()
                || self.pane_surface.as_ref().is_some_and(|s| {
                    s.boot_id == p.boot
                        && s.panes.iter().any(|pane| {
                            pane.pane_id == p.params.pane_id
                                && Some(pane.content_revision) == p.params.content_revision
                                && pane.scroll.map(|m| m.offset_from_bottom)
                                    == p.params.offset_from_bottom
                                && p.params.col < pane.inner_rect.width
                                && p.params.viewport_row < pane.inner_rect.height
                        })
                }))
    }

    fn send_link(
        &mut self,
        endpoints: &mut EndpointRegistry,
        mut pending: PendingLink,
        status: String,
    ) {
        if !self.link_current(&pending)
            || !endpoints.accepts(&pending.endpoint, pending.generation)
            || !endpoints.active_surface_available()
        {
            self.show_link_message(pending.file.path, "File link has changed".into());
            return;
        }
        let params = pending.params.clone();
        let url = pending.url.clone();
        let action = if let Some(load) = &pending.image {
            Action::LinkImageChunk {
                params,
                url,
                offset: load.offset(),
                gif: preview::gif_path(&pending.file.path),
            }
        } else {
            Action::LinkPreview { params, url }
        };
        let request = files::Request {
            boot: pending.boot.clone(),
            id: crate::client::file_connection::next_id(),
            action,
        };
        if !serde_json::to_string(&request).is_ok_and(|data| {
            data.len() <= files::REQUEST_LIMIT
                && endpoints.send_to(
                    &pending.endpoint,
                    &ClientMessage::EndpointControl {
                        kind: files::REQUEST.into(),
                        data,
                    },
                ) == EndpointSendOutcome::Sent
        }) {
            self.show_link_message(pending.file.path, "Cannot send file preview request".into());
            return;
        }
        self.show_link_message(pending.file.path.clone(), status);
        pending.id = Some(request.id);
        pending.deadline = Instant::now() + Duration::from_secs(8);
        self.terminal_link = Some(pending);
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
                p.id == Some(id) && p.generation == generation && &p.endpoint == endpoint
            })
    }

    pub(crate) fn expire_terminal_link(&mut self, now: Instant) -> bool {
        let Some(p) = self.terminal_link.as_ref() else {
            return false;
        };
        let error = if now >= p.deadline {
            "File preview timed out"
        } else if !self.link_current(p) {
            "File link has changed"
        } else {
            return false;
        };
        self.show_link_message(p.file.path.clone(), error.into());
        true
    }

    pub(crate) fn finish_terminal_link(
        &mut self,
        endpoints: &mut EndpointRegistry,
        mut result: Result<Payload, String>,
    ) {
        if !self.link_preview_visible() || self.expire_terminal_link(Instant::now()) {
            return;
        }
        let Some(mut p) = self.terminal_link.take() else {
            return;
        };
        if let (
            Some(load),
            Ok(Payload::Data(Data::ImageChunk {
                offset,
                modified,
                total,
                base64,
            })),
        ) = (&mut p.image, &mut result)
        {
            if let Err(error) = load.append(
                &p.file.path,
                load.offset(),
                *offset,
                *total,
                *modified,
                std::mem::take(base64),
            ) {
                self.show_link_message(p.file.path, error.into());
                return;
            }
            if !load.complete() {
                let status = format!("Loading image… {}%", load.offset() * 100 / *total);
                self.send_link(endpoints, p, status);
            } else {
                let bytes = std::mem::take(load).into_bytes();
                self.show_link_message(p.file.path.clone(), "Decoding image…".into());
                self.preview_worker
                    .request_bytes(if preview::gif_path(&p.file.path) {
                        preview::RemoteImage::Gif(bytes)
                    } else {
                        preview::RemoteImage::Bytes(bytes)
                    });
                p.id = None;
                p.deadline = Instant::now() + Duration::from_secs(8);
                self.terminal_link = Some(p);
            }
            return;
        }
        let file = p.file;
        match result {
            Ok(Payload::Data(Data::Text { lines, truncated })) if p.image.is_none() => {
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
