//! Local workgroup recipes. Attaching never applies a recipe. Only a separate
//! request can create a fresh tab, using the target's ordinary shell.
use std::{
    fs,
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{attach::RemoteSsh, RemoteKeybindings, RemoteLaunch, SavedSshApiBridge};
use crate::{
    api::{
        client::{parse_response_value, ApiClient, ApiClientError, ConnectionTarget},
        schema::{
            LayoutApplyParams, LayoutExportParams, LayoutNode, LayoutPane, Method, Request,
            ResponseResult, SplitDirection,
        },
    },
    client::{endpoint::SavedSshEndpoint, WorkgroupSidebar},
};

const USAGE: &str = "usage: herdr --remote TARGET [--session SESSION] workgroup save NAME
       herdr workgroup show NAME
       herdr workgroup open NAME [--sidebar]
       herdr --remote TARGET [--session SESSION] workgroup restore NAME --new-tab";
const MAX_BYTES: u64 = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Workgroup {
    version: u8,
    target: String,
    session: String,
    sidebar: Option<WorkgroupSidebar>,
    layout: SavedNode,
}

// Whitelist in both directions. A hand-edited recipe cannot supply a command,
// an environment, or a pane/tab identity to the server.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum SavedNode {
    Pane {
        cwd: String,
    },
    Split {
        direction: SplitDirection,
        ratio: f32,
        first: Box<Self>,
        second: Box<Self>,
    },
}

impl SavedNode {
    fn capture(node: LayoutNode) -> io::Result<Self> {
        match node {
            LayoutNode::Pane { pane } => Ok(Self::Pane {
                cwd: pane
                    .cwd
                    .ok_or_else(|| io::Error::other("missing pane cwd"))?,
            }),
            LayoutNode::Split {
                direction,
                ratio,
                first,
                second,
            } => Ok(Self::Split {
                direction,
                ratio,
                first: Box::new(Self::capture(*first)?),
                second: Box::new(Self::capture(*second)?),
            }),
        }
    }

    fn layout(&self) -> LayoutNode {
        match self {
            Self::Pane { cwd } => LayoutNode::Pane {
                pane: LayoutPane {
                    cwd: Some(cwd.clone()),
                    ..Default::default()
                },
            },
            Self::Split {
                direction,
                ratio,
                first,
                second,
            } => LayoutNode::Split {
                direction: direction.clone(),
                ratio: *ratio,
                first: Box::new(first.layout()),
                second: Box::new(second.layout()),
            },
        }
    }

    fn collect_directories<'a>(&'a self, depth: usize, dirs: &mut Vec<&'a str>) -> io::Result<()> {
        if depth > 16 || dirs.len() >= 24 {
            return Err(io::Error::other("workgroup exceeds layout limits"));
        }
        match self {
            Self::Pane { cwd } => {
                if !cwd.starts_with('/')
                    || cwd.len() > 4096
                    || cwd.chars().any(char::is_control)
                    || cwd.contains(char::REPLACEMENT_CHARACTER)
                {
                    return Err(io::Error::other(
                        "expected an absolute UTF-8 POSIX directory",
                    ));
                }
                dirs.push(cwd);
            }
            Self::Split {
                ratio,
                first,
                second,
                ..
            } => {
                if !(*ratio > 0.0 && *ratio < 1.0) {
                    return Err(io::Error::other("invalid split ratio"));
                }
                first.collect_directories(depth + 1, dirs)?;
                second.collect_directories(depth + 1, dirs)?;
            }
        }
        Ok(())
    }
}

fn validate_endpoint(target: &str, session: &str) -> io::Result<()> {
    SavedSshEndpoint::new("workgroup", target, session).map_err(io::Error::other)?;
    Ok(())
}

fn recipe_path(name: &str) -> io::Result<PathBuf> {
    crate::session::validate_name(name).map_err(io::Error::other)?;
    Ok(crate::config::state_dir()
        .join("workgroups")
        .join(format!("{name}.json")))
}

impl Workgroup {
    fn validate(&self) -> io::Result<Vec<&str>> {
        if self.version != 1 {
            return Err(io::Error::other("unsupported workgroup version"));
        }
        validate_endpoint(&self.target, &self.session)?;
        let mut dirs = Vec::new();
        self.layout.collect_directories(1, &mut dirs)?;
        Ok(dirs)
    }

    fn load(path: &Path) -> io::Result<Self> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(io::Error::other("expected a regular workgroup file"));
        }
        let mut data = Vec::new();
        fs::File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("workgroup too large"));
        }
        let group: Self = serde_json::from_slice(&data).map_err(io::Error::other)?;
        group.validate()?;
        Ok(group)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        self.validate()?;
        let data = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("workgroup too large"));
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("missing workgroup parent"))?;
        fs::create_dir_all(parent)?;
        let mut file = crate::platform::create_private_state_file(path)?;
        if let Err(error) = file.write_all(&data).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(path);
            return Err(error);
        }
        Ok(())
    }

    fn new_tab(&self, target: &str, session: &str) -> io::Result<LayoutApplyParams> {
        if self.target != target || self.session != session {
            return Err(io::Error::other("workgroup target or session mismatch"));
        }
        Ok(LayoutApplyParams {
            workspace_id: None,
            tab_id: None,
            tab_label: None,
            focus: true,
            root: self.layout.layout(),
        })
    }
}

fn live_session(target: &str, session: &str, identity: Option<&Path>) -> io::Result<()> {
    let status = super::remote_status(target, session, identity)?;
    if !status.compatible
        || !status.server.running
        || status
            .server
            .capabilities
            .and_then(|caps| caps.endpoint_protocol_generation)
            != Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION)
    {
        return Err(io::Error::other(format!(
            "no compatible running session, check {} first",
            super::saved_ssh_bootstrap_command(target, session)
        )));
    }
    if !matches!(status.os, "linux" | "macos") {
        return Err(io::Error::other("workgroups require a POSIX target"));
    }
    Ok(())
}

fn layout_request(
    target: &str,
    session: &str,
    method: Method,
    identity: Option<&Path>,
) -> io::Result<ResponseResult> {
    // A stable local metadata key avoids leaving one cache entry per invocation.
    let key = format!(
        "{:x}",
        Sha256::digest(format!("workgroup\0{target}\0{session}").as_bytes())
    );
    let bridge = SavedSshApiBridge::start(&key[..32], target, session, false, false, identity)?;
    let client = ApiClient::for_target(ConnectionTarget::SocketPath(
        bridge.socket_path().to_owned(),
    ));
    let status = client
        .status_with_timeout(TIMEOUT)
        .map_err(io::Error::other)?;
    if status.protocol != Some(crate::protocol::PROTOCOL_VERSION) {
        return Err(io::Error::other("layout API protocol mismatch"));
    }
    let request = Request {
        id: "workgroup".into(),
        method,
    };
    let result = client
        .request_value_with_timeout(&request, TIMEOUT)
        .and_then(parse_response_value);
    match result {
        Ok(response) if response.id == request.id => Ok(response.result),
        Err(ApiClientError::ErrorResponse(response)) => Err(io::Error::other(format!(
            "layout request rejected: {}",
            response.error.message.escape_default()
        ))),
        _ if matches!(request.method, Method::LayoutApply(_)) => Err(io::Error::other(
            "layout result unknown, inspect the target before retrying",
        )),
        _ => Err(io::Error::other("could not read the target layout")),
    }
}

fn directory_check(dirs: &[&str]) -> String {
    let mut script = String::new();
    for dir in dirs {
        let path = super::shell_quote(dir);
        script.push_str(&format!("test -d {path} && test -x {path} || exit 1\n"));
    }
    script
}

fn restore(path: &Path, target: &str, session: &str, identity: Option<&Path>) -> io::Result<()> {
    let group = Workgroup::load(path)?;
    let params = group.new_tab(target, session)?;
    live_session(target, session, identity)?;
    // portable-pty can substitute HOME for a nonexistent cwd. Fail before
    // creating any shells if a saved directory is already unavailable.
    let check = RemoteSsh::new_noninteractive_with_identity(
        target.to_owned(),
        identity.map(Path::to_path_buf),
    )
    .sh_output(&directory_check(&group.validate()?))?;
    if !check.status.success() {
        return Err(io::Error::other(
            "could not verify every saved directory, no layout requested",
        ));
    }
    match layout_request(target, session, Method::LayoutApply(params), identity)? {
        ResponseResult::LayoutApply { layout } => {
            println!(
                "Created tab {} with default shells. No agent commands were replayed.",
                layout.tab_id.escape_default()
            );
            Ok(())
        }
        _ => Err(io::Error::other(
            "layout result unknown, inspect the target before retrying",
        )),
    }
}

fn open(path: &Path, sidebar: bool, identity: Option<&Path>) -> io::Result<()> {
    let group = Workgroup::load(path)?;
    if crate::session::explicit_session_requested() && session_name() != group.session {
        return Err(io::Error::other("workgroup session mismatch"));
    }
    live_session(&group.target, &group.session, identity)?;
    if sidebar {
        if let Some(saved) = group.sidebar {
            saved.apply(&group.target, &group.session)?;
        } else {
            eprintln!("No saved sidebar settings.");
        }
    }
    crate::session::configure_from_args(&["herdr".into(), "--session".into(), group.session])
        .map_err(io::Error::other)?;
    super::run_remote(RemoteLaunch {
        target: group.target,
        keybindings: RemoteKeybindings::Local,
        live_handoff: false,
        identity: identity.map(Path::to_path_buf),
    })
}

fn session_name() -> String {
    crate::session::active_name().unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.into())
}

pub(crate) fn run_workgroup(
    target: Option<&str>,
    args: &[String],
    identity: Option<&Path>,
) -> io::Result<i32> {
    match (target, args) {
        (_, [flag]) if matches!(flag.as_str(), "--help" | "help" | "-h") => println!("{USAGE}"),
        (Some(target), [op, name]) if op == "save" => {
            let path = recipe_path(name)?;
            let session = session_name();
            validate_endpoint(target, &session)?;
            live_session(target, &session, identity)?;
            let export = Method::LayoutExport(LayoutExportParams {
                tab_id: None,
                pane_id: None,
            });
            let ResponseResult::LayoutExport { layout } =
                layout_request(target, &session, export, identity)?
            else {
                return Err(io::Error::other("unexpected layout export response"));
            };
            Workgroup {
                version: 1,
                target: target.into(),
                session: session.clone(),
                sidebar: WorkgroupSidebar::read(target, &session)?,
                layout: SavedNode::capture(layout.root)?,
            }
            .save(&path)?;
            println!("Saved {}", path.display());
        }
        (None, [op, name]) if op == "show" => {
            let group = Workgroup::load(&recipe_path(name)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&group).map_err(io::Error::other)?
            );
        }
        (None, [op, name]) if op == "open" => open(&recipe_path(name)?, false, identity)?,
        (None, [op, name, flag]) if op == "open" && flag == "--sidebar" => {
            open(&recipe_path(name)?, true, identity)?
        }
        (Some(target), [op, name, flag]) if op == "restore" && flag == "--new-tab" => {
            restore(&recipe_path(name)?, target, &session_name(), identity)?
        }
        _ => {
            eprintln!("{USAGE}");
            return Ok(2);
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group() -> Workgroup {
        Workgroup {
            version: 1,
            target: "build".into(),
            session: "demo".into(),
            sidebar: None,
            layout: SavedNode::Pane {
                cwd: "/home/demo".into(),
            },
        }
    }

    #[test]
    fn workgroup_discards_launch_data_and_never_replaces_a_tab() {
        let mut recipe = group();
        let pane = LayoutPane {
            pane_id: Some("p_1".into()),
            label: Some("agent-secret".into()),
            cwd: Some("/path with spaces/工程".into()),
            command: Some(vec!["launch-secret".into()]),
            env: [("SECRET".into(), "env-secret".into())].into(),
        };
        recipe.layout = SavedNode::capture(LayoutNode::Split {
            direction: SplitDirection::Right,
            ratio: 0.4,
            first: Box::new(LayoutNode::Pane { pane }),
            second: Box::new(recipe.layout.layout()),
        })
        .unwrap();
        assert_eq!(
            recipe.validate().unwrap(),
            ["/path with spaces/工程", "/home/demo"]
        );
        let saved = serde_json::to_string(&recipe).unwrap();
        assert!(!saved.contains("secret"));
        assert!(!saved.contains("p_1"));
        assert!(recipe.new_tab("other", "demo").is_err());
        assert!(recipe.new_tab("build", "other").is_err());
        let params = recipe.new_tab("build", "demo").unwrap();
        assert!(params.workspace_id.is_none() && params.tab_id.is_none());
        let LayoutNode::Split { first, .. } = params.root else {
            panic!("missing split")
        };
        let LayoutNode::Pane { pane } = *first else {
            panic!("missing pane")
        };
        assert_eq!(
            pane,
            LayoutPane {
                cwd: Some("/path with spaces/工程".into()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn workgroup_rejects_invalid_and_modified_recipes() {
        assert!(recipe_path("../bad").is_err());
        let mut saved = serde_json::to_value(group()).unwrap();
        saved["layout"]["command"] = serde_json::json!(["unexpected"]);
        assert!(serde_json::from_value::<Workgroup>(saved).is_err());
        let mut recipe = group();
        recipe.version = 42;
        assert!(recipe.validate().is_err());
        recipe.version = 1;
        for invalid in ["../escape", "/bad\npath", "/bad\0path"] {
            recipe.layout = SavedNode::Pane {
                cwd: invalid.into(),
            };
            assert!(recipe.validate().is_err());
        }
        let check = directory_check(&["/a'b $(demo)"]);
        assert!(check.starts_with(r"test -d '/a'\''b $(demo)' && test -x '/a'\''b $(demo)'"));
    }

    #[test]
    fn workgroup_save_protects_existing_files_and_requires_explicit_restore() {
        let path = std::env::temp_dir().join(format!(
            "herdr-workgroup-{}.json",
            crate::client::endpoint::ProfileId::generate()
        ));
        let mut recipe = group();
        recipe.save(&path).unwrap();
        recipe.target = "other".into();
        assert_eq!(
            recipe.save(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(Workgroup::load(&path).unwrap().target, "build");
        fs::write(&path, b"{").unwrap();
        assert!(Workgroup::load(&path).is_err());
        fs::remove_file(path).unwrap();
        assert_eq!(
            run_workgroup(Some("build"), &["restore".into(), "demo".into()], None).unwrap(),
            2
        );
        assert_eq!(
            run_workgroup(
                None,
                &["restore".into(), "demo".into(), "--new-tab".into()],
                None,
            )
            .unwrap(),
            2
        );
    }
}
