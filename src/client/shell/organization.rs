//! Right-click targets are captured once. Row numbers only index that menu.
use super::*;
use crate::api::schema::{
    AgentAttachParams, AgentTerminateParams, Method, PaneRelocateParams, PaneTarget, PoolMember,
    ResponseResult, TabMoveV1Params,
};
use crate::cli::organization as cli;
use crate::terminal::TerminalId;
use ClientContextMenuAction as Action;
use ClientContextMenuTarget as Target;

mod jobs;
mod picker;
pub(super) use jobs::Jobs;
use jobs::Work;

#[derive(Clone, Debug)]
enum Source {
    Workspace,
    Tab(String),
    Pane(String, String),
    Background(PoolMember),
}

#[derive(Clone, Debug)]
enum Choice {
    Local(String),
    Member(PoolMember),
    Session(String, bool),
    Destination(Option<String>),
    Import(String),
}

#[derive(Clone, Debug)]
pub(super) struct Menu {
    endpoint: ClientEndpointId,
    generation: Option<u64>,
    boot: String,
    workspace: String,
    source: Source,
    sidebar: Option<sections::Item>,
    local: Option<String>,
    terminal: Option<String>,
    point: (u16, u16),
    rows: Vec<(String, Action)>,
    width: u16,
    choices: Vec<Choice>,
    waiting: Option<(u64, Action)>,
    top: usize,
    copy_command: bool,
    peer: Option<(String, String)>,
}

// The Local slot also carries direct SSH. Socket and server identity checks
// that may touch the filesystem run on the worker before any session request.
fn local_session(endpoint: &ClientEndpointId) -> Option<String> {
    if !endpoint.is_local()
        || crate::client::is_remote_client_process()
        || std::env::var_os(crate::remote::REMOTE_KEYBINDINGS_ENV_VAR).is_some()
        || (!crate::session::explicit_session_requested()
            && (std::env::var_os(crate::api::SOCKET_PATH_ENV_VAR).is_some()
                || std::env::var_os("HERDR_CLIENT_SOCKET_PATH").is_some()))
    {
        return None;
    }
    let name = match std::env::var(crate::session::SESSION_ENV_VAR) {
        Ok(name) => name,
        Err(std::env::VarError::NotPresent) => crate::session::DEFAULT_SESSION_NAME.into(),
        Err(_) => return None,
    };
    crate::session::validate_name(&name).ok()?;
    Some(name)
}

impl ClientContextMenuOverlay {
    // Destination lists can be large. Keep those virtualized, but lay out
    // agent and background action menus with the same separators as panes.
    pub(super) fn is_choice_list(&self) -> bool {
        matches!(&self.target, Target::Picker(menu) if !menu.choices.is_empty())
    }

    pub(super) fn item_count(&self) -> usize {
        match &self.target {
            Target::Picker(menu) => menu.rows.len(),
            _ => self.items().len(),
        }
    }

    pub(super) fn action_at(&self, index: usize) -> Option<Action> {
        match &self.target {
            Target::Picker(menu) => menu.rows.get(index).map(|row| row.1),
            _ => self.items().get(index).map(|item| item.action),
        }
    }

    pub(super) fn menu_layout(
        &self,
        height: usize,
    ) -> (u16, usize, usize, Vec<ClientContextMenuLayoutRow<'_>>) {
        // The pool can contain many entries. Only materialize the visible slice
        // while composing a frame, keeping the full width stable when scrolling.
        if let Some(menu) = self.organization_menu().filter(|_| self.is_choice_list()) {
            let count = menu.rows.len();
            let first = self.first_row(height, count);
            let rows = menu
                .rows
                .iter()
                .enumerate()
                .skip(first)
                .take(height)
                .map(
                    |(index, (label, action))| ClientContextMenuLayoutRow::Item {
                        item: ClientContextMenuItem {
                            label,
                            action: *action,
                        },
                        index,
                    },
                )
                .collect();
            return (menu.width, count, first, rows);
        }
        let layout = self.layout_rows();
        let count = layout.len();
        let width = layout
            .iter()
            .filter_map(|row| match row {
                ClientContextMenuLayoutRow::Item { item, .. } => {
                    Some(render::display_width(item.label))
                }
                ClientContextMenuLayoutRow::Separator => None,
            })
            .max()
            .unwrap_or(0);
        let highlighted = layout
            .iter()
            .position(|row| {
                matches!(
                    row,
                    ClientContextMenuLayoutRow::Item { index, .. } if *index == self.highlighted
                )
            })
            .unwrap_or(self.highlighted);
        let first = self.first_row_at(height, count, highlighted);
        // Small action menus keep all rows for stable shortcut columns
        // while scrolling. The shared renderer clips them to the viewport.
        (width, count, first, layout)
    }

    pub(super) fn first_row_at(&self, height: usize, count: usize, highlighted: usize) -> usize {
        let top = self.organization_menu().map_or(0, |m| m.top);
        top.min(highlighted)
            .max(highlighted.saturating_add(1).saturating_sub(height))
            .min(count.saturating_sub(height))
    }

    pub(super) fn first_row(&self, height: usize, count: usize) -> usize {
        self.first_row_at(height, count, self.highlighted_layout_row())
    }

    pub(super) fn set_top(&mut self, top: usize) {
        let bound = match &mut self.target {
            Target::Picker(menu) => Some(menu.as_mut()),
            Target::Pane { organize, .. }
            | Target::Tab { organize, .. }
            | Target::Workspace { organize, .. } => organize.as_deref_mut(),
            _ => None,
        };
        if let Some(menu) = bound {
            menu.top = top;
        }
    }

    pub(super) fn organization_menu(&self) -> Option<&Menu> {
        match &self.target {
            Target::Picker(menu) => Some(menu),
            Target::Pane { organize, .. }
            | Target::Tab { organize, .. }
            | Target::Workspace { organize, .. } => organize.as_deref(),
            _ => None,
        }
    }
}

impl Menu {
    pub(super) fn items(&self) -> Vec<ClientContextMenuItem<'_>> {
        self.rows
            .iter()
            .map(|(label, action)| ClientContextMenuItem {
                label,
                action: *action,
            })
            .collect()
    }

    pub(super) fn handles(&self, action: Action) -> bool {
        self.rows.iter().any(|(_, a)| *a == action)
    }

    fn connected(&self, shell: &ClientShellState) -> bool {
        self.endpoint == shell.active_endpoint_id
            && self.generation == shell.active_snapshot_generation
            && shell.endpoint_is_online(&self.endpoint)
            && shell.endpoints.iter().any(|e| {
                e.endpoint_id == self.endpoint
                    && e.snapshot_generation == self.generation
                    && e.snapshot.as_ref().is_some_and(|s| s.boot_id == self.boot)
            })
            && shell
                .snapshot
                .as_ref()
                .is_some_and(|s| s.boot_id == self.boot)
    }

    pub(super) fn current(&self, shell: &ClientShellState) -> bool {
        if !self.connected(shell)
            || self
                .sidebar
                .as_ref()
                .is_some_and(|item| !shell.sidebar_item_current(item))
        {
            return false;
        }
        let Some(s) = shell.snapshot.as_deref() else {
            return false;
        };
        match &self.source {
            Source::Workspace => shell.has_workspace(&self.workspace),
            Source::Tab(id) => s
                .tabs
                .iter()
                .any(|t| t.tab_id == *id && t.workspace_id == self.workspace),
            Source::Pane(id, tab) => {
                (self.terminal.is_none() || shell.advertises_pool_method("pane.get"))
                    && s.panes.iter().any(|p| {
                        p.pane_id == *id && p.workspace_id == self.workspace && p.tab_id == *tab
                    })
            }
            Source::Background(_) => shell.advertises_pool_method("agent.pool.v1"),
        }
    }

    fn row(&mut self, label: impl Into<String>, action: Action) {
        let mut label = label.into();
        if label.chars().any(char::is_control) {
            label = label.replace(char::is_control, " ");
        }
        self.width = self.width.max(render::display_width(&label));
        self.rows.push((label, action));
    }

    fn choice(&mut self, label: String, choice: Choice) {
        self.row(label, Action::Choose(self.choices.len()));
        self.choices.push(choice);
    }

    fn clear(&mut self) {
        self.top = 0;
        self.width = 0;
        self.rows.clear();
        self.choices.clear();
        self.waiting = None;
    }

    fn terminal_actions(&mut self) {
        self.row("Copy full terminal ID", Action::CopyId);
        if self.local.is_some() {
            self.row("Copy takeover command", Action::CopyCommand);
        }
    }

    fn move_session(&mut self) {
        if self.local.is_some() {
            self.row("Move to session...", Action::Sessions);
        }
    }
}

impl ClientShellState {
    fn has_workspace(&self, id: &str) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|s| s.workspaces.iter().any(|w| w.workspace_id == id))
    }

    fn bind_menu(&self, source: Source, ws: &str, x: u16, y: u16) -> Option<Box<Menu>> {
        let snapshot = self.snapshot.as_deref()?;
        let mut menu = Box::new(Menu {
            endpoint: self.active_endpoint_id.clone(),
            boot: snapshot.boot_id.clone(),
            generation: self.active_snapshot_generation,
            workspace: ws.to_owned(),
            source,
            sidebar: None,
            local: local_session(&self.active_endpoint_id),
            terminal: None,
            rows: Vec::new(),
            width: 0,
            choices: Vec::new(),
            point: (x, y),
            waiting: None,
            top: 0,
            copy_command: false,
            peer: None,
        });
        match &menu.source {
            Source::Workspace => {
                if self.advertises_pool_method("agent.pool.v1") {
                    menu.row("Background pool...", Action::ShowPool);
                }
                if menu.local.is_some() {
                    menu.row("Attach from another session...", Action::Import);
                }
                menu.move_session();
            }
            Source::Tab(_) => {
                if self.advertises_pool_method("tab.move.v1") {
                    menu.row("Move tab to workspace...", Action::LocalMove);
                }
                menu.move_session();
            }
            Source::Pane(..) => {
                if self.advertises_pool_method("pane.relocate.v1") {
                    menu.row("Move to workspace...", Action::LocalMove);
                }
                if self.advertises_pool_method("agent.background.v1") {
                    menu.row("Move to background", Action::Background);
                }
                if self.advertises_pool_method("pane.get") {
                    menu.move_session();
                    menu.row("Terminal details...", Action::Details);
                    menu.terminal_actions();
                }
            }
            Source::Background(member) => {
                menu.terminal = Some(member.terminal_id.clone());
                menu.member_actions(self);
            }
        }
        Some(menu)
    }

    pub(super) fn workspace_menu(&self, ws: &str, x: u16, y: u16) -> Option<Box<Menu>> {
        let mut menu = self.bind_menu(Source::Workspace, ws, x, y)?;
        menu.sidebar = self.sidebar_item(&self.active_endpoint_id, sections::SPACES, ws);
        Some(menu)
    }

    pub(super) fn pane_menu(&self, id: &str, x: u16, y: u16) -> Option<Box<Menu>> {
        let pane = self
            .snapshot
            .as_ref()?
            .panes
            .iter()
            .find(|p| p.pane_id == id)?;
        self.bind_menu(
            Source::Pane(id.into(), pane.tab_id.clone()),
            &pane.workspace_id,
            x,
            y,
        )
    }

    pub(super) fn tab_menu(&self, id: &str, x: u16, y: u16) -> Option<Box<Menu>> {
        let tab = self
            .snapshot
            .as_ref()?
            .tabs
            .iter()
            .find(|t| t.tab_id == id)?;
        self.bind_menu(Source::Tab(id.into()), &tab.workspace_id, x, y)
    }

    pub(super) fn bind_sidebar_menu(&mut self, point: (u16, u16)) {
        let Some(ClientShellOverlay::ContextMenu(root)) = &self.overlay else {
            return;
        };
        let Some(item) = self.sidebar_item_at(point) else {
            return;
        };
        if item.endpoint != self.active_endpoint_id || !self.sidebar_item_current(&item) {
            return;
        }
        let (x, y) = point;
        let mut bound = match &root.target {
            Target::Sidebar(row) if row == &item => {
                let menu = match item.section {
                    sections::AGENTS => self.pane_menu(&item.id, x, y),
                    sections::SPACES => self.workspace_menu(&item.id, x, y),
                    _ => None,
                };
                let Some(mut menu) = menu else { return };
                for entry in root.items() {
                    menu.row(entry.label, entry.action);
                }
                menu
            }
            Target::Pool {
                endpoint,
                boot,
                workspace_id,
                entries,
                selected,
                ..
            } if *endpoint == item.endpoint
                && self.snapshot.as_ref().is_some_and(|s| s.boot_id == *boot)
                && entries
                    .get(*selected)
                    .is_some_and(|entry| entry.0 == item.id) =>
            {
                let Some(member) = self.sections.pool.iter().find(|m| m.terminal_id == item.id)
                else {
                    return;
                };
                let Some(menu) =
                    self.bind_menu(Source::Background(member.clone()), workspace_id, x, y)
                else {
                    return;
                };
                menu
            }
            _ => return,
        };
        bound.sidebar = Some(item);
        self.show_picker(*bound);
    }

    pub(super) fn relocate_pane(
        &mut self,
        pane_id: &str,
        ws: &str,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.advertises_pool_method("pane.relocate.v1")
            && (ws == "new" || self.has_workspace(ws))
            && self.snapshot.as_ref().is_some_and(|s| {
                s.panes
                    .iter()
                    .any(|p| p.pane_id == pane_id && p.workspace_id != ws)
            })
            && self.push_endpoint_method_with_kind(
                Method::PaneRelocate(PaneRelocateParams {
                    pane_id: pane_id.into(),
                    workspace_id: ws.into(),
                }),
                PendingEndpointKind::Generic,
                outcome,
            )
    }

    pub(super) fn relocate_tab(
        &mut self,
        tab_id: &str,
        ws: &str,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.advertises_pool_method("tab.move.v1")
            && (ws == "new" || self.has_workspace(ws))
            && self.snapshot.as_ref().is_some_and(|s| {
                s.tabs
                    .iter()
                    .any(|t| t.tab_id == tab_id && t.workspace_id != ws)
            })
            && self.push_endpoint_method_with_kind(
                Method::TabMoveV1(TabMoveV1Params {
                    tab_id: tab_id.into(),
                    workspace_id: ws.into(),
                }),
                PendingEndpointKind::Generic,
                outcome,
            )
    }

    pub(super) fn attach_background(
        &mut self,
        id: &str,
        ws: &str,
        outcome: &mut ClientShellInput,
    ) -> bool {
        self.advertises_pool_method("agent.attach.v1")
            && self.has_workspace(ws)
            && TerminalId::valid_str(id)
            && self.push_endpoint_method_with_kind(
                Method::AgentAttach(AgentAttachParams {
                    terminal_id: id.into(),
                    workspace_id: ws.into(),
                }),
                PendingEndpointKind::Generic,
                outcome,
            )
    }
}
