//! Client-local Panel layout, entries and selection bridges.
use super::*;
use crate::protocol::files::notes::Scope;

fn note_todo_text(text: &str) -> String {
    let mut out = String::new();
    for (index, line) in text.lines().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            out.push_str(line);
        } else {
            out.push_str("- [ ] ");
            out.push_str(line);
        }
    }
    if text.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    out
}

impl ClientShellState {
    pub(super) fn current_notes_layout(&self) -> Option<ClientShellLayout> {
        let (cols, rows) = self.last_composed_size?;
        Some(self.layout(cols, rows))
    }

    pub(super) fn notes_panel_present(&self) -> bool {
        self.notes.visible
            && self
                .last_composed_size
                .is_some_and(|(cols, rows)| !self.layout(cols, rows).notes.is_empty())
    }

    pub(super) fn sync_notes_layout(
        &mut self,
        previous: Option<ClientShellLayout>,
        outcome: &mut ClientShellInput,
    ) {
        let Some((cols, rows)) = self.last_composed_size else {
            return;
        };
        let next = self.layout(cols, rows);
        let Some(previous) = previous else {
            return;
        };
        if previous.pane_surface != next.pane_surface {
            outcome.repaint = true;
            outcome.resize = true;
        } else if previous.notes != next.notes {
            outcome.repaint = true;
        }
    }

    pub(crate) fn take_notes_resize_pending(&mut self) -> bool {
        std::mem::take(&mut self.notes_layout_resize_pending)
    }

    pub(super) fn set_notes_width_from_column(
        &mut self,
        column: u16,
        grab_offset: u16,
        outcome: &mut ClientShellInput,
    ) {
        let Some(layout) = self.current_notes_layout() else {
            return;
        };
        if layout.notes.is_empty() || layout.notes_divider.is_empty() {
            return;
        }
        let main_right = layout.notes.right();
        let main_width = layout
            .pane_surface
            .width
            .saturating_add(layout.notes.width)
            .saturating_add(layout.notes_divider.width);
        let max_width = main_width
            .saturating_sub(MIN_NOTES_MAIN_WIDTH.saturating_add(layout.notes_divider.width));
        if max_width < 8 {
            return;
        }
        let width = main_right
            .saturating_sub(column.saturating_sub(grab_offset))
            .saturating_sub(layout.notes_divider.width)
            .max(MIN_NOTES_WIDTH.min(max_width))
            .min(max_width);
        if self.notes.width != width {
            self.notes.width = width;
            outcome.repaint = true;
            outcome.resize = true;
        }
    }

    pub(super) fn note_scope_for_target(
        &self,
        target: NoteScopeTarget,
        workspace_id: Option<&str>,
        tab_id: Option<&str>,
    ) -> Option<Scope> {
        match target {
            NoteScopeTarget::Global => Some(Scope::Global),
            NoteScopeTarget::Workspace => {
                let id = workspace_id?;
                self.snapshot
                    .as_deref()?
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.workspace_id == id)
                    .then(|| Scope::Workspace(id.to_owned()))
            }
            NoteScopeTarget::Tab => {
                let id = tab_id?;
                self.snapshot
                    .as_deref()?
                    .tabs
                    .iter()
                    .any(|tab| tab.tab_id == id)
                    .then(|| Scope::Tab(id.to_owned()))
            }
        }
    }

    pub(super) fn open_note_scope(&mut self, scope: Scope, outcome: &mut ClientShellInput) {
        let previous = self.current_notes_layout();
        self.notes.bind(&self.active_endpoint_id);
        if self.dock_is_focused() {
            self.set_dock_focused(false, outcome);
        }
        self.ports.focused = false;
        self.note_open(scope);
        outcome.repaint = true;
        self.sync_notes_layout(previous, outcome);
    }

    pub(super) fn open_note_target(
        &mut self,
        target: NoteScopeTarget,
        workspace_id: Option<&str>,
        tab_id: Option<&str>,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(scope) = self.note_scope_for_target(target, workspace_id, tab_id) else {
            return false;
        };
        self.open_note_scope(scope, outcome);
        true
    }

    pub(super) fn append_note_text(&mut self, scope: Scope, text: String) {
        let previous = self.current_notes_layout();
        self.notes.bind(&self.active_endpoint_id);
        self.notes.append(scope.clone(), text);
        self.ports.focused = false;
        self.note_open(scope);
        let next = self.current_notes_layout();
        if previous.is_some_and(|previous| {
            next.is_some_and(|next| previous.pane_surface != next.pane_surface)
        }) {
            self.notes_layout_resize_pending = true;
        }
    }

    pub(super) fn append_selection_to_note(
        &mut self,
        pane_id: String,
        workspace_id: String,
        tab_id: String,
        target: NoteScopeTarget,
        todo: bool,
        outcome: &mut ClientShellInput,
    ) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        if !snapshot.panes.iter().any(|pane| {
            pane.pane_id == pane_id && pane.workspace_id == workspace_id && pane.tab_id == tab_id
        }) {
            return;
        }
        let Some(scope) =
            self.note_scope_for_target(target, Some(workspace_id.as_str()), Some(tab_id.as_str()))
        else {
            return;
        };
        let Some((anchor, cursor)) = self.selection.as_ref().and_then(|selection| {
            (selection.pane_id == pane_id && selection.is_visible())
                .then(|| selection.ordered_cells())
        }) else {
            return;
        };
        let content_revision = self
            .pane_surface
            .as_ref()
            .and_then(|surface| surface.panes.iter().find(|pane| pane.pane_id == pane_id))
            .map(|pane| pane.content_revision);
        let endpoint = self.active_endpoint_id.clone();
        self.push_endpoint_method_with_kind(
            crate::api::schema::Method::PaneSelectionRead(
                crate::api::schema::PaneSelectionReadParams {
                    pane_id,
                    anchor: crate::api::schema::PaneTextPoint {
                        row: anchor.0,
                        col: anchor.1,
                    },
                    cursor: crate::api::schema::PaneTextPoint {
                        row: cursor.0,
                        col: cursor.1,
                    },
                    content_revision,
                },
            ),
            PendingEndpointKind::NoteSelection {
                scope,
                todo,
                endpoint,
            },
            outcome,
        );
    }

    pub(super) fn complete_note_selection(
        &mut self,
        scope: Scope,
        todo: bool,
        endpoint: ClientEndpointId,
        result: Result<crate::api::schema::ResponseResult, ClientShellEndpointError>,
    ) -> (bool, Vec<ClientShellAction>) {
        if endpoint != self.active_endpoint_id {
            return (false, Vec::new());
        }
        match result {
            Ok(crate::api::schema::ResponseResult::PaneSelection { text, .. })
                if !text.is_empty() =>
            {
                let text = if todo { note_todo_text(&text) } else { text };
                if text.is_empty() {
                    return (false, Vec::new());
                }
                self.append_note_text(scope, text);
                (true, Vec::new())
            }
            Ok(crate::api::schema::ResponseResult::PaneSelection { .. }) => (false, Vec::new()),
            Ok(_) => {
                self.set_endpoint_error("endpoint returned an unexpected selection result");
                (true, Vec::new())
            }
            Err(_) => (true, Vec::new()),
        }
    }

    pub(super) fn open_notes_menu(&mut self, x: u16, y: u16) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let workspace_id = snapshot.focused_workspace_id.clone().unwrap_or_default();
        let tab_id = snapshot.focused_tab_id.clone().unwrap_or_default();
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Notes {
                endpoint: self.active_endpoint_id.clone(),
                boot: snapshot.boot_id.clone(),
                generation: self.active_snapshot_generation,
                workspace_id,
                tab_id,
                visible: self.notes.visible,
            },
            x,
            y,
            highlighted: 0,
        }));
        self.hits.context_menu_rows.clear();
        self.hits.context_menu_separators.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> ClientShellState {
        let mut state = ClientShellState::new(ClientShellConfig::from_config(
            &crate::config::Config::default(),
        ));
        state.last_composed_size = Some((120, 30));
        state
    }

    #[test]
    fn notes_panel_shrinks_terminal_and_drag_keeps_usable_main() {
        let mut state = state();
        let hidden = state.layout(120, 30);
        state.notes.visible = true;
        let shown = state.layout(120, 30);
        assert_eq!(shown.notes.width, DEFAULT_NOTES_WIDTH);
        assert!(shown.pane_surface.width < hidden.pane_surface.width);
        assert_eq!(shown.pane_surface.right(), shown.notes_divider.x);
        assert_eq!(shown.notes.right(), hidden.pane_surface.right());

        let mut outcome = ClientShellInput::default();
        let target = shown.notes_divider.x.saturating_sub(4);
        state.set_notes_width_from_column(target, 0, &mut outcome);
        assert!(outcome.resize);
        assert!(state.layout(120, 30).pane_surface.width >= MIN_NOTES_MAIN_WIDTH);

        state.notes.zoom = true;
        let zoom = state.layout(120, 30);
        assert_eq!(zoom.pane_surface.width, 0);
        assert_eq!(zoom.notes.width, hidden.pane_surface.width);
        assert!(zoom.notes_divider.is_empty());
    }

    #[test]
    fn notes_entry_menu_opens_each_scope_and_restores_hidden_panel() {
        let mut state = state();
        state.set_snapshot(Box::new(super::super::tests::snapshot()));
        state.open_notes_menu(1, 1);
        let Some(ClientShellOverlay::ContextMenu(menu)) = state.overlay.as_ref() else {
            panic!("notes menu");
        };
        let actions = menu
            .items()
            .into_iter()
            .map(|item| item.action)
            .collect::<Vec<_>>();
        assert_eq!(
            actions,
            vec![
                ClientContextMenuAction::NoteOpen(NoteScopeTarget::Global),
                ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
                ClientContextMenuAction::NoteOpen(NoteScopeTarget::Tab),
            ]
        );

        let mut outcome = ClientShellInput::default();
        state.activate_context_menu_item(2, &mut outcome);
        assert!(state.notes.visible && state.notes.focused);

        state.open_notes_menu(1, 1);
        let Some(ClientShellOverlay::ContextMenu(menu)) = state.overlay.as_ref() else {
            panic!("visible notes menu");
        };
        let hide = menu
            .items()
            .into_iter()
            .position(|item| item.action == ClientContextMenuAction::NoteHide)
            .expect("hide panel entry");
        state.activate_context_menu_item(hide, &mut outcome);
        assert!(!state.notes.visible && !state.notes.focused);
    }
}
