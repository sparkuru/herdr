//! Client-owned focus, clipboard effects and the single outstanding save.
use super::*;
use crossterm::event::{KeyEventKind, MouseButton};

#[derive(Clone, Debug, PartialEq, Eq)]
struct PanelSaveTarget {
    endpoint: ClientEndpointId,
    id: u64,
}

#[derive(Default)]
pub(in crate::client::shell) struct ReaderRoute {
    focused: bool,
    generation: u64,
    pub(super) next: Option<FilePreview>,
    save: Option<SaveRequest>,
    panel_save: Option<PanelSaveTarget>,
    dispatched: bool,
    pub(in crate::client::shell) link_edit: crate::client::shell::terminal_link::edit::State,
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

    pub(crate) fn file_title(&self) -> &str {
        &self.title
    }

    pub(crate) fn file_path(&self) -> &str {
        match &self.body {
            Body::Text(reader) => &reader.path,
            _ => &self.title,
        }
    }

    pub(crate) fn file_text(&self) -> Option<&str> {
        match &self.body {
            Body::Text(reader) => Some(&reader.doc.current.text),
            _ => None,
        }
    }

    pub(crate) fn file_message(&mut self, message: &str) {
        if let Some(reader) = self.reader_mut() {
            reader.doc.message = message.into();
        }
    }

    pub(crate) fn preserve_file_draft(
        &self,
        root: &std::path::Path,
    ) -> Option<std::io::Result<std::path::PathBuf>> {
        let Body::Text(reader) = &self.body else {
            return None;
        };
        reader.doc.dirty.then(|| reader.doc.preserve(root))
    }

    fn recovery_matches(&self, scope: &crate::client::draft::Scope) -> bool {
        matches!(
            &self.body,
            Body::Text(reader) if reader.doc.recovery_scope.as_ref() == Some(scope)
        )
    }

    pub(crate) fn file_can_append(&self) -> bool {
        matches!(&self.body, Body::Text(reader) if reader.doc.writable())
    }

    /// Append into the native document without publishing it. Save remains a
    /// separate explicit action with the original baseline and encoding.
    pub(crate) fn file_append(&mut self, text: &str) -> Result<(), String> {
        let Some(reader) = self.reader_mut() else {
            return Err("File is not text".into());
        };
        if !reader.doc.writable() {
            reader.doc.message = "Read only".into();
            return Err("Read only".into());
        }
        if text.is_empty() {
            return Ok(());
        }
        let len = reader.doc.current.text.len();
        let value = if len > 0 && !reader.doc.current.text.ends_with('\n') {
            format!("\n{text}")
        } else {
            text.to_owned()
        };
        let cursor = reader.doc.current.cursor;
        let anchor = reader.doc.current.anchor;
        let editing = reader.doc.editing;
        reader.doc.editing = true;
        reader.doc.current.position(len, false);
        reader.insert(&value, false);
        reader.doc.editing = editing;
        if reader.doc.current.text.len() == len {
            reader.doc.current.position(cursor, false);
            reader.doc.current.anchor = anchor;
            return Err(reader.doc.message.clone());
        }
        Ok(())
    }
}

impl ClientShellState {
    /// Replace only the preview's document model after a complete, versioned
    /// source read. Logical positions are mapped into the new original.
    pub(in crate::client::shell) fn install_link_document(
        &mut self,
        bytes: Vec<u8>,
        source: String,
        version: String,
        preview_missing_target: Option<(usize, usize)>,
    ) -> Result<(), String> {
        fn position(doc: &Document, byte: usize) -> (usize, usize) {
            let byte = byte.min(doc.current.text.len());
            let line = doc.line(byte);
            let start = doc.lines[line];
            (line, doc.current.text[start..byte].graphemes(true).count())
        }
        fn offset(doc: &Document, (line, column): (usize, usize)) -> usize {
            let line = line.min(doc.lines.len().saturating_sub(1));
            let start = doc.lines[line];
            let end = doc.end(line);
            doc.current.text[start..end]
                .grapheme_indices(true)
                .nth(column)
                .map_or(end, |(index, _)| start + index)
        }
        let path = self
            .file_preview
            .as_ref()
            .filter(|preview| preview.standalone && !preview.dirty())
            .map(|preview| preview.file_path().to_owned())
            .ok_or("File preview changed")?;
        let scope = self.document_scope(&path);
        let preview = self.file_preview.as_mut().ok_or("File preview changed")?;
        let reader = preview.reader_mut().ok_or("File preview changed")?;
        let at_start = reader.doc.current.cursor == 0 && reader.doc.current.anchor == 0;
        let cursor = position(&reader.doc, reader.doc.current.cursor);
        let selection = position(&reader.doc, reader.doc.current.anchor);
        let top = position(
            &reader.doc,
            reader.starts.get(reader.top).copied().unwrap_or(0),
        );
        let baseline = Baseline {
            source,
            version,
            byte_len: bytes.len() as u64,
        };
        let mut original = Document::complete(bytes, baseline, None)?;
        original.current.cursor = offset(&original, cursor);
        original.current.anchor = offset(&original, selection);
        let top = offset(&original, top);
        original.recovery_scope = Some(scope);
        original.editing = true;
        reader.doc = original;
        reader.read_only_reason = None;
        reader.popup = Popup::None;
        reader.changed_at(top);
        if at_start {
            if let Some((line, column)) = preview_missing_target {
                reader.goto(line, column);
            }
        }
        let title = preview
            .title
            .strip_prefix("[truncated] ")
            .unwrap_or(&preview.title);
        preview.title = title
            .strip_suffix(" · Line outside preview")
            .unwrap_or(title)
            .to_owned();
        Ok(())
    }

    pub(in crate::client::shell) fn link_edit_error(&mut self, message: &str) {
        if let Some(reader) = self.file_preview.as_mut().and_then(FilePreview::reader_mut) {
            reader.read_only_reason = Some(message.into());
            reader.explain_read_only();
        }
    }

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
        let endpoint = self.active_endpoint_id.clone();
        if self.panel_files_take_pending(&endpoint) {
            if let Some(reader) = preview.reader_mut() {
                reader.embedded = true;
            }
            let title = preview.file_title().to_owned();
            let index = self.panel_files_insert(&endpoint, title, preview, true);
            self.note_select_file(index);
            return Ok(());
        }
        if !self.replace_preview(preview) {
            return Err("Finish the current save or confirmation first".into());
        }
        Ok(())
    }

    pub(crate) fn show_remote_file_in_panel(
        &mut self,
        title: DocumentTitle,
        text: String,
        line: usize,
        outcome: &mut ClientShellInput,
    ) {
        let mut reader = Reader::source(&title.key, text, 0);
        reader.embedded = true;
        reader.read_only_reason = title.read_only_reason;
        if let Some(reason) = &reader.read_only_reason {
            reader.doc.message.clone_from(reason);
        }
        let mut preview = FilePreview {
            standalone: false,
            body: Body::Text(Box::new(reader)),
            title: title.display,
            cached: None,
        };
        if line > 1 {
            preview.locate(line, 1);
        }
        let endpoint = self.active_endpoint_id.clone();
        let panel_title = preview.file_title().to_owned();
        let index = self.panel_files_insert(&endpoint, panel_title, preview, true);
        self.panel_files_take_pending(&endpoint);
        self.panel_files_set_active(&endpoint, index);
        self.note_select_file(index);
        outcome.repaint = true;
    }

    pub(crate) fn move_preview_to_panel(&mut self, outcome: &mut ClientShellInput) -> bool {
        if self.reader_route.link_edit.has_grant() {
            if let Some(preview) = &mut self.file_preview {
                preview.file_message("Linked editing stays in the reader");
            }
            outcome.repaint = true;
            return false;
        }
        let endpoint = self.active_endpoint_id.clone();
        let Some(mut preview) = self.file_preview.take() else {
            return false;
        };
        preview.standalone = false;
        if let Some(reader) = preview.reader_mut() {
            reader.embedded = true;
        }
        let title = preview.file_title().to_owned();
        let dedupe = self.reader_route.save.is_none();
        let index = self.panel_files_insert(&endpoint, title, preview, dedupe);
        self.panel_files_take_pending(&endpoint);
        if self.reader_route.save.is_some() && self.reader_route.panel_save.is_none() {
            if let Some(id) = self.panel_files_id_at(&endpoint, index) {
                self.reader_route.panel_save = Some(PanelSaveTarget {
                    endpoint: endpoint.clone(),
                    id,
                });
            }
        }
        self.panel_files_set_active(&endpoint, index);
        self.reader_route.next = None;
        self.reader_route.focused = false;
        self.preview_worker.cancel();
        self.terminal_link = None;
        self.reader_route.link_edit = Default::default();
        self.note_select_file(index);
        outcome.repaint = true;
        true
    }

    pub(crate) fn panel_file_pending(&self) -> bool {
        self.panel_files_pending(&self.active_endpoint_id)
    }

    pub(crate) fn expect_panel_file_open(&mut self) {
        let endpoint = self.active_endpoint_id.clone();
        self.panel_files_expect_open(&endpoint);
    }

    pub(crate) fn clear_panel_file_pending(&mut self) {
        let endpoint = self.active_endpoint_id.clone();
        self.panel_files_clear_pending(&endpoint);
    }

    pub(crate) fn set_panel_file_message(&mut self, index: usize, message: &str) {
        let endpoint = self.active_endpoint_id.clone();
        if let Some(preview) = self.notes.files.preview_mut(&endpoint, index) {
            preview.file_message(message);
        }
    }

    pub(crate) fn begin_panel_save(&mut self, index: usize, request: SaveRequest) {
        let endpoint = self.active_endpoint_id.clone();
        let Some(id) = self.panel_files_id_at(&endpoint, index) else {
            if let Some(preview) = self.notes.files.preview_mut(&endpoint, index) {
                let _ = preview.saved(&request, Err("File is no longer open".into()));
            }
            return;
        };
        if self.reader_route.save.is_some() {
            if let Some(preview) = self.notes.files.preview_mut(&endpoint, index) {
                let _ = preview.saved(&request, Err("Another save is in progress".into()));
            }
            return;
        }
        self.reader_route.save = Some(request);
        self.reader_route.dispatched = false;
        self.reader_route.panel_save = Some(PanelSaveTarget { endpoint, id });
    }

    pub(crate) fn document_connection_lost(&mut self, endpoint: &ClientEndpointId) {
        let panel_target = self
            .reader_route
            .panel_save
            .as_ref()
            .is_some_and(|target| &target.endpoint == endpoint);
        if !self.endpoint_is_active(endpoint) {
            if panel_target {
                self.cancel_document_save();
            }
            return;
        }
        if panel_target {
            // Keep the panel tab and its unsaved draft. Only release the
            // in-flight save so it can be retried after reconnection.
            self.cancel_document_save();
            return;
        }
        if !self.document_dirty() {
            return;
        }
        self.clear_file_preview();
        self.reader_route.focused = true;
        self.cancel_document_save();
    }

    fn cancel_document_save(&mut self) {
        // The adapter and its receipt channel are retiring. Neither queued
        // bytes nor a possibly committed request may enter a new connection.
        let target = self.reader_route.panel_save.take();
        if let Some(request) = self.reader_route.save.take() {
            let dispatched = std::mem::take(&mut self.reader_route.dispatched);
            let message = if dispatched {
                "Save result unknown. Reopen and compare"
            } else {
                "Disconnected before sending"
            };
            if let Some(target) = target {
                if let Some(preview) =
                    self.panel_files_preview_by_id_mut(&target.endpoint, target.id)
                {
                    let _ = preview.saved(&request, Err(message.into()));
                }
            } else if let Some(preview) = &mut self.file_preview {
                let _ = preview.saved(&request, Err(message.into()));
            }
        }
    }

    pub(crate) fn preserve_document(&self) -> Option<std::io::Result<std::path::PathBuf>> {
        if let Some(path) = &self.reader_route.exit_draft {
            return Some(Ok(path.clone()));
        }
        self.file_preview
            .as_ref()?
            .preserve_file_draft(&crate::client::draft::root())
    }

    fn document_scope(&self, title: &str) -> crate::client::draft::Scope {
        // A fresh open authorizes a new boot. The opaque version binds the
        // actual root, file identity and bytes independently of the launch.
        crate::client::draft::scope(&self.active_endpoint_id.storage_key(), title)
    }

    pub(crate) fn document_dirty(&self) -> bool {
        self.file_preview.as_ref().is_some_and(FilePreview::dirty)
            || self.reader_route.panel_save.as_ref().is_some_and(|target| {
                self.panel_files_preview_by_id(&target.endpoint, target.id)
                    .is_some_and(FilePreview::dirty)
            })
    }

    pub(crate) fn take_document_save(&mut self) -> Option<(String, String, Vec<u8>)> {
        self.take_document_save_for(false)
    }

    pub(crate) fn linked_save_pending(&self) -> bool {
        self.reader_route
            .save
            .as_ref()
            .is_some_and(|request| request.baseline.source.starts_with("terminal-link:"))
    }

    pub(in crate::client::shell) fn take_link_document_save(
        &mut self,
    ) -> Option<(String, String, Vec<u8>)> {
        self.take_document_save_for(true)
    }

    fn take_document_save_for(&mut self, link: bool) -> Option<(String, String, Vec<u8>)> {
        if self.reader_route.dispatched || self.reader_route.save.is_none() {
            return None;
        }
        if self
            .reader_route
            .save
            .as_ref()?
            .baseline
            .source
            .starts_with("terminal-link:")
            != link
        {
            return None;
        }
        if let Some(target) = self.reader_route.panel_save.clone() {
            let valid = self
                .panel_files_preview_by_id(&target.endpoint, target.id)
                .is_some_and(|preview| {
                    preview.is_text()
                        && preview.dirty()
                        && preview.recovery_matches(&self.document_scope(preview.file_path()))
                });
            if !valid {
                self.cancel_document_save();
                return None;
            }
            let request = self.reader_route.save.as_ref()?;
            self.reader_route.dispatched = true;
            return Some((
                request.baseline.source.clone(),
                request.baseline.version.clone(),
                request.bytes.clone(),
            ));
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
        let target = self.reader_route.panel_save.take();
        let Some(request) = self.reader_route.save.take() else {
            return;
        };
        let source = request.baseline.source.clone();
        let byte_len = request.bytes.len() as u64;
        let result = result.map(|version| Baseline {
            source,
            version,
            byte_len,
        });
        if let Some(target) = target {
            let closed = self
                .panel_files_preview_by_id_mut(&target.endpoint, target.id)
                .is_some_and(|preview| matches!(preview.saved(&request, result), Intent::Close));
            if closed {
                self.panel_files_close_by_id(&target.endpoint, target.id);
            }
            return;
        }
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
        self.reader_route.link_edit = Default::default();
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
        self.reader_route.link_edit = Default::default();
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
                if self.reader_route.save.is_some() {
                    if let Some(preview) = &mut self.file_preview {
                        let _ = preview.saved(&request, Err("Another save is in progress".into()));
                    }
                } else {
                    let link = request.baseline.source.starts_with("terminal-link:");
                    self.reader_route.save = Some(request);
                    self.reader_route.panel_save = None;
                    self.reader_route.dispatched = false;
                    if link {
                        if let Some((params, url)) = self.queue_link_save() {
                            outcome
                                .actions
                                .push(ClientShellAction::PreviewFileLink { params, url });
                        } else if self.take_link_document_save().is_some() {
                            self.finish_document_save(Err(
                                "Linked file authorization unavailable".into()
                            ));
                        }
                    }
                }
            }
            Intent::EditSource => {
                if let Some((params, url)) = self.queue_link_open() {
                    outcome
                        .actions
                        .push(ClientShellAction::PreviewFileLink { params, url });
                } else if let Some(reader) =
                    self.file_preview.as_mut().and_then(FilePreview::reader_mut)
                {
                    reader.explain_read_only();
                }
            }
            Intent::Panel => {
                self.move_preview_to_panel(outcome);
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
    fn linked_edit_installs_original_bytes_and_preserves_logical_position() {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        shell.set_snapshot(Box::new(snapshot()));
        shell.show_link_text("/doc.md".into(), "preview\n界xy".into(), Some(2), Some(2));
        let bytes = b"\xef\xbb\xbforiginal\r\n\xe7\x95\x8cxy\r\nlast".to_vec();
        shell
            .install_link_document(bytes.clone(), "terminal-link:8".into(), "v1".into(), None)
            .unwrap();
        let preview = shell.file_preview.as_mut().unwrap();
        let reader = preview.reader_mut().unwrap();
        assert_eq!(reader.doc.current.text, "original\r\n界xy\r\nlast");
        assert!(reader.doc.editable());
        let line = reader.doc.line(reader.doc.current.cursor);
        assert_eq!(line, 1);
        assert_eq!(
            &reader.doc.current.text[reader.doc.lines[line]..reader.doc.current.cursor],
            "界"
        );
        assert!(!reader.doc.dirty);
        assert_eq!(
            reader.doc.current.encoding.encode(&reader.doc.current.text),
            bytes
        );
    }

    #[test]
    fn linked_edit_can_reach_a_line_beyond_the_preview() {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        shell.set_snapshot(Box::new(snapshot()));
        shell.show_link_text("/doc.md".into(), "first".into(), None, None);
        shell
            .install_link_document(
                b"first\nsecond\nthird".to_vec(),
                "terminal-link:9".into(),
                "v1".into(),
                Some((3, 2)),
            )
            .unwrap();
        let reader = shell.file_preview.as_mut().unwrap().reader_mut().unwrap();
        assert_eq!(reader.doc.line(reader.doc.current.cursor), 2);
        assert_eq!(
            reader.doc.current.text.as_bytes()[reader.doc.current.cursor],
            b'h'
        );
    }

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
