//! Independent note storage under the server session data directory.
//! Requests are serialized; a mutation is reported only after atomic replacement.
use crate::protocol::files::notes::{Command, Note, Reply, Scope, Trash, MAX_TEXT};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

const GLOBAL_KEY: &str = "global";
const STORE_FILE: &str = "notes.json";
const REPLY_MARGIN: usize = 1024;

static LOCK: Mutex<()> = Mutex::new(());
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub(super) struct Live {
    workspaces: BTreeMap<String, String>,
    tabs: BTreeMap<String, String>,
    active: BTreeSet<String>,
}

impl Live {
    pub(super) fn with_global() -> Self {
        let mut live = Self::default();
        live.active.insert(GLOBAL_KEY.into());
        live
    }

    pub(super) fn add_workspace(&mut self, public_id: &str, state_key: &str) {
        if public_id.is_empty() || state_key.is_empty() {
            return;
        }
        self.workspaces
            .insert(public_id.to_owned(), state_key.to_owned());
        self.active.insert(state_key.to_owned());
    }

    pub(super) fn add_tab(&mut self, state_key: &str, number: usize, public_id: &str) {
        if public_id.is_empty() || state_key.is_empty() {
            return;
        }
        let key = tab_key(state_key, number);
        self.tabs.insert(public_id.to_owned(), key.clone());
        self.active.insert(key);
    }

    fn resolve(&self, scope: &Scope) -> Result<String, String> {
        match scope {
            Scope::Global => Ok(GLOBAL_KEY.into()),
            Scope::Workspace(id) => self
                .workspaces
                .get(id)
                .cloned()
                .ok_or_else(|| "Workspace note target unavailable".into()),
            Scope::Tab(id) => self
                .tabs
                .get(id)
                .cloned()
                .ok_or_else(|| "Tab note target unavailable".into()),
        }
    }
}

pub(super) fn tab_key(state_key: &str, number: usize) -> String {
    format!("{state_key}:{number}")
}

pub(super) fn valid_insert_text(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_TEXT
        && !text
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Database {
    #[serde(default)]
    notes: BTreeMap<String, Note>,
    #[serde(default)]
    trash: Vec<Trash>,
    #[serde(default)]
    next_id: u64,
}

pub(super) fn handle(
    root: &Path,
    command: Command,
    live: &Live,
    now: u64,
) -> Result<Reply, String> {
    let _guard = LOCK.lock().map_err(|_| "Notes unavailable".to_string())?;
    let mut db = load(root)?;
    let before = db.clone();
    reconcile(&mut db, live, now);
    let result = apply(&mut db, command, live, now);
    let changed = db != before;
    if let Ok(reply) = &result {
        let size = serde_json::to_vec(&reply)
            .map_err(|_| "Notes unavailable".to_string())?
            .len();
        if size > crate::protocol::files::LIMIT.saturating_sub(REPLY_MARGIN) {
            return Err("Result too large".into());
        }
    }
    if changed {
        persist(root, &db)?;
    }
    result
}

fn current(db: &Database, key: &str, scope: &Scope) -> Note {
    match db.notes.get(key) {
        Some(note) => Note {
            scope: scope.clone(),
            key: key.to_owned(),
            version: note.version,
            text: note.text.clone(),
        },
        None => Note {
            scope: scope.clone(),
            key: key.to_owned(),
            version: 0,
            text: String::new(),
        },
    }
}

fn next_version(version: u64) -> Result<u64, String> {
    version
        .checked_add(1)
        .ok_or_else(|| "Note version unavailable".into())
}

fn next_trash_id(db: &mut Database) -> String {
    db.next_id = db.next_id.saturating_add(1).max(1);
    format!("{:x}", db.next_id)
}

fn reconcile(db: &mut Database, live: &Live, now: u64) {
    let orphaned = db
        .notes
        .keys()
        .filter(|key| !live.active.contains(*key))
        .cloned()
        .collect::<Vec<_>>();
    for key in orphaned {
        let Some(note) = db.notes.remove(&key) else {
            continue;
        };
        if note.text.is_empty() {
            continue;
        }
        let id = next_trash_id(db);
        db.trash.push(Trash {
            id,
            source: key,
            deleted: now,
            text: note.text,
        });
    }
}

fn apply(db: &mut Database, command: Command, live: &Live, _now: u64) -> Result<Reply, String> {
    match command {
        Command::Read(scope) => {
            let key = live.resolve(&scope)?;
            Ok(Reply::Current(current(db, &key, &scope)))
        }
        Command::Write(note) => {
            let key = live.resolve(&note.scope)?;
            if note.key != key {
                return Err("Note key mismatch".into());
            }
            if note.text.len() > MAX_TEXT {
                return Err("Note exceeds 64 KiB".into());
            }
            let existing = current(db, &key, &note.scope);
            if note.version != existing.version {
                return Ok(Reply::Conflict(existing));
            }
            let version = next_version(note.version)?;
            let next = Note {
                scope: note.scope,
                key: key.clone(),
                version,
                text: note.text,
            };
            db.notes.insert(key, next.clone());
            Ok(Reply::Current(next))
        }
        Command::Transfer {
            from,
            to,
            start,
            end,
            remove,
        } => {
            let from_key = live.resolve(&from.scope)?;
            let to_key = live.resolve(&to.scope)?;
            if from.key != from_key || to.key != to_key {
                return Err("Note key mismatch".into());
            }
            if from_key == to_key {
                return Err("Note source and destination match".into());
            }
            let source = current(db, &from_key, &from.scope);
            if source.version != from.version || source.text != from.text {
                return Ok(Reply::Conflict(source));
            }
            let target = current(db, &to_key, &to.scope);
            if target.version != to.version || target.text != to.text {
                return Ok(Reply::Conflict(target));
            }
            let Some(piece) = source.text.get(start..end) else {
                return Err("Invalid note range".into());
            };
            if piece.is_empty() {
                return Ok(Reply::Pair(source, target));
            }
            if target
                .text
                .len()
                .checked_add(piece.len())
                .is_none_or(|len| len > MAX_TEXT)
            {
                return Err("Note exceeds 64 KiB".into());
            }
            let target_version = next_version(target.version)?;
            let mut target_text = target.text.clone();
            target_text.push_str(piece);
            let next_target = Note {
                scope: to.scope,
                key: to_key.clone(),
                version: target_version,
                text: target_text,
            };
            if remove {
                let source_version = next_version(source.version)?;
                let mut source_text = String::with_capacity(source.text.len() - piece.len());
                source_text.push_str(&source.text[..start]);
                source_text.push_str(&source.text[end..]);
                let next_source = Note {
                    scope: from.scope,
                    key: from_key.clone(),
                    version: source_version,
                    text: source_text,
                };
                db.notes.insert(from_key, next_source.clone());
                db.notes.insert(to_key, next_target.clone());
                Ok(Reply::Pair(next_source, next_target))
            } else {
                db.notes.insert(to_key, next_target.clone());
                Ok(Reply::Pair(source, next_target))
            }
        }
        Command::Trash { index } => {
            let total = db.trash.len();
            let item = db.trash.get(index).cloned();
            Ok(Reply::Trash { item, total })
        }
        Command::Restore { id, to } => {
            let key = live.resolve(&to.scope)?;
            if to.key != key {
                return Err("Note key mismatch".into());
            }
            let Some(index) = db.trash.iter().position(|item| item.id == id) else {
                return Err("Trash item not found".into());
            };
            let existing = current(db, &key, &to.scope);
            if to.version != existing.version || to.text != existing.text {
                return Ok(Reply::Conflict(existing));
            }
            let item = db.trash[index].clone();
            if existing
                .text
                .len()
                .checked_add(item.text.len())
                .is_none_or(|len| len > MAX_TEXT)
            {
                return Err("Note exceeds 64 KiB".into());
            }
            let version = next_version(existing.version)?;
            let mut text = existing.text;
            text.push_str(&item.text);
            let next = Note {
                scope: to.scope,
                key: key.clone(),
                version,
                text,
            };
            db.trash.remove(index);
            db.notes.insert(key, next.clone());
            Ok(Reply::Current(next))
        }
        Command::Delete { id } => {
            let Some(index) = db.trash.iter().position(|item| item.id == id) else {
                return Err("Trash item not found".into());
            };
            db.trash.remove(index);
            Ok(Reply::Done)
        }
        Command::Insert { .. } => Err("Pane unavailable".into()),
    }
}

/// Moves a Tab note between exact ownership keys after a confirmed Tab move.
/// Refuses ambiguous, duplicate, or occupied targets without changing either.
pub(super) fn migrate_tab(
    root: &Path,
    source_key: &str,
    target_key: &str,
    target_scope: &Scope,
    live: &Live,
) -> Result<(), String> {
    if source_key.is_empty() || target_key.is_empty() || source_key == target_key {
        return Err("Note move keys are invalid".into());
    }
    let _guard = LOCK.lock().map_err(|_| "Notes unavailable".to_string())?;
    if !live.active.contains(target_key) {
        return Err("Note move target unavailable".into());
    }
    if live.active.contains(source_key) {
        return Err("Note move source still active".into());
    }
    let mut db = load(root)?;
    if !db.notes.contains_key(source_key) {
        return if db.notes.contains_key(target_key) {
            Err("Note move source unavailable".into())
        } else {
            Ok(())
        };
    }
    if db.notes.contains_key(target_key) {
        return Err("Note move target occupied".into());
    }
    let mut note = db
        .notes
        .remove(source_key)
        .ok_or_else(|| "Note move source unavailable".to_string())?;
    note.key = target_key.to_owned();
    note.scope = target_scope.clone();
    db.notes.insert(target_key.to_owned(), note);
    persist(root, &db)
}

fn state_path(root: &Path) -> PathBuf {
    root.join(STORE_FILE)
}

fn load(root: &Path) -> Result<Database, String> {
    let path = state_path(root);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Database::default()),
        Err(err) => return Err(format!("Notes unavailable: {err}")),
    };
    let db: Database =
        serde_json::from_slice(&bytes).map_err(|_| "Notes store is invalid".to_string())?;
    if db
        .notes
        .iter()
        .any(|(key, note)| note.key != *key || note.text.len() > MAX_TEXT)
    {
        return Err("Notes store is invalid".into());
    }
    Ok(db)
}

fn persist(root: &Path, db: &Database) -> Result<(), String> {
    let encoded = serde_json::to_vec(db).map_err(|_| "Notes unavailable".to_string())?;
    fs::create_dir_all(root).map_err(|err| format!("Notes unavailable: {err}"))?;
    let temp = root.join(format!(
        ".{STORE_FILE}.{}.{}.tmp",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<(), String> {
        let mut file = crate::platform::create_private_state_file(&temp)
            .map_err(|err| format!("Notes unavailable: {err}"))?;
        file.write_all(&encoded)
            .map_err(|err| format!("Notes unavailable: {err}"))?;
        file.sync_all()
            .map_err(|err| format!("Notes unavailable: {err}"))?;
        drop(file);
        crate::platform::replace_file(&temp, &state_path(root))
            .map_err(|err| format!("Notes unavailable: {err}"))?;
        crate::platform::sync_parent_directory(root)
            .map_err(|err| format!("Notes unavailable: {err}"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{handle, migrate_tab, tab_key, valid_insert_text, Live};
    use crate::protocol::files::notes::{Command, Note, Reply, Scope, MAX_TEXT};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "herdr-notes-store-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn live() -> Live {
        let mut live = Live::with_global();
        live.add_workspace("w1", &"a".repeat(64));
        live.add_tab(&"a".repeat(64), 1, "w1:t1");
        live
    }

    fn note(scope: Scope, key: &str, version: u64, text: &str) -> Note {
        Note {
            scope,
            key: key.into(),
            version,
            text: text.into(),
        }
    }

    #[test]
    fn notes_store_roundtrip_conflict_and_key_binding() {
        let temp = Temp::new();
        let live = live();
        let global = Scope::Global;
        let empty = handle(&temp.0, Command::Read(global.clone()), &live, 10).unwrap();
        let Reply::Current(empty) = empty else {
            panic!("expected current");
        };
        assert_eq!(empty.version, 0);
        assert_eq!(empty.key, "global");

        let Reply::Current(saved) = handle(
            &temp.0,
            Command::Write(note(global.clone(), "global", 0, "hello 中文")),
            &live,
            10,
        )
        .unwrap() else {
            panic!("expected current");
        };
        assert_eq!(saved.version, 1);

        let Reply::Conflict(conflict) = handle(
            &temp.0,
            Command::Write(note(global.clone(), "global", 0, "stale")),
            &live,
            10,
        )
        .unwrap() else {
            panic!("expected conflict");
        };
        assert_eq!(conflict.text, "hello 中文");
        assert!(handle(
            &temp.0,
            Command::Write(note(global.clone(), "wrong", 1, "bad")),
            &live,
            10,
        )
        .is_err());
        assert!(handle(
            &temp.0,
            Command::Write(note(global.clone(), "global", 1, &"x".repeat(MAX_TEXT + 1))),
            &live,
            10,
        )
        .is_err());
        assert!(handle(
            &temp.0,
            Command::Read(Scope::Workspace("w9".into())),
            &live,
            10,
        )
        .is_err());
        let Reply::Current(reloaded) = handle(&temp.0, Command::Read(global), &live, 10).unwrap()
        else {
            panic!("expected current");
        };
        assert_eq!(reloaded.version, 1);
        assert_eq!(reloaded.text, "hello 中文");
    }

    #[test]
    fn notes_transfer_is_utf8_bounded_and_atomic() {
        let temp = Temp::new();
        let live = live();
        let ws = Scope::Workspace("w1".into());
        let tab = Scope::Tab("w1:t1".into());
        let ws_key = "a".repeat(64);
        let tab_key = tab_key(&ws_key, 1);
        let source = match handle(
            &temp.0,
            Command::Write(note(ws.clone(), &ws_key, 0, "a中b")),
            &live,
            10,
        )
        .unwrap()
        {
            Reply::Current(note) => note,
            _ => panic!("expected current"),
        };
        let target = match handle(
            &temp.0,
            Command::Write(note(tab.clone(), &tab_key, 0, "x")),
            &live,
            10,
        )
        .unwrap()
        {
            Reply::Current(note) => note,
            _ => panic!("expected current"),
        };
        assert!(handle(
            &temp.0,
            Command::Transfer {
                from: source.clone(),
                to: target.clone(),
                start: 2,
                end: 4,
                remove: false,
            },
            &live,
            10,
        )
        .is_err());
        let Reply::Pair(copied_source, copied_target) = handle(
            &temp.0,
            Command::Transfer {
                from: source,
                to: target,
                start: 1,
                end: 4,
                remove: false,
            },
            &live,
            10,
        )
        .unwrap() else {
            panic!("expected pair");
        };
        assert_eq!(copied_source.text, "a中b");
        assert_eq!(copied_target.text, "x中");
        assert_eq!(copied_target.version, 2);
        let Reply::Pair(moved_source, moved_target) = handle(
            &temp.0,
            Command::Transfer {
                from: copied_source,
                to: copied_target,
                start: 1,
                end: 4,
                remove: true,
            },
            &live,
            10,
        )
        .unwrap() else {
            panic!("expected pair");
        };
        assert_eq!(moved_source.text, "ab");
        assert_eq!(moved_target.text, "x中中");
        let Reply::Current(reloaded) = handle(&temp.0, Command::Read(tab), &live, 10).unwrap()
        else {
            panic!("expected current");
        };
        assert_eq!(reloaded.text, "x中中");
    }

    #[test]
    fn notes_trash_restore_delete_and_missing_target_reconcile() {
        let temp = Temp::new();
        let live = live();
        let ws = Scope::Workspace("w1".into());
        let ws_key = "a".repeat(64);
        handle(
            &temp.0,
            Command::Write(note(ws, &ws_key, 0, "keep me")),
            &live,
            10,
        )
        .unwrap();
        let Reply::Current(empty) =
            handle(&temp.0, Command::Read(Scope::Global), &live, 10).unwrap()
        else {
            panic!("expected current");
        };
        let gone = Live::with_global();
        let Reply::Trash { item, total } =
            handle(&temp.0, Command::Trash { index: 0 }, &gone, 42).unwrap()
        else {
            panic!("expected trash");
        };
        assert_eq!(total, 1);
        let item = item.unwrap();
        assert_eq!(item.source, ws_key);
        assert_eq!(item.deleted, 42);
        assert_eq!(item.text, "keep me");
        let Reply::Current(restored) = handle(
            &temp.0,
            Command::Restore {
                id: item.id.clone(),
                to: empty,
            },
            &gone,
            50,
        )
        .unwrap() else {
            panic!("expected current");
        };
        assert_eq!(restored.text, "keep me");
        assert_eq!(restored.version, 1);
        let Reply::Trash { item, total } =
            handle(&temp.0, Command::Trash { index: 0 }, &gone, 50).unwrap()
        else {
            panic!("expected trash");
        };
        assert!(item.is_none());
        assert_eq!(total, 0);
        assert!(handle(
            &temp.0,
            Command::Delete {
                id: "missing".into()
            },
            &gone,
            50,
        )
        .is_err());
    }

    #[test]
    fn notes_restore_appends_and_empty_delete_has_no_history() {
        let temp = Temp::new();
        let live = live();
        let global = Scope::Global;
        let ws = Scope::Workspace("w1".into());
        let ws_key = "a".repeat(64);
        let Reply::Current(base) = handle(
            &temp.0,
            Command::Write(note(global.clone(), "global", 0, "head:")),
            &live,
            10,
        )
        .unwrap() else {
            panic!("expected current");
        };
        handle(
            &temp.0,
            Command::Write(note(ws.clone(), &ws_key, 0, "tail")),
            &live,
            10,
        )
        .unwrap();
        handle(&temp.0, Command::Write(note(ws, &ws_key, 1, "")), &live, 10).unwrap();
        let Reply::Trash { item, total } = handle(
            &temp.0,
            Command::Trash { index: 0 },
            &Live::with_global(),
            42,
        )
        .unwrap() else {
            panic!("expected trash");
        };
        assert!(item.is_none());
        assert_eq!(total, 0);

        let gone = Live::with_global();
        let ws2 = "b".repeat(64);
        let mut with_ws2 = Live::with_global();
        with_ws2.add_workspace("w2", &ws2);
        handle(
            &temp.0,
            Command::Write(note(Scope::Workspace("w2".into()), &ws2, 0, "tail")),
            &with_ws2,
            10,
        )
        .unwrap();
        let Reply::Trash { item, .. } =
            handle(&temp.0, Command::Trash { index: 0 }, &gone, 42).unwrap()
        else {
            panic!("expected trash");
        };
        let item = item.unwrap();
        let Reply::Current(current) = handle(
            &temp.0,
            Command::Restore {
                id: item.id,
                to: base,
            },
            &gone,
            50,
        )
        .unwrap() else {
            panic!("expected current");
        };
        assert_eq!(current.text, "head:tail");
        assert_eq!(current.version, 2);
        for bad in ["", "a\nb", "a\rb", "a\tb", "a\x1bb", "a\u{2028}b"] {
            assert!(!valid_insert_text(bad));
        }
        assert!(valid_insert_text("safe 中文"));
    }

    #[test]
    fn notes_tab_move_preserves_version_and_reloads_from_disk() {
        let temp = Temp::new();
        let before = live();
        let ws_key = "a".repeat(64);
        let source_key = tab_key(&ws_key, 1);
        let source_scope = Scope::Tab("w1:t1".into());
        handle(
            &temp.0,
            Command::Write(note(source_scope.clone(), &source_key, 0, "first")),
            &before,
            10,
        )
        .unwrap();
        handle(
            &temp.0,
            Command::Write(note(source_scope, &source_key, 1, "move 中文")),
            &before,
            10,
        )
        .unwrap();
        let target_ws = "b".repeat(64);
        let mut after = Live::with_global();
        after.add_workspace("w2", &target_ws);
        after.add_tab(&target_ws, 5, "w2:t5");
        let target_key = tab_key(&target_ws, 5);
        let target_scope = Scope::Tab("w2:t5".into());
        migrate_tab(&temp.0, &source_key, &target_key, &target_scope, &after).unwrap();
        let Reply::Current(reloaded) =
            handle(&temp.0, Command::Read(target_scope.clone()), &after, 20).unwrap()
        else {
            panic!("expected current");
        };
        assert_eq!(reloaded.key, target_key);
        assert_eq!(reloaded.version, 2);
        assert_eq!(reloaded.text, "move 中文");
        let Reply::Conflict(conflict) = handle(
            &temp.0,
            Command::Write(note(target_scope.clone(), &target_key, 1, "stale")),
            &after,
            20,
        )
        .unwrap() else {
            panic!("expected conflict");
        };
        assert_eq!(conflict.version, 2);
        assert_eq!(conflict.text, "move 中文");
        assert!(migrate_tab(&temp.0, &source_key, &target_key, &target_scope, &after).is_err());
        let Reply::Trash { item, total } =
            handle(&temp.0, Command::Trash { index: 0 }, &after, 20).unwrap()
        else {
            panic!("expected trash");
        };
        assert!(item.is_none());
        assert_eq!(total, 0);
    }

    #[test]
    fn notes_tab_move_rejects_occupied_duplicate_and_ambiguous_targets() {
        let temp = Temp::new();
        let before = live();
        let ws_key = "a".repeat(64);
        let source_key = tab_key(&ws_key, 1);
        let source_scope = Scope::Tab("w1:t1".into());
        handle(
            &temp.0,
            Command::Write(note(source_scope, &source_key, 0, "source body")),
            &before,
            10,
        )
        .unwrap();
        let target_ws = "b".repeat(64);
        let mut active = Live::with_global();
        active.add_workspace("w1", &ws_key);
        active.add_tab(&ws_key, 1, "w1:t1");
        active.add_workspace("w2", &target_ws);
        active.add_tab(&target_ws, 5, "w2:t5");
        let mut after = Live::with_global();
        after.add_workspace("w2", &target_ws);
        after.add_tab(&target_ws, 5, "w2:t5");
        let target_key = tab_key(&target_ws, 5);
        let target_scope = Scope::Tab("w2:t5".into());
        handle(
            &temp.0,
            Command::Write(note(target_scope.clone(), &target_key, 0, "target body")),
            &active,
            10,
        )
        .unwrap();
        assert_eq!(
            migrate_tab(&temp.0, &source_key, &target_key, &target_scope, &after),
            Err("Note move target occupied".into())
        );
        let Reply::Current(unchanged) =
            handle(&temp.0, Command::Read(target_scope.clone()), &after, 20).unwrap()
        else {
            panic!("expected current");
        };
        assert_eq!(unchanged.text, "target body");
        assert_eq!(unchanged.version, 1);
        let Reply::Trash { item, total } =
            handle(&temp.0, Command::Trash { index: 0 }, &after, 42).unwrap()
        else {
            panic!("expected trash");
        };
        assert_eq!(total, 1);
        let item = item.unwrap();
        assert_eq!(item.source, source_key);
        assert_eq!(item.text, "source body");
        assert_eq!(item.deleted, 20);
        let Reply::Current(unchanged) =
            handle(&temp.0, Command::Read(target_scope.clone()), &after, 42).unwrap()
        else {
            panic!("expected current");
        };
        assert_eq!(unchanged.text, "target body");

        assert_eq!(
            migrate_tab(&temp.0, &source_key, &target_key, &target_scope, &active),
            Err("Note move source still active".into())
        );
        let unavailable = Live::with_global();
        assert_eq!(
            migrate_tab(
                &temp.0,
                &source_key,
                &target_key,
                &target_scope,
                &unavailable
            ),
            Err("Note move target unavailable".into())
        );
        assert!(migrate_tab(&temp.0, &source_key, &source_key, &target_scope, &after).is_err());
        let empty = Temp::new();
        assert_eq!(
            migrate_tab(&empty.0, &source_key, &target_key, &target_scope, &after),
            Ok(())
        );
    }

    #[test]
    fn notes_tab_move_precedes_orphan_reconciliation() {
        let temp = Temp::new();
        let before = live();
        let ws_key = "a".repeat(64);
        let source_key = tab_key(&ws_key, 1);
        handle(
            &temp.0,
            Command::Write(note(
                Scope::Workspace("w1".into()),
                &ws_key,
                0,
                "workspace note",
            )),
            &before,
            10,
        )
        .unwrap();
        handle(
            &temp.0,
            Command::Write(note(Scope::Tab("w1:t1".into()), &source_key, 0, "tab note")),
            &before,
            10,
        )
        .unwrap();
        let target_ws = "b".repeat(64);
        let mut after = Live::with_global();
        after.add_workspace("w2", &target_ws);
        after.add_tab(&target_ws, 5, "w2:t5");
        let target_key = tab_key(&target_ws, 5);
        let target_scope = Scope::Tab("w2:t5".into());
        migrate_tab(&temp.0, &source_key, &target_key, &target_scope, &after).unwrap();
        let Reply::Trash { item, total } =
            handle(&temp.0, Command::Trash { index: 0 }, &after, 77).unwrap()
        else {
            panic!("expected trash");
        };
        assert_eq!(total, 1);
        let item = item.unwrap();
        assert_eq!(item.source, ws_key);
        assert_eq!(item.text, "workspace note");
        assert_eq!(item.deleted, 77);
        let Reply::Current(tab) = handle(&temp.0, Command::Read(target_scope), &after, 77).unwrap()
        else {
            panic!("expected current");
        };
        assert_eq!(tab.text, "tab note");
    }
}
