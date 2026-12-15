//! Optional controls surrounding the existing ClipboardImage blob.
use super::ClientClipboardImageTarget;
use serde::{Deserialize, Serialize};

pub(crate) const CAPABILITY: &str = "clipboard.image.receipt.v1";
pub(crate) const REQUEST: &str = "endpoint.clipboard.image.request.v1";
pub(crate) const RESPONSE: &str = "endpoint.clipboard.image.response.v1";
pub(crate) const LIMIT: usize = 16 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub boot: String,
    pub id: u64,
    pub action: Action,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Action {
    Begin { target: ClientClipboardImageTarget },
    Copy { image: u64 },
    Reinsert { image: u64 },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Reply {
    pub boot: String,
    pub id: u64,
    pub result: Outcome,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Outcome {
    Rejected,
    StageFailed,
    Staged { queued: bool },
    CopyPath(String),
    Expired,
}
