//! Client-local presentation and input for the notes panel.
//!
//! The sync layer owns persistence, reply handling and per-scope documents.
//! This module only renders `Panel.ui` and routes focused panel input into
//! those documents or the shared document editor.
use super::super::file_preview::{FilePreview, Intent};
use super::super::render::{render_native_context_menu, NativeContextMenuRow};
use super::super::{ClientShellInput, ClientShellState};
use crate::app::state::Palette;
use crate::client::endpoint::ClientEndpointId;
use crate::protocol::files::notes::{Command, Scope};
use crate::protocol::{CellData, FrameData};
use crate::raw_input::RawInputEvent;
use crossterm::event::{
    KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph, Widget, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

mod groups;
mod split;
mod tree;

use groups::{Groups, TabGroup, TabId};
use split::{compute_geometry, DropPreview, Geometry};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ScopeKind {
    Global,
    #[default]
    Workspace,
    Tab,
}

impl ScopeKind {
    fn label(self) -> &'static str {
        match self {
            Self::Global => "G",
            Self::Workspace => "W",
            Self::Tab => "T",
        }
    }

    fn view_label(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::Workspace => "Workspace",
            Self::Tab => "Tab",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SplitAxis {
    #[default]
    Rows,
    Columns,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Note(ScopeKind),
    File(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Save,
    Undo,
    Redo,
    Find,
    Cut,
    Copy,
    CopySelection,
    Paste,
    SelectAll,
    Insert,
    Transfer,
    Trash,
    Merge,
    OpenSplit(SplitAxis),
    Split {
        axis: SplitAxis,
        target: Slot,
        file_id: Option<u64>,
    },
    Zoom,
    HidePanel,
    CloseView,
    ToggleLivePreview,
    ToggleLineNumbers,
    Import,
    Export,
    ImportTo {
        kind: ScopeKind,
        index: usize,
        id: u64,
    },
    ExportTo {
        kind: ScopeKind,
        index: usize,
        id: u64,
    },
    OpenScope(ScopeKind),
    OpenFile {
        index: usize,
        id: u64,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MenuTarget {
    #[default]
    More,
    FileHeader {
        index: usize,
        id: u64,
    },
    Body(ScopeKind),
    FileBody {
        kind: ScopeKind,
        index: usize,
        id: u64,
    },
    Scope(ScopeKind),
    SplitTargets {
        kind: ScopeKind,
        axis: SplitAxis,
    },
}

impl MenuTarget {
    fn scope(self) -> Option<ScopeKind> {
        match self {
            Self::More | Self::FileHeader { .. } => None,
            Self::Body(kind)
            | Self::Scope(kind)
            | Self::FileBody { kind, .. }
            | Self::SplitTargets { kind, .. } => Some(kind),
        }
    }

    fn file(self) -> Option<(usize, u64)> {
        match self {
            Self::FileHeader { index, id } | Self::FileBody { index, id, .. } => Some((index, id)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MenuEntry {
    Action { action: Action, label: String },
    Disabled(String),
    Separator,
}

impl MenuEntry {
    fn action(action: Action, label: impl Into<String>) -> Self {
        Self::Action {
            action,
            label: label.into(),
        }
    }

    fn separator() -> Self {
        Self::Separator
    }

    fn label(&self) -> Option<&str> {
        match self {
            Self::Action { label, .. } | Self::Disabled(label) => Some(label),
            Self::Separator => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct MenuParent {
    target: MenuTarget,
    selected: usize,
    anchor: Option<(u16, u16)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DialogAction {
    TransferCopy,
    TransferMove,
    TransferAll,
    TransferSelection,
    TransferTarget(ScopeKind),
    TransferCancel,
    InsertPane(String),
    InsertPage(i32),
    InsertCancel,
    TrashPrev,
    TrashNext,
    TrashRestore,
    TrashDelete,
    TrashClose,
    ScopePickTarget(ScopeKind),
    ScopePickCancel,
    ConflictKeepLocal,
    ConflictUseServer,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct InsertState {
    scroll: usize,
    text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TrashState {
    index: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TransferState {
    remove: bool,
    selection: bool,
    has_selection: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExplicitScopeTarget {
    id: String,
    observed_focus: Option<String>,
    endpoint: crate::client::endpoint::ClientEndpointId,
}

#[derive(Default)]
struct ScopeTitleIndex {
    id: Option<String>,
    boot_id: Option<String>,
    index: Option<usize>,
    missing_revision: Option<u64>,
}

impl ScopeTitleIndex {
    fn workspace<'a>(
        &mut self,
        id: &str,
        snapshot: &'a crate::protocol::ClientShellSnapshot,
    ) -> Option<&'a str> {
        if self.id.as_deref() != Some(id)
            || self.boot_id.as_deref() != Some(snapshot.boot_id.as_str())
        {
            self.id = Some(id.to_owned());
            self.boot_id = Some(snapshot.boot_id.clone());
            self.index = None;
            self.missing_revision = None;
        }
        if let Some(workspace) = self
            .index
            .and_then(|index| snapshot.workspaces.get(index))
            .filter(|workspace| workspace.workspace_id == id)
        {
            return Some(workspace.label.as_str());
        }
        self.index = None;
        if self.missing_revision == Some(snapshot.revision) {
            return None;
        }
        self.index = snapshot
            .workspaces
            .iter()
            .position(|workspace| workspace.workspace_id == id);
        self.missing_revision = self.index.is_none().then_some(snapshot.revision);
        self.index
            .and_then(|index| snapshot.workspaces.get(index))
            .map(|workspace| workspace.label.as_str())
    }

    fn tab<'a>(
        &mut self,
        id: &str,
        snapshot: &'a crate::protocol::ClientShellSnapshot,
    ) -> Option<&'a str> {
        if self.id.as_deref() != Some(id)
            || self.boot_id.as_deref() != Some(snapshot.boot_id.as_str())
        {
            self.id = Some(id.to_owned());
            self.boot_id = Some(snapshot.boot_id.clone());
            self.index = None;
            self.missing_revision = None;
        }
        if let Some(tab) = self
            .index
            .and_then(|index| snapshot.tabs.get(index))
            .filter(|tab| tab.tab_id == id)
        {
            return Some(tab.label.as_str());
        }
        self.index = None;
        if self.missing_revision == Some(snapshot.revision) {
            return None;
        }
        self.index = snapshot.tabs.iter().position(|tab| tab.tab_id == id);
        self.missing_revision = self.index.is_none().then_some(snapshot.revision);
        self.index
            .and_then(|index| snapshot.tabs.get(index))
            .map(|tab| tab.label.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScopePurpose {
    Import,
    Export,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScopePick {
    purpose: ScopePurpose,
    file_index: usize,
    file_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    Split(tree::Divider),
    Tab {
        tab_id: TabId,
        group: TabGroup,
        start: (u16, u16),
        moved: bool,
    },
}

#[derive(Clone, Copy, Debug)]
struct TabHit {
    rect: Rect,
    kind: ScopeKind,
    group: TabGroup,
}

#[derive(Clone, Copy, Debug)]
struct FileTabHit {
    rect: Rect,
    close: Rect,
    index: usize,
    id: u64,
    group: TabGroup,
}

#[derive(Clone, Copy, Debug)]
struct ActionHit {
    index: usize,
    rect: Rect,
    action: Action,
}

#[derive(Clone, Debug)]
struct DialogHit {
    rect: Rect,
    action: DialogAction,
}

#[derive(Default)]
struct Hits {
    area: Rect,
    content: Rect,
    bodies: Vec<(TabGroup, Rect)>,
    note_scopes: Vec<(TabGroup, Scope)>,
    endpoint: Option<ClientEndpointId>,
    generation: Option<u64>,
    boot: Option<String>,
    headers: Vec<(TabGroup, Rect)>,
    dividers: Vec<tree::Divider>,
    tabs: Vec<TabHit>,
    file_tabs: Vec<FileTabHit>,
    menu_rows: Vec<ActionHit>,
    menu_separators: Vec<Rect>,
    menu_box: Rect,
    dialog_box: Rect,
    dialog_buttons: Vec<DialogHit>,
    dialog_scroll: usize,
    dialog_capacity: usize,
    overlay: Option<Rect>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::client::shell) struct NotePathDrop {
    endpoint: ClientEndpointId,
    generation: Option<u64>,
    boot: Option<String>,
    group: TabGroup,
    kind: ScopeKind,
    scope: Scope,
    area: Rect,
    point: (u16, u16),
    offset: usize,
}

impl NotePathDrop {
    pub(in crate::client::shell) fn area(&self) -> Rect {
        self.area
    }
}

impl Hits {
    fn body_at(&self, point: (u16, u16)) -> Option<(TabGroup, Rect)> {
        self.bodies
            .iter()
            .copied()
            .find(|(_, rect)| v_contains(*rect, point))
    }
}

/// View-local state. All document contents and saving state stay in `Panel`
/// and the shared `FilePreview` editors.
#[derive(Default)]
pub(crate) struct Ui {
    groups: Groups,
    active: ScopeKind,
    file_ids: Vec<Option<u64>>,
    workspace_target: Option<ExplicitScopeTarget>,
    tab_target: Option<ExplicitScopeTarget>,
    tree: tree::Tree,
    focus: TabGroup,
    drop_preview: Option<DropPreview>,
    drag: Option<Drag>,
    capturing: bool,
    menu: bool,
    menu_target: MenuTarget,
    menu_parent: Option<MenuParent>,
    menu_anchor: Option<(u16, u16)>,
    menu_scope: Option<(ScopeKind, Scope)>,
    menu_markdown_target: Option<(usize, u64, bool)>,
    menu_release_pending: bool,
    menu_selected: usize,
    hover_scope: Option<ScopeKind>,
    hover_tab: Option<(TabGroup, Slot)>,
    dialog_scope: Option<(ScopeKind, Scope)>,
    transfer: Option<TransferState>,
    insert: Option<InsertState>,
    trash: Option<TrashState>,
    scope_pick: Option<ScopePick>,
    feedback: Option<String>,
    workspace_title: ScopeTitleIndex,
    tab_title: ScopeTitleIndex,
    hits: Hits,
}

impl Ui {
    pub(in crate::client::shell) fn captures_mouse(&self) -> bool {
        self.capturing
    }

    pub(in crate::client::shell) fn has_hover_scope(&self) -> bool {
        self.hover_scope.is_some() || self.hover_tab.is_some()
    }

    pub(super) fn note_title<'a>(
        &mut self,
        scope: &Scope,
        snapshot: Option<&'a crate::protocol::ClientShellSnapshot>,
    ) -> &'a str {
        match scope {
            Scope::Global => "Global",
            Scope::Workspace(id) => snapshot
                .and_then(|snapshot| self.workspace_title.workspace(id, snapshot))
                .filter(|title| !title.is_empty())
                .unwrap_or("Workspace"),
            Scope::Tab(id) => snapshot
                .and_then(|snapshot| self.tab_title.tab(id, snapshot))
                .filter(|title| !title.is_empty())
                .unwrap_or("Tab"),
        }
    }
}

#[derive(Clone, Copy)]
struct DrawState<'a> {
    geometry: Geometry,
    workspace_color: Option<Color>,
    panes: &'a [PaneState],
    split_configured: bool,
    hover_tab: Option<(TabGroup, Slot)>,
    drop_preview: Option<DropPreview>,
    file_titles: &'a [String],
    file_ids: &'a [Option<u64>],
    focused: Option<Slot>,
    visible_slots: &'a [Slot],
    has_workspace: bool,
    has_tab: bool,
}

struct PaneState {
    group: TabGroup,
    body: Rect,
    tab_strip: Rect,
    slot: Slot,
    tabs: Vec<Slot>,
    scope: Option<Scope>,
    ready: bool,
}

#[derive(Clone, Copy)]
struct PanelContent<'a> {
    status: &'a str,
    feedback: Option<&'a str>,
    zoom: bool,
    conflict: Option<&'a crate::protocol::files::notes::Note>,
    local_conflict: Option<&'a str>,
    trash: Option<&'a crate::protocol::files::notes::Trash>,
    trash_total: usize,
    trash_index: Option<usize>,
    transfer: Option<TransferState>,
    insert_open: bool,
    insert_scroll: usize,
    insert_panes: &'a [(String, String)],
    scope_pick: Option<ScopePick>,
    menu_open: bool,
    menu_target: MenuTarget,
    menu_anchor: Option<(u16, u16)>,
    menu_selected: usize,
    line_numbers: bool,
    live_preview: bool,
    markdown_target: Option<(usize, u64, bool)>,
}

#[derive(Clone, Copy)]
struct MenuContext<'a> {
    focused: Option<Slot>,
    split_visible: bool,
    editor_width: u16,
    hits: &'a Hits,
    file_titles: &'a [String],
    file_ids: &'a [Option<u64>],
    line_numbers: bool,
    live_preview: bool,
    markdown_target: Option<(usize, u64, bool)>,
    zoom: bool,
    visible_slots: &'a [Slot],
    has_workspace: bool,
    has_tab: bool,
}

struct ButtonSpec {
    label: String,
    action: DialogAction,
    active: bool,
    enabled: bool,
}

impl ButtonSpec {
    fn new(label: impl Into<String>, action: DialogAction, active: bool, enabled: bool) -> Self {
        Self {
            label: label.into(),
            action,
            active,
            enabled,
        }
    }
}

fn v_contains(rect: Rect, point: (u16, u16)) -> bool {
    rect.width > 0
        && rect.height > 0
        && point.0 >= rect.x
        && point.0 < rect.right()
        && point.1 >= rect.y
        && point.1 < rect.bottom()
}

fn text_width(text: &str) -> u16 {
    UnicodeWidthStr::width(text).min(u16::MAX as usize) as u16
}

fn clip_text(text: &str, max: u16) -> String {
    if max == 0 {
        return String::new();
    }
    if text_width(text) <= max {
        return text.to_owned();
    }
    let budget = usize::from(max).saturating_sub(1);
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let width = ch.width().unwrap_or(0);
        if used + width > budget {
            break;
        }
        out.push(ch);
        used += width;
    }
    out.push('…');
    out
}

fn display_excerpt(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for ch in text.chars() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            out.push(ch);
            count += 1;
        }
    }
    out
}

fn local_rect(area: Rect, rect: Rect) -> Rect {
    Rect::new(
        rect.x.saturating_sub(area.x),
        rect.y.saturating_sub(area.y),
        rect.width,
        rect.height,
    )
}

fn fill_rect(buffer: &mut Buffer, rect: Rect, style: Style) {
    let area = buffer.area;
    let x0 = rect.x.max(area.x);
    let y0 = rect.y.max(area.y);
    let x1 = rect.right().min(area.right());
    let y1 = rect.bottom().min(area.bottom());
    for y in y0..y1 {
        for x in x0..x1 {
            if let Some(cell) = buffer.cell_mut((x, y)) {
                cell.reset();
                cell.set_symbol(" ");
                cell.set_style(style);
            }
        }
    }
}

fn write_text(buffer: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) {
    let area = buffer.area;
    if width == 0 || y < area.y || y >= area.bottom() || x < area.x || x >= area.right() {
        return;
    }
    let width = width.min(area.right() - x);
    buffer.set_stringn(x, y, text, usize::from(width), style);
}

#[derive(Clone, Copy)]
enum ScopeTabLabels {
    Full,
    Expanded(ScopeKind),
    Compact,
    Tight,
    Hidden,
}

fn scope_tab_labels(
    available: u16,
    current: Option<ScopeKind>,
    scopes: &[ScopeKind],
    file_count: usize,
) -> ScopeTabLabels {
    if scopes.is_empty() {
        return ScopeTabLabels::Hidden;
    }
    let file_reserve = u16::from(file_count > 0) * 4;
    let full_width = scopes
        .iter()
        .map(|kind| text_width(scope_name(*kind)) + 2)
        .sum::<u16>();
    if available >= full_width.saturating_add(file_reserve) {
        return ScopeTabLabels::Full;
    }
    if let Some(kind) = current.filter(|kind| scopes.contains(kind)) {
        let expanded_width = text_width(scope_name(kind))
            + 2
            + scopes.iter().filter(|scope| **scope != kind).count() as u16 * 3;
        if available >= expanded_width.saturating_add(file_reserve) {
            return ScopeTabLabels::Expanded(kind);
        }
    }
    let compact_width = scopes.len() as u16 * 3;
    if available >= compact_width.saturating_add(file_reserve) {
        return ScopeTabLabels::Compact;
    }
    if available >= scopes.len() as u16 {
        return ScopeTabLabels::Tight;
    }
    ScopeTabLabels::Hidden
}

fn scope_name(kind: ScopeKind) -> &'static str {
    match kind {
        ScopeKind::Global => "Global",
        ScopeKind::Workspace => "Workspace",
        ScopeKind::Tab => "Tab",
    }
}

fn scope_tab_label(kind: ScopeKind, labels: ScopeTabLabels) -> Option<&'static str> {
    let full = match kind {
        ScopeKind::Global => " Global ",
        ScopeKind::Workspace => " Workspace ",
        ScopeKind::Tab => " Tab ",
    };
    let compact = match kind {
        ScopeKind::Global => " G ",
        ScopeKind::Workspace => " W ",
        ScopeKind::Tab => " T ",
    };
    match labels {
        ScopeTabLabels::Full => Some(full),
        ScopeTabLabels::Expanded(selected) if selected == kind => Some(full),
        ScopeTabLabels::Expanded(_) | ScopeTabLabels::Compact => Some(compact),
        ScopeTabLabels::Tight => Some(kind.label()),
        ScopeTabLabels::Hidden => None,
    }
}

fn scope_color(kind: ScopeKind, palette: &Palette, workspace_color: Option<Color>) -> Color {
    match kind {
        ScopeKind::Global => palette.accent,
        ScopeKind::Workspace => workspace_color.unwrap_or(palette.overlay1),
        ScopeKind::Tab => palette.overlay1,
    }
}

fn scope_title_prefix(
    kind: ScopeKind,
    split_visible: bool,
    display_name: &str,
) -> Option<&'static str> {
    if !split_visible || kind == ScopeKind::Global {
        return None;
    }
    let prefix = scope_name(kind);
    let already_qualified = display_name == prefix
        || display_name
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(" · "));
    (!already_qualified).then_some(prefix)
}

fn scope_ink(
    kind: ScopeKind,
    palette: &Palette,
    workspace_color: Option<Color>,
    background: Color,
) -> Color {
    super::super::space_colors::protect_foreground(
        scope_color(kind, palette, workspace_color),
        Some(background),
        3.0,
    )
}

fn scope_tab_style(
    kind: ScopeKind,
    selected: bool,
    hovered: bool,
    palette: &Palette,
    workspace_color: Option<Color>,
) -> Style {
    let base = Style::default().fg(palette.text).bg(palette.panel_bg);
    if selected {
        let tone = if kind == ScopeKind::Tab {
            palette.accent
        } else {
            scope_color(kind, palette, workspace_color)
        };
        let foreground = super::super::space_colors::protect_foreground(
            palette.accent_foreground(),
            Some(tone),
            4.5,
        );
        let style = base.fg(foreground).bg(tone).add_modifier(Modifier::BOLD);
        return if hovered {
            style.add_modifier(Modifier::UNDERLINED)
        } else {
            style
        };
    }
    let background = if hovered {
        tab_hover_background(palette)
    } else {
        tab_rest_background(palette)
    };
    let style = base
        .bg(background)
        .fg(scope_ink(kind, palette, workspace_color, background));
    if hovered {
        style.bg(background).add_modifier(Modifier::BOLD)
    } else {
        style
    }
}

fn tab_hover_background(palette: &Palette) -> Color {
    if palette.active_row_bg == tab_rest_background(palette) {
        palette.surface1
    } else {
        palette.active_row_bg
    }
}

fn tab_rest_background(palette: &Palette) -> Color {
    if palette.surface0 != palette.panel_bg {
        palette.surface0
    } else if palette.active_row_bg != palette.panel_bg {
        palette.active_row_bg
    } else {
        palette.surface1
    }
}

#[derive(Clone, Copy)]
struct GroupTabSelection<'a> {
    group: TabGroup,
    tabs: &'a [Slot],
    selected_slot: Slot,
    hover_tab: Option<(TabGroup, Slot)>,
}

fn draw_group_tabs(
    buffer: &mut Buffer,
    area: Rect,
    rect: Rect,
    selection: GroupTabSelection<'_>,
    file_titles: &[String],
    file_ids: &[Option<u64>],
    palette: &Palette,
    workspace_color: Option<Color>,
    hits: &mut Hits,
) {
    let GroupTabSelection {
        group,
        tabs,
        selected_slot,
        hover_tab,
    } = selection;
    if rect.is_empty() {
        return;
    }
    let base = Style::default().fg(palette.text).bg(palette.panel_bg);
    let selected = base
        .fg(palette.accent_foreground())
        .bg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let local = local_rect(area, rect);
    fill_rect(buffer, local, base);
    let header = hits
        .bodies
        .iter()
        .find(|(id, _)| *id == group)
        .map_or(rect, |(_, body)| Rect::new(rect.x, rect.y, body.width, 1));
    hits.headers.push((group, header));
    let tabs_right = rect.right();

    let selected_scope = match selected_slot {
        Slot::Note(kind) => Some(kind),
        Slot::File(_) => None,
    };
    let file_count = tabs
        .iter()
        .filter(|slot| matches!(**slot, Slot::File(_)))
        .count();
    let scopes = tabs
        .iter()
        .filter_map(|slot| match slot {
            Slot::Note(kind) => Some(*kind),
            Slot::File(_) => None,
        })
        .collect::<Vec<_>>();
    let count = tabs.len() as u16;
    let gap = u16::from(file_count == 0 && count > 1 && rect.width >= count.saturating_mul(2) - 1);
    let available = rect.width.saturating_sub(gap * count.saturating_sub(1));
    let labels = scope_tab_labels(available, selected_scope, &scopes, file_count);
    let extra = if file_count == 0 {
        available.saturating_sub(
            scopes
                .iter()
                .filter_map(|kind| scope_tab_label(*kind, labels))
                .map(text_width)
                .sum(),
        )
    } else {
        0
    };
    let mut x = rect.x;
    for (index, slot) in tabs.iter().enumerate() {
        if x >= tabs_right {
            break;
        }
        match *slot {
            Slot::Note(kind) => {
                let Some(label) = scope_tab_label(kind, labels) else {
                    continue;
                };
                let padding = extra / count + u16::from((index as u16) < extra % count);
                let width = text_width(label) + padding;
                if width == 0 || x.saturating_add(width) > tabs_right {
                    continue;
                }
                let tab_rect = Rect::new(x, rect.y, width, 1);
                let is_selected = selected_slot == *slot;
                let is_hovered = hover_tab == Some((group, *slot));
                let style =
                    scope_tab_style(kind, is_selected, is_hovered, palette, workspace_color);
                let tab_local = local_rect(area, tab_rect);
                fill_rect(buffer, tab_local, style);
                write_text(
                    buffer,
                    tab_local.x + padding / 2,
                    tab_local.y,
                    text_width(label),
                    label,
                    style,
                );
                hits.tabs.push(TabHit {
                    rect: tab_rect,
                    kind,
                    group,
                });
                x = x.saturating_add(width);
                if index + 1 < tabs.len() {
                    x = x.saturating_add(gap);
                }
            }
            Slot::File(index) => {
                let Some(title) = file_titles.get(index) else {
                    continue;
                };
                let Some(id) = file_ids.get(index).copied().flatten() else {
                    continue;
                };
                let available = tabs_right.saturating_sub(x);
                if available == 0 {
                    break;
                }
                let close = available >= 4;
                let width = if close {
                    text_width(title).saturating_add(3).min(available).min(18)
                } else {
                    available.min(text_width(title).max(1))
                };
                if width == 0 {
                    break;
                }
                let tab_rect = Rect::new(x, rect.y, width, 1);
                let is_selected = selected_slot == *slot;
                let is_hovered = hover_tab == Some((group, *slot));
                let style = if is_selected {
                    if is_hovered {
                        selected.add_modifier(Modifier::UNDERLINED)
                    } else {
                        selected
                    }
                } else if is_hovered {
                    base.fg(palette.text)
                        .bg(tab_hover_background(palette))
                        .add_modifier(Modifier::BOLD)
                } else {
                    base.fg(palette.overlay1).bg(tab_rest_background(palette))
                };
                let tab_local = local_rect(area, tab_rect);
                fill_rect(buffer, tab_local, style);
                if close {
                    let close_rect = Rect::new(tab_rect.right() - 1, tab_rect.y, 1, 1);
                    let label_width = width.saturating_sub(1);
                    write_text(
                        buffer,
                        tab_local.x,
                        tab_local.y,
                        label_width,
                        &clip_text(&format!(" {title}"), label_width),
                        style,
                    );
                    write_text(
                        buffer,
                        local_rect(area, close_rect).x,
                        local_rect(area, close_rect).y,
                        1,
                        "×",
                        style,
                    );
                    hits.file_tabs.push(FileTabHit {
                        rect: tab_rect,
                        close: close_rect,
                        index,
                        id,
                        group,
                    });
                } else {
                    write_text(
                        buffer,
                        tab_local.x,
                        tab_local.y,
                        width,
                        &clip_text(title, width),
                        style,
                    );
                    hits.file_tabs.push(FileTabHit {
                        rect: tab_rect,
                        close: Rect::default(),
                        index,
                        id,
                        group,
                    });
                }
                x = x.saturating_add(width);
            }
        }
    }
}

fn actions_for(
    focused: Option<Slot>,
    split_visible: bool,
    editor_width: u16,
    hits: &Hits,
    file_titles: &[String],
    file_ids: &[Option<u64>],
    line_numbers: bool,
) -> Vec<(Action, String)> {
    let mut actions = match focused {
        Some(Slot::File(_)) => vec![
            (Action::Import, "Import".into()),
            (Action::Export, "Export".into()),
        ],
        _ => vec![
            (Action::Copy, "Copy".into()),
            (Action::Insert, "Insert".into()),
            (Action::Transfer, "Transfer".into()),
            (Action::Trash, "Trash".into()),
        ],
    };
    if split_visible {
        actions.push((Action::Merge, "Close split".into()));
    }
    let (undo_min, save_min, find_min) = if matches!(focused, Some(Slot::File(_))) {
        (31, 15, 9)
    } else {
        (24, 8, 4)
    };
    if editor_width < undo_min {
        actions.extend([(Action::Undo, "Undo".into()), (Action::Redo, "Redo".into())]);
    }
    if editor_width < save_min {
        actions.push((Action::Save, "Save".into()));
    }
    if editor_width < find_min {
        actions.push((Action::Find, "Find".into()));
    }
    if matches!(focused, Some(Slot::Note(_))) {
        actions.push((
            Action::ToggleLineNumbers,
            checked_menu_label(line_numbers, "Show line numbers"),
        ));
    }
    for kind in [ScopeKind::Global, ScopeKind::Workspace, ScopeKind::Tab] {
        if !hits.tabs.iter().any(|hit| hit.kind == kind) {
            actions.push((Action::OpenScope(kind), format!("Open {}", kind.label())));
        }
    }
    for (index, title) in file_titles.iter().enumerate() {
        if !hits.file_tabs.iter().any(|hit| hit.index == index) {
            if let Some(id) = file_ids.get(index).copied().flatten() {
                actions.push((Action::OpenFile { index, id }, format!("File: {title}")));
            }
        }
    }
    actions
}

fn checked_menu_label(checked: bool, label: &str) -> String {
    format!("{} {label}", if checked { "✓" } else { " " })
}

fn split_target_options(context: MenuContext<'_>) -> Vec<(Slot, Option<u64>, String)> {
    let mut targets = Vec::new();
    for (kind, available) in [
        (ScopeKind::Global, true),
        (ScopeKind::Workspace, context.has_workspace),
        (ScopeKind::Tab, context.has_tab),
    ] {
        let slot = Slot::Note(kind);
        if available && !context.visible_slots.contains(&slot) {
            targets.push((slot, None, kind.view_label().to_owned()));
        }
    }
    for (index, title) in context.file_titles.iter().enumerate() {
        let Some(id) = context.file_ids.get(index).copied().flatten() else {
            continue;
        };
        let slot = Slot::File(index);
        if !context.visible_slots.contains(&slot) {
            targets.push((slot, Some(id), format!("File: {title}")));
        }
    }
    targets
}

fn menu_actions_for(target: MenuTarget, context: MenuContext<'_>) -> Vec<MenuEntry> {
    let MenuContext {
        focused,
        split_visible,
        editor_width,
        hits,
        file_titles,
        file_ids,
        line_numbers,
        live_preview,
        markdown_target,
        zoom,
        visible_slots: _,
        has_workspace: _,
        has_tab: _,
    } = context;
    let mut entries = match target {
        MenuTarget::More | MenuTarget::FileHeader { .. } => {
            vec![MenuEntry::action(
                Action::Zoom,
                checked_menu_label(zoom, "Zoom"),
            )]
        }
        MenuTarget::Body(_) | MenuTarget::FileBody { .. } => {
            let split_targets = split_target_options(context);
            let mut entries = Vec::new();
            let copy = if matches!(target, MenuTarget::Body(_)) {
                Action::Copy
            } else {
                Action::CopySelection
            };
            let mut split_group = Vec::new();
            if !split_targets.is_empty() {
                split_group.extend([
                    (
                        Action::OpenSplit(SplitAxis::Columns),
                        "Split right ›".into(),
                    ),
                    (Action::OpenSplit(SplitAxis::Rows), "Split down ›".into()),
                ]);
            }
            split_group.push((Action::Zoom, checked_menu_label(zoom, "Zoom")));
            push_menu_group(&mut entries, split_group);
            push_menu_group(
                &mut entries,
                vec![
                    (Action::Undo, "Undo  Ctrl+Z".into()),
                    (Action::Redo, "Redo  Ctrl+Y".into()),
                ],
            );
            push_menu_group(
                &mut entries,
                vec![
                    (Action::Cut, "Cut  Ctrl+X".into()),
                    (copy, "Copy  Ctrl+C".into()),
                    (Action::Paste, "Paste  Ctrl+V".into()),
                    (Action::SelectAll, "Select all  Ctrl+A".into()),
                ],
            );
            push_menu_group(
                &mut entries,
                vec![
                    (Action::Insert, "Insert into terminal".into()),
                    (Action::Transfer, "Transfer".into()),
                ],
            );
            push_menu_group(
                &mut entries,
                vec![
                    (
                        Action::ToggleLivePreview,
                        checked_menu_label(live_preview, "Live preview"),
                    ),
                    (
                        Action::ToggleLineNumbers,
                        checked_menu_label(line_numbers, "Show line numbers"),
                    ),
                ],
            );
            push_menu_group(&mut entries, vec![(Action::CloseView, "Close view".into())]);
            entries
        }
        MenuTarget::SplitTargets { axis, .. } => {
            let targets = split_target_options(context);
            if targets.is_empty() {
                return vec![MenuEntry::Disabled("No other views".into())];
            }
            return targets
                .into_iter()
                .map(|(target, file_id, label)| {
                    MenuEntry::action(
                        Action::Split {
                            axis,
                            target,
                            file_id,
                        },
                        label,
                    )
                })
                .collect();
        }
        MenuTarget::Scope(kind) => {
            let split_targets = split_target_options(context);
            let mut actions = Vec::new();
            if !split_targets.is_empty() {
                actions.push((
                    Action::OpenSplit(SplitAxis::Columns),
                    "Split right ›".into(),
                ));
                actions.push((Action::OpenSplit(SplitAxis::Rows), "Split down ›".into()));
            }
            if split_visible {
                actions.push((Action::Merge, "Close split".into()));
            }
            actions.push((Action::Zoom, checked_menu_label(zoom, "Zoom")));
            actions.extend([
                (Action::Copy, "Copy".into()),
                (Action::Insert, "Insert into terminal".into()),
                (Action::Transfer, "Transfer".into()),
            ]);
            if let Some((index, id, can_append)) = markdown_target.filter(|(index, id, _)| {
                file_ids.get(*index).copied().flatten() == Some(*id)
                    && file_titles.get(*index).is_some()
            }) {
                let title = &file_titles[index];
                actions.push((
                    Action::ImportTo { kind, index, id },
                    format!("Import Markdown from {title}"),
                ));
                if can_append {
                    actions.push((
                        Action::ExportTo { kind, index, id },
                        format!("Export Markdown to {title}"),
                    ));
                }
            }
            actions.push((Action::Trash, "Trash".into()));
            actions
                .into_iter()
                .map(|(action, label)| MenuEntry::action(action, label))
                .collect()
        }
    };
    let slot = match target {
        MenuTarget::Scope(kind) | MenuTarget::Body(kind) => Some(Slot::Note(kind)),
        MenuTarget::FileHeader { index, .. } | MenuTarget::FileBody { index, .. } => {
            Some(Slot::File(index))
        }
        _ => focused,
    };
    let mut more = actions_for(
        slot,
        split_visible,
        editor_width,
        hits,
        file_titles,
        file_ids,
        line_numbers,
    );
    more.retain(|(action, _)| {
        !entries.iter().any(|entry| {
            matches!(entry, MenuEntry::Action { action: existing, .. }
            if existing == action || (*existing == Action::CloseView && *action == Action::Merge))
        })
    });
    push_menu_group(&mut entries, more);
    push_menu_group(&mut entries, vec![(Action::HidePanel, "Hide panel".into())]);
    entries
}

fn push_menu_group(entries: &mut Vec<MenuEntry>, actions: Vec<(Action, String)>) {
    if actions.is_empty() {
        return;
    }
    if !entries.is_empty() {
        entries.push(MenuEntry::separator());
    }
    entries.extend(
        actions
            .into_iter()
            .map(|(action, label)| MenuEntry::action(action, label)),
    );
}

fn menu_action_count(entries: &[MenuEntry]) -> usize {
    entries
        .iter()
        .filter(|entry| matches!(entry, MenuEntry::Action { .. }))
        .count()
}

fn menu_action_at(entries: &[MenuEntry], index: usize) -> Option<Action> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            MenuEntry::Action { action, .. } => Some(*action),
            MenuEntry::Disabled(_) | MenuEntry::Separator => None,
        })
        .nth(index)
}

fn menu_rows(entries: &[MenuEntry]) -> Vec<NativeContextMenuRow<'_>> {
    let mut action_index = 0;
    entries
        .iter()
        .map(|entry| match entry {
            MenuEntry::Action { label, .. } => {
                let index = action_index;
                action_index += 1;
                NativeContextMenuRow::Item {
                    label,
                    index: Some(index),
                }
            }
            MenuEntry::Disabled(label) => NativeContextMenuRow::Item { label, index: None },
            MenuEntry::Separator => NativeContextMenuRow::Separator,
        })
        .collect()
}

fn menu_selected_row(entries: &[MenuEntry], selected: usize) -> usize {
    let mut action_index = 0;
    for (row, entry) in entries.iter().enumerate() {
        if matches!(entry, MenuEntry::Action { .. }) {
            if action_index == selected {
                return row;
            }
            action_index += 1;
        }
    }
    0
}

fn menu_max_item_width(entries: &[MenuEntry]) -> u16 {
    entries
        .iter()
        .filter_map(MenuEntry::label)
        .map(text_width)
        .max()
        .unwrap_or(0)
}

fn focused_editor_width(ui: &Ui) -> u16 {
    ui.focused_body().width
}

fn safe_insert_text(text: &str) -> Result<&str, &'static str> {
    if text.is_empty() {
        return Err("Nothing to insert");
    }
    if text.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return Err("Multi-line text: use Copy");
    }
    if text.chars().any(char::is_control) {
        return Err("Control characters: use Copy");
    }
    Ok(text)
}

fn selected_or_all(editor: &FilePreview) -> String {
    let text = editor.note_text();
    let selection = editor.note_selection();
    text.get(selection)
        .filter(|selected| !selected.is_empty())
        .unwrap_or(text)
        .to_owned()
}

fn selected_range(editor: &FilePreview) -> Option<(usize, usize)> {
    let text = editor.note_text();
    let range = editor.note_selection();
    (range.start < range.end
        && range.end <= text.len()
        && text.is_char_boundary(range.start)
        && text.is_char_boundary(range.end))
    .then_some((range.start, range.end))
}

fn draw_dialog(
    buffer: &mut Buffer,
    area: Rect,
    content: Rect,
    title: &str,
    width: u16,
    height: u16,
    palette: &Palette,
) -> Option<(Rect, Rect)> {
    if content.width < 4 || content.height < 3 {
        return None;
    }
    let width = width.clamp(4, content.width);
    let height = height.clamp(3, content.height);
    let x = content.x + (content.width - width) / 2;
    let y = content.y + (content.height - height) / 2;
    let rect = Rect::new(x, y, width, height);
    let base = Style::default().fg(palette.text).bg(palette.panel_bg);
    let local = local_rect(area, rect);
    fill_rect(buffer, local, base);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.overlay1).bg(palette.panel_bg))
        .style(base)
        .title(Line::from(format!(
            " {} ",
            clip_text(title, width.saturating_sub(4))
        )));
    block.render(local, buffer);
    let inner = Rect::new(
        rect.x + 1,
        rect.y + 1,
        rect.width.saturating_sub(2),
        rect.height.saturating_sub(2),
    );
    Some((rect, inner))
}

fn draw_dialog_buttons(
    buffer: &mut Buffer,
    area: Rect,
    inner: Rect,
    row: &mut u16,
    start_x: Option<u16>,
    specs: &[ButtonSpec],
    palette: &Palette,
    hits: &mut Hits,
) {
    if inner.is_empty() {
        return;
    }
    let base = Style::default().fg(palette.text).bg(palette.panel_bg);
    let selected = base
        .fg(palette.accent_foreground())
        .bg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let mut x = start_x.unwrap_or(inner.x).max(inner.x);
    for spec in specs {
        let raw = format!(" {} ", spec.label);
        let width = text_width(&raw).clamp(1, inner.width);
        if x.saturating_add(width) > inner.right() {
            x = inner.x;
            *row = row.saturating_add(1);
        }
        if *row >= inner.bottom() {
            break;
        }
        let rect = Rect::new(x, *row, width, 1);
        let style = if !spec.enabled {
            base.fg(palette.overlay0)
        } else if spec.active {
            selected
        } else {
            base.bg(palette.surface0).fg(palette.text)
        };
        let local = local_rect(area, rect);
        fill_rect(buffer, local, style);
        let label = clip_text(&raw, width);
        write_text(buffer, local.x, local.y, width, &label, style);
        if spec.enabled {
            hits.dialog_buttons.push(DialogHit {
                rect,
                action: spec.action.clone(),
            });
        }
        x = x.saturating_add(width);
    }
}

fn draw_controls_row(
    buffer: &mut Buffer,
    area: Rect,
    inner: Rect,
    mut row: u16,
    label: &str,
    specs: &[ButtonSpec],
    palette: &Palette,
    hits: &mut Hits,
) -> u16 {
    if inner.is_empty() || row >= inner.bottom() {
        return row.saturating_add(1);
    }
    let base = Style::default().fg(palette.text).bg(palette.panel_bg);
    let mut x = inner.x;
    if !label.is_empty() {
        let text = format!("{} ", label);
        let width = text_width(&text).clamp(1, inner.width);
        let local = local_rect(area, Rect::new(inner.x, row, width, 1));
        write_text(
            buffer,
            local.x,
            local.y,
            width,
            &clip_text(&text, width),
            base.fg(palette.overlay1),
        );
        x = inner.x.saturating_add(width);
        if x >= inner.right() {
            x = inner.x;
            row = row.saturating_add(1);
        }
    }
    draw_dialog_buttons(buffer, area, inner, &mut row, Some(x), specs, palette, hits);
    row.saturating_add(1)
}

fn draw_list_button(
    buffer: &mut Buffer,
    area: Rect,
    inner: Rect,
    row: u16,
    label: &str,
    action: DialogAction,
    palette: &Palette,
    hits: &mut Hits,
) -> u16 {
    if inner.is_empty() || row >= inner.bottom() {
        return row.saturating_add(1);
    }
    let rect = Rect::new(inner.x, row, inner.width, 1);
    let style = Style::default().fg(palette.text).bg(palette.surface0);
    let local = local_rect(area, rect);
    fill_rect(buffer, local, style);
    let text = format!(" {} ", label);
    write_text(
        buffer,
        local.x,
        local.y,
        inner.width,
        &clip_text(&text, inner.width),
        style,
    );
    hits.dialog_buttons.push(DialogHit { rect, action });
    row.saturating_add(1)
}

fn dialog_hit(hits: &Hits, point: (u16, u16)) -> Option<DialogAction> {
    hits.dialog_buttons
        .iter()
        .find(|hit| v_contains(hit.rect, point))
        .map(|hit| hit.action.clone())
}

fn copy_buffer_cell(target: &mut FrameData, buffer: &Buffer, lx: u16, ly: u16, tx: u16, ty: u16) {
    if tx >= target.width || ty >= target.height {
        return;
    }
    let Some(cell) = buffer.cell((lx, ly)) else {
        return;
    };
    let index = usize::from(ty) * usize::from(target.width) + usize::from(tx);
    if let Some(slot) = target.cells.get_mut(index) {
        let mut data = CellData::from_ratatui_cell(cell);
        data.hyperlink = None;
        *slot = data;
    }
}

fn copy_buffer_region(target: &mut FrameData, buffer: &Buffer, origin: Rect, region: Rect) {
    let area = buffer.area;
    for y in region.y..region.bottom() {
        if y >= origin.y.saturating_add(area.height) {
            break;
        }
        let ly = y.saturating_sub(origin.y);
        if ly >= area.height {
            continue;
        }
        for x in region.x..region.right() {
            if x >= origin.x.saturating_add(area.width) {
                break;
            }
            let lx = x.saturating_sub(origin.x);
            if lx >= area.width {
                continue;
            }
            copy_buffer_cell(target, buffer, lx, ly, x, y);
        }
    }
}

fn copy_buffer_to_frame(target: &mut FrameData, buffer: &Buffer, origin: Rect) {
    copy_buffer_region(target, buffer, origin, origin);
}

impl ClientShellState {
    #[cfg(test)]
    fn note_editor_title(&mut self, scope: &Scope) -> String {
        let snapshot = self.snapshot.as_deref();
        self.notes.ui.note_title(scope, snapshot).to_owned()
    }

    pub(crate) fn note_load_named(&mut self, scope: &Scope) {
        self.bind_notes();
        let snapshot = self.snapshot.as_deref();
        self.notes.load_visible_named(scope, snapshot);
    }

    pub(super) fn note_file_ids(&self, count: usize) -> Vec<Option<u64>> {
        (0..count)
            .map(|index| self.notes.files.id_at(&self.active_endpoint_id, index))
            .collect()
    }

    fn note_changed(&mut self, scope: &Scope) {
        self.notes.ui.feedback = None;
        self.notes.changed(scope);
    }

    fn bind_notes(&mut self) {
        let endpoint = self.active_endpoint_id.clone();
        self.notes.bind(&endpoint);
    }

    fn note_record_target(&mut self, kind: ScopeKind, id: String) {
        let observed_focus = match kind {
            ScopeKind::Workspace => self
                .snapshot
                .as_deref()
                .and_then(|snapshot| snapshot.focused_workspace_id.clone()),
            ScopeKind::Tab => self
                .snapshot
                .as_deref()
                .and_then(|snapshot| snapshot.focused_tab_id.clone()),
            ScopeKind::Global => return,
        };
        let target = ExplicitScopeTarget {
            id,
            observed_focus,
            endpoint: self.active_endpoint_id.clone(),
        };
        match kind {
            ScopeKind::Workspace => self.notes.ui.workspace_target = Some(target),
            ScopeKind::Tab => self.notes.ui.tab_target = Some(target),
            ScopeKind::Global => {}
        }
    }

    fn note_scope_for(&mut self, kind: ScopeKind) -> Option<Scope> {
        let endpoint = self.active_endpoint_id.clone();
        match kind {
            ScopeKind::Global => Some(Scope::Global),
            ScopeKind::Workspace => {
                let (focused, target_exists, focused_exists) = {
                    let snapshot = self.snapshot.as_deref();
                    let focused =
                        snapshot.and_then(|snapshot| snapshot.focused_workspace_id.clone());
                    let target_exists =
                        self.notes
                            .ui
                            .workspace_target
                            .as_ref()
                            .is_some_and(|target| {
                                snapshot.is_some_and(|snapshot| {
                                    snapshot
                                        .workspaces
                                        .iter()
                                        .any(|workspace| workspace.workspace_id == target.id)
                                })
                            });
                    let focused_exists = focused.as_deref().is_some_and(|id| {
                        snapshot.is_some_and(|snapshot| {
                            snapshot
                                .workspaces
                                .iter()
                                .any(|workspace| workspace.workspace_id == id)
                        })
                    });
                    (focused, target_exists, focused_exists)
                };
                let target = self.notes.ui.workspace_target.clone();
                if let Some(target) = target {
                    if target.endpoint == endpoint {
                        if target.observed_focus != focused {
                            self.notes.ui.workspace_target = None;
                        } else if target_exists {
                            return Some(Scope::Workspace(target.id));
                        } else {
                            return None;
                        }
                    }
                }
                focused.filter(|_| focused_exists).map(Scope::Workspace)
            }
            ScopeKind::Tab => {
                let (focused, target_exists, focused_exists) = {
                    let snapshot = self.snapshot.as_deref();
                    let focused = snapshot.and_then(|snapshot| snapshot.focused_tab_id.clone());
                    let target_exists = self.notes.ui.tab_target.as_ref().is_some_and(|target| {
                        snapshot.is_some_and(|snapshot| {
                            snapshot.tabs.iter().any(|tab| tab.tab_id == target.id)
                        })
                    });
                    let focused_exists = focused.as_deref().is_some_and(|id| {
                        snapshot.is_some_and(|snapshot| {
                            snapshot.tabs.iter().any(|tab| tab.tab_id == id)
                        })
                    });
                    (focused, target_exists, focused_exists)
                };
                let target = self.notes.ui.tab_target.clone();
                if let Some(target) = target {
                    if target.endpoint == endpoint {
                        if target.observed_focus != focused {
                            self.notes.ui.tab_target = None;
                        } else if target_exists {
                            return Some(Scope::Tab(target.id));
                        } else {
                            return None;
                        }
                    }
                }
                focused.filter(|_| focused_exists).map(Scope::Tab)
            }
        }
    }

    fn note_scope_exists(&self, scope: &Scope) -> bool {
        match scope {
            Scope::Global => true,
            Scope::Workspace(id) => self.snapshot.as_deref().is_some_and(|snapshot| {
                snapshot
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.workspace_id.as_str() == id.as_str())
            }),
            Scope::Tab(id) => self.snapshot.as_deref().is_some_and(|snapshot| {
                snapshot
                    .tabs
                    .iter()
                    .any(|tab| tab.tab_id.as_str() == id.as_str())
            }),
        }
    }

    // Resolve the scope without changing selection while a drag is hovering.
    fn note_scope_for_drop(&self, kind: ScopeKind) -> Option<Scope> {
        if kind == ScopeKind::Global {
            return Some(Scope::Global);
        }
        let snapshot = self.snapshot.as_deref()?;
        let (target, focused) = match kind {
            ScopeKind::Workspace => (
                self.notes.ui.workspace_target.as_ref(),
                snapshot.focused_workspace_id.as_ref(),
            ),
            ScopeKind::Tab => (
                self.notes.ui.tab_target.as_ref(),
                snapshot.focused_tab_id.as_ref(),
            ),
            ScopeKind::Global => return Some(Scope::Global),
        };
        let id = match target {
            Some(target)
                if target.endpoint == self.active_endpoint_id
                    && target.observed_focus.as_ref() == focused =>
            {
                &target.id
            }
            _ => focused?,
        };
        let scope = match kind {
            ScopeKind::Workspace => Scope::Workspace(id.clone()),
            ScopeKind::Tab => Scope::Tab(id.clone()),
            ScopeKind::Global => Scope::Global,
        };
        self.note_scope_exists(&scope).then_some(scope)
    }

    pub(in crate::client::shell) fn note_path_drop(
        &self,
        point: (u16, u16),
    ) -> Option<NotePathDrop> {
        let ui = &self.notes.ui;
        let (group, area) = ui.hits.body_at(point)?;
        let (cols, rows) = self.last_composed_size?;
        if !self.notes.visible
            || self.file_preview.is_some()
            || self.overlay.is_some()
            || self.note_modal_active()
            || self.layout(cols, rows).notes != ui.hits.area
            || self.notes.endpoint.as_ref() != Some(&self.active_endpoint_id)
            || ui.hits.endpoint.as_ref() != Some(&self.active_endpoint_id)
            || ui.hits.generation != self.active_snapshot_generation
            || ui.hits.boot.as_deref()
                != self
                    .snapshot
                    .as_deref()
                    .map(|snapshot| snapshot.boot_id.as_str())
        {
            return None;
        }
        let Slot::Note(kind) = ui.selected(group)? else {
            return None;
        };
        let scope = self.note_scope_for_drop(kind)?;
        if !ui
            .hits
            .note_scopes
            .iter()
            .any(|(drawn_group, drawn_scope)| *drawn_group == group && drawn_scope == &scope)
        {
            return None;
        }
        let editor = &self.notes.session.docs.get(&scope)?.editor;
        let offset = editor.path_drop_offset(area, point)?;
        Some(NotePathDrop {
            endpoint: self.active_endpoint_id.clone(),
            generation: self.active_snapshot_generation,
            boot: ui.hits.boot.clone(),
            group,
            kind,
            scope,
            area,
            point,
            offset,
        })
    }

    pub(in crate::client::shell) fn insert_note_paths(
        &mut self,
        target: NotePathDrop,
        text: &str,
    ) -> bool {
        if self.note_path_drop(target.point).as_ref() != Some(&target) {
            return false;
        }
        if !self
            .notes
            .editor(&target.scope)
            .is_some_and(|editor| editor.insert_paths_at(target.offset, text))
        {
            return false;
        }
        self.note_focus_group(target.group);
        self.notes
            .ui
            .select_group_slot(target.group, Slot::Note(target.kind));
        self.notes.focused = true;
        self.ports.focused = false;
        self.note_changed(&target.scope);
        true
    }

    fn note_set_panel_view(&mut self, slot: Slot, focused: bool, split: bool) {
        let focused = self.notes.focused && focused;
        match slot {
            Slot::Note(kind) => {
                if let Some(scope) = self.note_scope_for(kind) {
                    if let Some(editor) = self.notes.editor(&scope) {
                        editor.set_panel_view(focused, split);
                    }
                }
            }
            Slot::File(index) => {
                let endpoint = self.active_endpoint_id.clone();
                if let Some(editor) = self.notes.files.preview_mut(&endpoint, index) {
                    editor.set_panel_view(focused, split);
                }
            }
        }
    }

    fn note_set_panel_scope_title(&mut self, slot: Slot, split_visible: bool) {
        let Slot::Note(kind) = slot else {
            return;
        };
        let Some(scope) = self.note_scope_for(kind) else {
            return;
        };
        let display_name = self.notes.ui.note_title(&scope, self.snapshot.as_deref());
        let prefix = scope_title_prefix(kind, split_visible, display_name);
        let workspace_color = self.note_workspace_id().map(|id| {
            super::super::space_colors::accent_color(super::super::space_colors::accent_index(
                &self.active_endpoint_id,
                id,
            ))
        });
        let color = scope_ink(
            kind,
            &self.config.palette,
            workspace_color,
            self.config.palette.panel_bg,
        );
        if let Some(editor) = self.notes.editor(&scope) {
            editor.set_panel_note_title(display_name, prefix, color);
        }
    }

    fn note_workspace_id(&self) -> Option<&str> {
        let snapshot = self.snapshot.as_deref()?;
        if let Some(target) = self.notes.ui.workspace_target.as_ref() {
            let target_is_current = target.endpoint == self.active_endpoint_id
                && target.observed_focus.as_deref() == snapshot.focused_workspace_id.as_deref()
                && snapshot
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.workspace_id == target.id);
            if target_is_current {
                return Some(&target.id);
            }
        }
        let focused = snapshot.focused_workspace_id.as_deref()?;
        snapshot
            .workspaces
            .iter()
            .any(|workspace| workspace.workspace_id == focused)
            .then_some(focused)
    }

    fn note_focused_slot(&self) -> Option<Slot> {
        self.notes.ui.selected(self.notes.ui.focus)
    }

    fn note_menu_editor_state(&mut self) -> (bool, bool) {
        if let Some((index, id)) = self.note_menu_file_target() {
            if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                return (false, false);
            }
            return self
                .notes
                .files
                .preview(&self.active_endpoint_id, index)
                .map_or((false, false), |preview| {
                    (preview.file_text().is_some(), preview.note_live_preview())
                });
        }
        if let Some((_, scope)) = self.notes.ui.menu_scope.clone() {
            return self.notes.editor(&scope).map_or((false, false), |editor| {
                (editor.note_line_numbers(), editor.note_live_preview())
            });
        }
        (false, false)
    }

    fn note_markdown_target(&self) -> Option<(usize, u64, bool)> {
        let Slot::File(index) = self.note_focused_slot()? else {
            return None;
        };
        let endpoint = &self.active_endpoint_id;
        let id = self.notes.files.id_at(endpoint, index)?;
        let preview = self.notes.files.preview(endpoint, index)?;
        let title = preview.file_title();
        if title.starts_with("[truncated] ") || preview.file_text().is_none() {
            return None;
        }
        let name = title.rsplit('/').next()?.rsplit('\\').next()?;
        let extension = name.rsplit_once('.')?.1;
        (extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown"))
            .then_some((index, id, preview.file_can_append()))
    }

    fn note_menu_file_target(&self) -> Option<(usize, u64)> {
        self.notes
            .ui
            .menu_parent
            .map(|parent| parent.target)
            .unwrap_or(self.notes.ui.menu_target)
            .file()
    }

    fn note_menu_actions(&mut self) -> Vec<MenuEntry> {
        let (line_numbers, live_preview) = self.note_menu_editor_state();
        let titles = self.note_file_titles();
        let ids = self.note_file_ids(titles.len());
        let visible_slots = self.note_visible_slots();
        let has_workspace = self
            .snapshot
            .as_deref()
            .is_some_and(|snapshot| snapshot.focused_workspace_id.is_some());
        let has_tab = self
            .snapshot
            .as_deref()
            .is_some_and(|snapshot| snapshot.focused_tab_id.is_some());
        menu_actions_for(
            self.notes.ui.menu_target,
            MenuContext {
                focused: self.note_focused_slot(),
                split_visible: self.notes.ui.groups.selected.len() > 1,
                editor_width: focused_editor_width(&self.notes.ui),
                hits: &self.notes.ui.hits,
                file_titles: &titles,
                file_ids: &ids,
                line_numbers,
                live_preview,
                markdown_target: self.notes.ui.menu_markdown_target,
                zoom: self.notes.zoom,
                visible_slots: &visible_slots,
                has_workspace,
                has_tab,
            },
        )
    }

    fn note_focus_group(&mut self, group: TabGroup) {
        if self.notes.ui.focus != group {
            self.notes.flush_scheduled_notes();
            self.notes.ui.focus = group;
        }
    }

    fn note_menu_target_at(&mut self, point: (u16, u16)) -> Option<MenuTarget> {
        if let Some(hit) = self.note_tab_hit(point) {
            self.note_focus_group(hit.group);
            return Some(MenuTarget::Scope(hit.kind));
        }
        if let Some((index, id, _, group)) = self.note_file_tab_hit(point) {
            if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                return None;
            }
            self.note_focus_group(group);
            return Some(MenuTarget::FileBody {
                kind: self.notes.ui.active,
                index,
                id,
            });
        }
        if let Some(&(group, _)) = self
            .notes
            .ui
            .hits
            .headers
            .iter()
            .find(|(_, rect)| v_contains(*rect, point))
        {
            self.note_focus_group(group);
            return match self.notes.ui.selected(group)? {
                Slot::Note(_) => Some(MenuTarget::More),
                Slot::File(index) => {
                    let id = self.notes.files.id_at(&self.active_endpoint_id, index)?;
                    Some(MenuTarget::FileHeader { index, id })
                }
            };
        }
        let (group, _) = self.notes.ui.hits.body_at(point)?;
        self.note_focus_group(group);
        let slot = self.notes.ui.selected(group)?;
        self.note_menu_target_for_slot(slot)
    }

    fn note_menu_target_for_slot(&self, slot: Slot) -> Option<MenuTarget> {
        match slot {
            Slot::Note(kind) => Some(MenuTarget::Body(kind)),
            Slot::File(index) => {
                let id = self.notes.files.id_at(&self.active_endpoint_id, index)?;
                let kind = self.notes.ui.active;
                Some(MenuTarget::FileBody { kind, index, id })
            }
        }
    }

    fn note_open_menu(&mut self, target: MenuTarget, anchor: Option<(u16, u16)>) {
        let scope = target
            .scope()
            .and_then(|kind| self.note_scope_for(kind).map(|scope| (kind, scope)))
            .or_else(|| {
                (target == MenuTarget::More)
                    .then(|| self.note_note_target())
                    .flatten()
            });
        let markdown_target = self.note_markdown_target();
        self.notes.ui.hits.menu_rows.clear();
        self.notes.ui.hits.menu_separators.clear();
        self.notes.ui.hits.menu_box = Rect::default();
        self.notes.ui.menu = true;
        self.notes.ui.menu_target = target;
        self.notes.ui.menu_parent = None;
        self.notes.ui.menu_anchor = anchor;
        self.notes.ui.menu_scope = scope;
        self.notes.ui.menu_markdown_target = markdown_target;
        self.notes.ui.menu_selected = 0;
        self.notes.ui.menu_release_pending = false;
    }

    fn note_close_menu(&mut self) {
        self.notes.ui.hits.menu_rows.clear();
        self.notes.ui.hits.menu_separators.clear();
        self.notes.ui.hits.menu_box = Rect::default();
        self.notes.ui.menu = false;
        self.notes.ui.menu_target = MenuTarget::More;
        self.notes.ui.menu_parent = None;
        self.notes.ui.menu_anchor = None;
        self.notes.ui.menu_scope = None;
        self.notes.ui.menu_markdown_target = None;
        self.notes.ui.menu_selected = 0;
    }

    fn note_open_split_menu(&mut self, axis: SplitAxis, outcome: &mut ClientShellInput) {
        let target = self.notes.ui.menu_target;
        let Some(kind) = target.scope() else {
            return;
        };
        if self
            .notes
            .ui
            .menu_scope
            .as_ref()
            .is_some_and(|(_, scope)| !self.note_scope_exists(scope))
        {
            self.notes.ui.feedback = Some("Target scope is no longer available".into());
            self.note_close_menu();
            outcome.repaint = true;
            return;
        }
        let selected = self.notes.ui.menu_selected;
        let anchor = self.notes.ui.menu_anchor;
        let parent_row = self
            .notes
            .ui
            .hits
            .menu_rows
            .iter()
            .find(|hit| hit.index == selected)
            .map(|hit| hit.rect);
        self.notes.ui.menu_parent = Some(MenuParent {
            target,
            selected,
            anchor,
        });
        self.notes.ui.menu_target = MenuTarget::SplitTargets { kind, axis };
        self.notes.ui.menu_selected = 0;
        self.notes.ui.hits.menu_rows.clear();
        self.notes.ui.hits.menu_separators.clear();
        self.notes.ui.hits.menu_box = Rect::default();

        let content = self.notes.ui.hits.content;
        let entries = self.note_menu_actions();
        let width = menu_max_item_width(&entries)
            .saturating_add(4)
            .max(14)
            .min(content.width.max(1));
        let parent_x = parent_row.map_or(content.x, Rect::right);
        let x = if parent_x.saturating_add(width) <= content.right() {
            parent_x
        } else {
            parent_row
                .map(|row| row.x.saturating_sub(width).max(content.x))
                .unwrap_or_else(|| parent_x.saturating_sub(width).max(content.x))
        };
        let y = parent_row.map_or_else(|| anchor.map_or(content.y, |point| point.1), |row| row.y);
        self.notes.ui.menu_anchor = Some((x, y));
        outcome.repaint = true;
    }

    fn note_return_to_parent_menu(&mut self, outcome: &mut ClientShellInput) -> bool {
        let Some(parent) = self.notes.ui.menu_parent.take() else {
            return false;
        };
        self.notes.ui.menu_target = parent.target;
        self.notes.ui.menu_selected = parent.selected;
        self.notes.ui.menu_anchor = parent.anchor;
        self.notes.ui.hits.menu_rows.clear();
        self.notes.ui.hits.menu_separators.clear();
        self.notes.ui.hits.menu_box = Rect::default();
        outcome.repaint = true;
        true
    }

    fn note_editor_key(
        &mut self,
        scope: &Scope,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        let before = self
            .notes
            .editor(scope)
            .map(|editor| editor.note_text().to_owned());
        let Some(intent) = self.notes.editor(scope).map(|editor| editor.key(key)) else {
            return;
        };
        if before.is_some_and(|before| {
            self.notes
                .editor(scope)
                .is_some_and(|editor| editor.note_text() != before.as_str())
        }) {
            self.note_changed(scope);
        }
        self.note_apply_intent(scope.clone(), intent, outcome);
    }

    fn note_note_target(&mut self) -> Option<(ScopeKind, Scope)> {
        match self.note_focused_slot()? {
            Slot::Note(kind) => self.note_scope_for(kind).map(|scope| (kind, scope)),
            Slot::File(_) => None,
        }
    }

    fn note_write_clipboard(&mut self, text: &str) -> bool {
        #[cfg(not(test))]
        let copied = { crate::selection::write_osc52_bytes(text.as_bytes()) };
        #[cfg(test)]
        let copied = {
            self.reader_route.clipboard = Some(text.to_owned());
            true
        };
        if copied {
            self.reader_route.copied_file_paths = None;
        }
        copied
    }

    fn note_read_clipboard(&mut self) -> Option<String> {
        let host = self.host_clipboard_text();
        if let Some(paths) = self.copied_file_paths() {
            let stale = self
                .reader_route
                .copied_file_paths
                .as_ref()
                .and_then(|copy| copy.stale_clipboard);
            if host.is_none() || host.as_deref().map(Self::clipboard_fingerprint) == stale {
                return Some(paths.to_owned());
            }
        }
        self.reader_route.copied_file_paths = None;
        host
    }

    fn note_editor_text(&mut self, scope: &Scope) -> Option<String> {
        let editor = self.notes.editor(scope)?;
        Some(selected_or_all(editor))
    }

    fn note_range(&mut self, scope: &Scope, selection: bool) -> (usize, usize) {
        let Some(editor) = self.notes.editor(scope) else {
            return (0, 0);
        };
        if selection {
            return selected_range(editor).unwrap_or((0, 0));
        }
        (0, editor.note_text().len())
    }

    fn note_apply_intent(&mut self, scope: Scope, intent: Intent, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        match intent {
            Intent::Handled => {}
            Intent::Close => self.notes.focused = false,
            Intent::Copy { text, cut } => {
                let ok = self.note_write_clipboard(&text);
                let before = self
                    .notes
                    .editor(&scope)
                    .map(|editor| editor.note_text().to_owned());
                if let Some(editor) = self.notes.editor(&scope) {
                    editor.copied(&text, cut, ok);
                }
                let changed = before.is_some_and(|before| {
                    self.notes
                        .editor(&scope)
                        .is_some_and(|editor| editor.note_text() != before.as_str())
                });
                if changed {
                    self.note_changed(&scope);
                }
                self.notes.ui.feedback = Some(
                    if ok {
                        if cut {
                            "Cut"
                        } else {
                            "Copied"
                        }
                    } else {
                        "Copy failed"
                    }
                    .into(),
                );
            }
            Intent::Paste => {
                let Some(text) = self.note_read_clipboard() else {
                    self.notes.ui.feedback = Some("Clipboard unavailable".into());
                    return;
                };
                let before = self
                    .notes
                    .editor(&scope)
                    .map(|editor| editor.note_text().to_owned());
                if let Some(editor) = self.notes.editor(&scope) {
                    editor.paste(&text);
                }
                let changed = before.is_some_and(|before| {
                    self.notes
                        .editor(&scope)
                        .is_some_and(|editor| editor.note_text() != before.as_str())
                });
                if changed {
                    self.note_changed(&scope);
                }
            }
            Intent::Save(_) => {
                self.notes.save(&scope);
            }
            _ => {}
        }
    }

    fn note_insert_text(&mut self, text: &str, outcome: &mut ClientShellInput) -> bool {
        let Some((_, scope)) = self.note_note_target() else {
            return false;
        };
        let before = self
            .notes
            .editor(&scope)
            .map(|editor| editor.note_text().to_owned());
        if let Some(editor) = self.notes.editor(&scope) {
            editor.paste(text);
        }
        let changed = before.is_some_and(|before| {
            self.notes
                .editor(&scope)
                .is_some_and(|editor| editor.note_text() != before.as_str())
        });
        if changed {
            self.note_changed(&scope);
        }
        outcome.repaint = true;
        true
    }

    fn note_forward_mouse(
        &mut self,
        scope: &Scope,
        pane: Rect,
        mouse: &MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let speed = self.config.mouse_scroll_lines;
        let before = self
            .notes
            .editor(scope)
            .map(|editor| editor.note_text().to_owned());
        let Some(editor) = self.notes.editor(scope) else {
            return false;
        };
        let intent = editor.mouse(pane, *mouse, speed);
        let changed = before.is_some_and(|before| {
            self.notes
                .editor(scope)
                .is_some_and(|editor| editor.note_text() != before.as_str())
        });
        if changed {
            self.note_changed(scope);
        }
        match intent {
            Intent::Close => {
                let slot = self.note_visible_slots().into_iter().find(|slot| {
                    let Slot::Note(kind) = slot else {
                        return false;
                    };
                    self.note_scope_for(*kind).as_ref() == Some(scope)
                });
                if let Some(slot) = slot {
                    self.note_close_slot_view(slot, outcome);
                } else {
                    self.notes.focused = false;
                }
            }
            intent => self.note_apply_intent((*scope).clone(), intent, outcome),
        }
        outcome.repaint = true;
        true
    }

    fn note_route_pane_mouse(
        &mut self,
        slot: Slot,
        pane: Rect,
        mouse: &MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        match slot {
            Slot::Note(kind) => {
                if let Some(scope) = self.note_scope_for(kind) {
                    self.note_forward_mouse(&scope, pane, mouse, outcome);
                }
            }
            Slot::File(index) => {
                let event = RawInputEvent::Mouse(*mouse);
                let _ = self.note_file_input(index, &event, outcome);
                outcome.repaint = true;
            }
        }
    }

    fn note_select_tab(
        &mut self,
        kind: ScopeKind,
        preferred_group: Option<TabGroup>,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        self.notes.focused = true;
        self.notes.visible = true;
        let titles = self.note_file_titles();
        let file_ids = self.note_file_ids(titles.len());
        self.notes.ui.ensure_group_tabs(&file_ids);
        let slot = Slot::Note(kind);
        if self.note_focused_slot() != Some(slot) {
            self.notes.flush_scheduled_notes();
        }
        let group = preferred_group
            .or_else(|| self.notes.ui.group_for_slot(slot, &file_ids))
            .unwrap_or(self.notes.ui.focus);
        self.notes.ui.select_group_slot(group, slot);
        if let Some(scope) = self.note_scope_for(kind) {
            self.note_load_named(&scope);
        }
    }

    fn note_select_slot(&mut self, slot: Slot, group: TabGroup, outcome: &mut ClientShellInput) {
        match slot {
            Slot::Note(kind) => self.note_select_tab(kind, Some(group), outcome),
            Slot::File(index) => {
                let titles = self.note_file_titles();
                if index >= titles.len() {
                    return;
                }
                let file_ids = self.note_file_ids(titles.len());
                self.notes.ui.ensure_group_tabs(&file_ids);
                let slot = Slot::File(index);
                self.notes.ui.select_group_slot(group, slot);
                self.notes.visible = true;
                self.notes.focused = true;
                outcome.repaint = true;
            }
        }
    }

    fn note_start_tab_drag(&mut self, tab_id: TabId, group: TabGroup, mouse: &MouseEvent) {
        self.notes.focused = true;
        self.notes.ui.drag = Some(Drag::Tab {
            tab_id,
            group,
            start: (mouse.column, mouse.row),
            moved: false,
        });
    }

    fn note_close_file_tab(&mut self, index: usize, id: u64, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
            self.notes.ui.feedback = Some("File changed; reopen menu".into());
            return;
        }
        let closed_id = Some(id);
        if !self.note_file_close(index) {
            return;
        }
        let remaining = self.note_file_titles().len();
        let remaining_ids = self.note_file_ids(remaining);
        self.notes
            .ui
            .file_tab_closed(index, closed_id, &remaining_ids);
    }

    fn note_execute_action(&mut self, action: Action, outcome: &mut ClientShellInput) {
        let menu_target = self.notes.ui.menu_target;
        let menu_scope = self.notes.ui.menu_scope.clone();
        let source_target = self
            .notes
            .ui
            .menu_parent
            .map_or(menu_target, |parent| parent.target);
        let target_scope = match (source_target, menu_scope) {
            (MenuTarget::More, Some(target)) => self.note_scope_exists(&target.1).then_some(target),
            (MenuTarget::More, None) => self.note_note_target(),
            (_, Some(target)) => self.note_scope_exists(&target.1).then_some(target),
            (_, None) => None,
        };
        if let Action::OpenSplit(axis) = action {
            self.note_open_split_menu(axis, outcome);
            return;
        }
        self.note_close_menu();
        outcome.repaint = true;
        match action {
            Action::Undo
            | Action::Redo
            | Action::Save
            | Action::Find
            | Action::Cut
            | Action::CopySelection
            | Action::Paste
            | Action::SelectAll => {
                let key = match action {
                    Action::Undo => 'z',
                    Action::Redo => 'y',
                    Action::Save => 's',
                    Action::Find => 'f',
                    Action::Cut => 'x',
                    Action::CopySelection => 'c',
                    Action::Paste => 'v',
                    Action::SelectAll => 'a',
                    _ => unreachable!(),
                };
                let key = crate::input::TerminalKey::new(KeyCode::Char(key), KeyModifiers::CONTROL);
                if let Some((index, id)) = source_target.file() {
                    if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                        self.notes.ui.feedback = Some("File is no longer open".into());
                        return;
                    }
                    let event = RawInputEvent::Key(key);
                    let _ = self.note_file_input(index, &event, outcome);
                } else if let Some((_, scope)) = target_scope.as_ref() {
                    if action == Action::Save {
                        self.notes.save(scope);
                    } else {
                        self.note_editor_key(scope, &key, outcome);
                    }
                } else if menu_target == MenuTarget::More {
                    self.note_key_event(&key, outcome);
                } else {
                    self.notes.ui.feedback = Some("Target scope is no longer available".into());
                }
            }
            Action::Copy => {
                let Some((_, scope)) = target_scope.as_ref() else {
                    return;
                };
                let Some(text) = self.note_editor_text(scope).filter(|text| !text.is_empty())
                else {
                    self.notes.ui.feedback = Some("Nothing to copy".into());
                    return;
                };
                let ok = self.note_write_clipboard(&text);
                self.notes.ui.feedback = Some(if ok { "Copied" } else { "Copy failed" }.into());
            }
            Action::Insert => {
                let text = if let Some((index, id)) = source_target.file() {
                    if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                        self.notes.ui.feedback = Some("File is no longer open".into());
                        return;
                    }
                    let Some(preview) = self.notes.files.preview(&self.active_endpoint_id, index)
                    else {
                        return;
                    };
                    selected_or_all(preview).to_owned()
                } else {
                    let Some((_, scope)) = target_scope.as_ref() else {
                        return;
                    };
                    let Some(text) = self.note_editor_text(scope) else {
                        return;
                    };
                    text
                };
                let text = match safe_insert_text(&text) {
                    Ok(text) => text.to_owned(),
                    Err(message) => {
                        self.notes.ui.feedback = Some(message.into());
                        return;
                    }
                };
                if self
                    .snapshot
                    .as_deref()
                    .is_none_or(|snapshot| snapshot.panes.is_empty())
                {
                    self.notes.ui.feedback = Some("No target pane".into());
                    return;
                }
                self.notes.ui.insert = Some(InsertState { scroll: 0, text });
            }
            Action::Transfer => {
                let Some((kind, scope)) = target_scope.as_ref() else {
                    return;
                };
                let state = self.notes.editor(scope).map(|editor| {
                    let has_selection = selected_range(editor).is_some();
                    TransferState {
                        remove: false,
                        selection: has_selection,
                        has_selection,
                    }
                });
                match state {
                    Some(state) => {
                        self.notes.ui.dialog_scope = Some((*kind, scope.clone()));
                        self.notes.ui.transfer = Some(state);
                    }
                    None => self.notes.ui.feedback = Some("Nothing to transfer".into()),
                }
            }
            Action::Trash => {
                if menu_target.scope().is_some() && target_scope.is_none() {
                    self.notes.ui.feedback = Some("Target scope is no longer available".into());
                    return;
                }
                self.notes.ui.dialog_scope = target_scope.clone();
                self.notes.ui.trash = Some(TrashState { index: 0 });
                self.notes.request(Command::Trash { index: 0 });
            }
            Action::Merge => {
                if let Some((index, id)) = source_target.file() {
                    if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                        self.notes.ui.feedback = Some("File is no longer open".into());
                        return;
                    }
                }
                self.note_close_view(outcome);
            }
            Action::OpenSplit(_) => (),
            Action::Split {
                axis,
                target,
                file_id,
            } => {
                if let Some((index, id)) = source_target.file() {
                    if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                        self.notes.ui.feedback = Some("Source file is no longer open".into());
                        return;
                    }
                } else if target_scope.is_none() {
                    self.notes.ui.feedback = Some("Target scope is no longer available".into());
                    return;
                }
                let target_valid = match (target, file_id) {
                    (Slot::Note(kind), None) => self.note_scope_for(kind).is_some(),
                    (Slot::File(index), Some(id)) => {
                        self.notes.files.id_at(&self.active_endpoint_id, index) == Some(id)
                    }
                    _ => false,
                };
                if !target_valid {
                    self.notes.ui.feedback = Some("Split target is no longer available".into());
                    return;
                }
                if self.note_visible_slots().contains(&target) {
                    self.notes.ui.feedback = Some("View is already visible".into());
                    return;
                }
                self.note_split_to(axis, target, outcome);
            }
            Action::HidePanel => self.note_close_panel(outcome),
            Action::Zoom => {
                self.notes.zoom = !self.notes.zoom;
            }
            Action::CloseView => {
                if let Some((index, id)) = source_target.file() {
                    if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                        self.notes.ui.feedback = Some("File is no longer open".into());
                        return;
                    }
                } else if target_scope.is_none() {
                    self.notes.ui.feedback = Some("Target scope is no longer available".into());
                    return;
                }
                let close_target = match source_target {
                    MenuTarget::Body(kind) | MenuTarget::Scope(kind) => Some(Slot::Note(kind)),
                    MenuTarget::FileBody { index, .. } => Some(Slot::File(index)),
                    _ => None,
                };
                if let Some(slot) =
                    close_target.filter(|slot| self.note_visible_slots().contains(slot))
                {
                    self.notes.ui.focus_slot(slot);
                }
                self.note_close_view(outcome);
            }
            Action::ToggleLivePreview => {
                if let Some((index, id)) = source_target.file() {
                    if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                        self.notes.ui.feedback = Some("File is no longer open".into());
                        return;
                    }
                    if let Some(preview) = self
                        .notes
                        .files
                        .preview_mut(&self.active_endpoint_id, index)
                    {
                        preview.toggle_live_preview();
                    }
                } else if let Some((_, scope)) = target_scope.as_ref() {
                    if let Some(editor) = self.notes.editor(scope) {
                        editor.toggle_live_preview();
                    }
                }
            }
            Action::ToggleLineNumbers => {
                if let Some((index, id)) = source_target.file() {
                    if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                        self.notes.ui.feedback = Some("File is no longer open".into());
                        return;
                    }
                    if let Some(preview) = self
                        .notes
                        .files
                        .preview_mut(&self.active_endpoint_id, index)
                    {
                        if preview.note_line_numbers() {
                            preview.toggle_note_line_numbers();
                        } else {
                            self.notes.ui.feedback =
                                Some("File line numbers are always shown".into());
                        }
                    }
                } else if let Some((_, scope)) = target_scope.as_ref() {
                    if let Some(editor) = self.notes.editor(scope) {
                        editor.toggle_note_line_numbers();
                    }
                }
            }
            Action::Import | Action::Export => {
                let Some((index, id)) = source_target.file() else {
                    return;
                };
                if self.notes.files.id_at(&self.active_endpoint_id, index) == Some(id) {
                    self.notes.ui.scope_pick = Some(ScopePick {
                        purpose: if action == Action::Import {
                            ScopePurpose::Import
                        } else {
                            ScopePurpose::Export
                        },
                        file_index: index,
                        file_id: id,
                    });
                }
            }
            Action::ImportTo { kind, index, id } | Action::ExportTo { kind, index, id } => {
                if self.notes.files.id_at(&self.active_endpoint_id, index) != Some(id) {
                    self.notes.ui.feedback = Some("File changed; reopen menu".into());
                    return;
                }
                let Some((_, scope)) = target_scope.filter(|(target_kind, _)| *target_kind == kind)
                else {
                    self.notes.ui.feedback = Some("Target scope is no longer available".into());
                    return;
                };
                match action {
                    Action::ImportTo { .. } => self.note_import(index, scope),
                    Action::ExportTo { .. } => self.note_export(index, scope),
                    _ => unreachable!(),
                }
            }
            Action::OpenScope(kind) => self.note_select_tab(kind, None, outcome),
            Action::OpenFile { index, id } => {
                if self.notes.files.id_at(&self.active_endpoint_id, index) == Some(id) {
                    self.note_select_file(index);
                } else {
                    self.notes.ui.feedback = Some("File changed; reopen menu".into());
                }
            }
        }
    }

    fn note_close_dialog(&mut self) {
        self.notes.ui.transfer = None;
        self.notes.ui.insert = None;
        self.notes.ui.trash = None;
        self.notes.ui.scope_pick = None;
        self.notes.ui.dialog_scope = None;
    }

    pub(in crate::client::shell) fn toggle_notes_panel(&mut self, outcome: &mut ClientShellInput) {
        if self.notes.visible {
            self.note_close_panel(outcome);
        } else if self.endpoint_is_online(&self.active_endpoint_id) {
            let scope = match self.note_focused_slot() {
                Some(Slot::Note(kind)) => self.note_scope_for(kind).unwrap_or(Scope::Global),
                _ => Scope::Global,
            };
            self.open_note_scope(scope, outcome);
        }
    }

    pub(in crate::client::shell) fn note_close_panel(&mut self, outcome: &mut ClientShellInput) {
        self.notes.flush_scheduled_notes();
        let previous = self.current_notes_layout();
        self.notes.visible = false;
        self.notes.focused = false;
        self.note_close_menu();
        self.notes.ui.menu_release_pending = false;
        self.notes.ui.hover_scope = None;
        self.notes.ui.hover_tab = None;
        self.notes.ui.drag = None;
        self.notes.ui.drop_preview = None;
        self.sync_notes_layout(previous, outcome);
        outcome.repaint = true;
    }

    fn note_dialog_active(&self) -> bool {
        self.notes.ui.transfer.is_some()
            || self.notes.ui.insert.is_some()
            || self.notes.ui.trash.is_some()
            || self.notes.ui.scope_pick.is_some()
    }

    pub(in crate::client::shell) fn note_modal_active(&self) -> bool {
        self.notes.ui.menu || self.notes.conflict.is_some() || self.note_dialog_active()
    }

    fn note_restore_target(&mut self) -> Option<Scope> {
        if self.notes.ui.trash.is_some() {
            if let Some((_, scope)) = self.notes.ui.dialog_scope.as_ref() {
                return self.note_scope_exists(scope).then(|| scope.clone());
            }
        }
        if let Some((_, scope)) = self.note_note_target() {
            return Some(scope);
        }
        let kind = self.notes.ui.active;
        self.note_scope_for(kind).or(Some(Scope::Global))
    }

    fn note_handle_dialog_action(&mut self, action: DialogAction, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        match action {
            DialogAction::TransferCopy => {
                if let Some(state) = self.notes.ui.transfer.as_mut() {
                    state.remove = false;
                }
            }
            DialogAction::TransferMove => {
                if let Some(state) = self.notes.ui.transfer.as_mut() {
                    state.remove = true;
                }
            }
            DialogAction::TransferAll => {
                if let Some(state) = self.notes.ui.transfer.as_mut() {
                    state.selection = false;
                }
            }
            DialogAction::TransferSelection => {
                if let Some(state) = self.notes.ui.transfer.as_mut() {
                    if state.has_selection {
                        state.selection = true;
                    }
                }
            }
            DialogAction::TransferTarget(kind) => {
                let source = match self.notes.ui.dialog_scope.as_ref() {
                    Some((_, scope)) => self.note_scope_exists(scope).then(|| scope.clone()),
                    None => self.note_note_target().map(|(_, scope)| scope),
                };
                let Some(from) = source else {
                    return;
                };
                let Some(to) = self.note_scope_for(kind) else {
                    self.notes.ui.feedback = Some("Target scope is unavailable".into());
                    return;
                };
                if from == to {
                    self.notes.ui.feedback = Some("Choose another target scope".into());
                    return;
                }
                let Some(state) = self.notes.ui.transfer.take() else {
                    return;
                };
                let (start, end) = self.note_range(&from, state.selection);
                if start >= end {
                    self.notes.ui.feedback = Some("Nothing to transfer".into());
                    return;
                }
                self.notes.transfer(from, to, start, end, state.remove);
            }
            DialogAction::TransferCancel => {
                self.notes.ui.transfer = None;
                self.notes.ui.dialog_scope = None;
            }
            DialogAction::InsertPane(pane_id) => {
                let Some(state) = self.notes.ui.insert.take() else {
                    return;
                };
                let text = match safe_insert_text(&state.text) {
                    Ok(text) => text.to_owned(),
                    Err(message) => {
                        self.notes.ui.feedback = Some(message.into());
                        return;
                    }
                };
                let exists = self.snapshot.as_deref().is_some_and(|snapshot| {
                    snapshot.panes.iter().any(|pane| pane.pane_id == pane_id)
                });
                if !exists {
                    self.notes.ui.feedback = Some("Target pane is no longer available".into());
                    return;
                }
                self.notes.request(Command::Insert { pane_id, text });
            }
            DialogAction::InsertPage(direction) => {
                let total = self
                    .snapshot
                    .as_deref()
                    .map_or(0, |snapshot| snapshot.panes.len());
                let capacity = self.notes.ui.hits.dialog_capacity.max(1);
                let start = self.notes.ui.hits.dialog_scroll;
                let next = if direction < 0 {
                    start.saturating_sub(capacity)
                } else {
                    start
                        .saturating_add(capacity)
                        .min(total.saturating_sub(capacity))
                };
                if let Some(state) = self.notes.ui.insert.as_mut() {
                    state.scroll = next;
                }
            }
            DialogAction::InsertCancel => {
                self.notes.ui.insert = None;
            }
            DialogAction::TrashPrev => {
                let total = self.notes.trash_total;
                let next = match self.notes.ui.trash {
                    Some(state) if state.index > 0 => Some(state.index - 1),
                    Some(_) if total > 0 => Some(total - 1),
                    _ => None,
                };
                if let Some(index) = next {
                    if let Some(state) = self.notes.ui.trash.as_mut() {
                        state.index = index;
                    }
                    self.notes.request(Command::Trash { index });
                }
            }
            DialogAction::TrashNext => {
                let total = self.notes.trash_total;
                let next = match self.notes.ui.trash {
                    Some(state) if total > 0 => Some((state.index + 1) % total),
                    _ => None,
                };
                if let Some(index) = next {
                    if let Some(state) = self.notes.ui.trash.as_mut() {
                        state.index = index;
                    }
                    self.notes.request(Command::Trash { index });
                }
            }
            DialogAction::TrashRestore => {
                let Some(id) = self.notes.trash.as_ref().map(|item| item.id.clone()) else {
                    return;
                };
                if let Some(target) = self.note_restore_target() {
                    self.notes.restore(id, target);
                    self.notes.ui.trash = None;
                    self.notes.ui.dialog_scope = None;
                }
            }
            DialogAction::TrashDelete => {
                let Some(id) = self.notes.trash.as_ref().map(|item| item.id.clone()) else {
                    return;
                };
                self.notes.request(Command::Delete { id });
                self.notes.ui.trash = None;
                self.notes.ui.dialog_scope = None;
            }
            DialogAction::TrashClose => {
                self.notes.ui.trash = None;
                self.notes.ui.dialog_scope = None;
            }
            DialogAction::ScopePickTarget(kind) => {
                let Some(pick) = self.notes.ui.scope_pick.take() else {
                    return;
                };
                if self
                    .notes
                    .files
                    .id_at(&self.active_endpoint_id, pick.file_index)
                    != Some(pick.file_id)
                {
                    self.notes.ui.feedback = Some("File is no longer open".into());
                    return;
                }
                let Some(scope) = self.note_scope_for(kind) else {
                    self.notes.ui.feedback = Some("Target scope is unavailable".into());
                    return;
                };
                match pick.purpose {
                    ScopePurpose::Import => self.note_import(pick.file_index, scope),
                    ScopePurpose::Export => self.note_export(pick.file_index, scope),
                }
            }
            DialogAction::ScopePickCancel => {
                self.notes.ui.scope_pick = None;
            }
            DialogAction::ConflictKeepLocal => {
                self.notes.resolve(true);
            }
            DialogAction::ConflictUseServer => {
                self.notes.resolve(false);
            }
        }
    }

    fn note_key_event(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.notes.ui.menu {
            let actions = self.note_menu_actions();
            match key.code {
                KeyCode::Esc if key.kind != KeyEventKind::Release => {
                    self.note_close_menu();
                    outcome.repaint = true;
                }
                KeyCode::Up
                | KeyCode::Down
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown
                    if key.kind != KeyEventKind::Release =>
                {
                    let last = menu_action_count(&actions).saturating_sub(1);
                    let page = self.notes.ui.hits.menu_rows.len().saturating_sub(1).max(1);
                    let selected = self.notes.ui.menu_selected;
                    self.notes.ui.menu_selected = match key.code {
                        KeyCode::Up => selected.saturating_sub(1),
                        KeyCode::Down => selected.saturating_add(1).min(last),
                        KeyCode::Home => 0,
                        KeyCode::End => last,
                        KeyCode::PageUp => selected.saturating_sub(page),
                        _ => selected.saturating_add(page).min(last),
                    };
                    outcome.repaint = true;
                }
                KeyCode::Left if key.kind != KeyEventKind::Release => {
                    let _ = self.note_return_to_parent_menu(outcome);
                }
                KeyCode::Enter if key.kind != KeyEventKind::Release => {
                    if let Some(action) = menu_action_at(&actions, self.notes.ui.menu_selected) {
                        self.note_execute_action(action, outcome);
                    }
                }
                KeyCode::Right if key.kind != KeyEventKind::Release => {
                    if let Some(action @ Action::OpenSplit(_)) =
                        menu_action_at(&actions, self.notes.ui.menu_selected)
                    {
                        self.note_execute_action(action, outcome);
                    }
                }
                _ => {}
            }
            return true;
        }
        if self.notes.conflict.is_some() {
            return true;
        }
        if self.note_dialog_active() {
            if key.code == KeyCode::Esc && key.kind != KeyEventKind::Release {
                self.note_close_dialog();
                outcome.repaint = true;
            }
            return true;
        }
        let slot = self.note_focused_slot();
        if let Some(Slot::File(index)) = slot {
            let event = RawInputEvent::Key((*key).clone());
            let _ = self.note_file_input(index, &event, outcome);
            return true;
        }
        let Some((_, scope)) = self.note_note_target() else {
            return true;
        };
        if key.kind != KeyEventKind::Release
            && (key.modifiers.contains(KeyModifiers::CONTROL)
                || key.modifiers.contains(KeyModifiers::SUPER))
            && matches!(key.code, KeyCode::Char('s' | 'S'))
        {
            self.notes.save(&scope);
            outcome.repaint = true;
            return true;
        }
        // Some macOS terminals forward Command shortcuts instead of handling
        // them as host menu commands. Keep these scoped to the focused note.
        if key.modifiers.difference(KeyModifiers::SHIFT) == KeyModifiers::SUPER
            && key.generated_text.as_deref().is_none_or(str::is_empty)
            && matches!(key.code, KeyCode::Char('a' | 'A' | 'v' | 'V'))
        {
            let mapped = crate::input::TerminalKey::new(
                key.code,
                KeyModifiers::CONTROL | (key.modifiers & KeyModifiers::SHIFT),
            )
            .with_kind(key.kind);
            self.note_editor_key(&scope, &mapped, outcome);
            return true;
        }
        self.note_editor_key(&scope, key, outcome);
        outcome.repaint = true;
        self.notes.focused
    }

    fn note_text_event(
        &mut self,
        event: &RawInputEvent,
        text: &str,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if matches!(event, RawInputEvent::Paste(_)) {
            self.reader_route.copied_file_paths = None;
        }
        if self.notes.ui.menu || self.notes.conflict.is_some() || self.note_dialog_active() {
            return true;
        }
        if let Some(Slot::File(index)) = self.note_focused_slot() {
            let _ = self.note_file_input(index, event, outcome);
            return true;
        }
        self.note_insert_text(text, outcome);
        true
    }

    fn note_tab_hit(&self, point: (u16, u16)) -> Option<TabHit> {
        self.notes
            .ui
            .hits
            .tabs
            .iter()
            .find(|hit| v_contains(hit.rect, point))
            .copied()
    }

    fn note_file_tab_hit(&self, point: (u16, u16)) -> Option<(usize, u64, bool, TabGroup)> {
        for hit in &self.notes.ui.hits.file_tabs {
            if v_contains(hit.close, point) {
                return Some((hit.index, hit.id, true, hit.group));
            }
            if v_contains(hit.rect, point) {
                return Some((hit.index, hit.id, false, hit.group));
            }
        }
        None
    }

    fn note_mouse(&mut self, mouse: &MouseEvent, outcome: &mut ClientShellInput) -> bool {
        if self.notes.ui.menu_release_pending {
            match mouse.kind {
                MouseEventKind::Down(_) => {
                    self.notes.ui.menu_release_pending = false;
                    self.notes.ui.capturing = false;
                }
                MouseEventKind::Up(_) => {
                    self.notes.ui.menu_release_pending = false;
                    self.notes.ui.capturing = false;
                    return true;
                }
                _ => return true,
            }
        }
        let point = (mouse.column, mouse.row);
        let area = self.notes.ui.hits.area;
        let hovered_hit = if self.notes.visible && v_contains(area, point) {
            self.note_tab_hit(point)
        } else {
            None
        };
        let hovered = hovered_hit.map(|hit| hit.kind);
        let hovered_tab = if self.notes.visible && v_contains(area, point) {
            hovered_hit
                .map(|hit| (hit.group, Slot::Note(hit.kind)))
                .or_else(|| {
                    self.note_file_tab_hit(point)
                        .map(|(index, _, _, group)| (group, Slot::File(index)))
                })
        } else {
            None
        };
        if self.notes.ui.hover_scope != hovered {
            self.notes.ui.hover_scope = hovered;
            outcome.repaint = true;
        }
        if self.notes.ui.hover_tab != hovered_tab {
            self.notes.ui.hover_tab = hovered_tab;
            outcome.repaint = true;
        }
        if !self.notes.visible {
            let captured = self.notes.ui.capturing;
            if captured && matches!(mouse.kind, MouseEventKind::Up(_)) {
                self.notes.ui.capturing = false;
            }
            return captured;
        }
        let inside = v_contains(area, point);
        let was_capturing = self.notes.ui.capturing;
        let is_down = matches!(mouse.kind, MouseEventKind::Down(_));
        let is_left_down = matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left));
        if is_down && inside {
            self.notes.focused = true;
            self.notes.ui.capturing = true;
            outcome.repaint = true;
        }
        if matches!(mouse.kind, MouseEventKind::Up(_)) && was_capturing {
            self.notes.ui.capturing = false;
        }
        if let Some(drag) = self.notes.ui.drag {
            match drag {
                Drag::Split(divider) => {
                    match mouse.kind {
                        MouseEventKind::Drag(_) => {
                            let content = divider.content;
                            let (rel, span) = match divider.axis {
                                SplitAxis::Rows => {
                                    (mouse.row.saturating_sub(content.y), content.height)
                                }
                                SplitAxis::Columns => {
                                    (mouse.column.saturating_sub(content.x), content.width)
                                }
                            };
                            let ratio = (u32::from(rel) * 100)
                                .div_ceil(u32::from(span - 1))
                                .clamp(20, 80);
                            self.notes.ui.tree.resize(divider.boundary, ratio as u16);
                            outcome.repaint = true;
                        }
                        MouseEventKind::Up(_) => {
                            self.notes.ui.drag = None;
                        }
                        _ => {}
                    }
                    return true;
                }
                Drag::Tab {
                    tab_id,
                    group,
                    start,
                    moved,
                } => {
                    match mouse.kind {
                        MouseEventKind::Drag(_) => {
                            let moved = moved
                                || mouse.column.abs_diff(start.0) > 2
                                || mouse.row.abs_diff(start.1) > 2;
                            self.notes.ui.drag = Some(Drag::Tab {
                                tab_id,
                                group,
                                start,
                                moved,
                            });
                            let titles = self.note_file_titles();
                            let file_ids = self.note_file_ids(titles.len());
                            let preview = moved
                                .then(|| Ui::slot_for_id(tab_id, &file_ids))
                                .flatten()
                                .and_then(|slot| {
                                    self.note_drop_preview_for(slot, (mouse.column, mouse.row))
                                });
                            if self.notes.ui.drop_preview != preview {
                                self.notes.ui.drop_preview = preview;
                                outcome.repaint = true;
                            }
                        }
                        MouseEventKind::Up(_) => {
                            let did_move = moved
                                || mouse.column.abs_diff(start.0) > 2
                                || mouse.row.abs_diff(start.1) > 2;
                            self.notes.ui.drag = None;
                            self.notes.ui.drop_preview = None;
                            let titles = self.note_file_titles();
                            let file_ids = self.note_file_ids(titles.len());
                            if let Some(current_slot) = Ui::slot_for_id(tab_id, &file_ids) {
                                let current_group = self
                                    .notes
                                    .ui
                                    .group_for_slot(current_slot, &file_ids)
                                    .unwrap_or(group);
                                if did_move {
                                    self.note_drop_slot(
                                        current_slot,
                                        (mouse.column, mouse.row),
                                        outcome,
                                    );
                                } else {
                                    self.note_select_slot(current_slot, current_group, outcome);
                                }
                            } else {
                                self.notes.ui.feedback = Some("File changed; reopen menu".into());
                                outcome.repaint = true;
                            }
                        }
                        _ => {}
                    }
                    return true;
                }
            }
        }

        if !inside && !was_capturing && is_down {
            if self.notes.ui.menu {
                self.note_close_menu();
                self.notes.ui.menu_release_pending = true;
                self.notes.ui.capturing = true;
                outcome.repaint = true;
                return true;
            }
            if self.note_dialog_active() {
                self.note_close_dialog();
                self.notes.ui.capturing = true;
                outcome.repaint = true;
                return true;
            }
        }
        if !inside && !was_capturing {
            if let Some(Slot::Note(kind)) = self.note_focused_slot() {
                if let Some(scope) = self.note_scope_for(kind) {
                    let captured = self
                        .notes
                        .editor(&scope)
                        .is_some_and(|editor| editor.captured());
                    if captured {
                        let pane = self.notes.ui.focused_body();
                        self.note_forward_mouse(&scope, pane, mouse, outcome);
                        return true;
                    }
                }
            }
            return false;
        }
        if !inside && was_capturing {
            if let Some(slot) = self.note_focused_slot() {
                let pane = self.notes.ui.focused_body();
                match slot {
                    Slot::Note(kind) => {
                        if let Some(scope) = self.note_scope_for(kind) {
                            if self
                                .notes
                                .editor(&scope)
                                .is_some_and(|editor| editor.captured())
                            {
                                self.note_forward_mouse(&scope, pane, mouse, outcome);
                            }
                        }
                    }
                    Slot::File(_) => self.note_route_pane_mouse(slot, pane, mouse, outcome),
                }
            }
            return true;
        }

        if self.notes.conflict.is_some() {
            if is_left_down {
                if let Some(action) = dialog_hit(&self.notes.ui.hits, point) {
                    self.note_handle_dialog_action(action, outcome);
                }
            }
            return true;
        }
        if self.note_dialog_active() {
            if is_left_down {
                if let Some(action) = dialog_hit(&self.notes.ui.hits, point) {
                    self.note_handle_dialog_action(action, outcome);
                } else if !v_contains(self.notes.ui.hits.dialog_box, point) {
                    self.note_close_dialog();
                    outcome.repaint = true;
                }
            }
            return true;
        }
        if self.notes.ui.menu {
            if matches!(mouse.kind, MouseEventKind::Moved | MouseEventKind::Drag(_)) {
                if let Some(hit) = self
                    .notes
                    .ui
                    .hits
                    .menu_rows
                    .iter()
                    .find(|hit| v_contains(hit.rect, point))
                {
                    if self.notes.ui.menu_selected != hit.index {
                        self.notes.ui.menu_selected = hit.index;
                        outcome.repaint = true;
                    }
                }
                return true;
            }
            if matches!(
                mouse.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            ) {
                let len = menu_action_count(&self.note_menu_actions());
                if len > self.notes.ui.hits.menu_rows.len() {
                    self.notes.ui.menu_selected = if mouse.kind == MouseEventKind::ScrollUp {
                        self.notes.ui.menu_selected.saturating_sub(3)
                    } else {
                        self.notes.ui.menu_selected.saturating_add(3).min(len - 1)
                    };
                    outcome.repaint = true;
                }
                return true;
            }
            if mouse.kind == MouseEventKind::Down(MouseButton::Right) {
                self.note_close_menu();
                self.notes.ui.menu_release_pending = true;
                outcome.repaint = true;
                return true;
            }
            if is_left_down {
                let hit = self
                    .notes
                    .ui
                    .hits
                    .menu_rows
                    .iter()
                    .find(|hit| v_contains(hit.rect, point))
                    .copied();
                let action = hit.map(|hit| {
                    self.notes.ui.menu_selected = hit.index;
                    hit.action
                });
                self.notes.ui.menu_release_pending = true;
                self.notes.ui.capturing = true;
                outcome.repaint = true;
                if let Some(action) = action {
                    self.note_execute_action(action, outcome);
                } else if !v_contains(self.notes.ui.hits.menu_box, point) {
                    self.note_close_menu();
                }
                return true;
            }
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.note_close_menu();
                self.notes.ui.menu_release_pending = true;
                outcome.repaint = true;
                return true;
            }
            return true;
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Right) {
            if let Some(target) = self.note_menu_target_at(point) {
                self.note_open_menu(target, Some(point));
                outcome.repaint = true;
                return true;
            }
        }

        if is_left_down {
            if let Some(hit) = self.note_tab_hit(point) {
                self.note_start_tab_drag(TabId::Note(hit.kind), hit.group, mouse);
                return true;
            }
            if let Some((index, id, close, group)) = self.note_file_tab_hit(point) {
                if close {
                    self.note_close_file_tab(index, id, outcome);
                } else {
                    self.note_start_tab_drag(TabId::File(id), group, mouse);
                }
                return true;
            }
            if let Some(&divider) = self
                .notes
                .ui
                .hits
                .dividers
                .iter()
                .find(|divider| v_contains(divider.rect, point))
            {
                self.notes.ui.drag = Some(Drag::Split(divider));
                return true;
            }
        }

        if let Some((group, body)) = self.notes.ui.hits.body_at(point) {
            if let Some(slot) = self.notes.ui.selected(group) {
                if is_left_down {
                    self.note_focus_group(group);
                }
                self.note_route_pane_mouse(slot, body, mouse, outcome);
            }
        }
        true
    }

    fn note_draw_buffer(
        buffer: &mut Buffer,
        area: Rect,
        palette: &Palette,
        state: &DrawState<'_>,
        content: &PanelContent<'_>,
        hits: &mut Hits,
    ) {
        let DrawState {
            geometry,
            workspace_color,
            panes,
            split_configured,
            hover_tab,
            drop_preview,
            file_titles,
            file_ids,
            focused,
            visible_slots,
            has_workspace,
            has_tab,
        } = *state;
        let PanelContent {
            status,
            feedback,
            zoom,
            conflict,
            local_conflict,
            trash,
            trash_total,
            trash_index,
            transfer,
            insert_open,
            insert_scroll,
            insert_panes,
            scope_pick,
            menu_open,
            menu_target,
            menu_anchor,
            menu_selected,
            line_numbers,
            live_preview,
            markdown_target,
        } = *content;
        let base = Style::default().fg(palette.text).bg(palette.panel_bg);
        let muted = base.fg(palette.overlay1);
        fill_rect(buffer, Rect::new(0, 0, area.width, area.height), base);
        hits.area = area;
        hits.content = geometry.content;
        hits.bodies
            .extend(panes.iter().map(|pane| (pane.group, pane.body)));
        hits.note_scopes.extend(
            panes
                .iter()
                .filter_map(|pane| pane.scope.clone().map(|scope| (pane.group, scope))),
        );

        let header = local_rect(area, geometry.header);
        fill_rect(buffer, header, base);
        for pane in panes {
            draw_group_tabs(
                buffer,
                area,
                pane.tab_strip,
                GroupTabSelection {
                    group: pane.group,
                    tabs: &pane.tabs,
                    selected_slot: pane.slot,
                    hover_tab,
                },
                file_titles,
                file_ids,
                palette,
                workspace_color,
                hits,
            );
        }

        if !geometry.status.is_empty() {
            let line = match (feedback, status.is_empty()) {
                (Some(feedback), true) => feedback.to_owned(),
                (Some(feedback), false) => format!("{} · {}", feedback, status),
                (None, _) => status.to_owned(),
            };
            let local = local_rect(area, geometry.status);
            fill_rect(buffer, local, base);
            let style = if feedback.is_some() {
                base.fg(palette.yellow)
            } else {
                muted
            };
            write_text(
                buffer,
                local.x.saturating_add(1),
                local.y,
                local.width.saturating_sub(2),
                &clip_text(&display_excerpt(&line, 1024), local.width.saturating_sub(2)),
                style,
            );
        }

        for divider in &hits.dividers {
            let local = local_rect(area, divider.rect);
            fill_rect(buffer, local, base);
            if divider.axis == SplitAxis::Rows {
                write_text(
                    buffer,
                    local.x,
                    local.y,
                    local.width,
                    &"─".repeat(usize::from(local.width)),
                    muted,
                );
            } else {
                for y in local.y..local.bottom() {
                    write_text(buffer, local.x, y, 1, "│", muted);
                }
            }
        }

        // Placeholders remain visible until a loaded editor or file view paints.
        {
            let mut draw_placeholder = |slot: Slot, pane: Rect, ready: bool, available: bool| {
                if pane.is_empty() {
                    return;
                }
                let message = match slot {
                    Slot::File(_) => return,
                    Slot::Note(ScopeKind::Global) => {
                        if !available {
                            Some("Note unavailable")
                        } else {
                            (!ready).then_some("Loading note…")
                        }
                    }
                    Slot::Note(ScopeKind::Workspace) if !has_workspace => {
                        Some("No workspace selected")
                    }
                    Slot::Note(ScopeKind::Workspace) if !available => {
                        Some("Workspace note unavailable")
                    }
                    Slot::Note(ScopeKind::Tab) if !has_tab => Some("No tab selected"),
                    Slot::Note(ScopeKind::Tab) if !available => Some("Tab note unavailable"),
                    Slot::Note(_) => (!ready).then_some("Loading note…"),
                };
                let Some(message) = message else { return };
                let local = local_rect(area, pane);
                write_text(
                    buffer,
                    local.x.saturating_add(1),
                    local.y.saturating_add(1),
                    local.width.saturating_sub(2),
                    &clip_text(message, local.width.saturating_sub(2)),
                    muted,
                );
            };
            for pane in panes {
                draw_placeholder(pane.slot, pane.body, pane.ready, pane.scope.is_some());
            }
        }

        if let Some(preview) = drop_preview {
            split::draw_drop_preview(buffer, area, preview, palette);
        }

        if let Some(conflict) = conflict {
            let server = display_excerpt(&conflict.text, 4000);
            let local_text = local_conflict.map(|text| display_excerpt(text, 4000));
            if let Some((rect, inner)) = draw_dialog(
                buffer,
                area,
                geometry.content,
                "Save conflict",
                geometry.content.width.min(62),
                geometry.content.height.min(18),
                palette,
            ) {
                let mut y = inner.y;
                let text = format!(
                    "Server version (v{})\n{}\n\nLocal draft\n{}",
                    conflict.version,
                    server,
                    local_text.as_deref().unwrap_or("")
                );
                let body_height = inner.height.saturating_sub(2);
                if body_height > 0 {
                    let body = Rect::new(inner.x, y, inner.width, body_height);
                    let local = local_rect(area, body);
                    Paragraph::new(text)
                        .style(base)
                        .wrap(Wrap { trim: false })
                        .render(local, buffer);
                    y = y.saturating_add(body_height);
                }
                let specs = [
                    ButtonSpec::new("Keep Local", DialogAction::ConflictKeepLocal, false, true),
                    ButtonSpec::new("Use Server", DialogAction::ConflictUseServer, false, true),
                ];
                draw_dialog_buttons(buffer, area, inner, &mut y, None, &specs, palette, hits);
                hits.dialog_box = rect;
                hits.overlay = Some(rect);
            }
        } else if let Some(transfer) = transfer {
            if let Some((rect, inner)) = draw_dialog(
                buffer,
                area,
                geometry.content,
                "Transfer note",
                geometry.content.width.min(54),
                geometry.content.height.min(12),
                palette,
            ) {
                let mut y = inner.y;
                y = draw_controls_row(
                    buffer,
                    area,
                    inner,
                    y,
                    "Mode",
                    &[
                        ButtonSpec::new("Copy", DialogAction::TransferCopy, !transfer.remove, true),
                        ButtonSpec::new("Move", DialogAction::TransferMove, transfer.remove, true),
                    ],
                    palette,
                    hits,
                );
                y = draw_controls_row(
                    buffer,
                    area,
                    inner,
                    y,
                    "Range",
                    &[
                        ButtonSpec::new(
                            "All",
                            DialogAction::TransferAll,
                            !transfer.selection,
                            true,
                        ),
                        ButtonSpec::new(
                            "Selection",
                            DialogAction::TransferSelection,
                            transfer.selection,
                            transfer.has_selection,
                        ),
                    ],
                    palette,
                    hits,
                );
                y = draw_controls_row(
                    buffer,
                    area,
                    inner,
                    y,
                    "Target",
                    &[
                        ButtonSpec::new(
                            "G",
                            DialogAction::TransferTarget(ScopeKind::Global),
                            false,
                            true,
                        ),
                        ButtonSpec::new(
                            "W",
                            DialogAction::TransferTarget(ScopeKind::Workspace),
                            false,
                            has_workspace,
                        ),
                        ButtonSpec::new(
                            "T",
                            DialogAction::TransferTarget(ScopeKind::Tab),
                            false,
                            has_tab,
                        ),
                    ],
                    palette,
                    hits,
                );
                let _ = draw_controls_row(
                    buffer,
                    area,
                    inner,
                    y,
                    "",
                    &[ButtonSpec::new(
                        "Cancel",
                        DialogAction::TransferCancel,
                        false,
                        true,
                    )],
                    palette,
                    hits,
                );
                hits.dialog_box = rect;
                hits.overlay = Some(rect);
            }
        } else if insert_open {
            if let Some((rect, inner)) = draw_dialog(
                buffer,
                area,
                geometry.content,
                "Insert into pane",
                geometry.content.width.min(52),
                geometry.content.height.min(16),
                palette,
            ) {
                let mut y = inner.y;
                if inner.height > 0 {
                    write_text(
                        buffer,
                        local_rect(area, inner).x,
                        local_rect(area, inner).y,
                        inner.width,
                        &clip_text("Choose a pane; no Enter is sent", inner.width),
                        muted,
                    );
                    y = y.saturating_add(1);
                }
                let reserve_bottom = 1_u16;
                let list_bottom = inner.bottom().saturating_sub(reserve_bottom);
                let capacity = usize::from(list_bottom.saturating_sub(y)).max(1);
                let total = insert_panes.len();
                let start = insert_scroll.min(total.saturating_sub(capacity));
                hits.dialog_scroll = start;
                hits.dialog_capacity = capacity;
                let mut row = y;
                for (pane_id, label) in insert_panes.iter().skip(start).take(capacity) {
                    if row >= list_bottom {
                        break;
                    }
                    row = draw_list_button(
                        buffer,
                        area,
                        Rect::new(
                            inner.x,
                            inner.y,
                            inner.width,
                            list_bottom.saturating_sub(inner.y),
                        ),
                        row,
                        label.as_str(),
                        DialogAction::InsertPane((*pane_id).clone()),
                        palette,
                        hits,
                    );
                }
                if total == 0 {
                    write_text(
                        buffer,
                        local_rect(area, inner).x,
                        local_rect(area, inner).y.saturating_add(1),
                        inner.width,
                        "No eligible target pane",
                        muted,
                    );
                }
                let mut footer = list_bottom.max(y);
                let mut specs = Vec::new();
                if start > 0 {
                    specs.push(ButtonSpec::new(
                        "Prev",
                        DialogAction::InsertPage(-1),
                        false,
                        true,
                    ));
                }
                if start + capacity < total {
                    specs.push(ButtonSpec::new(
                        "Next",
                        DialogAction::InsertPage(1),
                        false,
                        true,
                    ));
                }
                specs.push(ButtonSpec::new(
                    "Cancel",
                    DialogAction::InsertCancel,
                    false,
                    true,
                ));
                if footer >= inner.bottom() {
                    footer = inner.bottom().saturating_sub(1);
                }
                draw_dialog_buttons(
                    buffer,
                    area,
                    inner,
                    &mut footer,
                    None,
                    &specs,
                    palette,
                    hits,
                );
                hits.dialog_box = rect;
                hits.overlay = Some(rect);
            }
        } else if let Some(index) = trash_index {
            if let Some((rect, inner)) = draw_dialog(
                buffer,
                area,
                geometry.content,
                &format!(
                    "Trash {}/{}",
                    if trash_total == 0 { 0 } else { index + 1 },
                    trash_total
                ),
                geometry.content.width.min(60),
                geometry.content.height.min(18),
                palette,
            ) {
                let mut y = inner.y;
                if let Some(item) = trash {
                    let header = format!(
                        "From: {} · Deleted: {}",
                        display_excerpt(&item.source, 80),
                        item.deleted
                    );
                    let local = local_rect(area, inner);
                    write_text(
                        buffer,
                        local.x,
                        local.y,
                        inner.width,
                        &clip_text(&header, inner.width),
                        muted,
                    );
                    y = y.saturating_add(1);
                    let body_h = inner.bottom().saturating_sub(y).saturating_sub(2);
                    if body_h > 0 {
                        let body = Rect::new(inner.x, y, inner.width, body_h);
                        Paragraph::new(display_excerpt(&item.text, 4000))
                            .style(base)
                            .wrap(Wrap { trim: false })
                            .render(local_rect(area, body), buffer);
                        y = y.saturating_add(body_h);
                    }
                    let specs = [
                        ButtonSpec::new("Prev", DialogAction::TrashPrev, false, trash_total > 1),
                        ButtonSpec::new("Next", DialogAction::TrashNext, false, trash_total > 1),
                        ButtonSpec::new("Restore", DialogAction::TrashRestore, false, true),
                        ButtonSpec::new("Delete", DialogAction::TrashDelete, false, true),
                        ButtonSpec::new("Close", DialogAction::TrashClose, false, true),
                    ];
                    draw_dialog_buttons(buffer, area, inner, &mut y, None, &specs, palette, hits);
                } else {
                    let local = local_rect(area, inner);
                    write_text(
                        buffer,
                        local.x,
                        local.y,
                        inner.width,
                        if trash_total == 0 {
                            "Trash is empty"
                        } else {
                            "Loading…"
                        },
                        muted,
                    );
                    let mut y = inner.y.saturating_add(1);
                    let specs = [ButtonSpec::new(
                        "Close",
                        DialogAction::TrashClose,
                        false,
                        true,
                    )];
                    draw_dialog_buttons(buffer, area, inner, &mut y, None, &specs, palette, hits);
                }
                hits.dialog_box = rect;
                hits.overlay = Some(rect);
            }
        } else if let Some(pick) = scope_pick {
            let title = match pick.purpose {
                ScopePurpose::Import => "Import from file",
                ScopePurpose::Export => "Export note to file",
            };
            if let Some((rect, inner)) = draw_dialog(
                buffer,
                area,
                geometry.content,
                title,
                geometry.content.width.min(44),
                geometry.content.height.min(8),
                palette,
            ) {
                let mut y = inner.y;
                let description = match pick.purpose {
                    ScopePurpose::Import => "Append file text to:",
                    ScopePurpose::Export => "Append note text to file:",
                };
                let local = local_rect(area, inner);
                write_text(
                    buffer,
                    local.x,
                    local.y,
                    inner.width,
                    &clip_text(description, inner.width),
                    muted,
                );
                y = y.saturating_add(1);
                let specs = [
                    ButtonSpec::new(
                        "G",
                        DialogAction::ScopePickTarget(ScopeKind::Global),
                        false,
                        true,
                    ),
                    ButtonSpec::new(
                        "W",
                        DialogAction::ScopePickTarget(ScopeKind::Workspace),
                        false,
                        has_workspace,
                    ),
                    ButtonSpec::new(
                        "T",
                        DialogAction::ScopePickTarget(ScopeKind::Tab),
                        false,
                        has_tab,
                    ),
                    ButtonSpec::new("Cancel", DialogAction::ScopePickCancel, false, true),
                ];
                draw_dialog_buttons(buffer, area, inner, &mut y, None, &specs, palette, hits);
                hits.dialog_box = rect;
                hits.overlay = Some(rect);
            }
        } else if menu_open {
            let actions = menu_actions_for(
                menu_target,
                MenuContext {
                    focused,
                    split_visible: split_configured,
                    editor_width: panes
                        .iter()
                        .find(|pane| Some(pane.slot) == focused)
                        .map_or(0, |pane| pane.body.width),
                    hits,
                    file_titles,
                    file_ids,
                    line_numbers,
                    live_preview,
                    markdown_target,
                    zoom,
                    visible_slots,
                    has_workspace,
                    has_tab,
                },
            );
            if actions.is_empty() || geometry.content.is_empty() {
                return;
            }
            let rows = menu_rows(&actions);
            let item_count = rows.len();
            let screen = local_rect(area, geometry.content);
            let visible_count = item_count.min(usize::from(screen.height.saturating_sub(2)));
            let selected_index = menu_action_count(&actions)
                .checked_sub(1)
                .map_or(0, |last| menu_selected.min(last));
            let selected_row = menu_selected_row(&actions, selected_index);
            let first = selected_row
                .saturating_add(1)
                .saturating_sub(visible_count)
                .min(item_count.saturating_sub(visible_count));
            let max_item_width = menu_max_item_width(&actions);
            let box_width = max_item_width
                .saturating_add(4)
                .max(14)
                .min(screen.width.max(1));
            let anchor = menu_anchor
                .map(|point| {
                    (
                        point.0.saturating_sub(area.x),
                        point.1.saturating_sub(area.y),
                    )
                })
                .unwrap_or((screen.right().saturating_sub(box_width), screen.y));
            if let Some(rendered) = render_native_context_menu(
                buffer,
                screen,
                anchor,
                max_item_width,
                item_count,
                first,
                &rows,
                selected_index,
                palette,
                |buffer, row, label, _, _, style| {
                    write_text(
                        buffer,
                        row.x,
                        row.y,
                        row.width,
                        &clip_text(label, row.width),
                        style,
                    );
                },
            ) {
                let absolute = |rect: Rect| {
                    Rect::new(
                        area.x.saturating_add(rect.x),
                        area.y.saturating_add(rect.y),
                        rect.width,
                        rect.height,
                    )
                };
                hits.menu_rows
                    .extend(rendered.menu_rows.into_iter().filter_map(|(rect, index)| {
                        menu_action_at(&actions, index).map(|action| ActionHit {
                            index,
                            rect: absolute(rect),
                            action,
                        })
                    }));
                hits.menu_separators = rendered.menu_separators.into_iter().map(absolute).collect();
                hits.menu_box = absolute(rendered.area);
                hits.overlay = Some(hits.menu_box);
            }
        }
    }

    pub(crate) fn note_open(&mut self, scope: Scope) {
        self.bind_notes();
        if self.notes.visible {
            self.notes.flush_scheduled_notes();
        }
        let kind = match &scope {
            Scope::Global => ScopeKind::Global,
            Scope::Workspace(id) => {
                self.note_record_target(ScopeKind::Workspace, id.clone());
                ScopeKind::Workspace
            }
            Scope::Tab(id) => {
                self.note_record_target(ScopeKind::Tab, id.clone());
                ScopeKind::Tab
            }
        };
        self.notes.visible = true;
        self.notes.focused = true;
        self.note_close_menu();
        self.notes.ui.menu_release_pending = false;
        self.notes.ui.feedback = None;
        let titles = self.note_file_titles();
        let file_ids = self.note_file_ids(titles.len());
        self.notes.ui.ensure_group_tabs(&file_ids);
        let slot = Slot::Note(kind);
        let group = self
            .notes
            .ui
            .group_for_slot(slot, &file_ids)
            .unwrap_or(self.notes.ui.focus);
        self.notes.ui.select_group_slot(group, slot);
        self.note_load_named(&scope);
    }

    pub(crate) fn note_select_file(&mut self, index: usize) {
        self.bind_notes();
        self.notes.visible = true;
        self.notes.focused = true;
        let titles = self.note_file_titles();
        if index < titles.len() {
            let file_ids = self.note_file_ids(titles.len());
            self.notes.ui.ensure_group_tabs(&file_ids);
            let slot = Slot::File(index);
            let group = self
                .notes
                .ui
                .group_for_slot(slot, &file_ids)
                .unwrap_or(self.notes.ui.focus);
            self.notes.ui.select_group_slot(group, slot);
        }
        self.note_close_menu();
        self.notes.ui.menu_release_pending = false;
    }

    pub(crate) fn note_input(
        &mut self,
        event: &RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.bind_notes();
        if !self.notes.visible {
            return match event {
                RawInputEvent::Mouse(mouse) if self.notes.ui.capturing => {
                    self.note_mouse(mouse, outcome)
                }
                _ => false,
            };
        }
        match event {
            RawInputEvent::Mouse(mouse) => self.note_mouse(mouse, outcome),
            RawInputEvent::Key(key) if self.notes.focused => self.note_key_event(key, outcome),
            RawInputEvent::Text(text) if self.notes.focused => {
                let text = text.as_str();
                self.note_text_event(event, text, outcome)
            }
            RawInputEvent::Paste(text) if self.notes.focused => {
                self.note_text_event(event, text, outcome)
            }
            _ => false,
        }
    }

    fn note_draw_slot(
        &mut self,
        slot: Slot,
        scope: Option<&Scope>,
        frame: &mut FrameData,
        area: Rect,
        palette: &Palette,
    ) {
        match slot {
            Slot::Note(_) => {
                let graphics = self.preview_graphics();
                if let Some(scope) = scope {
                    if let Some(editor) = self.notes.editor(scope) {
                        editor.compose(frame, area, palette, graphics);
                    }
                }
            }
            Slot::File(index) => self.note_file_draw(index, frame, area),
        }
    }

    pub(crate) fn note_draw(&mut self, frame: &mut FrameData, area: Rect) {
        self.bind_notes();
        if !self.notes.visible || area.is_empty() {
            return;
        }
        let file_titles = self.note_file_titles();
        let file_ids = self.note_file_ids(file_titles.len());
        self.notes.ui.ensure_group_tabs(&file_ids);
        let status = match self.notes.status.as_str() {
            "Saved" | "Saving…" | "Unsaved changes" => String::new(),
            _ => self.notes.status.clone(),
        };
        let geometry =
            compute_geometry(area, !status.is_empty() || self.notes.ui.feedback.is_some());
        let focused = self.note_focused_slot();
        let layout = self
            .notes
            .ui
            .tree
            .layout(geometry.content)
            .unwrap_or_else(|| tree::Layout {
                bodies: vec![geometry.content],
                dividers: Vec::new(),
            });
        let split_visible = layout.bodies.len() > 1;
        let mut panes = Vec::with_capacity(layout.bodies.len());
        for (index, body) in layout.bodies.into_iter().enumerate() {
            let group = if split_visible {
                index
            } else {
                self.notes.ui.focus
            };
            let Some(slot) = self.notes.ui.selected(group) else {
                continue;
            };
            let scope = match slot {
                Slot::Note(kind) => self.note_scope_for(kind),
                Slot::File(_) => None,
            };
            self.note_set_panel_view(slot, focused == Some(slot), split_visible);
            if let Some(scope) = &scope {
                self.note_load_named(scope);
            }
            self.note_set_panel_scope_title(slot, split_visible);
            let tabs = self.notes.ui.group_slots(group, &file_ids);
            let mut tab_strip = Rect::new(body.x, body.y.saturating_sub(1), body.width, 1);
            let mut body = body;
            let mut ready = false;
            if let Some(scope) = scope.as_ref() {
                let pending = self.notes.session.sync.has_pending_write(scope);
                if let Some(doc) = self.notes.session.docs.get_mut(scope) {
                    ready = true;
                    let shared = tabs.iter().all(|tab| matches!(tab, Slot::Note(_)));
                    let label = if pending {
                        "Saving…"
                    } else if doc.dirty
                        && doc.save_deadline.is_none()
                        && self.notes.status.starts_with("Save failed:")
                    {
                        "Retry"
                    } else if !doc.loaded
                        || doc.dirty
                        || doc.conflict.is_some()
                        || !doc.pending_append.is_empty()
                    {
                        "Save"
                    } else {
                        "Saved"
                    };
                    doc.editor.set_note_toolbar(shared.then_some(label));
                    if shared {
                        tab_strip.width = FilePreview::note_tabs_width(body.width);
                        body = body.union(tab_strip);
                    }
                }
            }
            panes.push(PaneState {
                group,
                body,
                tab_strip,
                slot,
                scope,
                ready,
                tabs,
            });
        }
        let visible_slots: Vec<_> = panes.iter().map(|pane| pane.slot).collect();
        let has_workspace = self
            .snapshot
            .as_deref()
            .is_some_and(|snapshot| snapshot.focused_workspace_id.is_some());
        let has_tab = self
            .snapshot
            .as_deref()
            .is_some_and(|snapshot| snapshot.focused_tab_id.is_some());
        let workspace_color = self.note_workspace_id().map(|id| {
            super::super::space_colors::accent_color(super::super::space_colors::accent_index(
                &self.active_endpoint_id,
                id,
            ))
        });
        let palette = self.config.palette.clone();
        let feedback = self.notes.ui.feedback.clone();
        let zoom = self.notes.zoom;
        let conflict = self.notes.conflict.clone();
        let trash = self.notes.trash.clone();
        let trash_total = self.notes.trash_total;
        let trash_index = self.notes.ui.trash.map(|state| state.index);
        let transfer = self.notes.ui.transfer;
        let insert_open = self.notes.ui.insert.is_some();
        let insert_scroll = self
            .notes
            .ui
            .insert
            .as_ref()
            .map_or(0, |state| state.scroll);
        let scope_pick = self.notes.ui.scope_pick;
        let menu_open = self.notes.ui.menu;
        let menu_target = self.notes.ui.menu_target;
        let menu_anchor = self.notes.ui.menu_anchor;
        let menu_selected = self.notes.ui.menu_selected;
        let (line_numbers, live_preview) = if menu_open {
            self.note_menu_editor_state()
        } else {
            (false, false)
        };
        let markdown_target = if menu_open {
            self.notes.ui.menu_markdown_target
        } else {
            self.note_markdown_target()
        };
        let insert_panes: Vec<(String, String)> = if insert_open {
            self.snapshot
                .as_deref()
                .map(|snapshot| {
                    snapshot
                        .panes
                        .iter()
                        .map(|pane| {
                            let label = pane.label.clone().map_or_else(
                                || pane.pane_id.clone(),
                                |label| format!("{} ({})", label, pane.pane_id),
                            );
                            (pane.pane_id.clone(), label)
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let local_conflict = if conflict.is_some() {
            match focused {
                Some(Slot::Note(kind)) => match self.note_scope_for(kind) {
                    Some(scope) => self
                        .notes
                        .editor(&scope)
                        .map(|editor| editor.note_text().to_owned()),
                    None => None,
                },
                _ => None,
            }
        } else {
            None
        };
        let mut buffer = Buffer::empty(Rect::new(0, 0, area.width, area.height));
        let mut hits = Hits {
            dividers: layout.dividers,
            endpoint: Some(self.active_endpoint_id.clone()),
            generation: self.active_snapshot_generation,
            boot: self
                .snapshot
                .as_deref()
                .map(|snapshot| snapshot.boot_id.clone()),
            ..Hits::default()
        };
        let draw_state = DrawState {
            geometry,
            workspace_color,
            panes: &panes,
            split_configured: self.notes.ui.groups.selected.len() > 1,
            hover_tab: self.notes.ui.hover_tab,
            drop_preview: self.notes.ui.drop_preview,
            file_titles: &file_titles,
            file_ids: &file_ids,
            focused,
            visible_slots: &visible_slots,
            has_workspace,
            has_tab,
        };
        let content = PanelContent {
            status: &status,
            feedback: feedback.as_deref(),
            zoom,
            conflict: conflict.as_ref(),
            local_conflict: local_conflict.as_deref(),
            trash: trash.as_ref(),
            trash_total,
            trash_index,
            transfer,
            insert_open,
            insert_scroll,
            insert_panes: &insert_panes,
            scope_pick,
            menu_open,
            menu_target,
            menu_anchor,
            menu_selected,
            line_numbers,
            live_preview,
            markdown_target,
        };
        Self::note_draw_buffer(
            &mut buffer,
            area,
            &palette,
            &draw_state,
            &content,
            &mut hits,
        );
        let overlay_rect = hits.overlay;
        self.notes.ui.hits = hits;

        let saved_cursor = frame.cursor.clone();
        let saved_graphics = std::mem::take(&mut frame.graphics);
        copy_buffer_to_frame(frame, &buffer, area);

        // Draw the focused editor last so it owns the cursor.
        let mut note_cursor = None;
        for pane in panes
            .iter()
            .filter(|pane| Some(pane.slot) != focused)
            .chain(panes.iter().filter(|pane| Some(pane.slot) == focused))
        {
            self.note_draw_slot(pane.slot, pane.scope.as_ref(), frame, pane.body, &palette);
            if self.notes.focused
                && Some(pane.slot) == focused
                && !self.notes.ui.menu
                && overlay_rect.is_none()
            {
                if let Some(scope) = pane.scope.as_ref() {
                    note_cursor = self
                        .notes
                        .editor(scope)
                        .and_then(|editor| editor.note_ime_cursor(pane.body));
                }
            }
            if pane.body.y == pane.tab_strip.y {
                copy_buffer_region(frame, &buffer, area, pane.tab_strip);
            }
        }
        if let Some(preview) = self.notes.ui.drop_preview {
            split::copy_drop_preview(frame, &buffer, area, preview);
        }
        if let Some(rect) = overlay_rect {
            copy_buffer_region(frame, &buffer, area, rect);
        }
        if self.notes.focused {
            frame.cursor = note_cursor;
        } else {
            frame.cursor = saved_cursor;
        }
        let added_graphics = std::mem::take(&mut frame.graphics);
        frame.graphics = saved_graphics;
        if !added_graphics.is_empty() {
            frame.graphics.extend(added_graphics);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::endpoint::{ClientEndpointId, ProfileId};
    use crate::client::shell::{tests::snapshot, ClientShellConfig};
    use crate::config::Config;
    use crate::input::TerminalKey;
    use crate::protocol::ClientShellSnapshot;
    use crossterm::event::{KeyCode, KeyModifiers};

    fn multi_scope_snapshot() -> ClientShellSnapshot {
        let mut snapshot = snapshot();
        let mut workspace = snapshot.workspaces[0].clone();
        workspace.workspace_id = "ws_2".into();
        workspace.active_tab_id = "tab_2".into();
        workspace.new_workspace_cwd = "/other".into();
        workspace.label = "other".into();
        workspace.number = 2;
        workspace.focused = false;
        snapshot.workspaces.push(workspace);
        let mut tab = snapshot.tabs[0].clone();
        tab.tab_id = "tab_2".into();
        tab.workspace_id = "ws_2".into();
        tab.label = "2".into();
        tab.number = 2;
        tab.focused = false;
        snapshot.tabs.push(tab);
        snapshot
    }

    fn shell_with(snapshot: ClientShellSnapshot) -> ClientShellState {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        shell.set_snapshot(Box::new(snapshot));
        shell
    }

    fn click_at(shell: &mut ClientShellState, point: (u16, u16), outcome: &mut ClientShellInput) {
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            assert!(shell.note_input(
                &RawInputEvent::Mouse(MouseEvent {
                    kind,
                    column: point.0,
                    row: point.1,
                    modifiers: KeyModifiers::empty(),
                }),
                outcome,
            ));
        }
    }

    fn right_click_at(
        shell: &mut ClientShellState,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) {
        for kind in [
            MouseEventKind::Down(MouseButton::Right),
            MouseEventKind::Up(MouseButton::Right),
        ] {
            assert!(shell.note_input(
                &RawInputEvent::Mouse(MouseEvent {
                    kind,
                    column: point.0,
                    row: point.1,
                    modifiers: KeyModifiers::empty(),
                }),
                outcome,
            ));
        }
    }

    #[test]
    fn editor_owns_the_row_below_the_panel_tabs() {
        let geometry = compute_geometry(Rect::new(4, 7, 36, 12), false);
        assert_eq!(geometry.header, Rect::new(4, 7, 36, 1));
        assert_eq!(geometry.content.y, 8);
    }

    #[test]
    fn editor_title_uses_global_or_current_display_name() {
        let mut snapshot = snapshot();
        snapshot.workspaces[0].label = "Project Alpha".into();
        snapshot.tabs[0].label = "Design Review".into();
        let mut shell = shell_with(snapshot);
        assert_eq!(shell.note_editor_title(&Scope::Global), "Global");
        assert_eq!(
            shell.note_editor_title(&Scope::Workspace("ws_1".into())),
            "Project Alpha"
        );
        assert_eq!(
            shell.note_editor_title(&Scope::Tab("tab_1".into())),
            "Design Review"
        );
    }

    #[test]
    fn more_menu_keeps_panel_actions_and_hidden_tabs() {
        let actions = actions_for(
            Some(Slot::Note(ScopeKind::Global)),
            false,
            36,
            &Hits::default(),
            &[],
            &[],
            false,
        );
        assert!(actions.iter().any(|(action, _)| *action == Action::Copy));
        assert!(actions.iter().any(|(action, _)| *action == Action::Insert));
        assert!(actions
            .iter()
            .any(|(action, _)| *action == Action::Transfer));
        assert!(actions.iter().any(|(action, _)| *action == Action::Trash));
        assert!(actions
            .iter()
            .any(|(action, _)| *action == Action::OpenScope(ScopeKind::Tab)));
        assert!(!actions.iter().any(|(action, _)| {
            matches!(
                action,
                Action::Save | Action::Undo | Action::Redo | Action::Find
            )
        }));
        assert!(actions
            .iter()
            .any(|(action, label)| *action == Action::ToggleLineNumbers
                && label.contains("Show line numbers")));
    }

    #[test]
    fn body_context_menu_preserves_selection_and_consumes_the_click_pair() {
        let mut shell = shell_with(snapshot());
        let scope = Scope::Global;
        shell.note_open(scope.clone());
        {
            let editor = shell.notes.editor(&scope).expect("note editor");
            editor.note_replace("alpha beta".into());
            let end = TerminalKey::new(KeyCode::End, KeyModifiers::empty());
            let left = TerminalKey::new(KeyCode::Left, KeyModifiers::SHIFT);
            let _ = editor.key(&end);
            let _ = editor.key(&left);
            assert_eq!(editor.note_selection(), 9..10);
        }

        let area = Rect::new(0, 0, 80, 24);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        shell.note_draw(&mut frame, area);
        let body = shell.notes.ui.hits.bodies[0].1;
        let point = (body.x + 1, body.y + 1);
        let mut outcome = ClientShellInput::default();
        for kind in [
            MouseEventKind::Down(MouseButton::Right),
            MouseEventKind::Up(MouseButton::Right),
        ] {
            let event = RawInputEvent::Mouse(MouseEvent {
                kind,
                column: point.0,
                row: point.1,
                modifiers: KeyModifiers::empty(),
            });
            assert!(shell.note_input(&event, &mut outcome));
        }
        assert_eq!(
            shell.notes.ui.menu_target,
            MenuTarget::Body(ScopeKind::Global)
        );
        assert_eq!(
            shell
                .notes
                .editor(&scope)
                .expect("note editor")
                .note_selection(),
            9..10
        );

        shell.note_draw(&mut frame, area);
        let cut = shell
            .notes
            .ui
            .hits
            .menu_rows
            .iter()
            .find(|hit| hit.action == Action::Cut)
            .expect("Cut row")
            .rect;
        let press = RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: cut.x,
            row: cut.y,
            modifiers: KeyModifiers::empty(),
        });
        assert!(shell.note_input(&press, &mut outcome));
        let release = RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: cut.x,
            row: cut.y,
            modifiers: KeyModifiers::empty(),
        });
        assert!(shell.note_input(&release, &mut outcome));
        assert_eq!(
            shell.notes.editor(&scope).expect("note editor").note_text(),
            "alpha bet"
        );
        assert_eq!(shell.reader_route.clipboard.as_deref(), Some("a"));
        assert!(!shell.notes.ui.capturing);
    }

    #[test]
    fn body_context_menu_split_right_selects_a_target_and_separators_are_not_hits() {
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Global);
        let area = Rect::new(0, 0, 80, 24);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        let mut outcome = ClientShellInput::default();
        shell.note_draw(&mut frame, area);

        let body = shell.notes.ui.hits.bodies[0].1;
        let point = (body.x + 1, body.y + 1);
        for kind in [
            MouseEventKind::Down(MouseButton::Right),
            MouseEventKind::Up(MouseButton::Right),
        ] {
            assert!(shell.note_input(
                &RawInputEvent::Mouse(MouseEvent {
                    kind,
                    column: point.0,
                    row: point.1,
                    modifiers: KeyModifiers::empty(),
                }),
                &mut outcome,
            ));
        }
        shell.note_draw(&mut frame, area);

        let separator = *shell
            .notes
            .ui
            .hits
            .menu_separators
            .first()
            .expect("context menu separator");
        let separator_point = (separator.x + separator.width / 2, separator.y);
        assert!(!shell
            .notes
            .ui
            .hits
            .menu_rows
            .iter()
            .any(|hit| v_contains(hit.rect, separator_point)));
        click_at(&mut shell, separator_point, &mut outcome);
        assert!(shell.notes.ui.menu);

        let split_right = shell
            .notes
            .ui
            .hits
            .menu_rows
            .iter()
            .find(|hit| hit.action == Action::OpenSplit(SplitAxis::Columns))
            .expect("Split right row")
            .rect;
        click_at(&mut shell, (split_right.x + 1, split_right.y), &mut outcome);
        assert_eq!(
            shell.notes.ui.menu_target,
            MenuTarget::SplitTargets {
                kind: ScopeKind::Global,
                axis: SplitAxis::Columns,
            }
        );
        shell.note_draw(&mut frame, area);

        let workspace = shell
            .notes
            .ui
            .hits
            .menu_rows
            .iter()
            .find(|hit| {
                hit.action
                    == Action::Split {
                        axis: SplitAxis::Columns,
                        target: Slot::Note(ScopeKind::Workspace),
                        file_id: None,
                    }
            })
            .expect("Workspace split target")
            .rect;
        click_at(&mut shell, (workspace.x + 1, workspace.y), &mut outcome);
        assert!(!shell.notes.ui.menu);

        shell.note_draw(&mut frame, area);
        assert_eq!(shell.notes.ui.hits.dividers[0].axis, SplitAxis::Columns);
        assert_eq!(
            shell.notes.ui.selected(1),
            Some(Slot::Note(ScopeKind::Workspace))
        );
        assert!(shell.notes.ui.hits.bodies.len() > 1);
        assert_eq!(
            shell.note_visible_slots(),
            vec![
                Slot::Note(ScopeKind::Global),
                Slot::Note(ScopeKind::Workspace)
            ]
        );
    }

    #[test]
    fn escape_unfocuses_notes_without_closing_split_and_menu_escape_has_priority() {
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Global);
        let area = Rect::new(0, 0, 80, 24);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        let mut outcome = ClientShellInput::default();
        shell.note_draw(&mut frame, area);
        shell.note_split_to(
            SplitAxis::Columns,
            Slot::Note(ScopeKind::Workspace),
            &mut outcome,
        );
        shell.note_draw(&mut frame, area);
        assert!(shell.notes.ui.hits.bodies.len() > 1);

        shell.note_open_menu(MenuTarget::More, None);
        let escape = RawInputEvent::Key(TerminalKey::new(KeyCode::Esc, KeyModifiers::empty()));
        assert!(shell.note_input(&escape, &mut outcome));
        assert!(!shell.notes.ui.menu);
        assert!(shell.notes.focused);

        assert!(!shell.note_input(&escape, &mut outcome));
        assert!(shell.notes.visible);
        assert!(!shell.notes.focused);
        assert_eq!(
            shell.notes.ui.selected(1),
            Some(Slot::Note(ScopeKind::Workspace))
        );
        assert_eq!(
            shell.note_visible_slots(),
            vec![
                Slot::Note(ScopeKind::Global),
                Slot::Note(ScopeKind::Workspace)
            ]
        );
    }

    #[test]
    fn file_body_and_more_menu_close_split_file_without_closing_document() {
        let mut shell = shell_with(snapshot());
        shell.note_open(Scope::Global);
        for title in ["first.md", "second.md"] {
            shell.notes.files.insert_document(
                &ClientEndpointId::Local,
                title.into(),
                FilePreview::note(title.into(), title.into()),
                false,
            );
        }
        let second_id = shell
            .notes
            .files
            .id_at(&ClientEndpointId::Local, 1)
            .expect("second file identity");
        let area = Rect::new(0, 0, 100, 30);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        let mut outcome = ClientShellInput::default();
        shell.note_draw(&mut frame, area);
        shell.note_split_to(SplitAxis::Columns, Slot::File(1), &mut outcome);
        shell.note_draw(&mut frame, area);

        let secondary = shell.notes.ui.hits.bodies[1].1;
        assert!(!secondary.is_empty());
        let point = (secondary.x + 1, secondary.y + 1);
        assert_eq!(
            shell.note_menu_target_at(point),
            Some(MenuTarget::FileBody {
                kind: ScopeKind::Global,
                index: 1,
                id: second_id,
            })
        );
        right_click_at(&mut shell, point, &mut outcome);
        shell.note_draw(&mut frame, area);
        assert!(shell.note_menu_actions().iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                action: Action::CloseView,
                ..
            }
        )));
        shell.note_close_menu();

        shell.note_open_menu(MenuTarget::More, None);
        assert!(shell
            .note_menu_actions()
            .iter()
            .any(|entry| matches!(entry, MenuEntry::Action { action: Action::Merge, label } if label == "Close split")));
        shell.note_execute_action(Action::Merge, &mut outcome);

        assert!(shell.notes.visible);
        assert_eq!(shell.notes.ui.selected(1), None);
        assert_eq!(
            shell.note_visible_slots(),
            vec![Slot::Note(ScopeKind::Global)]
        );
        assert_eq!(
            shell
                .notes
                .files
                .preview(&ClientEndpointId::Local, 1)
                .map(|preview| preview.note_text()),
            Some("second.md")
        );
    }

    #[test]
    fn outside_click_closes_context_menu_and_consumes_release() {
        let mut shell = shell_with(snapshot());
        shell.note_open(Scope::Global);
        let area = Rect::new(0, 0, 80, 24);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        shell.note_draw(&mut frame, area);
        let body = shell.notes.ui.hits.bodies[0].1;
        let mut outcome = ClientShellInput::default();
        for kind in [
            MouseEventKind::Down(MouseButton::Right),
            MouseEventKind::Up(MouseButton::Right),
        ] {
            assert!(shell.note_input(
                &RawInputEvent::Mouse(MouseEvent {
                    kind,
                    column: body.x + 1,
                    row: body.y + 1,
                    modifiers: KeyModifiers::empty(),
                }),
                &mut outcome,
            ));
        }
        assert!(shell.notes.ui.menu);
        assert!(shell.note_input(
            &RawInputEvent::Key(TerminalKey::new(KeyCode::Esc, KeyModifiers::empty())),
            &mut outcome,
        ));
        assert!(!shell.notes.ui.menu);
        for kind in [
            MouseEventKind::Down(MouseButton::Right),
            MouseEventKind::Up(MouseButton::Right),
        ] {
            assert!(shell.note_input(
                &RawInputEvent::Mouse(MouseEvent {
                    kind,
                    column: body.x + 1,
                    row: body.y + 1,
                    modifiers: KeyModifiers::empty(),
                }),
                &mut outcome,
            ));
        }
        assert!(shell.notes.ui.menu);

        let outside = (
            body.right().saturating_sub(1),
            body.bottom().saturating_sub(1),
        );
        assert!(shell.note_input(
            &RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: outside.0,
                row: outside.1,
                modifiers: KeyModifiers::empty(),
            }),
            &mut outcome,
        ));
        assert!(!shell.notes.ui.menu);
        assert!(shell.note_input(
            &RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: outside.0,
                row: outside.1,
                modifiers: KeyModifiers::empty(),
            }),
            &mut outcome,
        ));
        assert!(!shell.notes.ui.capturing);
    }

    #[test]
    fn scope_menu_pins_the_tag_target_for_trash_actions() {
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Tab("tab_1".into()));
        shell.note_record_target(ScopeKind::Workspace, "ws_2".into());
        let area = Rect::new(0, 0, 80, 24);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        shell.note_draw(&mut frame, area);
        let tag = shell
            .notes
            .ui
            .hits
            .tabs
            .iter()
            .find(|hit| hit.kind == ScopeKind::Workspace)
            .expect("Workspace tag")
            .rect;
        let point = (tag.x + 1, tag.y);
        let mut outcome = ClientShellInput::default();
        let right_down = RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: point.0,
            row: point.1,
            modifiers: KeyModifiers::empty(),
        });
        assert!(shell.note_input(&right_down, &mut outcome));
        let right_up = RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Right),
            column: point.0,
            row: point.1,
            modifiers: KeyModifiers::empty(),
        });
        assert!(shell.note_input(&right_up, &mut outcome));
        assert_eq!(
            shell.notes.ui.menu_scope,
            Some((ScopeKind::Workspace, Scope::Workspace("ws_2".into())))
        );
        assert_eq!(shell.notes.ui.active, ScopeKind::Tab);

        shell
            .snapshot
            .as_mut()
            .expect("snapshot")
            .focused_workspace_id = Some("ws_2".into());
        shell.note_draw(&mut frame, area);
        let trash = shell
            .notes
            .ui
            .hits
            .menu_rows
            .iter()
            .find(|hit| hit.action == Action::Trash)
            .expect("Trash row")
            .rect;
        let click = RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: trash.x,
            row: trash.y,
            modifiers: KeyModifiers::empty(),
        });
        assert!(shell.note_input(&click, &mut outcome));
        assert_eq!(
            shell.notes.ui.dialog_scope,
            Some((ScopeKind::Workspace, Scope::Workspace("ws_2".into())))
        );
        assert_eq!(shell.notes.ui.active, ScopeKind::Tab);
        assert!(shell.note_input(
            &RawInputEvent::Mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: trash.x,
                row: trash.y,
                modifiers: KeyModifiers::empty(),
            }),
            &mut outcome,
        ));
    }

    #[test]
    fn context_menu_gates_markdown_actions_on_the_selected_file_identity() {
        let body = menu_actions_for(
            MenuTarget::Body(ScopeKind::Global),
            MenuContext {
                focused: Some(Slot::Note(ScopeKind::Global)),
                split_visible: false,
                editor_width: 40,
                hits: &Hits::default(),
                file_titles: &[],
                file_ids: &[],
                line_numbers: true,
                live_preview: true,
                markdown_target: None,
                zoom: false,
                visible_slots: &[],
                has_workspace: true,
                has_tab: true,
            },
        );
        let body_labels: Vec<_> = body
            .iter()
            .filter_map(MenuEntry::label)
            .map(str::trim)
            .collect();
        assert_eq!(
            body_labels,
            vec![
                "Split right ›",
                "Split down ›",
                "Zoom",
                "Undo  Ctrl+Z",
                "Redo  Ctrl+Y",
                "Cut  Ctrl+X",
                "Copy  Ctrl+C",
                "Paste  Ctrl+V",
                "Select all  Ctrl+A",
                "Insert into terminal",
                "Transfer",
                "✓ Live preview",
                "✓ Show line numbers",
                "Close view",
                "Trash",
                "Open G",
                "Open W",
                "Open T",
                "Hide panel",
            ]
        );
        assert_eq!(menu_action_count(&body), 19);
        assert_eq!(
            body.iter()
                .filter(|row| **row == MenuEntry::Separator)
                .count(),
            7
        );
        let rows = menu_rows(&body);
        assert_eq!(
            rows.iter()
                .filter(|row| matches!(row, NativeContextMenuRow::Separator))
                .count(),
            7
        );
        assert_eq!(menu_selected_row(&body, 3), 4);
        assert_eq!(menu_action_at(&body, 3), Some(Action::Undo));
        assert_eq!(menu_action_at(&body, 13), Some(Action::CloseView));

        let visible = [Slot::Note(ScopeKind::Global), Slot::File(1)];
        let titles = vec!["open.md".to_owned(), "shown.md".to_owned()];
        let ids = vec![Some(41), Some(42)];
        let split_targets = menu_actions_for(
            MenuTarget::SplitTargets {
                kind: ScopeKind::Global,
                axis: SplitAxis::Rows,
            },
            MenuContext {
                focused: Some(Slot::Note(ScopeKind::Global)),
                split_visible: true,
                editor_width: 40,
                hits: &Hits::default(),
                file_titles: &titles,
                file_ids: &ids,
                line_numbers: false,
                live_preview: false,
                markdown_target: None,
                zoom: false,
                visible_slots: &visible,
                has_workspace: true,
                has_tab: false,
            },
        );
        assert_eq!(
            split_targets,
            vec![
                MenuEntry::action(
                    Action::Split {
                        axis: SplitAxis::Rows,
                        target: Slot::Note(ScopeKind::Workspace),
                        file_id: None,
                    },
                    "Workspace",
                ),
                MenuEntry::action(
                    Action::Split {
                        axis: SplitAxis::Rows,
                        target: Slot::File(0),
                        file_id: Some(41),
                    },
                    "File: open.md",
                ),
            ]
        );

        let titles = vec!["README.md".to_owned()];
        let ids = vec![Some(7)];
        let scope_actions = menu_actions_for(
            MenuTarget::Scope(ScopeKind::Workspace),
            MenuContext {
                focused: Some(Slot::Note(ScopeKind::Tab)),
                split_visible: false,
                editor_width: 40,
                hits: &Hits::default(),
                file_titles: &titles,
                file_ids: &ids,
                line_numbers: false,
                live_preview: false,
                markdown_target: Some((0, 7, true)),
                zoom: false,
                visible_slots: &[],
                has_workspace: true,
                has_tab: true,
            },
        );
        assert!(scope_actions.iter().any(|entry| {
            matches!(entry, MenuEntry::Action { action, .. } if *action
            == Action::ImportTo {
                kind: ScopeKind::Workspace,
                index: 0,
                id: 7,
            })
        }));
        assert!(scope_actions.iter().any(|entry| {
            matches!(entry, MenuEntry::Action { action, .. } if *action
            == Action::ExportTo {
                kind: ScopeKind::Workspace,
                index: 0,
                id: 7,
            })
        }));
        assert!(scope_actions.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                action: Action::Transfer,
                ..
            }
        )));
        let readonly_actions = menu_actions_for(
            MenuTarget::Scope(ScopeKind::Workspace),
            MenuContext {
                focused: Some(Slot::Note(ScopeKind::Tab)),
                split_visible: false,
                editor_width: 40,
                hits: &Hits::default(),
                file_titles: &titles,
                file_ids: &ids,
                line_numbers: false,
                live_preview: false,
                markdown_target: Some((0, 7, false)),
                zoom: false,
                visible_slots: &[],
                has_workspace: true,
                has_tab: true,
            },
        );
        assert!(readonly_actions.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                action: Action::ImportTo { .. },
                ..
            }
        )));
        assert!(!readonly_actions.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                action: Action::ExportTo { .. },
                ..
            }
        )));
        let invalid_target = menu_actions_for(
            MenuTarget::Scope(ScopeKind::Workspace),
            MenuContext {
                focused: Some(Slot::Note(ScopeKind::Tab)),
                split_visible: false,
                editor_width: 40,
                hits: &Hits::default(),
                file_titles: &titles,
                file_ids: &ids,
                line_numbers: false,
                live_preview: false,
                markdown_target: Some((0, 8, true)),
                zoom: false,
                visible_slots: &[],
                has_workspace: true,
                has_tab: true,
            },
        );
        assert!(!invalid_target.iter().any(|entry| matches!(
            entry,
            MenuEntry::Action {
                action: Action::ImportTo { .. } | Action::ExportTo { .. },
                ..
            }
        )));
    }

    #[test]
    fn opening_and_closing_menu_discards_stale_hit_rows() {
        let mut shell = shell_with(snapshot());
        shell.note_open(Scope::Global);
        let rect = Rect::new(2, 3, 4, 1);
        shell.notes.ui.hits.menu_rows.push(ActionHit {
            index: 0,
            rect,
            action: Action::Cut,
        });
        shell.notes.ui.hits.menu_box = rect;

        shell.note_open_menu(MenuTarget::Body(ScopeKind::Global), Some((4, 5)));
        assert!(shell.notes.ui.hits.menu_rows.is_empty());
        assert!(shell.notes.ui.hits.menu_box.is_empty());
        shell.notes.ui.hits.area = Rect::new(0, 0, 80, 24);
        shell.notes.ui.hits.menu_box = Rect::new(2, 3, 12, 5);
        shell
            .notes
            .ui
            .hits
            .menu_separators
            .push(Rect::new(3, 5, 10, 1));
        let mut outcome = ClientShellInput::default();
        click_at(&mut shell, (4, 5), &mut outcome);
        assert!(shell.notes.ui.menu);

        shell.notes.ui.hits.menu_rows.push(ActionHit {
            index: 0,
            rect,
            action: Action::Cut,
        });
        shell.notes.ui.hits.menu_box = rect;
        shell.note_close_menu();
        assert!(shell.notes.ui.hits.menu_rows.is_empty());
        assert!(shell.notes.ui.hits.menu_separators.is_empty());
        assert!(shell.notes.ui.hits.menu_box.is_empty());
    }

    #[test]
    fn close_panel_restores_terminal_and_consumes_mouse_release() {
        let mut shell = shell_with(snapshot());
        shell.last_composed_size = Some((80, 24));
        shell.note_open(Scope::Global);
        let layout = shell.layout(80, 24);
        let area = layout.notes;
        let mut frame = FrameData::from_ratatui_buffer_with_hyperlinks(
            &Buffer::empty(Rect::new(0, 0, 80, 24)),
            None,
            &[],
        );
        shell.note_draw(&mut frame, area);
        let mut outcome = ClientShellInput::default();
        let header = shell.notes.ui.hits.headers[0].1;
        right_click_at(&mut shell, (header.right() - 1, header.y), &mut outcome);
        shell.note_draw(&mut frame, area);
        let close = shell
            .notes
            .ui
            .hits
            .menu_rows
            .iter()
            .find(|hit| hit.action == Action::HidePanel)
            .expect("Hide panel")
            .rect;

        let down = RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: close.x,
            row: close.y,
            modifiers: KeyModifiers::empty(),
        });
        assert!(shell.note_input(&down, &mut outcome));
        assert!(!shell.notes.visible);

        let release = RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: close.x,
            row: close.y,
            modifiers: KeyModifiers::empty(),
        });
        assert!(shell.note_input(&release, &mut outcome));
        assert!(!shell.notes.visible);
        assert!(outcome.resize);
        assert!(!shell.notes.ui.capturing);
    }

    #[test]
    fn explicit_context_target_stays_until_focus_changes_then_follows() {
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Workspace("ws_2".into()));
        assert_eq!(
            shell.note_scope_for(ScopeKind::Workspace),
            Some(Scope::Workspace("ws_2".into()))
        );
        assert_eq!(
            shell.note_note_target(),
            Some((ScopeKind::Workspace, Scope::Workspace("ws_2".into())))
        );

        shell
            .snapshot
            .as_mut()
            .expect("snapshot")
            .focused_workspace_id = Some("ws_2".into());
        assert_eq!(
            shell.note_scope_for(ScopeKind::Workspace),
            Some(Scope::Workspace("ws_2".into()))
        );
        assert!(shell.notes.ui.workspace_target.is_none());
        shell
            .snapshot
            .as_mut()
            .expect("snapshot")
            .focused_workspace_id = Some("ws_1".into());
        assert_eq!(
            shell.note_scope_for(ScopeKind::Workspace),
            Some(Scope::Workspace("ws_1".into()))
        );

        shell.note_open(Scope::Tab("tab_2".into()));
        assert_eq!(
            shell.note_scope_for(ScopeKind::Tab),
            Some(Scope::Tab("tab_2".into()))
        );
        assert_eq!(
            shell.note_note_target(),
            Some((ScopeKind::Tab, Scope::Tab("tab_2".into())))
        );
        shell.snapshot.as_mut().expect("snapshot").focused_tab_id = Some("tab_2".into());
        assert_eq!(
            shell.note_scope_for(ScopeKind::Tab),
            Some(Scope::Tab("tab_2".into()))
        );
        assert!(shell.notes.ui.tab_target.is_none());
        shell.snapshot.as_mut().expect("snapshot").focused_tab_id = Some("tab_1".into());
        assert_eq!(
            shell.note_scope_for(ScopeKind::Tab),
            Some(Scope::Tab("tab_1".into()))
        );
    }

    #[test]
    fn closed_explicit_target_never_falls_back_or_writes_another_scope() {
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Workspace("ws_2".into()));
        shell
            .snapshot
            .as_mut()
            .expect("snapshot")
            .workspaces
            .retain(|workspace| workspace.workspace_id != "ws_2");
        assert_eq!(shell.note_scope_for(ScopeKind::Workspace), None);
        assert_eq!(shell.note_note_target(), None);
        shell.note_execute_action(Action::Save, &mut ClientShellInput::default());
        assert!(!shell
            .notes
            .session
            .sync
            .queued_commands()
            .iter()
            .any(|command| matches!(command, crate::protocol::files::notes::Command::Write(_))));

        shell.note_open(Scope::Tab("tab_2".into()));
        shell
            .snapshot
            .as_mut()
            .expect("snapshot")
            .tabs
            .retain(|tab| tab.tab_id != "tab_2");
        assert_eq!(shell.note_scope_for(ScopeKind::Tab), None);
        assert_eq!(shell.note_note_target(), None);
    }

    #[test]
    fn explicit_targets_are_endpoint_isolated() {
        let local = ClientEndpointId::Local;
        let remote = ClientEndpointId::Ssh(ProfileId::generate());
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Workspace("ws_2".into()));
        assert_eq!(
            shell.note_scope_for(ScopeKind::Workspace),
            Some(Scope::Workspace("ws_2".into()))
        );

        shell.active_endpoint_id = remote.clone();
        assert_eq!(
            shell.note_scope_for(ScopeKind::Workspace),
            Some(Scope::Workspace("ws_1".into()))
        );
        shell.notes.bind(&remote);
        assert_eq!(
            shell.note_scope_for(ScopeKind::Workspace),
            Some(Scope::Workspace("ws_1".into()))
        );

        shell.active_endpoint_id = local.clone();
        shell.notes.bind(&local);
        assert_eq!(
            shell.note_scope_for(ScopeKind::Workspace),
            Some(Scope::Workspace("ws_2".into()))
        );
    }

    #[test]
    fn transfer_and_insert_capture_the_selection_range() {
        let mut shell = shell_with(multi_scope_snapshot());
        let scope = Scope::Global;
        shell.note_open(scope.clone());
        {
            let editor = shell.notes.editor(&scope).expect("note editor");
            editor.note_replace("alpha beta".into());
            let end = TerminalKey::new(KeyCode::End, KeyModifiers::empty());
            let _ = editor.key(&end);
            let left = TerminalKey::new(KeyCode::Left, KeyModifiers::SHIFT);
            let _ = editor.key(&left);
            assert_eq!(editor.note_selection(), 9..10);
        }
        assert_eq!(shell.note_range(&scope, true), (9, 10));
        assert_eq!(shell.note_range(&scope, false), (0, 10));
        assert_eq!(shell.note_editor_text(&scope).as_deref(), Some("a"));

        shell.note_execute_action(Action::Insert, &mut ClientShellInput::default());
        assert_eq!(
            shell
                .notes
                .ui
                .insert
                .as_ref()
                .map(|state| state.text.as_str()),
            Some("a")
        );
        shell.notes.ui.insert = None;

        {
            let editor = shell.notes.editor(&scope).expect("note editor");
            let escape = TerminalKey::new(KeyCode::Esc, KeyModifiers::empty());
            let _ = editor.key(&escape);
            assert!(editor.note_selection().is_empty());
        }
        assert_eq!(shell.note_range(&scope, true), (0, 0));
        assert_eq!(
            shell.note_editor_text(&scope).as_deref(),
            Some("alpha beta")
        );
    }

    #[test]
    fn split_focus_keeps_scope_tabs_in_independent_groups() {
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Workspace("ws_1".into()));
        let area = Rect::new(0, 0, 80, 24);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        shell.note_draw(&mut frame, area);

        let mut outcome = ClientShellInput::default();
        shell.note_split_to(SplitAxis::Rows, Slot::Note(ScopeKind::Tab), &mut outcome);
        shell.note_draw(&mut frame, area);
        let main_tabs = shell
            .notes
            .ui
            .hits
            .tabs
            .iter()
            .filter(|hit| hit.group == 0)
            .map(|hit| hit.kind)
            .collect::<Vec<_>>();
        let secondary_tabs = shell
            .notes
            .ui
            .hits
            .tabs
            .iter()
            .filter(|hit| hit.group == 1)
            .map(|hit| hit.kind)
            .collect::<Vec<_>>();
        assert_eq!(main_tabs, vec![ScopeKind::Global, ScopeKind::Workspace]);
        assert_eq!(secondary_tabs, vec![ScopeKind::Tab]);

        shell.notes.ui.focus = 0;
        shell.note_draw(&mut frame, area);
        shell.notes.ui.focus = 1;
        shell.note_draw(&mut frame, area);
        assert_eq!(
            shell
                .notes
                .ui
                .groups
                .group_of(TabId::Note(ScopeKind::Workspace)),
            Some(0)
        );
        assert_eq!(
            shell.notes.ui.groups.group_of(TabId::Note(ScopeKind::Tab)),
            Some(1)
        );
        assert_eq!(
            shell.notes.ui.selected(0),
            Some(Slot::Note(ScopeKind::Workspace))
        );
    }

    #[test]
    fn dragging_tabs_splits_and_moves_them_between_groups() {
        fn send_mouse(shell: &mut ClientShellState, kind: MouseEventKind, point: (u16, u16)) {
            assert!(shell.note_input(
                &RawInputEvent::Mouse(MouseEvent {
                    kind,
                    column: point.0,
                    row: point.1,
                    modifiers: KeyModifiers::empty(),
                }),
                &mut ClientShellInput::default(),
            ));
        }

        fn drag_tab(shell: &mut ClientShellState, start: Rect, target: (u16, u16)) {
            let origin = (start.x + start.width / 2, start.y);
            send_mouse(shell, MouseEventKind::Down(MouseButton::Left), origin);
            send_mouse(shell, MouseEventKind::Drag(MouseButton::Left), target);
            send_mouse(shell, MouseEventKind::Up(MouseButton::Left), target);
        }

        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Global);
        let area = Rect::new(0, 0, 80, 24);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        shell.note_draw(&mut frame, area);
        let workspace = shell
            .notes
            .ui
            .hits
            .tabs
            .iter()
            .find(|hit| hit.kind == ScopeKind::Workspace)
            .map(|hit| hit.rect)
            .expect("workspace tab");
        let content = shell.notes.ui.hits.content;
        drag_tab(
            &mut shell,
            workspace,
            (content.right() - 1, content.y + content.height / 2),
        );
        assert_eq!(
            shell.notes.ui.selected(1),
            Some(Slot::Note(ScopeKind::Workspace))
        );

        shell.note_draw(&mut frame, area);
        let global = shell
            .notes
            .ui
            .hits
            .tabs
            .iter()
            .find(|hit| hit.kind == ScopeKind::Global)
            .map(|hit| hit.rect)
            .expect("global tab");
        let secondary_group = shell.notes.ui.hits.headers[1].1;
        drag_tab(
            &mut shell,
            global,
            (secondary_group.x + 1, secondary_group.y),
        );
        assert_eq!(
            shell
                .notes
                .ui
                .groups
                .group_of(TabId::Note(ScopeKind::Global)),
            Some(1)
        );

        shell.note_draw(&mut frame, area);
        let workspace = shell
            .notes
            .ui
            .hits
            .tabs
            .iter()
            .find(|hit| hit.kind == ScopeKind::Workspace)
            .map(|hit| hit.rect)
            .expect("workspace tab in secondary group");
        let main_group = shell.notes.ui.hits.headers[0].1;
        drag_tab(&mut shell, workspace, (main_group.x + 1, main_group.y));
        assert_eq!(
            shell
                .notes
                .ui
                .groups
                .group_of(TabId::Note(ScopeKind::Workspace)),
            Some(0)
        );
        assert_eq!(
            shell.notes.ui.selected(0).expect("first group"),
            Slot::Note(ScopeKind::Workspace)
        );
        assert_eq!(
            shell.notes.ui.selected(1),
            Some(Slot::Note(ScopeKind::Global))
        );
        assert_eq!(
            shell
                .notes
                .ui
                .groups
                .group_of(TabId::Note(ScopeKind::Global)),
            Some(1)
        );
    }

    #[test]
    fn right_edge_wraps_the_stack_and_preserves_its_divider() {
        let mut shell = shell_with(multi_scope_snapshot());
        let mut outcome = ClientShellInput::default();
        let area = Rect::new(0, 0, 80, 30);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        let global = Slot::Note(ScopeKind::Global);
        let workspace = Slot::Note(ScopeKind::Workspace);
        let tab = Slot::Note(ScopeKind::Tab);
        shell.note_open(Scope::Global);
        shell.note_draw(&mut frame, area);
        shell.note_split_to(SplitAxis::Rows, tab, &mut outcome);
        shell.notes.ui.tree.resize(1, 35);
        shell.note_draw(&mut frame, area);
        let lower = shell.notes.ui.hits.headers[1].1;
        shell.note_drop_slot(workspace, (lower.x, lower.y), &mut outcome);
        shell.note_draw(&mut frame, area);
        let edge = (area.right() - 1, lower.y + 2);
        let preview = shell
            .note_drop_preview_for(workspace, edge)
            .expect("right edge");
        let top_height = shell.notes.ui.hits.bodies[0].1.height;
        shell.note_drop_slot(workspace, edge, &mut outcome);
        shell.note_draw(&mut frame, area);
        assert_eq!(shell.note_visible_slots(), vec![global, tab, workspace]);
        let hits = &shell.notes.ui.hits;
        assert_eq!(hits.bodies[0].1.height, top_height);
        assert_eq!(hits.bodies[2].1, preview.rect);
        assert_eq!(preview.rect.height, hits.content.height + 1);
        assert_eq!(hits.bodies[0].1.right(), hits.bodies[1].1.right());
        assert_eq!(shell.note_focused_slot(), Some(workspace));
        shell.note_close_slot_view(tab, &mut outcome);
        assert_eq!(shell.note_visible_slots(), vec![global, workspace]);
    }

    #[test]
    fn closing_either_split_group_merges_tabs_and_preserves_survivor_selection() {
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Workspace("ws_1".into()));
        let area = Rect::new(0, 0, 80, 24);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        shell.note_draw(&mut frame, area);
        let mut outcome = ClientShellInput::default();
        shell.note_split_to(SplitAxis::Rows, Slot::Note(ScopeKind::Tab), &mut outcome);

        shell.note_close_group(1, &mut outcome);
        assert_eq!(
            shell.notes.ui.selected(0).expect("first group"),
            Slot::Note(ScopeKind::Workspace)
        );
        assert_eq!(shell.notes.ui.selected(1), None);
        assert_eq!(
            shell.notes.ui.groups.group_of(TabId::Note(ScopeKind::Tab)),
            Some(0)
        );

        shell.note_split_to(SplitAxis::Rows, Slot::Note(ScopeKind::Tab), &mut outcome);
        shell.note_close_group(0, &mut outcome);
        assert_eq!(
            shell.notes.ui.selected(0).expect("first group"),
            Slot::Note(ScopeKind::Tab)
        );
        assert_eq!(shell.notes.ui.selected(1), None);
        assert_eq!(
            shell
                .notes
                .ui
                .groups
                .group_of(TabId::Note(ScopeKind::Workspace)),
            Some(0)
        );
    }

    #[test]
    fn file_group_membership_survives_index_shift_after_close() {
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Global);
        for title in ["first.md", "second.md"] {
            shell.notes.files.insert_document(
                &ClientEndpointId::Local,
                title.into(),
                FilePreview::note(title.into(), title.into()),
                false,
            );
        }
        let first_id = shell
            .notes
            .files
            .id_at(&ClientEndpointId::Local, 0)
            .expect("first file identity");
        let second_id = shell
            .notes
            .files
            .id_at(&ClientEndpointId::Local, 1)
            .expect("second file identity");
        let file_ids = shell.note_file_ids(2);
        shell.notes.ui.ensure_group_tabs(&file_ids);
        shell.notes.ui.groups.append(TabId::File(second_id));
        shell.notes.ui.tree.wrap(SplitAxis::Columns);
        shell.notes.ui.focus = 1;

        assert!(shell.notes.files.close_index(&ClientEndpointId::Local, 0));
        let remaining_ids = shell.note_file_ids(1);
        shell
            .notes
            .ui
            .file_tab_closed(0, Some(first_id), &remaining_ids);

        assert_eq!(shell.notes.ui.selected(1), Some(Slot::File(0)));
        assert_eq!(
            shell.notes.ui.groups.group_of(TabId::File(second_id)),
            Some(1)
        );
        assert_eq!(shell.notes.ui.groups.group_of(TabId::File(first_id)), None);
        assert_eq!(shell.notes.ui.focus, 1);
    }

    #[test]
    fn safe_insert_accepts_one_line_and_rejects_control_or_breaks() {
        assert_eq!(safe_insert_text("plain text"), Ok("plain text"));
        assert!(safe_insert_text("one\ntwo").is_err());
        assert!(safe_insert_text("one\rtwo").is_err());
        assert!(safe_insert_text("bell\u{7}").is_err());
        assert!(safe_insert_text("tab\t").is_err());
        assert!(safe_insert_text("").is_err());
    }

    #[test]
    fn stale_overflow_file_entry_does_not_select_a_replacement_tab() {
        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Global);
        for title in ["a.md", "b.md"] {
            shell.notes.files.insert_document(
                &ClientEndpointId::Local,
                title.into(),
                FilePreview::note(title.into(), title.into()),
                false,
            );
        }
        let id = shell
            .notes
            .files
            .id_at(&ClientEndpointId::Local, 1)
            .expect("file identity");
        assert!(shell.notes.files.close_index(&ClientEndpointId::Local, 0));
        shell.notes.files.insert_document(
            &ClientEndpointId::Local,
            "replacement.md".into(),
            FilePreview::note("replacement.md".into(), "replacement".into()),
            false,
        );
        shell.note_execute_action(
            Action::OpenFile { index: 1, id },
            &mut ClientShellInput::default(),
        );
        assert!(!matches!(shell.note_focused_slot(), Some(Slot::File(_))));
        assert_eq!(
            shell.notes.ui.feedback.as_deref(),
            Some("File changed; reopen menu")
        );
    }

    #[test]
    fn geometry_collapses_split_when_narrow() {
        let mut tree = tree::Tree::default();
        tree.wrap(SplitAxis::Columns);
        assert!(tree.layout(Rect::new(0, 0, 20, 12)).is_none());
        let wide = tree.layout(Rect::new(0, 0, 60, 20)).expect("wide");
        assert_eq!(wide.bodies.len(), 2);
        assert_eq!(wide.dividers[0].rect.width, 1);
    }

    #[test]
    fn split_scope_titles_use_display_names_and_follow_focus() {
        assert_eq!(scope_title_prefix(ScopeKind::Global, true, "Global"), None);
        assert_eq!(
            scope_title_prefix(ScopeKind::Workspace, false, "repo"),
            None
        );
        assert_eq!(
            scope_title_prefix(ScopeKind::Workspace, true, "repo"),
            Some("Workspace")
        );
        assert_eq!(scope_title_prefix(ScopeKind::Tab, true, "1"), Some("Tab"));
        assert_eq!(
            scope_title_prefix(ScopeKind::Workspace, true, "Workspace · repo"),
            None
        );

        let mut shell = shell_with(multi_scope_snapshot());
        shell.note_open(Scope::Workspace("ws_1".into()));
        let area = Rect::new(0, 0, 80, 24);
        let mut frame =
            FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
        shell.note_draw(&mut frame, area);
        shell.note_split_to(
            SplitAxis::Rows,
            Slot::Note(ScopeKind::Tab),
            &mut ClientShellInput::default(),
        );
        assert_eq!(
            shell.note_note_target().map(|(kind, _)| kind),
            Some(ScopeKind::Tab)
        );
        shell.notes.ui.focus_slot(Slot::Note(ScopeKind::Workspace));
        assert_eq!(
            shell.note_note_target().map(|(kind, _)| kind),
            Some(ScopeKind::Workspace)
        );
    }

    #[test]
    fn scope_titles_use_existing_scope_colors() {
        let palette = Palette::catppuccin();
        let workspace_color = Color::Rgb(20, 80, 140);
        assert_eq!(
            scope_color(ScopeKind::Global, &palette, Some(workspace_color)),
            palette.accent
        );
        assert_eq!(
            scope_color(ScopeKind::Workspace, &palette, Some(workspace_color)),
            workspace_color
        );
        assert_eq!(
            scope_color(ScopeKind::Tab, &palette, Some(workspace_color)),
            palette.overlay1
        );
    }
}
