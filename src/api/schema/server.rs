use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema, Default)]
pub struct PingParams {}

crate::cli::projection::cli_params! {
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
    pub struct ServerLiveHandoffParams => ServerLiveHandoffProjection {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub import_exe: Option<String> => crate::cli::projection::Field::new(None).input(
            crate::cli::projection::Input::value("import-exe", "path", |slot, value| {
                *slot = Some(value.to_owned());
                Ok(())
            }).path()
        ),
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expected_protocol: Option<u32> => crate::cli::projection::Field::new(None).input(
            crate::cli::projection::Input::value("expected-protocol", "n", |slot, value| {
                *slot = Some(value.parse::<u32>().map_err(|_| {
                    crate::cli::projection::ParseError::Usage(format!("invalid expected protocol: {value}"))
                })?);
                Ok(())
            })
        ),
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expected_version: Option<String> => crate::cli::projection::Field::new(None).input(
            crate::cli::projection::Input::value("expected-version", "version", |slot, value| {
                *slot = Some(value.to_owned());
                Ok(())
            })
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ServerSshAgentRegisterParams {
    /// Absolute remote-host agent socket. Registration lasts until this API connection closes.
    pub socket_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ServerHandoffParams {
    pub batch: String,
    pub phase: HandoffPhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandoffPhase {
    Prepare,
    Check,
    Commit,
    Cancel,
    Inspect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ServerCapabilities {
    #[serde(default, skip_serializing_if = "crate::api::schema::is_false")]
    pub terminal_discovery_v1: bool,
    #[serde(default, skip_serializing_if = "crate::api::schema::is_false")]
    pub deferred_handoff_v1: bool,
    pub live_handoff: bool,
    #[serde(default, skip_serializing_if = "crate::api::schema::is_false")]
    pub live_handoff_preflight_v1: bool,
    #[serde(default, skip_serializing_if = "crate::api::schema::is_false")]
    pub live_handoff_mixed_v1: bool,
    #[serde(default, skip_serializing_if = "crate::api::schema::is_false")]
    pub live_handoff_conpty_v1: bool,
    #[serde(default)]
    pub detached_server_daemon: bool,
    /// Stable client-owned endpoint generation supported by this server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_protocol_generation: Option<u32>,
    /// Whether this server supports explicit client-shell surface interest.
    #[serde(default)]
    pub surface_interest: bool,
    /// Whether this server supports endpoint health probes.
    #[serde(default)]
    pub health_check: bool,
    /// Supports connection-scoped `server.ssh_agent.register` on the local JSON API.
    #[serde(default)]
    pub ssh_agent_registration: bool,
    /// Absent on servers predating native workspace file support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_files: Option<WorkspaceFileCapabilities>,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LiveHandoffReadinessState {
    Ready,
    Blocked,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LiveHandoffReadiness {
    #[serde(default)]
    pub state: LiveHandoffReadinessState,
    #[serde(default)]
    pub reason: Option<String>,
}

impl LiveHandoffReadiness {
    #[cfg(any(unix, herdr_pty_supervisor, test))]
    pub fn ready() -> Self {
        Self {
            state: LiveHandoffReadinessState::Ready,
            reason: None,
        }
    }

    pub fn blocked(reason: impl Into<String>) -> Self {
        Self {
            state: LiveHandoffReadinessState::Blocked,
            reason: Some(reason.into()),
        }
    }

    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state: LiveHandoffReadinessState::Unknown,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceFileCapabilities {
    pub files: bool,
    pub preview: bool,
    pub git: bool,
    pub search: bool,
    /// Built-in case-insensitive literal search support, independent of ripgrep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub literal_search: Option<bool>,
    /// Supports bounded image reads over the Workspace endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<bool>,
}

/// A read-only observation. None of these fields grants control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerminalHostInfo {
    pub session: String,
    pub terminal_id: Option<String>,
    pub pane_id: Option<String>,
    pub host_id: Option<String>,
    pub generation: Option<u64>,
    pub child_pid: Option<u32>,
    pub state: TerminalHostState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerminalHostState {
    Online,
    Waiting,
    Unreachable,
    SnapshotOnly,
    #[serde(other)]
    Unknown,
}
