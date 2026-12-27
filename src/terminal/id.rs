use std::borrow::Borrow;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicU64, Ordering};

/// Opaque identity for a server-owned terminal.
///
/// During the pane-backed transition this is stored one-to-one beside panes,
/// but callers must not derive it from a pane id or layout position.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct TerminalId(String);

static NEXT_TERMINAL_ID: AtomicU64 = AtomicU64::new(1);

impl TerminalId {
    pub fn alloc() -> Self {
        // The process counter guarantees local uniqueness. Independent random
        // seeds separate servers, including simultaneous starts and PID reuse.
        let counter = NEXT_TERMINAL_ID.fetch_add(1, Ordering::Relaxed);
        let a = RandomState::new().hash_one((std::process::id(), counter));
        let b = RandomState::new().hash_one((a, counter));
        Self(format!("term_{a:016x}{b:016x}{counter:016x}"))
    }

    /// Display only. Resolve collisions against the source before acting.
    pub(crate) fn short(id: &str) -> &str {
        id.strip_prefix("term_")
            .and_then(|suffix| suffix.get(..8))
            .unwrap_or(id)
    }

    pub(crate) fn valid(&self) -> bool {
        Self::valid_str(&self.0)
    }

    pub(crate) fn valid_str(id: &str) -> bool {
        id.strip_prefix("term_").is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix.len() <= 48
                && suffix.bytes().all(|b| b.is_ascii_hexdigit())
        })
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TerminalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Borrow<str> for TerminalId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn terminal_ids_support_borrowed_lookup_without_changing_identity() {
        let id = TerminalId::alloc();
        let serialized = serde_json::to_string(&id).unwrap();
        let restored: TerminalId = serde_json::from_str(&serialized).unwrap();
        let mut terminals = HashMap::from([(id.clone(), 1)]);

        assert_eq!(terminals.get(restored.as_str()), Some(&1));
        assert_eq!(terminals.get("missing-terminal"), None);
        *terminals.get_mut(restored.as_str()).unwrap() = 2;
        assert_eq!(terminals.remove(id.as_str()), Some(2));
        assert!(terminals.is_empty());
    }
}
