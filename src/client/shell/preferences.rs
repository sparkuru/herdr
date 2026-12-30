use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

mod migration;
pub(crate) use migration::SidebarMigration;

static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(1);

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct ClientRemoteCollapsedGroups {
    pub(super) profile_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) collapsed_groups: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct ClientChromePreferences {
    #[serde(default)]
    pub(super) sections: super::sections::Preferences,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(super) local_accents: std::collections::BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) activity_width: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) dock_width: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) ports_width: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) dock_visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sidebar_width: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sidebar_section_split: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sidebar_collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) agent_panel_sort: Option<crate::config::AgentPanelSortConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) collapsed_groups: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) remote_collapsed_groups: Vec<ClientRemoteCollapsedGroups>,
}

/// Only presentation fields belonging to this target can cross the workgroup boundary.
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkgroupSidebar {
    sidebar_width: Option<u16>,
    sidebar_section_split: Option<f32>,
    sidebar_collapsed: Option<bool>,
}

impl WorkgroupSidebar {
    pub(crate) fn read(target: &str, session: &str) -> std::io::Result<Option<Self>> {
        let path = path_for_remote_endpoint(target, session);
        let Some(preferences) = read_preferences::<ClientChromePreferences>(&path)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            sidebar_width: preferences.sidebar_width,
            sidebar_section_split: preferences.sidebar_section_split,
            sidebar_collapsed: preferences.sidebar_collapsed,
        }))
    }

    pub(crate) fn apply(self, target: &str, session: &str) -> std::io::Result<()> {
        self.merge_at(&path_for_remote_endpoint(target, session))
    }

    fn merge_at(self, path: &Path) -> std::io::Result<()> {
        if self
            .sidebar_section_split
            .is_some_and(|split| !(0.0..=1.0).contains(&split))
        {
            return Err(std::io::Error::other("invalid workgroup sidebar split"));
        }
        let _guard = lock(path)?;
        // Merge the three fields without dropping newer clients' preferences.
        let mut prefs = read_preferences::<serde_json::Map<String, serde_json::Value>>(path)?
            .unwrap_or_default();
        prefs.insert(
            "sidebar_width".into(),
            serde_json::json!(self.sidebar_width),
        );
        prefs.insert(
            "sidebar_section_split".into(),
            serde_json::json!(self.sidebar_section_split),
        );
        prefs.insert(
            "sidebar_collapsed".into(),
            serde_json::json!(self.sidebar_collapsed),
        );
        store_json(path, &prefs).map_err(std::io::Error::other)
    }
}

fn read_preferences<T: serde::de::DeserializeOwned>(path: &Path) -> std::io::Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(std::io::Error::other),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn path_for_local_endpoint(socket_path: &Path) -> PathBuf {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in socket_path.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    crate::config::state_dir()
        .join("client-shell")
        .join(format!("local-{hash:016x}.json"))
}

/// SSH preferences belong to the target/session, not its per-process bridge socket.
pub(super) fn path_for_remote_endpoint(target: &str, session: &str) -> PathBuf {
    use sha2::{Digest as _, Sha256};

    let mut hash = Sha256::new();
    for part in [target, session] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    crate::config::state_dir()
        .join("client-shell")
        .join(format!("remote-{:x}.json", hash.finalize()))
}

pub(super) fn load(path: &Path) -> Option<ClientChromePreferences> {
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

#[cfg(test)]
pub(super) fn store(path: &Path, preferences: ClientChromePreferences) -> Result<(), String> {
    store_json(path, &preferences)
}

fn store_json(path: &Path, preferences: &impl Serialize) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid client shell state path: {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("failed to create client shell state directory: {error}"))?;
    let content = serde_json::to_vec_pretty(preferences)
        .map_err(|error| format!("failed to encode client shell state: {error}"))?;
    let sequence = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
    let mut temp_name = path
        .file_name()
        .ok_or_else(|| format!("invalid client shell state path: {}", path.display()))?
        .to_os_string();
    temp_name.push(format!(".tmp-{}-{sequence}", std::process::id()));
    let temp_path = parent.join(temp_name);
    std::fs::write(&temp_path, content)
        .map_err(|error| format!("failed to write client shell state: {error}"))?;
    std::fs::rename(&temp_path, path).map_err(|error| {
        let _ = std::fs::remove_file(&temp_path);
        format!("failed to replace client shell state: {error}")
    })
}

// Lock a stable sibling: atomic replacement changes the preferences file's inode.
// All local sessions share this directory, so opposite moves cannot deadlock.
fn lock(path: &Path) -> std::io::Result<std::fs::File> {
    let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(".chrome.lock"))?;
    file.lock()?;
    Ok(file)
}

type Document = serde_json::Map<String, serde_json::Value>;

fn read_document(path: &Path) -> Result<(Document, ClientChromePreferences), String> {
    let document = read_preferences::<Document>(path)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let prefs = serde_json::from_value(serde_json::Value::Object(document.clone()))
        .map_err(|e| e.to_string())?;
    Ok((document, prefs))
}

// Retain unknown keys, including those inside sections. A missing optional
// field in the edited value explicitly clears a previously set preference.
fn patch(document: &mut Document, before: &Document, after: &Document) {
    for key in before.keys() {
        if !after.contains_key(key) {
            document.remove(key);
        }
    }
    for (key, value) in after {
        if before.get(key) == Some(value) {
            continue;
        }
        if let (Some(old), Some(new), Some(saved)) = (
            before.get(key).and_then(|v| v.as_object()),
            value.as_object(),
            document.get_mut(key).and_then(|v| v.as_object_mut()),
        ) {
            patch(saved, old, new);
        } else {
            document.insert(key.clone(), value.clone());
        }
    }
}

fn write_changes(
    path: &Path,
    mut document: Document,
    before: &ClientChromePreferences,
    after: &ClientChromePreferences,
) -> Result<(), String> {
    let encode =
        |prefs: &ClientChromePreferences| serde_json::to_value(prefs).map_err(|e| e.to_string());
    let (serde_json::Value::Object(old), serde_json::Value::Object(new)) =
        (encode(before)?, encode(after)?)
    else {
        return Err("Invalid client preferences".into());
    };
    if old != new {
        patch(&mut document, &old, &new);
        store_json(path, &document)?;
    }
    Ok(())
}

pub(super) fn save_edits(
    path: &Path,
    baseline: &ClientChromePreferences,
    mut edited: ClientChromePreferences,
) -> Result<ClientChromePreferences, String> {
    let _guard = lock(path).map_err(|e| e.to_string())?;
    let (document, latest) = read_document(path)?;
    // Clients may have loaded the same file before a takeover. Apply only
    // explicit additions/removals, never a stale copy of an entire hidden set.
    let mut before = baseline.clone();
    // These controls save concrete values even when the file omitted them.
    // Their startup defaults are not user edits.
    before
        .activity_width
        .get_or_insert(super::activity::MIN_WIDTH);
    before.dock_width.get_or_insert(super::DEFAULT_DOCK_WIDTH);
    before.ports_width.get_or_insert(super::DEFAULT_PORTS_WIDTH);
    before.dock_visible.get_or_insert(false);
    before.local_accents = latest.local_accents;
    before.sections.hidden = latest.sections.hidden;
    edited.local_accents.clone_from(&before.local_accents);
    let changes = std::mem::replace(&mut edited.sections.hidden, before.sections.hidden.clone());
    let original = &baseline.sections.hidden;
    for (endpoint, sets) in original {
        if let Some(saved) = edited.sections.hidden.get_mut(endpoint) {
            for (i, old) in sets.iter().enumerate() {
                saved[i].retain(|id| {
                    !old.contains(id)
                        || changes.get(endpoint).is_some_and(|new| new[i].contains(id))
                });
            }
        }
    }
    for (endpoint, sets) in changes {
        let saved = edited.sections.hidden.entry(endpoint.clone()).or_default();
        for (i, new) in sets.into_iter().enumerate() {
            saved[i].extend(new.into_iter().filter(|id| {
                !original
                    .get(&endpoint)
                    .is_some_and(|old| old[i].contains(id))
            }));
        }
    }
    edited
        .sections
        .hidden
        .retain(|_, sets| sets.iter().any(|s| !s.is_empty()));
    write_changes(path, document, &before, &edited)?;
    Ok(edited)
}

impl super::ClientShellState {
    // Run on the existing catalog worker. Coalesce notifications, not stale
    // snapshots: a local edit may have committed before the next UI tick.
    pub(in crate::client) fn sidebar_watcher(
        &self,
        changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> impl FnMut() + Send + 'static {
        let path = self.config.preferences_path.clone();
        let mut previous = None;
        move || {
            let Some(path) = &path else { return };
            let Ok(metadata) = std::fs::metadata(path) else {
                return;
            };
            let current = (metadata.modified().ok(), metadata.len());
            if previous != Some(current) {
                previous = Some(current);
                changed.store(true, Ordering::Release);
            }
        }
    }

    pub(in crate::client) fn reload_sidebar(&mut self) -> bool {
        let Some(saved) = self.config.preferences_path.as_deref().and_then(load) else {
            return false;
        };
        self.apply_sidebar_preferences(saved)
    }

    fn apply_sidebar_preferences(&mut self, saved: ClientChromePreferences) -> bool {
        let baseline = &mut self.config.preferences;
        if saved.sections.hidden == baseline.sections.hidden
            && saved.local_accents == baseline.local_accents
        {
            return false;
        }
        baseline.local_accents = saved.local_accents;
        baseline.sections.hidden = saved.sections.hidden;
        self.sections
            .prefs
            .hidden
            .clone_from(&baseline.sections.hidden);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_paths_are_stable_and_distinct() {
        let first = path_for_local_endpoint(Path::new("/run/herdr/one.sock"));
        let again = path_for_local_endpoint(Path::new("/run/herdr/one.sock"));
        let second = path_for_local_endpoint(Path::new("/run/herdr/two.sock"));
        assert_eq!(first, again);
        assert_ne!(first, second);
    }

    #[test]
    fn remote_preferences_distinguish_targets_sessions_and_component_boundaries() {
        let original = path_for_remote_endpoint("dev@build", "agents");
        assert_eq!(original, path_for_remote_endpoint("dev@build", "agents"));
        assert_ne!(original, path_for_remote_endpoint("other@build", "agents"));
        assert_ne!(original, path_for_remote_endpoint("dev@build", "other"));
        assert_ne!(
            path_for_remote_endpoint("ab", "c"),
            path_for_remote_endpoint("a", "bc")
        );
        assert_ne!(
            original,
            path_for_local_endpoint(Path::new("dev@build/agents"))
        );
    }

    #[test]
    fn legacy_preferences_default_remote_collapses() {
        let preferences: ClientChromePreferences =
            serde_json::from_str(r#"{"collapsed_groups":["/repo"]}"#)
                .expect("legacy client chrome preferences");

        assert_eq!(preferences.collapsed_groups, ["/repo"]);
        assert!(preferences.remote_collapsed_groups.is_empty());
    }

    #[test]
    fn workgroup_sidebar_preserves_unrelated_settings_and_invalid_files() {
        let path = std::env::temp_dir().join(format!(
            "herdr-sidebar-{}.json",
            crate::client::endpoint::ProfileId::generate()
        ));
        let sidebar = WorkgroupSidebar {
            sidebar_width: Some(42),
            sidebar_section_split: None,
            sidebar_collapsed: Some(false),
        };
        std::fs::write(
            &path,
            br#"{"dock_visible":true,"future_setting":3,"sidebar_width":29}"#,
        )
        .unwrap();
        sidebar.merge_at(&path).unwrap();
        let prefs: serde_json::Value = read_preferences(&path).unwrap().unwrap();
        assert_eq!(prefs["sidebar_width"], 42);
        assert_eq!(prefs["future_setting"], 3);
        assert_eq!(prefs["dock_visible"], true);
        std::fs::write(&path, b"{").unwrap();
        assert!(sidebar.merge_at(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn concurrent_stores_leave_complete_preferences() {
        let path = std::env::temp_dir().join(format!(
            "herdr-shell-concurrent-preferences-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let writers = (20..28)
            .map(|width| {
                let path = path.clone();
                std::thread::spawn(move || {
                    store(
                        &path,
                        ClientChromePreferences {
                            sidebar_width: Some(width),
                            ..ClientChromePreferences::default()
                        },
                    )
                })
            })
            .collect::<Vec<_>>();
        for writer in writers {
            writer.join().expect("preference writer").expect("store");
        }
        assert!(load(&path)
            .and_then(|saved| saved.sidebar_width)
            .is_some_and(|width| (20..28).contains(&width)));
        std::fs::remove_file(path).expect("remove preferences");
    }

    #[test]
    fn repeated_store_replaces_existing_preferences() {
        let path = std::env::temp_dir().join(format!(
            "herdr-shell-preferences-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        store(
            &path,
            ClientChromePreferences {
                sidebar_width: Some(24),
                ..ClientChromePreferences::default()
            },
        )
        .expect("first preference store");
        store(
            &path,
            ClientChromePreferences {
                sidebar_width: Some(32),
                ..ClientChromePreferences::default()
            },
        )
        .expect("replacement preference store");
        assert_eq!(load(&path).and_then(|saved| saved.sidebar_width), Some(32));
        std::fs::remove_file(path).expect("remove preferences");
    }
}
