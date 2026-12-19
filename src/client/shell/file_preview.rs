//! Read-only preview shared by the dock and terminal link activation.
use super::*;
use crate::kitty_graphics::{surface::PreviewImage, HostCellSize};

mod thumbnail;
use crossterm::event::{MouseEvent, MouseEventKind};
use preview::Content;
use ratatui::widgets::{Block, Borders, Widget};
use unicode_segmentation::UnicodeSegmentation;

const DIFF_FOOTER: &str = " [ Prev  ] Next  Esc ";

fn footer_start(area: Rect) -> Option<u16> {
    (area.width as usize >= DIFF_FOOTER.len() + 2 && area.height >= 2)
        .then(|| area.right() - 1 - DIFF_FOOTER.len() as u16)
}

pub(super) struct FilePreview {
    standalone: bool,
    title: String,
    body: Body,
    cached: Option<(Palette, Result<(), HostCellSize>, FrameData)>,
}

enum Body {
    Message(String),
    Text(Reader),
    Image(PreviewImage),
}

// Index only rows visited by the reader. A long line never requires measuring
// the entire document on load, render, or a window resize.
#[derive(Default)]
struct Reader {
    text: String,
    colors: Vec<(std::ops::Range<usize>, ratatui::style::Color)>,
    diff: Option<Vec<usize>>,
    target_line: Option<std::ops::RangeInclusive<usize>>,
    target_column: Option<usize>,
    width: u16,
    starts: Vec<usize>,
    top: usize,
}

impl Reader {
    fn source(path: &str, text: String, start: usize) -> Self {
        // Search results append the target line to the display title.
        let path = path
            .rsplit_once(':')
            .filter(|(_, line)| line.parse::<usize>().is_ok())
            .map_or(path, |(name, _)| name);
        Self {
            colors: highlight::highlight(path, &text),
            text,
            starts: vec![start],
            ..Default::default()
        }
    }

    fn linked(
        path: &str,
        text: String,
        line: Option<usize>,
        column: Option<usize>,
    ) -> Option<Self> {
        let Some(line) = line else {
            return Some(Self::source(path, text, 0));
        };
        let start = if line <= 1 {
            0
        } else {
            text.match_indices('\n').nth(line - 2)?.0 + 1
        };
        let row = text[start..].split('\n').next()?;
        let end = start + row.len();
        let target_column = column.and_then(|n| {
            row.grapheme_indices(true)
                .nth(n.saturating_sub(1))
                .map(|(i, _)| start + i)
        });
        let mut reader = Self::source(path, text, start);
        reader.target_line = Some(start..=end);
        reader.target_column = target_column;
        Some(reader)
    }

    fn patch(text: String, palette: &Palette, anchor: usize) -> Self {
        let mut hunks = Vec::new();
        let mut colors = Vec::new();
        let mut pos = 0;
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            if pos <= anchor {
                start = pos;
            }
            let color = if line.starts_with("@@") {
                hunks.push(pos);
                Some(palette.accent)
            } else if !hunks.is_empty() && line.starts_with('+') {
                Some(palette.green)
            } else if !hunks.is_empty() && line.starts_with('-') {
                Some(palette.red)
            } else {
                None
            };
            if let Some(color) = color {
                colors.push((pos..pos + line.len(), color));
            }
            pos += line.len();
        }
        Self {
            text,
            colors,
            diff: Some(hunks),
            starts: vec![start],
            ..Default::default()
        }
    }

    fn jump(&mut self, forward: bool) {
        let Some(hunks) = &self.diff else { return };
        let current = self.starts[self.top];
        let target = if forward {
            hunks.get(hunks.partition_point(|&p| p <= current))
        } else {
            hunks
                .partition_point(|&p| p < current)
                .checked_sub(1)
                .map(|i| &hunks[i])
        };
        if let Some(&pos) = target {
            self.starts = vec![pos];
            self.top = 0;
        }
    }

    fn visit_row(&self, start: usize, mut visit: impl FnMut(usize, usize, &str)) -> Option<usize> {
        let mut col = 0;
        for (offset, g) in self.text[start..].grapheme_indices(true) {
            if matches!(g, "\n" | "\r\n" | "\r") {
                return Some(start + offset + g.len());
            }
            let cells = if g == "\t" { 4 - col % 4 } else { g.width() };
            if col + cells > usize::from(self.width) && col != 0 {
                return Some(start + offset);
            }
            visit(
                start + offset,
                col,
                if g == "\t" { &"    "[..cells] } else { g },
            );
            col += cells;
        }
        None
    }

    fn draw_row(&self, start: usize, buffer: &mut Buffer, x: u16, y: u16, style: Style) {
        let mut idx = self.colors.partition_point(|(r, _)| r.end <= start);
        let mut row = String::new();
        let mut runs = Vec::new();
        let mut last = None;
        let mut marker = None;
        self.visit_row(start, |pos, col, g| {
            if self.target_column == Some(pos) && col < self.width as usize {
                marker = Some((col as u16, g.width() as u16));
            }
            while self.colors.get(idx).is_some_and(|(r, _)| r.end <= pos) {
                idx += 1;
            }
            let color = self
                .colors
                .get(idx)
                .filter(|(r, _)| r.contains(&pos))
                .map(|(_, c)| *c);
            if color != last {
                runs.push((col, color));
                last = color;
            }
            row.push_str(g);
        });
        buffer.set_stringn(x, y, row, self.width.into(), style);
        let mut prev = None;
        let mut from = 0;
        for (col, color) in runs.into_iter().chain([(usize::from(self.width), None)]) {
            if let Some(fg) = prev {
                let end = col.min(self.width as usize);
                if end > from {
                    buffer.set_style(
                        Rect::new(x + from as u16, y, (end - from) as u16, 1),
                        style.fg(fg),
                    );
                }
            }
            prev = color;
            from = col;
        }
        if let Some((col, width)) = marker {
            buffer.set_style(
                Rect::new(x + col, y, width.min(self.width - col), 1),
                Style::default().add_modifier(Modifier::REVERSED),
            );
        }
    }

    fn scroll(&mut self, area: Rect, lines: isize) {
        if area.is_empty() {
            return;
        }
        if self.width != area.width {
            let anchor = self.starts.get(self.top).copied().unwrap_or(0);
            let initial = self.width == 0;
            self.width = area.width;
            let mut anchor = anchor;
            if initial {
                if let Some(column) = self.target_column {
                    while let Some(next) = self.visit_row(anchor, |_, _, _| {}) {
                        if next > column {
                            break;
                        }
                        anchor = next;
                    }
                }
            }
            self.starts = vec![anchor];
            self.top = 0;
        }
        if lines < 0 && self.starts.first() != Some(&0) && self.top < lines.unsigned_abs() {
            // After resizing, rebuild only the prefix needed to scroll back.
            let anchor = self.starts[0];
            self.starts = vec![0];
            self.top = 0;
            while let Some(next) = self.visit_row(self.starts[self.top], |_, _, _| {}) {
                if next > anchor {
                    break;
                }
                self.starts.push(next);
                self.top += 1;
            }
        }
        let target = self.top.saturating_add_signed(lines);
        let page = usize::from(area.height);
        while self.starts.len() < target + page {
            let Some(next) = self.visit_row(self.starts[self.starts.len() - 1], |_, _, _| {})
            else {
                break;
            };
            self.starts.push(next);
        }
        self.top = target.min(self.starts.len().saturating_sub(page));
    }
}

impl FilePreview {
    pub(super) fn image(&self) -> Option<&PreviewImage> {
        match &self.body {
            Body::Image(image) => Some(image),
            _ => None,
        }
    }

    pub(super) fn show(&mut self, content: Result<Content, String>) {
        self.cached = None;
        self.body = match content {
            Err(message) => Body::Message(message),
            Ok(Content::Text(_)) if self.standalone || preview::is_preview_path(&self.title) => {
                Body::Message("Expected a PNG or JPEG image".into())
            }
            Ok(Content::Text(text)) => Body::Text(Reader::source(&self.title, text, 0)),
            Ok(Content::Image {
                width,
                height,
                rgba,
            }) => Body::Image(PreviewImage::new(width, height, rgba)),
        };
    }

    // Background terminal updates can recompose the client without changing the reader.
    pub(super) fn compose(
        &mut self,
        frame: &mut FrameData,
        area: Rect,
        palette: &Palette,
        graphics: Result<(), HostCellSize>,
    ) {
        if self
            .cached
            .as_ref()
            .is_none_or(|(colors, enabled, pixels)| {
                colors != palette
                    || *enabled != graphics
                    || (pixels.width, pixels.height) != (area.width, area.height)
            })
        {
            let bounds = Rect::new(0, 0, area.width, area.height);
            if let Body::Text(reader) = &mut self.body {
                reader.scroll(bounds.inner(ratatui::layout::Margin::new(1, 1)), 0);
            }
            self.cached = Some((
                palette.clone(),
                graphics,
                self.render(bounds, palette, graphics),
            ));
        }
        if let Some((_, _, pixels)) = &self.cached {
            let cursor = frame.cursor.take();
            blit_pane_surface(frame, pixels, area);
            frame.cursor = cursor;
        }
    }

    fn render(
        &self,
        bounds: Rect,
        palette: &Palette,
        graphics: Result<(), HostCellSize>,
    ) -> FrameData {
        let mut buffer = Buffer::empty(bounds);
        let style = Style::default().fg(palette.text).bg(palette.panel_bg);
        let muted = style.fg(palette.overlay1);
        let (warning, path) = self
            .title
            .strip_prefix("[truncated] ")
            .map_or(("", self.title.as_str()), |path| ("[truncated] ", path));
        let width = usize::from(bounds.width).saturating_sub(4 + warning.len());
        let path = crate::client::remote_browser::path_tail(path, width);
        let (parent, name) = path
            .rsplit_once('/')
            .map_or(("", path.as_str()), |(prefix, name)| {
                (&path[..=prefix.len()], name)
            });
        let title = ratatui::text::Line::from(vec![
            ratatui::text::Span::styled(format!(" {warning}"), style.fg(palette.yellow)),
            ratatui::text::Span::styled(parent, muted),
            ratatui::text::Span::styled(
                format!("{name} "),
                style.fg(palette.accent).add_modifier(Modifier::BOLD),
            ),
        ]);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(muted)
            .style(style)
            .title(title)
            .title_bottom(
                ratatui::text::Line::styled(
                    if matches!(&self.body, Body::Text(r) if r.diff.is_some())
                        && footer_start(bounds).is_some()
                    {
                        DIFF_FOOTER
                    } else {
                        " Esc "
                    },
                    muted,
                )
                .right_aligned(),
            );
        let inner = block.inner(bounds);
        block.render(bounds, &mut buffer);
        if !inner.is_empty() {
            let draw_message = |buffer: &mut Buffer, area: Rect, message: &str| {
                ratatui::widgets::Paragraph::new(message)
                    .style(muted)
                    .wrap(ratatui::widgets::Wrap { trim: false })
                    .render(area, buffer);
            };
            match (&self.body, graphics) {
                (Body::Text(reader), _) if reader.text.is_empty() => draw_message(
                    &mut buffer,
                    inner,
                    if reader.diff.is_some() {
                        "No textual changes"
                    } else {
                        "Empty file"
                    },
                ),
                (Body::Text(reader), _) => {
                    for (y, &start) in (inner.y..inner.bottom()).zip(&reader.starts[reader.top..]) {
                        let row_style = if reader
                            .target_line
                            .as_ref()
                            .is_some_and(|range| range.contains(&start))
                        {
                            let marked = style.bg(palette.surface1);
                            buffer.set_style(Rect::new(inner.x, y, inner.width, 1), marked);
                            marked
                        } else {
                            style
                        };
                        reader.draw_row(start, &mut buffer, inner.x, y, row_style);
                    }
                }
                (Body::Image(_), Ok(())) => {}
                (Body::Message(message), _) => draw_message(&mut buffer, inner, message),
                (Body::Image(image), Err(cell)) => {
                    thumbnail::draw(&mut buffer, inner, image, cell, palette.panel_bg)
                }
            }
        }
        FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[])
    }
}

impl ClientShellState {
    pub(crate) fn set_preview_profile(&mut self, profile: Result<(), &'static str>) {
        self.preview_profile = profile;
    }

    // A missing graphics profile can still have measured cell geometry.
    pub(super) fn preview_graphics(&self) -> Result<(), HostCellSize> {
        if self.preview_pixels_measured && self.graphics_cell_size.is_known() {
            self.preview_profile.map_err(|_| self.graphics_cell_size)
        } else {
            Err(HostCellSize {
                width_px: 1,
                height_px: 2,
            })
        }
    }

    pub(crate) fn link_preview_visible(&self) -> bool {
        self.file_preview.as_ref().is_some_and(|p| p.standalone)
    }

    fn show_link_body(&mut self, title: String, body: Body) {
        self.preview_worker.cancel();
        self.file_preview = Some(FilePreview {
            standalone: true,
            title,
            body,
            cached: None,
        });
    }

    pub(crate) fn show_link_message(&mut self, title: String, message: String) {
        self.show_link_body(title, Body::Message(message));
    }

    pub(crate) fn show_link_text(
        &mut self,
        title: String,
        text: String,
        line: Option<usize>,
        column: Option<usize>,
    ) {
        let body = Reader::linked(&title, text, line, column)
            .map(Body::Text)
            .unwrap_or_else(|| Body::Message("Line outside available preview".into()));
        self.show_link_body(title, body);
    }

    /// The connection must also be a native local provider. Direct SSH
    /// sessions share the default endpoint id with local sessions.
    pub(crate) fn show_link_image(&mut self, path: String) {
        if self.active_endpoint_id != ClientEndpointId::Local {
            return;
        }
        let absolute = std::path::Path::new(&path);
        let Some(root) = absolute
            .ancestors()
            .last()
            .filter(|root| root.is_absolute())
        else {
            self.show_link_message(path, "Expected an absolute image path".into());
            return;
        };
        let Ok(relative) = absolute.strip_prefix(root) else {
            return;
        };
        let relative = relative
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        self.show_link_message(path.clone(), "Loading…".into());
        self.preview_worker
            .request_workspace(root.to_owned(), relative.into());
    }

    fn dismiss_preview(&mut self, outcome: &mut ClientShellInput) {
        if self.link_preview_visible() {
            self.clear_file_preview();
            outcome.repaint = true;
        } else {
            self.set_dock_focused(false, outcome);
        }
    }

    pub(crate) fn clear_file_preview(&mut self) {
        self.terminal_link = None;
        if self.file_preview.take().is_some() {
            self.preview_worker.cancel();
        }
    }

    /// Only the native local browser may use this root-relative loader.
    pub(crate) fn show_workspace_image(&mut self, root: &str, relative: String) {
        if !self.dock_is_focused() || self.active_endpoint_id != ClientEndpointId::Local {
            return;
        }
        self.file_preview = Some(FilePreview {
            standalone: false,
            title: relative.clone(),
            body: Body::Message("Loading…".into()),
            cached: None,
        });
        self.preview_worker
            .request_workspace(root.into(), relative.into());
    }

    pub(crate) fn show_image_status(&mut self, title: String, message: String) {
        if !self.dock_is_focused() {
            return;
        }
        self.file_preview = Some(FilePreview {
            standalone: false,
            title,
            body: Body::Message(message),
            cached: None,
        });
    }

    pub(crate) fn show_remote_image(&mut self, title: String, image: super::preview::RemoteImage) {
        if !self.dock_is_focused() {
            return;
        }
        self.show_image_status(title, "Decoding image…".into());
        self.preview_worker.request_bytes(image);
    }

    /// Remote contents are already in memory. Never send an endpoint path
    /// through the local preview worker, even on the default connection.
    pub(crate) fn show_remote_text(&mut self, title: String, text: String, line: usize) {
        if !self.dock_is_focused() {
            return;
        }
        self.preview_worker.cancel();
        // Anchor at a logical line before wrapping. The reader builds the
        // preceding rows lazily only when scrolling back above this anchor.
        let start = if line < 2 {
            0
        } else {
            text.match_indices('\n')
                .nth(line - 2)
                .map_or(0, |(i, _)| i + 1)
        };
        self.file_preview = Some(FilePreview {
            standalone: false,
            body: Body::Text(Reader::source(&title, text, start)),
            title,
            cached: None,
        });
    }

    pub(crate) fn git_diff_visible(&self) -> bool {
        matches!(&self.file_preview,Some(FilePreview{body:Body::Text(r),..}) if r.diff.is_some())
    }

    pub(crate) fn show_git_diff(&mut self, title: String, text: String, preserve: bool) {
        if !self.dock_is_focused() {
            return;
        }
        let anchor = match &self.file_preview {
            Some(FilePreview {
                body: Body::Text(r),
                ..
            }) if preserve && r.diff.is_some() => r.starts[r.top],
            _ => 0,
        };
        self.preview_worker.cancel();
        self.file_preview = Some(FilePreview {
            standalone: false,
            title,
            body: Body::Text(Reader::patch(text, &self.config.palette, anchor)),
            cached: None,
        });
    }

    pub(crate) fn poll_file_preview(&mut self) -> bool {
        let Some(preview) = &mut self.file_preview else {
            return false;
        };
        let Some(content) = self.preview_worker.poll() else {
            return false;
        };
        preview.show(content);
        true
    }

    fn scroll_preview(&mut self, amount: isize, pages: bool, outcome: &mut ClientShellInput) {
        let Some((cols, rows)) = self.last_composed_size else {
            return;
        };
        let inner = self
            .layout(cols, rows)
            .pane_surface
            .inner(ratatui::layout::Margin::new(1, 1));
        if let Some(FilePreview {
            body: Body::Text(reader),
            cached,
            ..
        }) = &mut self.file_preview
        {
            let lines = if pages {
                amount * isize::try_from(inner.height).unwrap_or(1)
            } else {
                amount
            };
            reader.scroll(inner, lines);
            *cached = None;
            outcome.repaint = true;
        }
    }

    fn jump_preview(&mut self, forward: bool, outcome: &mut ClientShellInput) {
        if let Some(FilePreview {
            body: Body::Text(r),
            cached,
            ..
        }) = &mut self.file_preview
        {
            r.jump(forward);
            *cached = None;
            outcome.repaint = true;
        }
    }

    pub(super) fn preview_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.file_preview.is_none() || !key.modifiers.is_empty() {
            return false;
        }
        match key.code {
            KeyCode::Esc => self.dismiss_preview(outcome),
            KeyCode::Char(c @ ('[' | ']')) if self.git_diff_visible() => {
                self.jump_preview(c == ']', outcome);
            }
            KeyCode::Up if self.link_preview_visible() => self.scroll_preview(-1, false, outcome),
            KeyCode::Down if self.link_preview_visible() => self.scroll_preview(1, false, outcome),
            KeyCode::PageUp => self.scroll_preview(-1, true, outcome),
            KeyCode::PageDown => self.scroll_preview(1, true, outcome),
            _ => return false,
        }
        true
    }

    pub(super) fn preview_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some((cols, rows)) = self.last_composed_size else {
            return false;
        };
        if self.file_preview.is_none() {
            return false;
        }
        let area = self.layout(cols, rows).pane_surface;
        if !super::contains(area, (mouse.column, mouse.row)) {
            return false;
        }
        match mouse.kind {
            MouseEventKind::Down(button) => {
                self.preview_release = Some(button);
                if self.git_diff_visible()
                    && button == crossterm::event::MouseButton::Left
                    && mouse.row == area.bottom() - 1
                {
                    if let Some(offset) =
                        footer_start(area).and_then(|x| mouse.column.checked_sub(x))
                    {
                        if offset < 16 {
                            self.jump_preview(offset >= 8, outcome);
                            return true;
                        }
                    }
                }
                self.dismiss_preview(outcome);
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let amount = self.config.mouse_scroll_lines.clamp(1, 100) as isize;
                self.scroll_preview(
                    if mouse.kind == MouseEventKind::ScrollUp {
                        -amount
                    } else {
                        amount
                    },
                    false,
                    outcome,
                );
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    #[test]
    fn terminal_link_anchor_marks_wrapped_unicode_and_preserves_scroll_back() {
        let mut reader =
            Reader::linked("code.rs", "pre\nabc名文\nlast".into(), Some(2), Some(5)).unwrap();
        let area = Rect::new(0, 0, 5, 1);
        reader.scroll(area, 0);
        let start = reader.starts[reader.top];
        assert_eq!(&reader.text[start..], "文\nlast");
        assert!(reader.target_line.as_ref().unwrap().contains(&start));
        let mut buf = Buffer::empty(area);
        reader.draw_row(start, &mut buf, 0, 0, Style::default());
        assert!(buf[(0, 0)].modifier.contains(Modifier::REVERSED));
        reader.scroll(area, -1);
        assert_eq!(reader.starts[reader.top], 4);
        assert!(Reader::linked("code.rs", "x".into(), Some(2), None).is_none());
    }

    #[test]
    fn source_colors_follow_search_anchor_tabs_and_wrapped_unicode() {
        let mut reader = Reader::source(
            "[truncated] src/main.rs:2",
            "// x\n\tlet 名=\"字\";".into(),
            5,
        );
        let area = Rect::new(0, 0, 8, 2);
        reader.scroll(area, 0);
        let mut buf = Buffer::empty(area);
        for (y, &pos) in reader.starts.iter().take(2).enumerate() {
            reader.draw_row(pos, &mut buf, 0, y as u16, Style::default());
        }
        assert_eq!(buf[(4, 0)].symbol(), "l");
        assert_eq!(buf[(4, 0)].fg, Color::Magenta);
        assert_eq!(buf[(0, 1)].symbol(), "名");
        assert_eq!(buf[(4, 1)].fg, Color::Green);
    }

    #[test]
    fn diff_hunks_jump_in_both_directions_and_color_only_patch_lines() {
        let palette = Palette::catppuccin();
        let text = "--- old\n+++ new\n@@ -1 +1 @@\n-old\n+new\n@@ -20 +20 @@\n-last\n+end";
        let mut reader = Reader::patch(text.into(), &palette, 0);
        reader.jump(true);
        let first = reader.starts[0];
        assert_eq!(first, text.find("@@").unwrap());
        assert_eq!(reader.colors[0].0.start, first);
        assert_eq!(reader.colors[1].1, palette.red);
        assert_eq!(reader.colors[2].1, palette.green);
        reader.jump(true);
        assert!(text[reader.starts[0]..].starts_with("@@ -20"));
        reader.jump(false);
        assert_eq!(reader.starts[0], first);
        let refreshed = Reader::patch("变更\n".into(), &palette, first);
        assert_eq!(refreshed.starts[0], 0);
    }
}
