use crate::api::schema::{LiveHandoffReadiness, LiveHandoffReadinessState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteServerRestartReason {
    EndpointProtocol,
    SurfaceInterest,
    HealthCheck,
    DaemonDetach,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RemoteHandoffUnavailable {
    Unsupported,
    PreflightUnsupported,
    Blocked(Option<String>),
    Unknown(Option<String>),
}

impl RemoteHandoffUnavailable {
    pub(super) fn describe(&self) -> String {
        match self {
            Self::Unsupported => "the running remote server does not support live handoff".into(),
            Self::PreflightUnsupported => {
                "the running remote server does not support live handoff preflight".into()
            }
            Self::Blocked(Some(reason)) => format!("live handoff is blocked ({reason})"),
            Self::Blocked(None) => "live handoff is blocked".into(),
            Self::Unknown(Some(reason)) => {
                format!("live handoff readiness is unknown ({reason})")
            }
            Self::Unknown(None) => "live handoff readiness is unknown".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RemoteInstallRunningServerPlan {
    KeepRunning,
    LiveHandoff,
    HandoffUnavailable(RemoteHandoffUnavailable),
    StopRequired(RemoteServerRestartReason),
}

pub(super) fn remote_server_restart_reason(
    endpoint_protocol_generation: Option<u32>,
    detached_server_daemon: bool,
    require_surface_interest: bool,
    surface_interest: bool,
    health_check: bool,
) -> Option<RemoteServerRestartReason> {
    if endpoint_protocol_generation != Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION)
    {
        return Some(RemoteServerRestartReason::EndpointProtocol);
    }
    if require_surface_interest && !surface_interest {
        return Some(RemoteServerRestartReason::SurfaceInterest);
    }
    if require_surface_interest && !health_check {
        return Some(RemoteServerRestartReason::HealthCheck);
    }
    if !detached_server_daemon {
        return Some(RemoteServerRestartReason::DaemonDetach);
    }
    None
}

pub(super) fn remote_live_handoff_unavailable(
    live_handoff: bool,
    live_handoff_preflight_v1: bool,
    readiness: &LiveHandoffReadiness,
) -> Option<RemoteHandoffUnavailable> {
    if !live_handoff {
        return Some(RemoteHandoffUnavailable::Unsupported);
    }
    if !live_handoff_preflight_v1 {
        return Some(RemoteHandoffUnavailable::PreflightUnsupported);
    }
    match readiness.state {
        LiveHandoffReadinessState::Ready => None,
        LiveHandoffReadinessState::Blocked => {
            Some(RemoteHandoffUnavailable::Blocked(readiness.reason.clone()))
        }
        LiveHandoffReadinessState::Unknown => {
            Some(RemoteHandoffUnavailable::Unknown(readiness.reason.clone()))
        }
    }
}

pub(super) fn remote_install_running_server_plan(
    endpoint_protocol_generation: Option<u32>,
    detached_server_daemon: bool,
    surface_interest: bool,
    health_check: bool,
    live_handoff: bool,
    live_handoff_preflight_v1: bool,
    live_handoff_readiness: &LiveHandoffReadiness,
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> RemoteInstallRunningServerPlan {
    let Some(reason) = remote_server_restart_reason(
        endpoint_protocol_generation,
        detached_server_daemon,
        require_surface_interest,
        surface_interest,
        health_check,
    ) else {
        return RemoteInstallRunningServerPlan::KeepRunning;
    };

    if !live_handoff_enabled {
        return RemoteInstallRunningServerPlan::StopRequired(reason);
    }
    match remote_live_handoff_unavailable(
        live_handoff,
        live_handoff_preflight_v1,
        live_handoff_readiness,
    ) {
        Some(unavailable) => RemoteInstallRunningServerPlan::HandoffUnavailable(unavailable),
        None => RemoteInstallRunningServerPlan::LiveHandoff,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> LiveHandoffReadiness {
        LiveHandoffReadiness {
            state: LiveHandoffReadinessState::Ready,
            reason: None,
        }
    }

    #[test]
    fn pre_floor_server_requires_update() {
        assert_eq!(
            remote_server_restart_reason(None, true, false, false, false),
            Some(RemoteServerRestartReason::EndpointProtocol)
        );
    }

    #[test]
    fn compatible_server_can_keep_running() {
        assert_eq!(
            remote_server_restart_reason(
                Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                true,
                false,
                false,
                false
            ),
            None
        );
    }

    #[test]
    fn saved_endpoint_requires_surface_interest() {
        assert_eq!(
            remote_server_restart_reason(
                Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                true,
                true,
                false,
                false
            ),
            Some(RemoteServerRestartReason::SurfaceInterest)
        );
    }

    #[test]
    fn saved_endpoint_requires_health_checks() {
        assert_eq!(
            remote_server_restart_reason(
                Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                true,
                true,
                true,
                false
            ),
            Some(RemoteServerRestartReason::HealthCheck)
        );
    }

    #[test]
    fn saved_endpoint_accepts_complete_lifecycle_support() {
        assert_eq!(
            remote_server_restart_reason(
                Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                true,
                true,
                true,
                true
            ),
            None
        );
    }

    #[test]
    fn old_daemon_requires_restart() {
        assert_eq!(
            remote_server_restart_reason(
                Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                false,
                false,
                false,
                false
            ),
            Some(RemoteServerRestartReason::DaemonDetach)
        );
    }

    #[test]
    fn saved_endpoint_can_explicitly_live_handoff_for_surface_support() {
        assert_eq!(
            remote_install_running_server_plan(
                Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                true,
                false,
                false,
                true,
                true,
                &ready(),
                true,
                true
            ),
            RemoteInstallRunningServerPlan::LiveHandoff
        );
    }

    #[test]
    fn compatible_server_is_reused_even_when_readiness_is_blocked() {
        let blocked = LiveHandoffReadiness {
            state: LiveHandoffReadinessState::Blocked,
            reason: Some("background_pool".into()),
        };
        assert_eq!(
            remote_install_running_server_plan(
                Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                true,
                true,
                true,
                true,
                true,
                &blocked,
                true,
                true
            ),
            RemoteInstallRunningServerPlan::KeepRunning
        );
    }

    #[test]
    fn handoff_requires_preflight_capability_and_ready_state() {
        let blocked = LiveHandoffReadiness {
            state: LiveHandoffReadinessState::Blocked,
            reason: Some("mixed_pty_ownership".into()),
        };
        let unknown = LiveHandoffReadiness {
            state: LiveHandoffReadinessState::Unknown,
            reason: Some("preflight_unavailable".into()),
        };
        let ready = ready();
        let unknown_without_reason = LiveHandoffReadiness::default();
        let cases = [
            (
                true,
                false,
                &ready,
                RemoteHandoffUnavailable::PreflightUnsupported,
            ),
            (false, true, &ready, RemoteHandoffUnavailable::Unsupported),
            (
                true,
                true,
                &blocked,
                RemoteHandoffUnavailable::Blocked(Some("mixed_pty_ownership".into())),
            ),
            (
                true,
                true,
                &unknown,
                RemoteHandoffUnavailable::Unknown(Some("preflight_unavailable".into())),
            ),
            (
                true,
                true,
                &unknown_without_reason,
                RemoteHandoffUnavailable::Unknown(None),
            ),
        ];
        for (live_handoff, preflight, readiness, expected) in cases {
            assert_eq!(
                remote_install_running_server_plan(
                    Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                    true,
                    false,
                    false,
                    live_handoff,
                    preflight,
                    readiness,
                    true,
                    true
                ),
                RemoteInstallRunningServerPlan::HandoffUnavailable(expected)
            );
        }
    }

    #[test]
    fn explicit_handoff_never_falls_back_to_required_stop() {
        assert_eq!(
            remote_install_running_server_plan(
                Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                true,
                false,
                false,
                true,
                false,
                &ready(),
                true,
                true
            ),
            RemoteInstallRunningServerPlan::HandoffUnavailable(
                RemoteHandoffUnavailable::PreflightUnsupported
            )
        );
        assert_eq!(
            remote_install_running_server_plan(
                Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION),
                true,
                false,
                false,
                true,
                true,
                &ready(),
                false,
                true
            ),
            RemoteInstallRunningServerPlan::StopRequired(
                RemoteServerRestartReason::SurfaceInterest
            )
        );
    }

    #[test]
    fn invalid_readiness_state_degrades_to_unknown() {
        let readiness = crate::api::schema::parse_handoff_readiness_value(
            &serde_json::json!({"state": "future_state", "reason": "x"}),
        );
        assert_eq!(readiness.state, LiveHandoffReadinessState::Unknown);
        assert_eq!(readiness.reason.as_deref(), Some("invalid_response"));
    }
}
