//! Optional JSON only. A task key never replaces a fresh focused grant.
use super::{BatchItem, Commitment};
use serde::{Deserialize, Serialize};

pub(crate) const CAPABILITY: &str = "files.transfer.resume.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Point {
    pub offset: u64,
    pub digest: Commitment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Content {
    pub size: u64,
    pub digest: Commitment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Proof {
    // Opaque commitment to the open file, its parent and its source version.
    pub object: Commitment,
    pub point: Point,
    pub content: Option<Content>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct OpenRequest {
    pub token: Option<u64>,
    pub key: Commitment,
    pub recover: bool,
    pub item: BatchItem,
    pub remaining: Commitment,
    pub local: Option<Proof>,
    pub previous: Option<Commitment>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Command {
    Open(Box<OpenRequest>),
    Confirm(Point),
    Read(u64),
    Write(u64, String),
    Finish(Option<Content>),
    Inspect,
    Cancel,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Response {
    Opened {
        remote: Option<Proof>,
        finished: bool,
    },
    Confirmed,
    Chunk(u64, String),
    Written(Point),
    Finished(Option<Content>),
}
