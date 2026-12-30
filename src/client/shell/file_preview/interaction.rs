use super::*;
use crate::input::TerminalKey;
use crossterm::event::{KeyEventKind, KeyModifiers, MouseButton};
use std::time::{Duration, Instant};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Popup {
    #[default]
    None,
    Find,
    Replace,
    Replacement,
    Goto,
    Language,
    Editing,
    Encoding,
    More,
    Confirm,
    Notice(u16),
}

impl Popup {
    pub fn search(self) -> bool {
        self == Self::Find || self.replace()
    }

    pub fn replace(self) -> bool {
        matches!(self, Self::Replace | Self::Replacement)
    }

    pub fn menu(self) -> bool {
        matches!(
            self,
            Self::Language | Self::Editing | Self::Encoding | Self::More
        )
    }
}

fn clamp_char(text: &str, mut position: usize) -> usize {
    position = position.min(text.len());
    while position > 0 && !text.is_char_boundary(position) {
        position -= 1;
    }
    position
}

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Text,
    Lines(usize),
    Map,
    Bar(usize),
}

impl Reader {
    pub(super) fn measure(&mut self) {
        let s = &self.doc.current;
        let start = self.doc.lines[self.doc.line(s.cursor)];
        self.column = s.text[start..s.cursor].graphemes(true).count();
        self.selected = s.text[s.selection()].graphemes(true).count();
    }

    fn reveal(&mut self) {
        self.measure();
        let cursor = self.doc.current.cursor;
        if self.width == 0 {
            self.anchor(cursor);
            return;
        }
        let row = self.row(cursor);
        if row < self.top || row >= self.top + self.height {
            self.top = row.saturating_sub(self.height / 3).min(self.max_top());
        }
    }

    fn move_to(&mut self, pos: usize, extend: bool) {
        self.doc.break_group();
        self.doc.current.position(pos, extend);
        self.target_column = None;
        self.target_line = None;
        self.goal = None;
        self.reveal();
    }

    pub(super) fn goto(&mut self, line: usize, column: usize) {
        let Some(&start) = self.doc.lines.get(line.wrapping_sub(1)) else {
            self.doc.message = "Line outside document".into();
            return;
        };
        let end = self.doc.end(line - 1);
        let pos = self.doc.current.text[start..end]
            .grapheme_indices(true)
            .nth(column.saturating_sub(1))
            .map_or(end, |(i, _)| start + i);
        self.move_to(pos, false);
        self.target_column = Some(pos);
        self.popup = Popup::None;
    }

    fn changed(&mut self) {
        let anchor = self.starts.get(self.top).copied().unwrap_or(0);
        self.changed_at(anchor);
    }

    pub(super) fn changed_at(&mut self, anchor: usize) {
        self.target_line = None;
        self.target_column = None;
        self.goal = None;
        self.digits = self.doc.lines.len().to_string().len();
        self.recolor();
        let anchor = clamp_char(&self.doc.current.text, anchor);
        let area = Rect::new(0, 0, self.width, self.height as u16);
        self.width = 0;
        self.starts.clear();
        self.starts.push(anchor);
        self.top = 0;
        self.scroll(area, 0);
        self.reveal();
        if self.popup.search() {
            self.scan(false);
        } else {
            self.find.hits.clear();
        }
    }

    pub(super) fn replace_note_text(&mut self, text: String) {
        if !self.doc.note {
            return;
        }
        let anchor = self.starts.get(self.top).copied().unwrap_or(0);
        let cursor = self.doc.current.cursor;
        let selection_anchor = self.doc.current.anchor;
        if !self.doc.set_note_text(text) {
            self.doc.message = "Note text rejected".into();
            return;
        }
        self.doc.current.cursor = clamp_char(&self.doc.current.text, cursor);
        self.doc.current.anchor = clamp_char(&self.doc.current.text, selection_anchor);
        self.doc.editing = true;
        self.changed_at(anchor);
    }

    fn insert_newline(&mut self) {
        let selection = self.doc.current.selection();
        if selection.is_empty() {
            if let Some((line, range, cursor)) = self.current_markdown_line() {
                let raw = &self.doc.current.text[range.clone()];
                if markdown::list_candidate(raw, cursor)
                    && !markdown::in_code_fence(&self.doc.current.text, &self.doc.lines, line)
                {
                    if let Some(action) = markdown::list_edit(raw, cursor, self.doc.newline) {
                        match action {
                            markdown::ListEdit::PreserveAbove => {
                                let newline = self.doc.newline;
                                self.edit(range.start..range.start, newline, false);
                            }
                            markdown::ListEdit::Continue(next) => {
                                self.edit(selection, &next, false)
                            }
                            markdown::ListEdit::Outdent(line) => self.edit(range, &line, false),
                            markdown::ListEdit::Exit => self.edit(range, "", false),
                        }
                        return;
                    }
                }
            }
        }
        self.insert(self.doc.newline, false);
    }

    fn current_markdown_line(&self) -> Option<(usize, Range<usize>, usize)> {
        if !(self.live_preview || self.markdown_active()) {
            return None;
        }
        let line = self.doc.line(self.doc.current.cursor);
        let start = self.doc.lines[line];
        let end = self.doc.end(line);
        let cursor = self.doc.current.cursor.saturating_sub(start);
        Some((line, start..end, cursor))
    }

    fn toggle_checkbox(&mut self, row_offset: usize, column: usize) -> bool {
        if !self.doc.editable() {
            return false;
        }
        let row = self.top + row_offset;
        if row >= self.starts.len() {
            return false;
        }
        let start = self.starts[row];
        let line = self.doc.line(start);
        if start != self.doc.lines.get(line).copied().unwrap_or(0) {
            return false;
        }
        let Some(target) = markdown::checkbox_target(&self.doc.current.text, &self.doc.lines, line)
        else {
            return false;
        };
        let current_line = self.doc.line(self.doc.current.cursor);
        let rendered = self.live_preview
            && !self.popup.search()
            && self.doc.current.selection().is_empty()
            && line != current_line
            && markdown::display_line(
                &self.doc.current.text,
                &self.doc.lines,
                line,
                usize::from(self.width.max(1)),
            )
            .is_some_and(|display| display.width() <= usize::from(self.width));
        let hit = if rendered {
            column == target.display_col
        } else {
            target.source_columns.contains(&column)
        };
        if !hit {
            return false;
        }
        let replacement = if target.checked { "[ ]" } else { "[x]" };
        self.edit(target.range, replacement, false);
        true
    }

    fn edit(&mut self, range: Range<usize>, value: &str, typing: bool) {
        if self.doc.replace(range, value, typing) {
            self.changed();
        }
    }

    pub(super) fn insert(&mut self, value: &str, typing: bool) {
        self.edit(self.doc.current.selection(), value, typing);
    }

    fn indent(&mut self, reverse: bool) {
        let selection = self.doc.current.selection();
        if !reverse
            && selection.is_empty()
            && !(self.markdown_active() || self.doc.note || self.live_preview)
        {
            self.insert("\t", false);
            return;
        }
        let first = self.doc.line(selection.start);
        let last = if selection.is_empty() {
            first
        } else {
            self.doc
                .line(selection.end.saturating_sub(1).max(selection.start))
        };
        let start = self.doc.lines[first];
        let end = self.doc.next_line(last);
        let cursor = self.doc.current.cursor;
        let mut delta = 0isize;
        let mut text = String::new();
        for line in first..=last {
            let row = &self.doc.current.text[self.doc.lines[line]..self.doc.next_line(line)];
            if reverse {
                let spaces = row.bytes().take(4).take_while(|&b| b == b' ').count();
                let strip = if row.starts_with('\t') { 1 } else { spaces };
                if selection.is_empty() && cursor >= start + strip {
                    delta -= strip as isize;
                } else if selection.is_empty() {
                    delta -= cursor.saturating_sub(start) as isize;
                }
                text.push_str(row.strip_prefix('\t').unwrap_or(&row[spaces..]));
            } else {
                text.push('\t');
                text.push_str(row);
                if selection.is_empty() {
                    delta += 1;
                }
            }
        }
        if self.doc.replace(start..end, &text, false) {
            if selection.is_empty() {
                let position = (cursor as isize + delta)
                    .clamp(start as isize, self.doc.current.text.len() as isize)
                    as usize;
                self.doc.current.position(position, false);
            } else {
                self.doc.current.anchor = start;
            }
            self.changed();
        }
    }

    fn horizontal(&self, right: bool) -> usize {
        let s = &self.doc.current;
        if right {
            s.cursor
                + s.text[s.cursor..]
                    .graphemes(true)
                    .next()
                    .map_or(0, str::len)
        } else {
            s.text[..s.cursor]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        }
    }

    fn at_cell(&self, row: usize, column: usize) -> usize {
        let start = self.starts[row];
        let mut result = start;
        self.visit_row(start, |pos, col, g| {
            if col <= column {
                result = pos;
                if column >= col + g.width().max(1) {
                    result += if self.doc.current.text.as_bytes()[pos] == b'\t' {
                        1
                    } else {
                        g.len()
                    };
                }
            }
        });
        result
    }

    fn vertical(&mut self, delta: isize, extend: bool) {
        let cursor = self.doc.current.cursor;
        let row = self.row(cursor);
        let column = self.goal.unwrap_or_else(|| {
            let mut column = 0;
            self.visit_row(self.starts[row], |pos, col, g| {
                if pos < cursor {
                    column = col + g.width().max(1);
                }
            });
            column
        });
        let target = row.saturating_add_signed(delta).min(self.starts.len() - 1);
        let mut pos = self.at_cell(target, column);
        if self.row(pos) > target {
            pos = self.doc.current.text[..pos]
                .grapheme_indices(true)
                .next_back()
                .map_or(pos, |(i, _)| i);
        }
        self.move_to(pos, extend);
        self.goal = Some(column);
    }

    fn scan(&mut self, focus: bool) {
        self.find
            .scan(&self.doc.current.text, self.doc.current.cursor);
        if focus {
            self.focus_hit();
        }
    }

    fn focus_hit(&mut self) {
        if let Some(hit) = self.find.hits.get(self.find.active) {
            // A regex may start inside a combined character. Keep the caret
            // on a grapheme boundary even when replacing an exact byte range.
            let start = self.doc.lines[self.doc.line(hit.start)];
            let pos = self.doc.current.text[start..]
                .grapheme_indices(true)
                .map(|(i, _)| start + i)
                .take_while(|&i| i <= hit.start)
                .last()
                .unwrap_or(start);
            self.move_to(pos, false);
        }
    }

    // Keep the stable option id across filtering and menu scrolling.
    pub(super) fn options(&self) -> Vec<(usize, String, bool)> {
        let query = self.prompt.to_lowercase();
        if self.popup == Popup::Language {
            let mut options = Vec::new();
            let panel_note = self.embedded && self.doc.note;
            if !panel_note && self.doc.writable() && "Live Preview".to_lowercase().contains(&query)
            {
                options.push((usize::MAX, "Live Preview".to_owned(), self.live_preview));
            }
            options.extend(
                ["Auto Detect", "Plain Text"]
                    .into_iter()
                    .chain(highlight::SYNTAXES.iter().map(|s| s.name))
                    .enumerate()
                    .filter(|(_, name)| name.to_lowercase().contains(&query))
                    .map(|(i, name)| {
                        (
                            i,
                            name.to_owned(),
                            (panel_note || !self.live_preview) && i == self.language,
                        )
                    }),
            );
            options
        } else if self.popup == Popup::Editing {
            if self.embedded && self.doc.note && self.doc.writable() {
                [
                    (0, "Read only", !self.doc.editing),
                    (1, "Editing", self.doc.editing),
                    (usize::MAX, "Live Preview", self.live_preview),
                ]
                .into_iter()
                .filter(|(_, name, _)| name.to_lowercase().contains(&query))
                .map(|(id, name, checked)| (id, name.to_owned(), checked))
                .collect()
            } else {
                Vec::new()
            }
        } else if self.popup == Popup::More {
            let mut options = vec![(0, "Find", false)];
            if self.doc.editing || self.doc.dirty {
                options.push((1, "Save", false));
            }
            if self.doc.editing {
                options.push((2, "Undo", false));
                options.push((3, "Redo", false));
            }
            options
                .into_iter()
                .filter(|(_, name, _)| name.to_lowercase().contains(&query))
                .map(|(id, name, checked)| (id, name.to_owned(), checked))
                .collect()
        } else {
            ["Decode", "Save as"]
                .into_iter()
                .flat_map(|verb| {
                    Encoding::ALL.into_iter().map(move |encoding| {
                        (
                            format!("{verb} {}", encoding.name()),
                            self.doc.current.encoding == encoding,
                        )
                    })
                })
                .enumerate()
                .filter(|(_, (name, _))| name.to_lowercase().contains(&query))
                .map(|(i, (name, checked))| (i, name, checked))
                .collect()
        }
    }

    fn choose(&mut self, index: usize) {
        let Some((id, _, _)) = self.options().into_iter().nth(index) else {
            return;
        };
        if self.popup == Popup::Language {
            if id == usize::MAX {
                self.live_preview = !self.live_preview;
            } else {
                self.language = id;
                self.live_preview = false;
                self.recolor();
            }
        } else if self.popup == Popup::Editing {
            if id == usize::MAX {
                self.live_preview = !self.live_preview;
            } else {
                self.doc.editing = id == 1;
            }
        } else {
            let convert = id >= Encoding::ALL.len();
            let encoding = Encoding::ALL[id % Encoding::ALL.len()];
            match self.doc.encoding(encoding, convert) {
                Ok(()) if !convert => self.changed(),
                Ok(()) => self.doc.message = "Encoding changed · Save to apply".into(),
                Err(e) => self.doc.message = e.into(),
            }
        }
        self.popup = std::mem::take(&mut self.return_to);
        if self.popup.search() {
            self.scan(false);
        }
    }

    fn activate_more(&mut self, index: usize) -> Intent {
        let Some((id, _, _)) = self.options().into_iter().nth(index) else {
            return Intent::Handled;
        };
        self.popup = std::mem::take(&mut self.return_to);
        self.activate(match id {
            0 => Action::Find,
            1 => Action::Save,
            2 => Action::Undo,
            3 => Action::Redo,
            _ => return Intent::Handled,
        })
    }

    fn open(&mut self, popup: Popup) {
        self.doc.break_group();
        self.drag = None;
        self.return_to = if popup.menu() && self.popup.search() {
            self.popup
        } else {
            Popup::None
        };
        self.popup = popup;
        self.confirm_visible = false;
        self.prompt.clear();
        self.choice = if popup.menu() {
            self.options()
                .iter()
                .position(|(_, _, checked)| *checked)
                .unwrap_or(0)
        } else {
            0
        };
        if popup.search() {
            let selected = &self.doc.current.text[self.doc.current.selection()];
            if !selected.is_empty()
                && selected.len() <= 1024
                && !selected.contains(['\r', '\n', '\t'])
            {
                self.find.query = TextEditor::new(selected, true);
            } else {
                self.find.query = TextEditor::new(&self.find.query, true);
            }
            self.scan(true);
        }
    }

    pub(super) fn close(&mut self) -> Intent {
        self.drag = None;
        if self.doc.note {
            return Intent::Close;
        }
        if self.doc.saving() {
            self.doc.message = "Waiting for save receipt".into();
        } else if self.doc.dirty {
            self.open(Popup::Confirm);
        } else {
            return Intent::Close;
        }
        Intent::Handled
    }

    pub(super) fn explain_read_only(&mut self) {
        if self.doc.saving() {
            self.doc.message = "Waiting for save receipt".into();
        } else if self.diff.is_some() {
            self.doc.message = "Diff previews are read only".into();
        } else if let Some(reason) = &self.read_only_reason {
            self.doc.message.clone_from(reason);
        } else if self.path.starts_with("[truncated] ") {
            self.doc.message = "Truncated preview cannot be edited".into();
        } else if self.doc.message.is_empty() || self.doc.message == "Read only" {
            self.doc.message = "Read-only preview. No editable source from this server".into();
        }
        self.open(Popup::Notice(0));
    }

    fn dismiss_notice(&mut self) {
        self.popup = Popup::None;
        self.doc.message.clear();
    }

    fn notice(&self) -> ratatui::widgets::Paragraph<'_> {
        ratatui::widgets::Paragraph::new(self.doc.message.as_str())
            .wrap(ratatui::widgets::Wrap { trim: false })
    }

    fn scroll_notice(&mut self, delta: i32) {
        if let Popup::Notice(top) = self.popup {
            let last = self
                .notice()
                .line_count(self.width.max(1))
                .saturating_sub(self.height)
                .min(u16::MAX as usize) as u16;
            self.popup =
                Popup::Notice((i32::from(top.min(last)) + delta).clamp(0, i32::from(last)) as u16);
        }
    }

    pub(super) fn paint_notice(&self, buf: &mut Buffer, body: Rect, p: &Palette) {
        let top = match self.popup {
            Popup::Notice(top) => top,
            Popup::None if self.save_error() => 0,
            _ => return,
        };
        if body.is_empty() {
            return;
        }
        let notice = self.notice();
        let count = notice.line_count(body.width);
        let rows = count.min(usize::from(body.height)) as u16;
        let last = count.saturating_sub(usize::from(rows));
        let offset = usize::from(top).min(last) as u16;
        let area = Rect::new(body.x, body.y, body.width, rows);
        ratatui::widgets::Clear.render(area, buf);
        notice
            .style(Style::default().fg(p.yellow).bg(p.surface1))
            .scroll((offset, 0))
            .render(area, buf);
        if last > 0 {
            let x = body.x.saturating_sub(1);
            if offset > 0 {
                buf[(x, area.y)].set_symbol("↑").set_fg(p.yellow);
            }
            if usize::from(offset) < last {
                buf[(x, area.bottom() - 1)].set_symbol("↓").set_fg(p.yellow);
            }
        }
    }

    pub(super) fn save_error(&self) -> bool {
        self.doc.dirty
            && (self.doc.message.starts_with("Save failed:")
                || self.doc.message == "Invalid save receipt")
    }

    fn activate(&mut self, action: Action) -> Intent {
        use Action::*;
        self.doc.break_group();
        match action {
            Close if self.embedded && self.panel_split => return Intent::Close,
            Close => return self.close(),
            Panel => return Intent::Panel,
            More => self.open(Popup::More),
            Details => {
                if self.read_only_reason.is_some() {
                    self.explain_read_only();
                } else {
                    self.open(Popup::Notice(0));
                }
            }
            Cancel => {
                if self.popup == Popup::Confirm {
                    self.panel_file_tab_close = false;
                }
                self.popup = std::mem::take(&mut self.return_to);
            }
            ToggleReplace if self.doc.editable() => {
                self.popup = if self.popup.replace() {
                    Popup::Find
                } else {
                    Popup::Replace
                };
            }
            Discard if self.popup == Popup::Confirm && !self.doc.saving() => {
                self.doc.discard();
                self.popup = Popup::None;
                self.changed();
                return Intent::Close;
            }
            Save => {
                if let Some(request) = self.doc.save() {
                    self.close_after_save = self.popup == Popup::Confirm;
                    self.popup = Popup::None;
                    self.return_to = Popup::None;
                    return Intent::Save(request);
                }
            }
            Undo | Redo => {
                if self.doc.history(action == Redo) {
                    self.changed();
                }
            }
            Edit if self.doc.writable() && self.embedded && self.doc.note => {
                self.open(Popup::Editing)
            }
            Edit if self.doc.writable() => {
                self.doc.editing = !self.doc.editing;
                self.popup = Popup::None;
            }
            Edit if !self.doc.writable()
                && !self.doc.saving()
                && self.diff.is_none()
                && self.read_only_reason.is_none() =>
            {
                return Intent::EditSource;
            }
            Edit | Encoding if !self.doc.writable() => {
                self.explain_read_only();
            }
            Find => self.open(Popup::Find),
            Language => self.open(Popup::Language),
            Encoding => self.open(Popup::Encoding),
            Goto => self.open(Popup::Goto),
            Query => {
                self.popup = if self.popup.replace() {
                    Popup::Replace
                } else {
                    Popup::Find
                }
            }
            Replacement => self.popup = Popup::Replacement,
            Case | Regex | Whole => {
                match action {
                    Case => self.find.case ^= true,
                    Regex => self.find.regex ^= true,
                    _ => self.find.whole ^= true,
                }
                self.scan(true);
            }
            Previous | Next if self.popup.search() => {
                self.find.step(action == Next);
                self.focus_hit();
            }
            Previous | Next => self.jump(action == Next),
            Replace | All if self.doc.editable() => {
                if action == All {
                    if let Some(value) = self.find.all(&self.doc.current.text) {
                        self.edit(0..self.doc.current.text.len(), &value, false);
                    } else {
                        self.doc.message = "No matches or limit exceeded".into();
                    }
                } else if let Some(hit) = self.find.hits.get(self.find.active).cloned() {
                    self.edit(hit, &self.find.replacement.to_string(), false);
                    self.focus_hit();
                }
            }
            Choice(index) if self.popup == Popup::More => return self.activate_more(index),
            Choice(index) => self.choose(index),
            Accept if self.popup == Popup::More => return self.activate_more(self.choice),
            Accept if self.popup.menu() => self.choose(self.choice),
            Accept if self.popup == Popup::Goto => {
                let (line, col) = self
                    .prompt
                    .split_once([':', ','])
                    .unwrap_or((&self.prompt, "1"));
                if let (Ok(line), Ok(col)) = (line.trim().parse(), col.trim().parse()) {
                    self.goto(line, col);
                } else {
                    self.doc.message = "Use line:column".into();
                }
            }
            _ => {}
        }
        Intent::Handled
    }

    fn field(&mut self) -> Option<&mut TextEditor> {
        match self.popup {
            Popup::Find | Popup::Replace => Some(&mut self.find.query),
            Popup::Replacement => Some(&mut self.find.replacement),
            Popup::Language | Popup::Editing | Popup::Encoding | Popup::Goto => {
                Some(&mut self.prompt)
            }
            _ => None,
        }
    }

    fn field_changed(&mut self, before: TextEditor) {
        if let Some(field) = self.field() {
            if field.len() > 1024 {
                *field = before;
                self.doc.message = "Input limit: 1024 bytes".into();
            } else if matches!(self.popup, Popup::Find | Popup::Replace) {
                self.scan(true);
            } else {
                self.choice = 0;
            }
        }
    }

    pub(super) fn paste(&mut self, value: &str) {
        if let Some(field) = self.field() {
            if value.len() > 1024 {
                self.doc.message = "Input limit: 1024 bytes".into();
                return;
            }
            let before = field.clone();
            field.insert(value);
            self.field_changed(before);
        } else if self.popup == Popup::None
            && !value.is_empty()
            && (self.doc.editable() || self.doc.message.is_empty())
        {
            self.insert(value, false);
        }
    }

    fn copy(&self, cut: bool) -> Intent {
        let selection = self.doc.current.selection();
        if selection.is_empty() || (cut && !self.doc.editable()) {
            return Intent::Handled;
        }
        Intent::Copy {
            text: self.doc.current.text[selection].to_owned(),
            cut,
        }
    }

    pub(super) fn key(&mut self, key: &TerminalKey) -> Intent {
        if key.kind == KeyEventKind::Release {
            return Intent::Handled;
        }
        if matches!(self.popup, Popup::Notice(_)) {
            match key.code {
                KeyCode::Up => self.scroll_notice(-1),
                KeyCode::Down => self.scroll_notice(1),
                KeyCode::PageUp => self.scroll_notice(-(self.height as i32)),
                KeyCode::PageDown => self.scroll_notice(self.height as i32),
                KeyCode::Esc | KeyCode::Enter | KeyCode::F(1) => self.dismiss_notice(),
                _ => {}
            }
            return Intent::Handled;
        }
        if key.code == KeyCode::F(1) && self.popup == Popup::None {
            if !self.doc.writable() {
                self.explain_read_only();
            } else if !self.doc.message.is_empty() {
                self.open(Popup::Notice(0));
            }
            return Intent::Handled;
        }
        self.doc.message.clear();
        self.drag = None;
        let (mut code, mods) = crate::config::normalize_key_combo((key.code, key.modifiers));
        if let KeyCode::Char(c) = code {
            code = KeyCode::Char(c.to_ascii_lowercase());
        }
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let shift = mods.contains(KeyModifiers::SHIFT);
        if self.popup == Popup::Confirm {
            return match code {
                KeyCode::Esc | KeyCode::Char('c') => self.activate(Action::Cancel),
                KeyCode::Char('s') => self.activate(Action::Save),
                KeyCode::Char('d') if key.kind == KeyEventKind::Press && mods.is_empty() => {
                    self.activate(Action::Discard)
                }
                _ => Intent::Handled,
            };
        }
        if code == KeyCode::Esc {
            if self.popup != Popup::None {
                return self.activate(Action::Cancel);
            }
            if !self.doc.current.selection().is_empty() {
                self.move_to(self.doc.current.cursor, false);
                return Intent::Handled;
            }
            return self.close();
        }
        if ctrl && key.generated_text.as_deref().is_none_or(str::is_empty) {
            match code {
                KeyCode::Char('r') if self.popup == Popup::None => {
                    if key.kind == KeyEventKind::Press {
                        match self.doc.recover(&crate::client::draft::root()) {
                            Ok(()) => {
                                self.changed();
                                self.doc.message = "Draft restored. Review before saving".into();
                            }
                            Err(message) => self.doc.message = message.into(),
                        }
                    }
                    return Intent::Handled;
                }
                KeyCode::Char('f') => return self.activate(Action::Find),
                KeyCode::Char('h') if self.doc.editable() => {
                    self.open(Popup::Replace);
                    return Intent::Handled;
                }
                KeyCode::Char('g') => return self.activate(Action::Goto),
                KeyCode::Char('s') => return self.activate(Action::Save),
                KeyCode::Char('v') if self.field().is_some() || self.doc.editable() => {
                    return Intent::Paste
                }
                KeyCode::Char('z') if self.popup == Popup::None => {
                    return self.activate(if shift { Action::Redo } else { Action::Undo })
                }
                KeyCode::Char('y') if self.popup == Popup::None => {
                    return self.activate(Action::Redo)
                }
                _ => {}
            }
        }
        if self.popup != Popup::None {
            let action = match code {
                KeyCode::Up | KeyCode::Down if self.popup.menu() => {
                    self.menu_step(code == KeyCode::Down);
                    return Intent::Handled;
                }
                KeyCode::Enter if self.popup == Popup::Replacement => {
                    if ctrl {
                        Action::All
                    } else {
                        Action::Replace
                    }
                }
                KeyCode::Enter if !self.popup.search() => Action::Accept,
                KeyCode::Tab | KeyCode::BackTab if self.popup.replace() => {
                    if self.popup == Popup::Replacement {
                        Action::Query
                    } else {
                        Action::Replacement
                    }
                }
                KeyCode::Enter if shift => Action::Previous,
                KeyCode::Up if self.popup.search() => Action::Previous,
                KeyCode::Enter | KeyCode::Down if self.popup.search() => Action::Next,
                _ => {
                    if let Some(field) = self.field() {
                        let before = field.clone();
                        if field.handle_key(key) == Some(true) {
                            self.field_changed(before);
                        }
                    }
                    return Intent::Handled;
                }
            };
            return self.activate(action);
        }
        if let Some(text) = key.generated_text.as_deref().filter(|s| !s.is_empty()) {
            if self.doc.editable() {
                self.insert(text, true);
                return Intent::Handled;
            }
        }
        let cursor = self.doc.current.cursor;
        let line = self.doc.line(cursor);
        let selection = self.doc.current.selection();
        match code {
            KeyCode::Char('a') if ctrl => {
                self.doc.current.anchor = 0;
                self.move_to(self.doc.current.text.len(), true);
            }
            KeyCode::Char('c') if ctrl => return self.copy(false),
            KeyCode::Char('x') if ctrl => return self.copy(true),
            KeyCode::Char(c @ ('[' | ']')) if self.diff.is_some() => self.jump(c == ']'),
            KeyCode::Left | KeyCode::Right => {
                let right = code == KeyCode::Right;
                let dest = if !shift && !selection.is_empty() {
                    if right {
                        selection.end
                    } else {
                        selection.start
                    }
                } else {
                    self.horizontal(right)
                };
                self.move_to(dest, shift);
            }
            KeyCode::Home => self.move_to(if ctrl { 0 } else { self.doc.lines[line] }, shift),
            KeyCode::End => self.move_to(
                if ctrl {
                    self.doc.current.text.len()
                } else {
                    self.doc.end(line)
                },
                shift,
            ),
            KeyCode::Up => self.vertical(-1, shift),
            KeyCode::Down => self.vertical(1, shift),
            KeyCode::PageUp => self.vertical(-(self.height as isize), shift),
            KeyCode::PageDown => self.vertical(self.height as isize, shift),
            KeyCode::Backspace | KeyCode::Delete if self.doc.editable() => {
                if code == KeyCode::Backspace && selection.is_empty() {
                    if let Some((line, range, cursor)) = self.current_markdown_line() {
                        let raw = &self.doc.current.text[range.clone()];
                        if markdown::empty_list_marker_at_cursor(raw, cursor)
                            && !markdown::in_code_fence(
                                &self.doc.current.text,
                                &self.doc.lines,
                                line,
                            )
                        {
                            self.edit(range, "", false);
                            return Intent::Handled;
                        }
                    }
                }
                let range = if !selection.is_empty() {
                    selection
                } else if code == KeyCode::Backspace {
                    self.horizontal(false)..cursor
                } else {
                    cursor..self.horizontal(true)
                };
                self.edit(range, "", false);
            }
            KeyCode::Enter if self.doc.editable() => self.insert_newline(),
            KeyCode::BackTab | KeyCode::Tab if self.doc.editable() => {
                self.indent(shift || code == KeyCode::BackTab)
            }
            KeyCode::Char(_)
                if self.doc.editable()
                    && key.modifiers.difference(KeyModifiers::SHIFT).is_empty() =>
            {
                if let Some(c) = crate::input::keybind_help_text_char(key) {
                    self.insert(&c.to_string(), true);
                }
            }
            _ => {}
        }
        Intent::Handled
    }

    fn menu_step(&mut self, down: bool) {
        let last = self.options().len().saturating_sub(1);
        self.choice = self
            .choice
            .saturating_add_signed(if down { 1 } else { -1 })
            .min(last);
    }

    fn select_lines(&mut self, first: usize, last: usize) {
        if first <= last {
            self.doc.current.anchor = self.doc.lines[first];
            self.doc.current.cursor = self.doc.next_line(last);
        } else {
            self.doc.current.anchor = self.doc.next_line(first);
            self.doc.current.cursor = self.doc.lines[last];
        }
        self.measure();
    }

    fn pointer(&mut self, layout: &Layout, x: u16, y: u16, down: bool) {
        let body = layout.body;
        let offset = usize::from(y.saturating_sub(body.y)).min(self.height.saturating_sub(1));
        let count = self.starts.len();
        if down {
            if contains(layout.map, (x, y)) {
                self.drag = Some(Drag::Map);
            } else if contains(layout.bar, (x, y)) {
                let thumb = self.scroll_thumb();
                if thumb.is_empty() {
                    return;
                }
                if thumb.contains(&offset) {
                    self.drag = Some(Drag::Bar(offset - thumb.start));
                    return;
                }
                self.drag = Some(Drag::Bar(thumb.len() / 2));
            } else if contains(layout.gutter, (x, y)) {
                if let Some(&start) = self.starts.get(self.top + offset) {
                    self.drag = Some(Drag::Lines(self.doc.line(start)));
                }
            } else if contains(body, (x, y)) {
                if down
                    && self.doc.editable()
                    && self.toggle_checkbox(offset, usize::from(x.saturating_sub(body.x)))
                {
                    return;
                }
                self.drag = Some(Drag::Text);
            }
        }
        let Some(drag) = self.drag else { return };
        match drag {
            Drag::Map => {
                let last = count.min(self.height) - 1;
                let row = offset.min(last) * (count - 1) / last.max(1);
                self.top = row.saturating_sub(self.height / 2);
            }
            Drag::Bar(grip) => {
                let travel = self.height - self.scroll_thumb().len();
                let start = offset.saturating_sub(grip).min(travel);
                self.top = (start * self.max_top()).div_ceil(travel.max(1));
            }
            Drag::Text | Drag::Lines(_) => {
                if y < body.y || y >= body.bottom() {
                    self.scroll(body, if y < body.y { -1 } else { 1 });
                }
                let row = (self.top + offset).min(count - 1);
                if let Drag::Lines(first) = drag {
                    self.select_lines(first, self.doc.line(self.starts[row]));
                    return;
                }
                let pos = if self.top + offset >= count {
                    self.doc.current.text.len()
                } else {
                    self.at_cell(row, usize::from(x.saturating_sub(body.x)))
                };
                self.doc.current.position(pos, !down);
                if down {
                    let double = self
                        .click
                        .take()
                        .is_some_and(|(t, p)| p == pos && t.elapsed() < Duration::from_millis(400));
                    if double {
                        let line = self.doc.line(pos);
                        let start = self.doc.lines[line];
                        let text = &self.doc.current.text[start..self.doc.end(line)];
                        if let Some((i, word)) = text
                            .split_word_bound_indices()
                            .find(|(i, word)| start + i + word.len() > pos)
                        {
                            self.doc.current.anchor = start + i;
                            self.doc.current.cursor = start + i + word.len();
                        }
                    } else {
                        self.click = Some((Instant::now(), pos));
                    }
                }
                self.measure();
            }
        }
    }

    pub(super) fn mouse(&mut self, area: Rect, event: MouseEvent, speed: usize) -> Intent {
        let bounds = Rect::new(0, 0, area.width, area.height);
        let layout = self.layout(bounds);
        if layout.body.is_empty() {
            self.drag = None;
            return Intent::Handled;
        }
        self.scroll(layout.body, 0);
        let x = event.column.saturating_sub(area.x);
        let y = event.row.saturating_sub(area.y);
        let hit = layout.hit(x, y);
        // Hiding a single-note Panel leaves its editor state intact.
        if self.embedded
            && self.doc.note
            && !self.panel_split
            && matches!(event.kind, MouseEventKind::Down(MouseButton::Left))
            && matches!(hit, Some((Action::Close, _)))
        {
            return Intent::Close;
        }
        if matches!(self.popup, Popup::Notice(_)) {
            match event.kind {
                MouseEventKind::ScrollUp => self.scroll_notice(-1),
                MouseEventKind::ScrollDown => self.scroll_notice(1),
                MouseEventKind::Down(MouseButton::Left) => self.dismiss_notice(),
                _ => {}
            }
            return Intent::Handled;
        }
        match event.kind {
            MouseEventKind::Moved => {
                self.hover = hit.map(|(a, _)| a);
                self.drag = None;
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let down = event.kind == MouseEventKind::ScrollDown;
                if self.popup.menu() {
                    self.menu_step(down);
                } else if self.popup != Popup::Confirm {
                    let step = speed.clamp(1, 100) as isize;
                    self.scroll(layout.body, if down { step } else { -step });
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.doc.break_group();
                if self.popup == Popup::None
                    && hit.is_none()
                    && (y == 0 || y == bounds.height - 1)
                    && !self.doc.message.is_empty()
                {
                    self.open(Popup::Notice(0));
                    return Intent::Handled;
                }
                if !matches!(hit, Some((Action::Details, _))) {
                    self.doc.message.clear();
                }
                self.drag = None;
                self.goal = None;
                if (self.popup.menu() || self.popup == Popup::Confirm)
                    && !contains(layout.panel, (x, y))
                {
                    return self.activate(Action::Cancel);
                }
                if let Some((action, rect)) = hit {
                    let result = self.activate(action);
                    if matches!(action, Action::Prompt | Action::Query | Action::Replacement) {
                        if let Some(field) = self.field() {
                            field.place_cursor(rect.width, x - rect.x);
                        }
                    }
                    return result;
                }
                self.target_column = None;
                self.target_line = None;
                self.pointer(&layout, x, y, true);
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                self.click = None;
                self.pointer(&layout, x, y, false);
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if matches!(self.drag.take(), Some(Drag::Text | Drag::Lines(_)))
                    && !self.doc.editing
                {
                    return self.copy(false);
                }
            }
            _ => self.drag = None,
        }
        Intent::Handled
    }
}
