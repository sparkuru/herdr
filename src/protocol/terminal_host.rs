//! Optional, versioned transport for client-owned terminal hosts.
//!
//! These messages travel inside the existing optional endpoint-control envelope.
//! They do not add fields or variants to the generation-one shell codecs.

use serde::{Deserialize, Serialize};

use super::{ClientMessage, ClientPaneInputEvent, FrameData, ServerMessage};

pub(crate) const CAPABILITY: &str = "terminal_host_v1";
pub(crate) const REQUEST_KIND: &str = "endpoint.terminal-host.request.v1";
pub(crate) const STATUS_KIND: &str = "endpoint.terminal-host.status.v1";
pub(crate) const FRAME_KIND: &str = "endpoint.terminal-host.frame.v1";
pub(crate) const MAX_INPUT_EVENTS: usize = 256;
pub(crate) const MAX_SURFACE_CELLS: u32 = 120_000;
pub(crate) const MAX_SURFACE_DIMENSION: u16 = 4096;

/// The public API and the plugin context file use one shared contract.
pub(crate) use crate::api::schema::TerminalInstanceContext as Context;

impl Context {
    /// A geometry or revision change alone doesn't invalidate a local file selection.
    pub(crate) fn same_file_context(&self, other: &Self) -> bool {
        self.visible
            && other.visible
            && self.endpoint == other.endpoint
            && self.workspace_id == other.workspace_id
            && self.workspace_key == other.workspace_key
            && self.tab_id == other.tab_id
            && self.first_pane_id == other.first_pane_id
            && self.cwd == other.cwd
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub plugin_id: String,
    pub entrypoint: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Request {
    pub boot_id: String,
    pub request_id: u64,
    #[serde(flatten)]
    pub action: RequestAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum RequestAction {
    List,
    Open {
        plugin_id: String,
        entrypoint: String,
        cols: u16,
        rows: u16,
    },
    Update {
        instance_id: String,
        visible: bool,
        cols: u16,
        rows: u16,
    },
    Focus {
        instance_id: String,
        focused: bool,
    },
    Input {
        instance_id: String,
        events: Vec<ClientPaneInputEvent>,
    },
    Close {
        instance_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Status {
    pub boot_id: String,
    pub request_id: u64,
    #[serde(flatten)]
    pub event: StatusEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(crate) enum StatusEvent {
    Entries {
        entries: Vec<Entry>,
    },
    Opened {
        instance_id: String,
        title: String,
    },
    Context {
        instance_id: String,
        context: Context,
    },
    Notice {
        instance_id: String,
        message: String,
    },
    Pending {
        instance_id: String,
        message: String,
        #[serde(default)]
        geometry_only: bool,
    },
    Failed {
        instance_id: String,
        message: String,
    },
    Closed {
        instance_id: String,
    },
    Error {
        instance_id: Option<String>,
        message: String,
    },
}

/// One activation in a local terminal host, retained across coalesced frames.
/// A missing attachment means no action. A null path explicitly closes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FilePreview {
    pub serial: u64,
    pub focus_request_id: u64,
    pub path: Option<String>,
}

impl FilePreview {
    pub(crate) fn valid_path(path: &str) -> bool {
        path.len() <= 3000 && !path.contains('\0') && std::path::Path::new(path).is_absolute()
    }
}

/// Every frame is a full, independently recoverable replacement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Frame {
    pub boot_id: String,
    pub instance_id: String,
    pub revision: u64,
    pub context_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<FilePreview>,
    pub frame: FrameData,
    pub mouse_reporting: bool,
    pub sgr_pixel_mouse: bool,
    pub pixel_width: u32,
    pub pixel_height: u32,
}

pub(crate) fn valid_geometry(cols: u16, rows: u16) -> bool {
    cols >= 4
        && rows >= 2
        && cols <= MAX_SURFACE_DIMENSION
        && rows <= MAX_SURFACE_DIMENSION
        && u32::from(cols) * u32::from(rows) <= MAX_SURFACE_CELLS
}

pub(crate) fn valid_frame(frame: &Frame) -> bool {
    valid_geometry(frame.frame.width, frame.frame.height)
        && frame.frame.cells.len()
            == usize::from(frame.frame.width) * usize::from(frame.frame.height)
        // A host has no graphics namespace in this first contract. Never let
        // its output replace or inject bytes into the main terminal scene.
        && frame.frame.graphics.is_empty()
}

pub(crate) fn request_message(request: &Request) -> serde_json::Result<ClientMessage> {
    Ok(ClientMessage::EndpointControl {
        kind: REQUEST_KIND.into(),
        data: serde_json::to_string(request)?,
    })
}

pub(crate) fn status_message(status: &Status) -> serde_json::Result<ServerMessage> {
    Ok(ServerMessage::EndpointControl {
        kind: STATUS_KIND.into(),
        data: serde_json::to_string(status)?,
    })
}

pub(crate) fn frame_message(frame: &Frame) -> serde_json::Result<ServerMessage> {
    Ok(ServerMessage::EndpointControl {
        kind: FRAME_KIND.into(),
        data: serde_json::to_string(frame)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_targets_an_instance_and_round_trips_in_optional_control() {
        let request = Request {
            boot_id: "boot-a".into(),
            request_id: 2,
            action: RequestAction::Input {
                instance_id: "terminal-a".into(),
                events: vec![ClientPaneInputEvent::Paste("hello".into())],
            },
        };
        let ClientMessage::EndpointControl { kind, data } = request_message(&request).unwrap()
        else {
            panic!("expected an optional control");
        };
        assert_eq!(kind, REQUEST_KIND);
        assert_eq!(serde_json::from_str::<Request>(&data).unwrap(), request);
    }

    #[test]
    fn invalid_geometry_and_nonmatching_frame_cells_are_rejected() {
        assert!(!valid_geometry(0, 10));
        assert!(!valid_geometry(3, 10));
        assert!(!valid_geometry(4, 1));
        assert!(valid_geometry(4, 2));
        assert!(!valid_geometry(4096, 4096));
        assert!(valid_geometry(30, 24));
        let frame = Frame {
            boot_id: "boot-a".into(),
            instance_id: "terminal-a".into(),
            revision: 1,
            context_revision: 1,
            preview: None,
            frame: FrameData::from_ratatui_buffer(
                &ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 4, 2)),
                None,
            ),
            mouse_reporting: false,
            sgr_pixel_mouse: false,
            pixel_width: 0,
            pixel_height: 0,
        };
        assert!(valid_frame(&frame));
        let mut invalid = frame.clone();
        invalid.frame.cells.pop();
        assert!(!valid_frame(&invalid));
        invalid = frame;
        invalid.frame.graphics.push(1);
        assert!(!valid_frame(&invalid));
    }
}
