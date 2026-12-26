//! Recovery bytes are never a save authorization. Only a fresh complete open
//! supplies a source and version. No remote token or source path is persisted.
use crate::platform::{private_draft, workspace_files::upload};
use crate::protocol::files::edit::digest;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) type Scope = [u8; 32];

pub(super) fn scope(endpoint: &str, title: &str) -> Scope {
    // A direct bridge has a per-process socket but a stable target/session.
    let launch = if super::is_remote_client_process() {
        std::env::var_os(crate::remote::REMOTE_PREFERENCES_ENV_VAR)
            .unwrap_or_else(|| super::client_socket_path().into_os_string())
    } else {
        super::client_socket_path().into_os_string()
    };
    let mut key = Vec::new();
    for part in [
        endpoint.as_bytes(),
        title.as_bytes(),
        launch.as_encoded_bytes(),
    ] {
        key.extend_from_slice(&(part.len() as u64).to_le_bytes());
        key.extend_from_slice(part);
    }
    digest(&key)
}

pub(super) fn root() -> PathBuf {
    crate::config::state_dir().join("document-drafts-v1")
}

fn prefix(scope: Scope) -> String {
    format!("{}-", URL_SAFE_NO_PAD.encode(scope))
}

fn checksum(metadata: &[u8], text: &[u8]) -> Scope {
    digest(&[metadata, text].concat())
}

pub(super) fn write(
    root: &Path,
    scope: Scope,
    baseline: Scope,
    encoding: u8,
    text: &str,
) -> io::Result<PathBuf> {
    let state = root.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(state)?;
    let parent = upload::identity(&upload::directory(state)?)?;
    match upload::create_directory(root, parent) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let dir = root.join(format!(
        "{}{:032x}-{:08x}",
        prefix(scope),
        stamp.as_nanos(),
        std::process::id()
    ));
    upload::create_directory(&dir, upload::identity(&upload::directory(root)?)?)?;
    private_draft::create(&dir, "content.txt", text.as_bytes())?;
    // Publish the receipt last. A partial snapshot is never imported.
    let mut record = baseline.to_vec();
    record.push(encoding);
    let hash = checksum(&record, text.as_bytes());
    record.extend_from_slice(&hash);
    private_draft::create(&dir, "receipt", &record)?;
    Ok(dir.join("content.txt"))
}

pub(super) fn recover(
    root: &Path,
    scope: Scope,
    baseline: Scope,
    limit: usize,
) -> Result<(u8, String), &'static str> {
    let prefix = prefix(scope);
    let missing = "No draft for this session and file";
    let invalid = "Draft unavailable or incomplete";
    let (_pin, entries) = upload::list(root).map_err(|_| missing)?;
    let mut latest = None;
    for (idx, entry) in entries.enumerate() {
        if idx >= 4096 {
            return Err("Too many drafts. Compare manually");
        }
        let name = entry.map_err(|_| invalid)?.file_name();
        if name.to_str().is_some_and(|n| n.starts_with(&prefix))
            && latest.as_ref().is_none_or(|last| &name > last)
        {
            latest = Some(name);
        }
    }
    let dir = root.join(latest.ok_or(missing)?);
    let read = |name, size: usize| {
        let mut bytes = Vec::new();
        private_draft::read(&dir, name)
            .and_then(|file| file.take(size as u64 + 1).read_to_end(&mut bytes))
            .map_err(|_| invalid)?;
        if bytes.len() > size {
            return Err(invalid);
        }
        Ok(bytes)
    };
    let receipt = read("receipt", 65)?;
    if receipt.len() != 65 || receipt[..32] != baseline {
        return Err("Draft conflict. Compare manually");
    }
    let bytes = read("content.txt", limit)?;
    if receipt[33..] != checksum(&receipt[..33], &bytes) {
        return Err(invalid);
    }
    Ok((receipt[32], String::from_utf8(bytes).map_err(|_| invalid)?))
}

// Preserve the supervisor's monotonically increasing generation across losses.
// Replacing it after each outage could accept a stale connection completion.
#[derive(Default)]
pub(super) struct Recovery {
    armed: bool,
}

impl Recovery {
    pub(super) fn armed(&self) -> bool {
        self.armed
    }

    pub(super) fn arm(
        &mut self,
        supervisors: &mut super::endpoint::EndpointSupervisors,
        generation: u64,
        now: std::time::Instant,
        dirty: bool,
    ) -> bool {
        if !dirty {
            return false;
        }
        if !self.armed {
            supervisors.add_local(super::client_socket_path(), Some(generation), now);
            self.armed = true;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::endpoint::{ClientEndpointId, EndpointSupervisors};

    #[test]
    fn document_disconnect_arms_existing_bridge_only_for_dirty_sessions() {
        let now = std::time::Instant::now();
        let id = ClientEndpointId::Local;
        let mut supervisors = EndpointSupervisors::new(&[], now);
        let mut recovery = Recovery::default();
        assert!(!recovery.arm(&mut supervisors, 1, now, false));
        assert!(!supervisors.disconnected(&id, 1, now));
        assert!(recovery.arm(&mut supervisors, 1, now, true));
        assert!(supervisors.disconnected(&id, 1, now));
        assert!(supervisors.retry_now(&id, now));
        assert!(recovery.arm(&mut supervisors, 2, now, true));
        assert!(!supervisors.disconnected(&id, 2, now));
        assert!(!recovery.arm(&mut supervisors, 1, now, false));
    }
}
