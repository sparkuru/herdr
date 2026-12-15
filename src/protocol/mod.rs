//! Shared wire protocol and presentation encoding code.

pub mod endpoint;
pub(crate) mod files;
pub(crate) mod image_receipt;
pub(crate) mod render_ansi;
pub(crate) mod surface_delta;
pub(crate) mod surface_reuse;
pub(crate) mod surface_scroll;
pub(crate) mod terminal_host;
mod wire;

pub use wire::*;
