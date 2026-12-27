//! Local presentation follows a confirmed move. Public pane IDs are scoped to
//! a session and may change even when the terminal and its PTY survive.
use super::super::sections::{AGENTS, SPACES};
use super::super::{space_colors, ClientEndpointId};
use super::{lock, path_for_local_endpoint, read_document, write_changes, ClientChromePreferences};
use crate::api::schema::PaneInfo;
use crate::session;
use crate::terminal::TerminalId;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

const LOCAL: ClientEndpointId = ClientEndpointId::Local;

pub(crate) struct SidebarMigration {
    from: PathBuf,
    to: PathBuf,
    before: ClientChromePreferences,
    workspace: Option<String>,
    members: HashMap<String, String>,
}

fn path(name: &str) -> Result<PathBuf, String> {
    let name = session::parse_target_name(name)?;
    Ok(path_for_local_endpoint(&session::client_socket_path_for(
        name.as_deref(),
    )))
}

impl SidebarMigration {
    pub(crate) fn capture(
        from: &str,
        to: &str,
        workspace: Option<&str>,
        selected: &[PaneInfo],
    ) -> Result<Self, String> {
        Self::capture_at(path(from)?, path(to)?, workspace, selected)
    }

    fn capture_at(
        from: PathBuf,
        to: PathBuf,
        workspace: Option<&str>,
        selected: &[PaneInfo],
    ) -> Result<Self, String> {
        if from == to {
            return Err("Ambiguous client preference paths".into());
        }
        let mut members = HashMap::new();
        let mut ids = HashSet::new();
        for pane in selected {
            if !TerminalId::valid_str(&pane.terminal_id)
                || !ids.insert(&pane.pane_id)
                || workspace.is_some_and(|id| id != pane.workspace_id)
                || members
                    .insert(pane.terminal_id.clone(), pane.pane_id.clone())
                    .is_some()
            {
                return Err("Ambiguous source terminal identity".into());
            }
        }
        let (_, before) = read_document(&to)?;
        Ok(Self {
            from,
            to,
            before,
            workspace: workspace.map(str::to_owned),
            members,
        })
    }

    pub(crate) fn finish(self, receipt: &PaneInfo, panes: &[PaneInfo]) -> Result<(), String> {
        let target = &receipt.workspace_id;
        let mut mapped = HashMap::new();
        let mut ids = HashSet::new();
        for pane in panes {
            if !self.members.contains_key(&pane.terminal_id) {
                continue;
            }
            if pane.workspace_id != *target
                || !ids.insert(&pane.pane_id)
                || mapped.insert(&pane.terminal_id, &pane.pane_id).is_some()
            {
                return Err("Moved terminal binding changed".into());
            }
        }
        if mapped.len() != self.members.len()
            || mapped.get(&receipt.terminal_id).copied() != Some(&receipt.pane_id)
        {
            return Err("Cannot confirm the moved sidebar entries".into());
        }

        let _guard = lock(&self.to).map_err(|e| e.to_string())?;
        let (source_doc, source) = read_document(&self.from)?;
        let (target_doc, destination) = read_document(&self.to)?;
        let mut remaining = source.clone();
        let mut updated = destination.clone();
        let mut move_hidden = |section, old: &str, new: &str| {
            // A target user may have already changed the newly visible entry.
            if destination.sections.hidden(&LOCAL, section, new)
                == self.before.sections.hidden(&LOCAL, section, new)
            {
                let hidden = source.sections.hidden(&LOCAL, section, old);
                updated.sections.set_hidden(&LOCAL, section, new, hidden);
            }
            remaining.sections.set_hidden(&LOCAL, section, old, false);
        };
        for (terminal, new) in mapped {
            move_hidden(AGENTS, &self.members[terminal], new);
        }
        if let Some(old) = &self.workspace {
            move_hidden(SPACES, old, target);
            let accent = remaining
                .local_accents
                .remove(old)
                .unwrap_or_else(|| space_colors::accent_index(&LOCAL, old));
            updated.local_accents.insert(target.clone(), accent);
        }
        // Publish first. A write failure must never discard the only copy.
        write_changes(&self.to, target_doc, &destination, &updated)?;
        write_changes(&self.from, source_doc, &source, &remaining)
    }
}

type PaneIds = BTreeMap<String, String>;

fn remap(
    prefs: &mut super::super::sections::Preferences,
    endpoint: &ClientEndpointId,
    ids: &PaneIds,
) -> bool {
    let mut changed = false;
    for (old, new) in ids {
        if old != new && prefs.hidden(endpoint, AGENTS, old) {
            prefs.set_hidden(endpoint, AGENTS, old, false);
            prefs.set_hidden(endpoint, AGENTS, new, true);
            changed = true;
        }
    }
    changed
}

// Serialize with ordinary preference edits. A second client may already have
// unhidden the source, or explicitly hidden another pane in the same tab.
fn relocate_at(
    path: &std::path::Path,
    endpoint: &ClientEndpointId,
    ids: &PaneIds,
) -> Result<ClientChromePreferences, String> {
    let _guard = lock(path).map_err(|e| e.to_string())?;
    let (document, before) = read_document(path)?;
    let mut after = before.clone();
    if remap(&mut after.sections, endpoint, ids) {
        write_changes(path, document, &before, &after)?;
    }
    Ok(after)
}

impl SidebarMigration {
    pub(crate) fn relocated(profile: Option<String>, ids: &PaneIds) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        let endpoint = match profile {
            Some(id) => ClientEndpointId::Ssh(crate::client::endpoint::ProfileId::parse(id)?),
            None => LOCAL,
        };
        let socket = crate::server::socket_paths::client_socket_path();
        relocate_at(&path_for_local_endpoint(&socket), &endpoint, ids).map(|_| ())
    }
}

impl super::super::ClientShellState {
    pub(in crate::client::shell) fn relocate_hidden_agents(
        &mut self,
        endpoint: &ClientEndpointId,
        ids: &PaneIds,
    ) -> bool {
        if ids.is_empty() {
            return false;
        }
        if let Some(path) = self.config.preferences_path.as_deref() {
            match relocate_at(path, endpoint, ids) {
                Ok(saved) => return self.apply_sidebar_preferences(saved),
                Err(error) => {
                    self.set_endpoint_error(format!(
                        "Moved, but couldn't save hidden agents: {error}"
                    ));
                    remap(&mut self.sections.prefs, endpoint, ids);
                    return true;
                }
            }
        }
        remap(&mut self.sections.prefs, endpoint, ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::shell::{ClientShellConfig, ClientShellInput, ClientShellState};
    use crate::config::Config;
    use serde_json::json;
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn pane(workspace: &str, number: usize, terminal: &str) -> PaneInfo {
        serde_json::from_value(json!({
            "pane_id": format!("{workspace}:p{number}"),
            "workspace_id": workspace, "tab_id": format!("{workspace}:t1"),
            "terminal_id": terminal, "focused": false, "agent_status": "idle", "revision": 1
        }))
        .unwrap()
    }

    fn shell(path: &std::path::Path) -> ClientShellState {
        ClientShellState::new(
            ClientShellConfig::from_config(&Config::default())
                .with_preferences_path(path.to_owned()),
        )
    }

    #[test]
    fn relocation_merges_with_open_clients_and_preserves_other_endpoints() {
        let dir = std::env::temp_dir().join(TerminalId::alloc().to_string());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("client.json");
        let mut open = shell(&path);
        let mut other = shell(&path);
        let ssh = ClientEndpointId::Ssh(crate::client::endpoint::ProfileId::generate());
        for endpoint in [&LOCAL, &ssh] {
            other
                .sections
                .prefs
                .set_hidden(endpoint, AGENTS, "w1:p2", true);
        }
        other.sections.prefs.set_hidden(&LOCAL, SPACES, "w1", true);
        other.persist_chrome_preferences(&mut ClientShellInput::default());
        let ids = BTreeMap::from([
            ("w1:p1".into(), "w2:p5".into()),
            ("w1:p2".into(), "w2:p3".into()),
        ]);
        // The CLI has no shell. The target client picks up its atomic edit.
        relocate_at(&path, &LOCAL, &ids).unwrap();
        assert!(open.reload_sidebar());
        assert!(open.sections.prefs.hidden(&LOCAL, AGENTS, "w2:p3"));
        assert!(!open.sections.prefs.hidden(&LOCAL, AGENTS, "w1:p2"));
        assert!(open.sections.prefs.visible_agent(&LOCAL, "w2", "w2:p5"));
        assert!(open.sections.prefs.hidden(&LOCAL, SPACES, "w1"));
        assert!(open.sections.prefs.hidden(&ssh, AGENTS, "w1:p2"));
        // A stale client moving the corresponding remote tab cannot undo it.
        assert!(other.relocate_hidden_agents(&ssh, &ids));
        let saved = shell(&path);
        for endpoint in [&LOCAL, &ssh] {
            assert!(saved.sections.prefs.hidden(endpoint, AGENTS, "w2:p3"));
            assert!(!saved.sections.prefs.hidden(endpoint, AGENTS, "w1:p2"));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn moved_workspace_recolors_open_client_and_merges_stale_edits() {
        let dir = std::env::temp_dir().join(TerminalId::alloc().to_string());
        fs::create_dir(&dir).unwrap();
        let from = dir.join("a.json");
        let to = dir.join("b.json");
        fs::write(
            &from,
            br#"{"sections":{"hidden":{"local":[["w1"],["w1:p1"]]}}}"#,
        )
        .unwrap();
        fs::write(
            &to,
            br#"{"future":1,"sections":{"hidden":{"local":[[],["w2:p1"]]}}}"#,
        )
        .unwrap();
        let mut open = shell(&to);
        let mut stale = shell(&to);
        let flag = Arc::new(AtomicBool::new(false));
        let mut check = open.sidebar_watcher(flag.clone());
        check();
        flag.store(false, Ordering::Release);
        let original = [pane("w1", 1, "term_ab"), pane("w1", 2, "term_abc")];
        let plan =
            SidebarMigration::capture_at(from.clone(), to.clone(), Some("w1"), &original).unwrap();
        let current = [
            pane("w1", 1, "term_f"),
            pane("w2", 1, "term_abc"),
            pane("w2", 2, "term_ab"),
        ];
        plan.finish(&current[1], &current).unwrap();
        check();
        assert!(flag.load(Ordering::Acquire));
        assert!(open.reload_sidebar());
        assert_eq!(
            open.config.space_accent(&LOCAL, "w2"),
            space_colors::accent_index(&LOCAL, "w1")
        );
        assert!(open.sections.prefs.hidden(&LOCAL, SPACES, "w2"));
        assert!(open.sections.prefs.hidden(&LOCAL, AGENTS, "w2:p2"));
        assert!(!open.sections.prefs.hidden(&LOCAL, AGENTS, "w2:p1"));
        assert!(!open.sections.prefs.hidden(&LOCAL, AGENTS, "w1:p1"));
        assert!(shell(&from).sections.prefs.hidden.is_empty());

        stale.dock_visible = true;
        stale
            .sections
            .prefs
            .set_hidden(&LOCAL, AGENTS, "w1:p1", true);
        stale.persist_chrome_preferences(&mut ClientShellInput::default());
        open.sections.prefs.set_hidden(&LOCAL, SPACES, "w2", false);
        open.persist_chrome_preferences(&mut ClientShellInput::default());
        let (doc, saved) = read_document(&to).unwrap();
        assert_eq!(doc["future"], 1);
        assert_eq!(saved.dock_visible, Some(true));
        assert!(saved.sections.visible_agent(&LOCAL, "w2", "w2:p1"));
        assert!(!saved.sections.visible_agent(&LOCAL, "w2", "w2:p2"));
        assert!(saved.sections.hidden(&LOCAL, AGENTS, "w1:p1"));
        assert_eq!(
            saved.local_accents["w2"],
            space_colors::accent_index(&LOCAL, "w1")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tab_or_single_pane_moves_only_confirmed_agent_choices() {
        let dir = std::env::temp_dir().join(TerminalId::alloc().to_string());
        fs::create_dir(&dir).unwrap();
        let from = dir.join("a.json");
        let to = dir.join("b.json");
        let original = [pane("w1", 1, "term_a"), pane("w1", 2, "term_b")];
        let current = [pane("w1", 4, "term_b"), pane("w1", 5, "term_a")];
        let capture = |selected: &[PaneInfo]| {
            SidebarMigration::capture_at(from.clone(), to.clone(), None, selected).unwrap()
        };
        let source = br#"{"sections":{"hidden":{"local":[["w1"],["w1:p1"]]}}}"#;
        fs::write(&from, source).unwrap();
        fs::write(&to, br#"{"local_accents":{"w1":77}}"#).unwrap();
        assert!(capture(&original)
            .finish(&current[0], &current[..1])
            .is_err());
        assert_eq!(fs::read(&from).unwrap(), source);
        assert!(shell(&to).sections.prefs.hidden.is_empty());
        let plan = capture(&original);
        let mut user = shell(&to);
        user.sections
            .prefs
            .set_hidden(&LOCAL, AGENTS, "w1:p4", true);
        user.persist_chrome_preferences(&mut ClientShellInput::default());
        plan.finish(&current[1], &current).unwrap();
        let target = shell(&to);
        assert_eq!(target.config.space_accent(&LOCAL, "w1"), 77);
        assert!(!target.sections.prefs.hidden(&LOCAL, SPACES, "w1"));
        assert!(target.sections.prefs.hidden(&LOCAL, AGENTS, "w1:p4"));
        assert!(target.sections.prefs.hidden(&LOCAL, AGENTS, "w1:p5"));
        assert!(shell(&from).sections.prefs.hidden(&LOCAL, SPACES, "w1"));

        let back =
            SidebarMigration::capture_at(to.clone(), from.clone(), None, &current[1..]).unwrap();
        back.finish(&original[0], &original).unwrap();
        assert!(shell(&from).sections.prefs.hidden(&LOCAL, AGENTS, "w1:p1"));
        assert!(shell(&to).sections.prefs.hidden(&LOCAL, AGENTS, "w1:p4"));
        assert!(!shell(&to).sections.prefs.hidden(&LOCAL, AGENTS, "w1:p5"));
        fs::remove_dir_all(dir).unwrap();
    }
}
