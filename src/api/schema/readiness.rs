use super::{LiveHandoffReadiness, LiveHandoffReadinessState};

impl LiveHandoffReadiness {
    pub(crate) fn invalid_response() -> Self {
        Self::unknown("invalid_response")
    }
}

pub(crate) fn parse_handoff_readiness_value(value: &serde_json::Value) -> LiveHandoffReadiness {
    let Some(object) = value.as_object() else {
        return LiveHandoffReadiness::invalid_response();
    };
    let Some(state) = object.get("state").and_then(serde_json::Value::as_str) else {
        return LiveHandoffReadiness::invalid_response();
    };
    let state = match state {
        "ready" => LiveHandoffReadinessState::Ready,
        "blocked" => LiveHandoffReadinessState::Blocked,
        "unknown" => LiveHandoffReadinessState::Unknown,
        _ => return LiveHandoffReadiness::invalid_response(),
    };
    let Some(reason_value) = object.get("reason") else {
        return LiveHandoffReadiness::invalid_response();
    };
    let reason = match reason_value {
        serde_json::Value::Null => None,
        serde_json::Value::String(reason)
            if !reason.trim().is_empty() && !reason.chars().any(char::is_control) =>
        {
            Some(reason.clone())
        }
        _ => return LiveHandoffReadiness::invalid_response(),
    };
    match state {
        LiveHandoffReadinessState::Ready if reason.is_some() => {
            return LiveHandoffReadiness::invalid_response();
        }
        LiveHandoffReadinessState::Blocked if reason.is_none() => {
            return LiveHandoffReadiness::invalid_response();
        }
        _ => {}
    }
    LiveHandoffReadiness { state, reason }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: serde_json::Value) -> LiveHandoffReadiness {
        parse_handoff_readiness_value(&value)
    }

    #[test]
    fn parses_valid_readiness_states() {
        assert_eq!(
            parse(serde_json::json!({"state": "ready", "reason": null})),
            LiveHandoffReadiness {
                state: LiveHandoffReadinessState::Ready,
                reason: None,
            }
        );
        assert_eq!(
            parse(serde_json::json!({"state": "blocked", "reason": "mixed_pty_ownership"})),
            LiveHandoffReadiness {
                state: LiveHandoffReadinessState::Blocked,
                reason: Some("mixed_pty_ownership".into()),
            }
        );
        assert_eq!(
            parse(serde_json::json!({"state": "unknown", "reason": null})),
            LiveHandoffReadiness::default()
        );
        assert_eq!(
            parse(serde_json::json!({"state": "unknown", "reason": "query_failed"})),
            LiveHandoffReadiness {
                state: LiveHandoffReadinessState::Unknown,
                reason: Some("query_failed".into()),
            }
        );
        assert_eq!(
            parse(serde_json::json!({"state": "unknown", "reason": "target_unconfirmed"})),
            LiveHandoffReadiness {
                state: LiveHandoffReadinessState::Unknown,
                reason: Some("target_unconfirmed".into()),
            }
        );
    }

    #[test]
    fn ready_requires_null_reason_and_blocked_requires_valid_reason() {
        for value in [
            serde_json::json!({"state": "ready"}),
            serde_json::json!({"state": "ready", "reason": "none"}),
            serde_json::json!({"state": "ready", "reason": 1}),
            serde_json::json!({"state": "blocked"}),
            serde_json::json!({"state": "blocked", "reason": null}),
            serde_json::json!({"state": "blocked", "reason": ""}),
            serde_json::json!({"state": "blocked", "reason": "   "}),
            serde_json::json!({"state": "blocked", "reason": 7}),
        ] {
            assert_eq!(
                parse(value.clone()),
                LiveHandoffReadiness::invalid_response(),
                "{value}"
            );
        }
    }

    #[test]
    fn rejects_control_characters_and_malformed_shapes() {
        for value in [
            serde_json::json!({"state": "blocked", "reason": "mixed\npty"}),
            serde_json::json!({"state": "blocked", "reason": "mixed\u{1b}pty"}),
            serde_json::json!({"state": "unknown", "reason": "bad\u{7}reason"}),
            serde_json::json!({"state": "future_state", "reason": "x"}),
            serde_json::json!({"reason": null}),
            serde_json::json!({}),
            serde_json::json!("ready"),
            serde_json::json!([]),
        ] {
            assert_eq!(
                parse(value.clone()),
                LiveHandoffReadiness::invalid_response(),
                "{value}"
            );
        }
    }

    #[test]
    fn default_is_unknown_without_reason() {
        assert_eq!(
            LiveHandoffReadinessState::default(),
            LiveHandoffReadinessState::Unknown
        );
    }
}
