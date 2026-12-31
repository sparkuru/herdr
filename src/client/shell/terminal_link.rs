//! A terminal click belongs to its source connection, independently of the dock.
pub(super) mod edit;
mod heading;

use super::*;
use crate::app::actions::file_link::{is_relative, parse, FileLink};
use crate::client::endpoint::{EndpointRegistry, EndpointSendOutcome};
use crate::protocol::files::{self, Action, Data, Payload};
use std::time::{Duration, Instant};

const RELATIVE_TITLE_PREFIX: &str = "current pane cwd · ";
const RELATIVE_NOTE: &str =
    "Relative paths, including earlier output, resolve from the source pane's current directory.";

fn link_title(file: &FileLink, truncated: bool, relative: bool) -> String {
    let path = if relative {
        format!("{RELATIVE_TITLE_PREFIX}{}", file.path)
    } else {
        file.path.clone()
    };
    if truncated {
        format!("[truncated] {path}")
    } else {
        path
    }
}

fn heading_missing_hint(heading: &str, truncated: bool) -> String {
    let label = if truncated {
        "Heading not found in preview"
    } else {
        "Heading not found"
    };
    let heading: String = heading
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    if heading.is_empty() {
        label.to_owned()
    } else {
        format!("{label}: {heading}")
    }
}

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
    preview_ticket: Option<u64>,
}

impl ClientShellState {
    pub(crate) fn open_terminal_link(
        &mut self,
        endpoints: &mut EndpointRegistry,
        params: crate::api::schema::PaneLinkActivateParams,
        url: String,
        remote_process: bool,
    ) {
        if self.dispatch_link_edit(endpoints, &params, &url) {
            return;
        }
        let endpoint = endpoints.active_id().clone();
        if !self.endpoint_is_active(&endpoint) || self.document_dirty() {
            return;
        }
        let Some(file) = parse(&url) else { return };
        let relative = is_relative(&file.path);
        let Some(connection) = endpoints.connection(&endpoint) else {
            if relative {
                self.clear_link_hover();
                self.clear_file_preview();
                self.show_pending_link_message(&file, "Source endpoint unavailable");
            }
            return;
        };
        if !endpoints.active_surface_available() {
            if relative {
                self.clear_link_hover();
                self.clear_file_preview();
                self.show_pending_link_message(&file, "Source endpoint unavailable");
            }
            return;
        }
        let generation = connection.generation;
        let Some((boot, _)) = self.endpoint_snapshot_identity(&endpoint, generation) else {
            if relative {
                self.clear_link_hover();
                self.clear_file_preview();
                self.show_pending_link_message(&file, "Source endpoint unavailable");
            }
            return;
        };
        let boot = boot.to_owned();
        let image = preview::is_preview_path(&file.path);
        if relative {
            // Relative paths belong to the source machine. Never resolve them
            // through a client-local image shortcut, even for a local endpoint.
            if image {
                if !connection
                    .negotiation
                    .supports_capability(files::LINK_IMAGE)
                {
                    self.clear_link_hover();
                    self.clear_file_preview();
                    self.show_pending_link_message(
                        &file,
                        &format!(
                            "Relative image preview unavailable: server lacks {}.",
                            files::LINK_IMAGE
                        ),
                    );
                    return;
                }
                if preview::gif_path(&file.path)
                    && !connection.negotiation.supports_capability(files::GIF)
                {
                    self.clear_link_hover();
                    self.clear_file_preview();
                    self.show_pending_link_message(
                        &file,
                        &format!(
                            "Relative GIF preview unavailable: server lacks {}.",
                            files::GIF
                        ),
                    );
                    return;
                }
            } else if !connection
                .negotiation
                .supports_capability(files::LINK_PREVIEW)
            {
                self.clear_link_hover();
                self.clear_file_preview();
                self.show_pending_link_message(
                    &file,
                    &format!(
                        "Relative file preview unavailable: server lacks {}.",
                        files::LINK_PREVIEW
                    ),
                );
                return;
            }
        } else if image {
            if crate::client::server_graphics_files_allowed(&endpoint, remote_process) {
                self.clear_link_hover();
                self.clear_file_preview();
                self.show_link_image(file.path);
                return;
            }
            if !connection
                .negotiation
                .supports_capability(files::LINK_IMAGE)
            {
                self.clear_link_hover();
                self.clear_file_preview();
                self.show_link_message(
                    file.path,
                    format!(
                        "Remote image preview unavailable: server lacks {}.",
                        files::LINK_IMAGE
                    ),
                );
                return;
            }
            if preview::gif_path(&file.path)
                && !connection.negotiation.supports_capability(files::GIF)
            {
                self.clear_link_hover();
                self.clear_file_preview();
                self.show_link_message(
                    file.path,
                    format!(
                        "Remote GIF preview unavailable: server lacks {}.",
                        files::GIF
                    ),
                );
                return;
            }
        } else if !connection
            .negotiation
            .supports_capability(files::LINK_PREVIEW)
        {
            self.clear_link_hover();
            self.clear_file_preview();
            self.show_pending_link_message(
                &file,
                &format!(
                    "File preview unavailable: server lacks {}.",
                    files::LINK_PREVIEW
                ),
            );
            return;
        }
        self.clear_link_hover();
        self.clear_file_preview();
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
            preview_ticket: None,
        };
        self.send_link(endpoints, pending, "Loading…".into());
    }

    fn show_pending_link_message(&mut self, file: &FileLink, message: &str) {
        let relative = is_relative(&file.path);
        let mut body = message.to_owned();
        if relative {
            body.push('\n');
            body.push_str(RELATIVE_NOTE);
        }
        self.show_link_message(link_title(file, false, relative), body);
    }

    fn endpoint_for_link_available(&self, p: &PendingLink) -> bool {
        self.endpoint_is_active(&p.endpoint)
            && self.endpoint_is_online(&p.endpoint)
            && self
                .endpoint_snapshot_identity(&p.endpoint, p.generation)
                .is_some_and(|(boot, _)| boot == p.boot)
    }

    fn link_current(&self, p: &PendingLink) -> bool {
        self.endpoint_for_link_available(p)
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
        if !self.endpoint_for_link_available(&pending)
            || !endpoints.accepts(&pending.endpoint, pending.generation)
            || !endpoints.active_surface_available()
        {
            self.show_pending_link_message(&pending.file, "Source endpoint unavailable");
            return;
        }
        if !self.link_current(&pending) {
            self.show_pending_link_message(&pending.file, "File link has changed");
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
            let bound = endpoints
                .connection(&pending.endpoint)
                .is_some_and(|connection| {
                    connection.negotiation.supports_capability(files::LINK_EDIT)
                        && connection
                            .negotiation
                            .supports_capability(files::edit::CAPABILITY)
                });
            if bound {
                Action::LinkPreviewBound { params, url }
            } else {
                Action::LinkPreview { params, url }
            }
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
            self.show_pending_link_message(&pending.file, "Cannot send file preview request");
            return;
        }
        self.show_pending_link_message(&pending.file, &status);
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
        self.expects_link_edit(endpoint, generation, id)
            || self.link_preview_visible()
                && self.endpoint_is_active(endpoint)
                && self.terminal_link.as_ref().is_some_and(|p| {
                    p.id == Some(id) && p.generation == generation && &p.endpoint == endpoint
                })
    }

    pub(crate) fn expire_terminal_link(&mut self, now: Instant) -> bool {
        if self.expire_link_edit(now) {
            return true;
        }
        let Some(p) = self.terminal_link.as_ref() else {
            return false;
        };
        let error = if now >= p.deadline {
            "File preview timed out"
        } else if !self.endpoint_for_link_available(p) {
            "Source endpoint unavailable"
        } else if !self.link_current(p) {
            "File link has changed"
        } else {
            return false;
        };
        let file = p.file.clone();
        self.show_pending_link_message(&file, error);
        true
    }

    pub(crate) fn finish_terminal_link(
        &mut self,
        endpoints: &mut EndpointRegistry,
        mut result: Result<Payload, String>,
    ) {
        if self.reader_route.link_edit.has_pending() {
            if !self.expire_link_edit(Instant::now()) {
                self.finish_link_edit(endpoints, result);
            }
            return;
        }
        if !self.link_preview_visible() || self.expire_terminal_link(Instant::now()) {
            return;
        }
        let Some(mut p) = self.terminal_link.take() else {
            return;
        };
        if matches!(&result, Ok(Payload::BoundLinkPreview { .. })) {
            let Ok(Payload::BoundLinkPreview { ticket, data }) = result else {
                return;
            };
            if ticket == 0 || p.image.is_some() {
                self.show_pending_link_message(&p.file, "Invalid file preview authorization");
                return;
            }
            p.preview_ticket = Some(ticket);
            result = Ok(Payload::Data(data));
        }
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
                self.show_pending_link_message(&p.file, error);
                return;
            }
            if !load.complete() {
                let status = format!("Loading image… {}%", load.offset() * 100 / *total);
                self.send_link(endpoints, p, status);
            } else {
                let bytes = std::mem::take(load).into_bytes();
                self.show_pending_link_message(&p.file, "Decoding image…");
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
        let file = p.file.clone();
        let relative = is_relative(&file.path);
        match result {
            Ok(Payload::Data(Data::Text { lines, truncated })) if p.image.is_none() => {
                let mut text = lines.join("\n");
                text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
                let mut line = file.line;
                let column = file.column;
                let mut missing_heading = None;
                if line.is_none() {
                    if let Some(heading) = file.heading.as_deref() {
                        match heading::find_line(&text, heading) {
                            Some(found) => line = Some(found),
                            None => missing_heading = Some(heading),
                        }
                    }
                }
                let mut title = link_title(&file, truncated, relative);
                if let Some(heading) = missing_heading {
                    title.push_str(" · ");
                    title.push_str(&heading_missing_hint(heading, truncated));
                }
                // A line beyond the bounded preview can still exist in the
                // complete editable document. Keep the preview usable.
                let preview_missing_target = line
                    .filter(|number| *number > text.split('\n').count())
                    .map(|number| (number, column.unwrap_or(1)));
                if preview_missing_target.is_some() {
                    title.push_str(" · Line outside preview");
                    line = None;
                }
                if title == file.path {
                    self.show_link_text(title, text, line, column);
                } else {
                    self.show_link_text_with_display_title(&file.path, title, text, line, column);
                }
                if self.link_preview_visible() {
                    if self
                        .file_preview
                        .as_ref()
                        .is_some_and(|preview| preview.is_text())
                    {
                        self.remember_link_origin(&p, preview_missing_target);
                    } else if let Some(id) = self.last_editor_id().filter(|id| {
                        self.panel_files_preview_by_id(&self.active_endpoint_id, *id)
                            .is_some_and(|p| p.is_text())
                    }) {
                        self.remember_link_origin(&p, preview_missing_target);
                        self.notes.files.set_link_origin(
                            &self.active_endpoint_id,
                            id,
                            std::mem::take(&mut self.reader_route.link_edit),
                        );
                    }
                }
            }
            Err(error) => {
                let error: String = error
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(240)
                    .collect();
                self.show_pending_link_message(&file, &error);
            }
            _ => self.show_pending_link_message(&file, "Unexpected preview response"),
        }
    }
}
