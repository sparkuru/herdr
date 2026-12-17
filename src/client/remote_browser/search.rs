use super::*;
use std::collections::BTreeMap;
use unicode_width::UnicodeWidthStr;

const SEARCH_ICON: &str = "⌕";
const OPTIONS: [&str; 3] = ["Aa", "ab", ".*"];

pub(super) struct SearchLayout {
    input: Rect,
    icon: bool,
    pub start: u16,
    pub end: u16,
    title_width: u16,
    option_width: u16,
    options_x: u16,
    controls_y: u16,
    clear: &'static str,
}

impl SearchLayout {
    pub(super) fn option_at(&self, x: u16, y: u16) -> Option<toolbar::Button> {
        if y != self.controls_y {
            return None;
        }
        if x < self.clear.width() as u16 {
            return Some(toolbar::Button::ClearSearch);
        }
        if self.option_width == 0 {
            return None;
        }
        let index = usize::from(x.checked_sub(self.options_x)? / self.option_width);
        (index < OPTIONS.len()).then_some(toolbar::Button::SearchOption(index))
    }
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
        self.number_width = 1;
        let [case, word, regex] = if self.search_options && !self.limited {
            self.options
        } else {
            [false; 3]
        };
        let mut pattern = if regex {
            self.search.to_string()
        } else {
            regex::escape(self.search.as_str())
        };
        if word {
            pattern = format!(r"\b(?:{pattern})\b");
        }
        // Highlight only. The endpoint's result list stays authoritative.
        self.highlight = regex::RegexBuilder::new(&pattern)
            .case_insensitive(!case)
            .size_limit(1 << 20)
            .build()
            .ok();
        let mut groups = BTreeMap::<String, Vec<Row>>::new();
        for (path, line, content) in matches {
            self.number_width = self.number_width.max(line.to_string().len());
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
        let option_width = if self.search_options && !self.limited {
            match w {
                18.. => 4,
                9..=17 => 3,
                6..=8 => 2,
                _ => 0,
            }
        } else {
            0
        };
        // Keep room for a wide grapheme and a caret before adding decoration.
        let inset = if w >= 7 { 2 } else { 1 };
        let prefix = SEARCH_ICON.width() as u16 + 1;
        let icon = w >= 2 * inset + prefix + 3;
        let x = inset + if icon { prefix } else { 0 };
        let options_x = w - option_width * OPTIONS.len() as u16;
        let clear = match (h, options_x) {
            (7.., 5..) => "Clear",
            _ => "",
        };
        SearchLayout {
            input: Rect::new(
                x,
                if h >= 7 { 2 } else { 1 },
                w.saturating_sub(inset + x),
                1,
            ),
            icon,
            start: if h >= 7 { 6 } else { 2 },
            end: h - u16::from(h >= 8),
            title_width: if h >= 7 { w } else { options_x },
            controls_y: if h >= 7 { 4 } else { 0 },
            clear,
            options_x,
            option_width,
        }
    }

    pub(super) fn search_click(&mut self, size: ClientSurfaceSize, x: u16, y: u16) {
        let layout = self.search_layout(size.cols, size.rows);
        if let Some(button) = layout.option_at(x, y) {
            match button {
                toolbar::Button::SearchOption(i) => self.toggle_option(i),
                toolbar::Button::ClearSearch if !self.search.is_empty() => {
                    self.search.clear();
                    self.reload();
                }
                _ => {}
            }
        } else if y == layout.input.y && x > 0 && x < size.cols - 1 {
            self.search
                .place_cursor(layout.input.width, x.saturating_sub(layout.input.x));
            self.dirty = true;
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
        let warning = normal.fg(palette.yellow);
        let summary = self.message.as_deref().unwrap_or(&self.search_summary);
        let summary_style = if self.message.is_some() {
            warning
        } else {
            muted
        };
        let title_width = usize::from(layout.title_width);
        let limited = "Rust literal · no rg · fixed excludes";
        // Compact surfaces have just two rows above results. Let feedback
        // temporarily replace the title, never the editor or mode controls.
        if h < 7 && !summary.is_empty() {
            buffer.set_stringn(0, 0, summary, title_width, summary_style);
        } else if self.limited && h < 8 {
            line(buffer, 0, limited, warning);
        } else if title_width > 0 {
            let title = path_tail(&clean(&self.root), title_width);
            buffer.set_stringn(0, 0, title, title_width, accent);
        }
        let y = layout.controls_y;
        if !layout.clear.is_empty() {
            let style = if self.search.is_empty() {
                muted
            } else if self.hover == Some(toolbar::Button::ClearSearch) {
                normal.bg(palette.active_row_bg)
            } else {
                normal
            };
            buffer.set_string(0, y, layout.clear, style);
        }
        if layout.option_width > 0 {
            for (i, label) in OPTIONS.iter().enumerate() {
                let x = layout.options_x + layout.option_width * i as u16;
                let style = if self.options[i] {
                    selected.add_modifier(Modifier::BOLD)
                } else if self.hover == Some(toolbar::Button::SearchOption(i)) {
                    normal.bg(palette.active_row_bg)
                } else {
                    normal
                };
                buffer.set_style(Rect::new(x, y, layout.option_width, 1), style);
                let offset = (layout.option_width - label.width() as u16).div_ceil(2);
                let text_style = if i == 1 {
                    style.add_modifier(Modifier::UNDERLINED)
                } else {
                    style
                };
                buffer.set_string(x + offset, y, *label, text_style);
            }
        }

        let input = layout.input;
        if h >= 7 {
            let bar = "─".repeat(usize::from(w - 2));
            line(buffer, 1, &format!("╭{bar}╮"), muted);
            line(buffer, 3, &format!("╰{bar}╯"), muted);
            line(buffer, layout.start - 1, summary, summary_style);
        }
        buffer.set_string(0, input.y, "│", muted);
        buffer.set_string(w - 1, input.y, "│", muted);
        if layout.icon {
            buffer.set_string(2, input.y, SEARCH_ICON, muted);
        }
        let width = usize::from(input.width);
        if self.search.is_empty() {
            buffer.set_stringn(input.x, input.y, "Search...", width, muted);
            if input.x > 1 {
                buffer.set_string(input.x - 1, input.y, "▏", accent);
            } else {
                buffer[(input.x, input.y)].set_style(selected);
            }
        } else {
            let (visible, cursor) = self.search.viewport(input.width);
            let style = if self.search.selected_all() {
                selected
            } else {
                normal
            };
            buffer.set_stringn(input.x, input.y, visible, width, style);
            if !self.search.selected_all() {
                let x = input.x + cursor;
                if buffer[(x, input.y)].symbol() == " " {
                    buffer.set_string(x, input.y, "▏", accent);
                } else {
                    buffer[(x, input.y)].set_style(selected);
                }
            }
        }
        if h >= 8 && self.limited {
            line(buffer, h - 1, limited, warning);
        } else if h >= 8 && !self.search.is_empty() {
            let text = match self.rows.get(self.selected) {
                Some(Row::Match(path, n, _)) => format!("{}:{n}", clean(path)),
                Some(Row::Group { path, .. }) => clean(path),
                _ => "^A select all  ^C clear".into(),
            };
            line(buffer, h - 1, &text, muted);
        }
    }
}
