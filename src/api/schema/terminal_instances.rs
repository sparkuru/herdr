use serde::{Deserialize, Serialize};

/// A connected client eligible to own an independent terminal instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerminalInstanceClient {
    pub client_id: u64,
    pub surface_active: bool,
    pub host_supported: bool,
}

/// A complete replacement context for one client's plugin terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerminalInstanceContext {
    pub version: u8,
    pub revision: u64,
    pub endpoint: String,
    pub workspace_id: Option<String>,
    /// Opaque session-scoped key for plugin state restored with this workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_key: Option<String>,
    pub tab_id: Option<String>,
    pub first_pane_id: Option<String>,
    pub cwd: Option<String>,
    pub visible: bool,
    pub cols: u16,
    pub rows: u16,
}

/// Runtime identity and current context of an independent plugin terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerminalInstanceInfo {
    pub instance_id: String,
    pub client_id: u64,
    pub plugin_id: String,
    pub entrypoint: String,
    pub title: String,
    pub context: TerminalInstanceContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerminalInstanceOpenParams {
    pub boot_id: String,
    pub client_id: u64,
    pub plugin_id: String,
    pub entrypoint: String,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerminalInstanceCloseParams {
    pub boot_id: String,
    pub instance_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{EmptyParams, Method, Request, ResponseResult, SuccessResponse};

    #[test]
    fn terminal_instance_requests_round_trip_and_require_boot_identity() {
        let requests = [
            Request {
                id: "list".into(),
                method: Method::TerminalInstanceList(EmptyParams::default()),
            },
            Request {
                id: "open".into(),
                method: Method::TerminalInstanceOpen(TerminalInstanceOpenParams {
                    boot_id: "boot-a".into(),
                    client_id: 3,
                    plugin_id: "example.surface".into(),
                    entrypoint: "demo".into(),
                    cols: 30,
                    rows: 24,
                }),
            },
            Request {
                id: "close".into(),
                method: Method::TerminalInstanceClose(TerminalInstanceCloseParams {
                    boot_id: "boot-a".into(),
                    instance_id: "term-1".into(),
                }),
            },
        ];
        for request in requests {
            assert!(!request.method.operation().client_shell);
            let json = serde_json::to_value(&request).unwrap();
            let restored: Request = serde_json::from_value(json).unwrap();
            assert_eq!(restored, request);
        }
        for (method, params) in [
            (
                "terminal.instance.open",
                serde_json::json!({"client_id": 3, "plugin_id": "example.surface", "entrypoint": "demo", "cols": 30, "rows": 24}),
            ),
            (
                "terminal.instance.close",
                serde_json::json!({"instance_id": "term-1"}),
            ),
        ] {
            assert!(serde_json::from_value::<Request>(serde_json::json!({
                "id": "missing-boot", "method": method, "params": params,
            }))
            .is_err());
        }
    }

    #[test]
    fn terminal_instance_results_expose_clients_before_instances_exist() {
        let response = SuccessResponse {
            id: "list".into(),
            result: ResponseResult::TerminalInstanceList {
                boot_id: "boot-a".into(),
                clients: vec![TerminalInstanceClient {
                    client_id: 3,
                    surface_active: true,
                    host_supported: true,
                }],
                instances: vec![],
            },
        };
        let value = serde_json::to_value(&response).unwrap();
        assert_eq!(value["result"]["type"], "terminal_instance_list");
        assert_eq!(value["result"]["boot_id"], "boot-a");
        assert_eq!(value["result"]["clients"][0]["client_id"], 3);
        assert_eq!(value["result"]["instances"], serde_json::json!([]));
        assert_eq!(
            serde_json::from_value::<SuccessResponse>(value).unwrap(),
            response
        );

        let context = TerminalInstanceContext {
            version: 1,
            revision: 2,
            endpoint: "local".into(),
            workspace_id: Some("w1".into()),
            workspace_key: None,
            tab_id: Some("t1".into()),
            first_pane_id: Some("w1:p1".into()),
            cwd: None,
            visible: true,
            cols: 30,
            rows: 24,
        };
        let instance = TerminalInstanceInfo {
            instance_id: "term-1".into(),
            client_id: 3,
            plugin_id: "example.surface".into(),
            entrypoint: "demo".into(),
            title: "Demo".into(),
            context,
        };
        for result in [
            ResponseResult::TerminalInstanceOpen { instance },
            ResponseResult::TerminalInstanceClose {
                instance_id: "term-1".into(),
                closed: true,
            },
        ] {
            let response = SuccessResponse {
                id: "operation".into(),
                result,
            };
            let value = serde_json::to_value(&response).unwrap();
            assert_eq!(
                serde_json::from_value::<SuccessResponse>(value).unwrap(),
                response
            );
        }
    }
}
