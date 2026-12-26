use super::*;

pub(super) fn hunk(header: &str) -> Option<(usize, usize)> {
    let mut fields = header.strip_prefix("@@ ")?.split_ascii_whitespace();
    let old = fields
        .next()?
        .strip_prefix('-')?
        .split(',')
        .next()?
        .parse()
        .ok()?;
    let new = fields
        .next()?
        .strip_prefix('+')?
        .split(',')
        .next()?
        .parse()
        .ok()?;
    Some((old, new))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Close,
    Edit,
    Details,
    Save,
    Undo,
    Redo,
    Find,
    Goto,
    Language,
    Encoding,
    Query,
    Replacement,
    ToggleReplace,
    Previous,
    Next,
    Case,
    Whole,
    Regex,
    Replace,
    All,
    Cancel,
    Discard,
    Choice(usize),
    Prompt,
    Accept,
    Passive,
}

struct Control {
    area: Rect,
    label: String,
    action: Action,
    active: bool,
}

#[derive(Default)]
pub(super) struct Layout {
    pub body: Rect,
    pub gutter: Rect,
    pub map: Rect,
    pub bar: Rect,
    pub panel: Rect,
    title: Rect,
    status: Rect,
    controls: Vec<Control>,
}

fn take(area: &mut Rect, width: u16, right: bool) -> Rect {
    let width = width.min(area.width);
    let x = if right { area.right() - width } else { area.x };
    area.width -= width;
    if !right {
        area.x += width;
    }
    Rect::new(x, area.y, width, area.height)
}

impl Layout {
    pub fn hit(&self, x: u16, y: u16) -> Option<(Action, Rect)> {
        self.controls
            .iter()
            .rev()
            .find(|c| contains(c.area, (x, y)))
            .map(|c| (c.action, c.area))
    }

    fn add(&mut self, area: Rect, label: impl Into<String>, action: Action, active: bool) {
        if !area.is_empty() {
            self.controls.push(Control {
                area,
                label: label.into(),
                action,
                active,
            });
        }
    }

    fn right(&mut self, row: &mut Rect, label: &str, action: Action, active: bool) {
        let width = label.width() as u16;
        if row.width >= width {
            self.add(take(row, width, true), label, action, active);
        }
    }
}

impl Reader {
    pub(super) fn layout(&self, bounds: Rect) -> Layout {
        use Action::*;
        let mut layout = Layout::default();
        let mut body = bounds.inner(ratatui::layout::Margin::new(1, 1));
        if body.is_empty() {
            return layout;
        }
        let mut header = Rect::new(body.x, bounds.y, body.width, 1);
        let mut footer = Rect::new(body.x, bounds.bottom() - 1, body.width, 1);
        let narrow = body.width < 48;
        let mut button = |header: &mut Rect, label: &str, action, active| {
            layout.right(header, label, action, active);
            if !narrow {
                take(header, 1, true);
            }
        };
        button(&mut header, if narrow { "×" } else { " × " }, Close, false);
        // Keep the truncation marker visible before allocating space for Find.
        let find = if narrow { " Find " } else { " ⌕ Find " };
        if !self.path.starts_with("[truncated] ")
            || usize::from(header.width) >= "[truncated]".width() + find.width()
        {
            button(&mut header, find, Find, self.popup.search());
        } else if usize::from(header.width) > "[truncated]".width() {
            button(&mut header, "⌕", Find, self.popup.search());
        }
        if self.doc.editing || self.doc.dirty {
            button(&mut header, " Save ", Save, self.doc.dirty);
            if header.width >= 16 {
                button(&mut header, " ↷ ", Redo, false);
                button(&mut header, " ↶ ", Undo, false);
            }
        }
        layout.title = header;
        if self.diff.is_some() {
            if let Some(x) = footer_start(bounds) {
                footer.width = x.saturating_sub(footer.x);
                layout.add(Rect::new(x, footer.y, 8, 1), " [ Prev ", Previous, false);
                layout.add(Rect::new(x + 8, footer.y, 8, 1), " ] Next ", Next, false);
                layout.add(Rect::new(x + 16, footer.y, 5, 1), " Esc ", Close, false);
            }
        } else {
            let mode = match (self.doc.editing, narrow) {
                (true, true) => "Edit",
                (true, false) => " Editing ▾ ",
                (false, true) => "Read",
                (false, false) => " Read only ▾ ",
            };
            layout.add(
                take(&mut footer, mode.width() as u16, false),
                mode,
                Edit,
                self.doc.editing,
            );
            if self.read_only_reason.is_some() || self.save_error() {
                let label = if footer.width >= 9 {
                    " Details "
                } else {
                    " … "
                };
                layout.right(
                    &mut footer,
                    label,
                    Details,
                    matches!(self.popup, Popup::Notice(_)),
                );
            }
            let language = self.syntax().map_or("Plain Text", |s| s.name);
            let encoding = self.doc.current.encoding.name();
            layout.right(
                &mut footer,
                &format!(" {language} ▾"),
                Language,
                self.popup == Popup::Language,
            );
            layout.right(
                &mut footer,
                &format!(" {encoding} ▾"),
                Encoding,
                self.popup == Popup::Encoding,
            );
        }
        let line = self.doc.line(self.doc.current.cursor) + 1;
        let col = self.column + 1;
        let position = if narrow {
            format!(" {line}:{col} ")
        } else {
            format!(" Ln {line}, Col {col} ")
        };
        layout.right(&mut footer, &position, Goto, false);
        layout.status = footer;

        if self.popup.search() || self.popup == Popup::Goto {
            let rows: u16 = if self.popup.replace() { 2 } else { 1 };
            let width = body.width.min(58);
            let mut row = Rect::new(body.right() - width, body.y, width, 1);
            layout.panel = Rect::new(row.x, row.y, width, rows.min(body.height));
            // Reserve the prompt rows so even the first match remains visible.
            let reserved = rows.min(body.height.saturating_sub(1));
            body.y += reserved;
            body.height -= reserved;
            layout.right(&mut row, " × ", Cancel, false);
            if self.popup == Popup::Goto {
                layout.right(&mut row, " Go ", Accept, false);
                layout.add(row, "Line:Column", Prompt, true);
            } else {
                let count = self.find.hits.len();
                let label = self.find.error.map_or_else(
                    || {
                        format!(
                            " {}/{} ",
                            if count == 0 { 0 } else { self.find.active + 1 },
                            count
                        )
                    },
                    str::to_owned,
                );
                for (label, action, active) in [
                    (" ↓ ", Next, false),
                    (" ↑ ", Previous, false),
                    (label.as_str(), Passive, false),
                    (" .* ", Regex, self.find.regex),
                    (" ab ", Whole, self.find.whole),
                    (" Aa ", Case, self.find.case),
                ] {
                    if row.width >= label.width() as u16 + 5 {
                        layout.right(&mut row, label, action, active);
                    }
                }
                if self.doc.editable() && row.width > 8 {
                    let label = if self.popup.replace() {
                        " ▾ "
                    } else {
                        " ▸ "
                    };
                    layout.add(take(&mut row, 3, false), label, ToggleReplace, false);
                }
                layout.add(row, "Find…", Query, self.popup != Popup::Replacement);
                if self.popup.replace() && layout.panel.height == 2 {
                    let mut row = Rect::new(layout.panel.x, layout.panel.y + 1, width, 1);
                    layout.right(&mut row, " All ", All, false);
                    layout.right(&mut row, " Replace ", Replace, false);
                    layout.add(
                        row,
                        "Replace…",
                        Replacement,
                        self.popup == Popup::Replacement,
                    );
                }
            }
        }
        if body.width >= 18 {
            layout.bar = take(&mut body, 1, true);
        }
        if body.width >= 76 {
            layout.map = take(&mut body, 8, true);
        }
        let gutter = (self.digits as u16 + 1) * if self.diff.is_some() { 2 } else { 1 } + 1;
        if body.width > gutter + 3 {
            layout.gutter = take(&mut body, gutter, false);
        }
        layout.body = body;
        if self.popup.menu() {
            let items = self.options();
            let width = (bounds.width - 2).min(30);
            let height = (items.len() as u16 + 1).max(2).min(body.height);
            let x = bounds.right() - 1 - width;
            let y = body.bottom() - height;
            layout.panel = Rect::new(x, y, width, height);
            layout.add(
                Rect::new(x, y, width, 1),
                if self.popup == Popup::Language {
                    "⌕ Select Language…"
                } else {
                    "⌕ Encoding…"
                },
                Prompt,
                true,
            );
            let visible = usize::from(height - 1);
            let first = (self.choice + 1).saturating_sub(visible);
            for (i, (_, name, checked)) in items.iter().enumerate().skip(first).take(visible) {
                let row = Rect::new(x, y + 1 + (i - first) as u16, width, 1);
                let mark = if *checked { "✓" } else { " " };
                layout.add(row, format!(" {mark} {name}"), Choice(i), i == self.choice);
            }
        } else if self.popup == Popup::Confirm {
            let width = body.width.min(38);
            let mut row = Rect::new(
                body.x + (body.width - width) / 2,
                body.y + body.height / 2,
                width,
                1,
            );
            if width < 23 && body.height >= 3 {
                row.y = row.y.saturating_sub(1);
                layout.panel = Rect::new(row.x, row.y, width, 3);
                for (label, action) in [("Save", Save), ("Discard", Discard), ("Cancel", Cancel)] {
                    if width >= label.width() as u16 {
                        layout.add(row, label, action, action == Save);
                    }
                    row.y += 1;
                }
            } else {
                layout.panel = row;
                layout.right(&mut row, " Cancel ", Cancel, false);
                layout.right(&mut row, " Discard ", Discard, false);
                layout.right(&mut row, " Save ", Save, true);
                layout.add(row, " Unsaved", Passive, false);
            }
        }
        layout
    }

    pub(super) fn draw_row(&self, start: usize, buffer: &mut Buffer, x: u16, y: u16, style: Style) {
        let mut idx = self.colors.partition_point(|(r, _)| r.end <= start);
        let current = &self.doc.current;
        let mut end = start;
        let mut cells = 0;
        self.visit_row(start, |pos, col, g| {
            while self.colors.get(idx).is_some_and(|(r, _)| r.end <= pos) {
                idx += 1;
            }
            let mut ink = style;
            if let Some((_, color)) = self.colors.get(idx).filter(|(r, _)| r.contains(&pos)) {
                ink = ink.fg(*color);
            }
            let next = pos
                + if current.text.as_bytes()[pos] == b'\t' {
                    1
                } else {
                    g.len()
                };
            if self.popup.search() {
                let i = self.find.hits.partition_point(|r| r.end <= pos);
                if self.find.hits.get(i).is_some_and(|r| r.start < next) {
                    ink = ink
                        .bg(ratatui::style::Color::Yellow)
                        .fg(ratatui::style::Color::Black);
                    if self.find.active == i {
                        ink = ink.add_modifier(Modifier::UNDERLINED | Modifier::BOLD);
                    }
                }
            }
            if current.selection().contains(&pos)
                || self.target_column == Some(pos)
                || (self.doc.editing && current.cursor == pos && !self.popup.search())
            {
                ink = ink.add_modifier(Modifier::REVERSED);
            }
            let remaining = usize::from(self.width).saturating_sub(col);
            let symbol = if g.width() == 0 || g.width() > remaining {
                "·"
            } else {
                g
            };
            buffer.set_stringn(x + col as u16, y, symbol, remaining, ink);
            cells = col + symbol.width();
            end = next;
        });
        if self.doc.editing
            && current.cursor == end
            && cells < usize::from(self.width)
            && end == self.doc.end(self.doc.line(start))
        {
            buffer[(x + cells as u16, y)].set_style(style.add_modifier(Modifier::REVERSED));
        }
    }

    fn paint_map(&self, buf: &mut Buffer, layout: &Layout, p: &Palette) {
        let bar = layout.bar;
        if bar.is_empty() {
            return;
        }
        let rows = self.starts.len();
        let height = usize::from(bar.height);
        let samples = rows.min(height);
        let thumb = self.scroll_thumb();
        let visible = self.top..(self.top + height).min(rows);
        for i in 0..height {
            let y = bar.y + i as u16;
            let grip = thumb.contains(&i);
            buf[(bar.x, y)]
                .set_symbol(if grip { "█" } else { "│" })
                .set_fg(if grip { p.accent } else { p.overlay1 });
            // Downsample long documents, but never repeat short ones to fill the map.
            if i >= samples {
                continue;
            }
            let first = i * rows / samples;
            let last = (i + 1) * rows / samples;
            let in_view = visible.len() < rows && first < visible.end && last > visible.start;
            let start = self.starts[first];
            let end = self
                .starts
                .get(last)
                .copied()
                .unwrap_or(self.doc.current.text.len());
            let hit = self.find.hits.partition_point(|r| r.end <= start);
            let matched =
                self.popup.search() && self.find.hits.get(hit).is_some_and(|r| r.start < end);
            let ink = if matched {
                buf[(bar.x, y)].set_fg(p.yellow);
                p.yellow
            } else if in_view {
                p.accent
            } else {
                p.overlay1
            };
            if layout.map.is_empty() {
                continue;
            }
            let mut style = Style::default().fg(ink);
            if in_view {
                style = style.bg(p.surface1);
            }
            // Fixed sample budget per screen row, independent of document size.
            let mut sample = self.doc.current.text[start..end]
                .chars()
                .take(32)
                .take_while(|c| !matches!(c, '\r' | '\n'));
            for x in layout.map.x..layout.map.right() {
                let n = sample
                    .by_ref()
                    .take(4)
                    .filter(|c| !c.is_whitespace())
                    .count();
                buf[(x, y)]
                    .set_symbol([" ", "⠂", "⠒", "⠶", "⣿"][n])
                    .set_style(style);
            }
        }
    }

    pub(super) fn paint(&self, buf: &mut Buffer, bounds: Rect, p: &Palette, title: &str) {
        let layout = self.layout(bounds);
        let body = layout.body;
        if body.is_empty() {
            return;
        }
        let base = Style::default().fg(p.text).bg(p.panel_bg);
        let muted = base.fg(p.overlay1);
        let active = base
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD);
        let put = |buf: &mut Buffer, area: Rect, text: &str, style: Style| {
            if !area.is_empty() {
                buf.set_stringn(area.x, area.y, text, usize::from(area.width), style);
            }
        };
        for y in [bounds.y, bounds.bottom() - 1] {
            for x in bounds.x + 1..bounds.right() - 1 {
                buf[(x, y)].reset();
                buf[(x, y)].set_style(base);
            }
        }
        let flag = if self.doc.saving() {
            "Saving… "
        } else if self.doc.dirty {
            "● "
        } else {
            ""
        };
        let truncated = title.starts_with("[truncated] ");
        let warning = match (truncated, layout.title.width) {
            (false, _) => "",
            (true, 0..=8) => "!",
            (true, 9..=10) => "Truncated",
            (true, _) => "[truncated] ",
        };
        let status = if !self.doc.message.is_empty() {
            self.doc.message.clone()
        } else if self.selected > 0 {
            format!("{} selected", self.selected)
        } else if truncated {
            "Truncated".into()
        } else {
            String::new()
        };
        // Details owns the full diagnostic. A long reason must not replace
        // the warning or the filename of an incomplete preview.
        if !truncated
            && !self.doc.message.is_empty()
            && status.width() > usize::from(layout.status.width)
        {
            put(
                buf,
                layout.title,
                &format!("{flag}{status}"),
                base.fg(p.yellow),
            );
        } else {
            // Center on the reader, clamping the tail before the action buttons.
            let mut slot = layout.title;
            for x in slot.x..slot.right() {
                buf[(x, slot.y)].set_symbol("─").set_style(muted);
            }
            let available = usize::from(slot.width).saturating_sub(flag.width() + warning.width());
            let framed = available >= 10;
            let path = crate::client::remote_browser::path_tail(
                title.strip_prefix("[truncated] ").unwrap_or(title),
                if framed { available - 4 } else { available },
            );
            let label = if framed {
                format!("[ {flag}{warning}{path} ]")
            } else {
                format!("{flag}{warning}{path}")
            };
            let width = slot.width.min(label.width() as u16);
            let center = bounds.x + (bounds.width - width) / 2;
            slot.x = center.min(slot.right() - width);
            slot.width = width;
            let title_style = base.fg(p.accent).add_modifier(Modifier::BOLD);
            put(buf, slot, &label, title_style);

            let mut notice = layout.status;
            let gap = notice.width.saturating_sub(status.width() as u16).min(2);
            take(&mut notice, gap, false);
            put(buf, notice, &status, base.fg(p.yellow));
        }
        let current = self.doc.line(self.doc.current.cursor);
        let selection = self.doc.current.selection();
        if !layout.gutter.is_empty() {
            for y in body.y..body.bottom() {
                buf[(layout.gutter.right() - 1, y)]
                    .set_symbol("│")
                    .set_style(muted);
            }
        }
        let tint = if p.surface0 == p.panel_bg {
            p.active_row_bg
        } else {
            p.surface0
        };
        for (y, row) in (body.y..body.bottom()).zip(self.top..self.starts.len()) {
            let start = self.starts[row];
            let line = self.doc.line(start);
            let end = self
                .starts
                .get(row + 1)
                .copied()
                .unwrap_or(self.doc.current.text.len());
            let style = if line == current {
                let style = base.bg(p.surface1);
                let x = body.x - layout.gutter.width;
                buf.set_style(Rect::new(x, y, body.right() - x, 1), style);
                style
            } else if !selection.is_empty() && start < selection.end && end > selection.start {
                let style = base.bg(tint);
                buf.set_style(Rect::new(body.x, y, body.width, 1), style);
                style
            } else {
                base
            };
            if !layout.gutter.is_empty() && start == self.doc.lines[line] {
                let n = self.digits;
                let label = if self.diff.is_some() {
                    let (a, b) = self.numbers.get(line).copied().unwrap_or_default();
                    let number = |v: Option<usize>| v.map_or_else(String::new, |i| i.to_string());
                    format!("{:>n$} {:>n$} │", number(a), number(b))
                } else {
                    format!("{:>n$} │", line + 1)
                };
                let ink = if line == current {
                    style.fg(p.accent)
                } else {
                    muted
                };
                buf.set_string(layout.gutter.x, y, label, ink);
            }
            self.draw_row(start, buf, body.x, y, style);
        }
        if self.doc.current.text.is_empty() && !self.doc.editing {
            put(
                buf,
                body,
                if self.diff.is_some() {
                    "No textual changes"
                } else {
                    self.read_only_reason.as_deref().unwrap_or("Empty file")
                },
                muted,
            );
        }
        self.paint_map(buf, &layout, p);
        for control in &layout.controls {
            let area = control.area;
            let field = match control.action {
                Action::Query => Some(&self.find.query),
                Action::Replacement => Some(&self.find.replacement),
                Action::Prompt => Some(&self.prompt),
                _ => None,
            };
            let hovered = self.hover == Some(control.action) && control.action != Action::Passive;
            let style = if (area.y == bounds.y && hovered) || (control.active && field.is_none()) {
                active
            } else if hovered {
                base.bg(p.active_row_bg).add_modifier(Modifier::BOLD)
            } else if field.is_some() || contains(layout.panel, (area.x, area.y)) {
                base.bg(p.surface1)
            } else if area.y == bounds.y {
                base.bg(tint).add_modifier(Modifier::BOLD)
            } else {
                base
            };
            for x in area.x..area.right() {
                buf[(x, area.y)].reset();
                buf[(x, area.y)].set_style(style);
            }
            if let Some(field) = field {
                let (value, cursor) = field.viewport(area.width);
                if value.is_empty() {
                    put(buf, area, &control.label, style.fg(p.overlay1));
                } else {
                    put(buf, area, value, style);
                }
                if control.active {
                    buf[(area.x + cursor, area.y)]
                        .set_style(style.add_modifier(Modifier::REVERSED));
                }
            } else {
                put(buf, area, &control.label, style);
            }
        }
        self.paint_notice(buf, body, p);
    }
}
