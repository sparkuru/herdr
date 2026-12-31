//! Document preview shared by the dock and terminal link activation.
use super::*;
use crate::client::remote_browser::{BrowserOrigin, DocumentTitle};
use crate::kitty_graphics::{surface::PreviewImage, HostCellSize};

mod api;
mod document;
mod encoding;
mod find;
mod interaction;
mod live;
mod markdown;
#[cfg(test)]
mod reader_tests;
mod route;
mod thumbnail;
mod view;

pub(crate) use api::Intent;
use crossterm::event::{MouseEvent, MouseEventKind};
use document::Document;
pub(crate) use document::{Baseline, SaveRequest};
pub(crate) use encoding::Encoding;
use find::Find;
use interaction::{Drag, Popup};
use preview::Content;
use ratatui::widgets::{Block, Borders, Widget};
pub(super) use route::{CopiedFilePaths, MenuTarget, ReaderRoute};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use view::{Action, Layout};

const DIFF_FOOTER: &str = " [ Prev  ] Next  Esc ";

/// Shared document actions for the full reader and split editor body.
pub(super) fn document_menu_groups(
    text: bool,
    editable: bool,
    has_selection: bool,
) -> Vec<Vec<ClientContextMenuItem<'static>>> {
    use ClientContextMenuAction as Action;
    if !text {
        return Vec::new();
    }
    let item = |label, action| ClientContextMenuItem { label, action };
    let mut groups = vec![vec![item("Find  Ctrl+F", Action::DocumentFind)]];
    if editable {
        groups.push(vec![
            item("Undo  Ctrl+Z", Action::EditorUndo),
            item("Redo  Ctrl+Y", Action::EditorRedo),
        ]);
    }
    let mut selection = Vec::new();
    if has_selection {
        if editable {
            selection.push(item("Cut  Ctrl+X", Action::EditorCut));
        }
        selection.push(item("Copy  Ctrl+C", Action::EditorCopy));
    }
    if editable {
        selection.push(item("Paste  Ctrl+V", Action::EditorPaste));
    }
    selection.push(item("Select all  Ctrl+A", Action::EditorSelectAll));
    groups.push(selection);
    groups
}

pub(super) fn document_menu_key(action: ClientContextMenuAction) -> Option<char> {
    use ClientContextMenuAction as Action;
    Some(match action {
        Action::DocumentFind => 'f',
        Action::EditorUndo => 'z',
        Action::EditorRedo => 'y',
        Action::EditorCut => 'x',
        Action::EditorCopy => 'c',
        Action::EditorPaste => 'v',
        Action::EditorSelectAll => 'a',
        _ => return None,
    })
}

fn footer_start(area: Rect) -> Option<u16> {
    (area.width as usize >= DIFF_FOOTER.len() + 2 && area.height >= 2)
        .then(|| area.right() - 1 - DIFF_FOOTER.len() as u16)
}

pub(super) struct FilePreview {
    standalone: bool,
    title: String,
    origin: Option<BrowserOrigin>,
    body: Body,
    cached: Option<(Palette, Result<(), HostCellSize>, FrameData)>,
}

enum Body {
    Message(String),
    Text(Box<Reader>),
    Image(PreviewImage),
    Animation(preview::animation::Animation),
}

fn is_markdown_path(path: &str) -> bool {
    let path = path
        .rsplit_once(':')
        .filter(|(_, line)| line.parse::<usize>().is_ok())
        .map_or(path, |(name, _)| name);
    let Some(name) = std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
    else {
        return false;
    };
    let extension = name
        .rsplit_once('.')
        .map_or("", |(_, extension)| extension)
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "md" | "markdown" | "mdown" | "mkd" | "mdx"
    )
}

#[derive(Default)]
struct Reader {
    doc: Document,
    read_only_reason: Option<String>,
    path: String,
    embedded: bool,
    editor_tab: bool,
    panel_focused: bool,
    panel_split: bool,
    panel_title_color: Option<ratatui::style::Color>,
    note_title_width: usize,
    note_toolbar: Option<&'static str>,
    detected: Option<&'static highlight::Syntax>,
    language: usize,
    colors: Vec<(Range<usize>, ratatui::style::Color)>,
    diff: Option<Vec<usize>>,
    diff_source: Option<(String, bool)>,
    live_id: live::ViewId,
    numbers: Vec<(Option<usize>, Option<usize>)>,
    digits: usize,
    target_line: Option<std::ops::RangeInclusive<usize>>,
    target_column: Option<usize>,
    // Keep the initial link placement across resizes until the user scrolls.
    link_placement_top: Option<usize>,
    width: u16,
    height: usize,
    starts: Vec<usize>,
    top: usize,
    find: Find,
    popup: Popup,
    return_to: Popup,
    prompt: TextEditor,
    choice: usize,
    drag: Option<Drag>,
    click: Option<(std::time::Instant, usize)>,
    hover: Option<Action>,
    close_after_save: bool,
    panel_file_tab_close: bool,
    confirm_visible: bool,
    column: usize,
    selected: usize,
    goal: Option<usize>,
    markdown: bool,
    live_preview: bool,
    note_line_numbers: bool,
}

impl Reader {
    fn source(path: &str, text: String, start: usize) -> Self {
        let path = path
            .rsplit_once(':')
            .filter(|(_, line)| line.parse::<usize>().is_ok())
            .map_or(path, |(name, _)| name);
        Self::new(path, Document::preview(text, start))
    }

    fn new(path: &str, doc: Document) -> Self {
        let mut reader = Self {
            starts: vec![doc.current.cursor],
            digits: doc.lines.len().to_string().len(),
            doc,
            path: path.into(),
            ..Default::default()
        };
        reader.recolor();
        reader
    }

    fn syntax(&self) -> Option<&'static highlight::Syntax> {
        match self.language {
            0 => self.detected,
            1 => None,
            i => highlight::SYNTAXES.get(i - 2),
        }
    }

    fn recolor(&mut self) {
        self.markdown = self.doc.note || is_markdown_path(&self.path);
        self.detected = if self.markdown {
            None
        } else {
            highlight::detect(&self.path, &self.doc.current.text)
        };
        self.colors = if self.markdown_active() {
            markdown::source_spans(&self.doc.current.text)
        } else {
            highlight::spans(self.syntax(), &self.doc.current.text)
        };
    }

    fn markdown_active(&self) -> bool {
        self.markdown && self.language == 0
    }

    fn inactive_panel_split(&self) -> bool {
        self.embedded && self.panel_split && !self.panel_focused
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
        let mut reader = Self::source(path, text, 0);
        let index = line.saturating_sub(1);
        let start = *reader.doc.lines.get(index)?;
        let end = reader.doc.end(index);
        let target = column.and_then(|n| {
            reader.doc.current.text[start..end]
                .grapheme_indices(true)
                .nth(n.saturating_sub(1))
                .map(|(i, _)| start + i)
        });
        reader.target_line = Some(start..=end);
        reader.target_column = target;
        reader.link_placement_top = Some(0);
        reader.doc.current.position(target.unwrap_or(start), false);
        reader.measure();
        Some(reader)
    }

    fn patch(text: String, palette: &Palette, anchor: usize) -> Self {
        let doc = Document::preview(text, 0);
        let text = &doc.current.text;
        let mut numbers = Vec::new();
        let mut pair = None;
        let mut largest = 1;
        let mut hunks = Vec::new();
        let mut colors = Vec::new();
        let mut pos = 0;
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            if pos <= anchor {
                start = pos;
            }
            let mut number = (None, None);
            if line.starts_with("@@") {
                pair = view::hunk(line);
            } else if let Some((old, new)) = &mut pair {
                if line.starts_with([' ', '-']) {
                    number.0 = Some(*old);
                    largest = largest.max(*old);
                    *old = old.saturating_add(1);
                }
                if line.starts_with([' ', '+']) {
                    number.1 = Some(*new);
                    largest = largest.max(*new);
                    *new = new.saturating_add(1);
                }
            }
            numbers.push(number);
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
        let mut doc = doc;
        doc.current.position(start, false);
        Self {
            doc,
            numbers,
            digits: largest.to_string().len(),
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
            self.doc.current.position(pos, false);
            self.measure();
            self.anchor(pos);
        }
    }

    fn visit_row(&self, start: usize, mut visit: impl FnMut(usize, usize, &str)) -> Option<usize> {
        let mut col = 0;
        for (offset, g) in self.doc.current.text[start..].grapheme_indices(true) {
            if matches!(g, "\n" | "\r\n" | "\r") {
                return Some(start + offset + g.len());
            }
            let cells = if g == "\t" {
                4 - col % 4
            } else {
                g.width().max(1)
            };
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

    fn anchor(&mut self, byte: usize) {
        if self.width == 0 {
            self.starts = vec![byte];
            self.top = 0;
        } else {
            self.top = self.row(byte);
        }
    }

    fn row(&self, pos: usize) -> usize {
        self.starts.partition_point(|&p| p <= pos).saturating_sub(1)
    }

    // Allow the last visual row to reach the middle without adding document rows.
    fn max_top(&self) -> usize {
        self.starts.len().saturating_sub(self.height / 2 + 1)
    }

    fn scroll_thumb(&self) -> Range<usize> {
        let last = self.max_top();
        if last == 0 {
            return 0..0;
        }
        let size = (self.height * self.height / (last + self.height)).max(1);
        let start = self.top.min(last) * (self.height - size) / last;
        start..start + size
    }

    fn scroll(&mut self, area: Rect, lines: isize) {
        if area.is_empty() {
            return;
        }
        let linked_target = self
            .link_placement_top
            .filter(|&top| top == self.top)
            .and(self.target_line.as_ref())
            .map(|line| self.target_column.unwrap_or(*line.start()));
        if linked_target.is_none() {
            self.link_placement_top = None;
        }
        let cursor = self.doc.current.cursor;
        let initial = self.width == 0;
        let resize = self.width != area.width || self.height != usize::from(area.height);
        let keep_cursor = resize
            && self.width != 0
            && (self.top..self.top + self.height).contains(&self.row(cursor));
        if self.height != usize::from(area.height) {
            self.drag = None;
        }
        self.height = usize::from(area.height);
        if self.width != area.width {
            let anchor = self.starts[self.top];
            self.width = area.width;
            self.starts.clear();
            self.starts.push(0);
            let mut pos = 0;
            while let Some(next) = self.visit_row(pos, |_, _, _| {}) {
                self.starts.push(next);
                pos = next;
            }
            self.top = self.row(if initial {
                self.target_column.unwrap_or(anchor)
            } else {
                anchor
            });
            self.drag = None;
        }
        if resize {
            if let Some(target) = linked_target {
                // Fill the initial view at EOF; manual scrolling keeps its existing range.
                self.top = self
                    .row(target)
                    .saturating_sub(self.height / 3)
                    .min(self.starts.len().saturating_sub(self.height));
            } else {
                if keep_cursor {
                    let row = self.row(cursor);
                    self.top = self.top.min(row).max((row + 1).saturating_sub(self.height));
                }
                if !initial {
                    self.top = self.top.min(self.max_top());
                }
            }
        }
        if lines != 0 {
            self.link_placement_top = None;
            self.top = self
                .top
                .saturating_add_signed(lines)
                .min(self.max_top().max(self.top));
        } else if linked_target.is_some() {
            self.link_placement_top = Some(self.top);
        }
    }
}

impl FilePreview {
    pub(super) fn image(&self) -> Option<&PreviewImage> {
        match &self.body {
            Body::Image(image) => Some(image),
            Body::Animation(animation) => Some(animation.image()),
            _ => None,
        }
    }

    pub(super) fn show(&mut self, content: Result<Content, String>) {
        if self.dirty() {
            return;
        }
        self.cached = None;
        self.body = match content {
            Err(message) => Body::Message(message),
            Ok(Content::Text(_)) if self.standalone || preview::is_preview_path(&self.title) => {
                Body::Message("Expected a PNG, JPEG or GIF image".into())
            }
            Ok(Content::Text(text)) => Body::Text(Box::new(Reader::source(&self.title, text, 0))),
            Ok(Content::Animation(animation)) => Body::Animation(animation),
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
        self.compose_in(frame, area, palette, graphics, false);
    }

    pub(super) fn compose_in(
        &mut self,
        frame: &mut FrameData,
        area: Rect,
        palette: &Palette,
        graphics: Result<(), HostCellSize>,
        editor_tab: bool,
    ) {
        if let Body::Text(reader) = &mut self.body {
            if reader.editor_tab != editor_tab {
                reader.editor_tab = editor_tab;
                self.cached = None;
            }
        }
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
                let layout = reader.layout(bounds);
                reader.scroll(layout.body, 0);
                reader.confirm_visible = reader.popup == Popup::Confirm && !layout.panel.is_empty();
            }
            self.cached = Some((
                palette.clone(),
                graphics,
                self.render(bounds, palette, graphics, editor_tab),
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
        editor_tab: bool,
    ) -> FrameData {
        let mut buffer = Buffer::empty(bounds);
        let style = Style::default().fg(palette.text).bg(palette.panel_bg);
        let muted = style.fg(palette.overlay1);
        if let Body::Text(reader) = &self.body {
            if reader.embedded {
                buffer.set_style(bounds, style);
            } else {
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(muted)
                    .style(style)
                    .render(bounds, &mut buffer);
            }
            reader.paint(&mut buffer, bounds, palette, &self.title);
            return FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
        }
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
            .title_bottom(ratatui::text::Line::styled(" Esc ", muted).right_aligned());
        let block = if editor_tab {
            block
        } else {
            block.title(ratatui::text::Line::styled(" ◫ Split ", muted).right_aligned())
        };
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
                (Body::Text(_), _) => unreachable!("text rendered above"),
                (Body::Image(_) | Body::Animation(_), Ok(())) => {}
                (Body::Animation(animation), Err(cell)) => thumbnail::draw(
                    &mut buffer,
                    inner,
                    animation.image(),
                    cell,
                    palette.panel_bg,
                ),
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
            || self
                .last_editor_id()
                .and_then(|id| self.panel_files_preview_by_id(&self.active_endpoint_id, id))
                .is_some_and(|p| p.standalone)
    }

    fn show_link_body(&mut self, title: String, body: Body) {
        if self.document_dirty() {
            return;
        }
        self.replace_preview(FilePreview {
            standalone: true,
            title,
            origin: None,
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
        let body = Self::linked_body(&title, text, line, column);
        self.show_link_body(title, body);
    }

    pub(crate) fn show_link_text_with_display_title(
        &mut self,
        path: &str,
        title: String,
        text: String,
        line: Option<usize>,
        column: Option<usize>,
    ) {
        let body = Self::linked_body(path, text, line, column);
        self.show_link_body(title, body);
    }

    fn linked_body(path: &str, text: String, line: Option<usize>, column: Option<usize>) -> Body {
        Reader::linked(path, text, line, column)
            .map(Box::new)
            .map(Body::Text)
            .unwrap_or_else(|| Body::Message("Line outside available preview".into()))
    }

    /// The connection must also be a native local provider. Direct SSH
    /// sessions share the default endpoint id with local sessions.
    pub(crate) fn show_link_image(&mut self, path: String) {
        if self.document_dirty() {
            return;
        }
        if crate::app::actions::file_link::is_relative(&path) {
            self.show_link_message(path, "Expected an absolute image path".into());
            return;
        }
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

    /// Only the native local browser may use this root-relative loader.
    pub(crate) fn show_workspace_image(&mut self, root: &str, title: DocumentTitle) {
        if self.dock_is_focused()
            && self.active_endpoint_id == ClientEndpointId::Local
            && self.image_placeholder(title.display, title.origin, "Loading…".into())
        {
            self.preview_worker
                .request_workspace(root.into(), title.key.into());
        }
    }

    fn image_placeholder(
        &mut self,
        title: String,
        origin: Option<BrowserOrigin>,
        message: String,
    ) -> bool {
        self.replace_preview(FilePreview {
            standalone: false,
            title,
            origin,
            body: Body::Message(message),
            cached: None,
        })
    }

    pub(crate) fn show_image_status(&mut self, title: DocumentTitle, message: String) {
        if self.dock_is_focused() && !self.document_dirty() {
            self.image_placeholder(title.display, title.origin, message);
        }
    }

    pub(crate) fn show_remote_image(
        &mut self,
        title: DocumentTitle,
        image: super::preview::RemoteImage,
    ) {
        if self.dock_is_focused()
            && self.image_placeholder(title.display, title.origin, "Decoding image…".into())
        {
            self.preview_worker.request_bytes(image);
        }
    }

    /// Remote contents are already in memory. Never resolve an endpoint path locally.
    pub(crate) fn show_remote_text(&mut self, title: DocumentTitle, text: String, line: usize) {
        if !self.dock_is_focused() {
            return;
        }
        let mut reader = Reader::source(&title.key, text, 0);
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
        self.replace_preview(preview);
    }

    pub(crate) fn git_diff_visible(&self) -> bool {
        // Keep the browser's diff watch alive while awaiting a switch decision.
        self.reader_route
            .next
            .as_ref()
            .or(self.file_preview.as_ref())
            .is_some_and(|preview| matches!(&preview.body, Body::Text(r) if r.diff.is_some()))
    }

    pub(crate) fn show_git_diff(
        &mut self,
        title: String,
        text: String,
        preserve: bool,
        source: Option<(String, bool)>,
    ) {
        if preserve && self.document_dirty() {
            return;
        }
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
        let mut reader = Reader::patch(text, &self.config.palette, anchor);
        reader.diff_source = source;
        self.replace_preview(FilePreview {
            standalone: false,
            title,
            origin: None,
            body: Body::Text(Box::new(reader)),
            cached: None,
        });
    }

    pub(super) fn clear_disconnected_image(&mut self) {
        if self.file_preview.as_ref().is_some_and(|p| {
            p.image().is_some()
                || (matches!(&p.body, Body::Message(_)) && preview::is_preview_path(&p.title))
        }) {
            self.clear_file_preview();
        }
    }

    pub(crate) fn preview_deadline(
        &mut self,
        now: std::time::Instant,
        active: bool,
    ) -> Option<std::time::Instant> {
        if self.file_preview.is_none() && self.editor_active() {
            let endpoint = self.active_endpoint_id.clone();
            let visible = active
                && self.overlay.is_none()
                && !self.popup_pending
                && self.popup_terminal_id.is_none()
                && self.endpoint_error.is_none()
                && self.pane_surface.is_some();
            return self
                .visible_editor_ids()
                .into_iter()
                .filter_map(|id| {
                    let p = self.panel_files_preview_by_id_mut(&endpoint, id)?;
                    let Body::Animation(animation) = &mut p.body else {
                        return None;
                    };
                    animation.schedule(now, visible && p.cached.is_some())
                })
                .min();
        }
        let preview = self.file_preview.as_mut()?;
        let Body::Animation(animation) = &mut preview.body else {
            return None;
        };
        let visible = active
            && self.overlay.is_none()
            && !self.popup_pending
            && self.popup_terminal_id.is_none()
            && self.endpoint_error.is_none()
            && self.pane_surface.is_some()
            && preview
                .cached
                .as_ref()
                .is_some_and(|(_, _, frame)| frame.width > 2 && frame.height > 2);
        animation.schedule(now, visible)
    }

    pub(crate) fn tick_preview(&mut self, now: std::time::Instant) -> bool {
        if self.file_preview.is_none() && self.editor_active() {
            let endpoint = self.active_endpoint_id.clone();
            let mut changed = false;
            for id in self.visible_editor_ids() {
                let Some(p) = self.panel_files_preview_by_id_mut(&endpoint, id) else {
                    continue;
                };
                if let Body::Animation(animation) = &mut p.body {
                    if animation.tick(now) {
                        p.cached = None;
                        changed = true;
                    }
                }
            }
            return changed;
        }
        let Some(preview) = &mut self.file_preview else {
            return false;
        };
        let Body::Animation(animation) = &mut preview.body else {
            return false;
        };
        if !animation.tick(now) {
            return false;
        }
        preview.cached = None;
        true
    }

    pub(crate) fn poll_file_preview(&mut self) -> bool {
        if let Some((endpoint, id)) = self.editors.image.clone() {
            if let Some(content) = self.preview_worker.poll() {
                self.editors.image = None;
                self.terminal_link = None;
                if let Some(preview) = self.panel_files_preview_by_id_mut(&endpoint, id) {
                    preview.show(content);
                    return true;
                }
            } else if !self.preview_worker.loading() {
                self.editors.image = None;
            }
            return false;
        }

        let Some(preview) = self
            .reader_route
            .next
            .as_mut()
            .or(self.file_preview.as_mut())
        else {
            return false;
        };
        let Some(content) = self.preview_worker.poll() else {
            return false;
        };
        self.terminal_link = None;
        preview.show(content);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyModifiers, MouseButton};
    use ratatui::style::Color;

    fn numbered_lines(count: usize) -> String {
        (1..=count)
            .map(|line| format!("line {line:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn terminal_link_short_document_shows_all_lines_and_marks_target() {
        let mut reader = Reader::linked("doc.md", numbered_lines(10), Some(9), Some(3)).unwrap();
        let bounds = Rect::new(0, 0, 64, 14);
        let layout = reader.layout(bounds);
        reader.scroll(layout.body, 0);
        assert_eq!(reader.top, 0);
        assert_eq!(reader.starts.len(), 10);
        assert_eq!(reader.doc.line(reader.doc.current.cursor), 8);

        let palette = Palette::catppuccin();
        let mut buf = Buffer::empty(bounds);
        reader.paint(&mut buf, bounds, &palette, "doc.md");
        let row = |y| {
            (0..7)
                .map(|x| buf[(layout.body.x + x, layout.body.y + y)].symbol())
                .collect::<String>()
        };
        assert_eq!(row(0), "line 01");
        assert_eq!(row(9), "line 10");
        assert_eq!(buf[(layout.body.x, layout.body.y + 8)].bg, palette.surface1);
        assert_eq!(buf[(layout.body.x + 2, layout.body.y + 8)].symbol(), "n");
        assert!(buf[(layout.body.x + 2, layout.body.y + 8)]
            .modifier
            .contains(Modifier::REVERSED));
    }

    #[test]
    fn terminal_link_long_document_places_target_with_context_and_fills_end() {
        let area = Rect::new(0, 0, 32, 12);
        for (line, expected_top) in [(1, 0), (30, 25), (60, 48)] {
            let mut reader =
                Reader::linked("long.rs", numbered_lines(60), Some(line), None).unwrap();
            reader.scroll(area, 0);
            assert_eq!(reader.top, expected_top);
            let target_row = reader.row(reader.doc.current.cursor);
            assert_eq!(target_row, line - 1);
            assert!((reader.top..reader.top + reader.height).contains(&target_row));
            if line == 60 {
                assert_eq!(reader.top + reader.height, reader.starts.len());
            }
        }
    }

    #[test]
    fn terminal_link_reflows_wrapped_unicode_target_and_short_resize() {
        let text = format!(
            "{}12345678文界 after\n{}",
            "head\n".repeat(20),
            "tail\n".repeat(20)
        );
        let mut reader = Reader::linked("doc.md", text, Some(21), Some(10)).unwrap();
        let target = reader.target_column.unwrap();
        assert!(reader.doc.current.text[target..].starts_with('界'));
        for area in [
            Rect::new(0, 0, 8, 6),
            Rect::new(0, 0, 12, 6),
            Rect::new(0, 0, 12, 9),
            Rect::new(0, 0, 8, 9),
        ] {
            reader.scroll(area, 0);
            let row = reader.row(target);
            assert_eq!(row - reader.top, usize::from(area.height) / 3);
            assert!(reader.target_line.as_ref().unwrap().contains(&target));
            let mut column = None;
            reader.visit_row(reader.starts[row], |pos, col, _| {
                if pos == target {
                    column = Some(col as u16);
                }
            });
            let mut buf = Buffer::empty(Rect::new(0, 0, area.width, 1));
            reader.draw_row(reader.starts[row], &mut buf, 0, 0, Style::default());
            let column = column.unwrap();
            assert_eq!(buf[(column, 0)].symbol(), "界");
            assert!(buf[(column, 0)].modifier.contains(Modifier::REVERSED));
        }
        reader.scroll(Rect::new(0, 0, 40, 60), 0);
        assert_eq!(reader.top, 0);
        assert!(reader.starts.len() <= reader.height);
    }

    #[test]
    fn terminal_link_manual_wheel_and_scrollbar_survive_resize() {
        let bounds = Rect::new(0, 0, 72, 12);
        for wheel in [true, false] {
            let mut reader = Reader::linked("long.rs", numbered_lines(60), Some(40), None).unwrap();
            let layout = reader.layout(bounds);
            reader.scroll(layout.body, 0);
            let initial = reader.top;
            let event = MouseEvent {
                kind: if wheel {
                    MouseEventKind::ScrollUp
                } else {
                    MouseEventKind::Down(MouseButton::Left)
                },
                column: if wheel { layout.body.x } else { layout.bar.x },
                row: if wheel {
                    layout.body.y
                } else {
                    layout.bar.y + 1
                },
                modifiers: KeyModifiers::empty(),
            };
            let _ = reader.mouse(bounds, event, 10);
            if !wheel {
                let _ = reader.mouse(
                    bounds,
                    MouseEvent {
                        kind: MouseEventKind::Up(MouseButton::Left),
                        column: layout.bar.x,
                        row: layout.bar.y + 1,
                        modifiers: KeyModifiers::empty(),
                    },
                    10,
                );
            }
            assert!(reader.top < initial);
            let anchor = reader.starts[reader.top];
            let resized = Rect::new(0, 0, 50, 15);
            let resized_layout = reader.layout(resized);
            reader.scroll(resized_layout.body, 0);
            assert_eq!(reader.starts[reader.top], anchor);

            reader.scroll(resized_layout.body, 1000);
            assert_eq!(reader.top, reader.max_top());
            assert_eq!(reader.starts.len() - 1 - reader.top, reader.height / 2);
            reader.scroll(resized_layout.body, -1000);
            assert_eq!(reader.top, 0);
        }
    }

    #[test]
    fn terminal_link_anchor_marks_wrapped_unicode_and_preserves_scroll_back() {
        let mut reader =
            Reader::linked("code.rs", "pre\nabc名文\nlast".into(), Some(2), Some(5)).unwrap();
        let area = Rect::new(0, 0, 5, 1);
        reader.scroll(area, 0);
        let start = reader.starts[reader.top];
        assert_eq!(&reader.doc.current.text[start..], "文\nlast");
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
        for (y, &pos) in reader.starts.iter().skip(reader.top).take(2).enumerate() {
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

#[cfg(test)]
mod profile;
