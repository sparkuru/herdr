//! Local, per-user SSH forwarding manager. Its protocol is private to this
//! process family and deliberately independent of the Herdr server protocol.
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[cfg(any(unix, windows))]
mod client;
#[cfg(any(unix, windows))]
mod server;
#[cfg(any(unix, windows))]
mod store;
#[cfg(any(unix, windows))]
mod transport;
#[cfg(any(unix, windows))]
mod wire;

// Offline revisions and live-manager revisions occupy separate namespaces.
// This keeps a previously displayed live action stale after manager restart,
// while allowing a stopped rule read before startup to be started once.
#[cfg(any(unix, windows))]
fn revision_token(id: u64, saved: u64, instance: Option<u64>) -> u64 {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"herdr-ports-revision-v1");
    hash.update(id.to_be_bytes());
    hash.update(saved.to_be_bytes());
    hash.update(instance.unwrap_or(0).to_be_bytes());
    let digest = hash.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    let value = u64::from_be_bytes(bytes) & 0x3fff_ffff_ffff_ffff;
    if instance.is_some() {
        value | 0x8000_0000_0000_0000
    } else {
        value.max(1)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Rule {
    pub(crate) id: u64,
    pub(crate) revision: u64,
    pub(crate) target: String,
    pub(crate) local: u16,
    pub(crate) remote: u16,
    pub(crate) temporary: bool,
    pub(crate) needs_identity: bool,
    pub(crate) listening: bool,
    pub(crate) connections: usize,
    pub(crate) error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Spec {
    pub(crate) target: String,
    pub(crate) local: u16,
    pub(crate) remote: u16,
    pub(crate) identity: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) enum Action {
    Add(Spec),
    Edit(u64, u64, Spec),
    Start(u64, u64, Option<PathBuf>),
    Restart(u64, u64, Option<PathBuf>),
    Stop(u64, u64),
    Remove(u64, u64),
    Keep(u64, u64),
}

/// A temporary rule belongs to this connection until it is kept or closed.
#[cfg(any(unix, windows))]
#[derive(Clone)]
pub(crate) struct Lease {
    connection: std::sync::Arc<std::sync::Mutex<client::Connection>>,
}

pub(crate) fn list() -> io::Result<Vec<Rule>> {
    #[cfg(any(unix, windows))]
    {
        client::list()
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(unsupported())
    }
}

pub(crate) fn apply(action: Action) -> io::Result<Vec<Rule>> {
    #[cfg(any(unix, windows))]
    {
        client::apply(action)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = action;
        Err(unsupported())
    }
}

#[cfg(any(unix, windows))]
impl Lease {
    pub(crate) fn connect() -> io::Result<Self> {
        client::lease()
    }

    pub(crate) fn add(&mut self, spec: Spec) -> io::Result<Rule> {
        client::lease_add(self, spec)
    }

    pub(crate) fn list(&mut self) -> io::Result<Vec<Rule>> {
        client::lease_list(self)
    }

    pub(crate) fn stop(&mut self, id: u64, revision: u64) -> io::Result<()> {
        client::lease_stop(self, id, revision)
    }
}

#[cfg(not(any(unix, windows)))]
fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Ports is unavailable on this platform",
    )
}

pub(crate) fn serve() -> io::Result<()> {
    #[cfg(any(unix, windows))]
    {
        server::run()
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(unsupported())
    }
}

#[cfg(all(test, windows))]
mod windows_tests;
