//! Resolve display IDs before constructing a mutating API request.
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use std::time::Duration;

use crate::api::client::{parse_response_value, ApiClient, ConnectionTarget};
use crate::api::schema::{AgentTakeoverParams, Method, Request, ResponseResult};
use crate::cli;
use crate::session;
use crate::terminal::TerminalId;

type Candidates = BTreeMap<String, String>;

const POOL_HINT: &str = "Run 'herdr agent pool' in the source session.";
const TAKEOVER_HINT: &str =
    "Check --from and run 'herdr agent pool' and 'herdr pane list' in the source session.";

pub(super) fn pooled(target: Option<String>) -> io::Result<String> {
    resolve(target, POOL_HINT, || {
        let client = cli::target::api_client()?;
        inventory(false, |method| query(&client, method))
    })
}

pub(super) fn termination_target(target: Option<String>) -> io::Result<String> {
    let interactive = target.is_none();
    let id = pooled(target)?;
    if interactive && prompt(&format!("Type yes to terminate {id}: "))? != "yes" {
        return Err(io::Error::other("Termination cancelled"));
    }
    Ok(id)
}

pub(super) fn takeover(params: super::bindings::Takeover) -> io::Result<AgentTakeoverParams> {
    let from = match params.from {
        Some(name) => name,
        None => choose_source()?,
    };
    let name = session::parse_target_name(&from).map_err(io::Error::other)?;
    let terminal_id = resolve(params.terminal_id, TAKEOVER_HINT, || {
        require_local_source()?;
        // Match the importer's path checks. LocalSession(None) would honor
        // the destination's socket override even for '--from default'.
        let (path, _) =
            cli::stop_all::raw_session_paths(name.as_deref()).map_err(io::Error::other)?;
        if path == crate::api::socket_path() {
            return Err(io::Error::other("Choose a different source session"));
        }
        let client = ApiClient::for_target(ConnectionTarget::SocketPath(path));
        inventory(true, |method| query(&client, method))
            .map_err(|err| io::Error::other(format!("Source session {from}: {err}")))
    })?;
    Ok(AgentTakeoverParams {
        terminal_id,
        from,
        workspace_id: params.workspace_id,
    })
}

fn require_local_source() -> io::Result<()> {
    if cli::target::is_remote() {
        return Err(io::Error::other(
            "With --machine, supply the full terminal ID and --from or run on the source host",
        ));
    }
    Ok(())
}

fn choose_source() -> io::Result<String> {
    require_local_source()?;
    require_tty()?;
    let destination = crate::api::socket_path();
    let sources: Vec<_> = session::list_sessions()?
        .into_iter()
        .filter(|s| s.running && std::path::Path::new(&s.socket_path) != destination.as_path())
        .map(|s| s.name)
        .collect();
    if sources.is_empty() {
        return Err(io::Error::other(
            "No other running sessions. Check 'herdr session list'.",
        ));
    }
    choose("Source session", &sources, |name| name.clone())
}

fn query(client: &ApiClient, method: Method) -> io::Result<ResponseResult> {
    let request = Request {
        id: format!("cli:agent:resolve:{}", method.operation().name),
        method,
    };
    let value = client
        .request_value_with_timeout(&request, Duration::from_secs(5))
        .map_err(io::Error::other)?;
    let response = parse_response_value(value).map_err(io::Error::other)?;
    if response.id != request.id {
        return Err(io::Error::other("Mismatched terminal inventory reply"));
    }
    Ok(response.result)
}

fn inventory(
    include_panes: bool,
    query: impl Fn(Method) -> io::Result<ResponseResult>,
) -> io::Result<Candidates> {
    let mut rows = Candidates::new();
    let ResponseResult::AgentPool { terminals } = query(Method::AgentPool(Default::default()))?
    else {
        return Err(io::Error::other("Expected agent.pool.v1 response"));
    };
    for member in terminals {
        let name = member.agent.as_deref().unwrap_or("Terminal");
        let workspace = member.origin_workspace.as_deref().unwrap_or("?");
        let tab = member.origin_tab.as_deref().unwrap_or("?");
        rows.insert(
            member.terminal_id,
            format!(
                "Background  {workspace:?} · {tab:?}  {name:?}  {:?}",
                member.agent_status
            ),
        );
    }
    if include_panes {
        let ResponseResult::PaneList { panes } = query(Method::PaneList(Default::default()))?
        else {
            return Err(io::Error::other("Expected pane.list response"));
        };
        for pane in panes {
            let name = pane
                .agent
                .as_deref()
                .or(pane.label.as_deref())
                .unwrap_or("Terminal");
            rows.insert(
                pane.terminal_id,
                format!("{:?}  {name:?}  {:?}", pane.pane_id, pane.agent_status),
            );
        }
    }
    if !rows.keys().all(|id| TerminalId::valid_str(id)) {
        return Err(io::Error::other("Invalid terminal ID in source inventory"));
    }
    Ok(rows)
}

fn resolve(
    target: Option<String>,
    hint: &str,
    load: impl FnOnce() -> io::Result<Candidates>,
) -> io::Result<String> {
    if let Some(id) = &target {
        if TerminalId::valid_str(id) {
            return Ok(id.clone());
        }
        if !(8..=48).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::other(format!(
                "Expected a full term_ ID or at least 8 hexadecimal digits. {hint}"
            )));
        }
    } else {
        require_tty()?;
    }
    let rows = load().map_err(|err| io::Error::other(format!("{err}. {hint}")))?;
    let Some(prefix) = target else {
        if rows.is_empty() {
            return Err(io::Error::other(format!("No terminals available. {hint}")));
        }
        let entries: Vec<_> = rows.into_iter().collect();
        let (id, _) = choose("Terminal", &entries, |(id, label)| {
            format!("{}  {label}  {id}", TerminalId::short(id))
        })?;
        return Ok(id);
    };
    let matches: Vec<_> = rows
        .into_iter()
        .filter(|(id, _)| {
            id.strip_prefix("term_")
                .and_then(|suffix| suffix.get(..prefix.len()))
                .is_some_and(|start| start.eq_ignore_ascii_case(&prefix))
        })
        .collect();
    match matches.as_slice() {
        [(id, _)] => Ok(id.clone()),
        [] => Err(io::Error::other(format!(
            "No terminal matches {prefix}. {hint}"
        ))),
        _ => Err(io::Error::other(format!(
            "Ambiguous terminal ID {prefix}. Supply a full ID or use --interactive:\n  {}",
            matches
                .iter()
                .map(|(id, label)| format!("{id}  {label}"))
                .collect::<Vec<_>>()
                .join("\n  ")
        ))),
    }
}

fn require_tty() -> io::Result<()> {
    if io::stdin().is_terminal() && io::stderr().is_terminal() {
        Ok(())
    } else {
        Err(io::Error::other(
            "--interactive requires a terminal on stdin and stderr. Supply a terminal ID instead.",
        ))
    }
}

fn prompt(message: &str) -> io::Result<String> {
    let mut line = String::new();
    eprint!("{message}");
    io::stderr().flush()?;
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

fn choose<T: Clone>(title: &str, entries: &[T], display: impl Fn(&T) -> String) -> io::Result<T> {
    for (index, entry) in entries.iter().enumerate() {
        eprintln!("  {}. {}", index + 1, display(entry));
    }
    let input = prompt(&format!("{title} number (Enter cancels): "))?;
    choice(&input, entries)
}

fn choice<T: Clone>(input: &str, entries: &[T]) -> io::Result<T> {
    if input.is_empty() {
        return Err(io::Error::other("Selection cancelled"));
    }
    input
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|index| entries.get(index))
        .cloned()
        .ok_or_else(|| io::Error::other("Invalid selection"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const POOLED: &str = "term_deadbeef1111111111111111111111110000000000000001";
    const MOUNTED: &str = "term_deadbeef2222222222222222222222220000000000000002";

    fn source(method: Method) -> io::Result<ResponseResult> {
        match method {
            Method::AgentPool(_) => Ok(ResponseResult::AgentPool {
                terminals: serde_json::from_value(json!([{
                    "terminal_id": POOLED, "agent_status": "idle", "status_source": "hook"
                }]))?,
            }),
            Method::PaneList(_) => Ok(ResponseResult::PaneList {
                panes: serde_json::from_value(json!([{
                    "terminal_id": MOUNTED, "pane_id": "w1:p1", "workspace_id": "w1",
                    "tab_id": "w1:t1", "focused": true, "agent_status": "idle", "revision": 1
                }]))?,
            }),
            _ => panic!("unexpected request"),
        }
    }

    #[test]
    fn sidebar_prefix_checks_the_entire_source_scope_before_mutation() {
        let short = TerminalId::short(POOLED);
        assert_eq!(short, "deadbeef");
        let pooled = resolve(Some(short.into()), POOL_HINT, || inventory(false, source));
        assert_eq!(pooled.unwrap(), POOLED);
        let takeover =
            |id: &str| resolve(Some(id.into()), TAKEOVER_HINT, || inventory(true, source));
        let error = takeover(short).unwrap_err().to_string();
        assert!(error.contains(POOLED) && error.contains(MOUNTED));
        assert_eq!(takeover("DEADBEEF2").unwrap(), MOUNTED);
        let missing = takeover("00000001").unwrap_err();
        assert!(missing.to_string().contains("--from"));
        let incomplete = resolve(Some(short.into()), TAKEOVER_HINT, || {
            inventory(true, |method| match method {
                Method::PaneList(_) => Err(io::Error::other("offline")),
                other => source(other),
            })
        });
        assert!(incomplete.unwrap_err().to_string().contains("offline"));
    }

    #[test]
    fn full_ids_preserve_existing_requests_and_bad_prefixes_never_query() {
        for id in [POOLED, "term_1"] {
            assert_eq!(
                resolve(Some(id.into()), POOL_HINT, || panic!()).unwrap(),
                id
            );
        }
        for prefix in ["", "deadbee", "deadbee!", "w1:p1", "term_xyz"] {
            assert!(resolve(Some(prefix.into()), POOL_HINT, || panic!()).is_err());
        }
    }

    #[test]
    fn interactive_selection_has_no_default_or_out_of_range_fallback() {
        let entries = [POOLED, MOUNTED];
        assert_eq!(choice("2", &entries).unwrap(), MOUNTED);
        for input in ["", "0", "-1", "3", "x"] {
            assert!(choice(input, &entries).is_err());
        }
    }
}
