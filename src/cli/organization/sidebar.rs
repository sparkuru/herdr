use super::*;
use crate::api::schema::{AgentTakeoverParams, SuccessResponse};
use crate::cli::{print_response, send_request};

// Presentation failure after a confirmed takeover must never cause a retry.
pub(super) fn finish(
    migration: Result<SidebarMigration, String>,
    target: &str,
    destination: &Binding,
    receipt: &PaneInfo,
) {
    let result = migration.and_then(|migration| {
        let current = panes(target)?;
        if &identity(target)? != destination {
            return Err("Destination session changed".into());
        }
        migration.finish(receipt, &current)
    });
    if let Err(error) = result {
        tracing::warn!(%error, "Move succeeded but sidebar preferences could not be migrated");
    }
}

// Older agent takeover also accepts an attached terminal. Preserve its
// original transport and response, including for remote or custom sockets.
pub(in crate::cli) fn agent_takeover(params: AgentTakeoverParams) -> std::io::Result<i32> {
    let pending = active_session().ok().and_then(|target| {
        validate_destination(&target, &params.from, false, None).ok()?;
        let destination = identity(&target).ok()?;
        let selected: Vec<_> = panes(&params.from)
            .ok()?
            .into_iter()
            .filter(|p| p.terminal_id == params.terminal_id)
            .collect();
        if selected.is_empty() {
            return None;
        }
        let migration = SidebarMigration::capture(&params.from, &target, None, &selected);
        Some((target, destination, migration))
    });
    let method = Method::AgentTakeover(params);
    let request = Request {
        id: format!("cli:{}", method.operation().name),
        method,
    };
    let response = send_request(&request)?;
    if let Some((target, destination, migration)) = pending {
        if let Ok(SuccessResponse {
            id,
            result: ResponseResult::PaneInfo { pane },
        }) = parse_response_value(response.clone())
        {
            if id == request.id {
                finish(migration, &target, &destination, &pane);
            }
        }
    }
    print_response(&response)
}

// request() already matched the response ID. Never retry a successful move
// because a presentation preference could not be saved.
pub(super) fn relocated(reply: &serde_json::Value) {
    let Ok(SuccessResponse {
        result:
            ResponseResult::Relocated {
                changed: true,
                pane_ids,
                ..
            },
        ..
    }) = parse_response_value(reply.clone())
    else {
        return;
    };
    let profile = crate::cli::target::remote_identity().map(|(id, _)| id);
    if let Err(error) = SidebarMigration::relocated(profile, &pane_ids) {
        tracing::warn!(%error, "Move succeeded but sidebar preferences could not be updated");
    }
}
