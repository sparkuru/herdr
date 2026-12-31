use super::groups::{TabGroup, TabId};
use super::{local_rect, v_contains, ClientShellInput, ClientShellState, Slot, SplitAxis, Ui};
use crate::app::state::Palette;
use crate::protocol::FrameData;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DropPreview {
    pub(super) group: TabGroup,
    pub(super) axis: Option<SplitAxis>,
    pub(super) rect: Rect,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Geometry {
    pub(super) header: Rect,
    pub(super) content: Rect,
    pub(super) status: Rect,
}

pub(super) fn compute_geometry(area: Rect, show_status: bool) -> Geometry {
    let mut geometry = Geometry::default();
    if area.width == 0 || area.height == 0 {
        return geometry;
    }
    let bottom = area.bottom();
    let mut y = area.y;
    geometry.header = Rect::new(area.x, y, area.width, 1);
    y = y.saturating_add(1);
    let remaining = bottom.saturating_sub(y);
    let status_height = u16::from(show_status && remaining >= 4);
    geometry.content = Rect::new(
        area.x,
        y,
        area.width,
        remaining.saturating_sub(status_height),
    );
    if status_height > 0 {
        geometry.status = Rect::new(area.x, bottom.saturating_sub(1), area.width, 1);
    }
    geometry
}

impl Ui {
    pub(super) fn selected(&self, group: TabGroup) -> Option<Slot> {
        Self::slot_for_id(*self.groups.selected.get(group)?, &self.file_ids)
    }

    pub(super) fn focused_body(&self) -> Rect {
        self.hits
            .bodies
            .iter()
            .find(|(group, _)| *group == self.focus)
            .map_or(Rect::default(), |(_, body)| *body)
    }

    pub(super) fn focus_slot(&mut self, slot: Slot) {
        if let Some(group) = self.group_for_slot(slot, &self.file_ids) {
            self.focus = group;
        }
    }

    pub(super) fn slot_id(slot: Slot, file_ids: &[Option<u64>]) -> Option<TabId> {
        match slot {
            Slot::Note(kind) => Some(TabId::Note(kind)),
            Slot::File(index) => file_ids.get(index).copied().flatten().map(TabId::File),
        }
    }

    pub(super) fn slot_for_id(id: TabId, file_ids: &[Option<u64>]) -> Option<Slot> {
        match id {
            TabId::Note(kind) => Some(Slot::Note(kind)),
            TabId::File(id) => file_ids
                .iter()
                .position(|candidate| *candidate == Some(id))
                .map(Slot::File),
        }
    }

    pub(super) fn group_for_slot(&self, slot: Slot, file_ids: &[Option<u64>]) -> Option<TabGroup> {
        let id = Self::slot_id(slot, file_ids)?;
        self.groups.group_of(id)
    }

    pub(super) fn group_slots(&self, group: TabGroup, file_ids: &[Option<u64>]) -> Vec<Slot> {
        self.groups
            .members(group)
            .iter()
            .filter_map(|id| Self::slot_for_id(*id, file_ids))
            .collect()
    }

    pub(super) fn ensure_group_tabs(&mut self, file_ids: &[Option<u64>]) {
        if self.file_ids == file_ids {
            return;
        }
        self.file_ids.clear();
        self.file_ids.extend_from_slice(file_ids);
        self.groups.retain_files(|id| file_ids.contains(&Some(id)));
        for id in file_ids.iter().copied().flatten().map(TabId::File) {
            if self.groups.group_of(id).is_none() {
                self.groups.add(self.focus, id);
            }
        }
        for group in (0..self.groups.selected.len()).rev() {
            self.repair_group(group);
        }
    }

    fn repair_group(&mut self, group: TabGroup) {
        if !self.groups.is_empty(group) {
            self.groups.repair_selection(group);
            return;
        }
        let neighbor = self.tree.prune(group);
        self.groups.prune(group);
        self.focus = match self.focus.cmp(&group) {
            std::cmp::Ordering::Equal => neighbor,
            std::cmp::Ordering::Greater => self.focus - 1,
            std::cmp::Ordering::Less => self.focus,
        };
    }

    pub(super) fn select_group_slot(&mut self, group: TabGroup, slot: Slot) {
        if let Some(id) = Self::slot_id(slot, &self.file_ids) {
            if self.groups.group_of(id) != Some(group) {
                return;
            }
            self.groups.selected[group] = id;
            self.focus = group;
            if let Slot::Note(kind) = slot {
                self.active = kind;
            }
        }
    }

    fn split_plan(&self, group: TabGroup, axis: SplitAxis) -> Option<(super::tree::Tree, Rect)> {
        let mut tree = self.tree.clone();
        if self.groups.members(group).len() == 1 {
            tree.prune(group);
        }
        tree.wrap(axis);
        let body = tree.layout(self.hits.content)?.bodies.pop()?;
        Some((tree, body))
    }

    pub(in crate::client::shell::notes) fn file_tab_closed(
        &mut self,
        _index: usize,
        _closed_id: Option<u64>,
        remaining_ids: &[Option<u64>],
    ) {
        self.ensure_group_tabs(remaining_ids);
    }
}

impl ClientShellState {
    pub(crate) fn note_visible_slots(&self) -> Vec<Slot> {
        if !self.notes.visible {
            return Vec::new();
        }
        let ui = &self.notes.ui;
        if !ui.tree.fits(ui.hits.content) {
            return ui.selected(ui.focus).into_iter().collect();
        }
        (0..ui.groups.selected.len())
            .filter_map(|group| ui.selected(group))
            .collect()
    }

    pub(crate) fn note_split_to(
        &mut self,
        axis: SplitAxis,
        target: Slot,
        outcome: &mut ClientShellInput,
    ) {
        self.note_move_slot(target, Some(axis), 0, outcome);
    }

    pub(crate) fn note_close_view(&mut self, outcome: &mut ClientShellInput) {
        if let Some(slot) = self.note_focused_slot() {
            self.note_close_slot_view(slot, outcome);
        }
    }

    pub(in crate::client::shell::notes) fn note_close_slot_view(
        &mut self,
        slot: Slot,
        outcome: &mut ClientShellInput,
    ) {
        self.bind_notes();
        let file_ids = self.note_file_ids(self.note_file_titles().len());
        if let Some(group) = self.notes.ui.group_for_slot(slot, &file_ids) {
            self.note_close_group(group, outcome);
        }
    }

    pub(super) fn note_close_group(&mut self, group: TabGroup, outcome: &mut ClientShellInput) {
        if self.notes.ui.groups.selected.len() == 1 {
            self.note_close_panel(outcome);
            return;
        }
        self.notes.flush_scheduled_notes();
        let ui = &mut self.notes.ui;
        let neighbor = ui.tree.prune(group);
        let target = neighbor + usize::from(neighbor >= group);
        ui.groups.merge_into(group, target);
        ui.groups.prune(group);
        ui.focus = neighbor;
        ui.drop_preview = None;
        ui.drag = None;
        ui.feedback = None;
        if let Some(slot) = ui.selected(neighbor) {
            self.note_load_slot(slot);
        }
        outcome.repaint = true;
    }

    pub(super) fn note_drop_preview_for(
        &self,
        source: Slot,
        point: (u16, u16),
    ) -> Option<DropPreview> {
        let ui = &self.notes.ui;
        if !self.notes.visible {
            return None;
        }
        let source_group = ui.group_for_slot(source, &ui.file_ids)?;
        let header = ui
            .hits
            .headers
            .iter()
            .copied()
            .find(|(_, rect)| v_contains(*rect, point));
        let on_tab = header.is_some()
            && (self.note_tab_hit(point).is_some() || self.note_file_tab_hit(point).is_some());
        if !on_tab {
            if let Some(axis) = drop_axis(ui.hits.content, &ui.hits.bodies, point) {
                let (_, mut rect) = ui.split_plan(source_group, axis)?;
                if matches!(source, Slot::Note(_)) {
                    // A new note group shares its tab row with the toolbar.
                    rect.y = rect.y.saturating_sub(1);
                    rect.height = rect.height.saturating_add(1);
                }
                return Some(DropPreview {
                    group: source_group,
                    axis: Some(axis),
                    rect,
                });
            }
        }
        if let Some((group, rect)) = header {
            return Some(DropPreview {
                group,
                axis: None,
                rect,
            });
        }
        let (group, rect) = ui.hits.body_at(point)?;
        Some(DropPreview {
            group,
            axis: None,
            rect,
        })
    }

    pub(super) fn note_drop_slot(
        &mut self,
        source: Slot,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) {
        if let Some(preview) = self.note_drop_preview_for(source, point) {
            self.note_move_slot(source, preview.axis, preview.group, outcome);
        } else {
            self.notes.ui.drop_preview = None;
            outcome.repaint = true;
        }
    }

    fn note_move_slot(
        &mut self,
        slot: Slot,
        axis: Option<SplitAxis>,
        target: TabGroup,
        outcome: &mut ClientShellInput,
    ) {
        self.bind_notes();
        let previous = self.current_notes_layout();
        outcome.repaint = true;
        if !self.note_slot_available(slot) {
            self.notes.ui.feedback = Some("View is no longer available".into());
            return;
        }
        let ids = self.note_file_ids(self.note_file_titles().len());
        let ui = &mut self.notes.ui;
        ui.ensure_group_tabs(&ids);
        let Some(id) = Ui::slot_id(slot, &ids) else {
            return;
        };
        let Some(source) = ui.groups.group_of(id) else {
            return;
        };
        let stays = ui.groups.members(source).len() > 1;
        if let Some(axis) = axis {
            let Some((tree, _)) = ui.split_plan(source, axis) else {
                ui.feedback = Some("Panel is too small to split".into());
                return;
            };
            ui.groups.append(id);
            if stays {
                ui.groups.repair_selection(source);
            } else {
                ui.groups.prune(source);
            }
            ui.tree = tree;
        } else if source != target {
            if !ui.groups.add(target, id) {
                return;
            }
            ui.repair_group(source);
        }
        let Some(group) = ui.groups.group_of(id) else {
            return;
        };
        ui.select_group_slot(group, slot);
        ui.drop_preview = None;
        ui.drag = None;
        ui.feedback = None;
        let fallback = if stays && group != source {
            ui.selected(source)
        } else {
            None
        };
        self.notes.visible = true;
        self.notes.focused = true;
        if let Some(fallback) = fallback {
            self.note_load_slot(fallback);
        }
        self.note_load_slot(slot);
        self.sync_notes_layout(previous, outcome);
    }

    fn note_slot_available(&mut self, slot: Slot) -> bool {
        match slot {
            Slot::Note(kind) => self.note_scope_for(kind).is_some(),
            Slot::File(index) => index < self.note_file_titles().len(),
        }
    }

    fn note_load_slot(&mut self, slot: Slot) {
        if let Slot::Note(kind) = slot {
            if let Some(scope) = self.note_scope_for(kind) {
                self.note_load_named(&scope);
            }
        }
    }
}

fn drop_axis(content: Rect, bodies: &[(TabGroup, Rect)], point: (u16, u16)) -> Option<SplitAxis> {
    if !v_contains(content, point) {
        return None;
    }
    // Include adjacent leaves on internal dividers. Reserve the center
    // for merging when a short leaf cannot fit a three-cell edge.
    let band = |span: u16, leaf: u16| {
        span.div_ceil(4)
            .min(leaf / 3)
            .max(3)
            .min((leaf.saturating_sub(1) / 2).max(1))
    };
    let right = bodies
        .iter()
        .filter(|(_, r)| {
            r.right() == content.right()
                && point.1 >= r.y.saturating_sub(2)
                && point.1 <= r.bottom()
        })
        .map(|(_, r)| r.width)
        .min()
        .unwrap_or(10);
    if content.width >= 21 && content.right() - point.0 <= band(content.width, right) {
        return Some(SplitAxis::Columns);
    }
    let bottom = bodies
        .iter()
        .filter(|(_, r)| {
            r.bottom() == content.bottom()
                && point.0 >= r.x.saturating_sub(1)
                && point.0 <= r.right()
        })
        .map(|(_, r)| r.height)
        .min()
        .unwrap_or(7);
    (content.height >= 7 && content.bottom() - point.1 <= band(content.height, bottom))
        .then_some(SplitAxis::Rows)
}

pub(super) fn draw_drop_preview(
    buffer: &mut Buffer,
    area: Rect,
    preview: DropPreview,
    palette: &Palette,
) {
    let rect = local_rect(area, preview.rect);
    if rect.is_empty() {
        return;
    }
    let style = Style::default()
        .fg(palette.accent)
        .bg(palette.panel_bg)
        .add_modifier(Modifier::BOLD);
    let mut set = |x: u16, y: u16, symbol: &str| {
        if let Some(cell) = buffer.cell_mut((x, y)) {
            cell.set_symbol(symbol).set_style(style);
        }
    };
    if rect.width == 1 {
        for y in rect.y..rect.bottom() {
            set(rect.x, y, "┃");
        }
    } else if rect.height == 1 {
        for x in rect.x..rect.right() {
            set(x, rect.y, "━");
        }
    } else {
        set(rect.x, rect.y, "┏");
        set(rect.right() - 1, rect.y, "┓");
        set(rect.x, rect.bottom() - 1, "┗");
        set(rect.right() - 1, rect.bottom() - 1, "┛");
        for x in rect.x + 1..rect.right() - 1 {
            set(x, rect.y, "━");
            set(x, rect.bottom() - 1, "━");
        }
        for y in rect.y + 1..rect.bottom() - 1 {
            set(rect.x, y, "┃");
            set(rect.right() - 1, y, "┃");
        }
    }
}

pub(super) fn copy_drop_preview(
    frame: &mut FrameData,
    buffer: &Buffer,
    area: Rect,
    preview: DropPreview,
) {
    let rect = local_rect(area, preview.rect);
    if rect.is_empty() {
        return;
    }
    let mut copy = |x: u16, y: u16| {
        super::copy_buffer_cell(
            frame,
            buffer,
            x.saturating_sub(area.x),
            y.saturating_sub(area.y),
            x,
            y,
        );
    };
    if rect.width == 1 {
        for y in rect.y..rect.bottom() {
            copy(area.x + rect.x, area.y + y);
        }
    } else if rect.height == 1 {
        for x in rect.x..rect.right() {
            copy(area.x + x, area.y + rect.y);
        }
    } else {
        for x in rect.x..rect.right() {
            copy(area.x + x, area.y + rect.y);
            copy(area.x + x, area.y + rect.bottom() - 1);
        }
        for y in rect.y + 1..rect.bottom() - 1 {
            copy(area.x + rect.x, area.y + y);
            copy(area.x + rect.right() - 1, area.y + y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Scope, ScopeKind};
    use super::*;
    use crate::client::shell::{tests::snapshot, ClientShellConfig};
    use crate::config::Config;

    #[test]
    fn moving_and_closing_groups_preserves_order_selection_and_drafts() {
        for closed_group in [0, 1] {
            let mut shell =
                ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
            shell.set_snapshot(Box::new(snapshot()));
            let scopes = [
                (Scope::Global, "global draft"),
                (Scope::Workspace("ws_1".into()), "workspace draft"),
                (Scope::Tab("tab_1".into()), "tab draft"),
            ];
            for (scope, draft) in &scopes {
                shell.note_open(scope.clone());
                shell
                    .notes
                    .editor(scope)
                    .expect("note editor")
                    .note_replace((*draft).into());
                shell.notes.changed(scope);
            }
            shell.note_open(Scope::Workspace("ws_1".into()));
            let area = Rect::new(0, 0, 80, 24);
            let mut frame =
                FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
            shell.note_draw(&mut frame, area);
            let mut outcome = ClientShellInput::default();
            let global = Slot::Note(ScopeKind::Global);
            let workspace = Slot::Note(ScopeKind::Workspace);
            let tab = Slot::Note(ScopeKind::Tab);

            shell.note_split_to(SplitAxis::Rows, global, &mut outcome);
            shell.note_move_slot(workspace, None, 1, &mut outcome);
            assert_eq!(shell.notes.ui.group_slots(1, &[]), vec![global, workspace]);
            assert_eq!(shell.notes.ui.selected(1), Some(workspace));
            assert_eq!(shell.notes.ui.selected(0), Some(tab));
            assert_eq!(shell.notes.ui.focus, 1);

            shell.note_move_slot(workspace, None, 0, &mut outcome);
            assert_eq!(shell.notes.ui.group_slots(0, &[]), vec![workspace, tab]);
            assert_eq!(shell.notes.ui.selected(0), Some(workspace));
            assert_eq!(shell.notes.ui.selected(1), Some(global));
            assert_eq!(shell.notes.ui.focus, 0);

            shell.note_close_group(closed_group, &mut outcome);
            assert_eq!(
                shell.notes.ui.group_slots(0, &[]),
                vec![global, workspace, tab]
            );
            assert_eq!(
                shell.notes.ui.selected(0),
                Some(if closed_group == 0 { global } else { workspace })
            );
            assert_eq!(shell.notes.ui.focus, 0);
            assert!(shell.notes.focused);
            for (scope, draft) in &scopes {
                assert_eq!(
                    shell
                        .notes
                        .editor(scope)
                        .expect("preserved draft")
                        .note_text(),
                    *draft
                );
            }
        }
    }

    #[test]
    fn closing_any_of_three_groups_orders_the_neighbor_and_keeps_its_selection() {
        for closed_group in 0..3 {
            let mut shell =
                ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
            shell.set_snapshot(Box::new(snapshot()));
            shell.note_open(Scope::Workspace("ws_1".into()));
            let area = Rect::new(0, 0, 80, 24);
            let mut frame =
                FrameData::from_ratatui_buffer_with_hyperlinks(&Buffer::empty(area), None, &[]);
            shell.note_draw(&mut frame, area);
            let mut outcome = ClientShellInput::default();
            let global = Slot::Note(ScopeKind::Global);
            let workspace = Slot::Note(ScopeKind::Workspace);
            let tab = Slot::Note(ScopeKind::Tab);
            shell.note_split_to(SplitAxis::Rows, global, &mut outcome);
            shell.note_split_to(SplitAxis::Rows, workspace, &mut outcome);

            shell.note_close_group(closed_group, &mut outcome);
            let (target, expected, selected) = match closed_group {
                0 => (0, vec![global, tab], global),
                1 => (0, vec![global, tab], tab),
                _ => (1, vec![global, workspace], global),
            };
            assert_eq!(shell.notes.ui.group_slots(target, &[]), expected);
            assert_eq!(shell.notes.ui.selected(target), Some(selected));
            assert_eq!(shell.notes.ui.focus, target);
        }
    }

    #[test]
    fn outer_quarter_splits_stacks_but_keeps_leaf_centers_for_merging() {
        let panel = Rect::new(12, 4, 100, 40);
        let stack = [
            (0, Rect::new(12, 4, 100, 24)),
            (1, Rect::new(12, 30, 100, 14)),
        ];
        assert_eq!(drop_axis(panel, &stack, (88, 14)), Some(SplitAxis::Columns));
        assert_eq!(drop_axis(panel, &stack, (50, 37)), None);
        for width in [50, 20] {
            let right = Rect::new(panel.right() - width, panel.y, width, panel.height);
            let columns = [(0, Rect::new(12, 4, 99 - width, 40)), (1, right)];
            let x = right.x + width / 2;
            assert_eq!(drop_axis(panel, &columns, (x, 24)), None);
            assert_eq!(drop_axis(panel, &columns, (x, 35)), Some(SplitAxis::Rows));
        }
    }
}
