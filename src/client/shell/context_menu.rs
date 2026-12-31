use super::*;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Primary,
    Worktree,
    Organize,
    Details,
    Notes,
    Visibility,
    Close,
    Remove,
    Cancel,
}

fn section(action: ClientContextMenuAction) -> Section {
    use ClientContextMenuAction::*;
    match action {
        NewWorktree | OpenWorktree => Section::Worktree,
        Background | LocalMove | Sessions | Import | ShowPool | PoolAttach => Section::Organize,
        Details | CopyId | CopyCommand => Section::Details,
        NoteOpen(_) => Section::Notes,
        Hide | Unhide | UnhideAll | NoteHide => Section::Visibility,
        Close => Section::Close,
        RemoveWorktree | PoolTerminate | PoolConfirm => Section::Remove,
        Dismiss => Section::Cancel,
        _ => Section::Primary,
    }
}

impl ClientContextMenuOverlay {
    pub(super) fn items(&self) -> Vec<ClientContextMenuItem<'_>> {
        use ClientContextMenuAction as Action;

        fn item(label: &str, action: ClientContextMenuAction) -> ClientContextMenuItem<'_> {
            ClientContextMenuItem { label, action }
        }
        let mut items = match &self.target {
            ClientContextMenuTarget::Reader(target) => {
                return target.groups().into_iter().flatten().collect();
            }
            ClientContextMenuTarget::Editor(target) => {
                return target.groups().into_iter().flatten().collect();
            }
            ClientContextMenuTarget::Picker(menu) => return menu.items(),
            ClientContextMenuTarget::Notes { visible, .. } => {
                let mut items = vec![
                    item("G  Global notes", Action::NoteOpen(NoteScopeTarget::Global)),
                    item(
                        "W  Workspace notes",
                        Action::NoteOpen(NoteScopeTarget::Workspace),
                    ),
                    item("T  Terminal notes", Action::NoteOpen(NoteScopeTarget::Tab)),
                ];
                if *visible {
                    items.push(item("Hide panel", Action::NoteHide));
                }
                return items;
            }
            ClientContextMenuTarget::Pane { .. } => {
                return self.pane_groups().into_iter().flatten().collect();
            }
            ClientContextMenuTarget::Sidebar(item_target) => {
                if item_target.hidden {
                    vec![
                        item("Unhide", Action::Unhide),
                        item("Unhide all", Action::UnhideAll),
                    ]
                } else {
                    vec![item("Hide", Action::Hide)]
                }
            }
            ClientContextMenuTarget::Agents { .. } => {
                vec![item("Background pool...", Action::ShowPool)]
            }
            ClientContextMenuTarget::Hidden(_) => vec![item("Unhide all", Action::UnhideAll)],
            ClientContextMenuTarget::Pool {
                entries,
                selected,
                confirming,
                can_attach,
                can_terminate,
                ..
            } => {
                let Some((_, name, status)) = entries.get(*selected) else {
                    return vec![item("Background pool is empty", Action::Dismiss)];
                };
                if *confirming {
                    return vec![
                        item("Cancel", Action::Dismiss),
                        item(name.as_str(), Action::Dismiss),
                        item("Confirm termination", Action::PoolConfirm),
                    ];
                }
                let mut choices = vec![
                    item(name.as_str(), Action::Dismiss),
                    item(status.as_str(), Action::Dismiss),
                ];
                if *can_attach {
                    choices.push(item("Attach here", Action::PoolAttach));
                }
                if *can_terminate {
                    choices.push(item("Terminate...", Action::PoolTerminate));
                }
                choices
            }
            ClientContextMenuTarget::Workspace { is_git: false, .. } => {
                vec![item("Rename", Action::Rename), item("Close", Action::Close)]
            }
            ClientContextMenuTarget::Workspace {
                is_linked_worktree: false,
                has_worktree_children: false,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item("Close", Action::Close),
                item("New worktree", Action::NewWorktree),
                item("Open worktree...", Action::OpenWorktree),
            ],
            ClientContextMenuTarget::Workspace {
                is_linked_worktree: true,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item("Close", Action::Close),
                item("Delete worktree checkout...", Action::RemoveWorktree),
            ],
            ClientContextMenuTarget::Workspace {
                has_worktree_children: true,
                close_group,
                collapsed,
                ..
            } => vec![
                item("Rename", Action::Rename),
                item(
                    if *close_group { "Close group" } else { "Close" },
                    Action::Close,
                ),
                item("New worktree", Action::NewWorktree),
                item("Open worktree...", Action::OpenWorktree),
                item(
                    if *collapsed { "Expand" } else { "Collapse" },
                    Action::ToggleGroup,
                ),
            ],
            ClientContextMenuTarget::Tab { .. } => vec![
                item("New tab", Action::NewTab),
                item("Rename", Action::Rename),
                item("Close", Action::Close),
            ],
        };
        if let Some(menu) = self.organization_menu() {
            items.extend(menu.items());
        }
        if matches!(
            self.target,
            ClientContextMenuTarget::Workspace {
                sidebar: Some(_),
                ..
            }
        ) {
            items.push(item("Hide", Action::Hide));
        }
        match &self.target {
            ClientContextMenuTarget::Workspace { .. } => {
                items.push(item(
                    "W  Workspace notes",
                    Action::NoteOpen(NoteScopeTarget::Workspace),
                ));
                items.push(item(
                    "G  Global notes",
                    Action::NoteOpen(NoteScopeTarget::Global),
                ));
            }
            ClientContextMenuTarget::Tab { .. } => {
                items.push(item(
                    "T  Terminal notes",
                    Action::NoteOpen(NoteScopeTarget::Tab),
                ));
                items.push(item(
                    "G  Global notes",
                    Action::NoteOpen(NoteScopeTarget::Global),
                ));
            }
            _ => {}
        }
        // Keep action order identical for keyboard, painted rows and dispatch.
        items.sort_by_key(|item| section(item.action));
        items
    }

    pub(super) fn pane_groups(&self) -> Vec<Vec<ClientContextMenuItem<'_>>> {
        use ClientContextMenuAction as Action;

        fn item(label: &str, action: ClientContextMenuAction) -> ClientContextMenuItem<'_> {
            ClientContextMenuItem { label, action }
        }
        let ClientContextMenuTarget::Pane {
            source_pane_id,
            has_manual_label,
            staged_image,
            right_click_label,
            has_selection,
            ..
        } = &self.target
        else {
            return Vec::new();
        };
        let mut groups = Vec::new();
        let mut layout = Vec::new();
        if source_pane_id.is_some() {
            layout.push(item("Swap with focused pane", Action::SwapWithFocusedPane));
        }
        layout.extend([
            item("Split right", Action::SplitRight),
            item("Split down", Action::SplitDown),
            item("Zoom", Action::Zoom),
        ]);
        groups.push(layout);
        if let Some(menu) = self.organization_menu() {
            let (move_actions, details): (Vec<_>, Vec<_>) = menu
                .items()
                .into_iter()
                .partition(|item| section(item.action) != Section::Details);
            groups.extend([move_actions, details]);
        }
        let mut naming = vec![item("Rename pane", Action::RenamePane)];
        if *has_manual_label {
            naming.push(item("Clear pane name", Action::ClearPaneName));
        }
        naming.push(item(
            right_click_label.as_str(),
            Action::ToggleRightClickPassthrough,
        ));
        groups.push(naming);
        if let Some(image) = *staged_image {
            groups.push(vec![
                item(
                    "Copy image path",
                    Action::RecoverImage(image, ImageRecovery::Copy),
                ),
                item(
                    "Insert image path",
                    Action::RecoverImage(image, ImageRecovery::Reinsert),
                ),
            ]);
        }
        groups.push(vec![
            item("T  Terminal notes", Action::NoteOpen(NoteScopeTarget::Tab)),
            item("G  Global notes", Action::NoteOpen(NoteScopeTarget::Global)),
        ]);
        if *has_selection {
            groups.push(vec![
                item(
                    "Append selection to G",
                    Action::NoteAppendSelection(NoteScopeTarget::Global, false),
                ),
                item(
                    "Append selection to W",
                    Action::NoteAppendSelection(NoteScopeTarget::Workspace, false),
                ),
                item(
                    "Append selection to T",
                    Action::NoteAppendSelection(NoteScopeTarget::Tab, false),
                ),
            ]);
            groups.push(vec![
                item(
                    "Append todo to G",
                    Action::NoteAppendSelection(NoteScopeTarget::Global, true),
                ),
                item(
                    "Append todo to W",
                    Action::NoteAppendSelection(NoteScopeTarget::Workspace, true),
                ),
                item(
                    "Append todo to T",
                    Action::NoteAppendSelection(NoteScopeTarget::Tab, true),
                ),
            ]);
        }
        groups.push(vec![item("Close pane", Action::ClosePane)]);
        groups.retain(|group| !group.is_empty());
        groups
    }

    pub(super) fn layout_rows(&self) -> Vec<ClientContextMenuLayoutRow<'_>> {
        if matches!(
            self.target,
            ClientContextMenuTarget::Pane { .. }
                | ClientContextMenuTarget::Editor(_)
                | ClientContextMenuTarget::Reader(_)
        ) {
            let mut rows = Vec::new();
            let mut index = 0;
            let groups = match &self.target {
                ClientContextMenuTarget::Reader(target) => target.groups(),
                ClientContextMenuTarget::Editor(target) => target.groups(),
                _ => self.pane_groups(),
            };
            for (group_index, group) in groups
                .into_iter()
                .filter(|group| !group.is_empty())
                .enumerate()
            {
                if group_index > 0 {
                    rows.push(ClientContextMenuLayoutRow::Separator);
                }
                for item in group {
                    rows.push(ClientContextMenuLayoutRow::Item { item, index });
                    index += 1;
                }
            }
            return rows;
        }
        let mut rows = Vec::new();
        let mut previous = None;
        for (index, item) in self.items().into_iter().enumerate() {
            let current = section(item.action);
            if previous.is_some_and(|last| last != current) {
                rows.push(ClientContextMenuLayoutRow::Separator);
            }
            rows.push(ClientContextMenuLayoutRow::Item { item, index });
            previous = Some(current);
        }
        rows
    }

    pub(super) fn highlighted_layout_row(&self) -> usize {
        if self.is_choice_list() {
            return self.highlighted;
        }
        let layout = self.layout_rows();
        layout_highlighted_row(&layout, self.highlighted)
    }

    pub(super) fn move_selection(&mut self, delta: isize, height: usize) {
        if self.is_choice_list() {
            let count = self.item_count();
            if count == 0 {
                return;
            }
            self.highlighted = (self.highlighted as isize + delta)
                .clamp(0, count.saturating_sub(1) as isize) as usize;
            let top = self.first_row(height, count);
            self.set_top(top);
            return;
        }
        let (next, top) = {
            let layout = self.layout_rows();
            let count = layout_item_count(&layout);
            if count == 0 {
                return;
            }
            let next = (self.highlighted as isize + delta)
                .clamp(0, count.saturating_sub(1) as isize) as usize;
            let row = layout_highlighted_row(&layout, next);
            let top = self.first_row_at(height, layout.len(), row);
            (next, top)
        };
        self.highlighted = next;
        self.set_top(top);
    }

    pub(super) fn select_edge(&mut self, end: bool, height: usize) {
        if self.is_choice_list() {
            let count = self.item_count();
            if count == 0 {
                return;
            }
            self.highlighted = if end { count - 1 } else { 0 };
            let top = self.first_row(height, count);
            self.set_top(top);
            return;
        }
        let (next, top) = {
            let layout = self.layout_rows();
            let Some(index) = (if end {
                layout.iter().rev().find_map(|row| match row {
                    ClientContextMenuLayoutRow::Item { index, .. } => Some(*index),
                    ClientContextMenuLayoutRow::Separator => None,
                })
            } else {
                layout.iter().find_map(|row| match row {
                    ClientContextMenuLayoutRow::Item { index, .. } => Some(*index),
                    ClientContextMenuLayoutRow::Separator => None,
                })
            }) else {
                return;
            };
            let row = layout_highlighted_row(&layout, index);
            let top = self.first_row_at(height, layout.len(), row);
            (index, top)
        };
        self.highlighted = next;
        self.set_top(top);
    }

    pub(super) fn page_selection(&mut self, down: bool, height: usize) {
        let page = height.saturating_sub(1).max(1);
        let delta = isize::try_from(page).unwrap_or(isize::MAX);
        self.move_selection(if down { delta } else { -delta }, height);
    }

    pub(super) fn scroll_selection(&mut self, down: bool, height: usize) {
        if self.is_choice_list() {
            let count = self.item_count();
            if count <= height {
                return;
            }
            let first = self.first_row(height, count);
            let next = if down {
                (first + 3).min(count - height)
            } else {
                first.saturating_sub(3)
            };
            let offset = self
                .highlighted
                .saturating_sub(first)
                .min(height.saturating_sub(1));
            self.highlighted = (next + offset).min(count - 1);
            self.set_top(next);
            return;
        }
        let (next, index) = {
            let layout = self.layout_rows();
            let count = layout.len();
            if count <= height {
                return;
            }
            let current = layout_highlighted_row(&layout, self.highlighted);
            let first = self.first_row_at(height, count, current);
            let next = if down {
                (first + 3).min(count - height)
            } else {
                first.saturating_sub(3)
            };
            let offset = current.saturating_sub(first).min(height.saturating_sub(1));
            let target = next + offset;
            let index = layout
                .iter()
                .enumerate()
                .filter_map(|(row, entry)| match entry {
                    ClientContextMenuLayoutRow::Item { index, .. }
                        if row >= next && row < next + height =>
                    {
                        Some((row.abs_diff(target), row, *index))
                    }
                    _ => None,
                })
                .min()
                .map(|(_, _, index)| index)
                .or_else(|| layout_action_index_near_row(&layout, target));
            (next, index)
        };
        if let Some(index) = index {
            self.highlighted = index;
        }
        self.set_top(next);
    }
}

fn pane_right_click_label(
    right_click_passthrough: bool,
    modifiers: Option<crossterm::event::KeyModifiers>,
) -> String {
    let state = if right_click_passthrough {
        "pane→Herdr"
    } else {
        "Herdr→pane"
    };
    match modifiers.map(format_passthrough_modifiers) {
        Some(modifiers) if !modifiers.is_empty() => format!("{state} {modifiers}+right-click"),
        _ => format!("{state} right-click"),
    }
}

fn format_passthrough_modifiers(modifiers: crossterm::event::KeyModifiers) -> String {
    use crossterm::event::KeyModifiers;
    let mut parts = Vec::new();
    if modifiers.contains(KeyModifiers::CONTROL) {
        parts.push("ctrl");
    }
    if modifiers.contains(KeyModifiers::ALT) {
        parts.push("alt");
    }
    if modifiers.contains(KeyModifiers::SHIFT) {
        parts.push("shift");
    }
    if modifiers.contains(KeyModifiers::SUPER) {
        parts.push(if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "super"
        });
    }
    if modifiers.contains(KeyModifiers::HYPER) {
        parts.push("hyper");
    }
    if modifiers.contains(KeyModifiers::META) {
        parts.push("meta");
    }
    parts.join("+")
}

fn layout_highlighted_row(layout: &[ClientContextMenuLayoutRow<'_>], highlighted: usize) -> usize {
    layout
        .iter()
        .position(|row| {
            matches!(
                row,
                ClientContextMenuLayoutRow::Item { index, .. } if *index == highlighted
            )
        })
        .unwrap_or(highlighted)
}

fn layout_item_count(layout: &[ClientContextMenuLayoutRow<'_>]) -> usize {
    layout
        .iter()
        .filter(|row| matches!(row, ClientContextMenuLayoutRow::Item { .. }))
        .count()
}

fn layout_action_index_near_row(
    layout: &[ClientContextMenuLayoutRow<'_>],
    target_row: usize,
) -> Option<usize> {
    let mut best: Option<(usize, bool, usize, usize)> = None;
    for (row, entry) in layout.iter().enumerate() {
        let ClientContextMenuLayoutRow::Item { index, .. } = entry else {
            continue;
        };
        let distance = row.abs_diff(target_row);
        let above = row < target_row;
        if best.is_none_or(|(best_distance, best_above, best_row, _)| {
            (distance, above, row) < (best_distance, best_above, best_row)
        }) {
            best = Some((distance, above, row, *index));
        }
    }
    best.map(|(_, _, _, index)| index)
}

impl ClientShellState {
    pub(super) fn advertises_pool_method(&self, method: &str) -> bool {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id == self.active_endpoint_id)
            .and_then(|endpoint| endpoint.methods.as_ref())
            .is_some_and(|methods| methods.contains(method))
    }

    pub(super) fn open_workspace_context_menu(&mut self, workspace_id: String, x: u16, y: u16) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(workspace) = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
        else {
            return;
        };
        let worktree = workspace.worktree.as_ref();
        let has_worktree_children = worktree.is_some_and(|worktree| {
            !worktree.is_linked_worktree
                && snapshot.workspaces.iter().any(|candidate| {
                    candidate.worktree.as_ref().is_some_and(|candidate| {
                        candidate.key == worktree.key && candidate.is_linked_worktree
                    })
                })
        });
        let close_group = super::sidebar::workspace_close_is_group(snapshot, workspace);
        let collapsed = worktree.is_some_and(|worktree| {
            self.group_is_collapsed(&self.active_endpoint_id, &worktree.key)
        });
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Workspace {
                endpoint: self.active_endpoint_id.clone(),
                organize: self.workspace_menu(&workspace_id, x, y),
                sidebar: self.sidebar_item(
                    &self.active_endpoint_id,
                    sections::SPACES,
                    &workspace_id,
                ),
                workspace_id,
                is_git: worktree.is_some() || workspace.branch.is_some(),
                is_linked_worktree: worktree.is_some_and(|worktree| worktree.is_linked_worktree),
                has_worktree_children,
                close_group,
                collapsed,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn open_tab_context_menu(&mut self, tab_id: String, x: u16, y: u16) {
        let Some(tab) = self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id))
        else {
            return;
        };
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Tab {
                endpoint: self.active_endpoint_id.clone(),
                organize: self.tab_menu(&tab_id, x, y),
                tab_id,
                workspace_id: tab.workspace_id.clone(),
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(super) fn open_pane_context_menu(&mut self, pane_id: String, x: u16, y: u16) {
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(pane) = snapshot.panes.iter().find(|pane| pane.pane_id == pane_id) else {
            return;
        };
        let source_pane_id = snapshot
            .focused_pane_id
            .clone()
            .filter(|focused| focused != &pane_id);
        let staged_image = self
            .staged_image
            .as_ref()
            .filter(|staged| {
                staged.pane_id == pane_id
                    && matches!(
                        self.clipboard_image_target(),
                        Some(crate::protocol::ClientClipboardImageTarget::Pane(id)) if id == pane_id
                    )
            })
            .map(|staged| staged.image);
        let right_click_label = pane_right_click_label(
            pane.right_click_passthrough,
            self.config.right_click_passthrough_modifiers,
        );
        let has_selection = self
            .selection
            .as_ref()
            .is_some_and(|selection| selection.pane_id == pane_id && selection.is_visible());
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Pane {
                endpoint: self.active_endpoint_id.clone(),
                staged_image,
                organize: self.pane_menu(&pane_id, x, y),
                pane_id,
                workspace_id: pane.workspace_id.clone(),
                tab_id: pane.tab_id.clone(),
                source_pane_id,
                has_manual_label: pane.label.is_some(),
                right_click_passthrough: pane.right_click_passthrough,
                right_click_label,
                has_selection,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    fn context_menu_viewport_height(&self) -> usize {
        self.hits
            .context_menu_rows
            .len()
            .saturating_add(self.hits.context_menu_separators.len())
            .max(1)
    }

    pub(super) fn move_context_menu_selection(&mut self, delta: isize) {
        let height = self.context_menu_viewport_height();
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        menu.move_selection(delta, height);
    }

    pub(super) fn select_context_menu_edge(&mut self, end: bool) {
        let height = self.context_menu_viewport_height();
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        menu.select_edge(end, height);
    }

    pub(super) fn page_context_menu_selection(&mut self, down: bool) {
        let height = self.context_menu_viewport_height();
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        menu.page_selection(down, height);
    }

    pub(super) fn scroll_context_menu(&mut self, down: bool) {
        let height = self.context_menu_viewport_height();
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.as_mut() else {
            return;
        };
        menu.scroll_selection(down, height);
    }

    pub(super) fn dismiss_context_menu(&mut self) {
        self.overlay = None;
        self.hits.context_menu_rows.clear();
        self.hits.context_menu_separators.clear();
    }

    pub(super) fn activate_context_menu_item(
        &mut self,
        index: usize,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::ContextMenu(menu)) = self.overlay.take() else {
            return;
        };
        let Some(action) = menu.action_at(index) else {
            outcome.repaint = true;
            return;
        };
        outcome.repaint = true;
        self.hits.context_menu_rows.clear();
        self.hits.context_menu_separators.clear();
        if let Some(bound) = menu.organization_menu() {
            if !bound.current(self) {
                return;
            }
        }
        match menu.target {
            ClientContextMenuTarget::Reader(target) => target.activate(self, action, outcome),
            ClientContextMenuTarget::Editor(target) => target.activate(self, action, outcome),
            ClientContextMenuTarget::Picker(bound) => {
                self.choose_organization(*bound, action, outcome);
            }
            ClientContextMenuTarget::Workspace {
                organize: Some(bound),
                ..
            }
            | ClientContextMenuTarget::Tab {
                organize: Some(bound),
                ..
            }
            | ClientContextMenuTarget::Pane {
                organize: Some(bound),
                ..
            } if bound.handles(action) => {
                self.choose_organization(*bound, action, outcome);
            }
            ClientContextMenuTarget::Agents {
                endpoint,
                boot,
                generation,
            } => {
                if endpoint == self.active_endpoint_id
                    && self.endpoint_is_online(&endpoint)
                    && generation == self.active_snapshot_generation
                    && self.snapshot.as_ref().is_some_and(|s| s.boot_id == boot)
                    && self.advertises_pool_method("agent.pool.v1")
                {
                    self.open_background_drawer(outcome);
                }
            }
            ClientContextMenuTarget::Hidden(section) => self.unhide_all(section, outcome),
            ClientContextMenuTarget::Sidebar(item)
                if action == ClientContextMenuAction::UnhideAll =>
            {
                if self.sidebar_item_current(&item) {
                    self.unhide_all(item.section, outcome);
                }
            }
            ClientContextMenuTarget::Workspace {
                sidebar: Some(item),
                ..
            } if action == ClientContextMenuAction::Hide => {
                self.set_sidebar_hidden(&item, true, outcome)
            }
            ClientContextMenuTarget::Sidebar(item) => {
                self.set_sidebar_hidden(&item, action == ClientContextMenuAction::Hide, outcome);
            }
            // The side panel's Pool target is bound on right-down.
            ClientContextMenuTarget::Pool { .. } => {}
            ClientContextMenuTarget::Notes {
                endpoint,
                boot,
                generation,
                workspace_id,
                tab_id,
                ..
            } => {
                if action == ClientContextMenuAction::NoteHide {
                    self.note_close_panel(outcome);
                } else if let ClientContextMenuAction::NoteOpen(target) = action {
                    let current = endpoint == self.active_endpoint_id
                        && self.endpoint_is_online(&endpoint)
                        && generation == self.active_snapshot_generation
                        && self
                            .snapshot
                            .as_ref()
                            .is_some_and(|snapshot| snapshot.boot_id == boot);
                    if current {
                        self.open_note_target(
                            target,
                            Some(workspace_id.as_str()),
                            Some(tab_id.as_str()),
                            outcome,
                        );
                    }
                }
            }
            ClientContextMenuTarget::Workspace {
                endpoint,
                workspace_id,
                close_group,
                ..
            } => {
                if let ClientContextMenuAction::NoteOpen(target) = action {
                    if endpoint == self.active_endpoint_id && self.endpoint_is_online(&endpoint) {
                        self.open_note_target(target, Some(workspace_id.as_str()), None, outcome);
                    }
                } else {
                    self.activate_workspace_context_action(
                        workspace_id,
                        close_group,
                        action,
                        outcome,
                    );
                }
            }
            ClientContextMenuTarget::Tab {
                endpoint,
                tab_id,
                workspace_id,
                ..
            } => {
                if let ClientContextMenuAction::NoteOpen(target) = action {
                    if endpoint == self.active_endpoint_id && self.endpoint_is_online(&endpoint) {
                        self.open_note_target(
                            target,
                            Some(workspace_id.as_str()),
                            Some(tab_id.as_str()),
                            outcome,
                        );
                    }
                } else {
                    self.activate_tab_context_action(tab_id, workspace_id, action, outcome);
                }
            }
            ClientContextMenuTarget::Pane {
                endpoint,
                pane_id,
                workspace_id,
                tab_id,
                source_pane_id,
                right_click_passthrough,
                ..
            } => {
                if endpoint == self.active_endpoint_id && self.endpoint_is_online(&endpoint) {
                    match action {
                        ClientContextMenuAction::NoteOpen(target) => {
                            self.open_note_target(
                                target,
                                Some(workspace_id.as_str()),
                                Some(tab_id.as_str()),
                                outcome,
                            );
                        }
                        ClientContextMenuAction::NoteAppendSelection(target, todo) => {
                            self.append_selection_to_note(
                                pane_id,
                                workspace_id,
                                tab_id,
                                target,
                                todo,
                                outcome,
                            );
                        }
                        _ => self.activate_pane_context_action(
                            pane_id,
                            workspace_id,
                            source_pane_id,
                            right_click_passthrough,
                            action,
                            outcome,
                        ),
                    }
                } else if !matches!(
                    action,
                    ClientContextMenuAction::NoteOpen(_)
                        | ClientContextMenuAction::NoteAppendSelection(_, _)
                        | ClientContextMenuAction::NoteHide
                ) {
                    self.activate_pane_context_action(
                        pane_id,
                        workspace_id,
                        source_pane_id,
                        right_click_passthrough,
                        action,
                        outcome,
                    );
                }
            }
        }
        outcome.repaint = true;
    }

    fn activate_workspace_context_action(
        &mut self,
        workspace_id: String,
        close_group: bool,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::input::KeybindAction;

        match action {
            ClientContextMenuAction::Rename => {
                let label = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| {
                        snapshot
                            .workspaces
                            .iter()
                            .find(|workspace| workspace.workspace_id == workspace_id)
                    })
                    .map(|workspace| workspace.label.clone());
                if let Some(label) = label {
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        title: "rename workspace",
                        input: TextEditor::new(&label, false),
                        target: ClientRenameTarget::Workspace { workspace_id },
                    }));
                }
            }
            ClientContextMenuAction::Close => {
                self.request_workspace_close(workspace_id, Some(close_group), outcome);
            }
            ClientContextMenuAction::NewWorktree => {
                self.begin_worktree_action_for(KeybindAction::NewWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::OpenWorktree => {
                self.begin_worktree_action_for(KeybindAction::OpenWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::RemoveWorktree => {
                self.begin_worktree_action_for(KeybindAction::RemoveWorktree, workspace_id, outcome)
            }
            ClientContextMenuAction::ToggleGroup => {
                let key = self.snapshot.as_deref().and_then(|snapshot| {
                    snapshot
                        .workspaces
                        .iter()
                        .find(|workspace| workspace.workspace_id == workspace_id)
                        .and_then(|workspace| workspace.worktree.as_ref())
                        .map(|worktree| worktree.key.clone())
                });
                if let Some(key) = key {
                    let endpoint_id = self.active_endpoint_id.clone();
                    self.toggle_collapsed_group(&endpoint_id, key);
                    self.persist_chrome_preferences(outcome);
                }
            }
            _ => {}
        }
    }

    fn activate_tab_context_action(
        &mut self,
        tab_id: String,
        workspace_id: String,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{Method, TabTarget};

        self.push_endpoint_method(
            Method::TabFocus(TabTarget {
                tab_id: tab_id.clone(),
            }),
            outcome,
        );
        match action {
            ClientContextMenuAction::NewTab => {
                if self.config.prompt_new_tab_name {
                    let default_name = (self
                        .snapshot
                        .as_deref()
                        .map(|snapshot| {
                            snapshot
                                .tabs
                                .iter()
                                .filter(|tab| tab.workspace_id == workspace_id)
                                .count()
                        })
                        .unwrap_or(0)
                        + 1)
                    .to_string();
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        title: "new tab",
                        input: TextEditor::new(&default_name, true),
                        target: ClientRenameTarget::NewTab {
                            workspace_id,
                            default_name,
                        },
                    }));
                } else {
                    self.push_endpoint_method(
                        Method::TabCreate(crate::api::schema::TabCreateParams {
                            workspace_id: Some(workspace_id),
                            cwd: None,
                            focus: true,
                            label: None,
                            env: Default::default(),
                        }),
                        outcome,
                    );
                }
            }
            ClientContextMenuAction::Rename => {
                let tab = self
                    .snapshot
                    .as_deref()
                    .and_then(|snapshot| snapshot.tabs.iter().find(|tab| tab.tab_id == tab_id));
                if let Some(tab) = tab {
                    self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                        title: "rename tab",
                        input: TextEditor::new(&tab.label, false),
                        target: ClientRenameTarget::Tab {
                            tab_id,
                            auto_name: !tab.custom_label,
                            original_name: tab.label.clone(),
                        },
                    }));
                }
            }
            ClientContextMenuAction::Close => {
                self.request_tab_close(tab_id, outcome);
            }
            _ => {}
        }
    }

    fn activate_pane_context_action(
        &mut self,
        pane_id: String,
        workspace_id: String,
        source_pane_id: Option<String>,
        right_click_passthrough: bool,
        action: ClientContextMenuAction,
        outcome: &mut ClientShellInput,
    ) {
        use crate::api::schema::{
            Method, PaneInputSetParams, PaneRenameParams, PaneRightClickTarget, PaneSplitParams,
            PaneSwapParams, PaneTarget, PaneZoomMode, PaneZoomParams, SplitDirection,
        };

        match action {
            ClientContextMenuAction::RenamePane => {
                let label = self.snapshot.as_deref().and_then(|snapshot| {
                    snapshot
                        .panes
                        .iter()
                        .find(|pane| pane.pane_id == pane_id)
                        .and_then(|pane| pane.label.clone())
                });
                self.overlay = Some(ClientShellOverlay::Rename(ClientRenameOverlay {
                    title: "rename pane",
                    input: TextEditor::new(label.as_deref().unwrap_or_default(), label.is_none()),
                    target: ClientRenameTarget::Pane { pane_id },
                }));
            }
            ClientContextMenuAction::ClearPaneName => self.push_endpoint_method(
                Method::PaneRename(PaneRenameParams {
                    pane_id,
                    label: None,
                }),
                outcome,
            ),
            ClientContextMenuAction::SwapWithFocusedPane => {
                if let Some(source_pane_id) = source_pane_id {
                    self.push_endpoint_method(
                        Method::PaneSwap(PaneSwapParams {
                            pane_id: None,
                            direction: None,
                            source_pane_id: Some(source_pane_id.clone()),
                            target_pane_id: Some(pane_id),
                        }),
                        outcome,
                    );
                    self.push_endpoint_method(
                        Method::PaneFocus(PaneTarget {
                            pane_id: source_pane_id,
                        }),
                        outcome,
                    );
                }
            }
            ClientContextMenuAction::SplitRight | ClientContextMenuAction::SplitDown => {
                self.push_endpoint_method(
                    Method::PaneSplit(PaneSplitParams {
                        workspace_id: Some(workspace_id),
                        target_pane_id: Some(pane_id),
                        direction: if action == ClientContextMenuAction::SplitRight {
                            SplitDirection::Right
                        } else {
                            SplitDirection::Down
                        },
                        ratio: None,
                        cwd: None,
                        focus: true,
                        right_click: Default::default(),
                        env: Default::default(),
                    }),
                    outcome,
                );
            }
            ClientContextMenuAction::Zoom => self.push_endpoint_method(
                Method::PaneZoom(PaneZoomParams {
                    pane_id: Some(pane_id),
                    mode: PaneZoomMode::Toggle,
                }),
                outcome,
            ),
            ClientContextMenuAction::ToggleRightClickPassthrough => self.push_endpoint_method(
                Method::PaneInputSet(PaneInputSetParams {
                    pane_id,
                    right_click: if right_click_passthrough {
                        PaneRightClickTarget::Herdr
                    } else {
                        PaneRightClickTarget::Pane
                    },
                }),
                outcome,
            ),
            ClientContextMenuAction::RecoverImage(image, request) => {
                // An overlay can outlive the receipt it was opened for.
                if let Some(staged) = self
                    .staged_image
                    .as_mut()
                    .filter(|staged| staged.image == image && staged.pane_id == pane_id)
                {
                    staged.request = Some(request);
                }
            }
            ClientContextMenuAction::ClosePane => self.request_pane_close(pane_id, outcome),
            _ => {}
        }
    }
}
