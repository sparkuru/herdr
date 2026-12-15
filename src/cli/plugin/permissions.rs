//! Trust previews describe an author's claims. The CLI cannot infer or
//! constrain an executable's actual access from its manifest.
use super::{InstalledPluginInfo, Method};
use crate::extension_capabilities::{Capability, Node};
use crate::persist::plugin_registry::MANIFEST_UNAVAILABLE_WARNING_PREFIX;
use std::io::{self, IsTerminal};

fn unavailable(plugin: &InstalledPluginInfo) -> bool {
    plugin
        .warnings
        .iter()
        .any(|s| s.starts_with(MANIFEST_UNAVAILABLE_WARNING_PREFIX))
}

fn leaf(name: String, reason: &'static str) -> Node {
    Node::Leaf {
        name: name.into(),
        capability: Capability::Unknown(reason),
    }
}

pub(super) fn summary(plugin: &InstalledPluginInfo) -> String {
    let mut children = Vec::new();
    if unavailable(plugin) {
        children.push(leaf("API and workspace".into(), "manifest unavailable"));
    } else {
        let permissions = plugin.permissions.as_ref();
        match permissions.and_then(|p| p.api.as_deref()) {
            None => children.push(leaf("API".into(), "not declared")),
            Some([]) => children.push(leaf("API".into(), "declared none")),
            Some(methods) => {
                for method in methods {
                    let reason = if Method::OPERATIONS
                        .iter()
                        .any(|op| op.name == method.as_str())
                    {
                        "declared only"
                    } else {
                        "unknown method"
                    };
                    children.push(leaf(format!("API {}", method.escape_default()), reason));
                }
            }
        }
        match permissions.and_then(|p| p.workspace.as_deref()) {
            None => children.push(leaf("workspace".into(), "not declared")),
            Some(scope) => {
                let reason = match scope {
                    "none" | "current" | "all" => "declared only",
                    _ => "unknown scope",
                };
                children.push(leaf(
                    format!("workspace {}", scope.escape_default()),
                    reason,
                ));
            }
        }
        if let Some(permissions) = permissions {
            for field in &permissions.unknown {
                children.push(leaf(
                    field.escape_default().to_string(),
                    "unknown permission",
                ));
            }
        }
    }
    let node = Node::Group {
        name: format!("{} permissions", plugin.plugin_id.escape_default()).into(),
        children,
    };
    let tree = crate::cli::status::extension_tree(&[node], false);
    format!("{tree}Plugins run as your OS user. Herdr checks API requests but does not sandbox plugins or enforce these declarations.")
}

pub(super) fn review(
    plugin: &InstalledPluginInfo,
    activating: bool,
    yes: bool,
) -> io::Result<bool> {
    eprintln!("{}", summary(plugin));
    if !activating {
        return Ok(true);
    }
    if unavailable(plugin) {
        eprintln!("Cannot review the current plugin manifest.");
        return Ok(false);
    }
    // Legacy manifests keep their previous workflow with an explicit warning.
    let sensitive = plugin.permissions.as_ref().is_some_and(|permissions| {
        permissions.api.as_ref().is_some_and(|api| !api.is_empty())
            || permissions
                .workspace
                .as_deref()
                .is_some_and(|scope| !matches!(scope, "none" | "current"))
            || !permissions.unknown.is_empty()
    });
    if !sensitive || yes {
        return Ok(true);
    }
    if !io::stdin().is_terminal() {
        eprintln!("Enabling this plugin requires --yes when stdin is not interactive.");
        return Ok(false);
    }
    super::confirm("Trust and enable this plugin?")
}
