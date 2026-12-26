//! Only files created by this attachment are retained and later removed.
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default, Clone)]
pub(super) struct Staging(Arc<Mutex<HashMap<u64, Entry>>>);

pub(super) struct Entry {
    pub(super) path: PathBuf,
    size: u64,
    token: u64,
    expires: Instant,
    pub(super) original: Option<std::fs::File>,
}

impl Entry {
    fn owned(&self) -> bool {
        self.original.as_ref().is_some_and(|file| {
            crate::platform::workspace_files::same_staged_file(file, &self.path)
        })
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        crate::platform::workspace_files::remove_stage(&self.path, self.original.take());
    }
}

impl Staging {
    pub(super) fn reserve(
        &self,
        token: u64,
        operation: u64,
        name: &str,
        size: u64,
    ) -> io::Result<Entry> {
        if !crate::remote_files::valid(name) || name.contains('/') || name.len() > 255 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let entries = self
            .0
            .lock()
            .map_err(|_| io::Error::other("Staging unavailable"))?;
        if entries.len() >= 64
            || size > 256 * 1024 * 1024 - entries.values().map(|v| v.size).sum::<u64>()
        {
            return Err(io::Error::other("Staging limit reached"));
        }
        drop(entries);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "herdr-drop-{}-{stamp}-{operation}",
            std::process::id()
        ));
        crate::platform::workspace_files::staging_directory(&dir)?;
        Ok(Entry {
            path: dir.join(name),
            token,
            size,
            original: None,
            expires: Instant::now(),
        })
    }

    pub(super) fn retain(&self, operation: u64, mut entry: Entry) -> io::Result<String> {
        let path = entry
            .path
            .to_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or(io::ErrorKind::InvalidData)?
            .to_owned();
        let expires = Instant::now() + Duration::from_secs(3600);
        entry.expires = expires;
        self.0
            .lock()
            .map_err(|_| io::Error::other("Staging unavailable"))?
            .insert(operation, entry);
        let weak = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            tokio::time::sleep_until(expires.into()).await;
            if let Some(files) = weak.upgrade() {
                tokio::task::spawn_blocking(move || {
                    if let Ok(mut entries) = files.lock() {
                        let expired = entries.remove(&operation);
                        drop(entries);
                        drop(expired);
                    }
                });
            }
        });
        Ok(path)
    }

    pub(super) fn paths(&self, token: u64, operations: &[u64]) -> Result<Vec<String>, String> {
        if operations.is_empty() || operations.len() > 16 {
            return Err("Invalid staging selection".into());
        }
        let entries = self.0.try_lock().map_err(|_| "Staging busy")?;
        operations
            .iter()
            .map(|op| {
                let entry = entries
                    .get(op)
                    .filter(|e| e.token == token && e.expires > Instant::now())
                    .ok_or("Staged file expired or target changed")?;
                if !entry.owned()
                    || !entry
                        .path
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == entry.size)
                {
                    return Err("Staged file unavailable".into());
                }
                Ok(entry.path.to_string_lossy().into_owned())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_files_stage_cleanup_after_cancel_and_commit() {
        use crate::platform::workspace_files::{PendingFile, CAN_RECEIVE};
        if !CAN_RECEIVE {
            return;
        }
        let staging = Staging::default();
        for publish in [false, true] {
            let mut entry = staging.reserve(12, 4, "demo", 0).unwrap();
            let dir = entry.path.parent().unwrap().to_owned();
            let pending = PendingFile::create(&dir, std::path::Path::new("demo")).unwrap();
            entry.original = Some(pending.file.try_clone().unwrap());
            if publish {
                pending.commit().unwrap();
                assert!(entry.owned());
            } else {
                drop(pending);
            }
            drop(entry);
            assert!(!dir.exists());
        }
    }

    #[test]
    fn workspace_files_stage_preserves_replaced_empty_directory() {
        if !crate::platform::workspace_files::CAN_RECEIVE {
            return;
        }
        let entry = Staging::default().reserve(12, 4, "demo", 0).unwrap();
        let dir = entry.path.parent().unwrap().to_owned();
        let moved = dir.with_extension("moved");
        std::fs::rename(&dir, &moved).unwrap();
        std::fs::create_dir(&dir).unwrap();
        drop(entry);
        assert!(dir.is_dir());
        std::fs::remove_dir(dir).unwrap();
        std::fs::remove_dir(moved).unwrap();
    }

    #[tokio::test]
    async fn workspace_files_stage_retention_begins_at_commit_and_preserves_replacements() {
        if !crate::platform::workspace_files::CAN_RECEIVE {
            return;
        }
        let files = Staging::default();
        let mut entry = files.reserve(12, 4, "demo", 1).unwrap();
        let path = entry.path.clone();
        std::fs::write(&path, b"x").unwrap();
        entry.original = Some(std::fs::File::open(&path).unwrap());
        entry.expires = Instant::now();
        files.retain(4, entry).unwrap();
        assert_eq!(files.paths(12, &[4]).unwrap(), [path.to_string_lossy()]);
        assert!(files.paths(13, &[4]).is_err());
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"y").unwrap();
        assert!(files.paths(12, &[4]).is_err());
        drop(files);
        assert_eq!(std::fs::read(&path).unwrap(), b"y");
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
    }
}
