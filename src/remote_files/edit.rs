//! Target-side edit operations for bounded workers. The caller must authorize
//! the current endpoint, boot and root token on every request. A Version is
//! a comparison value, never a capability or proof of a previous commit.
//! After an uncertain outcome, reauthorize and open again before any retry.
pub(crate) use crate::platform::workspace_files::edit::{open, save, Snapshot, Version};
