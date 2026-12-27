use super::*;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

impl Item {
    pub(super) fn new(
        endpoint: &ClientShellEndpoint,
        section: usize,
        id: &str,
        hidden: bool,
    ) -> Option<Self> {
        Some(Self {
            endpoint: endpoint.endpoint_id.clone(),
            section,
            id: id.to_owned(),
            hidden,
            boot: endpoint.snapshot.as_ref()?.boot_id.clone(),
            generation: endpoint.snapshot_generation,
        })
    }
}

impl ClientShellState {
    pub(in crate::client::shell) fn sidebar_item(
        &self,
        endpoint: &ClientEndpointId,
        section: usize,
        id: &str,
    ) -> Option<Item> {
        let e = self.endpoints.iter().find(|e| &e.endpoint_id == endpoint)?;
        Item::new(e, section, id, false)
    }

    pub(in crate::client::shell) fn sidebar_item_at(&self, point: (u16, u16)) -> Option<Item> {
        if let Some((_, item)) = self
            .hits
            .sections
            .rows
            .iter()
            .find(|(r, _)| contains(*r, point))
        {
            return Some(item.clone());
        }
        if let Some(w) = self
            .hits
            .workspaces
            .iter()
            .find(|w| contains(w.rect, point))
        {
            return self.sidebar_item(&w.endpoint_id, SPACES, &w.workspace_id);
        }
        if let Some((_, e, id)) = self
            .hits
            .endpoint_agents
            .iter()
            .find(|(r, _, _)| contains(*r, point))
        {
            return self.sidebar_item(e, AGENTS, id);
        }
        let (_, id) = self.hits.agents.iter().find(|(r, _)| contains(*r, point))?;
        self.sidebar_item(&self.active_endpoint_id, AGENTS, id)
    }

    pub(in crate::client::shell) fn sidebar_item_current(&self, item: &Item) -> bool {
        let Some(e) = self
            .endpoints
            .iter()
            .find(|e| e.endpoint_id == item.endpoint)
        else {
            return false;
        };
        let Some(s) = e.snapshot.as_deref() else {
            return false;
        };
        if s.boot_id != item.boot || e.snapshot_generation != item.generation {
            return false;
        }
        if item.section == BACKGROUND {
            return !self.sections.pool_failed
                && item.endpoint == self.active_endpoint_id
                && e.status == ClientEndpointStatus::Online
                && self.advertises_pool_method("agent.pool.v1")
                && self.sections.pool.iter().any(|m| m.terminal_id == item.id);
        }
        if self
            .sections
            .prefs
            .hidden(&item.endpoint, item.section, &item.id)
            != item.hidden
        {
            return false;
        }
        if item.section == SPACES {
            s.workspaces.iter().any(|w| w.workspace_id == item.id)
        } else {
            s.agents.iter().any(|a| {
                a.pane_id == item.id
                    && !self
                        .sections
                        .prefs
                        .hidden(&item.endpoint, SPACES, &a.workspace_id)
            })
        }
    }

    pub(in crate::client::shell) fn set_sidebar_hidden(
        &mut self,
        item: &Item,
        hide: bool,
        outcome: &mut ClientShellInput,
    ) {
        if item.section == BACKGROUND || item.hidden == hide || !self.sidebar_item_current(item) {
            return;
        }
        self.sections
            .prefs
            .set_hidden(&item.endpoint, item.section, &item.id, hide);
        if item.section == SPACES && hide {
            if self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|w| w.matches(&item.endpoint, &item.id))
            {
                self.navigate_workspace_id = None;
            }
            let next = self
                .snapshot
                .as_deref()
                .filter(|s| {
                    item.endpoint == self.active_endpoint_id
                        && s.focused_workspace_id.as_ref() == Some(&item.id)
                })
                .and_then(|s| {
                    let visible =
                        |id: &str| !self.sections.prefs.hidden(&item.endpoint, SPACES, id);
                    self.sections
                        .recent
                        .iter()
                        .find(|(e, id)| {
                            e == &item.endpoint
                                && visible(id)
                                && s.workspaces.iter().any(|w| w.workspace_id == *id)
                        })
                        .map(|(_, id)| id.clone())
                        .or_else(|| {
                            let current = s
                                .workspaces
                                .iter()
                                .position(|w| w.workspace_id == item.id)?;
                            s.workspaces
                                .iter()
                                .enumerate()
                                .filter(|(_, w)| visible(&w.workspace_id))
                                .min_by_key(|(i, _)| i.abs_diff(current))
                                .map(|(_, w)| w.workspace_id.clone())
                        })
                });
            if let Some(id) = next {
                self.focus_or_activate(
                    item.endpoint.clone(),
                    ClientEndpointFocusTarget::Workspace(id),
                    outcome,
                );
            }
        }
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
    }

    pub(in crate::client::shell) fn unhide_all(
        &mut self,
        section: usize,
        outcome: &mut ClientShellInput,
    ) {
        for endpoint in &self.endpoints {
            if let Some(sets) = self
                .sections
                .prefs
                .hidden
                .get_mut(key(&endpoint.endpoint_id))
            {
                sets[section].clear();
            }
        }
        self.sections
            .prefs
            .hidden
            .retain(|_, sets| sets.iter().any(|s| !s.is_empty()));
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
    }

    pub(in crate::client::shell) fn sidebar_menu(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let target = if contains(self.hits.sections.headings[AGENTS], point) {
            if !self.endpoint_is_online(&self.active_endpoint_id)
                || !self.advertises_pool_method("agent.pool.v1")
            {
                return true;
            }
            let Some(snapshot) = self.snapshot.as_ref() else {
                return true;
            };
            ClientContextMenuTarget::Agents {
                endpoint: self.active_endpoint_id.clone(),
                boot: snapshot.boot_id.clone(),
                generation: self.active_snapshot_generation,
            }
        } else if let Some(index) = self
            .hits
            .sections
            .hidden
            .iter()
            .position(|r| contains(*r, point))
        {
            ClientContextMenuTarget::Hidden(index)
        } else if let Some(item) = self.sidebar_item_at(point) {
            if item.section == BACKGROUND {
                if self.sidebar_item_current(&item) {
                    self.pool_details(&item, point);
                    outcome.repaint = true;
                }
                return true;
            }
            if item.section == SPACES && !item.hidden && item.endpoint == self.active_endpoint_id {
                return false;
            }
            ClientContextMenuTarget::Sidebar(item)
        } else {
            return false;
        };
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            x: point.0,
            y: point.1,
            target,
            highlighted: 0,
        }));
        outcome.repaint = true;
        true
    }

    pub(in crate::client::shell) fn open_background_drawer(
        &mut self,
        outcome: &mut ClientShellInput,
    ) {
        if !self.sections.background_open() {
            if self.sections.pool.is_empty() {
                self.sections.empty_open = true;
            } else {
                self.sections.prefs.folded[BACKGROUND] = false;
                self.persist_chrome_preferences(outcome);
            }
            self.start_sidebar_slide(BACKGROUND);
        }
        self.sections.refresh = true;
        outcome.repaint = true;
    }

    pub(in crate::client::shell) fn sidebar_control(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let hits = &self.hits.sections;
        let divider = if contains(self.hits.sidebar_section_divider, point) {
            Some(0)
        } else if hits.background_dividers.iter().any(|r| contains(*r, point)) {
            Some(1)
        } else {
            None
        };
        let last = self.sections.last_click.take();
        if let Some(index) = divider {
            if index == 1 {
                self.sections.slides[BACKGROUND] = None;
            }
            let now = std::time::Instant::now();
            if last.is_some_and(|(i, t)| {
                i == index && now.duration_since(t) <= std::time::Duration::from_millis(350)
            }) {
                if index == 0 {
                    self.sidebar_section_split = 0.5;
                    self.sidebar_section_split_manual = false;
                } else {
                    self.sections.prefs.background_split = None;
                }
            } else {
                self.sections.last_click = Some((index, now));
                self.chrome_drag = Some(ClientChromeDrag::SidebarSection(index));
                return true;
            }
        } else if contains(hits.refresh, point) {
            self.sections.refresh = true;
            self.request_sidebar_pool(outcome);
            return true;
        } else if let Some(index) = hits.hidden.iter().position(|r| contains(*r, point)) {
            self.sections.prefs.expanded_hidden[index] ^= true;
            self.start_sidebar_slide(index);
        } else if let Some(index) = hits.headings.iter().position(|r| contains(*r, point)) {
            if contains(self.hits.agent_sort_toggle, point) {
                return false;
            }
            if index != BACKGROUND {
                return true;
            }
            if !self.endpoint_is_online(&self.active_endpoint_id)
                || !self.advertises_pool_method("agent.pool.v1")
            {
                self.set_endpoint_error("Background unavailable on this server");
                outcome.repaint = true;
                return true;
            }
            if self.sections.pool.is_empty() {
                self.sections.empty_open ^= true;
            } else {
                self.sections.prefs.folded[BACKGROUND] ^= true;
            }
            self.start_sidebar_slide(BACKGROUND);
            self.sections.refresh = true;
        } else {
            return false;
        }
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
        true
    }

    pub(in crate::client::shell) fn drag_section(
        &mut self,
        index: usize,
        row: u16,
        outcome: &mut ClientShellInput,
    ) {
        let divider = self.hits.sidebar_divider;
        if divider.height == 0 {
            return;
        }
        self.sections.last_click = None;
        let ratio = (row.saturating_sub(divider.y) as f32 / divider.height as f32).clamp(0.1, 0.9);
        if index == 0 {
            self.sidebar_section_split = ratio;
            self.sidebar_section_split_manual = true;
        } else {
            self.sections.prefs.background_split = Some(ratio);
        }
        outcome.repaint = true;
    }

    pub(in crate::client::shell) fn press_sidebar_item(&mut self, point: (u16, u16)) -> bool {
        let Some(item) = self.sidebar_item_at(point) else {
            return false;
        };
        self.sections.press = Some(Press {
            movement: None,
            start: point,
            bounds: self.hits.sidebar_divider,
            item,
            dragged: false,
            over: None,
        });
        true
    }

    pub(in crate::client::shell) fn sidebar_gesture(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let point = (mouse.column, mouse.row);
        let hits = &self.hits.sections;
        if matches!(mouse.kind, MouseEventKind::Down(_))
            && self
                .sections
                .hidden_click
                .as_ref()
                .is_some_and(|(item, _)| {
                    mouse.kind != MouseEventKind::Down(MouseButton::Left)
                        || !hits
                            .rows
                            .iter()
                            .any(|(rect, row)| row == item && contains(*rect, point))
                })
        {
            self.sections.hidden_click = None;
        }
        if matches!(
            mouse.kind,
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
        ) {
            if let Some(index) = hits.lists.iter().position(|r| contains(*r, point)) {
                let offset = &mut self.sections.scroll[index];
                let delta = if mouse.kind == MouseEventKind::ScrollDown {
                    1
                } else {
                    -1
                };
                let next = (*offset)
                    .min(hits.max_scroll[index])
                    .saturating_add_signed(delta)
                    .min(hits.max_scroll[index]);
                outcome.repaint |= *offset != next;
                *offset = next;
                return true;
            }
        }
        let release = mouse.kind == MouseEventKind::Up(MouseButton::Left);
        if !release && mouse.kind != MouseEventKind::Drag(MouseButton::Left) {
            return false;
        }
        let Some(mut press) = self.sections.press.take() else {
            return false;
        };
        let item = &press.item;
        let workspace = item.section == SPACES && !item.hidden;
        if press.bounds != self.hits.sidebar_divider
            || !self.sidebar_item_current(item)
            || self.overlay.is_some()
            || self.outer_focused == Some(false)
            || !self.config.mouse_capture
        {
            self.workspace_press = None;
            self.chrome_drag = None;
            outcome.repaint = true;
            return true;
        }
        let targets = if item.section == BACKGROUND {
            [Rect::default(); 2]
        } else if item.hidden {
            [
                hits.headings[item.section],
                if item.section == SPACES {
                    self.hits.workspace_body
                } else {
                    self.hits.agent_body
                },
            ]
        } else {
            [self.hits.hide_zone(item.section), Rect::default()]
        };
        let over = targets.into_iter().find(|r| contains(*r, point));
        let movement = self.sidebar_drop_target(item, point);
        if !release {
            if !press.dragged && point != press.start {
                press.dragged = true;
                self.sections.hidden_click = None;
                outcome.repaint = true;
            }
            outcome.repaint |= press.movement != movement;
            press.movement = movement;
            outcome.repaint |= press.over != over;
            press.over = over;
            self.sections.press = Some(press);
            if workspace && over.is_none() {
                return false;
            }
            self.chrome_drag = None;
            return true;
        }
        if workspace
            && over.is_none()
            && ((!press.dragged && self.sidebar_item_at(point).as_ref() == Some(item))
                || (press.dragged
                    && press.over.is_none()
                    && matches!(self.chrome_drag, Some(ClientChromeDrag::Workspace { .. }))
                    && contains(self.hits.workspace_body, point)))
        {
            return false;
        }
        self.workspace_press = None;
        self.chrome_drag = None;
        outcome.repaint = true;
        if press.dragged {
            if over.is_some() && over == press.over {
                self.set_sidebar_hidden(item, !item.hidden, outcome);
            } else if let Some(target) = movement.filter(|t| Some(t) == press.movement.as_ref()) {
                self.finish_sidebar_move(item, target, outcome);
            }
        } else if self.sidebar_item_at(point).as_ref() == Some(item) {
            if item.hidden {
                let now = std::time::Instant::now();
                if self
                    .sections
                    .hidden_click
                    .take()
                    .is_some_and(|(last, time)| {
                        last == *item
                            && now.duration_since(time) <= std::time::Duration::from_millis(350)
                    })
                {
                    self.set_sidebar_hidden(item, false, outcome);
                    let target = if item.section == SPACES {
                        ClientEndpointFocusTarget::Workspace(item.id.clone())
                    } else {
                        ClientEndpointFocusTarget::Pane(item.id.clone())
                    };
                    self.focus_or_activate(item.endpoint.clone(), target, outcome);
                } else {
                    self.sections.hidden_click = Some((item.clone(), now));
                }
            } else if item.section == BACKGROUND {
                self.pool_details(item, point);
            } else if item.section == AGENTS {
                self.focus_or_activate(
                    item.endpoint.clone(),
                    ClientEndpointFocusTarget::Pane(item.id.clone()),
                    outcome,
                );
            }
        }
        true
    }
}
