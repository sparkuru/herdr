//! Combine target reports with client constraints without probing tools or the terminal.
use crate::api::schema::WorkspaceFileCapabilities;
use serde::Serialize;
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "status", content = "reason", rename_all = "snake_case")]
pub(crate) enum Capability {
    Available,
    Limited(&'static str),
    Unavailable(&'static str),
    Unknown(&'static str),
    Disabled(&'static str),
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Node {
    Group {
        name: Cow<'static, str>,
        children: Vec<Node>,
    },
    Leaf {
        name: Cow<'static, str>,
        #[serde(flatten)]
        capability: Capability,
    },
}

/// Keep the typed decisions separate from report layout so the client can
/// consult an individual action without allocating or searching the tree.
pub(crate) struct Workspace {
    pub files: Capability,
    pub plain_text: Capability,
    pub highlight: Capability,
    pub image: Capability,
    pub git: Capability,
    pub search: Capability,
}

impl Workspace {
    /// Only pass literal support after confirming the engine is advertised
    /// and rg is missing or non-executable. A failed probe is a separate error.
    pub(crate) fn search_capability(rg: bool, literal: bool) -> Capability {
        if rg {
            Capability::Available
        } else if literal {
            Capability::Limited("rg unavailable, built-in Rust case-insensitive literal only")
        } else {
            Capability::Unavailable("requires rg on target")
        }
    }

    pub(crate) fn evaluate(
        running: bool,
        report: Option<WorkspaceFileCapabilities>,
        remote: bool,
        graphics_enabled: bool,
    ) -> Self {
        use Capability::*;

        let report = match (running, report) {
            (false, _) => Err(Unknown("server not running")),
            (true, None) => Err(Unknown("server did not report capabilities")),
            (true, Some(features)) => Ok(features),
        };
        let feature = |supported: fn(WorkspaceFileCapabilities) -> bool, reason| match report {
            Err(why) => why,
            Ok(features) if supported(features) => Available,
            Ok(_) => Unavailable(reason),
        };
        Self {
            files: feature(|f| f.files, "server does not support browsing"),
            plain_text: feature(|f| f.preview, "server does not support text preview"),
            highlight: feature(|f| f.preview, "server does not support text preview"),
            image: match report {
                Err(why) => why,
                Ok(f) if remote && f.image.is_none() => {
                    Unknown("server did not report image preview")
                }
                Ok(f) if remote && f.image == Some(false) => {
                    Disabled("server disabled image preview")
                }
                Ok(f) if !f.files || !f.preview => Unavailable("workspace preview unavailable"),
                Ok(_) if !graphics_enabled => Limited("color thumbnails, Kitty graphics disabled"),
                Ok(_) => Limited("color thumbnails, Kitty graphics unconfirmed"),
            },
            git: feature(|f| f.git, "requires git on target"),
            search: match report {
                Ok(features) => {
                    Self::search_capability(features.search, features.literal_search == Some(true))
                }
                Err(why) => why,
            },
        }
    }

    pub(crate) fn into_node(self) -> Node {
        let leaf = |name, capability| Node::Leaf {
            name: Cow::Borrowed(name),
            capability,
        };
        Node::Group {
            name: Cow::Borrowed("workspace"),
            children: vec![
                leaf("files", self.files),
                Node::Group {
                    name: Cow::Borrowed("preview"),
                    children: vec![
                        leaf("plain_text", self.plain_text),
                        leaf("highlight", self.highlight),
                        leaf("image", self.image),
                    ],
                },
                leaf("git", self.git),
                leaf("search", self.search),
            ],
        }
    }
}
