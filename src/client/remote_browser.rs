//! Client-owned native workspace for local and SSH sessions. Only explicit
//! local mode may pass a validated image selection to the local reader.
use super::shell::{ClientShellInput, ClientShellState, TextEditor};
use crate::app::state::Palette;
use crate::extension_capabilities::{Capability, Workspace};
use crate::protocol::{
    files::{Data, Item, PathSelection, Query},
    ClientKeyCode as Key, ClientKeyKind, ClientMouseButton, ClientMouseKind, ClientMousePosition,
    ClientPaneInputEvent as Event, ClientShellSnapshot, ClientSurfaceSize, FrameData,
};
use crossterm::event::KeyModifiers;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

mod actions;
mod diff;
mod drag;
mod editor_batch;
pub(super) mod image;
mod local_copy;
mod menu;
mod refresh;
mod search;
mod selection;
mod split;
mod toolbar;
mod transfer;
mod watch;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum TransferAction {
    Download {
        remote: String,
        local: String,
    },
    BatchDownload {
        remote: String,
        root: String,
        relative: String,
        dir: bool,
    },
    Upload {
        directory: String,
        local: String,
    },
    Stage {
        local: String,
    },
    Cancel,
}

const INSTANCE: &str = "remote-workspace";
const PATH_ACTIONS: [&str; 4] = [
    "Copy absolute",
    "Copy relative",
    "Insert absolute",
    "Insert relative",
];
const MAX_ROWS: usize = 8192;

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Mode {
    #[default]
    Files,
    Search,
    Git,
}

struct TabView {
    rows: Vec<Row>,
    selected: usize,
    top: usize,
    panel: bool,
}

#[derive(Debug)]
enum Row {
    File(Item),
    More {
        path: String,
        offset: usize,
    },
    Section(String),
    Change(String, String, bool),
    Group {
        path: String,
        count: usize,
        collapsed: Vec<Row>,
    },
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
    pub(super) local: bool,
    pub(super) copy_token: Option<u64>,
    copy: local_copy::Panel,
    transfers: transfer::Transfers,
    root: String,
    actions: actions::Actions,
    command_pane: Option<String>,
    local_image: Option<String>,
    pub(super) images: bool,
    pub(super) image_chunks: bool,
    pub(super) gif: bool,
    loading_image: Option<image::Loading>,
    image_status: Option<(String, String)>,
    remote_image: Option<(String, super::shell::preview::RemoteImage)>,
    pin_prompt: Option<TextEditor>,
    pin_path: Option<String>,
    git_marks: std::collections::HashMap<String, String>,
    fetch_git: bool,
    diff_supported: bool,
    loading_diff: bool,
    watch: Option<diff::Watch>,
    diff_preview: Option<(String, String, bool)>,
    pub(super) diff_source: Option<(String, bool)>,
    tabs: [Option<TabView>; 3],
    paths: bool,
    menu: Option<menu::Menu>,
    hover: Option<toolbar::Button>,
    path_action: Option<PathSelection>,
    pinned: bool,
    revision: u64,
    size: Option<ClientSurfaceSize>,
    palette: Option<Palette>,
    host_background: Option<crate::terminal_theme::RgbColor>,
    summary_revision: Option<u64>,
    files: bool,
    read: bool,
    tools: Option<(bool, bool)>,
    check_tools: bool,
    mode: Mode,
    search: TextEditor,
    search_options: bool,
    search_literal: bool,
    limited: bool,
    options: [bool; 3],
    match_line: Option<usize>,
    editable_read: bool,
    read_only_reason: Option<String>,
    search_summary: String,
    highlight: Option<regex::Regex>,
    number_width: usize,
    rows: Vec<Row>,
    download_marks: std::collections::HashMap<String, bool>,
    selected: usize,
    top: usize,
    pending: Option<Query>,
    reading: bool,
    message: Option<String>,
    preview: Option<(DocumentTitle, String, usize)>,
    clear_preview: bool,
    last_file_click: Option<(String, std::time::Instant)>,
    pin_clicked: bool,
    editor_batch: Option<editor_batch::Batch>,
    panel_open: bool,
    panel_prepared: bool,
    leave: bool,
    dirty: bool,
    hover_dirty: bool,
    split: split::Split,
    file_drag: Option<drag::FileDrag>,
    selection: selection::Selection,
    empty_folders: std::collections::HashSet<String>,
    tree_version: u64,
    pub(super) watch_supported: bool,
    hidden_tree: Option<TabView>,
    uploads: refresh::Uploads,
}

impl RemoteBrowser {
    pub(super) fn set_local(&mut self, local: bool) {
        if self.local != local {
            self.local = local;
            self.reset(false);
            self.selection = Default::default();
        }
    }

    pub(super) fn set_search_support(&mut self, options: bool, literal: bool) {
        if self.search_options != options || self.search_literal != literal {
            self.tabs[Mode::Search as usize] = None;
            self.search_options = options;
            self.search_literal = literal;
            self.limited &= literal;
            self.options = [false; 3];
            if self.mode == Mode::Search {
                self.reload();
            }
            self.dirty = true;
        }
    }

    pub(super) fn tools_known(&self) -> bool {
        self.tools.is_some()
    }

    pub(super) fn tools_query(&self) -> Query {
        if self.search_literal {
            Query::SearchTools
        } else {
            Query::Tools
        }
    }

    pub(super) fn resume_root(&mut self, pinned: bool, root: String, changed: bool) {
        if let Some(view) = self.hidden_tree.take() {
            if !changed && self.watch_supported && self.root == root && self.mode == Mode::Files {
                self.pinned = pinned;
                self.rows = view.rows;
                self.selected = view.selected;
                self.top = view.top;
                self.restore_marks("", true);
                self.tree_changed();
                self.dirty = true;
                return;
            }
        }
        if changed {
            self.uploads = Default::default();
            self.transfers.invalidate();
            self.fetch_git = false;
            // Preserve search availability while probing the new working directory.
            if let Some((git, _)) = self.tools.as_mut() {
                *git = false;
            }
            if self.mode != Mode::Search {
                self.mode = Mode::Files;
            }
        }
        self.pinned = pinned;
        self.set_root(root);
        self.tabs = Default::default();
        self.git_marks.clear();
        self.defer_marks();
        self.refresh();
    }

    pub(super) fn set_paths_available(&mut self, available: bool) {
        if self.paths != available {
            self.cancel_tree_press();
            self.discard_path_batch();
            self.paths = available;
            self.menu = None;
            self.path_action = None;
            self.dirty = true;
        }
    }

    pub(super) fn take_local_pin_path(&mut self) -> Option<String> {
        self.pin_path.take()
    }

    fn open_pin_prompt(&mut self) {
        if self.local {
            self.pin_prompt = Some(TextEditor::default());
            self.preview = None;
            self.local_image = None;
            self.remote_image = None;
            self.clear_preview = true;
            if self.reading {
                self.replace(None);
                self.pin_prompt = Some(TextEditor::default());
            }
            self.dirty = true;
        }
    }

    fn pin_key(&mut self, code: Key, modifiers: u8, text: Option<String>) {
        self.dirty = true;
        match code {
            Key::Esc => self.pin_prompt = None,
            Key::Enter => {
                let path = self.pin_prompt.take().filter(|p| !p.is_empty());
                if let Some(path) = path {
                    self.replace(None);
                    self.pin_path = Some(path.to_string());
                }
            }
            Key::Char(c) => self.text(text.as_deref().unwrap_or(&c.to_string())),
            Key::Backspace | Key::Delete | Key::Left | Key::Right | Key::Home | Key::End => {
                if let Some(editor) = &mut self.pin_prompt {
                    editor.handle_key(&crate::input::TerminalKey::new(
                        code.to_crossterm(),
                        KeyModifiers::from_bits_truncate(modifiers),
                    ));
                }
            }
            _ => {}
        }
    }

    pub(super) fn take_path_action(&mut self) -> Option<PathSelection> {
        self.path_action.take()
    }

    pub(super) fn path_notice(&mut self, text: &str) {
        self.message = Some(clean(text));
        self.dirty = true;
    }

    fn show_paths(&mut self) {
        if !self.paths {
            self.path_notice("Server lacks path actions");
        } else if !matches!(self.rows.get(self.selected), Some(Row::File(_))) {
            self.path_notice("Select a file or folder");
        } else if self.size.is_none_or(|s| s.rows < 3 || s.cols < 3) {
            self.path_notice("Resize workspace");
        } else {
            self.open_menu(0, 1, true);
        }
    }

    fn choose_path(&mut self, index: usize) {
        self.menu = None;
        self.dirty = true;
        if let Some(Row::File(item)) = self.rows.get(self.selected) {
            if index < PATH_ACTIONS.len() {
                self.path_action = Some(PathSelection {
                    path: item.path.clone(),
                    absolute: index.is_multiple_of(2),
                    insert: index >= 2,
                });
            }
        }
    }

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
        self.menu = None;
        if self.root != root {
            self.selection_root(&root);
            self.transfers.pending_downloads.clear();
            self.transfers.pending_index = 0;
            self.uploads = Default::default();
        }
        self.root = root;
        self.dirty = true;
    }

    pub(super) fn reset(&mut self, pinned: bool) {
        self.hidden_tree = None;
        self.uploads = Default::default();
        self.pinned = pinned;
        self.save_selection();
        self.root.clear();
        self.transfers.invalidate();
        self.tools = None;
        self.limited = false;
        self.options = [false; 3];
        self.tabs = Default::default();
        self.git_marks.clear();
        self.fetch_git = false;
        self.check_tools = true;
        self.mode = Mode::Files;
        self.search.clear();
        self.leave = false;
        self.reload();
    }

    pub(super) fn error(&mut self, message: String) {
        if self.download_error(&message) {
            return;
        }
        if self.uploads.active.is_some() {
            self.receive_upload_refresh(Err(message));
            return;
        }
        if self.watch.is_some() || self.loading_diff {
            self.replace(None);
        }
        if let Some(load) = self.loading_image.take() {
            self.image_status = Some((clean(&load.path), clean(&message)));
        }
        self.pending = None;
        self.reading = false;
        self.message = Some(clean(&message));
        self.dirty = true;
    }

    fn replace(&mut self, query: Option<Query>) {
        self.editor_batch = None;
        self.pin_clicked = false;
        self.last_file_click = None;
        self.cancel_tree_press();
        self.discard_path_batch();
        self.discard_text_drop();
        self.uploads.interrupt();
        self.actions.dismiss();
        self.hover = None;
        self.menu = None;
        self.path_action = None;
        self.pin_prompt = None;
        self.pin_path = None;
        let keep_panel = self.transfers.panel && self.mode == Mode::Files && query.is_some();
        self.transfers.dismiss();
        self.transfers.panel = keep_panel;
        self.revision = self.revision.wrapping_add(1);
        // A replacement can cancel an in-flight tool probe. Probe again
        // after the user's action if no capability result has arrived yet.
        self.check_tools |= self.tools.is_none();
        self.watch = None;
        self.diff_preview = None;
        self.diff_source = None;
        self.loading_diff = matches!(query, Some(Query::Diff { .. }));
        self.reading = self.loading_diff
            || matches!(
                query,
                Some(
                    Query::Read { .. }
                        | Query::Image { .. }
                        | Query::ImageChunk { .. }
                        | Query::GifChunk { .. }
                )
            );
        self.loading_image = None;
        self.image_status = None;
        self.pending = query;
        self.preview = None;
        self.local_image = None;
        self.remote_image = None;
        self.match_line = None;
        self.editable_read = false;
        self.read_only_reason = None;
        self.panel_open = false;
        self.clear_preview = true;
        self.message = self.pending.as_ref().map(|_| "Loading…".into());
        self.dirty = true;
    }

    fn reload(&mut self) {
        if self.mode == Mode::Files {
            self.defer_marks();
            self.empty_folders.clear();
            self.tree_changed();
        } else if self.mode == Mode::Search {
            self.search_summary.clear();
            self.highlight = None;
        }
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
            Mode::Search => Some(self.search_query()),
        });
    }

    pub(super) fn next_query(&mut self) -> Option<Query> {
        if !self.visible() {
            return None;
        }
        if self.mode == Mode::Search && self.tools_known() && std::mem::take(&mut self.check_tools)
        {
            return Some(self.tools_query());
        }
        if let Some(query) = self.pending.take() {
            return Some(query);
        }
        if std::mem::take(&mut self.check_tools) {
            return Some(self.tools_query());
        }
        if self.mode == Mode::Files && std::mem::take(&mut self.fetch_git) {
            return Some(Query::Git);
        }
        self.next_upload_refresh()
    }

    pub(super) fn receive(&mut self, query: Query, result: Result<Data, String>) {
        if let Query::DownloadManifest { paths } = &query {
            self.receive_download(paths, result);
            return;
        }
        if matches!(query, Query::Tools | Query::SearchTools) {
            let (git, rg, literal) = match (query, result) {
                (Query::Tools, Ok(Data::Tools { git, search })) => (git, search, false),
                (
                    Query::SearchTools,
                    Ok(Data::SearchTools {
                        git,
                        search,
                        literal,
                    }),
                ) => (git, search, self.search_literal && literal),
                _ => (false, false, false),
            };
            let capability = Workspace::search_capability(rg, literal);
            let limited = matches!(capability, Capability::Limited(_));
            let changed = self.limited != limited;
            self.limited = limited;
            self.tools = Some((git, rg));
            if !git {
                self.tabs[Mode::Git as usize] = None;
                self.git_marks.clear();
                if self.hover == Some(toolbar::Button::Git) {
                    self.hover = None;
                }
            }
            self.fetch_git = git && self.mode == Mode::Files;
            self.check_tools = false;
            self.dirty = true;
            if changed || !(rg || limited) {
                self.tabs[Mode::Search as usize] = None;
            }
            if changed {
                self.options = [false; 3];
                if self.mode == Mode::Search {
                    self.reload();
                }
            }
            return;
        }
        if !self.visible() {
            return;
        }
        if matches!(
            query,
            Query::Search { .. } | Query::SearchOptions { .. } | Query::SearchLiteral { .. }
        ) && (self.mode != Mode::Search || query != self.search_query())
        {
            return;
        }
        if self.uploads.active.is_some() && matches!(query, Query::List { .. }) {
            self.receive_upload_refresh(result);
            return;
        }
        self.dirty = true;
        self.message = None;
        self.reading = false;
        match (query, result) {
            (Query::Read { path }, Err(error)) => {
                self.match_line = None;
                let mut title = self.document_title(clean(&path));
                let mut message = format!("Read file: {}", clean(&error));
                if let Some(reason) = self.read_only_reason.take() {
                    message.push_str(&format!(". {reason}"));
                }
                title.read_only_reason = Some(message.clone());
                self.error(message);
                if self.editor_batch.is_none() {
                    self.preview = Some((title, String::new(), 1));
                }
            }
            (_, Err(error)) => self.error(error),
            (Query::List { path, offset }, Ok(Data::List { items, more })) => {
                self.insert_page(path, offset, items, more);
            }
            (Query::Image { path }, Ok(Data::Image { base64 })) if self.images && !self.local => {
                self.loading_image = None;
                self.image_status = None;
                self.remote_image = Some((
                    clean(&path),
                    super::shell::preview::RemoteImage::Encoded(base64),
                ));
            }
            (
                Query::ImageChunk { path, offset } | Query::GifChunk { path, offset },
                Ok(Data::ImageChunk {
                    modified,
                    base64,
                    total,
                    offset: received,
                }),
            ) if !self.local
                && (if super::shell::preview::gif_path(&path) {
                    self.gif
                } else {
                    self.image_chunks
                }) =>
            {
                if let Err(error) =
                    self.receive_image_chunk(path, offset, received, total, modified, base64)
                {
                    self.error(error.into());
                }
            }
            (Query::Read { path }, Ok(Data::Text { lines, truncated })) => {
                let line = self.match_line.take();
                if line.is_some_and(|n| n == 0 || n > lines.len()) {
                    self.error(if truncated {
                        "Match beyond truncated preview".into()
                    } else {
                        "Match line no longer present".into()
                    });
                    return;
                }
                let mut key = clean(&path);
                if let Some(n) = line {
                    key.push_str(&format!(":{n}"));
                }
                let mut title = self.document_title(key);
                if truncated {
                    title.key.insert_str(0, "[truncated] ");
                    title.display.insert_str(0, "[truncated] ");
                }
                let mut text = lines.join("\n");
                text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
                let reason = self.read_only_reason.take();
                title.read_only_reason = if truncated {
                    let mut message = String::from("Truncated preview cannot be edited");
                    if let Some(reason) = reason {
                        message.push_str(&format!(". {reason}"));
                    }
                    Some(message)
                } else {
                    reason
                };
                if let Some(reason) = &title.read_only_reason {
                    self.path_notice(&format!("Read only · {reason}"));
                }
                self.preview = Some((title, text, line.unwrap_or(1)));
            }
            (Query::Git, Ok(Data::Git { changes })) => self.update_git(changes),
            (
                Query::Diff { path, staged },
                Ok(Data::Diff {
                    lines,
                    truncated,
                    changes,
                }),
            ) => {
                self.receive_diff(path, staged, lines, truncated, changes);
            }
            (
                Query::Search { .. } | Query::SearchOptions { .. } | Query::SearchLiteral { .. },
                Ok(Data::Search { matches, truncated }),
            ) => {
                self.group_matches(matches, truncated);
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
        if offset == 0 && items.is_empty() {
            self.empty_folders.insert(path.clone());
        } else {
            self.empty_folders.remove(&path);
        }
        let next = offset + items.len();
        let tail = (more && next > offset).then(|| Row::More {
            path: path.clone(),
            offset: next,
        });
        self.rows
            .splice(at..at, items.into_iter().map(Row::File).chain(tail));
        self.restore_marks(&path, more);
        self.tree_changed();
    }

    fn expanded(&self, index: usize) -> bool {
        if matches!(self.rows.get(index), Some(Row::File(item)) if item.dir && self.empty_folders.contains(&item.path))
        {
            return true;
        }
        self.rows
            .get(index + 1)
            .is_some_and(|child| child.depth() > self.rows[index].depth())
    }

    fn activate(&mut self) {
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        let target_line = match row {
            Row::Match(_, n, _) => Some(*n),
            _ => None,
        };
        let query = match row {
            Row::Group { .. } => {
                self.toggle_group();
                return;
            }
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
                    self.empty_folders.remove(&item.path);
                    self.rows.drain(start..start + count);
                    self.tree_changed();
                    self.restore_marks("", true);
                    let panel = self.transfers.panel;
                    self.replace(None);
                    self.transfers.panel = panel;
                    return;
                }
                Query::List {
                    path: item.path.clone(),
                    offset: 0,
                }
            }
            Row::Change(path, _, staged) if self.diff_supported => Query::Diff {
                path: path.clone(),
                staged: *staged,
            },
            Row::File(Item { path, .. }) | Row::Change(path, ..) | Row::Match(path, ..)
                if self.read =>
            {
                let image = super::shell::preview::is_preview_path(path);
                if image && target_line.is_none() && crate::remote_files::valid(path) {
                    let path = path.clone();
                    if self.local {
                        self.replace(None);
                        self.local_image = Some(path);
                    } else if self.images
                        || self.image_chunks
                        || super::shell::preview::gif_path(&path)
                    {
                        self.start_remote_image(path);
                    } else {
                        self.replace(None);
                        self.error("Image preview unsupported".into());
                    }
                    return;
                }
                Query::Read { path: path.clone() }
            }
            _ => return,
        };
        let editable =
            matches!(row, Row::File(_) | Row::Match(..)) && matches!(query, Query::Read { .. });
        self.replace(Some(query));
        self.editable_read = editable;
        self.match_line = target_line;
    }

    fn open_selected_in_panel(&mut self) {
        let Some(Row::File(item)) = self.rows.get(self.selected) else {
            return;
        };
        if item.dir || !self.read {
            return;
        }
        self.activate();
        if self.reading || self.local_image.is_some() {
            self.panel_open = true;
            self.panel_prepared = false;
        }
    }

    pub(super) fn document_root(&self) -> &str {
        &self.root
    }

    pub(super) fn take_editable_read(&mut self, supported: bool) -> bool {
        if !std::mem::take(&mut self.editable_read) {
            return false;
        }
        if !supported {
            self.read_only_reason = Some("Server does not support editing".into());
        }
        supported
    }

    pub(super) fn read_only_fallback(&mut self, path: String, reason: String) {
        self.read_only_reason = Some(clean(&reason));
        self.pending = Some(Query::Read { path });
        self.path_notice("Read only · loading preview");
    }

    pub(super) fn document_position(&mut self, bytes: &[u8]) -> Result<(usize, usize), String> {
        self.reading = false;
        self.message = None;
        self.dirty = true;
        let Some(number) = self.match_line.take() else {
            return Ok((1, 1));
        };
        // Search results carry a logical line. Derive the grapheme column
        // from the complete line, never the shortened display snippet.
        let decoded;
        let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
            let units = bytes[2..].chunks_exact(2).map(|pair| {
                if bytes[0] == 0xff {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            });
            decoded = char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .map_err(|_| "Invalid UTF-16")?;
            decoded.as_str()
        } else {
            std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
                .map_err(|_| "Invalid UTF-8")?
        };
        let line = number
            .checked_sub(1)
            .and_then(|n| text.split('\n').nth(n))
            .ok_or("Match line no longer present")?;
        let column = self
            .highlight
            .as_ref()
            .and_then(|re| re.find(line.trim_end_matches('\r')))
            .map_or(1, |m| line[..m.start()].graphemes(true).count() + 1);
        Ok((number, column))
    }

    pub(super) fn document_saved(&mut self, path: &str) {
        self.dirty = true;
        self.tabs[Mode::Git as usize] = None;
        self.tabs[Mode::Files as usize] = None;
        self.check_tools = true;
        if self.mode == Mode::Git && self.pending.is_none() {
            self.pending = Some(Query::Git);
        }
        if self.mode == Mode::Files {
            let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
            if self.directory_open(parent) {
                let scope = [parent.to_owned()];
                self.invalidate_directories(&scope, &scope);
            }
        }
    }

    fn body(&self, size: ClientSurfaceSize) -> std::ops::Range<u16> {
        if self.mode == Mode::Search {
            let layout = self.search_layout(size.cols, size.rows);
            return layout.start..layout.end;
        }
        let start = if size.rows >= 4 { 2 } else { 1 };
        let end = if let Some(y) = self.divider() {
            y
        } else if self.transfers.editing() {
            size.rows.saturating_sub(self.prompt_height())
        } else {
            let footer = self.has_transfer_bar(size);
            let notice = self.pin_prompt.is_some()
                || (self.message.is_some() && (!footer || size.rows >= 5));
            size.rows
                .saturating_sub(u16::from(footer) + u16::from(notice))
        };
        start..end
    }

    fn has_transfer_bar(&self, size: ClientSurfaceSize) -> bool {
        self.mode == Mode::Files
            && self.transfers.footer()
            && size.rows >= 4
            && !self.transfers.panel_open()
    }

    fn page(&self) -> usize {
        self.size.map_or(1, |s| self.body(s).len().max(1))
    }

    fn move_by(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.rows.len().saturating_sub(1));
        self.dirty = true;
    }

    fn search_available(&self) -> bool {
        self.limited || self.tools.is_some_and(|(_, search)| search)
    }

    fn select_mode(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        // Move completed lists without cloning. An interrupted first request
        // has no list to restore and must be issued again on return.
        let ready = !self.rows.is_empty()
            || match self.mode {
                Mode::Files => self.empty_folders.contains(""),
                Mode::Search => !self.search_summary.is_empty(),
                Mode::Git => false,
            };
        self.tabs[self.mode as usize] = ready.then(|| TabView {
            rows: std::mem::take(&mut self.rows),
            selected: self.selected,
            top: self.top,
            panel: self.mode == Mode::Files && self.transfers.panel,
        });
        self.mode = mode;
        self.split.focus_files();
        if let Some(view) = self.tabs[mode as usize].take() {
            self.rows = view.rows;
            self.selected = view.selected;
            self.top = view.top;
            // Reconcile Git by path and staged flag against current changes.
            self.replace((mode == Mode::Git).then_some(Query::Git));
            self.transfers.panel = view.panel && self.transfers.footer();
        } else {
            self.reload();
        }
    }

    fn toggle_pin(&mut self) {
        if !self.root.is_empty() || self.pinned {
            self.reset(!self.pinned);
        }
    }

    pub(super) fn refresh(&mut self) {
        if self.mode == Mode::Files {
            self.git_marks.clear();
        }
        self.check_tools = true;
        self.reload();
    }

    fn text(&mut self, text: &str) {
        if self.transfers.editing() {
            self.transfers.insert(text);
            self.dirty = true;
            return;
        }
        if self.menu.is_some() {
            self.menu_text(text);
            return;
        }
        if let Some(prompt) = &mut self.pin_prompt {
            if text.len() + prompt.len() <= 4096 && !text.chars().any(char::is_control) {
                self.dirty |= prompt.insert(text);
            }
        } else if self.mode == Mode::Search {
            self.insert_search(text);
        } else {
            match text {
                "A" if self.mode == Mode::Files => self.open_actions(),
                "a" if self.mode == Mode::Files => self.show_paths(),
                "t" => self.transfer_shortcut('t'),
                "m" if self.mode == Mode::Files => self.toggle_download_mark(self.selected),
                "d" => self.transfer_shortcut('d'),
                "u" => self.transfer_shortcut('u'),
                "U" => self.transfer_shortcut('U'),
                "x" => self.transfer_shortcut('x'),
                "P" => self.open_pin_prompt(),
                "c" if self.mode == Mode::Files => self.reload(),
                "q" => self.leave = true,
                " " => self.activate(),
                "j" => self.move_by(1),
                "k" => self.move_by(-1),
                _ => {}
            }
        }
    }

    fn can_mark_downloads(&self) -> bool {
        self.mode == Mode::Files
            && !self.local
            && self.transfers.download
            && self.transfers.manifest
    }

    fn download_selection(&self) -> Vec<Item> {
        if self.can_mark_downloads() && !self.download_marks.is_empty() {
            return self.marked_items();
        }
        match self.rows.get(self.selected) {
            Some(Row::File(item)) => vec![item.clone()],
            _ => Vec::new(),
        }
    }

    fn click_row(&mut self, offset: u16) {
        let index = self.top + usize::from(offset);
        if index < self.rows.len() {
            self.selected = index;
            self.dirty = true;
            self.activate();
        }
    }

    fn click(&mut self, x: u16, y: u16) {
        let Some(size) = self.size else {
            return;
        };
        if self.pin_prompt.is_some()
            || x >= size.cols
            || y >= size.rows
            || !crate::protocol::terminal_host::valid_geometry(size.cols, size.rows)
        {
            return;
        }
        let body = self.body(size);
        if self.menu.is_some() {
            self.menu_click(x, y);
        } else if y == 0 {
            self.toolbar_click(size.cols, x);
        } else if self.mode == Mode::Search {
            self.search_click(size, x, y);
        } else if y == 1
            && size.rows >= 4
            && self.mode == Mode::Files
            && x >= size.cols.saturating_sub(3)
        {
            self.open_menu(x, y, false);
        } else if y == 1 && size.rows >= 4 && !self.pinned {
            self.open_pin_prompt();
        } else if body.contains(&y) {
            let index = self.top + usize::from(y - body.start);
            if self.mode == Mode::Files
                && x == 0
                && matches!(self.rows.get(index), Some(Row::File(_)))
            {
                self.toggle_download_mark(index);
            } else if !self.open_mark(x, y) {
                self.click_row(y - body.start);
            }
        } else if y + 1 == size.rows && self.has_transfer_bar(size) {
            self.transfer_bar_click(x, size.cols);
        } else if y == body.end && !self.transfers.panel_open() {
            self.dirty |= self.message.take().is_some();
        }
    }

    pub(super) fn input(&mut self, events: Vec<(String, Event)>) {
        for (id, mut event) in events {
            if id != INSTANCE || !self.visible() {
                continue;
            }
            if !matches!(
                &event,
                Event::Mouse {
                    kind: ClientMouseKind::Moved,
                    ..
                }
            ) {
                self.discard_text_drop();
            }
            if self.copy.open() {
                self.copy_input(event);
                continue;
            }
            if self.menu.is_some() {
                self.menu_input(event);
                continue;
            }
            self.discard_path_batch();
            if self.tree_gesture(&event) {
                continue;
            }
            if self.route_panel(&mut event) {
                self.transfer_panel_input(event);
                continue;
            }
            if matches!(&event, Event::Mouse { position: ClientMousePosition::Cell {row,..} | ClientMousePosition::Pixels {row,..}, .. }
                if self.draggable_divider() == Some(*row))
            {
                self.toolbar_hover(u16::MAX, u16::MAX);
                continue;
            }
            if self.actions.open() {
                self.action_input(event);
                continue;
            }
            match event {
                Event::Key {
                    kind: ClientKeyKind::Release,
                    ..
                } => {}
                Event::Key {
                    code,
                    modifiers,
                    generated_text,
                    ..
                } if self.transfers.editing() => self.transfer_key(code, modifiers, generated_text),
                Event::Key {
                    code,
                    modifiers,
                    generated_text,
                    ..
                } if self.pin_prompt.is_some() => self.pin_key(code, modifiers, generated_text),
                Event::Key {
                    code,
                    modifiers,
                    generated_text,
                    ..
                } if self.mode == Mode::Search
                    && !matches!(code, Key::Up | Key::Down | Key::PageUp | Key::PageDown) =>
                {
                    self.search_key(&code, modifiers, generated_text.as_deref());
                }
                Event::Key {
                    code: Key::Char('c' | 'C'),
                    modifiers,
                    generated_text,
                    ..
                } if self.mode == Mode::Files
                    && generated_text.as_deref().is_none_or(str::is_empty)
                    && matches!(
                        KeyModifiers::from_bits_truncate(modifiers).difference(KeyModifiers::SHIFT),
                        KeyModifiers::CONTROL | KeyModifiers::SUPER
                    ) =>
                {
                    self.copy_selection_paths();
                }
                Event::Key {
                    code,
                    generated_text,
                    ..
                } => match code {
                    Key::Esc if self.mode == Mode::Files && self.has_selection() => {
                        self.clear_selection();
                    }
                    Key::Esc => self.leave = true,
                    Key::Up => self.move_by(-1),
                    Key::Down => self.move_by(1),
                    Key::PageUp => self.move_by(-(self.page() as isize)),
                    Key::PageDown => self.move_by(self.page() as isize),
                    Key::Home => self.move_by(isize::MIN),
                    Key::End => self.move_by(isize::MAX),
                    Key::Enter => self.activate(),
                    Key::Right
                        if matches!(self.rows.get(self.selected), Some(Row::File(item)) if item.dir)
                            && !self.expanded(self.selected) =>
                    {
                        self.activate()
                    }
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
                    Key::Char(c) => self.text(generated_text.as_deref().unwrap_or(&c.to_string())),
                    _ => {}
                },
                Event::TextCommit(s) => self.text(&s),
                Event::Paste(s) if self.transfers.editing() => self.paste_transfer_path(&s),
                Event::Paste(s) if self.mode == Mode::Search || self.pin_prompt.is_some() => {
                    self.text(&s)
                }
                Event::Paste(text) if self.local => self.local_drop(&text),
                Event::Paste(text) => self.offer_folder_drop(&text),
                event @ Event::Mouse { .. } if self.transfers.editing() => {
                    self.transfer_prompt_mouse(event)
                }
                Event::Mouse { .. } if self.pin_prompt.is_some() => {}
                Event::Mouse {
                    kind,
                    position,
                    lines,
                    ..
                } => match kind {
                    ClientMouseKind::Down(ClientMouseButton::Right) => {
                        let (ClientMousePosition::Cell { column, row }
                        | ClientMousePosition::Pixels { column, row, .. }) = position;
                        self.open_menu(column, row, false);
                    }
                    ClientMouseKind::Moved => {
                        let (ClientMousePosition::Cell { column, row }
                        | ClientMousePosition::Pixels { column, row, .. }) = position;
                        self.toolbar_hover(column, row);
                    }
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

    fn hide_workspace(&mut self) {
        self.replace(None);
        self.hidden_tree = (self.watch_supported
            && self.mode == Mode::Files
            && (!self.rows.is_empty() || self.empty_folders.contains("")))
        .then(|| TabView {
            rows: std::mem::take(&mut self.rows),
            selected: self.selected,
            top: self.top,
            panel: false,
        });
        self.rows.clear();
        self.defer_marks();
        if !self.downloading_batch() && !self.transfers.owned {
            self.stop_batch();
        }
        self.tabs = Default::default();
    }

    pub(super) fn reconcile(
        &mut self,
        shell: &mut ClientShellState,
        size: (u16, u16),
        [files, read, git, search]: [bool; 4],
        outcome: &mut ClientShellInput,
    ) {
        self.selection_context(shell, files);
        self.send_copied_paths(shell);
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
            if *has_git && !git {
                self.git_marks.clear();
                self.hover = None;
                self.dirty = true;
            }
            if *has_search && !search {
                self.hover = None;
                self.dirty = true;
            }
            *has_git &= git;
            *has_search &= search;
        }
        let has_git = files && self.tools.is_some_and(|(git, _)| git);
        let has_search = files && self.search_available();
        self.fetch_git &= has_git;
        shell.set_search_available(has_search, outcome);
        if shell.sync_workspace_search(self.mode == Mode::Search) {
            self.select_mode(Mode::Search);
        } else if (self.mode == Mode::Git && !has_git) || (self.mode == Mode::Search && !has_search)
        {
            self.select_mode(Mode::Files);
        }
        if !has_git {
            self.tabs[Mode::Git as usize] = None;
        }
        if !has_search {
            self.tabs[Mode::Search as usize] = None;
        }
        if self.size != surface || !files || !shell.dock_is_focused() {
            self.dismiss_menu();
            self.cancel_tree_press();
            self.discard_path_batch();
            self.discard_text_drop();
            self.split.cancel_pointer();
        }
        if self.size != surface {
            self.hover = None;
            self.transfers.button_hover = None;
            self.size = surface;
            self.dirty = true;
            if surface.is_none() {
                self.hide_workspace();
            }
        }
        self.drive_copy(shell);
        outcome.repaint |= shell.set_file_drag_count(self.dragged_file_count());
        self.send_text_drop(shell, outcome);
        // A rejected source must not leave a text destination for a later event.
        shell.discard_text_target();
        self.drive_editor_batch(shell, outcome);
        if self.pin_clicked && !self.reading && self.preview.is_none() {
            shell.pin_editor_tab();
            self.pin_clicked = false;
        }
        if self.panel_prepared && !shell.panel_file_pending() {
            self.panel_open = false;
            self.panel_prepared = false;
        }
        if !self.panel_open && self.panel_prepared {
            shell.clear_editor_drop();
            shell.clear_panel_file_pending();
            self.panel_prepared = false;
        }
        if self.panel_open && !self.panel_prepared {
            shell.expect_panel_file_open();
            self.panel_prepared = true;
        }
        let Some(dim) = surface else {
            return;
        };
        // A summary is passive: it must never take terminal input.
        if files {
            shell.ensure_remote_instance(INSTANCE, outcome);
            if self.transfers.take_focus() {
                shell.set_dock_focused(true, outcome);
            }
        } else {
            shell.set_dock_instance(None, outcome);
        }
        if std::mem::take(&mut self.leave) {
            shell.exit_remote_dock(outcome);
        }
        if !shell.dock_is_focused() {
            self.path_action = None;
            self.dirty |= self.actions.open();
            self.actions.dismiss();
            // A passive history panel can stay visible while the pane has focus.
            let keep_panel = self.transfers.panel && !self.transfers.reviewing();
            self.dirty |= self.transfers.editing()
                || self.transfers.reviewing()
                || self.transfers.popup_open()
                || self.transfers.button_hover.is_some();
            self.transfers.dismiss();
            self.transfers.panel = keep_panel;
            self.dirty |= self.pin_prompt.take().is_some();
            self.pin_path = None;
            self.local_image = None;
            self.remote_image = None;
        }
        if (self.reading || self.watch.is_some()) && !shell.dock_is_focused()
            || self.watch.is_some()
                && !shell.git_diff_visible()
                && !matches!(self.diff_preview, Some((_, _, false)))
        {
            self.replace(None);
        }
        if std::mem::take(&mut self.clear_preview)
            && !(self.panel_open || self.panel_prepared)
            && (!shell.link_preview_visible() || shell.dock_is_focused())
        {
            shell.clear_file_preview();
            outcome.repaint = true;
        }
        if let Some(path) = self.local_image.take().filter(|_| self.local) {
            shell.show_workspace_image(&self.root, self.document_title(path));
            outcome.repaint = true;
        }
        if let Some((title, message)) = self
            .image_status
            .take()
            .filter(|_| self.editor_batch.is_none())
        {
            shell.show_image_status(self.document_title(title), message);
            outcome.repaint = true;
        }
        if let Some((title, image)) = self.remote_image.take() {
            shell.show_remote_image(self.document_title(title), image);
            outcome.repaint = true;
        }
        if let Some((title, text, preserve)) = self.diff_preview.take() {
            let source = self.diff_source.take();
            if source.is_some() {
                // The visible reader now owns its refresh, even after browser focus moves.
                self.watch = None;
                self.reading = false;
            }
            shell.show_git_diff(title, text, preserve, source);
            outcome.repaint = true;
        }
        if let Some((title, text, line)) = self.preview.take() {
            if self.panel_open && self.panel_prepared && shell.panel_file_pending() {
                shell.show_remote_file_in_panel(title, text, line, outcome);
                self.panel_open = false;
                self.panel_prepared = false;
            } else {
                shell.show_remote_text(title, text, line);
            }
            outcome.repaint = true;
        }
        let (source, host_background) = shell.remote_dock_theme();
        let summary = (!files).then(|| shell.remote_dock_snapshot()).flatten();
        let revision = summary.map(|s| s.revision);
        if !self.dirty
            && !self.hover_dirty
            && !shell.needs_remote_dock_frame()
            && self.palette.as_ref() == Some(source)
            && self.host_background == host_background
            && self.summary_revision == revision
        {
            return;
        }
        self.summary_revision = revision;
        self.palette = Some(source.clone());
        self.host_background = host_background;
        let palette = &shell.remote_dock_palette();
        self.dirty = false;
        self.hover_dirty = false;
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
            self.actions.frame_ready(dim.cols, dim.rows);
        } else {
            draw_summary(&mut buffer, palette, normal, summary);
        }
        let frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
        shell.set_remote_dock_frame(
            Some(frame),
            self.menu_open() || self.copy.open(),
            self.draggable_divider(),
            self.transfers.editing() || self.copy.open(),
        );
        if (self.paths || self.read) && !self.copy.open() {
            shell.set_dock_file_rows(self.tree_rows());
        }
        outcome.repaint = true;
    }

    fn draw(&mut self, buffer: &mut Buffer, palette: &Palette, normal: Style) {
        if self.copy.open() {
            self.copy.draw(buffer, palette, normal);
            return;
        }
        let area = buffer.area;
        let accent = normal.fg(palette.accent).add_modifier(Modifier::BOLD);
        let muted = normal.fg(palette.overlay1);
        if self.actions.open() {
            self.draw_actions(buffer, palette, normal);
            return;
        }
        if self.transfers.panel_open() && self.divider().is_none() && !self.transfers.editing() {
            self.draw_transfers(buffer, palette, normal);
            return;
        }
        self.draw_toolbar(buffer, palette, normal);
        if self.mode == Mode::Search {
            self.draw_search(buffer, palette, normal);
        }
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        let count = self.page();
        self.top = self
            .top
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(count));
        let body = self.body(ClientSurfaceSize {
            cols: area.width,
            rows: area.height,
        });
        for (y, i) in body.zip(self.top..self.rows.len()) {
            let row = &self.rows[i];
            let style = if i == self.selected {
                let style = normal
                    .bg(palette.active_row_bg)
                    .add_modifier(Modifier::BOLD);
                buffer.set_style(Rect::new(0, y, area.width, 1), style);
                style
            } else {
                normal
            };
            let indent = (2 * row.depth()).min(usize::from(area.width / 2)) as u16;
            let width = usize::from(area.width - indent);
            let dim = style.fg(palette.overlay1);
            let emphasis = style.fg(palette.accent).add_modifier(Modifier::BOLD);
            match row {
                Row::File(item) => {
                    // A fixed selection column keeps the disclosure arrow and
                    // its hit area separate at every nesting depth.
                    let selectable = self.mode == Mode::Files;
                    if selectable {
                        let checked = self.download_marks.get(&item.path) == Some(&item.dir);
                        // Geometric squares avoid emoji fallback for the checked ballot box.
                        let (glyph, color) = if checked {
                            ("■", style.fg(palette.accent))
                        } else {
                            ("□", dim)
                        };
                        buffer.set_string(0, y, glyph, color);
                    }
                    let prefix = 1 + u16::from(selectable);
                    let icon = if !item.dir {
                        " "
                    } else if self.expanded(i) {
                        "▾"
                    } else {
                        "▸"
                    };
                    let mark = self.git_marks.get(&item.path);
                    let available = width
                        .saturating_sub(usize::from(prefix) + if mark.is_some() { 3 } else { 0 });
                    let name = clean(item.path.rsplit('/').next().unwrap_or_default());
                    let name = path_tail(&name, available.saturating_sub(2));
                    let empty = if item.dir && self.empty_folders.contains(&item.path) {
                        " · empty"
                    } else {
                        ""
                    };
                    buffer.set_stringn(
                        indent + prefix,
                        y,
                        format!("{icon} {name}{empty}"),
                        available,
                        if item.dir {
                            style.fg(palette.blue)
                        } else {
                            style
                        },
                    );
                    if let Some(xy) = mark {
                        buffer.set_stringn(
                            area.width - 2,
                            y,
                            clean(xy),
                            2,
                            style.fg(palette.yellow),
                        );
                        if let Some(toolbar::Button::Diff(x, row)) = self.hover {
                            if row == y && self.mark_at(x, y).is_some() {
                                buffer[(x, y)].set_style(
                                    style
                                        .bg(palette.accent)
                                        .fg(palette.accent_foreground())
                                        .add_modifier(Modifier::BOLD),
                                );
                            }
                        }
                    }
                }
                Row::More { .. } => {
                    buffer.set_stringn(indent, y, "   Load more…", width, dim);
                }
                Row::Change(path, status, _) => {
                    let prefix = format!(" {} ", clean(status));
                    let x = prefix.width();
                    buffer.set_stringn(0, y, prefix, width, style.fg(palette.yellow));
                    if x < width {
                        let path = path_tail(&clean(path), width - x);
                        let (dir, name) = path.split_at(path.rfind('/').map_or(0, |i| i + 1));
                        let (x, _) = buffer.set_stringn(x as u16, y, dir, width - x, dim);
                        buffer.set_string(x, y, name, style);
                    }
                }
                Row::Section(label) => line(buffer, y, &clean(label), emphasis),
                Row::Group {
                    path,
                    count,
                    collapsed,
                } => {
                    let icon = if collapsed.is_empty() { "▾" } else { "▸" };
                    let count = count.to_string();
                    let x = width.saturating_sub(count.len());
                    let path = path_tail(&clean(path), x.saturating_sub(3));
                    buffer.set_stringn(0, y, format!("{icon} {path}"), x, emphasis);
                    buffer.set_string(x as u16, y, count, emphasis);
                }
                Row::Match(_, n, content) => {
                    let prefix = format!(" {n:>width$}  ", width = self.number_width);
                    let (x, _) = buffer.set_stringn(0, y, prefix, width, dim);
                    let text = clean(content);
                    buffer.set_string(x, y, &text, style);
                    if let Some(pattern) = &self.highlight {
                        let mut col = x;
                        let mut last = 0;
                        for hit in pattern.find_iter(&text) {
                            col = col.saturating_add(text[last..hit.start()].width() as u16);
                            if col >= area.width {
                                break;
                            }
                            let len = (hit.as_str().width() as u16).min(area.width - col);
                            buffer.set_style(Rect::new(col, y, len, 1), emphasis);
                            col += len;
                            last = hit.end();
                        }
                    }
                }
            }
        }
        if self.mode == Mode::Search {
            return;
        }
        let mut centered_no_pane = false;
        if self.mode == Mode::Files && self.rows.is_empty() && area.height >= 4 {
            let text = if self.empty_folders.contains("") {
                Some("Empty directory")
            } else if self.root.is_empty() && self.message.as_deref() == Some("No active pane") {
                centered_no_pane = true;
                Some("No active pane")
            } else {
                None
            };
            if let Some(text) = text {
                let width = UnicodeWidthStr::width(text).min(area.width as usize) as u16;
                let x = area.x + (area.width - width) / 2;
                let y = area.y + area.height / 2;
                buffer.set_stringn(x, y, text, usize::from(width), muted);
            }
        }
        let bottom = area.height - 1;
        if self.transfers.editing() {
            self.draw_transfer_prompt(buffer, palette, normal);
            return;
        } else if let Some(y) = self.divider() {
            self.draw_split(buffer, y, palette, normal);
            self.draw_file_drag(buffer, palette, normal);
        } else if let Some(prompt) = &self.pin_prompt {
            let prefix = if area.width > 8 { "Pin: " } else { ">" };
            let (text, cursor) = prompt.viewport(area.width - prefix.len() as u16);
            line(buffer, bottom, &format!("{prefix}{text}"), accent);
            let x = prefix.len() as u16 + cursor;
            buffer[(x, bottom)]
                .set_style(normal.bg(palette.accent).fg(palette.accent_foreground()));
        } else {
            let bar = self.has_transfer_bar(ClientSurfaceSize {
                cols: area.width,
                rows: area.height,
            });
            if bar {
                self.draw_transfer_bar(buffer, palette, normal);
            }
            if let Some(message) = self.message.as_ref().filter(|_| !bar || area.height >= 5) {
                if !(centered_no_pane && message == "No active pane") {
                    line(
                        buffer,
                        bottom - u16::from(bar),
                        message,
                        normal.fg(palette.yellow),
                    );
                }
            }
        }
        if let Some(menu) = &self.menu {
            menu.popup.draw(buffer, palette);
        }
    }
}

/// Keep the endpoint's display path separate from the document key used by
/// syntax detection and draft recovery. Never resolve the path on the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BrowserOrigin {
    pub(crate) generation: u64,
    pub(crate) boot: String,
    pub(crate) workspace: String,
    pub(crate) pane: String,
    pub(crate) local: bool,
    pub(crate) root: String,
    pub(crate) path: String,
}

#[derive(Debug, PartialEq)]
pub(crate) struct DocumentTitle {
    pub(crate) key: String,
    pub(crate) display: String,
    pub(crate) read_only_reason: Option<String>,
    pub(crate) origin: Option<BrowserOrigin>,
}

impl RemoteBrowser {
    pub(super) fn document_title(&self, key: String) -> DocumentTitle {
        let root = clean(&self.root);
        let display = if root.is_empty() {
            clean(&key)
        } else if root.starts_with(r"\\") || root.as_bytes().get(1..3) == Some(b":\\") {
            let base = root.trim_end_matches('\\');
            let tail = clean(&key).replace('/', "\\");
            format!("{base}\\{tail}")
        } else {
            format!("{}/{}", root.trim_end_matches('/'), clean(&key))
        };
        let origin = self.document_origin(&key);
        DocumentTitle {
            key,
            display,
            read_only_reason: None,
            origin,
        }
    }
}

#[cfg(test)]
impl From<&str> for DocumentTitle {
    fn from(key: &str) -> Self {
        Self {
            key: key.into(),
            display: key.into(),
            read_only_reason: None,
            origin: None,
        }
    }
}

/// Keep the filename and extension intact as long as the cell budget permits.
pub(crate) fn path_tail(path: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if path.width() <= width {
        return path.to_owned();
    }
    let mut budget = width - 1;
    let mut start = path.len();
    for (index, cluster) in path.grapheme_indices(true).rev() {
        let Some(left) = budget.checked_sub(cluster.width()) else {
            break;
        };
        budget = left;
        start = index;
    }
    format!("…{}", &path[start..])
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
pub(super) fn preview_reply(
    open_error: Option<&str>,
    read: Result<Data, String>,
) -> (DocumentTitle, String, usize) {
    let mut browser = RemoteBrowser {
        size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
        files: true,
        read: true,
        ..Default::default()
    };
    browser.rows.push(Row::File(Item {
        path: "doc".into(),
        dir: false,
    }));
    browser.activate();
    let query = browser.next_query().unwrap();
    assert!(matches!(query, Query::Read { .. }));
    let query = if let Some(reason) = open_error {
        assert!(browser.take_editable_read(true));
        browser.read_only_fallback("doc".into(), reason.into());
        assert!(!browser.take_editable_read(true));
        browser.next_query().unwrap()
    } else {
        assert!(!browser.take_editable_read(false));
        query
    };
    browser.receive(query, read);
    browser.preview.take().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_edit_title_uses_endpoint_paths_without_changing_the_key() {
        let mut b = browser();
        for (root, display) in [
            ("", "src/文.rs"),
            ("/", "/src/文.rs"),
            ("/tmp/a\nb/", "/tmp/a�b/src/文.rs"),
            (r"E:\", r"E:\src\文.rs"),
            (r"\\host\share", r"\\host\share\src\文.rs"),
        ] {
            b.root = root.into();
            let title = b.document_title("src/文.rs".into());
            assert_eq!(title.key, "src/文.rs");
            assert_eq!(title.display, display);
        }
        b.root = "/repo".into();
        for truncated in [false, true] {
            b.match_line = Some(1);
            b.receive(
                Query::Read {
                    path: "[truncated] real.rs".into(),
                },
                Ok(Data::Text {
                    lines: vec!["first".into()],
                    truncated,
                }),
            );
            let (title, _, _) = b.preview.take().unwrap();
            let flag = if truncated { "[truncated] " } else { "" };
            assert_eq!(title.key, format!("{flag}[truncated] real.rs:1"));
            assert_eq!(title.display, format!("{flag}/repo/[truncated] real.rs:1"));
        }
    }

    #[test]
    fn remote_workspace_edit_replacement_drops_pending_read_only_reason() {
        let mut b = browser();
        b.read_only_fallback("first".into(), "Permission denied".into());
        b.rows.push(Row::File(file("second", false)));
        b.activate();
        assert!(b.take_editable_read(true));
        let query = b.next_query().unwrap();
        b.receive(
            query,
            Ok(Data::Text {
                lines: vec!["second".into()],
                truncated: false,
            }),
        );
        let (title, _, _) = b.preview.take().unwrap();
        assert_eq!(title.key, "second");
        assert!(title.read_only_reason.is_none());
    }

    #[test]
    fn remote_workspace_edit_search_position_and_git_read_only() {
        let mut b = browser();
        b.mode = Mode::Search;
        b.highlight = Some(regex::Regex::new("needle").unwrap());
        b.rows.push(Row::Match("doc".into(), 2, "needle".into()));
        b.activate();
        assert!(b.take_editable_read(true));
        let bytes = "first\r\n中e\u{301}🙂needle".as_bytes();
        assert_eq!(b.document_position(bytes).unwrap(), (2, 4));
        b.activate();
        assert!(b.document_position(b"first").is_err());
        b.mode = Mode::Git;
        b.rows[0] = Row::Change("doc".into(), "M".into(), false);
        for supported in [false, true] {
            b.set_diff_support(supported);
            b.activate();
            assert!(!b.take_editable_read(true));
        }
    }

    #[test]
    fn remote_workspace_edit_refreshes_files_and_git_without_closing_reader() {
        for local in [true, false] {
            let mut b = browser();
            b.local = local;
            b.tools = Some((true, true));
            b.rows.push(Row::File(file("doc", false)));
            b.document_saved("doc");
            let query = b.next_query().unwrap();
            assert_eq!(query, Query::Tools);
            b.receive(
                query,
                Ok(Data::Tools {
                    git: true,
                    search: true,
                }),
            );
            assert_eq!(b.next_query(), Some(Query::Git));
            b.receive(
                Query::Git,
                Ok(Data::Git {
                    changes: vec![("doc".into(), " M".into())],
                }),
            );
            assert_eq!(
                b.next_query(),
                Some(Query::List {
                    path: String::new(),
                    offset: 0
                })
            );
            assert!(!b.clear_preview);
        }
    }

    #[test]
    fn remote_workspace_empty_folder_keeps_transfer_controls_and_split_hit_targets() {
        let mut b = browser();
        b.size = Some(ClientSurfaceSize { cols: 30, rows: 24 });
        b.set_transfer_support(true, true);
        b.set_stage_support(true);
        b.set_paths_available(true);
        b.insert_page("".into(), 0, vec![file("empty", true)], false);
        b.insert_page("empty".into(), 0, vec![], false);
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 24));
        let draw = |b: &mut RemoteBrowser, buf: &mut Buffer| {
            buf.reset();
            b.draw(buf, &Palette::catppuccin(), Style::default());
        };
        let row = |buf: &Buffer, y: u16| (0..30).map(|x| buf[(x, y)].symbol()).collect::<String>();
        draw(&mut b, &mut buf);
        assert!(row(&buf, 23).contains("Transfers"));
        assert!(!row(&buf, 23).contains("Paths"));
        let mouse = |kind, column, row| {
            (
                INSTANCE.to_owned(),
                Event::Mouse {
                    kind,
                    position: ClientMousePosition::Cell { column, row },
                    geometry: None,
                    modifiers: 0,
                    lines: 1,
                },
            )
        };
        let click = ClientMouseKind::Down(ClientMouseButton::Left);
        b.input(vec![mouse(click, 2, 23)]);
        let divider = b.divider().expect("split");
        b.input(vec![
            mouse(click, 2, divider),
            mouse(ClientMouseKind::Drag(ClientMouseButton::Left), 2, 9),
        ]);
        assert_eq!(b.divider(), Some(9));
        draw(&mut b, &mut buf);
        assert!(row(&buf, 2).contains("empty"));
        assert!(row(&buf, 9).contains("Transfers"));
        b.input(vec![
            mouse(click, 2, 2),
            mouse(ClientMouseKind::Moved, 10, 23),
        ]);
        assert_eq!(b.transfers.button_hover, Some("Back"));
        b.input(vec![mouse(click, 10, 23)]);
        assert!(!b.transfers.panel_open());
    }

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
    fn remote_workspace_path_choices_preserve_names_and_cancel_on_context_change() {
        let mut b = browser();
        b.insert_page("".into(), 0, vec![file("中文 a'b", false)], true);
        b.text("a");
        assert!(b.menu.is_none());
        b.set_paths_available(true);
        b.text("a");
        b.text("2");
        assert_eq!(
            b.take_path_action(),
            Some(PathSelection {
                path: "中文 a'b".into(),
                absolute: false,
                insert: false,
            })
        );
        b.message = None;
        b.text("a");
        b.click(2, 5); // Insert absolute follows the copy group and its separator.
        assert!(b.take_path_action().is_some_and(|s| s.absolute && s.insert));
        b.move_by(1);
        b.text("a");
        assert!(b.menu.is_none());
        b.move_by(-1);
        b.text("a");
        b.text("4");
        b.reset(false);
        assert!(b.take_path_action().is_none());
    }

    #[test]
    fn remote_workspace_download_marks_follow_tree_and_clear_on_root_change() {
        let mut b = browser();
        b.set_transfer_support(true, true);
        b.transfers.manifest = true;
        b.insert_page(
            String::new(),
            0,
            vec![file("dir", true), file("other", false)],
            false,
        );
        b.insert_page("dir".into(), 0, vec![file("dir/a", false)], false);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 30, 12));
        b.draw(&mut buffer, &Palette::catppuccin(), Style::default());
        assert_eq!(buffer[(0, 2)].symbol(), "□");
        assert_eq!(buffer[(1, 2)].symbol(), " ");
        assert_eq!(buffer[(2, 2)].symbol(), "▾");
        assert_eq!(buffer[(0, 3)].symbol(), "□");
        b.click(0, 3);
        assert!(b.pending.is_none());
        b.move_by(1);
        b.text("m");
        assert_eq!(
            b.download_selection(),
            vec![file("dir/a", false), file("other", false)]
        );
        b.selected = 0;
        b.activate();
        assert_eq!(b.download_selection(), vec![file("other", false)]);
        b.set_root("/changed".into());
        assert!(b.download_marks.is_empty());
    }

    #[test]
    fn remote_workspace_context_menu_targets_clicked_item_and_rejects_replaced_rows() {
        let mut b = browser();
        b.set_paths_available(true);
        b.insert_page(
            String::new(),
            0,
            vec![file("a", false), file("b", true)],
            false,
        );
        let right_click = || {
            (
                INSTANCE.to_owned(),
                Event::Mouse {
                    kind: ClientMouseKind::Down(ClientMouseButton::Right),
                    position: ClientMousePosition::Cell { column: 29, row: 3 },
                    geometry: None,
                    modifiers: 0,
                    lines: 1,
                },
            )
        };
        b.input(vec![right_click()]);
        assert!(b.menu_open());
        assert!(b.pending.is_none());
        b.click(28, 4);
        assert_eq!(b.take_path_action().expect("copy").path, "b");
        b.input(vec![right_click()]);
        b.rows.swap(0, 1);
        b.click(28, 4);
        assert!(!b.menu_open());
        assert!(b.take_path_action().is_none());
        b.input(vec![right_click()]);
        b.click(0, 2);
        assert!(!b.menu_open());
        assert!(b.pending.is_none());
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
    fn remote_search_tabs_keep_independent_lists_marks_and_background_transfers() {
        let mut b = browser();
        b.tools = Some((true, true));
        b.set_search_support(true, false);
        b.set_transfer_support(true, true);
        b.transfers.manifest = true;
        b.insert_page(
            String::new(),
            0,
            vec![file("one", false), file("two", false)],
            false,
        );
        b.click(0, 3);
        b.top = 1;
        b.text("t");
        let transfer = TransferAction::Download {
            remote: "one".into(),
            local: "/tmp/one".into(),
        };
        b.begin_transfer(transfer.clone());
        b.transfers.queue.push_back(transfer.clone());

        // A tab click and the first paste may arrive in the same input batch.
        b.input(vec![
            (
                INSTANCE.into(),
                Event::Mouse {
                    kind: ClientMouseKind::Down(ClientMouseButton::Left),
                    position: ClientMousePosition::Cell { column: 10, row: 0 },
                    geometry: None,
                    modifiers: 0,
                    lines: 1,
                },
            ),
            (INSTANCE.into(), Event::Paste("needle".into())),
        ]);
        assert!(b.mode == Mode::Search && !b.transfers.panel);
        b.click(19, 5);
        let query = b.next_query().unwrap();
        assert!(
            matches!(&query, Query::SearchOptions { query, case_sensitive: true, .. } if query == "needle")
        );
        b.receive(
            query,
            Ok(Data::Search {
                matches: vec![("one".into(), 3, "needle".into())],
                truncated: false,
            }),
        );
        b.top = 1;
        b.click(19, 0);
        assert_eq!(b.next_query(), Some(Query::Git));
        let changes = vec![("two".into(), "AM".into())];
        b.update_git(changes.clone());
        b.selected = 3;
        b.top = 2;
        b.click(2, 0);
        assert!(b.mode == Mode::Files && b.transfers.panel);
        assert_eq!((b.selected, b.top), (1, 1));
        assert_eq!(b.download_selection(), vec![file("two", false)]);
        assert_eq!(b.transfers.current.as_ref(), Some(&transfer));
        assert_eq!(b.transfers.queue.front(), Some(&transfer));

        b.click(10, 0);
        assert_eq!((b.selected, b.top), (1, 1));
        assert_eq!(b.search.as_str(), "needle");
        assert_eq!(b.options, [true, false, false]);
        b.click(1, 7);
        assert_eq!(b.next_query(), Some(Query::Read { path: "one".into() }));
        assert_eq!(b.match_line, Some(3));
        b.click(19, 0);
        assert_eq!(b.next_query(), Some(Query::Git));
        b.update_git(changes);
        assert_eq!((b.selected, b.top), (3, 2));
        b.resume_root(false, "/plain".into(), true);
        assert!(b.mode == Mode::Files && b.download_marks.is_empty());
        b.click(10, 0);
        assert!(b.rows.is_empty() && b.match_line.is_none());
        assert_eq!(b.search.as_str(), "needle");
    }

    #[test]
    fn remote_search_tabs_retry_interrupted_queries_and_ignore_late_replies() {
        let mut b = browser();
        b.tools = Some((false, true));
        b.click(10, 0);
        b.text("old");
        let query = b.next_query().unwrap();
        let revision = b.revision();
        b.click(2, 0);
        assert_ne!(revision, b.revision());
        b.receive(
            query.clone(),
            Ok(Data::Search {
                matches: vec![("stale".into(), 1, "old".into())],
                truncated: false,
            }),
        );
        assert!(b.mode == Mode::Files && b.rows.is_empty());
        b.click(10, 0);
        assert_eq!(b.next_query(), Some(query));
    }

    #[test]
    fn remote_search_resized_headers_keep_mouse_targets_out_of_the_editor() {
        let mut b = browser();
        b.mode = Mode::Search;
        b.set_search_support(true, true);
        b.root = "/tmp/项目目录带有很长的名字".into();
        let palette = Palette::catppuccin();
        for cols in [4, 6, 9, 17, 18, 29, 30, 56] {
            for rows in [2, 3, 4, 5, 6, 7, 8, 9, 12, 6] {
                b.size = Some(ClientSurfaceSize { cols, rows });
                let mut buf = Buffer::empty(Rect::new(0, 0, cols, rows));
                b.draw(&mut buf, &palette, Style::default());
                if rows >= 7 {
                    assert_eq!(buf[(0, 2)].symbol(), "╭");
                    assert_eq!(buf[(cols - 1, 2)].symbol(), "╮");
                    assert_eq!(buf[(0, 3)].symbol(), "│");
                    assert_eq!(buf[(cols - 1, 3)].symbol(), "│");
                    assert_eq!(buf[(0, 4)].symbol(), "╰");
                    assert_eq!(buf[(cols - 1, 4)].symbol(), "╯");
                    for x in 1..cols - 1 {
                        assert_eq!(buf[(x, 2)].symbol(), "─");
                        assert_eq!(buf[(x, 4)].symbol(), "─");
                    }
                }
                if cols < 6 || rows < 4 {
                    continue;
                }
                let y = if rows >= 7 { 5 } else { 2 };
                let mut previous = None;
                for (i, label) in ["Aa", "ab", ".*"].iter().enumerate() {
                    let x = (0..cols - 1)
                        .find(|&x| {
                            format!("{}{}", buf[(x, y)].symbol(), buf[(x + 1, y)].symbol())
                                == *label
                        })
                        .expect("visible option");
                    if let Some(prev) = previous {
                        assert!(x >= prev + 2);
                    }
                    previous = Some(x);
                    b.toolbar_hover(x, y);
                    assert_eq!(b.hover, Some(toolbar::Button::SearchOption(i)));
                    b.click(x + 1, y);
                    assert_eq!(b.options, std::array::from_fn(|n| n == i));
                    b.click(x, y);
                    let field = if rows >= 7 { 3 } else { 1 };
                    b.toolbar_hover(x, field);
                    assert!(b.hover.is_none());
                    b.click(x, field);
                    assert_eq!(b.options, [false; 3]);
                }
                assert_eq!(
                    (0..cols)
                        .filter(|&x| buf[(x, y)].modifier.contains(Modifier::UNDERLINED))
                        .count(),
                    2
                );
            }
        }
    }

    #[test]
    fn remote_search_placeholder_and_unicode_cursor_follow_the_viewport() {
        let mut b = browser();
        b.mode = Mode::Search;
        b.root = "/tmp".into();
        b.set_search_support(true, true);
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 12));
        let palette = Palette::catppuccin();
        let row = |buf: &Buffer, y: u16| (0..30).map(|x| buf[(x, y)].symbol()).collect::<String>();
        b.draw(&mut buf, &palette, Style::default());
        assert!(row(&buf, 1).starts_with("/tmp"));
        assert!(row(&buf, 3).contains("Search..."));
        assert!((6..12).all(|y| row(&buf, y).trim().is_empty()));
        b.text("中文abc");
        b.click(6, 3);
        // Neither border should move the caret back to the start.
        b.click(1, 2);
        b.click(1, 4);
        b.text("X");
        assert_eq!(b.search.as_str(), "中X文abc");
        b.receive(
            b.search_query(),
            Ok(Data::Search {
                matches: vec![("path".into(), 1, "abc".into())],
                truncated: false,
            }),
        );
        buf.reset();
        b.draw(&mut buf, &palette, Style::default());
        assert!(!row(&buf, 3).contains("Search..."));
        assert!(row(&buf, 6).starts_with('1'));
        assert_eq!(buf[(7, 3)].symbol(), "文");
        assert_eq!(buf[(7, 3)].bg, palette.accent);
        b.size = Some(ClientSurfaceSize { cols: 30, rows: 6 });
        b.click(6, 1);
        b.text("Y");
        assert_eq!(b.search.as_str(), "中YX文abc");
    }

    #[test]
    fn remote_search_clear_preserves_modes_and_rejects_previous_results() {
        let mut b = browser();
        b.mode = Mode::Search;
        b.set_search_support(true, false);
        b.click(19, 5);
        b.text("needle");
        let old = b.search_query();
        b.toolbar_hover(1, 5);
        assert_eq!(b.hover, Some(toolbar::Button::ClearSearch));
        b.click(1, 5);
        b.receive(
            old,
            Ok(Data::Search {
                matches: vec![("foo.rs".into(), 3, "needle".into())],
                truncated: false,
            }),
        );
        assert!(b.search.is_empty() && b.rows.is_empty() && b.message.is_none());
        assert_eq!(b.options, [true, false, false]);
        // Clearing cancels the search but keeps the outstanding capability probe.
        assert_eq!(b.next_query(), Some(Query::Tools));
        assert!(b.next_query().is_none());
    }

    #[test]
    fn remote_search_hidden_probe_preserves_query_and_limits_options() {
        let mut b = browser();
        let size = b.size.take();
        b.set_search_support(true, true);
        assert_eq!(b.tools_query(), Query::SearchTools);
        let tools = |search, literal| {
            Ok(Data::SearchTools {
                git: false,
                search,
                literal,
            })
        };
        b.receive(Query::SearchTools, tools(false, true));
        assert!(b.tools_known() && b.limited && b.next_query().is_none());
        b.mode = Mode::Search;
        b.root = r"E:\tmp".into();
        for rows in [7, 8, 9] {
            b.size = Some(ClientSurfaceSize { cols: 30, rows });
            let mut buf = Buffer::empty(Rect::new(0, 0, 30, rows));
            b.search_summary = "No matches".into();
            b.draw(&mut buf, &Palette::catppuccin(), Style::default());
            let row = |y: u16| (0..30).map(|x| buf[(x, y)].symbol()).collect::<String>();
            assert_eq!(row(1).trim(), r"E:\tmp");
            assert!(row(if rows == 9 { 8 } else { 5 }).contains("no rg"));
            assert_eq!(row(6).trim(), "No matches");
        }
        b.size = size;
        b.text("中文");
        b.search_key(&Key::Char('r'), KeyModifiers::CONTROL.bits(), None);
        b.resume_root(false, "/workspace".into(), false);
        assert_eq!(b.next_query(), Some(Query::SearchTools));
        b.receive(Query::SearchTools, tools(false, true));
        assert_eq!(
            b.next_query(),
            Some(Query::SearchLiteral {
                query: "中文".to_owned()
            })
        );
        b.receive(Query::SearchTools, tools(true, false));
        for key in ['t', 'w', 'r'] {
            b.search_key(&Key::Char(key), KeyModifiers::CONTROL.bits(), None);
        }
        b.search_key(&Key::Left, 0, None);
        b.text("A");
        assert_eq!(
            b.next_query(),
            Some(Query::SearchOptions {
                query: "中A文".into(),
                case_sensitive: true,
                whole_word: true,
                regex: true,
            })
        );
        b.search_key(&Key::Char('a'), KeyModifiers::CONTROL.bits(), None);
        b.text("B");
        assert_eq!(b.search.as_str(), "B");
        b.receive(Query::SearchTools, tools(false, false));
        assert!(!b.limited);
        assert_eq!(b.tools, Some((false, false)));
    }

    #[test]
    fn remote_search_group_click_and_preview_do_not_substitute_a_truncated_line() {
        let mut b = browser();
        b.mode = Mode::Search;
        b.group_matches(
            vec![
                ("a".into(), 3, "one".into()),
                ("b".into(), 2, "two".into()),
                ("a".into(), 4, "another".into()),
            ],
            false,
        );
        b.click(1, 7);
        assert_eq!(b.rows.len(), 3);
        b.click(1, 7);
        assert_eq!(b.rows.len(), 5);
        b.click(1, 8);
        let read = b.next_query().unwrap();
        assert_eq!(read, Query::Read { path: "a".into() });
        b.receive(
            read,
            Ok(Data::Text {
                lines: vec!["a".into()],
                truncated: true,
            }),
        );
        assert!(b.preview.is_none());
        assert!(b.message.as_ref().unwrap().contains("truncated"));
        b.activate();
        let read = b.next_query().unwrap();
        b.receive(
            read,
            Ok(Data::Text {
                lines: vec!["a".into(), "b".into(), "one".into()],
                truncated: false,
            }),
        );
        assert_eq!(b.preview, Some(("a:3".into(), "a\nb\none".into(), 3)));
    }

    #[test]
    fn remote_workspace_local_images_and_custom_pins_require_local_mode() {
        let mut b = browser();
        b.insert_page("".into(), 0, vec![file("a.PNG", false)], false);
        b.activate();
        assert!(b.local_image.is_none());
        assert!(b.message.as_deref().unwrap().contains("unsupported"));
        b.images = true;
        b.activate();
        let query = b.next_query().unwrap();
        assert_eq!(
            query,
            Query::Image {
                path: "a.PNG".into()
            }
        );
        b.receive(
            query,
            Ok(Data::Image {
                base64: "test".into(),
            }),
        );
        assert_eq!(b.remote_image.as_ref().unwrap().0, "a.PNG");
        b.replace(None);
        assert!(b.remote_image.is_none());
        b.text("P");
        assert!(b.pin_prompt.is_none());
        b.set_local(true);
        b.insert_page("".into(), 0, vec![file("a.PNG", false)], false);
        b.activate();
        assert_eq!(b.local_image.as_deref(), Some("a.PNG"));
        b.text("P");
        b.text("测试 dir");
        b.pin_key(Key::Enter, 0, None);
        assert_eq!(b.take_local_pin_path().as_deref(), Some("测试 dir"));
        b.text("P");
        b.pin_key(Key::Esc, 0, None);
        assert!(b.pin_prompt.is_none() && b.take_local_pin_path().is_none());
    }

    #[test]
    fn remote_workspace_git_projects_both_columns_and_skips_untracked_in_staged() {
        let mut b = browser();
        b.mode = Mode::Git;
        b.receive(
            Query::Git,
            Ok(Data::Git {
                changes: vec![("both".into(), "AM".into()), ("new".into(), "??".into())],
            }),
        );
        assert!(matches!(&b.rows[0], Row::Section(s) if s == "Staged (1)"));
        assert!(matches!(&b.rows[1], Row::Change(p, mark, _) if p == "both" && mark == "A"));
        assert!(matches!(&b.rows[2], Row::Section(s) if s == "Changes (2)"));
        assert!(matches!(&b.rows[3], Row::Change(p, mark, _) if p == "both" && mark == "M"));
        assert!(matches!(&b.rows[4], Row::Change(p, mark, _) if p == "new" && mark == "?"));
    }

    #[test]
    fn remote_workspace_diff_tracks_group_and_stops_after_replacement() {
        use std::time::{Duration, Instant};

        let mut b = browser();
        b.mode = Mode::Git;
        b.set_diff_support(true);
        let changes = vec![("both".into(), "MM".into())];
        b.update_git(changes.clone());
        for (index, staged) in [(1, true), (3, false)] {
            b.selected = index;
            b.activate();
            let query = b.next_query().unwrap();
            assert_eq!(
                query,
                Query::Diff {
                    path: "both".into(),
                    staged
                }
            );
            let reply = |value: &str| {
                Ok(Data::Diff {
                    lines: vec![value.into()],
                    truncated: false,
                    changes: changes.clone(),
                })
            };
            b.receive(query.clone(), reply("+first"));
            assert!(!b.diff_preview.take().unwrap().2);
            let later = Instant::now() + Duration::from_secs(2);
            assert_eq!(b.diff_refresh(later), Some(query.clone()));
            b.receive(query.clone(), reply("+first"));
            assert!(b.diff_preview.is_none());
            b.receive(query.clone(), reply("+second"));
            assert!(b.diff_preview.take().unwrap().2);
            assert_eq!(b.selected, index);
            b.receive(
                query,
                Ok(Data::Diff {
                    lines: vec![],
                    truncated: false,
                    changes: vec![],
                }),
            );
            assert!(b.clear_preview && !b.diff_due(later));
            b.update_git(changes.clone());
        }
        b.set_diff_support(false);
        b.selected = 1;
        b.activate();
        assert!(matches!(b.next_query(), Some(Query::Read { .. })));
    }

    #[cfg(unix)]
    #[test]
    fn remote_workspace_transfer_drop_into_upload_prompt_requires_one_confirmed_path() {
        let mut b = browser();
        b.set_root("/work".into());
        b.set_transfer_support(true, true);
        for (event, expected) in [
            (
                Event::Paste("/tmp/tmp/print.html ".into()),
                "/tmp/tmp/print.html",
            ),
            (Event::Paste("'/tmp/a b' ".into()), "/tmp/a b"),
            (Event::Paste(r"/tmp/a\ b ".into()), "/tmp/a b"),
            (Event::Paste("/tmp/a'b'".into()), "/tmp/a'b'"),
            (Event::Paste(r"/tmp/a\b".into()), r"/tmp/a\b"),
            (Event::Paste("/tmp/原 文件".into()), "/tmp/原 文件"),
            (Event::TextCommit("/tmp/name ".into()), "/tmp/name "),
        ] {
            b.text("U");
            b.input(vec![(INSTANCE.into(), event)]);
            assert!(b.take_transfer_action().is_none());
            b.transfer_key(Key::Enter, 0, None);
            assert_eq!(
                b.take_transfer_action(),
                Some(TransferAction::Upload {
                    directory: String::new(),
                    local: expected.into(),
                })
            );
        }
        b.text("U");
        b.input(vec![(
            INSTANCE.into(),
            Event::Paste("/tmp/a /tmp/b ".into()),
        )]);
        assert!(b.transfers.reviewing() && !b.transfers.editing());
        assert!(b.take_transfer_action().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn remote_workspace_transfer_confirmation_requires_current_root_and_absolute_path() {
        let mut b = browser();
        b.set_root("/work".into());
        b.insert_page(
            "".into(),
            0,
            vec![file("a.bin", false), file("doc", true)],
            false,
        );
        b.text("d");
        assert!(!b.transfers.editing());
        b.set_transfer_support(true, true);
        b.text("d");
        b.text("relative");
        b.transfer_key(Key::Enter, 0, None);
        assert!(b.transfers.editing() && b.take_transfer_action().is_none());
        b.transfer_key(Key::Esc, 0, None);
        b.text("d");
        b.text("/tmp/新 文件");
        b.transfer_key(Key::Enter, 0, None);
        assert_eq!(
            b.take_transfer_action(),
            Some(TransferAction::Download {
                remote: "a.bin".into(),
                local: "/tmp/新 文件".into(),
            })
        );
        b.move_by(1);
        b.text("u");
        b.text("/tmp/source");
        b.transfer_key(Key::Enter, 0, None);
        assert_eq!(
            b.take_transfer_action(),
            Some(TransferAction::Upload {
                directory: "doc".into(),
                local: "/tmp/source".into(),
            })
        );
        b.text("U");
        b.text("/tmp/stale");
        b.reset(false);
        assert!(b.take_transfer_action().is_none() && !b.transfers.editing());
        b.set_transfer_status(Some("25%".into()));
        b.text("x");
        assert_eq!(b.take_transfer_action(), Some(TransferAction::Cancel));
    }

    #[test]
    fn remote_search_delayed_cwd_keeps_editor_and_retires_old_results() {
        let mut b = browser();
        b.mode = Mode::Search;
        b.tools = Some((true, true));
        b.text("Remo");
        let old = b.next_query().unwrap();
        b.receive(
            old,
            Ok(Data::Search {
                matches: vec![("old".into(), 1, "RemoteDemo".into())],
                truncated: false,
            }),
        );
        assert!(!b.rows.is_empty());
        let revision = b.revision();
        b.resume_root(false, String::new(), true);
        assert!(b.rows.is_empty() && b.tools_known());
        assert_ne!(revision, b.revision());
        b.text("teDemo");
        b.resume_root(false, "/new".into(), true);
        assert_eq!(b.next_query(), Some(Query::Tools));
        assert_eq!(
            b.next_query(),
            Some(Query::Search {
                query: "RemoteDemo".into()
            })
        );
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
        assert_eq!(b.rows.len(), 2);
        assert!(matches!(&b.rows[0], Row::Group { path, count: 1, .. } if path == "doc"));
        assert!(matches!(&b.rows[1], Row::Match(path, 3, text) if path == "doc" && text == "peak"));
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
