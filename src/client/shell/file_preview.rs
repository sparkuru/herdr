//! Read-only client layer. The dock keeps keyboard focus and owns selection.
use super::*;
use crate::kitty_graphics::surface::PreviewImage;
use crate::protocol::terminal_host::Context;
use crossterm::event::{MouseEvent, MouseEventKind};
use preview::Content;
use ratatui::widgets::{Block, Borders, Widget};
use unicode_segmentation::UnicodeSegmentation;

pub(super) struct FilePreview {
    owner: Option<Context>,
    title: String,
    body: Body,
    cached: Option<(Palette, Result<(), &'static str>, FrameData)>,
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
    width: u16,
    starts: Vec<usize>,
    top: usize,
}

impl Reader {
    fn row(&self, start: usize) -> (String, Option<usize>) {
        let mut line = String::new();
        let mut col = 0;
        for (offset, g) in self.text[start..].grapheme_indices(true) {
            if matches!(g, "\n" | "\r\n" | "\r") {
                return (line, Some(start + offset + g.len()));
            }
            let cells = if g == "\t" { 4 - col % 4 } else { g.width() };
            if col + cells > usize::from(self.width) && col != 0 {
                return (line, Some(start + offset));
            }
            if g == "\t" {
                line.push_str(&"    "[..cells]);
            } else {
                line.push_str(g);
            }
            col += cells;
        }
        (line, None)
    }

    fn scroll(&mut self, area: Rect, lines: isize) {
        if area.is_empty() {
            return;
        }
        if self.width != area.width {
            let anchor = self.starts.get(self.top).copied().unwrap_or(0);
            self.width = area.width;
            self.starts = vec![anchor];
            self.top = 0;
        }
        if lines < 0 && self.starts.first() != Some(&0) && self.top < lines.unsigned_abs() {
            // After resizing, rebuild only the prefix needed to scroll back.
            let anchor = self.starts[0];
            self.starts = vec![0];
            self.top = 0;
            while let Some(next) = self.row(self.starts[self.top]).1 {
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
            let Some(next) = self.row(self.starts[self.starts.len() - 1]).1 else {
                break;
            };
            self.starts.push(next);
        }
        self.top = target.min(self.starts.len().saturating_sub(page));
    }
}

impl FilePreview {
    pub(super) fn matches(&self, context: &Context) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| owner.same_file_context(context))
    }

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
            Ok(Content::Text(text)) => Body::Text(Reader {
                text,
                ..Default::default()
            }),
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
        graphics: Result<(), &'static str>,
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
        graphics: Result<(), &'static str>,
    ) -> FrameData {
        let mut buffer = Buffer::empty(bounds);
        let style = Style::default().fg(palette.text).bg(palette.panel_bg);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(style.fg(palette.accent))
            .style(style)
            .title(format!(" {} ", self.title))
            .title_bottom(" Esc close · PgUp/PgDn scroll ");
        let inner = block.inner(bounds);
        block.render(bounds, &mut buffer);
        if !inner.is_empty() {
            let draw_message = |buffer: &mut Buffer, area: Rect, message: &str| {
                ratatui::widgets::Paragraph::new(message)
                    .wrap(ratatui::widgets::Wrap { trim: false })
                    .render(area, buffer);
            };
            match (&self.body, graphics) {
                (Body::Text(reader), _) => {
                    for (y, &start) in (inner.y..inner.bottom()).zip(&reader.starts[reader.top..]) {
                        buffer.set_stringn(
                            inner.x,
                            y,
                            reader.row(start).0,
                            inner.width as usize,
                            style,
                        );
                    }
                }
                (Body::Image(_), Ok(())) => {}
                (Body::Message(message), _) => draw_message(&mut buffer, inner, message),
                (Body::Image(_), Err(reason)) => draw_message(&mut buffer, inner, reason),
            }
        }
        FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[])
    }
}

impl ClientShellState {
    pub(crate) fn set_preview_profile(&mut self, profile: Result<(), &'static str>) {
        self.preview_profile = profile;
    }

    pub(super) fn preview_graphics(&self) -> Result<(), &'static str> {
        self.preview_profile?;
        (self.preview_pixels_measured && self.graphics_cell_size.is_known())
            .then_some(())
            .ok_or("Image preview requires a measured terminal cell size in pixels.")
    }

    pub(crate) fn set_file_preview(&mut self, path: Option<std::path::PathBuf>) {
        if path.is_none() && self.file_preview.is_none() {
            return;
        }
        self.file_preview = path.as_ref().and_then(|path| {
            if !self.dock_is_focused() || self.active_endpoint_id != ClientEndpointId::Local {
                return None;
            }
            let owner = self.dock_context.clone()?;
            let title = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_control() { '�' } else { c })
                .collect();
            Some(FilePreview {
                owner: Some(owner),
                title,
                body: Body::Message("Loading…".into()),
                cached: None,
            })
        });
        self.preview_worker
            .request(path.filter(|_| self.file_preview.is_some()));
    }

    /// Only the native local browser may use this root-relative loader.
    pub(crate) fn show_workspace_image(&mut self, root: &str, relative: String) {
        if !self.dock_is_focused() || self.active_endpoint_id != ClientEndpointId::Local {
            return;
        }
        self.file_preview = Some(FilePreview {
            owner: None,
            title: relative.clone(),
            body: Body::Message("Loading…".into()),
            cached: None,
        });
        self.preview_worker
            .request_workspace(root.into(), relative.into());
    }

    /// Remote contents are already in memory. Never send an endpoint path
    /// through the local preview worker, even on the default connection.
    pub(crate) fn show_remote_text(&mut self, title: String, text: String, line: usize) {
        if !self.dock_is_focused() {
            return;
        }
        self.preview_worker.request(None);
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
            owner: None,
            title,
            body: Body::Text(Reader {
                text,
                starts: vec![start],
                ..Default::default()
            }),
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

    pub(super) fn preview_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.file_preview.is_none() || !key.modifiers.is_empty() {
            return false;
        }
        match key.code {
            KeyCode::Esc => self.set_dock_focused(false, outcome),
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
        if self.file_preview.is_none()
            || !self.last_composed_size.is_some_and(|(cols, rows)| {
                super::contains(
                    self.layout(cols, rows).pane_surface,
                    (mouse.column, mouse.row),
                )
            })
        {
            return false;
        }
        match mouse.kind {
            MouseEventKind::Down(button) => {
                self.preview_release = Some(button);
                self.set_dock_focused(false, outcome);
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
