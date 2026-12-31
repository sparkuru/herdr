use super::*;
mod file_drop;
use crossterm::event::{KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
pub(super) use file_drop::FileDrop;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkspaceSearch {
    Unavailable,
    Available,
    Requested,
    Selected,
}

const OUTSIDE_DOCK: ClientMousePosition = ClientMousePosition::Cell {
    column: u16::MAX,
    row: u16::MAX,
};

impl ClientShellState {
    pub(crate) fn ensure_remote_instance(&mut self, id: &str, outcome: &mut ClientShellInput) {
        if self.dock_instance_id.as_deref() != Some(id) {
            self.set_dock_instance(Some(id.into()), outcome);
        }
    }

    pub(crate) fn remote_dock_theme(&self) -> (&Palette, Option<crate::terminal_theme::RgbColor>) {
        (
            &self.config.palette,
            self.config.space_color_host.background,
        )
    }

    pub(crate) fn remote_dock_palette(&self) -> Palette {
        space_colors::workspace_palette(&self.config.palette, self.config.space_color_host)
    }

    pub(crate) fn remote_dock_snapshot(&self) -> Option<&ClientShellSnapshot> {
        self.snapshot.as_deref()
    }

    pub(crate) fn files_generation(&self) -> Option<u64> {
        self.active_snapshot_generation
            .filter(|_| self.active_endpoint_id.is_local())
    }

    pub(super) fn clipboard_fingerprint(text: &str) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        hasher.finish()
    }

    pub(super) fn host_clipboard_text(&self) -> Option<String> {
        #[cfg(test)]
        {
            self.reader_route.clipboard.clone()
        }
        #[cfg(not(test))]
        {
            crate::platform::read_clipboard_text()
        }
    }

    pub(crate) fn remember_copied_file_paths(
        &mut self,
        paths: String,
        generation: u64,
        boot: String,
    ) {
        self.reader_route.copied_file_paths = Some(super::file_preview::CopiedFilePaths {
            endpoint: self.active_endpoint_id.clone(),
            generation,
            boot,
            clipboard_generation: crate::selection::clipboard_generation(),
            // OSC 52 may reach a different clipboard than the one this host can read.
            // Remember only a fingerprint of an unchanged, unrelated host value.
            stale_clipboard: self
                .host_clipboard_text()
                .filter(|text| text != &paths)
                .as_deref()
                .map(Self::clipboard_fingerprint),
            text: paths,
        });
    }

    pub(super) fn copied_file_paths(&self) -> Option<&str> {
        let copied = self.reader_route.copied_file_paths.as_ref()?;
        (copied.endpoint == self.active_endpoint_id
            && self.active_snapshot_generation == Some(copied.generation)
            && self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.boot_id == copied.boot)
            && copied.clipboard_generation == crate::selection::clipboard_generation())
        .then_some(copied.text.as_str())
    }

    pub(crate) fn set_dock_file_rows(&mut self, rows: std::ops::Range<u16>) {
        self.dock_file_rows = rows;
    }

    // Internal native dock coordinates only. Synthetic releases use OUTSIDE_DOCK.
    pub(crate) const FILES_PANE_DROP: ClientMousePosition = ClientMousePosition::Cell {
        column: u16::MAX,
        row: u16::MAX - 1,
    };

    fn files_pane_target(&self) -> Option<(&str, Rect)> {
        let snapshot = self.snapshot.as_ref()?;
        let surface = self.pane_surface.as_ref()?;
        if self.files_generation()? != self.pane_surface_generation?
            || surface.boot_id != snapshot.boot_id
            || surface.projection_revision != snapshot.revision
            || surface.popup.is_some()
            || self.outer_focused == Some(false)
            || self.overlay.is_some()
            || self.file_preview.is_some()
            || self.dock_menu_open
            || self.popup_pending
            || self.mode != ClientShellMode::Terminal
            || !self.dock_is_focused()
        {
            return None;
        }
        let pane = snapshot.focused_pane_id.as_deref()?;
        // A maximized document can hide the terminal. Keep its source
        // identity for Files, but never give a hidden PTY a drop area.
        let area = self
            .hits
            .panes
            .iter()
            .find(|hit| !hit.popup && hit.pane_id == pane)
            .map(|hit| hit.inner_rect)
            .or_else(|| (self.notes.zoom || self.editor_blocks_patch()).then(Rect::default))?;
        Some((pane, area))
    }

    pub(crate) fn set_remote_dock_frame(
        &mut self,
        frame: Option<FrameData>,
        menu_open: bool,
        divider_row: Option<u16>,
        path_input: bool,
    ) {
        self.dock_file_rows = 0..0;
        self.dock_menu_open = menu_open;
        self.dock_transfer_divider = divider_row;
        self.dock_path_input = path_input;
        self.remote_dock = frame;
    }

    pub(crate) fn needs_remote_dock_frame(&self) -> bool {
        self.remote_dock.is_none()
    }

    pub(crate) fn exit_remote_dock(&mut self, outcome: &mut ClientShellInput) {
        self.set_dock_focused(false, outcome);
    }

    /// Capabilities belong to the active endpoint, while the visibility preference
    /// belongs to this client. Missing capabilities never reserve screen space.
    pub(crate) fn set_dock_available(&mut self, available: bool, outcome: &mut ClientShellInput) {
        if self.dock_available == available {
            return;
        }
        if !available {
            self.set_dock_instance(None, outcome);
        }
        let size = self.dock_layout_size.or(self.last_composed_size);
        let previous = size.map(|(cols, rows)| self.layout(cols, rows).pane_surface);
        self.dock_available = available;
        // The local desktop frame changes the pane dimensions even with
        // the plugin closed. Renegotiate them on connection handoff.
        let geometry_changed = size.map_or(self.config.mouse_capture, |(cols, rows)| {
            previous != Some(self.layout(cols, rows).pane_surface)
        });
        if self.dock_visible || geometry_changed {
            self.invalidate_dock_context();
            self.dock_transition_pending = true;
            self.invalidate_pane_surface();
            outcome.resize = true;
        }
        outcome.repaint = true;
    }

    /// Instance identity is set by the negotiated lifecycle, never by a frame.
    /// This prevents a late frame from replacing the current terminal.
    pub(crate) fn set_dock_instance(
        &mut self,
        instance_id: Option<String>,
        outcome: &mut ClientShellInput,
    ) {
        let instance_id = if self.dock_available {
            instance_id
        } else {
            None
        };
        if self.dock_instance_id == instance_id {
            return;
        }
        if let Some(previous) = self.dock_instance_id.take() {
            self.release_dock_input(&previous, outcome);
        }
        self.clear_file_preview();
        self.dock_instance_id = instance_id;
        self.set_remote_dock_frame(None, false, None, false);
        self.native_dock_pointer = false;
        self.dock_frame = None;
        self.dock_notice = None;
        self.dock_context = None;
        self.dock_last_context_revision = None;
        self.dock_min_context_revision = 0;
        self.dock_frame_revision = 0;
        self.dock_focused = self.dock_instance_id.is_some() && self.dock_focus_when_ready;
        if self.dock_focused {
            self.ports.focused = false;
        }
        self.dock_focus_when_ready = false;
        outcome.repaint = true;
    }

    /// Apply real outer dimensions before processing subsequent input or frames.
    pub(crate) fn set_dock_layout_size(
        &mut self,
        cols: u16,
        rows: u16,
        outcome: &mut ClientShellInput,
    ) {
        if self.dock_layout_size != Some((cols, rows)) {
            if let Some(preview) = &mut self.file_preview {
                preview.cancel_capture();
            }
            if self.compact_ports_visible() {
                self.dock_transition_pending = true;
                self.hits.ports_sidebar = ports::Hits::default();
                outcome.repaint = true;
            }
        }
        if self
            .dock_layout_size
            .is_some_and(|(old_cols, old_rows)| cols < old_cols || rows < old_rows)
        {
            self.ports_allow_compact = false;
        }
        let previous = self
            .dock_layout_size
            .map(|(old_cols, old_rows)| self.layout(old_cols, old_rows).dock_surface);
        self.dock_layout_size = Some((cols, rows));
        if self.ports_allow_compact {
            let layout = self.layout(cols, rows);
            if !layout.ports.is_empty() && !layout.ports_overlay {
                self.ports_allow_compact = false;
            }
        }
        if self.ports.focused && !self.ports_sidebar_present() {
            self.ports.focused = false;
            outcome.repaint = true;
        }
        let next = self.layout(cols, rows).dock_surface;
        if let Some(previous) = previous {
            self.dock_geometry_changed(previous, next, outcome);
        }
    }

    pub(super) fn dock_geometry_changed(
        &mut self,
        previous: Rect,
        next: Rect,
        outcome: &mut ClientShellInput,
    ) {
        if previous == next {
            return;
        }
        if (previous.width, previous.height) != (next.width, next.height) {
            self.invalidate_dock_geometry();
        }
        self.dock_transition_pending = true;
        if next.is_empty() {
            self.set_dock_focused(false, outcome);
        } else if let Some(instance_id) = self.dock_instance_id.clone() {
            self.release_dock_input(&instance_id, outcome);
        }
        outcome.repaint = true;
    }

    /// Capture the dock before changing the native sidebar, even on a fixed-size terminal.
    pub(super) fn change_sidebar_geometry(
        &mut self,
        outcome: &mut ClientShellInput,
        change: impl FnOnce(&mut Self),
    ) {
        let previous = self
            .dock_layout_size
            .filter(|_| self.dock_available && self.dock_visible)
            .map(|(cols, rows)| (cols, rows, self.layout(cols, rows).dock_surface));
        change(self);
        if let Some((cols, rows, previous)) = previous {
            self.dock_geometry_changed(previous, self.layout(cols, rows).dock_surface, outcome);
        }
        self.invalidate_pane_surface();
        outcome.resize = true;
        outcome.repaint = true;
    }

    pub(crate) fn invalidate_dock_context(&mut self) {
        self.clear_file_preview();
        self.invalidate_dock_geometry();
    }

    pub(crate) fn invalidate_dock_geometry(&mut self) {
        if let Some(revision) = self.dock_last_context_revision {
            self.dock_min_context_revision = revision.saturating_add(1);
        }
        self.dock_context = None;
        self.dock_frame = None;
        self.set_remote_dock_frame(None, false, None, false);
        self.native_dock_pointer = false;
    }

    /// Context is the server's full, ordered replacement for this instance.
    /// Reject stale, hidden, wrong-size, or wrong-workspace notifications.
    pub(crate) fn set_dock_context(
        &mut self,
        instance_id: &str,
        context: &crate::protocol::terminal_host::Context,
    ) -> bool {
        let expected = self
            .dock_layout_size
            .and_then(|(cols, rows)| self.dock_surface_size(cols, rows));
        let Some(snapshot) = self.snapshot.as_deref() else {
            return false;
        };
        if !self.dock_available
            || self.dock_instance_id.as_deref() != Some(instance_id)
            || !context.visible
            || context.version != 1
            || context.endpoint != "local"
            || context.workspace_id != snapshot.focused_workspace_id
            || context.tab_id != snapshot.focused_tab_id
            || expected
                != Some(ClientSurfaceSize {
                    cols: context.cols,
                    rows: context.rows,
                })
            || context.revision < self.dock_min_context_revision
            || self
                .dock_last_context_revision
                .is_some_and(|last| context.revision < last)
            || self
                .dock_context
                .as_ref()
                .is_some_and(|current| current.revision == context.revision && current != context)
        {
            return false;
        }
        if self.dock_context.as_ref() != Some(context) {
            self.dock_frame = None;
        }
        self.dock_last_context_revision = Some(context.revision);
        self.dock_context = Some(context.clone());
        true
    }

    pub(crate) fn set_dock_frame(&mut self, frame: crate::protocol::terminal_host::Frame) -> bool {
        let expected = self
            .dock_layout_size
            .and_then(|(cols, rows)| self.dock_surface_size(cols, rows));
        if !self.dock_available
            || !self.dock_visible
            || self.dock_instance_id.as_deref() != Some(frame.instance_id.as_str())
            || !crate::protocol::terminal_host::valid_frame(&frame)
            || expected
                != Some(ClientSurfaceSize {
                    cols: frame.frame.width,
                    rows: frame.frame.height,
                })
            || self.dock_context.as_ref().map(|context| context.revision)
                != Some(frame.context_revision)
            || frame.revision <= self.dock_frame_revision
        {
            return false;
        }
        self.dock_frame_revision = frame.revision;
        self.dock_frame = Some(frame);
        self.dock_notice = None;
        true
    }

    pub(crate) fn set_dock_notice(&mut self, notice: Option<String>) -> bool {
        if self.dock_notice == notice {
            return false;
        }
        self.dock_notice = notice;
        true
    }

    /// Keep the context and revision so a later valid replacement can recover.
    pub(crate) fn clear_dock_frame(&mut self) -> bool {
        self.dock_frame.take().is_some()
    }

    pub(crate) fn dock_is_focused(&self) -> bool {
        self.dock_focused
            && self.dock_available
            && self.dock_visible
            && self.dock_instance_id.is_some()
            && self
                .dock_layout_size
                .is_some_and(|(cols, rows)| self.dock_surface_size(cols, rows).is_some())
    }

    pub(super) fn dock_cursor(&self, area: Rect) -> Option<crate::protocol::CursorState> {
        let frame = &self.dock_frame.as_ref()?.frame;
        let cursor = frame.cursor.as_ref()?;
        (cursor.x < frame.width.min(area.width) && cursor.y < frame.height.min(area.height)).then(
            || crate::protocol::CursorState {
                x: area.x + cursor.x,
                y: area.y + cursor.y,
                visible: cursor.visible,
                shape: cursor.shape,
            },
        )
    }

    pub(crate) fn set_search_available(&mut self, available: bool, outcome: &mut ClientShellInput) {
        if available == (self.workspace_search != WorkspaceSearch::Unavailable) {
            return;
        }
        self.workspace_search = if available {
            WorkspaceSearch::Available
        } else {
            WorkspaceSearch::Unavailable
        };
        outcome.repaint = true;
    }

    pub(crate) fn dock_search_selected(&self) -> bool {
        matches!(
            self.workspace_search,
            WorkspaceSearch::Requested | WorkspaceSearch::Selected
        )
    }

    pub(super) fn request_workspace_search(&mut self, outcome: &mut ClientShellInput) {
        if self.workspace_search == WorkspaceSearch::Unavailable {
            return;
        }
        self.workspace_search = WorkspaceSearch::Requested;
        self.set_dock_notice(None);
        self.set_dock_visible(true, outcome);
        self.dock_focus_when_ready = self.dock_instance_id.is_none();
        self.set_dock_focused(true, outcome);
        outcome.repaint = true;
    }

    // The browser owns the tab. Only mirror focus for input during dock startup.
    pub(crate) fn sync_workspace_search(&mut self, selected: bool) -> bool {
        let requested = self.workspace_search == WorkspaceSearch::Requested;
        if self.workspace_search != WorkspaceSearch::Unavailable {
            self.workspace_search = if selected || requested {
                WorkspaceSearch::Selected
            } else {
                WorkspaceSearch::Available
            };
        }
        requested
    }

    pub(super) fn dock_shortcut_available(&self) -> bool {
        let key = crate::input::TerminalKey::new(
            KeyCode::Char('u'),
            crossterm::event::KeyModifiers::empty(),
        );
        self.workspace_fits()
            && !self.config.keybinds.matches_prefix(&key)
            && crate::input::resolve_prefix_binding(&self.config.keybinds.keybinds, &key).is_none()
    }

    pub(super) fn workspace_fits(&self) -> bool {
        self.dock_available
            && self.dock_layout_size.is_some_and(|(cols, rows)| {
                !self
                    .config
                    .layout(
                        (cols, rows),
                        self.compact_width(),
                        Some(self.activity_width),
                        self.focused_tab_count(),
                        self.sidebar_width,
                        Some(self.dock_width),
                    )
                    .dock_surface
                    .is_empty()
            })
    }

    pub(super) fn dock_input_target(&self) -> Option<ClientInputTarget> {
        if self.dock_is_focused() {
            self.dock_instance_id.clone().map(ClientInputTarget::Dock)
        } else {
            None
        }
    }

    pub(crate) fn set_dock_visible(&mut self, visible: bool, outcome: &mut ClientShellInput) {
        if !self.dock_available || self.dock_visible == visible {
            return;
        }
        if !visible {
            if let Some(instance_id) = self.dock_instance_id.clone() {
                self.release_dock_input(&instance_id, outcome);
            }
            self.dock_focused = false;
        }
        self.invalidate_dock_context();
        self.dock_focus_when_ready = visible && self.dock_instance_id.is_none();
        if visible && self.dock_instance_id.is_some() {
            self.dock_focused = true;
            self.ports.focused = false;
        }
        self.dock_visible = visible;
        self.dock_transition_pending = true;
        self.invalidate_pane_surface();
        outcome.repaint = true;
        outcome.resize = true;
        self.persist_chrome_preferences(outcome);
    }

    pub(crate) fn set_dock_focused(&mut self, focused: bool, outcome: &mut ClientShellInput) {
        let focused =
            focused && self.dock_available && self.dock_visible && self.dock_instance_id.is_some();
        if focused {
            self.focus_browser();
            self.ports.focused = false;
        }
        if self.dock_focused == focused {
            return;
        }
        if !focused {
            self.clear_file_preview();
            if let Some(instance_id) = self.dock_instance_id.clone() {
                self.release_dock_input(&instance_id, outcome);
            }
        }
        self.dock_focused = focused;
        outcome.repaint = true;
    }

    pub(super) fn release_dock_input(&mut self, instance_id: &str, outcome: &mut ClientShellInput) {
        let target = ClientInputTarget::Dock(instance_id.to_owned());
        for lease in self.input_leases.remove_target(&target) {
            let plain_text_press = lease.key.generated_text.is_some()
                && lease
                    .key
                    .vt_bytes()
                    .is_some_and(|bytes| bytes.first().is_some_and(|byte| *byte != 0x1b));
            if !plain_text_press {
                if let Some(event) = ClientPaneInputEvent::from_terminal_key(
                    lease.key.with_kind(KeyEventKind::Release),
                ) {
                    super::push_target_event(lease.target, event, outcome);
                }
            }
        }
        if self
            .dock_mouse_gesture
            .as_ref()
            .is_some_and(|gesture| gesture.instance_id == instance_id)
        {
            if let Some(gesture) = self.dock_mouse_gesture.take() {
                outcome.repaint |= gesture.native_tree;
                if gesture.native_tree {
                    self.file_drop_target = None;
                }
                let mut event = gesture.last_event;
                event.kind = MouseEventKind::Up(gesture.button);
                self.push_dock_mouse_event(
                    &gesture.instance_id,
                    event,
                    // A synthetic release must not drop files at the last hovered target.
                    if gesture.native_tree {
                        OUTSIDE_DOCK
                    } else {
                        gesture.last_position
                    },
                    gesture.geometry,
                    outcome,
                );
            }
        }
    }

    fn dock_mouse_position(
        &self,
        rect: Rect,
        mouse: MouseEvent,
        geometry: Option<crate::protocol::ClientMouseGeometry>,
    ) -> (
        ClientMousePosition,
        Option<crate::protocol::ClientMouseGeometry>,
    ) {
        let cell = ClientMousePosition::Cell {
            column: mouse
                .column
                .saturating_sub(rect.x)
                .min(rect.width.saturating_sub(1)),
            row: mouse
                .row
                .saturating_sub(rect.y)
                .min(rect.height.saturating_sub(1)),
        };
        let pixels = geometry.and_then(|geometry| {
            self.host_mouse_pixels
                .and_then(|pixels| {
                    pixels.pane_position(rect, geometry.width_px, geometry.height_px)
                })
                .and_then(|position| match position {
                    crate::input::mouse::Position::Pixels { x, y } => {
                        Some(ClientMousePosition::Pixels {
                            x,
                            y,
                            column: mouse.column.saturating_sub(rect.x),
                            row: mouse.row.saturating_sub(rect.y),
                        })
                    }
                    crate::input::mouse::Position::Cell { .. } => None,
                })
        });
        match pixels {
            Some(position) => (position, geometry),
            None => (cell, None),
        }
    }

    fn push_dock_mouse_event(
        &self,
        instance_id: &str,
        mouse: MouseEvent,
        position: ClientMousePosition,
        geometry: Option<crate::protocol::ClientMouseGeometry>,
        outcome: &mut ClientShellInput,
    ) {
        let Some(kind) = crate::protocol::ClientMouseKind::from_crossterm(mouse.kind) else {
            return;
        };
        super::push_target_event(
            ClientInputTarget::Dock(instance_id.to_owned()),
            ClientPaneInputEvent::Mouse {
                kind,
                position,
                geometry,
                modifiers: mouse.modifiers.bits(),
                lines: self.config.mouse_scroll_lines.min(u16::MAX as usize) as u16,
            },
            outcome,
        );
    }

    /// Continue a press at its original target even if focus or popup state changed.
    pub(super) fn handle_dock_mouse_gesture(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(gesture) = self.dock_mouse_gesture.as_ref() else {
            return false;
        };
        // Motion reports can lose their button bits while crossing surfaces.
        // Hide the cue, but allow a subsequent left drag to resume this press.
        // A bare up after ambiguous motion must never commit a drop.
        let suspended = gesture.last_event.kind == MouseEventKind::Moved;
        if gesture.native_tree
            && mouse.kind == MouseEventKind::Moved
            && (suspended || matches!(gesture.last_event.kind, MouseEventKind::Drag(_)))
        {
            outcome.repaint |= !suspended;
            if let Some(gesture) = self.dock_mouse_gesture.as_mut() {
                gesture.last_event = mouse;
            }
            return true;
        }
        let matches_button = match mouse.kind {
            MouseEventKind::Drag(button) => button == gesture.button,
            MouseEventKind::Up(button) => button == gesture.button && !suspended,
            _ => false,
        };
        if matches_button {
            let id = gesture.instance_id.clone();
            let rect = gesture.rect;
            let geometry = gesture.pixel_geometry;
            let valid_release = gesture.native_tree
                && self.hits.dock_surface == rect
                && mouse.kind == MouseEventKind::Up(MouseButton::Left)
                && mouse.modifiers.is_empty()
                && gesture.last_event.kind == MouseEventKind::Drag(MouseButton::Left)
                && gesture.tree_target.as_ref().is_some_and(|(pane, area)| {
                    self.files_pane_target() == Some((pane.as_str(), *area))
                });
            let point = (mouse.column, mouse.row);
            let drop = valid_release.then(|| self.file_drop_at(point)).flatten();
            let pane_drop = gesture.tree_target.as_ref().is_some_and(|(id, area)| {
                drop.as_ref().and_then(FileDrop::terminal) == Some(id.as_str())
                    && super::contains(*area, point)
            });
            // Outside the dock the browser sees just one sentinel. Only a
            // change of destination or action needs another composed frame.
            let repeated_outside = gesture.native_tree
                && gesture.last_position == OUTSIDE_DOCK
                && mouse.kind == MouseEventKind::Drag(MouseButton::Left)
                && gesture.last_event.kind == mouse.kind
                && gesture.last_event.modifiers == mouse.modifiers
                && !super::contains(rect, point);
            let previous_cue = repeated_outside.then(|| self.file_drop_cue());
            outcome.repaint |= gesture.native_tree && !repeated_outside;
            let (position, geometry) =
                if let Some(target) = drop.filter(|d| d.opens() || d.inserts_text()) {
                    let marker = if target.inserts_text() {
                        Self::FILES_TEXT_DROP
                    } else {
                        Self::FILES_EDITOR_DROP
                    };
                    self.file_drop_target = Some(target);
                    (marker, None)
                } else if pane_drop {
                    (Self::FILES_PANE_DROP, None)
                } else if gesture.native_tree
                    && (self.hits.dock_surface != rect
                        || !super::contains(rect, (mouse.column, mouse.row)))
                {
                    (OUTSIDE_DOCK, None)
                } else {
                    self.dock_mouse_position(rect, mouse, geometry)
                };
            if let Some(gesture) = self.dock_mouse_gesture.as_mut() {
                gesture.last_event = mouse;
                gesture.last_position = position;
                gesture.geometry = geometry;
            }
            if let Some(previous) = previous_cue {
                outcome.repaint |= previous != self.file_drop_cue();
                return true;
            }
            self.push_dock_mouse_event(&id, mouse, position, geometry, outcome);
            if matches!(mouse.kind, MouseEventKind::Up(_)) {
                self.dock_mouse_gesture = None;
            }
            return true;
        }
        let conflicting = matches!(
            mouse.kind,
            MouseEventKind::Down(_) | MouseEventKind::Drag(_) | MouseEventKind::Up(_)
        );
        if gesture.native_tree && conflicting {
            outcome.repaint = true;
            self.file_drop_target = None;
            let id = gesture.instance_id.clone();
            let mut release = gesture.last_event;
            release.kind = MouseEventKind::Up(gesture.button);
            self.dock_mouse_gesture = None;
            self.push_dock_mouse_event(&id, release, OUTSIDE_DOCK, None, outcome);
            // A fresh press has its own target even if the last up was lost.
            return !matches!(mouse.kind, MouseEventKind::Down(_));
        }
        conflicting
    }

    // The native surface owns its popup. Report leaving only once, and consume
    // the closing press before any underlying terminal or sidebar can act.
    pub(super) fn native_dock_outside(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.remote_dock.is_none()
            || super::contains(self.hits.dock_surface, (mouse.column, mouse.row))
        {
            return false;
        }
        if mouse.kind == MouseEventKind::Moved
            && self.dock_mouse_gesture.as_ref().is_some_and(|gesture| {
                gesture.native_tree
                    && matches!(
                        gesture.last_event.kind,
                        MouseEventKind::Drag(_) | MouseEventKind::Moved
                    )
            })
        {
            // Leave handling belongs to the captured gesture.
            self.native_dock_pointer = false;
            return false;
        }
        let close = (self.dock_menu_open || outcome.native_menu_press)
            && matches!(mouse.kind, MouseEventKind::Down(_));
        if close || (mouse.kind == MouseEventKind::Moved && self.native_dock_pointer) {
            self.native_dock_pointer = false;
            let Some(id) = self.dock_instance_id.as_deref() else {
                return false;
            };
            self.push_dock_mouse_event(id, mouse, OUTSIDE_DOCK, None, outcome);
            if let MouseEventKind::Down(button) = mouse.kind {
                self.preview_release = Some(button);
            }
        }
        close
    }

    pub(super) fn handle_dock_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let point = (mouse.column, mouse.row);
        if !self.config.mouse_capture || !self.dock_available || !self.dock_visible {
            return false;
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && super::contains(self.hits.dock_divider, point)
        {
            self.chrome_drag = Some(ClientChromeDrag::DockWidth);
            return true;
        }
        if !super::contains(self.hits.dock_surface, point) {
            if matches!(mouse.kind, MouseEventKind::Down(_))
                && self.last_composed_size.is_some_and(|(cols, rows)| {
                    super::contains(self.layout(cols, rows).pane_surface, point)
                })
            {
                self.dock_focus_when_ready = false;
                self.set_dock_focused(false, outcome);
            }
            return false;
        }
        let Some(instance_id) = self.dock_instance_id.clone() else {
            return true;
        };
        let rect = self.hits.dock_surface;
        // Focus is a client-side decision even while a fresh frame is pending.
        // The plugin may need keyboard input before it can produce that frame.
        if matches!(mouse.kind, MouseEventKind::Down(_)) {
            self.set_dock_focused(true, outcome);
        }
        // Capture the tree and divider separately. Only divider drags clamp
        // to the surface edge. A tree drag may leave and return before release.
        if self.remote_dock.is_some() {
            if matches!(
                mouse.kind,
                MouseEventKind::Down(MouseButton::Left | MouseButton::Right)
                    | MouseEventKind::Moved
                    | MouseEventKind::ScrollUp
                    | MouseEventKind::ScrollDown
            ) {
                // A second press may arrive before the browser paints its popup.
                outcome.native_menu_press |= mouse.kind == MouseEventKind::Down(MouseButton::Right);
                self.native_dock_pointer = true;
                let (position, _) = self.dock_mouse_position(rect, mouse, None);
                self.push_dock_mouse_event(&instance_id, mouse, position, None, outcome);
                let row = mouse.row - rect.y;
                let divider = self.dock_transfer_divider == Some(row);
                let tree = mouse.modifiers.is_empty()
                    && mouse.column > rect.x
                    && (self.dock_file_rows.contains(&row)
                        || self
                            .dock_transfer_divider
                            .is_some_and(|y| (2..y).contains(&row)));
                if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                    && !self.dock_menu_open
                    && !outcome.native_menu_press
                    && (divider || tree)
                {
                    self.file_drop_target = None;
                    self.dock_mouse_gesture = Some(ClientDockMouseGesture {
                        tree_target: self
                            .files_pane_target()
                            .map(|(id, rect)| (id.to_owned(), rect)),
                        native_tree: !divider,
                        instance_id,
                        rect,
                        button: MouseButton::Left,
                        last_event: mouse,
                        last_position: position,
                        geometry: None,
                        pixel_geometry: None,
                    });
                }
            }
            return true;
        }
        let Some(frame) = self.dock_frame.as_ref() else {
            return true;
        };
        let mouse_reporting = frame.mouse_reporting;
        let pixel_geometry = (frame.sgr_pixel_mouse
            && frame.pixel_width > 0
            && frame.pixel_height > 0)
            .then_some(crate::protocol::ClientMouseGeometry {
                cols: rect.width,
                rows: rect.height,
                width_px: frame.pixel_width,
                height_px: frame.pixel_height,
            });
        let (position, geometry) = self.dock_mouse_position(rect, mouse, pixel_geometry);
        match mouse.kind {
            MouseEventKind::Down(button) => {
                if mouse_reporting {
                    self.push_dock_mouse_event(&instance_id, mouse, position, geometry, outcome);
                    self.dock_mouse_gesture = Some(ClientDockMouseGesture {
                        native_tree: false,
                        tree_target: None,
                        instance_id,
                        rect,
                        button,
                        last_event: mouse,
                        last_position: position,
                        geometry,
                        pixel_geometry,
                    });
                }
            }
            MouseEventKind::Moved if mouse_reporting => {
                self.push_dock_mouse_event(&instance_id, mouse, position, geometry, outcome);
            }
            MouseEventKind::ScrollUp
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight => {
                self.push_dock_mouse_event(&instance_id, mouse, position, geometry, outcome);
            }
            MouseEventKind::Moved | MouseEventKind::Up(_) | MouseEventKind::Drag(_) => {}
        }
        true
    }
}
