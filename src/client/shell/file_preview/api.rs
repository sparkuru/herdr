//! Integration boundary for the owning shell. Only route input here while
//! focused (or captured), consuming press, repeat and release as a unit.
use super::*;

/// The adapter owns all side effects. Close is the only permission to drop
/// the view, including when replacing it on navigation or context changes.
#[must_use]
pub(crate) enum Intent {
    Handled,
    Close,
    Copy {
        text: String,
        cut: bool,
    },
    Paste,
    Save(SaveRequest),
    Panel,
    /// Request a fresh authorized original; the preview is never a baseline.
    EditSource,
}

impl FilePreview {
    /// Update client-local presentation state when this reader is hosted by
    /// the Panel. Call after changing the focused split and before composing.
    pub(crate) fn set_panel_view(&mut self, focused: bool, split: bool) {
        let changed = if let Body::Text(reader) = &mut self.body {
            let changed = !reader.embedded
                || reader.panel_split != split
                || (split && reader.panel_focused != focused);
            reader.embedded = true;
            reader.panel_focused = focused;
            reader.panel_split = split;
            changed
        } else {
            false
        };
        if changed {
            self.cached = None;
        }
    }

    pub(crate) fn note(title: String, text: String) -> Self {
        let mut reader = Reader::new(&title, Document::note(text));
        reader.note_title_width = title.width();
        reader.embedded = true;
        Self {
            standalone: false,
            title,
            origin: None,
            body: Body::Text(Box::new(reader)),
            cached: None,
        }
    }

    pub(crate) fn set_note_toolbar(&mut self, label: Option<&'static str>) {
        if let Body::Text(reader) = &mut self.body {
            if reader.note_toolbar != label {
                reader.note_toolbar = label;
                self.cached = None;
            }
        }
    }

    pub(crate) fn note_tabs_width(width: u16) -> u16 {
        // Keep the controls stable as Save changes to Saving… and Saved.
        width.saturating_sub(match width {
            0..=6 => 6,
            7..=24 => 7,
            25..=28 => 20,
            29..=44 => 24,
            _ => 25,
        })
    }

    pub(crate) fn note_text(&self) -> &str {
        match &self.body {
            Body::Text(reader) => &reader.doc.current.text,
            _ => "",
        }
    }

    pub(crate) fn note_selection(&self) -> std::ops::Range<usize> {
        match &self.body {
            Body::Text(reader) => reader.doc.current.selection(),
            _ => 0..0,
        }
    }

    /// Context-menu text actions operate on the document, never a popup field.
    pub(in crate::client::shell) fn document_text_actions_available(&self) -> bool {
        matches!(&self.body, Body::Text(reader) if reader.popup == Popup::None)
    }

    /// Mutations also require a writable document in its active edit mode.
    pub(in crate::client::shell) fn document_text_mutations_available(&self) -> bool {
        matches!(&self.body, Body::Text(reader) if reader.popup == Popup::None && reader.doc.editable())
    }

    /// Map absolute terminal coordinates through the last composed reader
    /// geometry. `area` is the same rectangle supplied to `compose` or `mouse`.
    pub(crate) fn path_drop_offset(&self, area: Rect, point: (u16, u16)) -> Option<usize> {
        let Body::Text(reader) = &self.body else {
            return None;
        };
        if reader.popup != Popup::None || !reader.doc.editable() || !contains(area, point) {
            return None;
        }
        let bounds = Rect::new(0, 0, area.width, area.height);
        let body = reader.layout(bounds).body;
        let local = (point.0 - area.x, point.1 - area.y);
        // A resize must be composed before using its new wrapping for a drop.
        if !contains(body, local)
            || body.is_empty()
            || reader.width != body.width
            || reader.height != usize::from(body.height)
            || reader.top >= reader.starts.len()
        {
            return None;
        }
        let row = reader.top + usize::from(local.1 - body.y);
        if row >= reader.starts.len() {
            return Some(reader.doc.current.text.len());
        }
        let start = reader.starts[row];
        // Live Markdown can hide or replace source characters. The reader's
        // cell mapper is valid only when the painted text is the source text.
        if let Some(display) = reader.preview_line(start) {
            let end = reader.doc.end(reader.doc.line(start));
            if display.text.as_str() != &reader.doc.current.text[start..end] {
                return None;
            }
        }
        Some(reader.at_cell(row, usize::from(local.0 - body.x)))
    }

    /// Insert at the drop point as one undoable edit, leaving any existing
    /// selection's text intact. The caller must revalidate the target identity.
    pub(crate) fn insert_paths_at(&mut self, offset: usize, text: &str) -> bool {
        let Some(reader) = self.reader_mut() else {
            return false;
        };
        if reader.popup != Popup::None || !reader.doc.editable() || text.is_empty() {
            return false;
        }
        let source = &reader.doc.current.text;
        if offset > source.len()
            || !source.is_char_boundary(offset)
            || (offset != source.len() && !source.grapheme_indices(true).any(|(i, _)| i == offset))
        {
            return false;
        }
        let anchor = reader.starts.get(reader.top).copied().unwrap_or(0);
        if !reader.doc.replace(offset..offset, text, false) {
            return false;
        }
        reader.changed_at(anchor);
        true
    }

    /// The note paints its own caret; park the host cursor there for IME.
    pub(crate) fn note_ime_cursor(&self, area: Rect) -> Option<crate::protocol::CursorState> {
        let Body::Text(reader) = &self.body else {
            return None;
        };
        if !reader.doc.note || !reader.doc.editing || reader.popup != Popup::None {
            return None;
        }
        let body = reader.layout(area).body;
        if body.is_empty() || reader.width == 0 || reader.starts.is_empty() {
            return None;
        }
        let cursor = reader.doc.current.cursor;
        let row = reader.row(cursor);
        let mut column = 0;
        reader.visit_row(reader.starts[row], |pos, col, grapheme| {
            if pos < cursor {
                column = col + grapheme.width().max(1);
            }
        });
        let visible_row = row
            .saturating_sub(reader.top)
            .min(usize::from(body.height - 1));
        Some(crate::protocol::CursorState {
            x: body.x + column.min(usize::from(body.width - 1)) as u16,
            y: body.y + visible_row as u16,
            visible: false,
            shape: 0,
        })
    }

    pub(crate) fn note_line_numbers(&self) -> bool {
        matches!(&self.body, Body::Text(reader) if reader.doc.note && reader.note_line_numbers)
    }

    pub(crate) fn toggle_note_line_numbers(&mut self) {
        if let Some(reader) = self.reader_mut() {
            if reader.doc.note {
                reader.note_line_numbers = !reader.note_line_numbers;
            }
        }
    }

    pub(crate) fn note_live_preview(&self) -> bool {
        matches!(&self.body, Body::Text(reader) if reader.doc.note && reader.live_preview)
    }

    pub(crate) fn set_note_title(&mut self, title: &str) {
        let Body::Text(reader) = &mut self.body else {
            return;
        };
        let same_note = self.title == title
            || self
                .title
                .strip_suffix(title)
                .is_some_and(|prefix| prefix.ends_with(" · "));
        if !reader.doc.note || same_note {
            return;
        }
        self.title = title.to_owned();
        reader.note_title_width = title.width();
        self.cached = None;
    }

    /// Set the scope-qualified Panel title without replacing the document.
    /// The prefix is absent for a single view and for already-qualified names.
    pub(crate) fn set_panel_note_title(
        &mut self,
        display_name: &str,
        prefix: Option<&str>,
        color: ratatui::style::Color,
    ) {
        let Self {
            body,
            title,
            cached,
            ..
        } = self;
        let Body::Text(reader) = body else {
            return;
        };
        if !reader.doc.note {
            return;
        }

        let title_matches = match prefix {
            Some(prefix) => {
                title
                    .as_str()
                    .strip_prefix(prefix)
                    .and_then(|rest| rest.strip_prefix(" · "))
                    == Some(display_name)
            }
            None => title.as_str() == display_name,
        };
        let mut changed = false;
        if !title_matches {
            *title = prefix.map_or_else(
                || display_name.to_owned(),
                |prefix| format!("{prefix} · {display_name}"),
            );
            reader.note_title_width = title.width();
            changed = true;
        }
        if reader.panel_title_color != Some(color) {
            reader.panel_title_color = Some(color);
            changed = true;
        }
        if changed {
            *cached = None;
        }
    }

    pub(crate) fn toggle_live_preview(&mut self) {
        if let Some(reader) = self.reader_mut() {
            if !reader.doc.writable() {
                reader.doc.message =
                    "Read-only preview. No editable source from this server".into();
                return;
            }
            reader.live_preview = !reader.live_preview;
            reader.popup = Popup::None;
        }
    }

    /// Replace note text in place while keeping cursor, selection and scroll valid.
    pub(crate) fn note_replace(&mut self, text: String) {
        if let Some(reader) = self.reader_mut() {
            reader.replace_note_text(text);
        }
    }

    /// Only for a complete byte response from a negotiated safe-save source.
    /// Selection identity and capability checks belong to the caller. Never
    /// promote text previews, historical content or diffs through this path.
    pub(crate) fn complete(
        title: String,
        bytes: Vec<u8>,
        baseline: Baseline,
        encoding: Option<Encoding>,
    ) -> Result<Self, &'static str> {
        if title.starts_with("[truncated] ") {
            return Err("Truncated preview cannot be edited");
        }
        let doc = Document::complete(bytes, baseline, encoding)?;
        Ok(Self {
            standalone: false,
            body: Body::Text(Box::new(Reader::new(&title, doc))),
            title,
            origin: None,
            cached: None,
        })
    }

    pub(crate) fn dirty(&self) -> bool {
        matches!(&self.body, Body::Text(r) if r.doc.dirty || r.doc.saving())
    }

    pub(crate) fn captured(&self) -> bool {
        matches!(&self.body, Body::Text(r) if r.drag.is_some())
    }

    pub(crate) fn is_text(&self) -> bool {
        matches!(self.body, Body::Text(_))
    }

    pub(super) fn reader_mut(&mut self) -> Option<&mut Reader> {
        self.cached = None;
        match &mut self.body {
            Body::Text(r) => Some(r),
            _ => None,
        }
    }

    pub(crate) fn cancel_capture(&mut self) {
        if let Some(r) = self.reader_mut() {
            r.drag = None;
            r.click = None;
            r.hover = None;
            r.doc.break_group();
        }
    }

    pub(crate) fn request_close(&mut self) -> Intent {
        self.reader_mut().map_or(Intent::Close, Reader::close)
    }

    pub(crate) fn request_panel_file_tab_close(&mut self) -> Intent {
        let Some(reader) = self.reader_mut() else {
            return Intent::Close;
        };
        let intent = reader.close();
        reader.panel_file_tab_close =
            matches!(&intent, Intent::Handled) && reader.popup == Popup::Confirm;
        intent
    }

    pub(crate) fn take_panel_file_tab_close(&mut self) -> bool {
        self.reader_mut()
            .is_some_and(|reader| std::mem::take(&mut reader.panel_file_tab_close))
    }

    /// One-based logical line and grapheme column, independent of wrapping.
    pub(crate) fn locate(&mut self, line: usize, column: usize) {
        if let Some(r) = self.reader_mut() {
            r.goto(line, column);
        }
    }

    pub(crate) fn key(&mut self, key: &crate::input::TerminalKey) -> Intent {
        let intent = self.reader_mut().map_or(Intent::Handled, |r| r.key(key));
        self.edit_source_or_explain(intent)
    }

    /// Pass absolute terminal coordinates and the actual pane_surface.
    pub(crate) fn mouse(&mut self, area: Rect, event: MouseEvent, speed: usize) -> Intent {
        let intent = self
            .reader_mut()
            .map_or(Intent::Handled, |r| r.mouse(area, event, speed));
        self.edit_source_or_explain(intent)
    }

    fn edit_source_or_explain(&mut self, intent: Intent) -> Intent {
        if !self.standalone && matches!(&intent, Intent::EditSource) {
            if let Some(reader) = self.reader_mut() {
                reader.explain_read_only();
            }
            Intent::Handled
        } else {
            intent
        }
    }

    /// Also accepts bracketed paste. Deliver to the originating focused view.
    pub(crate) fn paste(&mut self, value: &str) {
        if let Some(r) = self.reader_mut() {
            r.paste(value);
        }
    }

    /// Synchronous callback before routing the next input. Never delete a cut
    /// selection until the clipboard write succeeds.
    pub(crate) fn copied(&mut self, text: &str, cut: bool, ok: bool) {
        if let Some(r) = self.reader_mut() {
            let range = r.doc.current.selection();
            if !ok {
                r.doc.message = "Copy failed".into();
            } else if cut && r.doc.editable() && &r.doc.current.text[range] == text {
                r.insert("", false);
                r.doc.message = "Cut".into();
            } else {
                r.doc.message = "Copied".into();
            }
        }
    }

    /// Supply only a definitive failure or a freshly verified version.
    pub(crate) fn saved(
        &mut self,
        request: &SaveRequest,
        result: Result<Baseline, String>,
    ) -> Intent {
        if let Some(r) = self.reader_mut() {
            if r.doc.finish(request, result) && r.close_after_save {
                return Intent::Close;
            }
            if !r.doc.saving() {
                r.close_after_save = false;
                r.panel_file_tab_close = false;
            }
        }
        Intent::Handled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use ratatui::style::{Color, Modifier, Style};

    #[test]
    fn panel_note_title_preserves_document_state_and_uses_scope_color() {
        let mut preview = FilePreview::note("repo".into(), "alpha beta".into());
        let end = crate::input::TerminalKey::new(KeyCode::End, KeyModifiers::empty());
        let select = crate::input::TerminalKey::new(KeyCode::Left, KeyModifiers::SHIFT);
        let _ = preview.key(&end);
        let _ = preview.key(&select);
        let selection = preview.note_selection();
        let text = preview.note_text().to_owned();
        assert!(!selection.is_empty());

        preview.set_panel_note_title("repo", Some("Workspace"), Color::Cyan);
        assert_eq!(preview.title, "Workspace · repo");
        assert_eq!(preview.note_text(), text.as_str());
        assert_eq!(preview.note_selection(), selection);

        let palette = Palette::catppuccin();
        let Body::Text(reader) = &preview.body else {
            panic!("note preview must remain text");
        };
        let focused = reader.panel_title_style(Style::default(), &palette);
        assert_eq!(focused.fg, Some(Color::Cyan));
        assert!(focused.add_modifier.contains(Modifier::BOLD));

        preview.set_panel_view(false, true);
        let Body::Text(reader) = &preview.body else {
            panic!("note preview must remain text");
        };
        let unfocused = reader.panel_title_style(Style::default(), &palette);
        assert_eq!(unfocused.fg, Some(palette.overlay1));
        assert!(!unfocused.add_modifier.contains(Modifier::BOLD));

        // Per-frame scope refreshes must retain the qualified name.
        preview.set_note_title("repo");
        assert_eq!(preview.title, "Workspace · repo");
        preview.set_panel_note_title("repo", None, Color::Blue);
        assert_eq!(preview.title, "repo");
        assert_eq!(preview.note_text(), text.as_str());
        assert_eq!(preview.note_selection(), selection);
    }

    #[test]
    fn unfocused_panel_file_keeps_its_reader_title_style() {
        let mut reader = Reader::new("source.rs", Document::preview("code".into(), 0));
        reader.embedded = true;
        reader.panel_split = true;
        reader.panel_focused = false;
        let palette = Palette::catppuccin();
        let base = Style::default().fg(Color::Magenta);

        assert_eq!(reader.panel_title_style(base, &palette), base);
    }
}
