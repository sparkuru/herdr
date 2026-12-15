//! Optional JSON controls carried by the existing endpoint connection.
use serde::{Deserialize, Serialize};

pub(crate) const CAPABILITIES: [&str; 4] = [
    "files.list.v1",
    "files.read.v1",
    "files.git.v1",
    "files.search.v1",
];
pub(crate) const REQUEST: &str = "endpoint.files.request.v1";
pub(crate) const RESPONSE: &str = "endpoint.files.response.v1";
pub(crate) const LIMIT: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Query {
    Tools,
    List { path: String, offset: usize },
    Read { path: String },
    Git,
    Search { query: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Item {
    pub path: String,
    pub dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Data {
    Tools {
        git: bool,
        search: bool,
    },
    List {
        items: Vec<Item>,
        more: bool,
    },
    Text {
        lines: Vec<String>,
        truncated: bool,
    },
    Git {
        changes: Vec<(String, String)>,
    },
    Search {
        matches: Vec<(String, usize, String)>,
        truncated: bool,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub boot: String,
    pub id: u64,
    pub action: Action,
}
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Action {
    Cancel,
    Context,
    Pin { token: u64, pinned: bool },
    Fetch { token: u64, query: Query },
}
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Reply {
    pub id: u64,
    pub result: Result<Payload, String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Payload {
    Context {
        token: u64,
        root: String,
        pinned: bool,
    },
    Data(Data),
}
