use super::*;

fn restore_mode_bar(
    frame: &mut FrameData,
    bar: Option<Rect>,
    cells: Option<&[crate::protocol::CellData]>,
) {
    let (Some(bar), Some(cells)) = (bar, cells) else {
        return;
    };
    let start = usize::from(bar.y) * usize::from(frame.width) + usize::from(bar.x);
    frame.cells[start..start + usize::from(bar.width)].clone_from_slice(cells);
    if frame
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.y == bar.y)
    {
        frame.cursor = None;
    }
}

impl ClientShellState {
    fn render_control_hover(&self, buffer: &mut Buffer) {
        self.draw_sidebar_drag(buffer);
        if let Some(row) = self.movement_highlight() {
            if row == self.hits.background_zone() {
                return;
            }
            buffer.set_style(
                row,
                Style::default()
                    .bg(self.config.palette.active_row_bg)
                    .fg(self.config.palette.accent),
            );
            return;
        }
        if let Some(press) = self.sections.press.as_ref() {
            if let Some(row) = press
                .over
                .filter(|_| press.item.hidden)
                .filter(|_| self.overlay.is_none() && self.hits.sidebar_divider == press.bounds)
            {
                buffer.set_style(
                    row,
                    Style::default()
                        .bg(self.config.palette.active_row_bg)
                        .fg(self.config.palette.accent),
                );
            }
            return;
        }
        if let Some(ClientChromeDrag::SidebarSection(index)) = self.chrome_drag {
            let style = Style::default().fg(self.config.palette.accent);
            if index == 0 {
                buffer.set_style(self.hits.sidebar_section_divider, style);
            } else {
                for rect in self.hits.sections.background_dividers {
                    buffer.set_style(rect, style);
                }
            }
            return;
        }
        if let Some(drag) = self.chrome_drag.as_ref() {
            let rect = match drag {
                ClientChromeDrag::ActivityWidth => render::vertical_edge(self.hits.activity),
                ClientChromeDrag::SidebarWidth => self.hits.sidebar_divider,
                ClientChromeDrag::DockWidth => self.hits.dock_divider,
                ClientChromeDrag::PortsWidth { .. } => self.hits.ports_divider,
                ClientChromeDrag::NotesWidth { .. } => self.hits.notes_divider,
                _ => Rect::default(),
            };
            if !rect.is_empty() {
                render::highlight_divider(
                    buffer,
                    rect,
                    &self.config.palette,
                    self.config.space_color_host,
                );
            }
            return;
        }
        if self.overlay.is_some() || self.chrome_drag.is_some() || self.outer_focused == Some(false)
        {
            return;
        }
        let Some((control, point)) = self.control_pointer else {
            return;
        };
        let rect = match control {
            HoverControl::Section(rect) => {
                if render::control_at(&self.hits, point) != Some(control) {
                    return;
                }
                self.draw_section_hover(buffer, rect);
                return;
            }
            HoverControl::Divider(rect) => {
                if rect == self.hits.notes_divider && contains(rect, point) {
                    return;
                }
                if render::control_at(&self.hits, point) == Some(control) {
                    render::highlight_divider(
                        buffer,
                        rect,
                        &self.config.palette,
                        self.config.space_color_host,
                    );
                }
                return;
            }
            HoverControl::AgentControl(_) => {
                // Changing the sort mode can change the label width under the pointer.
                let heading = self.hits.sections.headings[sections::AGENTS];
                if contains(heading, point) {
                    self.draw_section_hover(buffer, heading);
                }
                return;
            }
            HoverControl::NewWorkspace => self.hits.new_workspace,
            HoverControl::EmptyWorkspaceAction => self.hits.empty_workspace_action,
            HoverControl::NewTab => self.hits.new_tab,
            HoverControl::TabScrollLeft => self.hits.tab_scroll_left,
            HoverControl::TabScrollRight => self.hits.tab_scroll_right,
            HoverControl::NotesLauncher => {
                let rect = self.hits.notes_launcher;
                if self.notes.visible && contains(rect, point) {
                    buffer.set_style(rect, Style::default().add_modifier(Modifier::UNDERLINED));
                    return;
                }
                rect
            }
            HoverControl::Tab(index) => {
                let Some((rect, id)) = self.hits.tabs.get(index) else {
                    return;
                };
                if self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.focused_tab_id.as_ref())
                    == Some(id)
                {
                    if contains(*rect, point) {
                        buffer
                            .set_style(*rect, Style::default().add_modifier(Modifier::UNDERLINED));
                    }
                    return;
                }
                *rect
            }
        };
        let palette = &self.config.palette;
        if super::contains(rect, point) {
            let mut style = Style::default()
                .bg(palette.active_row_bg)
                .fg(palette.text)
                .add_modifier(Modifier::BOLD);
            if buffer
                .cell((rect.x, rect.y))
                .is_some_and(|cell| cell.bg == palette.active_row_bg)
            {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            buffer.set_style(rect, style);
        }
    }

    fn compose_unavailable(
        &mut self,
        cols: u16,
        rows: u16,
    ) -> crate::client::frame_output::ComposedFrame {
        let layout = self.layout(cols, rows);
        let area = Rect::new(0, 0, cols, rows);
        let mut buffer = if self.effective_transparent() {
            Buffer::empty(area)
        } else {
            let mut cell = ratatui::buffer::Cell::default();
            cell.set_style(
                Style::default()
                    .fg(self.config.palette.text)
                    .bg(self.config.palette.panel_bg),
            );
            Buffer::filled(area, cell)
        };
        self.hits = ShellHitMap::default();
        let sidebar = if layout.sidebar.width > 0 || !layout.activity.is_empty() {
            layout.sidebar
        } else {
            Rect::new(0, 1, cols, rows.saturating_sub(2))
        };
        let valid_navigation_target = self.mode == ClientShellMode::Navigate
            && self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|target| self.navigation_target_valid(target));
        let pending_workspace_highlight =
            self.pending_workspace_highlight.as_ref().filter(|pending| {
                self.mode != ClientShellMode::Navigate
                    && pending.target.endpoint_id == self.active_endpoint_id
                    && self.navigation_target_valid(&pending.target)
            });
        // A resize invalidates pane geometry, not the healthy Local workspace chrome.
        let local_snapshot = self.snapshot.as_deref().filter(|_| {
            self.endpoints.len() == 1
                && !self.sidebar_collapsed
                && layout.sidebar.width > 0
                && self.endpoint_status(&self.active_endpoint_id)
                    == Some(ClientEndpointStatus::Online)
        });
        let mut render_state = render::ShellRenderState {
            machine_diagnostics: &self.machine_diagnostics,
            endpoints: &self.endpoints,
            active_endpoint_id: &self.active_endpoint_id,
            collapsed_endpoints: &self.collapsed_endpoints,
            collapsed_groups: &self.collapsed_groups,
            remote_collapsed_groups: &self.remote_collapsed_groups,
            workspace_scroll: &mut self.workspace_scroll,
            agent_scroll: &mut self.agent_scroll,
            tab_scroll: &mut self.tab_scroll,
            reveal_focused_workspace: &mut self.reveal_focused_workspace,
            reveal_focused_tab: &mut self.reveal_focused_tab,
            sidebar_collapsed: false,
            sections: &self.sections,
            sidebar_section_split: self.sidebar_section_split,
            tab_drag_insert_index: None,
            selected_workspace_id: self
                .navigate_workspace_id
                .as_ref()
                .filter(|_| valid_navigation_target)
                .or_else(|| pending_workspace_highlight.map(|pending| &pending.target)),
            reveal_navigation_workspace: &mut self.reveal_navigation_workspace,
            dragged_workspace_id: None,
            workspace_drop_indicator_row: None,
            notes_visible: self.notes.visible,
        };
        if let Some(snapshot) = local_snapshot {
            render::render_sidebar(
                &mut buffer,
                sidebar,
                snapshot,
                &self.config,
                &mut render_state,
                &mut self.hits,
                !layout.activity.is_empty(),
            );
        } else if !sidebar.is_empty() {
            super::endpoint_sidebar::render_expanded(
                &mut buffer,
                sidebar,
                self.snapshot.as_deref(),
                &self.config,
                &mut render_state,
                &mut self.hits,
                !layout.activity.is_empty(),
            );
        }
        activity::render_activity(
            &mut buffer,
            layout,
            &self.config,
            &mut self.hits,
            self.snapshot.as_deref(),
            self.activity_hover,
            self.ports.open,
        );
        if !layout.ports_overlay {
            ports_layout::render_sidebar(
                &mut buffer,
                layout,
                &self.ports,
                &mut self.hits,
                &self.config,
                self.control_pointer,
                self.chrome_drag.as_ref(),
            );
        }
        if self.config.palette.sidebar_bg == ratatui::style::Color::Reset
            && self.config.space_color_host.background.is_some()
        {
            render::paint_vertical_divider(
                &mut buffer,
                render::vertical_edge(sidebar),
                &self.config.palette,
                self.config.space_color_host,
                false,
            );
        }
        self.render_control_hover(&mut buffer);
        if self.config.mouse_capture
            && self.overlay.is_none()
            && self.chrome_drag.is_none()
            && self.outer_focused != Some(false)
        {
            render::render_sidebar_hover(
                &mut buffer,
                &self.hits,
                self.sidebar_pointer,
                &self.config,
            );
        }
        self.agent_motion.paint(
            &mut buffer,
            &self.hits.agent_effects,
            &self.config,
            self.overlay.is_none(),
        );
        if !self.config.mouse_capture {
            self.hits = ShellHitMap {
                agent_effects: std::mem::take(&mut self.hits.agent_effects),
                ..ShellHitMap::default()
            };
        }
        let message = self.endpoint_error.clone().unwrap_or_else(|| {
            let status = self
                .endpoint_status(&self.active_endpoint_id)
                .unwrap_or(ClientEndpointStatus::Connecting);
            let (_, label, _) = endpoint_status_presentation(status, &self.config.palette);
            format!(
                "{}: {label}. Select a connected machine.",
                self.active_endpoint_label()
            )
        });
        let message_area = if layout.sidebar.width > 0 || !layout.activity.is_empty() {
            layout.pane_surface
        } else {
            Rect::new(0, 0, cols, 1)
        };
        if self.snapshot.is_none()
            || self.endpoint_error.is_some()
            || (local_snapshot.is_none() && layout.activity.is_empty())
        {
            render::put_text(
                &mut buffer,
                message_area.x,
                message_area.y,
                message_area.width,
                &message,
                Style::default().fg(self.config.palette.overlay0),
            );
        }
        render::render_mode_bar(
            &mut buffer,
            if layout.ports.is_empty() {
                layout.content
            } else {
                layout.pane_surface
            },
            self.mode,
            None,
            self.endpoint_error.as_deref(),
            false,
            &self.config.keybinds,
            &self.config.palette,
            self.dock_shortcut_available(),
        );
        if let Some(notice) = &self.visible_endpoint_notice {
            self.hits.notification_toast = endpoint_notices::render_notice(
                &mut buffer,
                layout.content,
                notice,
                1,
                &self.config.palette,
            );
        }
        if self.ports_overlay_visible(layout) {
            ports_layout::render_sidebar(
                &mut buffer,
                layout,
                &self.ports,
                &mut self.hits,
                &self.config,
                self.control_pointer,
                self.chrome_drag.as_ref(),
            );
        }
        let cursor = if matches!(self.overlay, Some(ClientShellOverlay::Ports)) {
            ports::render(&mut buffer, &self.ports, &self.config.palette, layout.ports).and_then(
                |rendered| {
                    self.hits.ports = rendered.hits;
                    rendered.cursor
                },
            )
        } else {
            None
        };
        let frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, cursor, &[]);
        let mut graphics = if self.dock_transition_pending {
            self.dock_transition_pending = false;
            self.graphics.encode_output(
                crate::kitty_graphics::surface::Visibility::Hidden,
                (0, 0),
                None,
                self.graphics_cell_size,
                &crate::kitty_graphics::surface::Occlusion::default(),
            )
        } else {
            Default::default()
        };
        if let Some(mut cache) = self.preview_cache.take() {
            graphics.push_bytes(cache.clear_bytes());
        }
        crate::client::frame_output::ComposedFrame { frame, graphics }
    }

    pub(crate) fn compose(
        &mut self,
        cols: u16,
        rows: u16,
    ) -> Option<crate::client::frame_output::ComposedFrame> {
        self.notes.bind(&self.active_endpoint_id);
        if self.config.reduced_motion || self.sidebar_collapsed {
            self.sections.stop_slides();
        }
        self.last_composed_at = Some(std::time::Instant::now());
        if self.dock_layout_size.is_none() {
            self.dock_layout_size = Some((cols, rows));
        }
        self.selection_repaint_deadline = None;
        if self.last_composed_size != Some((cols, rows)) && self.mode == ClientShellMode::Navigate {
            self.reveal_navigation_workspace = true;
            self.reveal_mobile_workspace = true;
        }
        self.last_composed_size = Some((cols, rows));
        let valid_navigation_target = self.mode == ClientShellMode::Navigate
            && self
                .navigate_workspace_id
                .as_ref()
                .is_some_and(|target| self.navigation_target_valid(target));
        let pending_workspace_highlight =
            self.pending_workspace_highlight.as_ref().filter(|pending| {
                self.mode != ClientShellMode::Navigate
                    && pending.target.endpoint_id == self.active_endpoint_id
                    && self.navigation_target_valid(&pending.target)
            });
        if self.snapshot.is_none() || self.pane_surface.is_none() {
            return Some(self.compose_unavailable(cols, rows));
        }
        let snapshot = self.snapshot.as_deref()?;
        // Do not compose a retained surface while waiting for its matching snapshot or
        // connection generation.
        if self.pending_pane_surface.is_some()
            || self.pane_surface_generation != self.active_snapshot_generation
        {
            return None;
        }
        let surface = self.pane_surface.as_ref()?;
        if snapshot.revision != surface.projection_revision {
            return None;
        }
        let layout = self.layout(cols, rows);
        if let Some(ClientShellOverlay::GlobalMenu(menu)) = self.overlay.as_mut() {
            let visible = usize::from(layout.content.height.min(8).saturating_sub(2));
            if visible > 0 {
                if menu.highlighted < menu.first_visible {
                    menu.first_visible = menu.highlighted;
                } else if menu.highlighted >= menu.first_visible + visible {
                    menu.first_visible = menu.highlighted + 1 - visible;
                }
            }
        }
        let tab_separator = layout.tab_separator;
        if self.last_tab_bar_width != Some(layout.tab_bar.width) {
            self.last_tab_bar_width = Some(layout.tab_bar.width);
            self.reveal_focused_tab = true;
        }
        let tab_drag_insert_index = match &self.chrome_drag {
            Some(ClientChromeDrag::Tab { insert_index, .. }) => *insert_index,
            _ => None,
        };
        let (dragged_workspace_id, workspace_drop_indicator_row) = match &self.chrome_drag {
            Some(ClientChromeDrag::Workspace {
                source_workspace_id,
                target,
            }) => (
                Some(source_workspace_id.as_str()),
                target.as_ref().map(|(_, row)| *row),
            ),
            _ => (None, None),
        };
        let area = Rect::new(0, 0, cols, rows);
        let mut buffer = if self.effective_transparent() {
            Buffer::empty(area)
        } else {
            let mut cell = ratatui::buffer::Cell::default();
            cell.set_style(
                Style::default()
                    .fg(self.config.palette.text)
                    .bg(self.config.palette.panel_bg),
            );
            Buffer::filled(area, cell)
        };
        self.hits = render::render_shell(
            &mut buffer,
            layout,
            snapshot,
            &self.config,
            render::ShellRenderState {
                machine_diagnostics: &self.machine_diagnostics,
                endpoints: &self.endpoints,
                active_endpoint_id: &self.active_endpoint_id,
                collapsed_endpoints: &self.collapsed_endpoints,
                collapsed_groups: &self.collapsed_groups,
                remote_collapsed_groups: &self.remote_collapsed_groups,
                workspace_scroll: &mut self.workspace_scroll,
                agent_scroll: &mut self.agent_scroll,
                tab_scroll: &mut self.tab_scroll,
                reveal_focused_workspace: &mut self.reveal_focused_workspace,
                reveal_focused_tab: &mut self.reveal_focused_tab,
                sidebar_collapsed: self.sidebar_collapsed,
                sections: &self.sections,
                sidebar_section_split: self.sidebar_section_split,
                tab_drag_insert_index,
                selected_workspace_id: self
                    .navigate_workspace_id
                    .as_ref()
                    .filter(|_| valid_navigation_target)
                    .or_else(|| pending_workspace_highlight.map(|pending| &pending.target)),
                reveal_navigation_workspace: &mut self.reveal_navigation_workspace,
                dragged_workspace_id,
                workspace_drop_indicator_row,
                notes_visible: self.notes.visible,
            },
        );
        self.hits.notes = layout.notes;
        self.hits.notes_divider = if self.config.mouse_capture {
            layout.notes_divider
        } else {
            Rect::default()
        };
        activity::render_activity(
            &mut buffer,
            layout,
            &self.config,
            &mut self.hits,
            self.snapshot.as_deref(),
            self.activity_hover,
            self.ports.open,
        );
        if !layout.ports_overlay {
            ports_layout::render_sidebar(
                &mut buffer,
                layout,
                &self.ports,
                &mut self.hits,
                &self.config,
                self.control_pointer,
                self.chrome_drag.as_ref(),
            );
        }
        if self.config.palette.sidebar_bg == ratatui::style::Color::Reset
            && self.config.space_color_host.background.is_some()
        {
            render::paint_vertical_divider(
                &mut buffer,
                render::vertical_edge(layout.sidebar),
                &self.config.palette,
                self.config.space_color_host,
                false,
            );
        }
        if !layout.dock_surface.is_empty() {
            if self.config.mouse_capture {
                self.hits.dock_divider = layout.dock_divider;
                self.hits.dock_surface = layout.dock_surface;
            }
            render::paint_vertical_divider(
                &mut buffer,
                layout.dock_divider,
                &self.config.palette,
                self.config.space_color_host,
                false,
            );
            if self.dock_frame.is_none() && self.remote_dock.is_none() {
                render::put_text(
                    &mut buffer,
                    layout.dock_surface.x,
                    layout.dock_surface.y,
                    layout.dock_surface.width,
                    self.dock_notice.as_deref().unwrap_or("Opening plugin…"),
                    Style::default()
                        .fg(self.config.palette.overlay0)
                        .bg(self.config.palette.panel_bg),
                );
            }
        }
        let notes_divider_hovered = !layout.notes_divider.is_empty()
            && self.control_pointer.is_some_and(|(control, point)| {
                control == HoverControl::Divider(self.hits.notes_divider)
                    && contains(self.hits.notes_divider, point)
            });
        let notes_divider_active = !layout.notes_divider.is_empty()
            && (notes_divider_hovered
                || matches!(self.chrome_drag, Some(ClientChromeDrag::NotesWidth { .. })));
        let has_separator = !layout.notes_divider.is_empty() || tab_separator.is_some();
        let separator_fg = if has_separator {
            render::divider_foreground(
                &self.config.palette,
                self.config.palette.sidebar_bg,
                self.config.space_color_host,
                false,
            )
        } else {
            self.config.palette.surface_dim
        };
        if !layout.notes_divider.is_empty() {
            render::paint_vertical_divider(
                &mut buffer,
                layout.notes_divider,
                &self.config.palette,
                self.config.space_color_host,
                notes_divider_active,
            );
        }
        if let Some(y) = tab_separator {
            let junction = (!layout.notes_divider.is_empty())
                .then_some(layout.notes_divider.x + layout.notes_divider.width / 2);
            for x in layout.tab_bar.x..layout.tab_bar.right() {
                let symbol = if junction == Some(x) {
                    match self.config.tab_bar_position {
                        TabBarPositionConfig::Top => "┬",
                        TabBarPositionConfig::Bottom => "┴",
                    }
                } else {
                    "─"
                };
                render::put_text(
                    &mut buffer,
                    x,
                    y,
                    1,
                    symbol,
                    Style::default().fg(separator_fg),
                );
            }
        }
        self.render_control_hover(&mut buffer);
        if self.config.mouse_capture
            && self.overlay.is_none()
            && self.chrome_drag.is_none()
            && self.outer_focused != Some(false)
        {
            render::render_sidebar_hover(
                &mut buffer,
                &self.hits,
                self.sidebar_pointer,
                &self.config,
            );
        }
        self.agent_motion.paint(
            &mut buffer,
            &self.hits.agent_effects,
            &self.config,
            self.overlay.is_none(),
        );
        let clip_tab_separator = |mut rect: Rect| {
            if tab_separator.is_some() {
                rect.height = rect
                    .height
                    .min(layout.pane_surface.bottom().saturating_sub(rect.y));
            }
            rect
        };
        self.hits.panes = surface
            .panes
            .iter()
            .map(|pane| PaneHit {
                rect: clip_tab_separator(Rect::new(
                    layout.pane_surface.x.saturating_add(pane.rect.x),
                    layout.pane_surface.y.saturating_add(pane.rect.y),
                    pane.rect.width,
                    pane.rect.height,
                )),
                inner_rect: clip_tab_separator(Rect::new(
                    layout.pane_surface.x.saturating_add(pane.inner_rect.x),
                    layout.pane_surface.y.saturating_add(pane.inner_rect.y),
                    pane.inner_rect.width,
                    pane.inner_rect.height,
                )),
                scrollbar_rect: pane.scrollbar_rect.map(|rect| {
                    clip_tab_separator(Rect::new(
                        layout.pane_surface.x.saturating_add(rect.x),
                        layout.pane_surface.y.saturating_add(rect.y),
                        rect.width,
                        rect.height,
                    ))
                }),
                scroll: pane.scroll.map(|metrics| crate::pane::ScrollMetrics {
                    offset_from_bottom: usize::try_from(metrics.offset_from_bottom)
                        .unwrap_or(usize::MAX),
                    max_offset_from_bottom: usize::try_from(metrics.max_offset_from_bottom)
                        .unwrap_or(usize::MAX),
                    viewport_rows: usize::try_from(metrics.viewport_rows).unwrap_or(usize::MAX),
                }),
                pane_id: pane.pane_id.clone(),
                popup: false,
                mouse_reporting: pane.mouse_reporting,
                sgr_pixel_mouse: pane.sgr_pixel_mouse,
                pixel_width: pane.pixel_width,
                pixel_height: pane.pixel_height,
            })
            .collect();
        let topology_signature = pane_surface_topology_signature(surface);
        self.hits.pane_splits = surface
            .splits
            .iter()
            .map(|split| PaneSplitHit {
                direction: split.direction,
                pos: match split.direction {
                    crate::protocol::PaneSurfaceSplitDirection::Horizontal => {
                        layout.pane_surface.x.saturating_add(split.pos)
                    }
                    crate::protocol::PaneSurfaceSplitDirection::Vertical => {
                        layout.pane_surface.y.saturating_add(split.pos)
                    }
                },
                area: Rect::new(
                    layout.pane_surface.x.saturating_add(split.area.x),
                    layout.pane_surface.y.saturating_add(split.area.y),
                    split.area.width,
                    split.area.height,
                ),
                hit_rect: clip_tab_separator(Rect::new(
                    layout.pane_surface.x.saturating_add(split.hit_rect.x),
                    layout.pane_surface.y.saturating_add(split.hit_rect.y),
                    split.hit_rect.width,
                    split.hit_rect.height,
                )),
                path: split.path.clone(),
                topology_signature,
            })
            .collect();
        if !self.config.mouse_capture {
            self.hits.pane_splits.clear();
        }
        if layout.pane_surface.width == 0 || layout.pane_surface.height == 0 {
            self.hits.panes.clear();
            self.hits.pane_splits.clear();
        }
        let mode_bar_area = if layout.mobile_header.is_empty()
            && self.config.tab_bar_position == TabBarPositionConfig::Bottom
            && !layout.tab_bar.is_empty()
        {
            layout.tab_bar
        } else {
            layout.pane_surface
        };
        let mobile_navigate_panel = !layout.mobile_header.is_empty()
            && self.mode == ClientShellMode::Navigate
            && self.endpoint_error.is_none();
        let mode_bar = if mobile_navigate_panel || self.overlay.is_some() {
            None
        } else {
            render::render_mode_bar(
                &mut buffer,
                mode_bar_area,
                self.mode,
                self.copy_mode.as_ref(),
                self.endpoint_error.as_deref(),
                snapshot.update_available.is_some(),
                &self.config.keybinds,
                &self.config.palette,
                self.dock_shortcut_available(),
            )
        };
        if mode_bar == Some(layout.tab_bar) {
            self.hits.tabs.clear();
            self.hits.new_tab = Rect::default();
            self.hits.tab_scroll_left = Rect::default();
            self.hits.tab_scroll_right = Rect::default();
            self.hits.notes_launcher = Rect::default();
        }
        let mut frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
        let mode_bar_cells = mode_bar.map(|bar| {
            let start = usize::from(bar.y) * usize::from(frame.width) + usize::from(bar.x);
            frame.cells[start..start + usize::from(bar.width)].to_vec()
        });
        let skip_empty_surface = snapshot.workspaces.is_empty() && surface.panes.is_empty();
        let terminal_defaults =
            terminal_default_colors(self.effective_transparent(), &self.config.palette);
        if !skip_empty_surface {
            super::blit_pane_surface_with_defaults(
                &mut frame,
                &surface.frame,
                layout.pane_surface,
                terminal_defaults,
            );
        }
        if let Some(dock) = self
            .remote_dock
            .as_ref()
            .or_else(|| self.dock_frame.as_ref().map(|dock| &dock.frame))
            .filter(|_| !layout.dock_surface.is_empty())
        {
            let pane_cursor = frame.cursor.clone();
            super::blit_pane_surface_with_defaults(
                &mut frame,
                dock,
                layout.dock_surface,
                terminal_defaults,
            );
            if !self.dock_is_focused() {
                frame.cursor = pane_cursor;
            }
        }
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        if self.ports_sidebar_input_focused() {
            frame.cursor = None;
        }
        let mut occlusion = crate::kitty_graphics::surface::Occlusion::default();
        occlusion.cover(layout.dock_divider);
        occlusion.cover(layout.dock_surface);
        if !layout.ports_overlay {
            occlusion.cover(layout.ports);
        }
        occlusion.cover(layout.ports_divider);
        occlusion.cover(layout.notes);
        occlusion.cover(layout.notes_divider);
        if let Some(y) = tab_separator {
            occlusion.cover(Rect::new(layout.tab_bar.x, y, layout.tab_bar.width, 1));
        }
        let has_selection = self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.is_visible());
        let has_search = self
            .copy_mode
            .as_ref()
            .is_some_and(|copy_mode| !copy_mode.search_matches.is_empty());
        if has_selection || has_search {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            for hit in &self.hits.panes {
                let copy_surface_coherent =
                    client_copy_surface_coherent(self.copy_mode.as_ref(), hit);
                if copy_surface_coherent {
                    render_client_copy_search_highlights(
                        &mut composed,
                        self.copy_mode.as_ref(),
                        hit,
                        &self.config.palette,
                        false,
                        &mut occlusion,
                    );
                }
                let selection_is_stale_copy_projection = !copy_surface_coherent
                    && self.copy_mode.as_ref().is_some_and(|copy_mode| {
                        copy_mode.pane_id == hit.pane_id
                            && self
                                .selection
                                .as_ref()
                                .is_some_and(|selection| selection.pane_id == hit.pane_id)
                    });
                if !selection_is_stale_copy_projection {
                    if let Some(selection) =
                        self.selection.as_ref().filter(|s| s.pane_id == hit.pane_id)
                    {
                        for rect in selection.visible_rects(hit.inner_rect, hit.scroll) {
                            occlusion.cover(rect);
                        }
                    }
                    crate::ui::render_selection_highlight(
                        self.selection.as_ref(),
                        &mut composed,
                        &hit.pane_id,
                        hit.inner_rect,
                        hit.scroll,
                        &self.config.palette,
                        crate::terminal_theme::TerminalTheme {
                            background: self.host_theme.background,
                            ..Default::default()
                        },
                    );
                }
                if copy_surface_coherent {
                    render_client_copy_search_highlights(
                        &mut composed,
                        self.copy_mode.as_ref(),
                        hit,
                        &self.config.palette,
                        true,
                        &mut occlusion,
                    );
                }
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        self.render_link_hover(&mut frame, &mut occlusion);
        if self.mode == ClientShellMode::Copy {
            frame.cursor = None;
            if let Some(copy_mode) = self.copy_mode.as_ref() {
                if let Some(hit) = self.hits.panes.iter().find(|hit| {
                    hit.pane_id == copy_mode.pane_id
                        && client_copy_surface_coherent(Some(copy_mode), hit)
                }) {
                    let viewport_top = copy_mode
                        .max_offset_from_bottom
                        .saturating_sub(copy_mode.offset_from_bottom)
                        .min(u32::MAX as usize) as u32;
                    let viewport_row = copy_mode.cursor.row.saturating_sub(viewport_top);
                    let x = hit.inner_rect.x.saturating_add(copy_mode.cursor.col);
                    let y = hit.inner_rect.y.saturating_add(viewport_row as u16);
                    if viewport_row < u32::from(hit.inner_rect.height)
                        && copy_mode.cursor.col < hit.inner_rect.width
                        && x < frame.width
                        && y < frame.height
                    {
                        let mut composed = frame.to_ratatui_buffer()?;
                        occlusion.cover(Rect::new(x, y, 1, 1));
                        composed[(x, y)].set_style(
                            Style::default()
                                .fg(match self.config.palette.panel_bg {
                                    ratatui::style::Color::Reset => self.config.palette.surface_dim,
                                    color => color,
                                })
                                .bg(self.config.palette.accent)
                                .add_modifier(Modifier::BOLD),
                        );
                        frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
                    } else {
                        frame.cursor = None;
                    }
                }
            }
        }
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        if self.file_preview.is_none() && self.editor_active() {
            for rect in self.draw_editors(&mut frame) {
                occlusion.cover(rect);
            }
            if let Some((_, area)) = self.editor_image_area() {
                occlusion.start_preview(area);
            }
        }
        let preview_graphics = self.preview_graphics();
        let reader_focused = self.preview_focus().is_some();
        if let Some(preview) = &mut self.file_preview {
            preview.compose(
                &mut frame,
                layout.pane_surface,
                &self.config.palette,
                preview_graphics,
            );
            if reader_focused {
                frame.cursor = None;
            }
            occlusion.start_preview(layout.pane_surface);
        }
        if !layout.notes.is_empty() {
            self.note_draw(&mut frame, layout.notes);
        }
        let snapshot = self.snapshot.as_deref()?;
        let surface = self.pane_surface.as_ref()?;
        self.hits.notification_toast = Rect::default();
        let has_config_diagnostic = self.config_diagnostic.is_some();
        let active_lifecycle = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
            .filter(|endpoint| endpoint.status != ClientEndpointStatus::Online)
            .map(|endpoint| (endpoint.label.clone(), endpoint.status));
        if has_config_diagnostic
            || active_lifecycle.is_some()
            || self.visible_endpoint_notice.is_some()
            || self.visible_notification.is_some()
        {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            if let Some(diagnostic) = self.config_diagnostic.as_deref() {
                let diagnostic_area = if layout.mobile_header.is_empty() {
                    layout.content
                } else {
                    layout.pane_surface
                };
                crate::ui::render_config_diagnostic_buffer(
                    &mut composed,
                    diagnostic_area,
                    diagnostic,
                    &self.config.palette,
                    |rect| occlusion.cover(rect),
                );
            }
            let lifecycle_offset = active_lifecycle.as_ref().map_or(0, |(label, status)| {
                occlusion.cover(endpoint_notices::render_lifecycle_banner(
                    &mut composed,
                    layout.content,
                    label,
                    *status,
                    u16::from(has_config_diagnostic) + layout.mobile_header.height,
                    &self.config.palette,
                ));
                1
            });
            if let Some(notice) = self.visible_endpoint_notice.as_ref() {
                self.hits.notification_toast = if layout.mobile_header.is_empty() {
                    endpoint_notices::render_notice(
                        &mut composed,
                        layout.content,
                        notice,
                        u16::from(has_config_diagnostic) + lifecycle_offset,
                        &self.config.palette,
                    )
                } else {
                    endpoint_notices::render_mobile_banner(
                        &mut composed,
                        layout.content,
                        notice,
                        has_config_diagnostic || lifecycle_offset > 0,
                        &self.config.palette,
                    )
                };
            } else if let Some(notification) = self.visible_notification.as_ref() {
                self.hits.notification_toast = if layout.mobile_header.is_empty() {
                    notifications::render_visible_notification(
                        &mut composed,
                        layout.content,
                        notification,
                        self.config.toast_position,
                        u16::from(has_config_diagnostic) + lifecycle_offset,
                        &self.config.palette,
                    )
                } else {
                    notifications::render_mobile_notification_banner(
                        &mut composed,
                        layout.content,
                        notification,
                        has_config_diagnostic || lifecycle_offset > 0,
                        &self.config.palette,
                    )
                };
            }
            occlusion.cover(self.hits.notification_toast);
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        if let Some(feedback) = self.copy_feedback.as_ref() {
            let cursor = frame.cursor.clone();
            let mut composed = frame.to_ratatui_buffer()?;
            let base_offset = u16::from(has_config_diagnostic);
            let feedback_area = if layout.mobile_header.is_empty() {
                layout.pane_surface
            } else {
                layout.content
            };
            let offset = crate::ui::copy_feedback_offset_for_toast(
                feedback_area,
                feedback,
                base_offset,
                self.config.clipboard_toast_position,
                self.hits.notification_toast,
            );
            occlusion.cover(crate::ui::render_copy_feedback_buffer(
                &mut composed,
                feedback_area,
                feedback,
                offset,
                self.config.clipboard_toast_position,
                &self.config.palette,
            ));
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        self.hits.popup = None;
        if let Some(popup) = surface.popup.as_deref() {
            let width = popup.width.map(client_popup_size);
            let height = popup.height.map(client_popup_size);
            if let Some(geometry) =
                crate::popup_size::resolve_popup_geometry(width, height, layout.pane_surface)
            {
                occlusion.start_popup(geometry.outer);
                let mut composed = frame.to_ratatui_buffer()?;
                let block = ratatui::widgets::Block::default()
                    .borders(ratatui::widgets::Borders::ALL)
                    .border_style(ratatui::style::Style::default().fg(self.config.palette.accent))
                    .title(popup.title.clone())
                    .style(ratatui::style::Style::default().bg(self.config.palette.panel_bg));
                ratatui::widgets::Widget::render(
                    ratatui::widgets::Clear,
                    geometry.outer,
                    &mut composed,
                );
                ratatui::widgets::Widget::render(block, geometry.outer, &mut composed);
                frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
                super::blit_pane_surface_with_defaults(
                    &mut frame,
                    &popup.frame,
                    geometry.inner,
                    terminal_defaults,
                );
                self.hits.popup = Some(PaneHit {
                    rect: geometry.outer,
                    inner_rect: geometry.inner,
                    scrollbar_rect: None,
                    scroll: None,
                    pane_id: popup.terminal_id.clone(),
                    popup: true,
                    mouse_reporting: popup.mouse_reporting,
                    sgr_pixel_mouse: popup.sgr_pixel_mouse,
                    pixel_width: popup.pixel_width,
                    pixel_height: popup.pixel_height,
                });
            }
        }
        if !layout.mobile_header.is_empty()
            && self.mode == ClientShellMode::Navigate
            && self.overlay.is_none()
        {
            let mut composed = frame.to_ratatui_buffer()?;
            occlusion.cover(composed.area);
            super::mobile::render_mobile_switcher(
                &mut composed,
                layout.content,
                snapshot,
                &self.endpoints,
                &self.active_endpoint_id,
                &self.config,
                self.navigate_workspace_id
                    .as_ref()
                    .filter(|_| valid_navigation_target),
                &mut self.mobile_switcher_scroll,
                &mut self.reveal_mobile_workspace,
                &mut self.hits,
            );
            if let Some((label, status)) = active_lifecycle.as_ref() {
                let _ = endpoint_notices::render_lifecycle_banner(
                    &mut composed,
                    layout.content,
                    label,
                    *status,
                    2,
                    &self.config.palette,
                );
            }
            if let Some(notice) = self.visible_endpoint_notice.as_ref() {
                self.hits.notification_toast = endpoint_notices::render_mobile_banner(
                    &mut composed,
                    layout.content,
                    notice,
                    active_lifecycle.is_some(),
                    &self.config.palette,
                );
            }
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
            self.hits.panes.clear();
            self.hits.pane_splits.clear();
            self.hits.popup = None;
        }
        restore_mode_bar(&mut frame, mode_bar, mode_bar_cells.as_deref());
        if let Some(bar) = mode_bar {
            occlusion.cover(bar);
        }
        if self.ports_overlay_visible(layout) {
            let mut composed = frame.to_ratatui_buffer()?;
            let cursor = if self.ports.focused {
                None
            } else {
                frame
                    .cursor
                    .clone()
                    .filter(|cursor| !contains(layout.ports, (cursor.x, cursor.y)))
            };
            ports_layout::render_sidebar(
                &mut composed,
                layout,
                &self.ports,
                &mut self.hits,
                &self.config,
                self.control_pointer,
                self.chrome_drag.as_ref(),
            );
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
            occlusion.cover(layout.ports);
        }
        if let Some(overlay) = self.overlay.as_ref() {
            let mut composed = frame.to_ratatui_buffer()?;
            let cursor = if matches!(overlay, ClientShellOverlay::Ports) {
                let rendered = ports::render(
                    &mut composed,
                    &self.ports,
                    &self.config.palette,
                    layout.ports,
                )?;
                occlusion.cover(rendered.hits.area);
                self.hits.ports = rendered.hits;
                rendered.cursor
            } else if let ClientShellOverlay::ContextMenu(menu) = overlay {
                let rendered = render::render_context_menu(
                    &mut composed,
                    layout.content,
                    menu,
                    &self.config.palette,
                )?;
                occlusion.cover(rendered.area);
                self.hits.context_menu_rows = rendered.menu_rows;
                self.hits.context_menu_separators = rendered.menu_separators;
                None
            } else if let ClientShellOverlay::GlobalMenu(menu) = overlay {
                let rendered = render::render_global_menu(
                    &mut composed,
                    layout.content,
                    self.hits.global_launcher,
                    menu,
                    snapshot,
                    &self.config.palette,
                )?;
                occlusion.cover(rendered.area);
                self.hits.global_menu_rows = rendered.menu_rows;
                None
            } else {
                let rendered = render::render_client_overlay(
                    &mut composed,
                    overlay,
                    snapshot,
                    &self.endpoints,
                    &self.active_endpoint_id,
                    &self.config.keybinds,
                    &self.config.palette,
                )?;
                occlusion.cover(rendered.area);
                self.hits.overlay_primary = rendered.primary;
                self.hits.overlay_clear = rendered.clear;
                self.hits.overlay_cancel = rendered.cancel;
                self.hits.navigator_popup = rendered.navigator_popup;
                self.hits.navigator_search = rendered.navigator_search;
                self.hits.navigator_rows = rendered.navigator_rows;
                self.hits.navigator_scrollbar = rendered.navigator_scrollbar;
                self.hits.navigator_scroll_metrics = rendered.navigator_scroll_metrics;
                self.hits.worktree_search = rendered.worktree_search;
                self.hits.worktree_rows = rendered.worktree_rows;
                self.hits.help_popup = rendered.help_popup;
                self.hits.help_scrollbar = rendered.help_scrollbar;
                self.hits.help_scroll_metrics = rendered.help_scroll_metrics;
                self.hits.help_max_scroll = rendered.help_max_scroll;
                self.hits.settings_popup = rendered.settings_popup;
                self.hits.settings_tabs = rendered.settings_tabs;
                self.hits.settings_choices = rendered.settings_choices;
                self.hits.product_announcement_scrollbar = rendered.product_announcement_scrollbar;
                self.hits.product_announcement_scroll_metrics =
                    rendered.product_announcement_scroll_metrics;
                self.hits.product_announcement_max_scroll =
                    rendered.product_announcement_max_scroll;
                self.hits.release_notes_scrollbar = rendered.release_notes_scrollbar;
                self.hits.release_notes_scroll_metrics = rendered.release_notes_scroll_metrics;
                self.hits.release_notes_max_scroll = rendered.release_notes_max_scroll;
                rendered.cursor
            };
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, cursor);
        }
        if let Some(ClientShellOverlay::Help(help)) = self.overlay.as_mut() {
            help.scroll = help.scroll.min(self.hits.help_max_scroll);
        }
        if let Some(ClientShellOverlay::ProductAnnouncement(announcement)) = self.overlay.as_mut() {
            announcement.scroll = announcement
                .scroll
                .min(u16::try_from(self.hits.product_announcement_max_scroll).unwrap_or(u16::MAX));
        }
        if let Some(ClientShellOverlay::ReleaseNotes(notes)) = self.overlay.as_mut() {
            notes.scroll = notes
                .scroll
                .min(u16::try_from(self.hits.release_notes_max_scroll).unwrap_or(u16::MAX));
        }
        if self.endpoint_status(&self.active_endpoint_id) != Some(ClientEndpointStatus::Online) {
            frame.cursor = None;
            self.hits.panes.clear();
            self.hits.pane_splits.clear();
            self.hits.popup = None;
        }
        if let Some(cue) = self.file_drop_cue() {
            let mut composed = frame.to_ratatui_buffer()?;
            occlusion.cover(cue.draw(&mut composed, &self.config.palette));
            frame.replace_from_ratatui_buffer_preserving_effects(&composed, None);
        }
        let graphics = self.compose_graphics(layout, &occlusion);
        self.dock_transition_pending = false;
        Some(crate::client::frame_output::ComposedFrame { frame, graphics })
    }
}

fn client_copy_surface_coherent(copy_mode: Option<&ClientCopyModeState>, hit: &PaneHit) -> bool {
    copy_mode
        .filter(|copy_mode| copy_mode.pane_id == hit.pane_id)
        .is_none_or(|copy_mode| {
            copy_mode.geometry == (hit.inner_rect.width, hit.inner_rect.height)
                && hit.scroll.is_some_and(|scroll| {
                    scroll.offset_from_bottom == copy_mode.offset_from_bottom
                        && scroll.max_offset_from_bottom == copy_mode.max_offset_from_bottom
                })
        })
}

fn render_client_copy_search_highlights(
    buffer: &mut Buffer,
    copy_mode: Option<&ClientCopyModeState>,
    hit: &PaneHit,
    palette: &Palette,
    current_only: bool,
    occlusion: &mut crate::kitty_graphics::surface::Occlusion,
) {
    let Some(copy_mode) = copy_mode.filter(|copy_mode| copy_mode.pane_id == hit.pane_id) else {
        return;
    };
    if hit.inner_rect.is_empty() {
        return;
    }
    let top = copy_mode
        .max_offset_from_bottom
        .saturating_sub(copy_mode.offset_from_bottom)
        .min(u32::MAX as usize) as u32;
    let bottom = top.saturating_add(u32::from(hit.inner_rect.height.saturating_sub(1)));
    let style = if current_only {
        Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.text).bg(palette.surface1)
    };
    for (index, text_match) in copy_mode.search_matches.iter().enumerate() {
        if (copy_mode.search_current == Some(index)) != current_only
            || text_match.end.row < top
            || text_match.start.row > bottom
        {
            continue;
        }
        let start_row = text_match.start.row.max(top);
        let end_row = text_match.end.row.min(bottom);
        for absolute_row in start_row..=end_row {
            let viewport_row = absolute_row.saturating_sub(top) as u16;
            let start_col = if absolute_row == text_match.start.row {
                text_match.start.col
            } else {
                0
            };
            let end_col = if absolute_row == text_match.end.row {
                text_match.end.col
            } else {
                hit.inner_rect.width.saturating_sub(1)
            };
            let end_col = end_col.min(hit.inner_rect.width.saturating_sub(1));
            occlusion.cover(Rect::new(
                hit.inner_rect.x.saturating_add(start_col),
                hit.inner_rect.y.saturating_add(viewport_row),
                end_col.saturating_add(1).saturating_sub(start_col),
                1,
            ));
            for col in start_col..=end_col {
                buffer[(
                    hit.inner_rect.x.saturating_add(col),
                    hit.inner_rect.y.saturating_add(viewport_row),
                )]
                    .set_style(style);
            }
        }
    }
}

fn client_popup_size(size: crate::protocol::ClientShellPopupSize) -> crate::popup_size::PopupSize {
    match size {
        crate::protocol::ClientShellPopupSize::Cells(cells) => {
            crate::popup_size::PopupSize::Cells(cells)
        }
        crate::protocol::ClientShellPopupSize::Percent(percent) => {
            crate::popup_size::PopupSize::Percent(percent)
        }
    }
}
