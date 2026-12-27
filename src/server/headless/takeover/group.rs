//! A single reservation covers the complete selection. Only the two event
//! loops touch their live layouts. Standbys cannot claim individually.
use super::*;
use crate::api::schema::GroupTakeoverParams;
use crate::layout::PaneId;
use crate::persist::{LayoutSnapshot, TabSnapshot};
use crate::workspace::{Tab, Workspace};

mod destination;
mod export;

#[derive(Serialize, Deserialize)]
struct GroupRequest {
    boot: String,
    transaction: String,
    target: String,
    params: GroupTakeoverParams,
}

#[derive(Serialize, Deserialize)]
struct GroupOffer {
    name: Option<String>,
    identity_cwd: Option<PathBuf>,
    active: usize,
    // The tree refers to source slots. Pane metadata travels exactly once
    // alongside its authenticated supervisor in members.
    tabs: Vec<TabSnapshot>,
    members: Vec<Offer>,
}

#[derive(Serialize, Deserialize)]
struct Ready {
    workspace: String,
    connections: Vec<u64>,
    manifest: HandoffManifest,
}

fn fault(point: &str, code: i32) {
    if cfg!(debug_assertions)
        && std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok(point)
    {
        std::process::exit(code);
    }
}
