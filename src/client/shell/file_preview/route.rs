//! Client-owned focus, clipboard effects and the single outstanding save.
use super::*;
use crossterm::event::{KeyEventKind, MouseButton};

#[derive(Default)]
pub(in crate::client::shell) struct ReaderRoute {
    focused: bool,
    generation: u64,
    pub(super) next: Option<FilePreview>,
    save: Option<SaveRequest>,
    dispatched: bool,
    exit_draft: Option<std::path::PathBuf>,
    #[cfg(test)]
    pub(in crate::client::shell) clipboard: Option<String>,
}

impl FilePreview {
    // An asynchronous open may race typing or an already buffered click.
    // Do not interpret either as discard before showing the prompt.
    fn unseen_confirmation(&self) -> bool {
        matches!(&self.body, Body::Text(r) if r.popup == Popup::Confirm && !r.confirm_visible)
    }

    fn confirming(&self) -> bool {
        matches!(&self.body, Body::Text(r) if r.popup == Popup::Confirm)
    }
}

impl ClientShellState {
    pub(crate) fn open_document(
        &mut self,
        title: DocumentTitle,
        bytes: Vec<u8>,
        source: String,
        version: String,
        line: usize,
        column: usize,
    ) -> Result<(), String> {
        let baseline = Baseline {
            source,
            version,
            byte_len: bytes.len() as u64,
        };
        let mut preview = FilePreview::complete(title.key, bytes, baseline, None)?;
        preview.title = title.display;
        if let Some(reader) = preview.reader_mut() {
            reader.doc.recovery_scope = Some(self.document_scope(&reader.path));
        }
        if line != 0 {
            preview.locate(line, column.max(1));
        }
        if !self.replace_preview(preview) {
            return Err("Finish the current save or confirmation first".into());
        }
        Ok(())
    }

    pub(crate) fn document_connection_lost(&mut self, endpoint: &ClientEndpointId) {
        if !self.endpoint_is_active(endpoint) || !self.document_dirty() {
            return;
        }
        self.clear_file_preview();
        self.reader_route.focused = true;
        self.cancel_document_save();
    }

    fn cancel_document_save(&mut self) {
        // The adapter and its receipt channel are retiring. Neither queued
        // bytes nor a possibly committed request may enter a new connection.
        if let Some(request) = self.reader_route.save.take() {
            let dispatched = std::mem::take(&mut self.reader_route.dispatched);
            if let Some(preview) = &mut self.file_preview {
                let message = if dispatched {
                    "Save result unknown. Reopen and compare"
                } else {
                    "Disconnected before sending"
                };
                let _ = preview.saved(&request, Err(message.into()));
            }
        }
    }

    pub(crate) fn preserve_document(&self) -> Option<std::io::Result<std::path::PathBuf>> {
        if let Some(path) = &self.reader_route.exit_draft {
            return Some(Ok(path.clone()));
        }
        let Body::Text(reader) = &self.file_preview.as_ref()?.body else {
            return None;
        };
        reader
            .doc
            .dirty
            .then(|| reader.doc.preserve(&crate::client::draft::root()))
    }

    fn document_scope(&self, title: &str) -> crate::client::draft::Scope {
        // A fresh open authorizes a new boot. The opaque version binds the
        // actual root, file identity and bytes independently of the launch.
        crate::client::draft::scope(&self.active_endpoint_id.storage_key(), title)
    }

    pub(crate) fn document_dirty(&self) -> bool {
        self.file_preview.as_ref().is_some_and(FilePreview::dirty)
    }

    pub(crate) fn take_document_save(&mut self) -> Option<(String, String, Vec<u8>)> {
        if self.reader_route.dispatched || self.reader_route.save.is_none() {
            return None;
        }
        let preview = self.file_preview.as_ref()?;
        let Body::Text(reader) = &preview.body else {
            return None;
        };
        if reader.doc.recovery_scope != Some(self.document_scope(&reader.path)) {
            self.cancel_document_save();
            return None;
        }
        let request = self.reader_route.save.as_ref()?;
        self.reader_route.dispatched = true;
        Some((
            request.baseline.source.clone(),
            request.baseline.version.clone(),
            request.bytes.clone(),
        ))
    }

    // The connection serializes replies. It must resolve an ambiguous receipt
    // before reporting completion. Never turn a reconnect into a retry.
    pub(crate) fn finish_document_save(&mut self, result: Result<String, String>) {
        if !std::mem::take(&mut self.reader_route.dispatched) {
            return;
        }
        let Some(request) = self.reader_route.save.take() else {
            return;
        };
        let result = result.map(|version| Baseline {
            source: request.baseline.source.clone(),
            version,
            byte_len: request.bytes.len() as u64,
        });
        if let Some(preview) = &mut self.file_preview {
            if matches!(preview.saved(&request, result), Intent::Close) {
                if !self.install_next_preview() {
                    if self.reader_route.focused {
                        self.dock_focused = false;
                    }
                    self.clear_file_preview();
                }
            } else {
                self.cancel_preview_switch();
            }
        }
    }

    fn cancel_preview_switch(&mut self) {
        if self.reader_route.next.take().is_some() {
            self.preview_worker.cancel();
        }
    }

    fn install_next_preview(&mut self) -> bool {
        let Some(next) = self.reader_route.next.take() else {
            return false;
        };
        self.reader_route.generation = self.reader_route.generation.wrapping_add(1);
        self.reader_route.focused = next.standalone || !self.dock_is_focused();
        self.file_preview = Some(next);
        true
    }

    // Keep the original reader, including its undo history, until Close.
    // A decoder started for a queued image belongs to that image alone.
    pub(super) fn replace_preview(&mut self, next: FilePreview) -> bool {
        if self.reader_route.save.is_some() || self.reader_route.next.is_some() {
            return false;
        }
        self.terminal_link = None;
        self.preview_worker.cancel();
        self.reader_route.next = Some(next);
        if let Some(preview) = &mut self.file_preview {
            if !matches!(preview.request_close(), Intent::Close) {
                preview.cancel_capture();
                self.reader_route.focused = true;
                return true;
            }
        }
        self.install_next_preview()
    }

    pub(crate) fn clear_file_preview(&mut self) {
        self.terminal_link = None;
        self.cancel_preview_switch();
        if self.document_dirty() {
            if let Some(preview) = &mut self.file_preview {
                preview.cancel_capture();
                if let Some(reader) = preview.reader_mut() {
                    if reader.popup == Popup::Confirm {
                        reader.popup = Popup::None;
                    }
                    reader.close_after_save = false;
                }
            }
            return;
        }
        if self.file_preview.take().is_some() {
            self.preview_worker.cancel();
            self.reader_route.focused = false;
        }
    }

    pub(in crate::client::shell) fn preview_focus(&self) -> Option<u64> {
        // Keep the dock's instance active for browser reconciliation. A click
        // inside the reader takes keyboard ownership independently of it.
        (self.file_preview.is_some()
            && (self.reader_route.focused || !self.dock_is_focused())
            && self.mode == ClientShellMode::Terminal
            && self.overlay.is_none()
            && !self.popup_pending
            && self.popup_terminal_id.is_none())
        .then_some(self.reader_route.generation)
    }

    pub(in crate::client::shell) fn focus_browser(&mut self) {
        if let Some(preview) = &mut self.file_preview {
            preview.cancel_capture();
            if !preview.confirming() {
                self.reader_route.focused = false;
            }
        }
    }

    fn apply_preview_intent(&mut self, intent: Intent, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        match intent {
            Intent::Close => {
                if !self.install_next_preview() {
                    let standalone = self.link_preview_visible();
                    self.clear_file_preview();
                    if !standalone {
                        self.set_dock_focused(false, outcome);
                    }
                }
            }
            Intent::Save(request) => {
                self.reader_route.save = Some(request);
                self.reader_route.dispatched = false;
            }
            Intent::Copy { text, cut } => {
                #[cfg(not(test))]
                let ok = crate::selection::write_osc52_bytes(text.as_bytes());
                #[cfg(test)]
                let ok = {
                    self.reader_route.clipboard = Some(text.clone());
                    true
                };
                if let Some(preview) = &mut self.file_preview {
                    preview.copied(&text, cut, ok);
                }
            }
            Intent::Paste => {
                #[cfg(not(test))]
                let clipboard = crate::platform::read_clipboard_text();
                #[cfg(test)]
                let clipboard = self.reader_route.clipboard.clone();
                if let Some(text) = clipboard {
                    self.preview_paste(&text, outcome);
                } else if let Some(reader) =
                    self.file_preview.as_mut().and_then(FilePreview::reader_mut)
                {
                    reader.doc.message = "Clipboard unavailable".into();
                }
            }
            Intent::Handled => {
                if self.reader_route.save.is_none()
                    && !self
                        .file_preview
                        .as_ref()
                        .is_some_and(FilePreview::confirming)
                {
                    self.cancel_preview_switch();
                }
            }
        }
    }

    pub(in crate::client::shell) fn preview_paste(
        &mut self,
        text: &str,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.preview_focus().is_none() {
            return false;
        }
        if self.pane_surface.is_none()
            || self.snapshot.is_none()
            || self.endpoint_status(&self.active_endpoint_id)
                == Some(ClientEndpointStatus::Reconnecting)
        {
            return true;
        }
        if let Some(preview) = &mut self.file_preview {
            preview.paste(text);
            outcome.repaint = true;
        }
        true
    }

    pub(in crate::client::shell) fn preview_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let focused = self.preview_focus().is_some();
        let offline = self.endpoint_status(&self.active_endpoint_id)
            == Some(ClientEndpointStatus::Reconnecting);
        if focused
            && offline
            && key.kind == KeyEventKind::Press
            && key.modifiers == crossterm::event::KeyModifiers::CONTROL
            && matches!(key.code, KeyCode::Char('q' | 'Q'))
            && self.document_dirty()
        {
            match self.preserve_document() {
                Some(Ok(path)) => {
                    self.reader_route.exit_draft = Some(path);
                    outcome.detach = true;
                }
                _ => {
                    self.set_endpoint_error(
                        "Cannot create private draft. Edits retained in memory",
                    );
                    outcome.repaint = true;
                }
            }
            return true;
        }
        if focused && offline && self.document_dirty() {
            return true;
        }
        let diff = self.git_diff_visible();
        let Some(preview) = &mut self.file_preview else {
            return false;
        };
        // Preserve dock navigation until the user clicks into the reader.
        if !focused
            && (!key.modifiers.is_empty()
                || !(matches!(key.code, KeyCode::Esc | KeyCode::PageUp | KeyCode::PageDown)
                    || diff && matches!(key.code, KeyCode::Char('[' | ']'))))
        {
            return false;
        }
        if ((self.pane_surface.is_none() || self.snapshot.is_none()) && key.code != KeyCode::Esc)
            || (preview.unseen_confirmation() && matches!(key.code, KeyCode::Char('d' | 'D')))
            || (key.kind == KeyEventKind::Repeat && key.code == KeyCode::Esc)
        {
            return true;
        }
        let intent = if preview.is_text() {
            preview.key(key)
        } else if key.code == KeyCode::Esc {
            preview.request_close()
        } else {
            Intent::Handled
        };
        self.apply_preview_intent(intent, outcome);
        true
    }

    pub(in crate::client::shell) fn preview_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some((cols, rows)) = self.last_composed_size else {
            return false;
        };
        if self.file_preview.is_none() || self.pane_surface.is_none() || self.snapshot.is_none() {
            return false;
        }
        let area = self.layout(cols, rows).pane_surface;
        if self.endpoint_status(&self.active_endpoint_id)
            == Some(ClientEndpointStatus::Reconnecting)
            && self.document_dirty()
        {
            return contains(area, (mouse.column, mouse.row));
        }
        let Some(preview) = &mut self.file_preview else {
            return false;
        };
        let inside = contains(area, (mouse.column, mouse.row));
        if mouse.kind == MouseEventKind::Moved {
            // Keep cached document pixels across motion within a single target.
            if let Body::Text(reader) = &mut preview.body {
                let hover = if inside {
                    reader
                        .layout(Rect::new(0, 0, area.width, area.height))
                        .hit(mouse.column - area.x, mouse.row - area.y)
                        .map(|(action, _)| action)
                } else {
                    None
                };
                if reader.hover != hover {
                    reader.hover = hover;
                    preview.cached = None;
                    outcome.repaint = true;
                }
            }
            return inside;
        }
        let dismiss = preview.confirming() && mouse.kind == MouseEventKind::Down(MouseButton::Left);
        if !preview.captured() && !dismiss && !inside {
            return false;
        }
        if let MouseEventKind::Down(button) = mouse.kind {
            self.preview_release = Some(button);
            if preview.unseen_confirmation() {
                return true;
            }
            if !preview.is_text() {
                let intent = preview.request_close();
                self.apply_preview_intent(intent, outcome);
                return true;
            }
            if button == MouseButton::Left {
                self.reader_route.focused = true;
            }
        }
        if preview.is_text() {
            let intent = preview.mouse(area, mouse, self.config.mouse_scroll_lines);
            self.apply_preview_intent(intent, outcome);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::shell::{tests::snapshot, ClientShellConfig};
    use crate::input::TerminalKey;
    use crossterm::event::KeyModifiers;

    #[test]
    fn document_disconnect_retains_dirty_text_and_never_replays_a_lost_save() {
        for dispatched in [false, true] {
            let mut shell =
                ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
            shell.set_snapshot(Box::new(snapshot()));
            shell
                .open_document(
                    "a".into(),
                    b"base".to_vec(),
                    "opaque".into(),
                    "v1".into(),
                    1,
                    1,
                )
                .unwrap();
            let preview = shell.file_preview.as_mut().unwrap();
            preview.reader_mut().unwrap().doc.editing = true;
            preview.paste("draft ");
            let save = TerminalKey::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
            let intent = preview.key(&save);
            shell.apply_preview_intent(intent, &mut ClientShellInput::default());
            if dispatched {
                assert_eq!(shell.take_document_save().unwrap().2, b"draft base");
            }
            shell.document_connection_lost(&ClientEndpointId::Local);
            shell.reset_endpoint_projection();
            shell.finish_document_save(Ok("late".into()));
            shell.set_snapshot(Box::new(snapshot()));
            assert!(shell.document_dirty());
            assert!(shell.take_document_save().is_none());
            let intent = shell.file_preview.as_mut().unwrap().key(&save);
            shell.apply_preview_intent(intent, &mut ClientShellInput::default());
            assert_eq!(
                shell.take_document_save(),
                Some(("opaque".into(), "v1".into(), b"draft base".to_vec()))
            );
        }
    }
}
