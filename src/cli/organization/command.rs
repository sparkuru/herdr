use std::io;

use clap::{Arg, ArgGroup, Command};

use super::{active_session, move_to, panes, request, Source};
use crate::api::schema::{
    Method, PaneRelocateParams, ResponseResult, SuccessResponse, TabMoveV1Params,
};
use crate::cli;

#[derive(Clone, Copy)]
pub(crate) enum Family {
    Tab,
    Pane,
    Workspace,
}

impl Family {
    pub(crate) fn command(self) -> Command {
        let (group, verb, id, about) = match self {
            Self::Tab => ("tab", "move", "tab_id", "Move a tab with all its splits"),
            Self::Pane => (
                "pane",
                "relocate",
                "pane_id",
                "Move one pane into a separate tab",
            ),
            Self::Workspace => (
                "workspace",
                "move",
                "workspace_id",
                "Move a workspace into another local session",
            ),
        };
        let command = Command::new(verb)
            .bin_name(format!("herdr {group} {verb}"))
            .about(about)
            .arg(Arg::new(id).required(true).help("Current public ID"))
            .arg(
                Arg::new("to-session")
                    .long("to-session")
                    .value_name("NAME")
                    .help("Move to an existing running local session"),
            )
            .arg(
                Arg::new("new-session")
                    .long("new-session")
                    .value_name("NAME")
                    .help("Start a new named local session and move there"),
            )
            .group(
                ArgGroup::new("destination-session")
                    .args(["to-session", "new-session"])
                    .required(matches!(self, Self::Workspace)),
            );
        if matches!(self, Self::Workspace) {
            command
        } else {
            command.arg(
                Arg::new("workspace")
                    .long("workspace")
                    .value_name("ID|new")
                    .required(true)
                    .help("Destination workspace ID or 'new' (required for a new session)"),
            )
        }
    }

    pub(crate) fn run(self, args: &[String]) -> io::Result<i32> {
        let matches = match self
            .command()
            .no_binary_name(true)
            .try_get_matches_from(args)
        {
            Ok(matches) => matches,
            Err(error) => return cli::print_clap_error(&error),
        };
        match self.execute(matches) {
            Ok(value) => cli::print_response(&value),
            Err(message) => {
                eprintln!("{message}");
                Ok(1)
            }
        }
    }

    fn execute(self, mut args: clap::ArgMatches) -> Result<serde_json::Value, String> {
        let key = match self {
            Self::Tab => "tab_id",
            Self::Pane => "pane_id",
            Self::Workspace => "workspace_id",
        };
        let id = args.remove_one::<String>(key).ok_or("Missing source ID")?;
        let workspace = match self {
            Self::Workspace => None,
            _ => args.remove_one::<String>("workspace"),
        };
        let new = args.remove_one::<String>("new-session");
        let create = new.is_some();
        let Some(target) = new.or_else(|| args.remove_one::<String>("to-session")) else {
            let method = self.local_method(id, workspace.ok_or("Missing --workspace")?)?;
            let client = cli::target::api_client().map_err(|e| e.to_string())?;
            let reply = request(&client, method)?;
            super::sidebar::relocated(&reply);
            return Ok(reply);
        };

        let active = active_session()?;
        let source = match self {
            Self::Tab => Source::Tab(id),
            Self::Workspace => Source::Workspace(id),
            Self::Pane => {
                let pane = panes(&active)?
                    .into_iter()
                    .find(|pane| pane.pane_id == id)
                    .ok_or_else(|| format!("No current pane {id} in session {active}"))?;
                Source::Terminal(pane.terminal_id)
            }
        };
        let workspace = workspace.filter(|id| id != "new");
        let pane = move_to(&active, source, &target, create, workspace)?;
        serde_json::to_value(SuccessResponse {
            id: "cli:group.takeover.v1".into(),
            result: ResponseResult::PaneInfo { pane },
        })
        .map_err(|e| e.to_string())
    }

    fn local_method(self, id: String, workspace_id: String) -> Result<Method, String> {
        match self {
            Self::Tab => Ok(Method::TabMoveV1(TabMoveV1Params {
                tab_id: id,
                workspace_id,
            })),
            Self::Pane => Ok(Method::PaneRelocate(PaneRelocateParams {
                pane_id: id,
                workspace_id,
            })),
            Self::Workspace => Err("Workspace moves require another session".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn organization_commands_keep_relocation_separate_from_pane_move() {
        for args in [
            &["tab", "move", "w1:t2", "--workspace", "w3"][..],
            &["pane", "relocate", "w1:p1", "--workspace", "new"],
            &["workspace", "move", "w1", "--new-session", "review"],
            &["workspace", "move", "w1", "--to-session", "default"],
            &["pane", "move", "w1:p1", "--new-workspace"],
        ] {
            cli::spec::command()
                .no_binary_name(true)
                .try_get_matches_from(args.iter().copied())
                .unwrap();
        }
        for args in [
            &["workspace", "move", "w1"][..],
            &["pane", "relocate", "w1:p1", "--new-workspace"],
            &["tab", "move", "w1:t2", "--to-session", "review"],
            &[
                "tab",
                "move",
                "w1:t2",
                "--workspace",
                "new",
                "--new-session",
                "a",
                "--to-session",
                "b",
            ],
        ] {
            assert!(cli::spec::command()
                .no_binary_name(true)
                .try_get_matches_from(args.iter().copied())
                .is_err());
        }
    }

    #[test]
    fn local_move_uses_relocation_methods_and_preserves_new_literal() {
        for (family, source, expected) in [
            (
                Family::Tab,
                "w3:t5",
                json!({"method":"tab.move.v1","params":{"tab_id":"w3:t5","workspace_id":"new"}}),
            ),
            (
                Family::Pane,
                "w3:p5",
                json!({"method":"pane.relocate.v1","params":{"pane_id":"w3:p5","workspace_id":"new"}}),
            ),
        ] {
            let method = family.local_method(source.into(), "new".into()).unwrap();
            assert_eq!(serde_json::to_value(method).unwrap(), expected);
        }
    }
}
