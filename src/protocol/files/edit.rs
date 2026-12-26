//! Negotiated JSON only. A preview or transfer receipt is never an edit baseline.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const CAPABILITY: &str = "files.edit.v1";
pub(crate) const SUPPORTED: bool = crate::platform::workspace_files::CAN_EDIT;
pub(crate) const LIMIT: usize = 64 * 1024;
pub(crate) const BLOCK: usize = 8192;

pub(crate) fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Step {
    Open {
        path: String,
    },
    Begin {
        path: String,
        version: String,
        size: usize,
        digest: [u8; 32],
    },
    Append {
        operation: u64,
        offset: usize,
        base64: String,
    },
    Commit {
        operation: u64,
    },
    Result {
        operation: u64,
        path: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Response {
    Document {
        path: String,
        version: String,
        base64: String,
        size: usize,
        digest: [u8; 32],
    },
    Accepted {
        operation: u64,
        offset: usize,
    },
    Saved {
        operation: u64,
        version: String,
        digest: [u8; 32],
    },
}
