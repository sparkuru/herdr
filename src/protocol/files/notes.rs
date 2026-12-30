//! Negotiated JSON only. Note content lives in independent server data.
use serde::{Deserialize, Serialize};

pub(crate) const CAPABILITY: &str = "notes.v1";
pub(crate) const MAX_TEXT: usize = 64 * 1024;
// Notes carry whole text bodies, so they may use the full Files JSON budget.
pub(crate) const REQUEST_LIMIT: usize = super::LIMIT;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Scope {
    Global,
    Workspace(String),
    Tab(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Note {
    pub scope: Scope,
    pub key: String,
    pub version: u64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Trash {
    pub id: String,
    pub source: String,
    pub deleted: u64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Command {
    Read(Scope),
    Write(Note),
    Transfer {
        from: Note,
        to: Note,
        start: usize,
        end: usize,
        remove: bool,
    },
    Trash {
        index: usize,
    },
    Restore {
        id: String,
        to: Note,
    },
    Delete {
        id: String,
    },
    Insert {
        pane_id: String,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Reply {
    Current(Note),
    Pair(Note, Note),
    Conflict(Note),
    Trash { item: Option<Trash>, total: usize },
    Done,
}
