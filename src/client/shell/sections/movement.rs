use super::*;
use crate::api::schema::{Method, PaneTarget};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

pub(in crate::client::shell) struct PanePress {
    workspace: Item,
    tab_id: String,
    pub(super) pane_id: String,
    pub(super) dragged: bool,
    rect: Rect,
    pub(super) bounds: Rect,
    movement: Option<DropTarget>,
}

// Keep both the visible rectangle and its identity. A refreshed list may put
// another workspace under a stationary pointer before button-up.
#[derive(PartialEq, Eq)]
pub(in crate::client::shell) struct DropTarget {
    rect: Rect,
    destination: Destination,
}

#[derive(PartialEq, Eq)]
enum Destination {
    Workspace(String),
    Background,
}

impl ClientShellState {
    fn movement_source_active(&self, item: &Item) -> bool {
        self.overlay.is_none()
            && self.outer_focused != Some(false)
            && self.config.mouse_capture
            && item.endpoint == self.active_endpoint_id
            && self.endpoint_is_online(&item.endpoint)
            && item.generation == self.active_snapshot_generation
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.boot_id == item.boot)
    }

    fn workspace_destination(&self, point: (u16, u16), origin: Option<&str>) -> Option<DropTarget> {
        if contains(self.hits.workspace_scrollbar, point)
            || contains(self.hits.global_launcher, point)
        {
            return None;
        }
        let (rect, id) = if origin.is_some() && contains(self.hits.new_workspace, point) {
            (self.hits.new_workspace, "new")
        } else {
            let hit = self
                .hits
                .workspaces
                .iter()
                .find(|w| contains(w.rect, point))?;
            if hit.endpoint_id != self.active_endpoint_id
                || Some(hit.workspace_id.as_str()) == origin
                || hit
                    .group_toggle
                    .as_ref()
                    .is_some_and(|(r, _)| contains(*r, point))
            {
                return None;
            }
            let target = self.sidebar_item(&hit.endpoint_id, SPACES, &hit.workspace_id)?;
            if !self.movement_source_active(&target) || !self.sidebar_item_current(&target) {
                return None;
            }
            (hit.rect, hit.workspace_id.as_str())
        };
        Some(DropTarget {
            rect,
            destination: Destination::Workspace(id.to_owned()),
        })
    }

    // sidebar_gesture already checks sidebar_item_current on drag and release.
    pub(super) fn sidebar_drop_target(&self, item: &Item, point: (u16, u16)) -> Option<DropTarget> {
        if item.hidden || item.section == SPACES || !self.movement_source_active(item) {
            return None;
        }
        if item.section == BACKGROUND {
            if !self.advertises_pool_method("agent.attach.v1")
                || !crate::terminal::TerminalId::valid_str(&item.id)
            {
                return None;
            }
            return self.workspace_destination(point, None);
        }
        let snapshot = self.snapshot.as_deref()?;
        let agent = snapshot.agents.iter().find(|a| a.pane_id == item.id)?;
        if !snapshot.panes.iter().any(|p| {
            p.pane_id == item.id && p.workspace_id == agent.workspace_id && p.tab_id == agent.tab_id
        }) {
            return None;
        }
        if contains(self.hits.background_zone(), point)
            && self.advertises_pool_method("agent.background.v1")
            && self.advertises_pool_method("agent.pool.v1")
        {
            return Some(DropTarget {
                rect: self.hits.background_zone(),
                destination: Destination::Background,
            });
        }
        self.pane_destination(point, &agent.workspace_id)
    }

    fn pane_destination(&self, point: (u16, u16), workspace: &str) -> Option<DropTarget> {
        let hits = &self.hits.sections;
        if self.advertises_pool_method("agent.background.v1")
            && self.advertises_pool_method("agent.pool.v1")
            && !contains(hits.refresh, point)
        {
            let header = if hits.headings[BACKGROUND].is_empty() {
                self.hits.background_zone()
            } else {
                hits.headings[BACKGROUND]
            };
            if let Some(rect) = [header, hits.lists[BACKGROUND]]
                .into_iter()
                .find(|r| contains(*r, point))
            {
                return Some(DropTarget {
                    rect,
                    destination: Destination::Background,
                });
            }
        }
        if !self.advertises_pool_method("pane.relocate.v1") {
            return None;
        }
        self.workspace_destination(point, Some(workspace))
    }

    pub(in crate::client::shell) fn press_pane_move(&mut self, hit: &PaneHit) -> bool {
        if self.mode != ClientShellMode::Terminal
            || self.file_preview.is_some()
            || hit.popup
            || !(self.advertises_pool_method("pane.relocate.v1")
                || (self.advertises_pool_method("agent.background.v1")
                    && self.advertises_pool_method("agent.pool.v1")))
        {
            return false;
        }
        let Some(pane) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.panes.iter().find(|p| p.pane_id == hit.pane_id))
        else {
            return false;
        };
        let Some(workspace) =
            self.sidebar_item(&self.active_endpoint_id, SPACES, &pane.workspace_id)
        else {
            return false;
        };
        let press = PanePress {
            workspace,
            tab_id: pane.tab_id.clone(),
            pane_id: pane.pane_id.clone(),
            dragged: false,
            rect: hit.rect,
            bounds: self.hits.sidebar_divider,
            movement: None,
        };
        if !self.pane_move_current(&press) {
            return false;
        }
        self.sections.pane_press = Some(press);
        true
    }

    fn pane_move_current(&self, press: &PanePress) -> bool {
        let Some(s) = self.snapshot.as_deref() else {
            return false;
        };
        self.mode == ClientShellMode::Terminal
            && self.file_preview.is_none()
            && self.popup_terminal_id.is_none()
            && !self.popup_pending
            && self.movement_source_active(&press.workspace)
            && self.sidebar_item_current(&press.workspace)
            && press.bounds == self.hits.sidebar_divider
            && self.pane_surface_generation == self.active_snapshot_generation
            && self.pane_surface.as_ref().is_some_and(|surface| {
                surface.boot_id == s.boot_id
                    && surface.projection_revision == s.revision
                    && surface.panes.iter().any(|p| p.pane_id == press.pane_id)
            })
            && s.focused_workspace_id.as_ref() == Some(&press.workspace.id)
            && s.focused_tab_id.as_ref() == Some(&press.tab_id)
            && s.panes.iter().any(|p| {
                p.pane_id == press.pane_id
                    && p.workspace_id == press.workspace.id
                    && p.tab_id == press.tab_id
            })
            && self
                .hits
                .panes
                .iter()
                .any(|p| p.pane_id == press.pane_id && p.rect == press.rect)
    }

    pub(in crate::client::shell) fn pane_move_gesture(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let release = mouse.kind == MouseEventKind::Up(MouseButton::Left);
        if !release && mouse.kind != MouseEventKind::Drag(MouseButton::Left) {
            return false;
        }
        let Some(mut press) = self.sections.pane_press.take() else {
            return false;
        };
        if !self.pane_move_current(&press) {
            outcome.repaint = true;
            return true;
        }
        let target = self.pane_destination((mouse.column, mouse.row), &press.workspace.id);
        outcome.repaint |= release || !press.dragged || target != press.movement;
        if !release {
            press.dragged = true;
            press.movement = target;
            self.sections.pane_press = Some(press);
        } else if let Some(target) = target.filter(|t| Some(t) == press.movement.as_ref()) {
            self.finish_pane_move(&press.pane_id, target, outcome);
        }
        true
    }

    pub(super) fn finish_sidebar_move(
        &mut self,
        item: &Item,
        target: DropTarget,
        outcome: &mut ClientShellInput,
    ) {
        if item.section != BACKGROUND {
            self.finish_pane_move(&item.id, target, outcome);
            return;
        }
        if let Destination::Workspace(id) = target.destination {
            if self.attach_background(&item.id, &id, outcome) {
                self.focus_after_drop(outcome);
            }
        }
    }

    fn finish_pane_move(
        &mut self,
        pane_id: &str,
        target: DropTarget,
        outcome: &mut ClientShellInput,
    ) {
        let queued = match target.destination {
            Destination::Background => self.push_endpoint_method_with_kind(
                Method::AgentBackground(PaneTarget {
                    pane_id: pane_id.to_owned(),
                }),
                PendingEndpointKind::Generic,
                outcome,
            ),
            Destination::Workspace(id) => self.relocate_pane(pane_id, &id, outcome),
        };
        if queued {
            self.focus_after_drop(outcome);
        }
    }

    fn focus_after_drop(&mut self, outcome: &mut ClientShellInput) {
        // The server focuses the appended tab. Let its next snapshot reveal it
        // instead of guessing the new public ID or queueing another focus.
        self.pending_agent_reveal = None;
        self.dock_focus_when_ready = false;
        self.set_dock_focused(false, outcome);
    }

    pub(in crate::client::shell) fn tab_source_current(&self, press: &ClientTabPress) -> bool {
        press.bounds == self.hits.sidebar_divider
            && press.source.as_ref().is_some_and(|source| {
                self.movement_source_active(source)
                    && self.endpoint_boot_id(&source.endpoint) == Some(source.boot.as_str())
                    && self.endpoints.iter().any(|e| {
                        e.endpoint_id == source.endpoint
                            && e.snapshot_generation == source.generation
                    })
            })
            && self.snapshot.as_ref().is_some_and(|s| {
                s.focused_workspace_id.as_ref() == Some(&press.workspace_id)
                    && s.tabs
                        .iter()
                        .any(|t| t.workspace_id == press.workspace_id && t.tab_id == press.tab_id)
            })
    }

    fn tab_destination(&self, press: &ClientTabPress, point: (u16, u16)) -> Option<DropTarget> {
        if !self.advertises_pool_method("tab.move.v1") || !self.tab_source_current(press) {
            return None;
        }
        self.workspace_destination(point, Some(&press.workspace_id))
    }

    pub(in crate::client::shell) fn update_tab_destination(&mut self, point: (u16, u16)) {
        let target = self
            .tab_press
            .as_ref()
            .and_then(|p| self.tab_destination(p, point));
        if let Some(press) = &mut self.tab_press {
            press.movement = target;
        }
    }

    pub(in crate::client::shell) fn finish_tab_move(
        &mut self,
        press: &ClientTabPress,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        let Some(target) = self.tab_destination(press, point) else {
            return;
        };
        let Destination::Workspace(id) = &target.destination else {
            return;
        };
        if press.movement.as_ref() == Some(&target) && self.relocate_tab(&press.tab_id, id, outcome)
        {
            self.focus_after_drop(outcome);
        }
    }

    pub(in crate::client::shell) fn movement_highlight(&self) -> Option<Rect> {
        let (bounds, target) = if let Some(p) = &self.sections.pane_press {
            (p.bounds, p.movement.as_ref()?)
        } else if let Some(p) = &self.sections.press {
            (p.bounds, p.movement.as_ref()?)
        } else {
            let p = self.tab_press.as_ref()?;
            (p.bounds, p.movement.as_ref()?)
        };
        if bounds != self.hits.sidebar_divider
            || self.overlay.is_some()
            || self.outer_focused == Some(false)
        {
            return None;
        }
        // A repaint can replace rows even without a new mouse event.
        let visible = match &target.destination {
            Destination::Background => {
                let hits = &self.hits.sections;
                if self.sections.press.is_some() || hits.headings[BACKGROUND].is_empty() {
                    target.rect == self.hits.background_zone()
                } else {
                    target.rect == hits.headings[BACKGROUND]
                        || target.rect == hits.lists[BACKGROUND]
                }
            }
            Destination::Workspace(id) if id == "new" => target.rect == self.hits.new_workspace,
            Destination::Workspace(id) => self.hits.workspaces.iter().any(|hit| {
                hit.endpoint_id == self.active_endpoint_id
                    && hit.workspace_id == *id
                    && hit.rect == target.rect
            }),
        };
        visible.then_some(target.rect)
    }

    pub(in crate::client::shell) fn cancel_movement(
        &mut self,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.sections.pane_press.is_none()
            && self.tab_press.is_none()
            && self.sections.press.is_none()
        {
            return false;
        }
        self.sections.pane_press = None;
        self.tab_press = None;
        self.sections.press = None;
        self.workspace_press = None;
        self.chrome_drag = None;
        outcome.repaint = true;
        true
    }
}
