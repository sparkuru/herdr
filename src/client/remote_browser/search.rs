use super::*;
use std::collections::BTreeMap;

pub(super) struct SearchLayout {
    pub field: u16,
    pub start: u16,
    pub end: u16,
    options: u16,
}

impl RemoteBrowser {
    pub(super) fn search_query(&self) -> Query {
        let query = self.search.to_string();
        if self.limited {
            Query::SearchLiteral { query }
        } else if self.search_options {
            let [case_sensitive, whole_word, regex] = self.options;
            Query::SearchOptions {
                query,
                case_sensitive,
                whole_word,
                regex,
            }
        } else {
            Query::Search { query }
        }
    }

    pub(super) fn group_matches(&mut self, matches: Vec<(String, usize, String)>, truncated: bool) {
        let count = matches.len();
        let mut groups = BTreeMap::<String, Vec<Row>>::new();
        for (path, line, content) in matches {
            groups
                .entry(path.clone())
                .or_default()
                .push(Row::Match(path, line, content));
        }
        self.search_summary = if truncated {
            "Results truncated".into()
        } else if count == 0 {
            "No matches".into()
        } else {
            format!("{count} lines in {} files", groups.len())
        };
        self.rows.clear();
        for (path, hits) in groups {
            self.rows.push(Row::Group {
                path,
                count: hits.len(),
                collapsed: Vec::new(),
            });
            self.rows.extend(hits);
        }
        self.selected = usize::from(!self.rows.is_empty());
    }

    pub(super) fn toggle_group(&mut self) {
        let start = self.selected + 1;
        let rest = &mut self.rows[self.selected..];
        let Row::Group {
            count, collapsed, ..
        } = &mut rest[0]
        else {
            return;
        };
        if collapsed.is_empty() {
            let count = *count;
            let hidden = self.rows.drain(start..start + count).collect();
            if let Row::Group { collapsed, .. } = &mut self.rows[self.selected] {
                *collapsed = hidden;
            }
        } else {
            let hidden = std::mem::take(collapsed);
            self.rows.splice(start..start, hidden);
        }
        self.dirty = true;
    }

    fn toggle_option(&mut self, index: usize) {
        if self.search_options && !self.limited {
            self.options[index] = !self.options[index];
            self.reload();
        }
    }

    pub(super) fn insert_search(&mut self, value: &str) {
        let used = if self.search.selected_all() {
            0
        } else {
            self.search.chars().count()
        };
        let text: String = value
            .chars()
            .filter(|c| !c.is_control())
            .take(256usize.saturating_sub(used))
            .collect();
        if self.search.insert(&text) {
            self.reload();
        }
        self.dirty = true;
    }

    pub(super) fn search_key(&mut self, key: &Key, modifiers: u8, text: Option<&str>) {
        self.dirty = true;
        let modifiers = KeyModifiers::from_bits_truncate(modifiers);
        if modifiers == KeyModifiers::CONTROL {
            match key {
                Key::Char('a') => self.search = TextEditor::new(&self.search, true),
                Key::Char('c' | 'u') => {
                    self.search.clear();
                    self.reload();
                }
                Key::Char('t') => self.toggle_option(0),
                Key::Char('w') => self.toggle_option(1),
                Key::Char('r') => self.toggle_option(2),
                _ => {}
            }
            return;
        }
        match key {
            Key::Esc if self.search.is_empty() => self.leave = true,
            Key::Esc => {
                self.search.clear();
                self.reload();
            }
            Key::Enter if self.rows.is_empty() => self.reload(),
            Key::Enter => self.activate(),
            Key::Char(c)
                if modifiers.difference(KeyModifiers::SHIFT).is_empty() || text.is_some() =>
            {
                self.insert_search(text.unwrap_or(&c.to_string()));
            }
            Key::Delete if self.search.selected_all() => {
                self.search.clear();
                self.reload();
            }
            Key::Backspace | Key::Delete | Key::Left | Key::Right | Key::Home | Key::End => {
                let code = match key {
                    Key::Left if self.search.selected_all() => Key::Home,
                    Key::Right if self.search.selected_all() => Key::End,
                    _ => key.clone(),
                };
                let key = crate::input::TerminalKey::new(code.to_crossterm(), modifiers);
                if self.search.handle_key(&key) == Some(true) {
                    self.reload();
                }
            }
            _ => {}
        }
    }

    pub(super) fn search_layout(&self, w: u16, h: u16) -> SearchLayout {
        let options = if w >= 18 && self.search_options && !self.limited {
            w - 13
        } else {
            w - 1
        };
        SearchLayout {
            field: if h >= 7 { 2 } else { 0 },
            start: if h >= 7 { 5 } else { 2 },
            end: h - u16::from(h >= 8),
            options,
        }
    }

    pub(super) fn search_click(&mut self, size: ClientSurfaceSize, x: u16, y: u16) {
        let layout = self.search_layout(size.cols, size.rows);
        if y == layout.field && x > 0 && x < size.cols - 1 {
            if x >= layout.options {
                self.toggle_option(usize::from((x - layout.options) / 4));
            } else {
                self.search.place_cursor(layout.options - 1, x - 1);
                self.dirty = true;
            }
        } else if (layout.start..layout.end).contains(&y) {
            self.click_row(y - layout.start);
        }
    }

    pub(super) fn draw_search(&self, buffer: &mut Buffer, palette: &Palette, normal: Style) {
        let w = buffer.area.width;
        let h = buffer.area.height;
        let layout = self.search_layout(w, h);
        let accent = normal.fg(palette.accent).add_modifier(Modifier::BOLD);
        let muted = normal.fg(palette.overlay1);
        let selected = normal.bg(palette.accent).fg(palette.accent_foreground());
        if layout.field == 2 {
            let root = self.root_label();
            line(buffer, 0, &format!("Search  {root}"), accent);
            let bar = "─".repeat(usize::from(w - 2));
            line(buffer, 1, &format!("╭{bar}╮"), muted);
            line(buffer, 3, &format!("╰{bar}╯"), muted);
        }
        let field = layout.field;
        buffer.set_string(0, field, "│", muted);
        buffer.set_string(w - 1, field, "│", muted);
        let (visible, cursor) = self.search.viewport(layout.options - 1);
        let style = if self.search.selected_all() {
            selected
        } else {
            normal
        };
        buffer.set_stringn(1, field, visible, usize::from(layout.options - 1), style);
        if !self.search.selected_all() {
            let x = cursor + 1;
            if buffer[(x, field)].symbol() == " " {
                buffer.set_string(x, field, "▏", accent);
            } else {
                buffer[(x, field)].set_style(selected);
            }
        }
        if layout.options < w - 1 {
            for (i, label) in [" Aa ", " ab ", " .* "].iter().enumerate() {
                let mut style = if self.options[i] { selected } else { normal };
                if i == 1 {
                    style = style.add_modifier(Modifier::UNDERLINED);
                }
                buffer.set_string(layout.options + 4 * i as u16, field, *label, style);
            }
        }
        let summary = self.message.as_deref().unwrap_or_else(|| {
            if self.search.is_empty() {
                "Type to search"
            } else {
                &self.search_summary
            }
        });
        line(
            buffer,
            layout.start - 1,
            summary,
            if self.message.is_some() {
                normal.fg(palette.yellow)
            } else {
                muted
            },
        );
        if self.limited {
            let y = if h >= 8 {
                h - 1
            } else if h >= 7 {
                0
            } else {
                1
            };
            if h >= 7 || (self.message.is_none() && self.search.is_empty()) {
                line(
                    buffer,
                    y,
                    "Rust literal · no rg · fixed excludes",
                    normal.fg(palette.yellow),
                );
            }
        } else if h >= 8 {
            let text = match self.rows.get(self.selected) {
                Some(Row::Match(path, n, _)) => format!("{}:{n}", clean(path)),
                Some(Row::Group { path, .. }) => clean(path),
                _ => "^A select all  ^C clear".into(),
            };
            line(buffer, h - 1, &text, muted);
        }
    }
}
