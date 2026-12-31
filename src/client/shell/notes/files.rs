//! Panel-owned files. Each endpoint keeps its own tabs and native editors, so
//! switching endpoints never exposes another endpoint's path or draft.
use super::view::Slot;
use crate::app::state::Palette;
use crate::client::endpoint::ClientEndpointId;
use crate::client::shell::file_preview::{FilePreview, Intent};
use crate::client::shell::{ClientShellInput, ClientShellState};
use crate::kitty_graphics::HostCellSize;
use crate::protocol::files::notes::Scope;
use crate::protocol::FrameData;
use crate::raw_input::RawInputEvent;
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::layout::Rect;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Files {
    endpoints: HashMap<ClientEndpointId, EndpointFiles>,
    pending_open: Option<ClientEndpointId>,
}

#[derive(Default)]
struct EndpointFiles {
    tabs: Vec<OpenFile>,
    next_id: u64,
    active: usize,
    area: Option<Rect>,
    release: Option<MouseButton>,
}

struct OpenFile {
    id: u64,
    title: String,
    preview: FilePreview,
    link: Option<crate::client::shell::terminal_link::edit::State>,
}

enum Outcome {
    Ignored,
    Handled,
    Intent(Intent),
}

fn contains(area: Rect, x: u16, y: u16) -> bool {
    x >= area.x
        && x < area.x.saturating_add(area.width)
        && y >= area.y
        && y < area.y.saturating_add(area.height)
}

impl Files {
    pub(crate) fn expect_open(&mut self, endpoint: &ClientEndpointId) {
        self.pending_open = Some(endpoint.clone());
    }

    pub(crate) fn pending_open(&self, endpoint: &ClientEndpointId) -> bool {
        self.pending_open.as_ref() == Some(endpoint)
    }

    pub(crate) fn take_pending_open(&mut self, endpoint: &ClientEndpointId) -> bool {
        if self.pending_open.as_ref() == Some(endpoint) {
            self.pending_open = None;
            true
        } else {
            false
        }
    }

    pub(crate) fn clear_pending_open(&mut self, endpoint: &ClientEndpointId) {
        if self.pending_open.as_ref() == Some(endpoint) {
            self.pending_open = None;
        }
    }

    pub(crate) fn titles(&self, endpoint: &ClientEndpointId) -> Vec<String> {
        self.endpoints
            .get(endpoint)
            .map(|state| state.tabs.iter().map(|tab| tab.title.clone()).collect())
            .unwrap_or_default()
    }

    pub(crate) fn insert_document(
        &mut self,
        endpoint: &ClientEndpointId,
        title: String,
        preview: FilePreview,
        dedupe: bool,
    ) -> usize {
        let state = self.endpoints.entry(endpoint.clone()).or_default();
        if dedupe {
            if let Some(index) = state.tabs.iter().position(|tab| tab.title == title) {
                state.active = index;
                return index;
            }
        }
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1);
        state.tabs.push(OpenFile {
            id,
            title,
            preview,
            link: None,
        });
        let index = state.tabs.len() - 1;
        state.active = index;
        state.area = None;
        state.release = None;
        index
    }

    pub(crate) fn set_active(&mut self, endpoint: &ClientEndpointId, index: usize) {
        if let Some(state) = self.endpoints.get_mut(endpoint) {
            if index < state.tabs.len() {
                if state.active != index {
                    state.release = None;
                }
                state.active = index;
            }
        }
    }

    pub(crate) fn preview(
        &self,
        endpoint: &ClientEndpointId,
        index: usize,
    ) -> Option<&FilePreview> {
        self.endpoints
            .get(endpoint)?
            .tabs
            .get(index)
            .map(|tab| &tab.preview)
    }

    pub(crate) fn preview_mut(
        &mut self,
        endpoint: &ClientEndpointId,
        index: usize,
    ) -> Option<&mut FilePreview> {
        self.endpoints
            .get_mut(endpoint)?
            .tabs
            .get_mut(index)
            .map(|tab| &mut tab.preview)
    }

    pub(crate) fn index_of(&self, endpoint: &ClientEndpointId, id: u64) -> Option<usize> {
        self.endpoints
            .get(endpoint)?
            .tabs
            .iter()
            .position(|tab| tab.id == id)
    }

    pub(crate) fn set_editor_area(&mut self, endpoint: &ClientEndpointId, area: Rect) {
        if let Some(state) = self.endpoints.get_mut(endpoint) {
            state.area = Some(area)
        }
    }

    pub(crate) fn id_at(&self, endpoint: &ClientEndpointId, index: usize) -> Option<u64> {
        self.endpoints
            .get(endpoint)?
            .tabs
            .get(index)
            .map(|tab| tab.id)
    }

    pub(crate) fn has_id(&self, endpoint: &ClientEndpointId, id: u64) -> bool {
        self.endpoints
            .get(endpoint)
            .is_some_and(|state| state.tabs.iter().any(|tab| tab.id == id))
    }

    pub(crate) fn preview_by_id(
        &self,
        endpoint: &ClientEndpointId,
        id: u64,
    ) -> Option<&FilePreview> {
        self.endpoints
            .get(endpoint)?
            .tabs
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| &tab.preview)
    }

    pub(crate) fn preview_by_id_mut(
        &mut self,
        endpoint: &ClientEndpointId,
        id: u64,
    ) -> Option<&mut FilePreview> {
        self.endpoints
            .get_mut(endpoint)?
            .tabs
            .iter_mut()
            .find(|tab| tab.id == id)
            .map(|tab| &mut tab.preview)
    }

    pub(in crate::client::shell) fn set_link_origin(
        &mut self,
        endpoint: &ClientEndpointId,
        id: u64,
        link: crate::client::shell::terminal_link::edit::State,
    ) {
        if let Some(tab) = self
            .endpoints
            .get_mut(endpoint)
            .and_then(|s| s.tabs.iter_mut().find(|t| t.id == id))
        {
            tab.link = Some(link);
        }
    }

    pub(in crate::client::shell) fn take_link(
        &mut self,
        endpoint: &ClientEndpointId,
        index: usize,
    ) -> Option<(
        u64,
        FilePreview,
        crate::client::shell::terminal_link::edit::State,
    )> {
        let state = self.endpoints.get_mut(endpoint)?;
        let tab = state.tabs.get_mut(index)?;
        if tab.preview.dirty() {
            return None;
        }
        let link = tab.link.take()?;
        let tab = state.tabs.remove(index);
        state.release = None;
        state.area = None;
        state.active = state.active.min(state.tabs.len().saturating_sub(1));
        Some((tab.id, tab.preview, link))
    }

    pub(crate) fn close_index(&mut self, endpoint: &ClientEndpointId, index: usize) -> bool {
        let Some(state) = self.endpoints.get_mut(endpoint) else {
            return false;
        };
        if index >= state.tabs.len() {
            return false;
        }
        state.tabs.remove(index);
        state.release = None;
        state.area = None;
        state.active = state.active.min(state.tabs.len().saturating_sub(1));
        true
    }

    pub(crate) fn close_by_id(&mut self, endpoint: &ClientEndpointId, id: u64) -> Option<usize> {
        let state = self.endpoints.get_mut(endpoint)?;
        let index = state.tabs.iter().position(|tab| tab.id == id)?;
        state.tabs.remove(index);
        state.release = None;
        state.area = None;
        state.active = state.active.min(state.tabs.len().saturating_sub(1));
        Some(index)
    }

    pub(crate) fn has_dirty(&self) -> bool {
        self.endpoints
            .values()
            .any(|state| state.tabs.iter().any(|tab| tab.preview.dirty()))
    }

    pub(crate) fn preserve_dirty_files(
        &self,
        root: &std::path::Path,
        drafts: &mut Vec<std::io::Result<std::path::PathBuf>>,
    ) {
        for state in self.endpoints.values() {
            for tab in &state.tabs {
                if let Some(result) = tab.preview.preserve_file_draft(root) {
                    drafts.push(result);
                }
            }
        }
    }

    fn draw(
        &mut self,
        endpoint: &ClientEndpointId,
        index: usize,
        frame: &mut FrameData,
        area: Rect,
        palette: &Palette,
        graphics: Result<(), HostCellSize>,
    ) {
        let Some(state) = self.endpoints.get_mut(endpoint) else {
            return;
        };
        if index >= state.tabs.len() {
            return;
        }
        state.active = index;
        state.area = Some(area);
        let tab = &mut state.tabs[index];
        tab.preview.compose(frame, area, palette, graphics);
    }

    fn input(
        &mut self,
        endpoint: &ClientEndpointId,
        index: usize,
        event: &RawInputEvent,
        scroll: usize,
    ) -> Outcome {
        let Some(state) = self.endpoints.get_mut(endpoint) else {
            return Outcome::Ignored;
        };
        if index >= state.tabs.len() {
            return Outcome::Ignored;
        }
        match event {
            RawInputEvent::Key(key) => {
                state.active = index;
                let intent = state.tabs[index].preview.key(key);
                match intent {
                    Intent::Handled => Outcome::Handled,
                    other => Outcome::Intent(other),
                }
            }
            RawInputEvent::Text(text) => {
                state.active = index;
                state.tabs[index].preview.paste(text.as_str());
                Outcome::Handled
            }
            RawInputEvent::Paste(text) => {
                state.active = index;
                state.tabs[index].preview.paste(text);
                Outcome::Handled
            }
            RawInputEvent::Mouse(mouse) => {
                let Some(area) = state.area else {
                    return Outcome::Ignored;
                };
                let inside = contains(area, mouse.column, mouse.row);
                if let Some(button) = state.release {
                    match mouse.kind {
                        MouseEventKind::Up(b) | MouseEventKind::Drag(b) if b == button => {
                            if matches!(mouse.kind, MouseEventKind::Up(_)) {
                                state.release = None;
                            }
                            state.active = index;
                            let intent = state.tabs[index].preview.mouse(area, *mouse, scroll);
                            if matches!(mouse.kind, MouseEventKind::Up(_)) {
                                state.release = None;
                            }
                            return match intent {
                                Intent::Handled => Outcome::Handled,
                                other => Outcome::Intent(other),
                            };
                        }
                        MouseEventKind::Down(_) | MouseEventKind::Moved => {
                            state.tabs[index].preview.cancel_capture();
                            state.release = None;
                            if !inside {
                                return Outcome::Ignored;
                            }
                        }
                        _ => {}
                    }
                }
                if !inside {
                    return Outcome::Ignored;
                }
                if let MouseEventKind::Down(button) = mouse.kind {
                    state.release = Some(button);
                }
                state.active = index;
                let intent = state.tabs[index].preview.mouse(area, *mouse, scroll);
                match intent {
                    Intent::Handled => Outcome::Handled,
                    other => Outcome::Intent(other),
                }
            }
            _ => Outcome::Ignored,
        }
    }
}

fn panel_files_mut(shell: &mut ClientShellState) -> &mut Files {
    &mut shell.notes.files
}

impl ClientShellState {
    pub(in crate::client::shell) fn panel_files_pending(
        &self,
        endpoint: &ClientEndpointId,
    ) -> bool {
        self.notes.files.pending_open(endpoint)
    }

    pub(in crate::client::shell) fn panel_files_take_pending(
        &mut self,
        endpoint: &ClientEndpointId,
    ) -> bool {
        self.notes.files.take_pending_open(endpoint)
    }

    pub(in crate::client::shell) fn panel_files_clear_pending(
        &mut self,
        endpoint: &ClientEndpointId,
    ) {
        self.notes.files.clear_pending_open(endpoint);
    }

    pub(in crate::client::shell) fn panel_files_expect_open(
        &mut self,
        endpoint: &ClientEndpointId,
    ) {
        self.notes.files.expect_open(endpoint);
    }

    pub(in crate::client::shell) fn panel_files_insert(
        &mut self,
        endpoint: &ClientEndpointId,
        title: String,
        preview: FilePreview,
        dedupe: bool,
    ) -> usize {
        self.notes
            .files
            .insert_document(endpoint, title, preview, dedupe)
    }

    pub(in crate::client::shell) fn panel_files_set_active(
        &mut self,
        endpoint: &ClientEndpointId,
        index: usize,
    ) {
        self.notes.files.set_active(endpoint, index);
    }

    pub(in crate::client::shell) fn panel_files_id_at(
        &self,
        endpoint: &ClientEndpointId,
        index: usize,
    ) -> Option<u64> {
        self.notes.files.id_at(endpoint, index)
    }

    pub(in crate::client::shell) fn panel_files_preview_by_id(
        &self,
        endpoint: &ClientEndpointId,
        id: u64,
    ) -> Option<&FilePreview> {
        if self.notes.files.has_id(endpoint, id) {
            return self.notes.files.preview_by_id(endpoint, id);
        }
        self.notes
            .endpoints
            .values()
            .find_map(|stored| stored.files.preview_by_id(endpoint, id))
    }

    pub(in crate::client::shell) fn panel_files_preview_by_id_mut(
        &mut self,
        endpoint: &ClientEndpointId,
        id: u64,
    ) -> Option<&mut FilePreview> {
        if self.notes.files.has_id(endpoint, id) {
            return self.notes.files.preview_by_id_mut(endpoint, id);
        }
        for stored in self.notes.endpoints.values_mut() {
            if stored.files.has_id(endpoint, id) {
                return stored.files.preview_by_id_mut(endpoint, id);
            }
        }
        None
    }

    pub(in crate::client::shell) fn panel_files_close_by_id(
        &mut self,
        endpoint: &ClientEndpointId,
        id: u64,
    ) -> bool {
        self.forget_editor(endpoint, id);
        if let Some(index) = self.notes.files.close_by_id(endpoint, id) {
            let remaining = self.notes.files.titles(endpoint).len();
            let remaining_ids = (0..remaining)
                .map(|index| self.notes.files.id_at(endpoint, index))
                .collect::<Vec<_>>();
            self.notes
                .ui
                .file_tab_closed(index, Some(id), &remaining_ids);
            return true;
        }
        for stored in self.notes.endpoints.values_mut() {
            if let Some(index) = stored.files.close_by_id(endpoint, id) {
                let remaining = stored.files.titles(endpoint).len();
                let remaining_ids = (0..remaining)
                    .map(|index| stored.files.id_at(endpoint, index))
                    .collect::<Vec<_>>();
                stored.ui.file_tab_closed(index, Some(id), &remaining_ids);
                return true;
            }
        }
        false
    }

    pub(crate) fn panel_files_dirty(&self) -> bool {
        self.notes.files.has_dirty()
            || self
                .notes
                .endpoints
                .values()
                .any(|stored| stored.files.has_dirty())
    }

    pub(crate) fn preserve_panel_files(&self) -> Vec<std::io::Result<std::path::PathBuf>> {
        self.preserve_panel_files_from(&crate::client::draft::root())
    }

    fn preserve_panel_files_from(
        &self,
        root: &std::path::Path,
    ) -> Vec<std::io::Result<std::path::PathBuf>> {
        let mut drafts = Vec::new();
        self.notes.files.preserve_dirty_files(root, &mut drafts);
        for stored in self.notes.endpoints.values() {
            stored.files.preserve_dirty_files(root, &mut drafts);
        }
        drafts
    }

    pub(crate) fn note_file_titles(&self) -> Vec<String> {
        if self.editors_have_files() {
            return Vec::new();
        }
        self.notes.files.titles(&self.active_endpoint_id)
    }

    pub(crate) fn note_file_draw(&mut self, index: usize, frame: &mut FrameData, area: Rect) {
        let endpoint = self.active_endpoint_id.clone();
        let palette = self.config.palette.clone();
        let graphics = self.preview_graphics();
        panel_files_mut(self).draw(&endpoint, index, frame, area, &palette, graphics);
    }

    pub(crate) fn note_file_input(
        &mut self,
        index: usize,
        event: &RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let endpoint = self.active_endpoint_id.clone();
        let scroll = self.config.mouse_scroll_lines;
        let result = panel_files_mut(self).input(&endpoint, index, event, scroll);
        match result {
            Outcome::Ignored => false,
            Outcome::Handled => {
                outcome.repaint = true;
                true
            }
            Outcome::Intent(intent) => {
                self.apply_panel_file_intent(index, intent, outcome);
                true
            }
        }
    }

    pub(crate) fn note_file_close(&mut self, index: usize) -> bool {
        let endpoint = self.active_endpoint_id.clone();
        let intent = self
            .notes
            .files
            .preview_mut(&endpoint, index)
            .map(FilePreview::request_panel_file_tab_close);
        match intent {
            Some(Intent::Close) => self.notes.files.close_index(&endpoint, index),
            _ => false,
        }
    }

    fn note_io_error(&mut self, message: &str) {
        self.notes.status = message.to_owned();
    }

    pub(crate) fn note_import(&mut self, index: usize, scope: Scope) {
        let endpoint = self.active_endpoint_id.clone();
        let text = match self.notes.files.preview(&endpoint, index) {
            None => Err("Import failed: File is no longer open"),
            Some(preview) if preview.file_title().starts_with("[truncated] ") => {
                Err("Import failed: Truncated preview cannot be imported")
            }
            Some(preview) => match preview.file_text() {
                None => Err("Import failed: Not a text file"),
                Some("") => Err("Import failed: File is empty"),
                Some(text) => Ok(text.to_owned()),
            },
        };
        let text = match text {
            Ok(text) => text,
            Err(message) => {
                self.note_io_error(message);
                return;
            }
        };
        self.notes.append(scope, text);
    }

    pub(crate) fn note_export(&mut self, index: usize, scope: Scope) {
        let text = self
            .notes
            .editor(&scope)
            .and_then(|editor| editor.file_text().map(str::to_owned));
        let Some(text) = text else {
            self.note_io_error("Export failed: Target note unavailable");
            return;
        };
        if text.is_empty() {
            self.note_io_error("Export failed: Note is empty");
            return;
        }
        let endpoint = self.active_endpoint_id.clone();
        let result = match self.notes.files.preview_mut(&endpoint, index) {
            None => Err("File is no longer open".to_owned()),
            Some(preview) => preview.file_append(&text),
        };
        match result {
            Ok(()) => {
                self.notes.status = "Exported to file; save explicitly".to_owned();
            }
            Err(error) => {
                let message = format!("Export failed: {error}");
                self.note_io_error(&message);
            }
        }
    }

    fn apply_panel_file_intent(
        &mut self,
        index: usize,
        intent: Intent,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        let endpoint = self.active_endpoint_id.clone();
        match intent {
            Intent::Handled => {}
            Intent::Close => {
                let closed_id = self.notes.files.id_at(&endpoint, index);
                if let Some(id) = closed_id.filter(|id| self.is_editor_file(*id)) {
                    // Embedded split close used to hide a note slot. A real
                    // editor close must obtain a decision before losing a draft.
                    if self
                        .panel_files_preview_by_id_mut(&endpoint, id)
                        .is_some_and(|p| {
                            p.dirty() && !matches!(p.request_panel_file_tab_close(), Intent::Close)
                        })
                    {
                        return;
                    }
                    self.panel_files_close_by_id(&endpoint, id);
                    return;
                }
                let close_tab = self
                    .notes
                    .files
                    .preview_mut(&endpoint, index)
                    .is_some_and(FilePreview::take_panel_file_tab_close);
                if close_tab {
                    if self.notes.files.close_index(&endpoint, index) {
                        let remaining = self.note_file_titles().len();
                        let remaining_ids = self.note_file_ids(remaining);
                        self.notes
                            .ui
                            .file_tab_closed(index, closed_id, &remaining_ids);
                    }
                } else {
                    self.note_close_slot_view(Slot::File(index), outcome);
                }
            }
            Intent::Save(request) => {
                self.begin_panel_save(index, request);
            }
            Intent::Copy { text, cut } => {
                #[cfg(not(test))]
                let ok = crate::selection::write_osc52_bytes(text.as_bytes());
                #[cfg(test)]
                let ok = {
                    self.reader_route.clipboard = Some(text.clone());
                    true
                };
                if let Some(preview) = self.notes.files.preview_mut(&endpoint, index) {
                    preview.copied(&text, cut, ok);
                }
            }
            Intent::Paste => {
                #[cfg(not(test))]
                let clipboard = crate::platform::read_clipboard_text();
                #[cfg(test)]
                let clipboard = self.reader_route.clipboard.clone();
                if let Some(text) = clipboard {
                    if let Some(preview) = self.notes.files.preview_mut(&endpoint, index) {
                        preview.paste(&text);
                    }
                } else {
                    self.set_panel_file_message(index, "Clipboard unavailable");
                }
            }
            Intent::Panel => {
                // The file is already shown in the Panel.
            }
            Intent::EditSource => {
                self.edit_link_from_editor(index, outcome);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::endpoint::ProfileId;
    use crate::client::shell::ClientShellConfig;
    use crate::config::Config;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    #[test]
    fn panel_files_preserve_all_dirty_endpoint_drafts_without_overwriting() {
        let root = std::env::temp_dir().join(format!(
            "herdr-panel-files-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let local = ClientEndpointId::Local;
        let remote = ClientEndpointId::Ssh(ProfileId::generate());
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        shell.active_endpoint_id = local.clone();
        shell.notes.bind(&local);
        for (title, draft) in [("a", "local-a"), ("b", "local-b")] {
            shell
                .open_document(
                    title.into(),
                    b"base".to_vec(),
                    format!("src-{title}"),
                    "v1".into(),
                    1,
                    1,
                )
                .unwrap();
            assert!(shell.move_preview_to_panel(&mut ClientShellInput::default()));
            let index = shell
                .note_file_titles()
                .iter()
                .position(|name| name == title)
                .unwrap();
            shell
                .notes
                .files
                .preview_mut(&local, index)
                .unwrap()
                .file_append(draft)
                .unwrap();
        }
        shell.active_endpoint_id = remote.clone();
        shell.notes.bind(&remote);
        shell
            .open_document(
                "c".into(),
                b"remote".to_vec(),
                "src-c".into(),
                "v1".into(),
                1,
                1,
            )
            .unwrap();
        assert!(shell.move_preview_to_panel(&mut ClientShellInput::default()));
        let index = shell
            .note_file_titles()
            .iter()
            .position(|name| name == "c")
            .unwrap();
        shell
            .notes
            .files
            .preview_mut(&remote, index)
            .unwrap()
            .file_append("remote-draft")
            .unwrap();
        shell.active_endpoint_id = local.clone();
        shell.notes.bind(&local);
        // A dirty full-screen file must never enter the panel draft set.
        shell
            .open_document(
                "full".into(),
                b"full".to_vec(),
                "src-full".into(),
                "v1".into(),
                1,
                1,
            )
            .unwrap();
        shell
            .file_preview
            .as_mut()
            .unwrap()
            .file_append("full-draft")
            .unwrap();
        assert!(shell.panel_files_dirty());
        let expected = vec![
            "base\nlocal-a".to_owned(),
            "base\nlocal-b".to_owned(),
            "remote\nremote-draft".to_owned(),
        ];
        let first = shell.preserve_panel_files_from(&root);
        assert_eq!(first.len(), 3);
        let mut first_paths = Vec::new();
        let mut first_contents = Vec::new();
        for result in first {
            let path = result.unwrap();
            first_contents.push(std::fs::read_to_string(&path).unwrap());
            first_paths.push(path);
        }
        first_contents.sort();
        assert_eq!(first_contents, expected);
        first_paths.sort();
        first_paths.dedup();
        assert_eq!(first_paths.len(), 3);
        // Disconnect keeps every panel draft and a second preserve writes new
        // private drafts without touching the previous receipts.
        shell.document_connection_lost(&local);
        assert!(shell.panel_files_dirty());
        let second = shell.preserve_panel_files_from(&root);
        assert_eq!(second.len(), 3);
        let mut second_paths = Vec::new();
        let mut second_contents = Vec::new();
        for result in second {
            let path = result.unwrap();
            second_contents.push(std::fs::read_to_string(&path).unwrap());
            second_paths.push(path);
        }
        second_contents.sort();
        assert_eq!(second_contents, expected);
        second_paths.sort();
        second_paths.dedup();
        assert_eq!(second_paths.len(), 3);
        assert_ne!(second_paths, first_paths);
        let mut old_contents = Vec::new();
        for path in &first_paths {
            old_contents.push(std::fs::read_to_string(path).unwrap());
        }
        old_contents.sort();
        assert_eq!(old_contents, expected);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn panel_files_keep_endpoint_tabs_separate_and_close_by_index() {
        let local = ClientEndpointId::Local;
        let remote = ClientEndpointId::Ssh(ProfileId::generate());
        let mut files = Files::default();
        let a = files.insert_document(
            &local,
            "a.md".into(),
            FilePreview::note("a.md".into(), "a".into()),
            true,
        );
        let b = files.insert_document(
            &local,
            "b.md".into(),
            FilePreview::note("b.md".into(), "b".into()),
            true,
        );
        let c = files.insert_document(
            &remote,
            "c.md".into(),
            FilePreview::note("c.md".into(), "c".into()),
            true,
        );
        assert_eq!(a, 0);
        assert_eq!(b, 1);
        assert_eq!(files.titles(&local), vec!["a.md", "b.md"]);
        assert_eq!(files.titles(&remote), vec!["c.md"]);
        let b_id = files.id_at(&local, b).unwrap();
        // Reopening a title focuses its existing tab without dropping the draft.
        let duplicate = files.insert_document(
            &local,
            "a.md".into(),
            FilePreview::note("a.md".into(), "different".into()),
            true,
        );
        assert_eq!(duplicate, a);
        assert_eq!(files.titles(&local).len(), 2);
        assert!(files.close_index(&local, a));
        assert_eq!(files.titles(&local), vec!["b.md"]);
        // Closing an earlier tab shifts indices but never changes a save's id.
        assert!(files.has_id(&local, b_id));
        assert_eq!(files.id_at(&local, 0), Some(b_id));
        assert!(files.close_index(&remote, c));
        assert!(files.titles(&remote).is_empty());
    }

    #[test]
    fn close_by_id_remaps_both_visible_file_views() {
        let endpoint = ClientEndpointId::Local;
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        shell.active_endpoint_id = endpoint.clone();
        shell.notes.bind(&endpoint);
        for index in 0..4 {
            let title = format!("file-{index}.md");
            shell.panel_files_insert(
                &endpoint,
                title.clone(),
                FilePreview::note(title, format!("body-{index}")),
                false,
            );
        }
        let closed_id = shell
            .panel_files_id_at(&endpoint, 0)
            .expect("first file identity");
        shell.note_select_file(1);
        shell.notes.visible = true;
        shell.notes.focused = true;
        assert!(shell.notes.visible);
        assert!(shell.panel_files_id_at(&endpoint, 3).is_some());

        let area = Rect::new(0, 0, 100, 30);
        assert!(area.width >= 21);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        let mut outcome = ClientShellInput::default();
        shell.note_draw(&mut frame, area);
        shell.note_split_to(
            crate::client::shell::notes::SplitAxis::Columns,
            Slot::File(3),
            &mut outcome,
        );
        shell.note_draw(&mut frame, area);
        assert_eq!(
            shell.note_visible_slots(),
            vec![Slot::File(1), Slot::File(3)]
        );

        assert!(shell.panel_files_close_by_id(&endpoint, closed_id));

        assert_eq!(
            shell.note_file_titles(),
            vec!["file-1.md", "file-2.md", "file-3.md"]
        );
        assert_eq!(
            shell.note_visible_slots(),
            vec![Slot::File(0), Slot::File(2)]
        );
        assert_eq!(
            shell
                .notes
                .files
                .preview(&endpoint, 0)
                .map(FilePreview::note_text),
            Some("body-1")
        );
        assert_eq!(
            shell
                .notes
                .files
                .preview(&endpoint, 2)
                .map(FilePreview::note_text),
            Some("body-3")
        );
    }
}
