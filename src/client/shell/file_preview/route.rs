//! Client-owned focus, clipboard effects and the single outstanding save.
use super::*;
use crossterm::event::{KeyEventKind, MouseButton};

#[derive(Clone, Debug, PartialEq, Eq)]
struct PanelSaveTarget {
    endpoint: ClientEndpointId,
    id: u64,
}

pub(in crate::client::shell) struct CopiedFilePaths {
    pub(in crate::client::shell) endpoint: ClientEndpointId,
    pub(in crate::client::shell) generation: u64,
    pub(in crate::client::shell) boot: String,
    pub(in crate::client::shell) clipboard_generation: u64,
    pub(in crate::client::shell) stale_clipboard: Option<u64>,
    pub(in crate::client::shell) text: String,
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
    pub(in crate::client::shell) copied_file_paths: Option<CopiedFilePaths>,
    #[cfg(test)]
    pub(in crate::client::shell) clipboard: Option<String>,
}

/// Bind a context menu to the exact reader and selection captured on right down.
#[derive(Debug)]
pub(in crate::client::shell) struct MenuTarget {
    endpoint: ClientEndpointId,
    generation: Option<u64>,
    boot: String,
    workspace: Option<String>,
    tab: Option<String>,
    reader_generation: u64,
    reader_id: Option<live::ViewId>,
    baseline: Option<Baseline>,
    text: bool,
    editable: bool,
    selection: Range<usize>,
    selected_text: String,
}

impl MenuTarget {
    pub(in crate::client::shell) fn groups(&self) -> Vec<Vec<ClientContextMenuItem<'static>>> {
        use ClientContextMenuAction as Action;
        let item = |label, action| ClientContextMenuItem { label, action };
        let mut groups = vec![vec![item("Split", Action::ReaderSplit)]];
        groups.extend(document_menu_groups(
            self.text,
            self.editable,
            !self.selection.is_empty(),
        ));
        groups.push(vec![item("Close", Action::EditorClose)]);
        groups
    }

    pub(in crate::client::shell) fn activate(
        self,
        shell: &mut ClientShellState,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use ClientContextMenuAction as Action;
        let current_scope = shell.snapshot.as_deref().is_some_and(|snapshot| {
            self.endpoint == shell.active_endpoint_id
                && self.generation == shell.active_snapshot_generation
                && self.boot == snapshot.boot_id
                && self.workspace == snapshot.focused_workspace_id
                && self.tab == snapshot.focused_tab_id
        });
        if !current_scope
            || self.reader_generation != shell.reader_route.generation
            || shell.mode != ClientShellMode::Terminal
            || shell.pane_surface.is_none()
            || shell.popup_pending
            || shell.popup_terminal_id.is_some()
        {
            return;
        }
        let Some(preview) = shell.file_preview.as_ref() else {
            return;
        };
        let (reader_id, baseline, popup_open) = match &preview.body {
            Body::Text(reader) => (
                Some(reader.live_id),
                reader.doc.baseline(),
                reader.popup != Popup::None,
            ),
            _ => (None, None, false),
        };
        if self.reader_id != reader_id || self.baseline.as_ref() != baseline || popup_open {
            return;
        }
        if matches!(
            action,
            Action::DocumentFind
                | Action::EditorUndo
                | Action::EditorRedo
                | Action::EditorCut
                | Action::EditorCopy
                | Action::EditorPaste
                | Action::EditorSelectAll
        ) {
            if !self.text || !preview.document_text_actions_available() {
                return;
            }
            if matches!(
                action,
                Action::EditorUndo | Action::EditorRedo | Action::EditorCut | Action::EditorPaste
            ) && (!self.editable || !preview.document_text_mutations_available())
            {
                return;
            }
            if matches!(
                action,
                Action::EditorCut | Action::EditorCopy | Action::EditorPaste
            ) {
                let selection = preview.note_selection();
                if selection != self.selection
                    || preview.note_text().get(selection) != Some(self.selected_text.as_str())
                    || (matches!(action, Action::EditorCut | Action::EditorCopy)
                        && self.selection.is_empty())
                {
                    return;
                }
            }
        }
        match action {
            Action::ReaderSplit => {
                shell.move_preview_to_panel(outcome);
            }
            Action::EditorClose => {
                shell.notes.focused = false;
                shell.ports.focused = false;
                shell.reader_route.focused = true;
                if let Some(preview) = &mut shell.file_preview {
                    let intent = preview.request_close();
                    shell.apply_preview_intent(intent, outcome);
                }
            }
            Action::DocumentFind
            | Action::EditorUndo
            | Action::EditorRedo
            | Action::EditorCut
            | Action::EditorCopy
            | Action::EditorPaste
            | Action::EditorSelectAll => {
                let Some(key) = document_menu_key(action) else {
                    return;
                };
                shell.notes.focused = false;
                shell.ports.focused = false;
                shell.reader_route.focused = true;
                shell.preview_key(
                    &crate::input::TerminalKey::new(
                        KeyCode::Char(key),
                        crossterm::event::KeyModifiers::CONTROL,
                    ),
                    outcome,
                );
            }
            _ => return,
        }
        outcome.repaint = true;
    }
}

impl FilePreview {
    // An asynchronous open may race typing or an already buffered click.
    // Do not interpret either as discard before showing the prompt.
    fn unseen_confirmation(&self) -> bool {
        matches!(&self.body, Body::Text(r) if r.popup == Popup::Confirm && !r.confirm_visible)
    }

    pub(in crate::client::shell) fn confirming(&self) -> bool {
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
        preview.origin = title.origin;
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
            origin: title.origin,
            cached: None,
        };
        if line > 1 {
            preview.locate(line, 1);
        }
        let endpoint = self.active_endpoint_id.clone();
        self.panel_files_take_pending(&endpoint);
        self.open_editor(preview, true);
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
        if !self.editor_active()
            && !self.can_split_editor(&self.focused_pane_id().unwrap_or_default())
        {
            self.set_endpoint_error("Not enough room to split. Enlarge the terminal first.");
            outcome.repaint = true;
            return false;
        }
        let Some(mut preview) = self.file_preview.take() else {
            return false;
        };
        let link = preview.standalone;
        if let Some(reader) = preview.reader_mut() {
            reader.embedded = true;
        }
        let decoding = !preview.is_text();
        let index = self.open_editor(preview, true);
        if link {
            if let Some(id) = self.panel_files_id_at(&endpoint, index) {
                self.notes.files.set_link_origin(
                    &endpoint,
                    id,
                    std::mem::take(&mut self.reader_route.link_edit),
                );
            }
        }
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
        if decoding && self.preview_worker.loading() {
            self.editors.image = self
                .panel_files_id_at(&endpoint, index)
                .map(|id| (endpoint.clone(), id));
        }
        self.terminal_link = None;
        self.reader_route.link_edit = Default::default();
        self.focus_editor();
        outcome.resize = true;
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

    // The single linked editing protocol owns a standalone reader. Move the
    // selected preview with its original authorization, then request fresh bytes.
    pub(in crate::client::shell) fn edit_link_from_editor(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        if self.file_preview.is_some()
            || self.reader_route.save.is_some()
            || self.reader_route.next.is_some()
        {
            self.set_panel_file_message(index, "Finish the current save or confirmation first");
            return;
        }
        let endpoint = self.active_endpoint_id.clone();
        let Some((id, mut preview, link)) = self.notes.files.take_link(&endpoint, index) else {
            self.set_panel_file_message(index, "Reopen the link to authorize editing");
            return;
        };
        self.forget_editor(&endpoint, id);
        if let Some(reader) = preview.reader_mut() {
            reader.embedded = false;
            reader.panel_split = false;
        }
        self.reader_route.next = Some(preview);
        self.install_next_preview();
        self.reader_route.link_edit = link;
        self.apply_preview_intent(Intent::EditSource, outcome);
    }

    // Keep the original reader, including its undo history, until Close.
    // A decoder started for a queued image belongs to that image alone.
    pub(super) fn replace_preview(&mut self, next: FilePreview) -> bool {
        let endpoint = self.active_endpoint_id.clone();
        let pinned = self.panel_files_take_pending(&endpoint);
        if (pinned || self.editor_active())
            && self.file_preview.is_none()
            && self.editor_scope_available()
        {
            self.terminal_link = None;
            let decoding = !next.is_text();
            let index = self.open_editor(next, pinned);
            if decoding {
                self.editors.image = self
                    .panel_files_id_at(&endpoint, index)
                    .map(|id| (endpoint, id));
            }
            return true;
        }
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
        if inside && mouse.kind == MouseEventKind::Down(MouseButton::Right) {
            // Existing reader popups and in-progress selection gestures own
            // input until dismissed; right-click must never replace them.
            if preview.captured()
                || matches!(&preview.body, Body::Text(reader) if reader.popup != Popup::None)
            {
                self.preview_release = Some(MouseButton::Right);
                return true;
            }
            let Some(snapshot) = self.snapshot.as_deref() else {
                return true;
            };
            let (reader_id, baseline) = match &preview.body {
                Body::Text(reader) => (Some(reader.live_id), reader.doc.baseline().cloned()),
                _ => (None, None),
            };
            let selection = preview.note_selection();
            let selected_text = preview
                .note_text()
                .get(selection.clone())
                .unwrap_or_default()
                .to_owned();
            let target = MenuTarget {
                endpoint: self.active_endpoint_id.clone(),
                generation: self.active_snapshot_generation,
                boot: snapshot.boot_id.clone(),
                workspace: snapshot.focused_workspace_id.clone(),
                tab: snapshot.focused_tab_id.clone(),
                reader_generation: self.reader_route.generation,
                reader_id,
                baseline,
                text: preview.document_text_actions_available(),
                editable: preview.document_text_mutations_available(),
                selection,
                selected_text,
            };
            self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
                target: ClientContextMenuTarget::Reader(target),
                x: mouse.column,
                y: mouse.row,
                highlighted: 0,
            }));
            self.preview_release = Some(MouseButton::Right);
            outcome.repaint = true;
            return true;
        }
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
                if button == MouseButton::Left
                    && mouse.row == area.y
                    && mouse.column >= area.right().saturating_sub(10)
                {
                    self.move_preview_to_panel(outcome);
                    return true;
                }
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
    use crate::client::shell::{
        tests::{snapshot, surface},
        ClientShellConfig,
    };
    use crate::input::TerminalKey;
    use crossterm::event::KeyModifiers;

    fn reader_menu_shell() -> ClientShellState {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        shell.config.mouse_capture = true;
        shell.set_snapshot(Box::new(snapshot()));
        shell.set_pane_surface(surface());
        shell.overlay = None;
        shell
            .open_document(
                "first".into(),
                b"alpha\nbeta".to_vec(),
                "first-source".into(),
                "v1".into(),
                1,
                1,
            )
            .unwrap();
        shell.compose(106, 30).expect("reader frame");
        shell
    }

    fn reader_menu_point(shell: &ClientShellState) -> (u16, u16) {
        let area = shell.layout(106, 30).pane_surface;
        (area.x + 4, area.y + 2)
    }

    fn reader_menu_open(shell: &mut ClientShellState, outcome: &mut ClientShellInput) {
        let (column, row) = reader_menu_point(shell);
        for kind in [
            MouseEventKind::Down(MouseButton::Right),
            MouseEventKind::Up(MouseButton::Right),
        ] {
            shell.handle_mouse(
                MouseEvent {
                    kind,
                    column,
                    row,
                    modifiers: KeyModifiers::NONE,
                },
                outcome,
            );
        }
        assert!(matches!(
            shell.overlay,
            Some(ClientShellOverlay::ContextMenu(_))
        ));
    }

    fn reader_menu_index(shell: &ClientShellState, action: ClientContextMenuAction) -> usize {
        let Some(ClientShellOverlay::ContextMenu(menu)) = &shell.overlay else {
            panic!("reader menu missing");
        };
        menu.items()
            .iter()
            .position(|item| item.action == action)
            .expect("reader action")
    }

    fn reader_menu_choose(
        shell: &mut ClientShellState,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        reader_menu_open(shell, outcome);
        let index = reader_menu_index(shell, action);
        shell.activate_context_menu_item(index, outcome);
    }

    #[test]
    fn reader_context_menu_is_above_reader_and_uses_existing_selection() {
        use ClientContextMenuAction as Action;

        let mut shell = reader_menu_shell();
        let mut outcome = ClientShellInput::default();
        reader_menu_open(&mut shell, &mut outcome);
        let Some(ClientShellOverlay::ContextMenu(menu)) = &shell.overlay else {
            panic!("reader menu missing");
        };
        let actions: Vec<_> = menu.items().iter().map(|item| item.action).collect();
        assert!(actions.contains(&Action::ReaderSplit));
        assert!(actions.contains(&Action::DocumentFind));
        assert!(actions.contains(&Action::EditorSelectAll));
        assert!(!actions.contains(&Action::EditorPaste));
        assert!(!actions.contains(&Action::EditorCut));
        assert_eq!(actions.last(), Some(&Action::EditorClose));
        shell.compose(106, 30).expect("menu frame");
        assert!(!shell.hits.context_menu_rows.is_empty());
        let paste = shell.handle_raw_events(vec![RawInputEvent::Paste("leak".into())]);
        assert!(paste.requests.is_empty());
        assert_eq!(
            shell.file_preview.as_ref().unwrap().file_text(),
            Some("alpha\nbeta")
        );
        let area = shell.layout(106, 30).pane_surface;
        let outside = (area.right() - 2, area.bottom() - 2);
        let dismiss = shell.handle_raw_events(
            [
                MouseEventKind::Down(MouseButton::Left),
                MouseEventKind::Up(MouseButton::Left),
            ]
            .into_iter()
            .map(|kind| {
                RawInputEvent::Mouse(MouseEvent {
                    kind,
                    column: outside.0,
                    row: outside.1,
                    modifiers: KeyModifiers::NONE,
                })
            })
            .collect(),
        );
        assert!(dismiss.requests.is_empty());
        assert!(shell.overlay.is_none());
        assert!(shell
            .file_preview
            .as_ref()
            .unwrap()
            .note_selection()
            .is_empty());
        reader_menu_open(&mut shell, &mut outcome);
        let index = reader_menu_index(&shell, Action::EditorSelectAll);
        shell.activate_context_menu_item(index, &mut outcome);
        reader_menu_choose(&mut shell, Action::EditorCopy, &mut outcome);
        assert_eq!(shell.reader_route.clipboard.as_deref(), Some("alpha\nbeta"));
        assert!(outcome.requests.is_empty());
    }

    #[test]
    fn reader_context_menu_editing_guards_stale_selection_and_confirmation() {
        use ClientContextMenuAction as Action;

        let mut shell = reader_menu_shell();
        shell
            .file_preview
            .as_mut()
            .unwrap()
            .reader_mut()
            .unwrap()
            .doc
            .editing = true;
        let mut outcome = ClientShellInput::default();
        reader_menu_choose(&mut shell, Action::EditorSelectAll, &mut outcome);
        reader_menu_choose(&mut shell, Action::EditorCut, &mut outcome);
        assert_eq!(shell.file_preview.as_ref().unwrap().file_text(), Some(""));
        reader_menu_choose(&mut shell, Action::EditorUndo, &mut outcome);
        assert_eq!(
            shell.file_preview.as_ref().unwrap().file_text(),
            Some("alpha\nbeta")
        );
        reader_menu_choose(&mut shell, Action::EditorRedo, &mut outcome);
        assert_eq!(shell.file_preview.as_ref().unwrap().file_text(), Some(""));
        reader_menu_choose(&mut shell, Action::EditorPaste, &mut outcome);
        assert_eq!(
            shell.file_preview.as_ref().unwrap().file_text(),
            Some("alpha\nbeta")
        );
        reader_menu_choose(&mut shell, Action::EditorSelectAll, &mut outcome);
        reader_menu_open(&mut shell, &mut outcome);
        let cut = reader_menu_index(&shell, Action::EditorCut);
        let _ = shell
            .file_preview
            .as_mut()
            .unwrap()
            .key(&TerminalKey::new(KeyCode::Home, KeyModifiers::NONE));
        shell.activate_context_menu_item(cut, &mut outcome);
        assert_eq!(
            shell.file_preview.as_ref().unwrap().file_text(),
            Some("alpha\nbeta")
        );

        shell.file_preview.as_mut().unwrap().paste("!");
        reader_menu_choose(&mut shell, Action::EditorClose, &mut outcome);
        assert!(shell.file_preview.as_ref().unwrap().confirming());
        let (column, row) = reader_menu_point(&shell);
        shell.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Right),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
            &mut outcome,
        );
        assert!(shell.overlay.is_none());
        assert!(shell.file_preview.as_ref().unwrap().confirming());
        assert!(outcome.requests.is_empty());
    }

    #[test]
    fn reader_context_menu_find_split_and_replacement_keep_targets_separate() {
        use ClientContextMenuAction as Action;

        let mut shell = reader_menu_shell();
        let mut outcome = ClientShellInput::default();
        reader_menu_choose(&mut shell, Action::DocumentFind, &mut outcome);
        assert!(matches!(
            &shell.file_preview.as_ref().unwrap().body,
            Body::Text(reader) if reader.popup == Popup::Find
        ));
        let _ = shell
            .file_preview
            .as_mut()
            .unwrap()
            .key(&TerminalKey::new(KeyCode::Esc, KeyModifiers::NONE));
        reader_menu_open(&mut shell, &mut outcome);
        let close = reader_menu_index(&shell, Action::EditorClose);
        shell
            .open_document(
                "second".into(),
                b"replacement".to_vec(),
                "second-source".into(),
                "v2".into(),
                1,
                1,
            )
            .unwrap();
        shell.activate_context_menu_item(close, &mut outcome);
        assert_eq!(
            shell.file_preview.as_ref().unwrap().file_text(),
            Some("replacement")
        );
        reader_menu_choose(&mut shell, Action::ReaderSplit, &mut outcome);
        assert!(shell.file_preview.is_none());
        assert!(shell.editor_active());
        assert!(outcome.resize);
        assert!(outcome.requests.is_empty());
    }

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
