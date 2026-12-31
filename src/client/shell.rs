use std::collections::{HashMap, HashSet, VecDeque};

mod actions;
mod activity;
mod agent_motion;
mod agent_sidebar;
mod aggregate_navigation;
mod machine_diagnostics;
mod workspace_navigation;
use workspace_navigation::{PendingWorkspaceHighlight, WorkspaceNavigationTarget};
mod composition;
mod config;
mod context_menu;
mod copy_mode;
mod dock;
mod endpoint_agent_state;
mod endpoint_agents;
mod endpoint_navigation;
mod endpoint_notices;
mod endpoint_sidebar;
mod endpoints;
pub(super) use endpoints::*;
mod editor;
mod file_preview;
mod global_menu;
mod graphics;
mod highlight;
mod input;
mod input_source;
mod link_hover;
mod mobile;
mod mouse;
mod notes;
mod notes_layout;
mod notification_policy;
mod notifications;
mod organization;
mod overlay_input;
mod ports;
mod ports_layout;
mod preferences;
mod projection;
pub(crate) use preferences::{SidebarMigration, WorkgroupSidebar};
pub(super) mod preview;
mod preview_worker;
mod render;
pub(crate) use render::{
    draw_menu_panel, native_menu_rect, render_native_context_menu, NativeContextMenuRow,
};
mod scroll;
mod sections;
mod settings;
mod space_colors;
mod state;
mod surface_patch;
mod terminal_link;
mod text_editor;
mod theme_gallery;
mod word_selection;
mod worktrees;
pub(super) use text_editor::TextEditor;
use word_selection::ClientWordSelection;

pub(in crate::client::shell) use render::sidebar;
pub(crate) use state::*;
#[cfg(test)]
pub(super) use surface_patch::apply_composed_surface_patch;
pub(super) use surface_patch::{ClientComposedSurfacePatch, ClientPaneSurfacePatchOutcome};

use crossterm::event::KeyCode;
#[cfg(test)]
use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

use super::endpoint::{ClientEndpointId, ClientEndpointStatus, SavedSshEndpoint};
use crate::app::state::Palette;
use crate::config::{
    Config, LiveKeybindConfig, SidebarCollapsedModeConfig, SpacesSidebarConfig,
    TabBarPositionConfig,
};
use crate::protocol::{
    ClientMessage, ClientMousePosition, ClientPaneInputEvent, ClientShellSnapshot, ClientShellTab,
    ClientShellWorkspace, ClientSurfaceSize, FrameData, PaneSurfaceFrame, SemanticNotification,
    SemanticNotificationKind, SemanticNotificationSound,
};
#[cfg(test)]
use crate::raw_input::RawInputEvent;

fn push_target_event(
    target: ClientInputTarget,
    event: ClientPaneInputEvent,
    outcome: &mut ClientShellInput,
) {
    match target {
        ClientInputTarget::Pane(pane_id) => {
            if let Some(ClientMessage::ClientShellPaneInput {
                pane_id: pending_pane,
                events,
            }) = outcome.requests.last_mut()
            {
                if *pending_pane == pane_id {
                    events.push(event);
                    return;
                }
            }
            outcome.requests.push(ClientMessage::ClientShellPaneInput {
                pane_id,
                events: vec![event],
            });
        }
        ClientInputTarget::Popup(terminal_id) => {
            if let Some(ClientMessage::ClientShellPopupInput {
                terminal_id: pending_terminal,
                events,
            }) = outcome.requests.last_mut()
            {
                if *pending_terminal == terminal_id {
                    events.push(event);
                    return;
                }
            }
            outcome.requests.push(ClientMessage::ClientShellPopupInput {
                terminal_id,
                events: vec![event],
            });
        }
        ClientInputTarget::Dock(instance_id) => outcome.dock_events.push((instance_id, event)),
    }
}

fn contains(rect: Rect, point: (u16, u16)) -> bool {
    rect.width > 0
        && rect.height > 0
        && point.0 >= rect.x
        && point.0 < rect.right()
        && point.1 >= rect.y
        && point.1 < rect.bottom()
}

fn pane_surface_topology_signature(surface: &PaneSurfaceFrame) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    fn write(hash: &mut u64, bytes: &[u8]) {
        for byte in bytes {
            *hash ^= u64::from(*byte);
            *hash = hash.wrapping_mul(PRIME);
        }
        *hash ^= 0xff;
        *hash = hash.wrapping_mul(PRIME);
    }

    let mut pane_ids = surface
        .panes
        .iter()
        .map(|pane| pane.pane_id.as_bytes())
        .collect::<Vec<_>>();
    pane_ids.sort_unstable();
    let mut hash = OFFSET;
    for pane_id in pane_ids {
        write(&mut hash, pane_id);
    }
    let mut splits = surface.splits.iter().collect::<Vec<_>>();
    splits.sort_by(|left, right| left.path.cmp(&right.path));
    for split in splits {
        write(
            &mut hash,
            &[match split.direction {
                crate::protocol::PaneSurfaceSplitDirection::Horizontal => 0,
                crate::protocol::PaneSurfaceSplitDirection::Vertical => 1,
            }],
        );
        write(
            &mut hash,
            &split
                .path
                .iter()
                .map(|right| u8::from(*right))
                .collect::<Vec<_>>(),
        );
    }
    hash
}

fn status_icon(
    status: crate::api::schema::AgentStatus,
    style: crate::config::StatusIndicatorStyle,
) -> &'static str {
    use crate::api::schema::AgentStatus;
    use crate::config::StatusIndicatorStyle;
    match (style, status) {
        (
            StatusIndicatorStyle::Dots,
            AgentStatus::Working | AgentStatus::Blocked | AgentStatus::Done,
        ) => "●",
        (StatusIndicatorStyle::Dots, AgentStatus::Idle) => "○",
        (StatusIndicatorStyle::Dots, AgentStatus::Unknown) => "·",
        (StatusIndicatorStyle::Symbols, AgentStatus::Blocked) => "×",
        (StatusIndicatorStyle::Symbols, AgentStatus::Working) => "◐",
        (StatusIndicatorStyle::Symbols, AgentStatus::Done) => "✓",
        (StatusIndicatorStyle::Symbols, AgentStatus::Idle) => "○",
        (StatusIndicatorStyle::Symbols, AgentStatus::Unknown) => "·",
    }
}

fn status_dot(status: crate::api::schema::AgentStatus) -> &'static str {
    status_icon(status, crate::config::StatusIndicatorStyle::Dots)
}

fn status_priority(status: crate::api::schema::AgentStatus) -> u8 {
    use crate::api::schema::AgentStatus;
    match status {
        AgentStatus::Blocked => 4,
        AgentStatus::Done => 3,
        AgentStatus::Working => 2,
        AgentStatus::Idle => 1,
        AgentStatus::Unknown => 0,
    }
}

fn status_text(status: crate::api::schema::AgentStatus) -> &'static str {
    use crate::api::schema::AgentStatus;
    match status {
        AgentStatus::Working => "working",
        AgentStatus::Blocked => "blocked",
        AgentStatus::Done => "done",
        AgentStatus::Idle => "idle",
        AgentStatus::Unknown => "unknown",
    }
}

fn status_color(
    status: crate::api::schema::AgentStatus,
    palette: &Palette,
) -> ratatui::style::Color {
    use crate::api::schema::AgentStatus;
    match status {
        AgentStatus::Working => palette.yellow,
        AgentStatus::Blocked => palette.red,
        AgentStatus::Done => palette.teal,
        AgentStatus::Idle => palette.green,
        AgentStatus::Unknown => palette.overlay0,
    }
}

fn blit_pane_surface(target: &mut FrameData, source: &FrameData, area: Rect) {
    blit_pane_surface_with_defaults(target, source, area, None);
}

fn terminal_default_colors(
    transparent: bool,
    palette: &crate::app::state::Palette,
) -> Option<(u32, u32)> {
    (!transparent).then(|| {
        (
            crate::protocol::color_to_u32(palette.text),
            crate::protocol::color_to_u32(palette.panel_bg),
        )
    })
}

fn map_terminal_default_cell(
    cell: &mut crate::protocol::CellData,
    default_fg: u32,
    default_bg: u32,
) {
    let reset = crate::protocol::color_to_u32(ratatui::style::Color::Reset);
    if cell.fg == reset {
        cell.fg = default_fg;
    }
    if cell.bg == reset {
        cell.bg = default_bg;
    }
}

pub(super) fn blit_pane_surface_with_defaults(
    target: &mut FrameData,
    source: &FrameData,
    area: Rect,
    opaque_defaults: Option<(u32, u32)>,
) {
    let copy_width = source.width.min(area.width);
    let copy_height = source.height.min(area.height);
    let hyperlink_base = target.hyperlinks.len() as u32;
    target.hyperlinks.extend(source.hyperlinks.iter().cloned());

    for row in 0..copy_height {
        for col in 0..copy_width {
            let source_index = row as usize * source.width as usize + col as usize;
            let target_x = area.x + col;
            let target_y = area.y + row;
            let target_index = target_y as usize * target.width as usize + target_x as usize;
            let (Some(source_cell), Some(target_cell)) = (
                source.cells.get(source_index),
                target.cells.get_mut(target_index),
            ) else {
                continue;
            };
            *target_cell = source_cell.clone();
            target_cell.hyperlink = source_cell.hyperlink.and_then(|index| {
                ((index as usize) < source.hyperlinks.len()).then_some(hyperlink_base + index)
            });
            if let Some((default_fg, default_bg)) = opaque_defaults {
                map_terminal_default_cell(target_cell, default_fg, default_bg);
            }
        }
    }

    target.cursor = source.cursor.as_ref().and_then(|cursor| {
        (cursor.x < copy_width && cursor.y < copy_height).then(|| crate::protocol::CursorState {
            x: area.x + cursor.x,
            y: area.y + cursor.y,
            visible: cursor.visible,
            shape: cursor.shape,
        })
    });
    target.graphics.clear();
}

#[cfg(test)]
mod tests;

impl ClientShellState {
    /// Identify a visible foreground pane cursor in the last composed geometry.
    pub(super) fn cursor_motion_owner(
        &self,
        cursor: Option<&crate::protocol::CursorState>,
        previous: Option<&super::cursor_motion::Owner>,
    ) -> Option<super::cursor_motion::Owner> {
        let cursor = cursor.filter(|cursor| cursor.visible)?;
        if self.mode != ClientShellMode::Terminal
            || self.config.reduced_motion
            || self.outer_focused == Some(false)
            || self.overlay.is_some()
            || self.popup_pending
            || self.file_preview.is_some()
            || self.dock_is_focused()
            || self.notes.focused
            || self.ports_sidebar_input_focused()
            || self.chrome_drag.is_some()
            || self.endpoint_error.is_some()
            || self.config_diagnostic.is_some()
            || self.visible_endpoint_notice.is_some()
            || self.visible_notification.is_some()
            || self.copy_feedback.is_some()
            || !self.endpoint_is_online(&self.active_endpoint_id)
            || self.pane_surface_generation != self.active_snapshot_generation
            || self.pending_pane_surface.is_some()
        {
            return None;
        }
        let snapshot = self.snapshot.as_ref()?;
        let surface = self.pane_surface.as_ref()?;
        if surface.boot_id != snapshot.boot_id
            || surface.projection_revision != snapshot.revision
            || surface.popup.is_some()
        {
            return None;
        }
        let source = surface
            .frame
            .cursor
            .as_ref()
            .filter(|cursor| cursor.visible)?;
        let pane_id = snapshot.focused_pane_id.as_ref()?;
        // Composition produces pane hits in the same order as the surface.
        let matching_pane = |index: usize| {
            let pane = surface.panes.get(index)?;
            let hit = self.hits.panes.get(index)?;
            (pane.focused && !hit.popup && &pane.pane_id == pane_id && hit.pane_id == pane.pane_id)
                .then_some((index, pane, hit))
        };
        let (pane_index, pane, hit) = previous
            .filter(|owner| &owner.pane_id == pane_id)
            .and_then(|owner| matching_pane(owner.pane_index))
            .or_else(|| (0..surface.panes.len()).find_map(matching_pane))?;
        let origin_x = hit.inner_rect.x.checked_sub(pane.inner_rect.x)?;
        let origin_y = hit.inner_rect.y.checked_sub(pane.inner_rect.y)?;
        if source.x >= surface.frame.width
            || source.y >= surface.frame.height
            || origin_x.checked_add(source.x) != Some(cursor.x)
            || origin_y.checked_add(source.y) != Some(cursor.y)
            || source.shape != cursor.shape
            || !contains(hit.inner_rect, (cursor.x, cursor.y))
        {
            return None;
        }
        Some(super::cursor_motion::Owner {
            endpoint: self.active_endpoint_id.clone(),
            boot_id: snapshot.boot_id.clone(),
            generation: self.active_snapshot_generation,
            pane_id: pane_id.clone(),
            pane_index,
            bounds: hit.inner_rect,
        })
    }
}
