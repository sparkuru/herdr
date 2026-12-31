//! Client-local editor groups. The terminal tree and its PTYs remain server owned.
use super::*;
#[cfg(test)]
mod tests;
use crate::raw_input::RawInputEvent;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use file_preview::FilePreview;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    endpoint: ClientEndpointId,
    boot: String,
    workspace: String,
    tab: String,
}

#[derive(PartialEq)]
pub(super) struct EditorPathDrop {
    scope: Scope,
    group: usize,
    id: u64,
    offset: usize,
}

#[derive(Default)]
struct Group {
    anchor: String,
    tabs: Vec<u64>,
    active: u64,
    temporary: Option<u64>,
    below: bool,
    reverse: bool,
    percent: u16,
}

#[derive(Default)]
struct Layout {
    groups: Vec<Group>,
    selected: usize,
    zoom: bool,
}

#[derive(Default)]
pub(super) struct Editors {
    layouts: Vec<(Scope, Layout)>,
    focused: Option<Scope>,
    pending: Option<(Scope, String)>,
    capture: Option<Gesture>,
    hover: Option<(Scope, usize, Button)>,
    click: Option<(u64, Instant)>,
    pub(super) image: Option<(ClientEndpointId, u64)>,
}

#[derive(Clone)]
enum Gesture {
    Resize(usize, Rect),
    Tab(usize, u64),
    Body(usize),
    Action,
}

#[derive(Clone, Copy)]
struct Tile {
    group: usize,
    area: Rect,
    divider: Rect,
    original: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Tab(u64),
    Prev,
    Next,
    Layout,
    Close,
}

enum LayoutAction {
    Axis,
    Swap,
    Zoom,
}

const MIN_WIDTH: u16 = 18;
const MIN_HEIGHT: u16 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuRegion {
    Body,
    Tab,
    Layout,
}

/// Capture a document and its client scope on right-down, before changing focus.
#[derive(Debug)]
pub(super) struct MenuTarget {
    scope: Scope,
    generation: Option<u64>,
    id: u64,
    group: usize,
    anchor: String,
    below: bool,
    reverse: bool,
    zoom: bool,
    text: bool,
    editable: bool,
    selection: std::ops::Range<usize>,
    selected_text: String,
    region: MenuRegion,
}

impl MenuTarget {
    pub(super) fn groups(&self) -> Vec<Vec<ClientContextMenuItem<'static>>> {
        use ClientContextMenuAction as Action;
        let item = |label, action| ClientContextMenuItem { label, action };
        let mut groups = Vec::new();
        let position = match (self.below, self.reverse) {
            (false, false) => "Move left of terminal",
            (false, true) => "Move right of terminal",
            (true, false) => "Move above terminal",
            (true, true) => "Move below terminal",
        };
        let split = match (self.below, self.reverse) {
            (true, false) => "Split right",
            (true, true) => "Split left",
            (false, false) => "Split below",
            (false, true) => "Split above",
        };
        groups.push(vec![
            item(split, Action::EditorAxis),
            item(position, Action::EditorSwap),
            item(
                if self.zoom {
                    "Restore size"
                } else {
                    "Maximize editor"
                },
                Action::EditorZoom,
            ),
        ]);
        if self.region == MenuRegion::Body && self.text {
            groups.extend(file_preview::document_menu_groups(
                self.text,
                self.editable,
                !self.selection.is_empty(),
            ));
        }
        if self.region != MenuRegion::Layout {
            groups.push(vec![item("Close tab", Action::EditorClose)]);
        }
        groups
    }

    pub(super) fn activate(
        self,
        shell: &mut ClientShellState,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        if shell.editor_scope().as_ref() != Some(&self.scope)
            || shell.active_snapshot_generation != self.generation
        {
            return;
        }
        let Some(layout) = shell.editor_layout() else {
            return;
        };
        let Some(_) = layout.groups.get(self.group).filter(|group| {
            group.anchor == self.anchor
                && group.tabs.contains(&self.id)
                && (self.region != MenuRegion::Body || group.active == self.id)
                && group.below == self.below
                && group.reverse == self.reverse
                && layout.zoom == self.zoom
        }) else {
            return;
        };
        let group = self.group;
        let Some(tile) = shell
            .editor_tiles()
            .into_iter()
            .find(|tile| tile.group == group)
        else {
            return;
        };
        let Some(index) = shell.editor_index(self.id) else {
            return;
        };
        use ClientContextMenuAction as Action;
        if matches!(
            action,
            Action::DocumentFind
                | Action::EditorUndo
                | Action::EditorRedo
                | Action::EditorCut
                | Action::EditorCopy
                | Action::EditorPaste
                | Action::EditorSelectAll
        ) {
            let Some(preview) = shell.panel_files_preview_by_id(&shell.active_endpoint_id, self.id)
            else {
                return;
            };
            if self.region != MenuRegion::Body
                || !self.text
                || !preview.document_text_actions_available()
                || (matches!(
                    action,
                    Action::EditorUndo
                        | Action::EditorRedo
                        | Action::EditorCut
                        | Action::EditorPaste
                ) && (!self.editable || !preview.document_text_mutations_available()))
            {
                return;
            }
            if matches!(
                action,
                Action::EditorCut | Action::EditorCopy | Action::EditorPaste
            ) {
                let selection = preview.note_selection();
                if selection != self.selection
                    || preview.note_text().get(selection) != Some(self.selected_text.as_str())
                    || (matches!(action, Action::EditorCut | Action::EditorCopy)
                        && self.selection.is_empty())
                {
                    return;
                }
            }
        }
        match action {
            Action::EditorAxis => {
                shell.editor_layout_action(tile, LayoutAction::Axis);
                outcome.resize = true;
            }
            Action::EditorSwap => {
                shell.editor_layout_action(tile, LayoutAction::Swap);
                outcome.resize = true;
            }
            Action::EditorZoom => {
                shell.editor_layout_action(tile, LayoutAction::Zoom);
                outcome.resize = true;
            }
            Action::EditorClose
            | Action::DocumentFind
            | Action::EditorUndo
            | Action::EditorRedo
            | Action::EditorCut
            | Action::EditorCopy
            | Action::EditorPaste
            | Action::EditorSelectAll => {
                if action == Action::EditorClose && self.region == MenuRegion::Layout {
                    return;
                }
                // A dirty close confirmation and text operations must be visible
                // on the exact tab captured when the menu was opened.
                if let Some(layout) = shell.editor_layout_mut() {
                    layout.selected = group;
                    layout.groups[group].active = self.id;
                }
                shell.focus_editor();
                match action {
                    Action::EditorClose => {
                        shell.activate_editor_control(tile, Button::Close);
                        outcome.resize = true;
                    }
                    Action::DocumentFind
                    | Action::EditorUndo
                    | Action::EditorRedo
                    | Action::EditorCut
                    | Action::EditorCopy
                    | Action::EditorPaste
                    | Action::EditorSelectAll => {
                        let Some(key) = file_preview::document_menu_key(action) else {
                            return;
                        };
                        shell.note_file_input(
                            index,
                            &RawInputEvent::Key(crate::input::TerminalKey::new(
                                KeyCode::Char(key),
                                KeyModifiers::CONTROL,
                            )),
                            outcome,
                        );
                    }
                    _ => {}
                }
            }
            _ => return,
        }
        outcome.repaint = true;
    }
}

fn carve(area: &mut Rect, group: &Group, index: usize) -> Option<Tile> {
    let original = *area;
    let (len, min) = if group.below {
        (area.height, MIN_HEIGHT)
    } else {
        (area.width, MIN_WIDTH)
    };
    if len < 2 * min + 1 || area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        return None;
    }
    let size = ((u32::from(len) * u32::from(group.percent) / 100) as u16).clamp(min, len - min - 1);
    let mut editor = original;
    let mut divider = original;
    if group.below {
        editor.height = size;
        area.height = len - size - 1;
        divider.height = 1;
        if group.reverse {
            divider.y = editor.bottom();
            area.y = divider.bottom()
        } else {
            divider.y = area.bottom();
            editor.y = divider.bottom()
        }
    } else {
        editor.width = size;
        area.width = len - size - 1;
        divider.width = 1;
        if group.reverse {
            divider.x = editor.right();
            area.x = divider.right()
        } else {
            divider.x = area.right();
            editor.x = divider.right()
        }
    }
    Some(Tile {
        group: index,
        area: editor,
        divider,
        original,
    })
}

impl Layout {
    fn tiles(&self, terminals: &mut [(String, Rect)]) -> Vec<Tile> {
        let mut tiles = vec![];
        for (i, g) in self.groups.iter().enumerate() {
            let idx = terminals
                .iter()
                .position(|(id, _)| id == &g.anchor)
                .unwrap_or(0);
            let Some((_, rect)) = terminals.get_mut(idx) else {
                break;
            };
            if let Some(tile) = carve(rect, g, i) {
                tiles.push(tile)
            }
        }
        tiles
    }

    fn remove(&mut self, id: u64) {
        let Some(i) = self.groups.iter().position(|g| g.tabs.contains(&id)) else {
            return;
        };
        let g = &mut self.groups[i];
        g.tabs.retain(|t| *t != id);
        if g.temporary == Some(id) {
            g.temporary = None;
        }
        if g.tabs.is_empty() {
            self.groups.remove(i);
            if i < self.selected || self.selected >= self.groups.len() {
                self.selected = self.selected.saturating_sub(1)
            }
            if self.groups.is_empty() {
                self.zoom = false
            }
        } else if g.active == id {
            g.active = g.tabs[0];
        }
    }
}

impl ClientShellState {
    fn editor_scope_is_current(&self, scope: &Scope) -> bool {
        self.snapshot.as_deref().is_some_and(|snapshot| {
            scope.endpoint == self.active_endpoint_id
                && scope.boot == snapshot.boot_id
                && Some(&scope.workspace) == snapshot.focused_workspace_id.as_ref()
                && Some(&scope.tab) == snapshot.focused_tab_id.as_ref()
        })
    }

    fn editor_scope(&self) -> Option<Scope> {
        let s = self.snapshot.as_deref()?;
        Some(Scope {
            endpoint: self.active_endpoint_id.clone(),
            boot: s.boot_id.clone(),
            workspace: s.focused_workspace_id.clone()?,
            tab: s.focused_tab_id.clone()?,
        })
    }

    fn editor_layout(&self) -> Option<&Layout> {
        if self.editors.layouts.is_empty() {
            return None;
        }
        let s = self.snapshot.as_deref()?;
        self.editors
            .layouts
            .iter()
            .find(|(k, _)| {
                k.endpoint == self.active_endpoint_id
                    && k.boot == s.boot_id
                    && Some(&k.workspace) == s.focused_workspace_id.as_ref()
                    && Some(&k.tab) == s.focused_tab_id.as_ref()
            })
            .map(|(_, l)| l)
    }

    fn editor_layout_mut(&mut self) -> Option<&mut Layout> {
        let scope = self.editor_scope()?;
        self.editors
            .layouts
            .iter_mut()
            .find(|(k, _)| k == &scope)
            .map(|(_, l)| l)
    }

    pub(super) fn editor_active(&self) -> bool {
        self.editor_layout().is_some_and(|l| !l.groups.is_empty())
    }

    pub(super) fn editor_blocks_patch(&self) -> bool {
        // Accepted terminal patch rows are already checked against each
        // terminal's inner rect. Only zoom or a pending change can overlap.
        self.editor_layout()
            .is_some_and(|l| l.zoom || self.projection_supported() && !self.projection_ready())
    }

    pub(super) fn editor_focused(&self) -> bool {
        self.editors.focused.is_some()
            && self.editors.focused == self.editor_scope()
            && self.editor_active()
            && self.file_preview.is_none()
            && !self.notes.focused
            && !self.ports.focused
    }

    pub(crate) fn last_editor_id(&self) -> Option<u64> {
        let l = self.editor_layout()?;
        Some(l.groups.get(l.selected)?.active)
    }

    pub(crate) fn editor_projection(&self) -> Vec<(String, Rect)> {
        let Some(l) = self.editor_layout().filter(|l| !l.groups.is_empty()) else {
            return vec![];
        };
        if !self.projection_supported() {
            return vec![];
        }
        let mut terminals = self.editor_baseline();
        if l.tiles(&mut terminals).is_empty() {
            return vec![];
        }
        terminals
    }

    // Older endpoints can resize exactly one terminal surface. Never crop a PTY.
    pub(super) fn reserve_editor_space(&self, layout: &mut ClientShellLayout) {
        if !self.editor_active() || self.projection_supported() {
            return;
        }
        if let Some(l) = self.editor_layout() {
            let mut terminal = [(String::new(), layout.pane_surface)];
            l.tiles(&mut terminal);
            layout.pane_surface = terminal[0].1;
        }
    }

    fn editor_tiles(&self) -> Vec<Tile> {
        let Some(l) = self.editor_layout().filter(|l| !l.groups.is_empty()) else {
            return vec![];
        };
        let Some((cols, rows)) = self.last_composed_size else {
            return vec![];
        };
        let bounds = self.layout_without_editor(cols, rows).pane_surface;
        if bounds.width < MIN_WIDTH || bounds.height < MIN_HEIGHT {
            return vec![];
        }
        if self.projection_supported() && !self.projection_ready() {
            return vec![];
        }
        if l.zoom {
            return vec![Tile {
                group: l.selected,
                area: bounds,
                divider: Rect::default(),
                original: bounds,
            }];
        }
        if !self.projection_supported() {
            return l.tiles(&mut [(String::new(), bounds)]);
        }
        let mut terminals = self.editor_baseline();
        for (_, r) in &mut terminals {
            r.x = r.x.saturating_add(bounds.x);
            r.y = r.y.saturating_add(bounds.y);
            *r = r.intersection(bounds);
        }
        l.tiles(&mut terminals)
    }

    pub(crate) fn visible_editor_ids(&self) -> Vec<u64> {
        if self.file_preview.is_some() {
            return vec![];
        }
        let Some(l) = self.editor_layout() else {
            return vec![];
        };
        self.editor_tiles()
            .iter()
            .map(|t| l.groups[t.group].active)
            .collect()
    }

    pub(super) fn editor_drop_region(&self, point: (u16, u16)) -> Option<(Rect, usize)> {
        self.editor_tiles()
            .into_iter()
            .find(|t| contains(t.area, point))
            .map(|t| (t.area, t.group))
    }

    pub(super) fn editor_path_drop(
        &self,
        group: usize,
        area: Rect,
        point: (u16, u16),
    ) -> Option<EditorPathDrop> {
        let id = self.editor_layout()?.groups.get(group)?.active;
        let preview = self.panel_files_preview_by_id(&self.active_endpoint_id, id)?;
        let offset = preview.path_drop_offset(body(area), point)?;
        Some(EditorPathDrop {
            scope: self.editor_scope()?,
            group,
            id,
            offset,
        })
    }

    pub(super) fn insert_editor_paths(&mut self, target: EditorPathDrop, text: &str) -> bool {
        let endpoint = self.active_endpoint_id.clone();
        if !self
            .panel_files_preview_by_id_mut(&endpoint, target.id)
            .is_some_and(|preview| preview.insert_paths_at(target.offset, text))
        {
            return false;
        }
        if let Some(layout) = self.editor_layout_mut() {
            layout.selected = target.group;
        }
        self.pin_editor_tab();
        self.focus_editor();
        true
    }

    pub(crate) fn target_editor_drop(
        &mut self,
        point: (u16, u16),
        terminal: Option<String>,
    ) -> bool {
        let Some(scope) = self.editor_scope() else {
            return false;
        };
        if let Some(id) = terminal {
            if !self.projection_supported()
                && self
                    .pane_surface
                    .as_ref()
                    .is_some_and(|s| s.panes.len() > 1)
            {
                self.set_endpoint_error(
                    "Server cannot split an individual terminal. Use Split from the reader.",
                );
                return false;
            }
            if !self.can_split_editor(&id) {
                self.set_endpoint_error("Not enough room to split. Enlarge the terminal first.");
                return false;
            }
            self.editors.pending = Some((scope, id));
            return true;
        }
        let Some(tile) = self
            .editor_tiles()
            .into_iter()
            .find(|t| contains(t.area, point))
        else {
            return false;
        };
        if let Some(l) = self.editor_layout_mut() {
            l.selected = tile.group
        }
        self.editors.pending = None;
        true
    }

    pub(super) fn can_split_editor(&self, id: &str) -> bool {
        let Some((cols, rows)) = self.last_composed_size else {
            return true;
        };
        let mut area = self.layout(cols, rows).pane_surface;
        if self.projection_supported() {
            let mut terminals = self.editor_baseline();
            if let Some(l) = self.editor_layout() {
                l.tiles(&mut terminals);
            }
            if let Some((_, r)) = terminals.iter().find(|(name, _)| name == id) {
                area = *r;
            }
        }
        area.width > 2 * MIN_WIDTH && area.height >= MIN_HEIGHT
    }
}

impl ClientShellState {
    pub(super) fn editor_index(&self, id: u64) -> Option<usize> {
        self.notes.files.index_of(&self.active_endpoint_id, id)
    }

    pub(super) fn editors_have_files(&self) -> bool {
        self.editors
            .layouts
            .iter()
            .any(|(s, _)| s.endpoint == self.active_endpoint_id)
    }

    pub(super) fn is_editor_file(&self, id: u64) -> bool {
        self.editors.layouts.iter().any(|(s, l)| {
            s.endpoint == self.active_endpoint_id && l.groups.iter().any(|g| g.tabs.contains(&id))
        })
    }

    pub(super) fn forget_editor(&mut self, endpoint: &ClientEndpointId, id: u64) {
        for (s, l) in &mut self.editors.layouts {
            if s.endpoint == *endpoint {
                l.remove(id);
            }
        }
        self.editors.layouts.retain(|(_, l)| !l.groups.is_empty());
        if self
            .editors
            .image
            .as_ref()
            .is_some_and(|(e, n)| e == endpoint && *n == id)
        {
            self.editors.image = None;
            self.preview_worker.cancel();
        }
        self.editors.capture = None;
        if !self.editor_active() {
            self.editors.focused = None
        }
        self.notes_layout_resize_pending = true;
    }

    pub(crate) fn editor_image_loading(&self) -> bool {
        self.editors.image.is_some() && self.preview_worker.loading()
    }

    pub(crate) fn pin_editor_tab(&mut self) {
        if let Some(l) = self.editor_layout_mut() {
            if let Some(g) = l.groups.get_mut(l.selected) {
                if g.temporary == Some(g.active) {
                    g.temporary = None;
                }
            }
        }
    }

    pub(crate) fn activate_dropped_file(
        &mut self,
        local: bool,
        root: &str,
        title: &crate::client::remote_browser::DocumentTitle,
    ) -> bool {
        // A terminal drop explicitly requests a new split, even for an open file.
        if self.editors.pending.is_some() {
            return false;
        }
        let Some(id) = self.editor_layout().and_then(|layout| {
            layout
                .groups
                .get(layout.selected)?
                .tabs
                .iter()
                .copied()
                .find(|id| {
                    self.panel_files_preview_by_id(&self.active_endpoint_id, *id)
                        .is_some_and(|p| p.matches_drop(self, local, root, title))
                })
        }) else {
            return false;
        };
        let Some(layout) = self.editor_layout_mut() else {
            return false;
        };
        layout.groups[layout.selected].active = id;
        self.pin_editor_tab();
        true
    }

    /// Handoff reuses the document, undo stack and authorization. A temporary
    /// preview is only replaceable until a user edits, pins or moves it.
    pub(super) fn open_editor(&mut self, mut preview: FilePreview, pinned: bool) -> usize {
        let endpoint = self.active_endpoint_id.clone();
        let title = preview.file_title().to_owned();
        let Some(scope) = self.editor_scope() else {
            return self.panel_files_insert(&endpoint, title, preview, false);
        };
        self.notes.bind(&endpoint);
        let anchor = self
            .editors
            .pending
            .take()
            .filter(|(s, _)| *s == scope)
            .map(|(_, id)| id);
        let explicit = anchor.is_some();
        let anchor = anchor
            .or_else(|| self.focused_pane_id())
            .unwrap_or_default();
        if self.editor_layout().is_none() {
            self.editors
                .layouts
                .push((scope.clone(), Layout::default()));
        }
        let duplicate = self.editor_layout().and_then(|l| {
            l.groups
                .iter()
                .enumerate()
                .filter(|(i, _)| !explicit && *i == l.selected)
                .find_map(|(i, g)| {
                    g.tabs
                        .iter()
                        .copied()
                        .find(|id| {
                            self.panel_files_preview_by_id(&endpoint, *id)
                                .is_some_and(|old| old.same_document(&preview))
                        })
                        .map(|id| (i, id))
                })
        });
        preview.set_panel_view(false, true);
        if let Some((i, id)) = duplicate {
            if let Some(index) = self.editor_index(id) {
                let pinned = pinned
                    || self.editors.click.is_some_and(|(old, at)| {
                        old == id && at.elapsed() < Duration::from_millis(400)
                    });
                if let Some(old) = self.panel_files_preview_by_id_mut(&endpoint, id) {
                    old.refresh_from(preview);
                }
                if let Some(l) = self.editor_layout_mut() {
                    l.selected = i;
                    l.groups[i].active = id;
                    if pinned && l.groups[i].temporary == Some(id) {
                        l.groups[i].temporary = None;
                    }
                }
                return index;
            }
        }
        let index = self.panel_files_insert(&endpoint, title, preview, false);
        let Some(id) = self.panel_files_id_at(&endpoint, index) else {
            return index;
        };
        let Some(l) = self.editor_layout_mut() else {
            return index;
        };
        if l.groups.is_empty() || explicit {
            l.selected = l.groups.len();
            l.groups.push(Group {
                anchor,
                percent: 50,
                ..Default::default()
            });
            l.zoom = false;
        }
        let group = &mut l.groups[l.selected];
        group.tabs.push(id);
        group.active = id;
        let previous = if pinned {
            None
        } else {
            group.temporary.replace(id)
        };
        self.editors.click = Some((id, Instant::now()));
        if let Some(old) = previous {
            if self
                .panel_files_preview_by_id(&endpoint, old)
                .is_some_and(|p| !p.dirty() && !p.confirming())
            {
                self.panel_files_close_by_id(&endpoint, old);
            }
        }
        self.notes_layout_resize_pending = true;
        self.editor_index(id).unwrap_or(index)
    }
}

fn body(area: Rect) -> Rect {
    Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    )
}

fn controls(g: &Group, area: Rect) -> Vec<(Rect, Button)> {
    let mut items = Vec::new();
    let mut right = area.right();
    let arrow_width = if area.width < 32 { 1 } else { 3 };
    let layout_width = if area.width < 40 { 8 } else { 10 };
    let gap = u16::from(area.width >= 40);
    let buttons = [
        Some((Button::Close, 3)),
        Some((Button::Layout, layout_width)),
        (g.tabs.len() > 1).then_some((Button::Next, arrow_width)),
        (g.tabs.len() > 1).then_some((Button::Prev, arrow_width)),
    ];
    for (b, width) in buttons.into_iter().flatten() {
        if right.saturating_sub(area.x) < width {
            continue;
        }
        right = right.saturating_sub(width);
        items.push((Rect::new(right, area.y, width, 1), b));
        right = right.saturating_sub(gap).max(area.x);
    }
    let available = right.saturating_sub(area.x);
    let n = usize::from((available / 12).max(1)).min(g.tabs.len());
    let current = g.tabs.iter().position(|id| *id == g.active).unwrap_or(0);
    let start = current.saturating_add(1).saturating_sub(n);
    let tab_gap = u16::from(n > 1);
    let width = available.saturating_sub(tab_gap * n.saturating_sub(1) as u16) / n.max(1) as u16;
    for (i, &id) in g.tabs.iter().skip(start).take(n).enumerate() {
        items.push((
            Rect::new(area.x + i as u16 * (width + tab_gap), area.y, width, 1),
            Button::Tab(id),
        ));
    }
    items
}

fn paint(frame: &mut FrameData, buf: &Buffer, area: Rect) {
    let data = FrameData::from_ratatui_buffer_with_hyperlinks(buf, None, &[]);
    let cursor = frame.cursor.take();
    let graphics = std::mem::take(&mut frame.graphics);
    blit_pane_surface(frame, &data, area);
    frame.cursor = cursor;
    frame.graphics = graphics;
}

impl ClientShellState {
    pub(crate) fn clear_editor_drop(&mut self) {
        self.editors.pending = None
    }
    pub(super) fn editor_scope_available(&self) -> bool {
        self.editor_scope().is_some()
    }
    pub(super) fn focus_editor(&mut self) {
        self.editors.focused = self.editor_scope();
        self.notes.focused = false;
        self.ports.focused = false;
    }
    // The graphics backend owns one local image slot. Other visible pictures
    // continue to use the color thumbnail renderer.
    pub(super) fn editor_image_area(&self) -> Option<(u64, Rect)> {
        if self.file_preview.is_some()
            || !self.editor_active()
            || self.preview_graphics().is_err()
            || self.endpoint_error.is_some()
        {
            return None;
        }
        let id = self.last_editor_id()?;
        self.panel_files_preview_by_id(&self.active_endpoint_id, id)?
            .image()?;
        let selected = self.editor_layout()?.selected;
        self.editor_tiles()
            .into_iter()
            .find(|t| t.group == selected)
            .map(|t| (id, body(t.area)))
    }

    pub(super) fn draw_editors(&mut self, frame: &mut FrameData) -> Vec<Rect> {
        let mut covered = vec![];
        let endpoint = self.active_endpoint_id.clone();
        let palette = self.config.palette.clone();
        let hover = self
            .editors
            .hover
            .as_ref()
            .and_then(|(scope, group, button)| {
                self.editor_scope_is_current(scope)
                    .then_some((*group, *button))
            });
        let style = Style::default().bg(palette.panel_bg).fg(palette.overlay1);
        let cell = self.graphics_cell_size;
        let thumbnail = Err(if cell.is_known() {
            cell
        } else {
            crate::kitty_graphics::HostCellSize {
                width_px: 1,
                height_px: 2,
            }
        });
        for t in self.editor_tiles() {
            let Some(l) = self.editor_layout() else { break };
            let g = &l.groups[t.group];
            let focused = self.editor_focused() && t.group == l.selected;
            let mut header = Buffer::empty(Rect::new(0, 0, t.area.width, 1));
            let inactive_bg = if palette.surface0 == palette.panel_bg {
                palette.surface1
            } else {
                palette.surface0
            };
            let inactive = style.bg(inactive_bg).fg(palette.text);
            let control = inactive.add_modifier(Modifier::BOLD);
            header.set_style(header.area, style.fg(palette.text));
            for (r, b) in controls(g, t.area) {
                let hovered = hover == Some((t.group, b));
                let hover_bg = if palette.active_row_bg == inactive_bg {
                    palette.surface1
                } else {
                    palette.active_row_bg
                };
                let (label, mut ink) = match b {
                    Button::Tab(id) => {
                        let Some(p) = self.panel_files_preview_by_id(&endpoint, id) else {
                            continue;
                        };
                        let label = p
                            .file_title()
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or_default();
                        let mut ink = if id == g.active {
                            control.bg(palette.accent).fg(palette.accent_foreground())
                        } else {
                            inactive
                        };
                        if g.temporary == Some(id) {
                            ink = ink.add_modifier(Modifier::ITALIC)
                        }
                        (
                            format!(" {}{}", if p.dirty() { "*" } else { "" }, label),
                            ink,
                        )
                    }
                    Button::Prev => ("‹".into(), control),
                    Button::Next => ("›".into(), control),
                    Button::Layout => (
                        (if r.width >= 10 {
                            "Layout ▾"
                        } else {
                            "Layout"
                        })
                        .into(),
                        control,
                    ),
                    Button::Close => ("×".into(), control),
                };
                if hovered {
                    if matches!(b, Button::Tab(id) if id == g.active) {
                        ink = ink.add_modifier(Modifier::UNDERLINED);
                    } else {
                        ink = ink
                            .bg(hover_bg)
                            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
                    }
                }
                header.set_style(Rect::new(r.x - t.area.x, 0, r.width, 1), ink);
                let padding = u16::from(!matches!(b, Button::Tab(_)) && r.width > 1);
                let x = r.x - t.area.x + padding;
                header.set_stringn(x, 0, label, r.width.saturating_sub(padding) as usize, ink);
            }
            paint(
                frame,
                &header,
                Rect::new(t.area.x, t.area.y, t.area.width, 1),
            );
            if !t.divider.is_empty() {
                let d = t.divider;
                let mut line = Buffer::empty(Rect::new(0, 0, d.width, d.height));
                for c in line.content.iter_mut() {
                    c.set_style(style)
                        .set_symbol(if g.below { "─" } else { "│" });
                }
                paint(frame, &line, d);
                covered.push(d);
            }
            let id = g.active;
            let graphics = if t.group == l.selected && self.endpoint_error.is_none() {
                self.preview_graphics()
            } else {
                thumbnail
            };
            if let Some(p) = self.panel_files_preview_by_id_mut(&endpoint, id) {
                p.set_panel_view(focused, true);
                let saved = std::mem::take(&mut frame.graphics);
                p.compose_in(frame, body(t.area), &palette, graphics, true);
                frame.graphics = saved;
            }
            covered.push(t.area);
            if focused || self.editor_layout().is_some_and(|l| l.zoom) {
                frame.cursor = None;
            }
        }
        covered
    }

    pub(super) fn editor_input(
        &mut self,
        event: &RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !self.editor_focused()
            || self.overlay.is_some()
            || self.popup_pending
            || self.popup_terminal_id.is_some()
        {
            return false;
        }
        let Some(id) = self.last_editor_id() else {
            return false;
        };
        if !self.visible_editor_ids().contains(&id) {
            if !self.projection_supported() || self.projection_ready() {
                self.editors.focused = None;
                self.editors.capture = None;
                self.set_endpoint_error(
                    "Editor hidden. Enlarge the terminal to resume. Input returned to terminal.",
                );
                outcome.repaint = true;
            }
            return true;
        }
        let Some(index) = self.editor_index(id) else {
            return true;
        };
        let endpoint = self.active_endpoint_id.clone();
        if matches!(event,RawInputEvent::Key(k) if k.code==KeyCode::Esc)
            && self
                .panel_files_preview_by_id(&endpoint, id)
                .is_some_and(|p| !p.is_text())
        {
            self.panel_files_close_by_id(&endpoint, id);
        } else {
            self.note_file_input(index, event, outcome);
            if self
                .panel_files_preview_by_id(&endpoint, id)
                .is_some_and(|p| p.dirty())
            {
                self.pin_editor_tab()
            }
        }
        outcome.repaint = true;
        true
    }

    fn activate_editor_control(&mut self, t: Tile, b: Button) {
        let Some(l) = self.editor_layout_mut() else {
            return;
        };
        l.selected = t.group;
        let g = &mut l.groups[t.group];
        match b {
            Button::Tab(id) => {
                g.active = id;
                if self
                    .editors
                    .click
                    .is_some_and(|(old, at)| old == id && at.elapsed() < Duration::from_millis(400))
                {
                    self.pin_editor_tab();
                }
                self.editors.click = Some((id, Instant::now()));
                self.editors.capture = Some(Gesture::Tab(t.group, id));
            }
            Button::Next | Button::Prev => {
                let i = g.tabs.iter().position(|&id| id == g.active).unwrap_or(0);
                let n = g.tabs.len();
                g.active = g.tabs[(i + if matches!(b, Button::Next) { 1 } else { n - 1 }) % n];
            }
            Button::Layout => {}
            Button::Close => {
                let id = g.active;
                let endpoint = self.active_endpoint_id.clone();
                if let Some(index) = self.editor_index(id) {
                    if self.note_file_close(index) {
                        self.forget_editor(&endpoint, id);
                    }
                }
            }
        }
    }

    fn editor_layout_action(&mut self, t: Tile, action: LayoutAction) {
        let Some(l) = self.editor_layout_mut() else {
            return;
        };
        l.selected = t.group;
        let g = &mut l.groups[t.group];
        match action {
            LayoutAction::Axis => {
                if (!g.below && t.original.height > 2 * MIN_HEIGHT)
                    || (g.below && t.original.width > 2 * MIN_WIDTH)
                {
                    g.below = !g.below;
                    l.zoom = false;
                } else {
                    self.set_endpoint_error("Not enough room to change split direction")
                }
            }
            LayoutAction::Swap => g.reverse = !g.reverse,
            LayoutAction::Zoom => l.zoom = !l.zoom,
        }
    }

    fn open_editor_menu(&mut self, tile: Tile, id: u64, region: MenuRegion, point: (u16, u16)) {
        let Some(scope) = self.editor_scope() else {
            return;
        };
        let Some(layout) = self.editor_layout() else {
            return;
        };
        let Some(group) = layout
            .groups
            .get(tile.group)
            .filter(|g| g.tabs.contains(&id))
        else {
            return;
        };
        let Some(preview) = self.panel_files_preview_by_id(&self.active_endpoint_id, id) else {
            return;
        };
        let selection = if region == MenuRegion::Body {
            preview.note_selection()
        } else {
            0..0
        };
        let selected_text = preview
            .note_text()
            .get(selection.clone())
            .unwrap_or_default()
            .to_owned();
        let target = MenuTarget {
            scope,
            generation: self.active_snapshot_generation,
            id,
            group: tile.group,
            anchor: group.anchor.clone(),
            below: group.below,
            reverse: group.reverse,
            zoom: layout.zoom,
            text: preview.document_text_actions_available(),
            editable: preview.document_text_mutations_available(),
            selection,
            selected_text,
            region,
        };
        self.editors.hover = None;
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Editor(target),
            x: point.0,
            y: point.1,
            highlighted: 0,
        }));
    }

    pub(super) fn clear_editor_hover(&mut self) -> bool {
        self.editors.hover.take().is_some()
    }

    pub(super) fn update_editor_hover(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        if mouse.kind != MouseEventKind::Moved {
            return;
        }
        if self.editors.layouts.is_empty() && self.editors.hover.is_none() {
            return;
        }
        let point = (mouse.column, mouse.row);
        let next = if self.config.mouse_capture
            && self.mode == ClientShellMode::Terminal
            && self.file_preview.is_none()
            && self.overlay.is_none()
            && self.editors.capture.is_none()
        {
            self.editor_scope().and_then(|scope| {
                let layout = self.editor_layout()?;
                let tile = self
                    .editor_tiles()
                    .into_iter()
                    .find(|tile| point.1 == tile.area.y && contains(tile.area, point))?;
                let button = controls(&layout.groups[tile.group], tile.area)
                    .into_iter()
                    .find_map(|(rect, button)| contains(rect, point).then_some(button))?;
                Some((scope, tile.group, button))
            })
        } else {
            None
        };
        outcome.repaint |= self.editors.hover != next;
        self.editors.hover = next;
    }

    pub(super) fn editor_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.file_preview.is_some() || !self.editor_active() {
            self.editors.capture = None;
            return false;
        }
        if self.editors.focused.is_some() && self.editors.focused != self.editor_scope() {
            self.editors.capture = None;
            self.editors.focused = None;
        }
        let point = (mouse.column, mouse.row);
        if self.projection_supported()
            && !self.projection_ready()
            && self.editors.capture.is_none()
            && self
                .last_composed_size
                .is_some_and(|(w, h)| contains(self.layout(w, h).pane_surface, point))
        {
            return true;
        }
        let tiles = self.editor_tiles();
        let over = tiles
            .iter()
            .copied()
            .find(|t| contains(t.area, point) || contains(t.divider, point));
        if mouse.kind == MouseEventKind::Down(MouseButton::Right) {
            let Some(tile) = over else {
                return false;
            };
            if self.editors.capture.is_some() || contains(tile.divider, point) {
                self.preview_release = Some(MouseButton::Right);
                return true;
            }
            let Some(layout) = self.editor_layout() else {
                return true;
            };
            let group = &layout.groups[tile.group];
            let (id, region) = if point.1 == tile.area.y {
                match controls(group, tile.area)
                    .into_iter()
                    .find_map(|(rect, button)| contains(rect, point).then_some(button))
                {
                    Some(Button::Tab(id)) => (id, MenuRegion::Tab),
                    _ => (group.active, MenuRegion::Layout),
                }
            } else if point.1 == tile.area.y + 1 || point.1 == tile.area.bottom() - 1 {
                (group.active, MenuRegion::Layout)
            } else {
                (group.active, MenuRegion::Body)
            };
            self.open_editor_menu(tile, id, region, point);
            self.preview_release = Some(MouseButton::Right);
            outcome.repaint = true;
            return true;
        }
        let down = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        let up = mouse.kind == MouseEventKind::Up(MouseButton::Left);
        if matches!(mouse.kind, MouseEventKind::Down(_) | MouseEventKind::Up(_)) && !down && !up {
            return over.is_some() || self.editors.capture.is_some();
        }
        if down {
            self.editors.capture = None;
            if over.is_none() {
                outcome.repaint |= self.editors.focused.take().is_some();
                return false;
            }
        }
        let capture = self.editors.capture.clone();
        if up {
            self.editors.capture = None
        }
        let target = match capture {
            Some(Gesture::Tab(i, id)) => {
                if up {
                    if let Some(t) = over.filter(|t| t.group != i) {
                        if let Some(l) = self.editor_layout_mut() {
                            if l.groups.get(i).is_some_and(|g| g.tabs.contains(&id)) {
                                l.groups[t.group].tabs.push(id);
                                l.groups[t.group].active = id;
                                l.selected = t.group;
                                let g = &mut l.groups[i];
                                g.tabs.retain(|v| *v != id);
                                if let Some(first) = g.tabs.first() {
                                    g.active = *first;
                                    g.temporary = None
                                } else {
                                    l.groups.remove(i);
                                    if i < t.group {
                                        l.selected -= 1
                                    }
                                }
                            }
                        }
                    }
                    outcome.repaint = true;
                    outcome.resize = true;
                }
                return true;
            }
            Some(Gesture::Resize(i, r)) => {
                if matches!(
                    mouse.kind,
                    MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
                ) {
                    if let Some(g) = self.editor_layout_mut().and_then(|l| l.groups.get_mut(i)) {
                        let (pos, len) = if g.below {
                            (mouse.row.saturating_sub(r.y), r.height)
                        } else {
                            (mouse.column.saturating_sub(r.x), r.width)
                        };
                        let size = if g.reverse {
                            pos
                        } else {
                            len.saturating_sub(pos)
                        };
                        g.percent =
                            ((u32::from(size) * 100 / u32::from(len.max(1))).clamp(1, 99)) as u16;
                        outcome.repaint = true;
                        outcome.resize = true;
                    }
                }
                return true;
            }
            Some(Gesture::Action) => return true,
            Some(Gesture::Body(i)) => tiles.iter().copied().find(|t| t.group == i),
            None => over,
        };
        let Some(t) = target else { return false };
        if down {
            self.focus_editor();
            if let Some(l) = self.editor_layout_mut() {
                l.selected = t.group;
            }
            outcome.repaint = true;
            if contains(t.divider, point) {
                self.editors.capture = Some(Gesture::Resize(t.group, t.original));
                return true;
            }
            if mouse.row == t.area.y {
                if let Some((_, b)) = self.editor_layout().and_then(|l| {
                    controls(&l.groups[t.group], t.area)
                        .into_iter()
                        .find(|(r, _)| contains(*r, point))
                }) {
                    if b == Button::Layout {
                        if let Some(id) = self.editor_layout().map(|l| l.groups[t.group].active) {
                            self.open_editor_menu(t, id, MenuRegion::Layout, point);
                            self.preview_release = Some(MouseButton::Left);
                        }
                    } else {
                        self.editors.capture = Some(Gesture::Action);
                        self.activate_editor_control(t, b);
                        outcome.resize = true;
                    }
                } else {
                    self.editors.capture = Some(Gesture::Action);
                }
                return true;
            }
            self.editors.capture = Some(Gesture::Body(t.group));
        }
        if let Some(id) = self.editor_layout().map(|l| l.groups[t.group].active) {
            if let Some(index) = self.editor_index(id) {
                let endpoint = self.active_endpoint_id.clone();
                self.notes.files.set_editor_area(&endpoint, body(t.area));
                self.note_file_input(index, &RawInputEvent::Mouse(mouse), outcome);
            }
        }
        true
    }
}
