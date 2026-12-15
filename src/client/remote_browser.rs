//! Client-owned remote workspace. File names are opaque endpoint-relative
//! strings. Only the endpoint can turn one into a filesystem path.
use super::shell::{ClientShellInput, ClientShellState};
use crate::app::state::Palette;
use crate::protocol::{
    files::{Data, Item, Query},
    ClientKeyCode as Key, ClientKeyKind, ClientMouseButton, ClientMouseKind, ClientMousePosition,
    ClientPaneInputEvent as Event, ClientShellSnapshot, ClientSurfaceSize, FrameData,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

const INSTANCE: &str = "remote-workspace";
const MAX_ROWS: usize = 8192;

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Mode {
    #[default]
    Files,
    Git,
    Search,
}

#[derive(Debug)]
enum Row {
    File(Item),
    More { path: String, offset: usize },
    Change(String, String),
    Match(String, usize, String),
}

impl Row {
    fn depth(&self) -> usize {
        match self {
            Self::File(item) => item.path.matches('/').count(),
            Self::More { path, .. } if !path.is_empty() => path.matches('/').count() + 1,
            _ => 0,
        }
    }
}

#[derive(Default)]
pub(super) struct RemoteBrowser {
    root: String,
    pinned: bool,
    revision: u64,
    size: Option<ClientSurfaceSize>,
    palette: Option<Palette>,
    summary_revision: Option<u64>,
    files: bool,
    read: bool,
    tools: Option<(bool, bool)>,
    check_tools: bool,
    mode: Mode,
    search: String,
    rows: Vec<Row>,
    selected: usize,
    top: usize,
    pending: Option<Query>,
    reading: bool,
    message: Option<String>,
    preview: Option<(String, String)>,
    clear_preview: bool,
    leave: bool,
    dirty: bool,
}

impl RemoteBrowser {
    pub(super) fn pinned(&self) -> bool {
        self.pinned
    }

    pub(super) fn visible(&self) -> bool {
        self.size.is_some() && self.files
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn set_root(&mut self, root: String) {
        self.root = clean(&root);
        self.dirty = true;
    }

    pub(super) fn reset(&mut self, pinned: bool) {
        self.pinned = pinned;
        self.root.clear();
        self.tools = None;
        self.check_tools = true;
        self.mode = Mode::Files;
        self.search.clear();
        self.reload();
    }

    pub(super) fn error(&mut self, message: String) {
        self.pending = None;
        self.reading = false;
        self.message = Some(clean(&message));
        self.dirty = true;
    }

    fn replace(&mut self, query: Option<Query>) {
        self.revision = self.revision.wrapping_add(1);
        // A replacement can cancel an in-flight tool probe. Probe again
        // after the user's action if no capability result has arrived yet.
        self.check_tools |= self.tools.is_none();
        self.reading = matches!(query, Some(Query::Read { .. }));
        self.pending = query;
        self.preview = None;
        self.clear_preview = true;
        self.message = self.pending.as_ref().map(|_| "Loading…".into());
        self.dirty = true;
    }

    fn reload(&mut self) {
        self.selected = 0;
        self.top = 0;
        self.rows.clear();
        self.replace(match self.mode {
            Mode::Files => Some(Query::List {
                path: String::new(),
                offset: 0,
            }),
            Mode::Git => Some(Query::Git),
            Mode::Search if self.search.is_empty() => None,
            Mode::Search => Some(Query::Search {
                query: self.search.clone(),
            }),
        });
    }

    pub(super) fn next_query(&mut self) -> Option<Query> {
        if !self.visible() {
            return None;
        }
        if let Some(query) = self.pending.take() {
            return Some(query);
        }
        if std::mem::take(&mut self.check_tools) {
            return Some(Query::Tools);
        }
        None
    }

    pub(super) fn receive(&mut self, query: Query, result: Result<Data, String>) {
        if !self.visible() {
            return;
        }
        self.dirty = true;
        if matches!(query, Query::Tools) {
            self.tools = Some(match result {
                Ok(Data::Tools { git, search }) => (git, search),
                _ => (false, false),
            });
            return;
        }
        self.message = None;
        self.reading = false;
        match (query, result) {
            (_, Err(error)) => self.error(error),
            (Query::List { path, offset }, Ok(Data::List { items, more })) => {
                self.insert_page(path, offset, items, more);
            }
            (Query::Read { path }, Ok(Data::Text { lines, truncated })) => {
                let mut title = clean(&path);
                if truncated {
                    title.insert_str(0, "[truncated] ");
                }
                let mut text = lines.join("\n");
                text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
                self.preview = Some((title, text));
            }
            (Query::Git, Ok(Data::Git { changes })) => {
                self.rows = changes
                    .into_iter()
                    .map(|(path, status)| Row::Change(path, status))
                    .collect();
                if self.rows.is_empty() {
                    self.message = Some("No changes".into());
                }
            }
            (Query::Search { query }, Ok(Data::Search { matches, truncated }))
                if query == self.search =>
            {
                self.rows = matches
                    .into_iter()
                    .map(|(path, line, s)| Row::Match(path, line, s))
                    .collect();
                if truncated {
                    self.message = Some("Results truncated".into());
                } else if self.rows.is_empty() {
                    self.message = Some("No matches".into());
                }
            }
            _ => self.error("Unexpected workspace response".into()),
        }
    }

    fn insert_page(&mut self, path: String, offset: usize, items: Vec<Item>, more: bool) {
        if self.rows.len() + items.len() + usize::from(more) > MAX_ROWS {
            self.error("Tree full · collapse a folder".into());
            return;
        }
        let at = if offset != 0 {
            let Some(at) = self.rows.iter().position(
                |row| matches!(row, Row::More{path:p,offset:n} if *p==path && *n==offset),
            ) else {
                return;
            };
            self.rows.remove(at);
            at
        } else if path.is_empty() {
            0
        } else {
            let Some(parent) = self
                .rows
                .iter()
                .position(|row| matches!(row, Row::File(item) if item.dir && item.path==path))
            else {
                return;
            };
            parent + 1
        };
        if items.is_empty() {
            self.message = Some("Empty directory".into());
        }
        let next = offset + items.len();
        let tail = (more && next > offset).then_some(Row::More { path, offset: next });
        self.rows
            .splice(at..at, items.into_iter().map(Row::File).chain(tail));
    }

    fn expanded(&self, index: usize) -> bool {
        self.rows
            .get(index + 1)
            .is_some_and(|child| child.depth() > self.rows[index].depth())
    }

    fn activate(&mut self) {
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        let query = match row {
            Row::More { path, offset } => Query::List {
                path: path.clone(),
                offset: *offset,
            },
            Row::File(item) if item.dir => {
                if self.expanded(self.selected) {
                    let start = self.selected + 1;
                    let count = self.rows[start..]
                        .iter()
                        .take_while(|r| r.depth() > row.depth())
                        .count();
                    self.rows.drain(start..start + count);
                    self.replace(None);
                    return;
                }
                Query::List {
                    path: item.path.clone(),
                    offset: 0,
                }
            }
            Row::File(Item { path, .. }) | Row::Change(path, _) | Row::Match(path, ..)
                if self.read =>
            {
                Query::Read { path: path.clone() }
            }
            _ => return,
        };
        self.replace(Some(query));
    }

    fn page(&self) -> usize {
        usize::from(self.size.map_or(0, |s| s.rows).saturating_sub(3)).max(1)
    }

    fn move_by(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.rows.len().saturating_sub(1));
        self.dirty = true;
    }

    fn toggle_git(&mut self) {
        if self.tools.is_some_and(|(git, _)| git) && self.mode != Mode::Search {
            self.mode = if self.mode == Mode::Git {
                Mode::Files
            } else {
                Mode::Git
            };
            self.reload();
        }
    }

    fn toggle_pin(&mut self) {
        if !self.root.is_empty() || self.pinned {
            self.reset(!self.pinned);
        }
    }

    pub(super) fn refresh(&mut self) {
        self.check_tools = true;
        self.reload();
    }

    fn text(&mut self, text: &str) {
        if self.mode == Mode::Search {
            for c in text.chars().filter(|c| !c.is_control()) {
                if self.search.len() + c.len_utf8() > 1024 {
                    break;
                }
                self.search.push(c);
            }
            self.reload();
        } else {
            match text {
                "g" => self.toggle_git(),
                "r" => self.refresh(),
                "P" | "p" if !self.pinned => self.toggle_pin(),
                "u" if self.pinned => self.toggle_pin(),
                "j" => self.move_by(1),
                "k" => self.move_by(-1),
                _ => {}
            }
        }
    }

    fn click(&mut self, x: u16, y: u16) {
        let Some(size) = self.size else {
            return;
        };
        if y == 0 {
            if x >= size.cols.saturating_sub(3) {
                self.refresh()
            } else {
                self.toggle_git()
            }
        } else if y == 1 && self.mode != Mode::Search {
            self.toggle_pin();
        } else if y + 1 == size.rows {
            if self.message.is_some() {
                self.message = None;
                self.dirty = true;
            } else if x < 10 {
                self.toggle_pin()
            } else {
                self.refresh()
            }
        } else if y >= 2 {
            let index = self.top + usize::from(y - 2);
            if index < self.rows.len() {
                self.selected = index;
                self.dirty = true;
                self.activate();
            }
        }
    }

    pub(super) fn input(&mut self, events: Vec<(String, Event)>) {
        for (id, event) in events {
            if id != INSTANCE || !self.visible() {
                continue;
            }
            match event {
                Event::Key {
                    kind: ClientKeyKind::Release,
                    ..
                } => {}
                Event::Key {
                    code,
                    generated_text,
                    ..
                } => match code {
                    Key::Esc => self.leave = true,
                    Key::Up => self.move_by(-1),
                    Key::Down => self.move_by(1),
                    Key::PageUp => self.move_by(-(self.page() as isize)),
                    Key::PageDown => self.move_by(self.page() as isize),
                    Key::Home => self.move_by(isize::MIN),
                    Key::End => self.move_by(isize::MAX),
                    Key::Enter | Key::Right => self.activate(),
                    Key::Left if self.mode == Mode::Files => {
                        if !self.expanded(self.selected) {
                            if let Some(row) = self.rows.get(self.selected) {
                                if let Some(i) = self.rows[..self.selected]
                                    .iter()
                                    .rposition(|r| r.depth() < row.depth())
                                {
                                    self.selected = i;
                                    self.dirty = true;
                                }
                            }
                        } else {
                            self.activate();
                        }
                    }
                    Key::Backspace if self.mode == Mode::Search => {
                        self.search.pop();
                        self.reload();
                    }
                    Key::Char(c) => self.text(generated_text.as_deref().unwrap_or(&c.to_string())),
                    _ => {}
                },
                Event::TextCommit(s) => self.text(&s),
                Event::Paste(s) if self.mode == Mode::Search => self.text(&s),
                Event::Paste(_) => {}
                Event::Mouse {
                    kind,
                    position,
                    lines,
                    ..
                } => match kind {
                    ClientMouseKind::Down(ClientMouseButton::Left) => {
                        let (ClientMousePosition::Cell { column, row }
                        | ClientMousePosition::Pixels { column, row, .. }) = position;
                        self.click(column, row);
                    }
                    ClientMouseKind::ScrollUp => self.move_by(-isize::try_from(lines).unwrap_or(1)),
                    ClientMouseKind::ScrollDown => {
                        self.move_by(isize::try_from(lines).unwrap_or(1))
                    }
                    _ => {}
                },
            }
        }
    }

    pub(super) fn reconcile(
        &mut self,
        shell: &mut ClientShellState,
        size: (u16, u16),
        [files, read, git, search]: [bool; 4],
        outcome: &mut ClientShellInput,
    ) {
        // Even an older endpoint already provides a usable workspace snapshot.
        shell.set_dock_available(true, outcome);
        shell.set_dock_layout_size(size.0, size.1, outcome);
        let surface = shell.dock_surface_size(size.0, size.1);
        if self.files != files || self.read != read {
            self.files = files;
            self.read = read;
            self.dirty = true;
        }
        if let Some((has_git, has_search)) = self.tools.as_mut() {
            *has_git &= git;
            *has_search &= search;
        }
        let (has_git, has_search) = self.tools.unwrap_or_default();
        shell.set_search_available(files && has_search, outcome);
        let next_mode = if shell.dock_search_selected() {
            Mode::Search
        } else if self.mode == Mode::Git && has_git {
            Mode::Git
        } else {
            Mode::Files
        };
        if next_mode != self.mode {
            self.mode = next_mode;
            self.reload();
        }
        if self.size != surface {
            self.size = surface;
            self.dirty = true;
            if surface.is_none() {
                self.replace(None);
                self.rows.clear();
            }
        }
        let Some(dim) = surface else {
            return;
        };
        // A summary is passive: it must never take terminal input.
        if files {
            shell.ensure_remote_instance(INSTANCE, outcome);
        } else {
            shell.set_dock_instance(None, outcome);
        }
        if std::mem::take(&mut self.leave) {
            shell.exit_remote_dock(outcome);
        }
        if self.reading && !shell.dock_is_focused() {
            self.replace(None);
        }
        if std::mem::take(&mut self.clear_preview) {
            shell.set_file_preview(None);
            outcome.repaint = true;
        }
        if let Some((title, text)) = self.preview.take() {
            shell.show_remote_text(title, text);
            outcome.repaint = true;
        }
        let palette = shell.remote_dock_palette();
        let summary = (!files).then(|| shell.remote_dock_snapshot()).flatten();
        let revision = summary.map(|s| s.revision);
        if !self.dirty
            && !shell.needs_remote_dock_frame()
            && self.palette.as_ref() == Some(palette)
            && self.summary_revision == revision
        {
            return;
        }
        self.summary_revision = revision;
        self.palette = Some(palette.clone());
        self.dirty = false;
        let area = Rect::new(0, 0, dim.cols, dim.rows);
        if !crate::protocol::terminal_host::valid_geometry(dim.cols, dim.rows) {
            shell.set_dock_notice(Some("Resize workspace".into()));
            return;
        }
        let mut buffer = Buffer::empty(area);
        let normal = Style::default().fg(palette.text).bg(palette.panel_bg);
        buffer.set_style(area, normal);
        if files {
            self.draw(&mut buffer, palette, normal);
        } else {
            draw_summary(&mut buffer, palette, normal, summary);
        }
        let frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
        shell.set_remote_dock_frame(Some(frame));
        outcome.repaint = true;
    }

    fn draw(&mut self, buffer: &mut Buffer, palette: &Palette, normal: Style) {
        let area = buffer.area;
        let accent = normal.fg(palette.accent).add_modifier(Modifier::BOLD);
        let muted = normal.fg(palette.overlay1);
        let title = match self.mode {
            Mode::Search => " Search",
            Mode::Git => " Git · Files [g]",
            Mode::Files if self.tools.is_some_and(|t| t.0) => " Files · Git [g]",
            Mode::Files => " Files",
        };
        buffer.set_stringn(
            0,
            0,
            title,
            usize::from(area.width.saturating_sub(3)),
            accent,
        );
        buffer.set_string(area.width - 3, 0, " ↻ ", accent);
        if area.height < 3 {
            return;
        }
        let label = if self.mode == Mode::Search {
            ClientShellState::remote_search_label(&self.search, area.width)
        } else {
            let root = self.root.trim_end_matches(['/', '\\']);
            let root = root
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.root);
            format!(" {}{}", if self.pinned { "Pin · " } else { "" }, root)
        };
        line(
            buffer,
            1,
            &label,
            if self.pinned {
                normal.fg(palette.yellow)
            } else {
                normal
            },
        );
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        let count = self.page();
        self.top = self
            .top
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(count));
        for (y, i) in (2..area.height - 1).zip(self.top..self.rows.len()) {
            let row = &self.rows[i];
            let (label, style) = match row {
                Row::File(item) => {
                    let icon = if !item.dir {
                        " "
                    } else if self.expanded(i) {
                        "▾"
                    } else {
                        "▸"
                    };
                    let name = item.path.rsplit('/').next().unwrap_or_default();
                    (
                        format!(" {icon} {name}"),
                        if item.dir {
                            normal.fg(palette.blue)
                        } else {
                            normal
                        },
                    )
                }
                Row::More { .. } => ("   Load more…".into(), muted),
                Row::Change(path, status) => {
                    (format!(" {status} {path}"), normal.fg(palette.yellow))
                }
                Row::Match(path, n, content) => (format!(" {path}:{n}  {content}"), normal),
            };
            let indent = (2 * row.depth()).min(usize::from(area.width / 2)) as u16;
            let style = if i == self.selected {
                let style = style.bg(palette.active_row_bg).add_modifier(Modifier::BOLD);
                buffer.set_style(Rect::new(0, y, area.width, 1), style);
                style
            } else {
                style
            };
            buffer.set_stringn(
                indent,
                y,
                clean(&label),
                usize::from(area.width - indent),
                style,
            );
        }
        let footer = match (self.mode, self.pinned) {
            (Mode::Search, true) => " unpin     refresh",
            (Mode::Search, false) => " pin       refresh",
            (_, true) => " u unpin   r refresh",
            (_, false) => " p pin     r refresh",
        };
        if let Some(message) = &self.message {
            line(buffer, area.height - 1, message, normal.fg(palette.yellow));
        } else {
            line(buffer, area.height - 1, footer, muted);
        }
    }
}

fn clean(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { '�' } else { c })
        .collect()
}

fn line(buffer: &mut Buffer, y: u16, text: &str, style: Style) {
    buffer.set_stringn(0, y, text, usize::from(buffer.area.width), style);
}

fn draw_summary(
    buffer: &mut Buffer,
    palette: &Palette,
    normal: Style,
    snapshot: Option<&ClientShellSnapshot>,
) {
    line(
        buffer,
        0,
        " Workspace",
        normal.fg(palette.accent).add_modifier(Modifier::BOLD),
    );
    let Some(snapshot) = snapshot else {
        return;
    };
    let Some(workspace) = snapshot.workspaces.iter().find(|w| w.focused) else {
        return;
    };
    line(buffer, 1, &clean(&workspace.label), normal);
    let tabs = snapshot
        .tabs
        .iter()
        .filter(|t| t.workspace_id == workspace.workspace_id);
    for (y, tab) in (3..buffer.area.height).zip(tabs) {
        let prefix = if tab.focused { " ▸ " } else { "   " };
        line(
            buffer,
            y,
            &format!("{prefix}{}", clean(&tab.label)),
            if tab.focused {
                normal.fg(palette.accent)
            } else {
                normal
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser() -> RemoteBrowser {
        RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
            files: true,
            read: true,
            ..Default::default()
        }
    }

    fn file(path: &str, dir: bool) -> Item {
        Item {
            path: path.into(),
            dir,
        }
    }

    #[test]
    fn remote_tree_pagination_preserves_siblings_and_collapses_descendants() {
        let mut b = browser();
        b.insert_page(
            "".into(),
            0,
            vec![file("src", true), file("doc", false)],
            true,
        );
        b.activate();
        let list = b.next_query().unwrap();
        assert_eq!(
            list,
            Query::List {
                path: "src".into(),
                offset: 0
            }
        );
        b.receive(
            list,
            Ok(Data::List {
                items: vec![file("src/a", false)],
                more: true,
            }),
        );
        b.move_by(2);
        b.activate();
        let page = b.next_query().unwrap();
        assert_eq!(
            page,
            Query::List {
                path: "src".into(),
                offset: 1
            }
        );
        b.receive(
            page,
            Ok(Data::List {
                items: vec![file("src/b", false)],
                more: false,
            }),
        );
        b.activate();
        assert_eq!(
            b.next_query(),
            Some(Query::Read {
                path: "src/b".into()
            })
        );
        b.move_by(-2);
        b.activate();
        assert_eq!(b.rows.len(), 3);
        assert!(matches!(&b.rows[1],Row::File(item) if item.path=="doc"));
        assert!(matches!(&b.rows[2],Row::More{offset:2,path} if path.is_empty()));
    }

    #[test]
    fn remote_search_edits_coalesce_and_context_change_clears_results() {
        let mut b = browser();
        b.mode = Mode::Search;
        b.input(vec![
            (INSTANCE.into(), Event::TextCommit("pea".into())),
            (INSTANCE.into(), Event::Paste("k\n".into())),
            ("old".into(), Event::TextCommit("dropped".into())),
        ]);
        let query = b.next_query().unwrap();
        assert_eq!(
            query,
            Query::Search {
                query: "peak".into()
            }
        );
        let sent = b.revision();
        b.receive(
            query,
            Ok(Data::Search {
                matches: vec![("doc".into(), 3, "peak".into())],
                truncated: false,
            }),
        );
        assert_eq!(b.rows.len(), 1);
        b.reset(false);
        assert_ne!(b.revision(), sent);
        assert!(b.rows.is_empty() && b.search.is_empty());
        assert!(matches!(
            b.next_query(),
            Some(Query::List { offset: 0, .. })
        ));
        assert_eq!(b.next_query(), Some(Query::Tools));
    }
}
