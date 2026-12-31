//! Client-owned Buffer panel model and endpoint-isolated note documents.

mod files;
mod sync;
mod view;

pub(in crate::client::shell) use view::NotePathDrop;

#[cfg(test)]
pub(crate) use view::{ScopeKind, Slot, SplitAxis};

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::file_preview::FilePreview;
use super::*;
use crate::protocol::files::notes as wire;

pub(crate) const SAVE_DEBOUNCE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Panel {
    pub(crate) visible: bool,
    pub(crate) focused: bool,
    pub(crate) zoom: bool,
    pub(crate) width: u16,
    pub(crate) ui: view::Ui,
    pub(crate) files: files::Files,
    pub(crate) status: String,
    pub(crate) trash: Option<wire::Trash>,
    pub(crate) trash_total: usize,
    pub(crate) conflict: Option<wire::Note>,
    endpoint: Option<ClientEndpointId>,
    session: Session,
    endpoints: HashMap<ClientEndpointId, StoredSession>,
}

#[derive(Default)]
struct Session {
    docs: HashMap<wire::Scope, Document>,
    sync: sync::Sync,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SendBlock {
    Load,
    Save,
    Conflict,
}

fn replace_note_text(editor: &mut FilePreview, text: String) -> bool {
    let expected = text.clone();
    editor.note_replace(text);
    editor.note_text() == expected
}

fn scope_label(scope: &wire::Scope) -> String {
    match scope {
        wire::Scope::Global => "global".to_owned(),
        wire::Scope::Workspace(id) => format!("workspace:{id}"),
        wire::Scope::Tab(id) => format!("tab:{id}"),
    }
}

fn fallback_editor_title(scope: &wire::Scope) -> &'static str {
    match scope {
        wire::Scope::Global => "Global",
        wire::Scope::Workspace(_) => "Workspace",
        wire::Scope::Tab(_) => "Tab",
    }
}

fn document_unsynced(document: &Document) -> bool {
    document.dirty
        || !document.pending_append.is_empty()
        || document.editor.note_text() != document.baseline
        || document
            .server
            .as_ref()
            .is_some_and(|server| server.text != document.editor.note_text())
}

fn document_draft_text(document: &Document) -> String {
    let mut text = document.editor.note_text().to_owned();
    for part in &document.pending_append {
        text.push_str(part);
    }
    text
}

fn session_has_unsynced(session: &Session) -> bool {
    session.docs.iter().any(|(scope, document)| {
        document_unsynced(document) || session.sync.has_pending_write(scope)
    })
}

struct StoredSession {
    session: Session,
    ui: view::Ui,
    files: files::Files,
    status: String,
    trash: Option<wire::Trash>,
    trash_total: usize,
    conflict: Option<wire::Note>,
}

struct Document {
    editor: FilePreview,
    server: Option<wire::Note>,
    baseline: String,
    loaded: bool,
    loading: bool,
    load_failed_at: Option<Instant>,
    dirty: bool,
    pending_append: Vec<String>,
    conflict: Option<wire::Note>,
    save_deadline: Option<Instant>,
}

impl Document {
    fn new(title: String) -> Self {
        Self {
            editor: FilePreview::note(title, String::new()),
            server: None,
            baseline: String::new(),
            loaded: false,
            loading: false,
            load_failed_at: None,
            dirty: false,
            pending_append: Vec::new(),
            conflict: None,
            save_deadline: None,
        }
    }

    fn set_baseline(&mut self, text: String) {
        self.editor.note_saved_baseline(&text);
        self.baseline = text;
    }
}

impl Panel {
    pub(crate) fn bind(&mut self, endpoint: &ClientEndpointId) {
        if self.endpoint.as_ref() == Some(endpoint) {
            return;
        }
        let retired = StoredSession {
            session: std::mem::take(&mut self.session),
            ui: std::mem::take(&mut self.ui),
            files: std::mem::take(&mut self.files),
            status: std::mem::take(&mut self.status),
            trash: self.trash.take(),
            trash_total: std::mem::replace(&mut self.trash_total, 0),
            conflict: self.conflict.take(),
        };
        if let Some(previous) = self.endpoint.replace(endpoint.clone()) {
            self.endpoints.insert(previous, retired);
        }
        if let Some(next) = self.endpoints.remove(endpoint) {
            self.session = next.session;
            self.ui = next.ui;
            self.files = next.files;
            self.status = next.status;
            self.trash = next.trash;
            self.trash_total = next.trash_total;
            self.conflict = next.conflict;
        }
        self.promote_conflict();
    }

    pub(crate) fn editor(&mut self, scope: &wire::Scope) -> Option<&mut FilePreview> {
        self.session
            .docs
            .get_mut(scope)
            .map(|document| &mut document.editor)
    }

    pub(crate) fn load(&mut self, scope: wire::Scope) {
        Self::load_with_title(
            &mut self.session,
            &mut self.status,
            &scope,
            fallback_editor_title(&scope),
            false,
        );
    }

    pub(crate) fn load_visible_named(
        &mut self,
        scope: &wire::Scope,
        snapshot: Option<&crate::protocol::ClientShellSnapshot>,
    ) {
        let Self {
            ui,
            session,
            status,
            ..
        } = self;
        let title = ui.note_title(scope, snapshot);
        Self::load_with_title(session, status, scope, title, true);
    }

    fn load_with_title(
        session: &mut Session,
        status: &mut String,
        scope: &wire::Scope,
        title: &str,
        update_title: bool,
    ) {
        let now = Instant::now();
        if let Some(document) = session.docs.get_mut(scope) {
            if update_title {
                document.editor.set_note_title(title);
            }
            if document.loaded || document.loading {
                return;
            }
            if document
                .load_failed_at
                .is_some_and(|failed_at| now < failed_at)
            {
                return;
            }
            document.loading = true;
            document.load_failed_at = None;
        } else {
            let mut document = Document::new(title.to_owned());
            document.loading = true;
            session.docs.insert(scope.clone(), document);
        }
        session.sync.enqueue_read(scope.clone());
        if status.is_empty() {
            *status = "Loading note…".to_owned();
        }
    }

    pub(crate) fn changed(&mut self, scope: &wire::Scope) {
        let now = Instant::now();
        let mut status = None;
        let mut changed = false;
        if let Some(document) = self.session.docs.get_mut(scope) {
            let differs = document.editor.note_text() != document.baseline;
            changed = differs;
            document.dirty = differs;
            if !differs {
                document.save_deadline = None;
            } else if document.conflict.is_some() {
                document.save_deadline = None;
                status = Some("Conflict: choose local or server".to_owned());
            } else if document.server.is_some() {
                let length = document.editor.note_text().len();
                if length > wire::MAX_TEXT {
                    document.save_deadline = None;
                    status = Some(format!(
                        "Note exceeds {} KiB; draft kept",
                        wire::MAX_TEXT / 1024
                    ));
                } else {
                    document.save_deadline = Some(now + SAVE_DEBOUNCE);
                }
            } else {
                document.save_deadline = None;
            }
        }
        if let Some(status) = status {
            self.set_status(&status);
        } else if changed
            && matches!(
                self.status.as_str(),
                "" | "Saved" | "Updated from server" | "Kept server version" | "Unsaved changes"
            )
        {
            self.set_status("Unsaved changes");
        } else if !changed
            && self.status == "Unsaved changes"
            && !session_has_unsynced(&self.session)
        {
            self.status.clear();
        }
    }

    pub(crate) fn save(&mut self, scope: &wire::Scope) {
        let mut enqueue = None;
        let mut need_load = false;
        let mut status = None;
        let write_pending = self.session.sync.has_pending_write(scope);
        if let Some(document) = self.session.docs.get_mut(scope) {
            let text = document.editor.note_text().to_owned();
            let server = document.server.clone();
            let has_conflict = document.conflict.is_some();
            document.dirty = text != document.baseline;
            if has_conflict {
                document.save_deadline = None;
                status = Some("Resolve the conflict before saving".to_owned());
            } else if let Some(server) = server {
                if text == server.text {
                    document.set_baseline(server.text);
                    document.dirty = false;
                    document.save_deadline = None;
                    status = Some(if write_pending { "Saving…" } else { "Saved" }.to_owned());
                } else if text.len() > wire::MAX_TEXT {
                    document.save_deadline = None;
                    status = Some(format!(
                        "Note exceeds {} KiB; draft kept",
                        wire::MAX_TEXT / 1024
                    ));
                } else {
                    document.dirty = true;
                    document.save_deadline = None;
                    enqueue = Some(wire::Note {
                        scope: scope.clone(),
                        key: server.key,
                        version: server.version,
                        text,
                    });
                }
            } else {
                need_load = true;
            }
        } else {
            need_load = true;
        }
        if let Some(note) = enqueue {
            self.session.sync.enqueue_write(note);
            status = Some("Saving…".to_owned());
        }
        if let Some(status) = status {
            self.set_status(&status);
        }
        if need_load {
            self.load(scope.clone());
        }
    }

    pub(crate) fn append(&mut self, scope: wire::Scope, text: String) {
        let mut apply_local = false;
        let mut needs_load = false;
        let mut rejected = false;
        {
            let document = match self.session.docs.entry(scope.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    entry.insert(Document::new(fallback_editor_title(&scope).to_owned()))
                }
            };
            if document.loaded {
                let mut next = document.editor.note_text().to_owned();
                next.push_str(&text);
                let applied =
                    next.len() <= wire::MAX_TEXT && replace_note_text(&mut document.editor, next);
                if applied {
                    apply_local = true;
                } else {
                    document.pending_append.push(text);
                    rejected = true;
                }
            } else {
                document.pending_append.push(text);
                needs_load = true;
            }
        }
        if needs_load {
            self.load(scope.clone());
        }
        if apply_local {
            self.changed(&scope);
        }
        if rejected {
            self.set_status("Append rejected; text kept");
        }
    }

    fn send_block_reason(&self, scope: &wire::Scope) -> Option<SendBlock> {
        let Some(document) = self.session.docs.get(scope) else {
            return Some(SendBlock::Load);
        };
        if !document.loaded || document.loading {
            return Some(SendBlock::Load);
        }
        if document.conflict.is_some() {
            return Some(SendBlock::Conflict);
        }
        if !document.pending_append.is_empty() {
            return Some(SendBlock::Save);
        }
        let Some(server) = &document.server else {
            return Some(SendBlock::Load);
        };
        if document.dirty
            || document.save_deadline.is_some()
            || document.editor.note_text() != server.text
            || document.baseline != server.text
            || self.session.sync.has_pending_write(scope)
        {
            return Some(SendBlock::Save);
        }
        None
    }

    fn block_message(block: SendBlock, action: &str) -> String {
        match block {
            SendBlock::Load => format!("Load the note, then retry {action}"),
            SendBlock::Save => format!("Save changes, then retry {action}"),
            SendBlock::Conflict => format!("Resolve the conflict, then retry {action}"),
        }
    }

    pub(crate) fn transfer(
        &mut self,
        from: wire::Scope,
        to: wire::Scope,
        start: usize,
        end: usize,
        remove: bool,
    ) {
        if from == to {
            self.set_status("Choose a different target note");
            return;
        }
        let from_block = self.send_block_reason(&from);
        let to_block = self.send_block_reason(&to);
        let block = match (from_block, to_block) {
            (Some(SendBlock::Conflict), _) | (_, Some(SendBlock::Conflict)) => {
                Some(SendBlock::Conflict)
            }
            (Some(SendBlock::Save), _) | (_, Some(SendBlock::Save)) => Some(SendBlock::Save),
            (Some(SendBlock::Load), _) | (_, Some(SendBlock::Load)) => Some(SendBlock::Load),
            _ => None,
        };
        if let Some(block) = block {
            if !self
                .session
                .docs
                .get(&from)
                .is_some_and(|document| document.loaded)
            {
                self.load(from.clone());
            }
            if !self
                .session
                .docs
                .get(&to)
                .is_some_and(|document| document.loaded)
            {
                self.load(to.clone());
            }
            self.set_status(&Self::block_message(block, "transfer"));
            return;
        }
        let from_note = self
            .session
            .docs
            .get(&from)
            .and_then(|document| document.server.clone());
        let to_note = self
            .session
            .docs
            .get(&to)
            .and_then(|document| document.server.clone());
        let (Some(from_note), Some(to_note)) = (from_note, to_note) else {
            self.set_status("Save changes, then retry transfer");
            return;
        };
        if start > end
            || end > from_note.text.len()
            || !from_note.text.is_char_boundary(start)
            || !from_note.text.is_char_boundary(end)
        {
            self.set_status("Invalid text selection");
            return;
        }
        let command = wire::Command::Transfer {
            from: from_note.clone(),
            to: to_note.clone(),
            start,
            end,
            remove,
        };
        let kind = sync::OpKind::Transfer { remove };
        self.session.sync.enqueue(sync::PendingOp { command, kind });
        self.set_status("Transferring…");
    }

    pub(crate) fn request(&mut self, command: wire::Command) {
        let kind = match &command {
            wire::Command::Insert { .. } => sync::OpKind::Insert,
            wire::Command::Trash { .. } => sync::OpKind::Trash,
            wire::Command::Delete { .. } => sync::OpKind::Delete,
            _ => return,
        };
        self.session.sync.enqueue(sync::PendingOp { command, kind });
        self.set_status("Sending to note storage…");
    }

    pub(crate) fn restore(&mut self, id: String, to: wire::Scope) {
        if let Some(block) = self.send_block_reason(&to) {
            if matches!(block, SendBlock::Load) {
                self.load(to);
            }
            self.set_status(&Self::block_message(block, "restore"));
            return;
        }
        let Some(to_note) = self
            .session
            .docs
            .get(&to)
            .and_then(|document| document.server.clone())
        else {
            self.set_status("Save changes, then retry restore");
            return;
        };
        let command = wire::Command::Restore {
            id: id.clone(),
            to: to_note,
        };
        let kind = sync::OpKind::Restore { scope: to, id };
        self.session.sync.enqueue(sync::PendingOp { command, kind });
        self.set_status("Restoring…");
    }

    pub(crate) fn resolve(&mut self, keep_local: bool) {
        let Some(conflict) = self.conflict.take() else {
            self.set_status("No conflict to resolve");
            return;
        };
        let scope = conflict.scope.clone();
        let mut enqueue = None;
        let status: String;
        let mut restore_conflict = None;
        if let Some(document) = self.session.docs.get_mut(&scope) {
            document.conflict = None;
            document.server = Some(conflict.clone());
            if keep_local {
                let text = document.editor.note_text().to_owned();
                document.set_baseline(conflict.text.clone());
                document.save_deadline = None;
                if text == conflict.text {
                    document.dirty = false;
                    status = "Kept server version".to_owned();
                } else if text.len() > wire::MAX_TEXT {
                    document.dirty = true;
                    status = format!("Note exceeds {} KiB; draft kept", wire::MAX_TEXT / 1024);
                } else {
                    document.dirty = true;
                    enqueue = Some(wire::Note {
                        scope: scope.clone(),
                        key: conflict.key.clone(),
                        version: conflict.version,
                        text,
                    });
                    status = "Saving resolved note…".to_owned();
                }
            } else {
                let replaced = replace_note_text(&mut document.editor, conflict.text.clone());
                if replaced {
                    document.set_baseline(conflict.text.clone());
                    document.dirty = false;
                    document.save_deadline = None;
                    status = "Kept server version".to_owned();
                } else {
                    document.set_baseline(conflict.text.clone());
                    document.dirty = true;
                    document.save_deadline = None;
                    document.conflict = Some(conflict.clone());
                    restore_conflict = Some(conflict.clone());
                    status = "Server version rejected; local draft kept".to_owned();
                }
            }
        } else {
            status = "Conflict note is no longer open".to_owned();
        }
        self.session.sync.remove_writes(&scope);
        if let Some(note) = enqueue {
            self.session.sync.enqueue_write(note);
        }
        if let Some(note) = restore_conflict {
            if self.conflict.is_none() {
                self.conflict = Some(note);
            }
        }
        self.set_status(&status);
        self.promote_conflict();
    }

    fn set_status(&mut self, status: &str) {
        if self.status != status {
            self.status = status.to_owned();
        }
    }

    fn promote_conflict(&mut self) {
        if self.conflict.is_some() {
            return;
        }
        let next = self
            .session
            .docs
            .values()
            .find_map(|document| document.conflict.clone());
        if next.is_some() {
            self.conflict = next;
        }
    }

    pub(super) fn flush_scheduled_notes(&mut self) {
        self.collect_scheduled_writes(None);
    }

    pub(super) fn collect_due_writes(&mut self, now: Instant) -> bool {
        self.collect_scheduled_writes(Some(now))
    }

    fn collect_scheduled_writes(&mut self, cutoff: Option<Instant>) -> bool {
        let scopes: Vec<wire::Scope> = self.session.docs.keys().cloned().collect();
        let mut writes = Vec::new();
        let mut status = None;
        for scope in scopes {
            let Some(document) = self.session.docs.get_mut(&scope) else {
                continue;
            };
            let Some(deadline) = document.save_deadline else {
                continue;
            };
            if cutoff.is_some_and(|now| now < deadline) {
                continue;
            }
            document.save_deadline = None;
            if !document.dirty || document.conflict.is_some() {
                continue;
            }
            let Some(server) = document.server.clone() else {
                continue;
            };
            let text = document.editor.note_text().to_owned();
            if text == server.text {
                document.set_baseline(server.text);
                document.dirty = false;
                continue;
            }
            if text.len() > wire::MAX_TEXT {
                status = Some(format!(
                    "Note exceeds {} KiB; draft kept",
                    wire::MAX_TEXT / 1024
                ));
                continue;
            }
            writes.push(wire::Note {
                scope: scope.clone(),
                key: server.key,
                version: server.version,
                text,
            });
        }
        let mut changed = false;
        for note in writes {
            if self.session.sync.enqueue_write(note) {
                status = Some("Saving…".to_owned());
                changed = true;
            }
        }
        if let Some(status) = status {
            if self.status != status {
                self.status = status;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn prepare_reconnect(&mut self, now: Instant) -> bool {
        let scopes: Vec<wire::Scope> = self.session.docs.keys().cloned().collect();
        let in_flight_write = self.session.sync.in_flight_write_scope();
        let mut to_load = Vec::new();
        let mut changed = false;
        for scope in scopes {
            let Some(document) = self.session.docs.get_mut(&scope) else {
                continue;
            };
            if document.load_failed_at.take().is_some() {
                changed = true;
            }
            if !document.loaded && !document.loading {
                to_load.push(scope.clone());
            }
            if document.loaded
                && document.dirty
                && document.conflict.is_none()
                && document.server.is_some()
                && document.save_deadline.is_none()
                && in_flight_write.as_ref() != Some(&scope)
            {
                document.save_deadline = Some(now);
                changed = true;
            }
        }
        for scope in to_load {
            let mut enqueue = false;
            if let Some(document) = self.session.docs.get_mut(&scope) {
                if !document.loaded && !document.loading {
                    document.loading = true;
                    document.load_failed_at = None;
                    enqueue = true;
                }
            }
            if enqueue {
                self.session.sync.enqueue_read(scope);
                changed = true;
            }
        }
        changed
    }

    fn apply_result(
        &mut self,
        kind: sync::OpKind,
        result: Result<wire::Reply, String>,
        now: Instant,
    ) -> bool {
        match (kind, result) {
            (sync::OpKind::Read { scope }, Ok(wire::Reply::Current(note))) => {
                self.apply_read_ok(scope, note, now)
            }
            (sync::OpKind::Write { scope }, Ok(wire::Reply::Current(note))) => {
                self.apply_write_ok(scope, note, now)
            }
            (sync::OpKind::Write { .. }, Ok(wire::Reply::Conflict(note)))
            | (sync::OpKind::Read { .. }, Ok(wire::Reply::Conflict(note)))
            | (sync::OpKind::Transfer { .. }, Ok(wire::Reply::Conflict(note)))
            | (sync::OpKind::Restore { .. }, Ok(wire::Reply::Conflict(note))) => {
                self.apply_conflict(note)
            }
            (sync::OpKind::Transfer { remove, .. }, Ok(wire::Reply::Pair(from, to))) => {
                self.apply_transfer_ok(from, to, remove, now)
            }
            (sync::OpKind::Restore { scope, id }, Ok(wire::Reply::Current(note))) => {
                self.apply_restore_ok(scope, id, note, now)
            }
            (sync::OpKind::Trash, Ok(wire::Reply::Trash { item, total })) => {
                self.trash = item;
                self.trash_total = total;
                let status = if self.trash.is_some() {
                    "Moved to trash"
                } else {
                    "Nothing to trash"
                };
                self.set_status(status);
                true
            }
            (sync::OpKind::Delete, Ok(wire::Reply::Done)) => {
                self.set_status("Deleted permanently");
                true
            }
            (sync::OpKind::Insert, Ok(wire::Reply::Done)) => {
                self.set_status("Inserted");
                true
            }
            (kind, Err(error)) => self.apply_error(kind, error, now),
            (_, Ok(_)) => {
                self.set_status("Unexpected notes reply");
                true
            }
        }
    }

    fn apply_read_ok(&mut self, scope: wire::Scope, note: wire::Note, now: Instant) -> bool {
        let status: String;
        let mut conflict = None;
        {
            let Some(document) = self.session.docs.get_mut(&scope) else {
                return true;
            };
            document.loading = false;
            document.load_failed_at = None;
            let had_dirty = document.dirty;
            let pending = std::mem::take(&mut document.pending_append);
            let local = document.editor.note_text().to_owned();
            document.loaded = true;
            document.server = Some(note.clone());
            if had_dirty && local != document.baseline && local != note.text {
                if !pending.is_empty() {
                    let mut candidate = local;
                    candidate.push_str(&pending.concat());
                    if !(candidate.len() <= wire::MAX_TEXT
                        && replace_note_text(&mut document.editor, candidate))
                    {
                        document.pending_append = pending;
                    }
                }
                document.set_baseline(note.text.clone());
                document.dirty = true;
                document.save_deadline = None;
                document.conflict = Some(note.clone());
                conflict = Some(note.clone());
                status = "Conflict: choose local or server".to_owned();
            } else {
                let base = if had_dirty { local } else { note.text.clone() };
                let base_applied = if base.as_str() == document.editor.note_text() {
                    true
                } else {
                    replace_note_text(&mut document.editor, base.clone())
                };
                let mut rejected = false;
                if !pending.is_empty() {
                    if base_applied {
                        let mut combined = base.clone();
                        combined.push_str(&pending.concat());
                        if combined.len() <= wire::MAX_TEXT
                            && replace_note_text(&mut document.editor, combined)
                        {
                            // Pending append was consumed with the server read.
                        } else {
                            document.pending_append = pending;
                            rejected = true;
                        }
                    } else {
                        document.pending_append = pending;
                        rejected = true;
                    }
                }
                document.set_baseline(note.text.clone());
                let differs = document.editor.note_text() != document.baseline;
                if !base_applied && !rejected {
                    document.dirty = true;
                    document.save_deadline = None;
                    document.conflict = Some(note.clone());
                    conflict = Some(note.clone());
                    status = "Conflict: choose local or server".to_owned();
                } else {
                    document.dirty = differs;
                    if rejected {
                        document.save_deadline = if differs {
                            Some(now + SAVE_DEBOUNCE)
                        } else {
                            None
                        };
                        status = "Append rejected; text kept".to_owned();
                    } else if differs {
                        document.save_deadline = Some(now + SAVE_DEBOUNCE);
                        status = "Unsaved changes".to_owned();
                    } else {
                        document.save_deadline = None;
                        status = String::new();
                    }
                }
            }
        }
        if let Some(note) = conflict {
            if self.conflict.is_none() {
                self.conflict = Some(note);
            }
        }
        self.set_status(&status);
        true
    }

    fn apply_write_ok(&mut self, scope: wire::Scope, note: wire::Note, now: Instant) -> bool {
        let mut status = "Saved".to_owned();
        if let Some(document) = self.session.docs.get_mut(&scope) {
            document.server = Some(note.clone());
            document.conflict = None;
            document.set_baseline(note.text.clone());
            let local = document.editor.note_text().to_owned();
            if local == note.text {
                document.dirty = false;
                document.save_deadline = None;
            } else {
                document.dirty = true;
                if local.len() > wire::MAX_TEXT {
                    document.save_deadline = None;
                    status = format!("Note exceeds {} KiB; draft kept", wire::MAX_TEXT / 1024);
                } else {
                    document.save_deadline = Some(now + SAVE_DEBOUNCE);
                    status = "Unsaved changes".to_owned();
                }
            }
        }
        if self
            .conflict
            .as_ref()
            .is_some_and(|conflict| conflict.scope == scope)
        {
            self.conflict = None;
            self.promote_conflict();
        }
        self.set_status(&status);
        true
    }

    fn apply_conflict(&mut self, note: wire::Note) -> bool {
        let scope = note.scope.clone();
        let mut status = "Conflict: choose local or server".to_owned();
        let mut show_conflict = false;
        if let Some(document) = self.session.docs.get_mut(&scope) {
            document.server = Some(note.clone());
            let local = document.editor.note_text().to_owned();
            if local == note.text {
                document.set_baseline(note.text.clone());
                document.dirty = false;
                document.save_deadline = None;
                document.conflict = None;
                status = "Updated from server".to_owned();
            } else {
                document.set_baseline(note.text.clone());
                document.dirty = true;
                document.save_deadline = None;
                document.conflict = Some(note.clone());
                show_conflict = true;
            }
        } else {
            show_conflict = true;
        }
        self.session.sync.remove_writes(&scope);
        if show_conflict && self.conflict.is_none() {
            self.conflict = Some(note);
        }
        self.set_status(&status);
        true
    }

    fn apply_server_update(&mut self, note: wire::Note) -> bool {
        let scope = note.scope.clone();
        let mut conflict = false;
        if let Some(document) = self.session.docs.get_mut(&scope) {
            let local = document.editor.note_text().to_owned();
            let dirty = document.dirty && local != document.baseline;
            document.server = Some(note.clone());
            let applied = if dirty && local != note.text {
                false
            } else if local != note.text {
                replace_note_text(&mut document.editor, note.text.clone())
            } else {
                true
            };
            if !applied {
                document.set_baseline(note.text.clone());
                document.dirty = true;
                document.save_deadline = None;
                document.conflict = Some(note.clone());
                conflict = true;
            } else {
                document.set_baseline(note.text.clone());
                document.dirty = false;
                document.save_deadline = None;
                document.conflict = None;
            }
        }
        if conflict {
            self.session.sync.remove_writes(&scope);
            if self.conflict.is_none() {
                self.conflict = Some(note);
            }
        }
        conflict
    }

    fn apply_transfer_ok(
        &mut self,
        from: wire::Note,
        to: wire::Note,
        remove: bool,
        _now: Instant,
    ) -> bool {
        let from_conflict = self.apply_server_update(from);
        let to_conflict = self.apply_server_update(to);
        let status = if from_conflict || to_conflict {
            "Transferred; resolve the note conflict".to_owned()
        } else if remove {
            "Moved note text".to_owned()
        } else {
            "Copied note text".to_owned()
        };
        self.set_status(&status);
        true
    }

    fn apply_restore_ok(
        &mut self,
        _scope: wire::Scope,
        id: String,
        note: wire::Note,
        _now: Instant,
    ) -> bool {
        let conflict = self.apply_server_update(note);
        if self.trash.as_ref().is_some_and(|trash| trash.id == id) {
            self.trash = None;
            self.trash_total = self.trash_total.saturating_sub(1);
        }
        let status = if conflict {
            "Restored; resolve the note conflict".to_owned()
        } else {
            "Restored into note".to_owned()
        };
        self.set_status(&status);
        true
    }

    fn apply_error(&mut self, kind: sync::OpKind, error: String, _now: Instant) -> bool {
        match kind {
            sync::OpKind::Read { scope } => {
                if let Some(document) = self.session.docs.get_mut(&scope) {
                    document.loading = false;
                    document.load_failed_at = Some(Instant::now() + Duration::from_secs(2));
                }
                self.set_status(&format!("Load failed: {error}"));
            }
            sync::OpKind::Write { scope } => {
                if let Some(document) = self.session.docs.get_mut(&scope) {
                    let local = document.editor.note_text();
                    let server_differs = document
                        .server
                        .as_ref()
                        .is_some_and(|server| server.text != local);
                    document.dirty = local != document.baseline || server_differs;
                    document.save_deadline = None;
                }
                self.set_status(&format!("Save failed: {error}"));
            }
            sync::OpKind::Transfer { .. } => {
                self.set_status(&format!("Transfer failed: {error}"));
            }
            sync::OpKind::Trash => {
                self.set_status(&format!("Trash failed: {error}"));
            }
            sync::OpKind::Restore { .. } => {
                self.set_status(&format!("Restore failed: {error}"));
            }
            sync::OpKind::Delete => {
                self.set_status(&format!("Delete failed: {error}"));
            }
            sync::OpKind::Insert => {
                self.set_status(&format!("Insert failed: {error}"));
            }
        }
        true
    }
}

impl Panel {
    fn has_unsynced_note(&self) -> bool {
        session_has_unsynced(&self.session)
            || self
                .endpoints
                .values()
                .any(|stored| session_has_unsynced(&stored.session))
    }

    fn preserve_note_drafts_to(&self, root: &Path) -> Vec<(String, std::io::Result<PathBuf>)> {
        let mut sessions: Vec<(String, &Session)> = Vec::new();
        if let Some(endpoint) = &self.endpoint {
            sessions.push((endpoint.storage_key(), &self.session));
        } else if session_has_unsynced(&self.session) {
            sessions.push(("unbound".to_owned(), &self.session));
        }
        let mut stored: Vec<_> = self.endpoints.iter().collect();
        stored.sort_by_key(|(endpoint, _)| endpoint.storage_key());
        for (endpoint, session) in stored {
            sessions.push((endpoint.storage_key(), &session.session));
        }
        let mut drafts = Vec::new();
        for (endpoint_key, session) in sessions {
            let mut docs: Vec<(&wire::Scope, &Document)> = session
                .docs
                .iter()
                .filter(|(scope, document)| {
                    document_unsynced(document) || session.sync.has_pending_write(scope)
                })
                .collect();
            docs.sort_by_key(|entry| scope_label(entry.0));
            for (scope, document) in docs {
                let label = format!("{endpoint_key} {}", scope_label(scope));
                let title = format!("panel-note-v1:{endpoint_key}:{}", scope_label(scope));
                let draft_scope = crate::client::draft::scope(&endpoint_key, &title);
                let text = document_draft_text(document);
                let result = crate::client::draft::write(root, draft_scope, [0u8; 32], 0, &text);
                drafts.push((label, result));
            }
        }
        drafts
    }
}

impl ClientShellState {
    pub(crate) fn notes_dirty(&self) -> bool {
        self.notes.has_unsynced_note()
    }

    pub(crate) fn preserve_note_drafts(&self) -> Vec<(String, std::io::Result<PathBuf>)> {
        self.notes
            .preserve_note_drafts_to(&crate::client::draft::root())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::endpoint::ProfileId;

    fn note(scope: wire::Scope, version: u64, text: &str) -> wire::Note {
        wire::Note {
            scope,
            key: "stable-key".to_owned(),
            version,
            text: text.to_owned(),
        }
    }

    fn ssh_endpoint() -> ClientEndpointId {
        ClientEndpointId::Ssh(
            ProfileId::parse("0123456789abcdef0123456789abcdef").expect("profile"),
        )
    }

    #[test]
    fn append_waits_for_read_then_schedules_autosave() {
        let mut panel = Panel::default();
        panel.bind(&ClientEndpointId::Local);
        let scope = wire::Scope::Global;
        panel.load(scope.clone());
        panel.append(scope.clone(), " tail".to_owned());
        let before = panel
            .editor(&scope)
            .map(|editor| editor.note_text().to_owned())
            .unwrap_or_default();
        assert_eq!(before, "");

        let now = Instant::now();
        panel.apply_result(
            sync::OpKind::Read {
                scope: scope.clone(),
            },
            Ok(wire::Reply::Current(note(scope.clone(), 1, "head"))),
            now,
        );
        let after = panel
            .editor(&scope)
            .map(|editor| editor.note_text().to_owned())
            .unwrap_or_default();
        assert_eq!(after, "head tail");
        let document = panel.session.docs.get(&scope).expect("document");
        assert!(document.dirty);
        let deadline = document.save_deadline.expect("autosave deadline");
        assert!(deadline > now);
        assert!(!panel.collect_due_writes(now + Duration::from_secs(1)));
        panel.flush_scheduled_notes();
        assert_eq!(
            panel.session.sync.queued_write_text(&scope).as_deref(),
            Some("head tail")
        );
    }

    #[test]
    fn conflict_keeps_local_draft_and_resolves_with_latest_version() {
        let mut panel = Panel::default();
        panel.bind(&ClientEndpointId::Local);
        let scope = wire::Scope::Tab("tab_1".to_owned());
        panel.load(scope.clone());
        let now = Instant::now();
        panel.apply_result(
            sync::OpKind::Read {
                scope: scope.clone(),
            },
            Ok(wire::Reply::Current(note(scope.clone(), 1, "base"))),
            now,
        );
        if let Some(editor) = panel.editor(&scope) {
            editor.note_replace("local".to_owned());
        }
        panel.changed(&scope);
        assert!(panel.session.sync.queued_write_text(&scope).is_none());

        panel.apply_result(
            sync::OpKind::Write {
                scope: scope.clone(),
            },
            Ok(wire::Reply::Conflict(note(scope.clone(), 2, "server"))),
            now,
        );
        assert_eq!(
            panel.conflict.as_ref().map(|entry| entry.text.as_str()),
            Some("server")
        );
        let local = panel
            .editor(&scope)
            .map(|editor| editor.note_text().to_owned())
            .unwrap_or_default();
        assert_eq!(local, "local");
        assert!(panel
            .session
            .docs
            .get(&scope)
            .is_some_and(|document| document.dirty));

        panel.resolve(true);
        assert!(panel.conflict.is_none());
        let document = panel.session.docs.get(&scope).expect("document");
        assert_eq!(
            document.server.as_ref().map(|server| server.version),
            Some(2)
        );
        let queued = panel
            .session
            .sync
            .queued_write_note(&scope)
            .expect("queued write");
        assert_eq!(queued.version, 2);
        assert_eq!(queued.text, "local");
    }

    #[test]
    fn endpoint_switch_isolates_drafts_and_status() {
        let mut panel = Panel::default();
        let local = ClientEndpointId::Local;
        let remote = ssh_endpoint();
        let scope = wire::Scope::Workspace("ws_1".to_owned());

        panel.bind(&local);
        panel.load(scope.clone());
        let now = Instant::now();
        panel.apply_result(
            sync::OpKind::Read {
                scope: scope.clone(),
            },
            Ok(wire::Reply::Current(note(scope.clone(), 1, "local-base"))),
            now,
        );
        if let Some(editor) = panel.editor(&scope) {
            editor.note_replace("local draft".to_owned());
        }
        panel.changed(&scope);
        panel.status = "local status".to_owned();

        panel.bind(&remote);
        assert!(panel.editor(&scope).is_none());
        assert_eq!(panel.status, "");
        panel.load(scope.clone());
        panel.apply_result(
            sync::OpKind::Read {
                scope: scope.clone(),
            },
            Ok(wire::Reply::Current(note(scope.clone(), 3, "remote-base"))),
            now,
        );
        let remote_text = panel
            .editor(&scope)
            .map(|editor| editor.note_text().to_owned())
            .unwrap_or_default();
        assert_eq!(remote_text, "remote-base");

        panel.bind(&local);
        assert_eq!(panel.status, "local status");
        let local_text = panel
            .editor(&scope)
            .map(|editor| editor.note_text().to_owned())
            .unwrap_or_default();
        assert_eq!(local_text, "local draft");
        assert!(panel
            .session
            .docs
            .get(&scope)
            .is_some_and(|document| document.dirty));

        panel.bind(&remote);
        let remote_again = panel
            .editor(&scope)
            .map(|editor| editor.note_text().to_owned())
            .unwrap_or_default();
        assert_eq!(remote_again, "remote-base");
    }

    fn has_command(panel: &Panel, wanted: fn(&wire::Command) -> bool) -> bool {
        panel.session.sync.queued_commands().iter().any(wanted)
    }

    #[test]
    fn transfer_and_restore_require_synced_documents_without_pending_writes() {
        let mut panel = Panel::default();
        panel.bind(&ClientEndpointId::Local);
        let from = wire::Scope::Global;
        let to = wire::Scope::Tab("tab_1".to_owned());
        let now = Instant::now();
        panel.load(from.clone());
        panel.load(to.clone());
        panel.apply_result(
            sync::OpKind::Read {
                scope: from.clone(),
            },
            Ok(wire::Reply::Current(note(from.clone(), 1, "base"))),
            now,
        );
        panel.apply_result(
            sync::OpKind::Read { scope: to.clone() },
            Ok(wire::Reply::Current(note(to.clone(), 1, "dest"))),
            now,
        );

        if let Some(editor) = panel.editor(&from) {
            editor.note_replace("draft".to_owned());
        }
        panel.changed(&from);
        panel.transfer(from.clone(), to.clone(), 0, 4, false);
        assert!(!has_command(&panel, |command| matches!(
            command,
            wire::Command::Transfer { .. }
        )));
        assert!(panel.status.contains("Save"));
        assert!(panel.status.contains("retry"));

        if let Some(editor) = panel.editor(&to) {
            editor.note_replace("target draft".to_owned());
        }
        panel.changed(&to);
        panel.restore("trash-1".to_owned(), to.clone());
        assert!(!has_command(&panel, |command| matches!(
            command,
            wire::Command::Restore { .. }
        )));
        assert!(panel.status.contains("Save"));
        assert!(panel.status.contains("retry"));

        let mut pending = Panel::default();
        pending.bind(&ClientEndpointId::Local);
        pending.load(from.clone());
        pending.load(to.clone());
        pending.apply_result(
            sync::OpKind::Read {
                scope: from.clone(),
            },
            Ok(wire::Reply::Current(note(from.clone(), 1, "base"))),
            now,
        );
        pending.apply_result(
            sync::OpKind::Read { scope: to.clone() },
            Ok(wire::Reply::Current(note(to.clone(), 1, "dest"))),
            now,
        );
        assert!(pending
            .session
            .sync
            .enqueue_write(note(from.clone(), 1, "base")));
        pending.transfer(from.clone(), to.clone(), 0, 4, false);
        assert!(!has_command(&pending, |command| matches!(
            command,
            wire::Command::Transfer { .. }
        )));
        assert!(pending.status.contains("Save"));
        assert!(pending.status.contains("retry"));
        assert!(pending
            .session
            .sync
            .enqueue_write(note(to.clone(), 1, "dest")));
        pending.restore("trash-2".to_owned(), to.clone());
        assert!(!has_command(&pending, |command| matches!(
            command,
            wire::Command::Restore { .. }
        )));
        assert!(pending.status.contains("Save"));
        assert!(pending.status.contains("retry"));
    }

    #[test]
    fn write_success_keeps_newer_input_and_schedules_another_save() {
        let mut panel = Panel::default();
        panel.bind(&ClientEndpointId::Local);
        let scope = wire::Scope::Global;
        let now = Instant::now();
        panel.load(scope.clone());
        panel.apply_result(
            sync::OpKind::Read {
                scope: scope.clone(),
            },
            Ok(wire::Reply::Current(note(scope.clone(), 1, "base"))),
            now,
        );
        if let Some(editor) = panel.editor(&scope) {
            editor.note_replace("first".to_owned());
        }
        panel.changed(&scope);
        let deadline = panel
            .session
            .docs
            .get(&scope)
            .and_then(|document| document.save_deadline)
            .expect("first save deadline");
        assert!(panel.collect_due_writes(deadline));
        if let Some(editor) = panel.editor(&scope) {
            editor.note_replace("second".to_owned());
        }
        panel.changed(&scope);
        panel.apply_result(
            sync::OpKind::Write {
                scope: scope.clone(),
            },
            Ok(wire::Reply::Current(note(scope.clone(), 2, "first"))),
            now,
        );
        let document = panel.session.docs.get(&scope).expect("document");
        assert_eq!(document.editor.note_text(), "second");
        assert!(document.dirty);
        assert_eq!(
            document.server.as_ref().map(|server| server.version),
            Some(2)
        );
        let deadline = document.save_deadline.expect("next save deadline");
        assert!(panel.collect_due_writes(deadline));
        let queued = panel
            .session
            .sync
            .queued_write_note(&scope)
            .expect("queued save");
        assert_eq!(queued.version, 2);
        assert_eq!(queued.text, "second");
    }

    #[test]
    fn append_rejected_by_editor_is_retained_and_reported() {
        let rejected = ["\u{0007}".to_owned(), "x".repeat(wire::MAX_TEXT + 1)];
        for text in rejected {
            let mut panel = Panel::default();
            panel.bind(&ClientEndpointId::Local);
            let scope = wire::Scope::Global;
            let now = Instant::now();
            panel.load(scope.clone());
            panel.apply_result(
                sync::OpKind::Read {
                    scope: scope.clone(),
                },
                Ok(wire::Reply::Current(note(scope.clone(), 1, "base"))),
                now,
            );
            panel.append(scope.clone(), text.clone());
            let document = panel.session.docs.get(&scope).expect("document");
            assert_eq!(document.editor.note_text(), "base");
            assert!(!document.dirty);
            assert!(document.pending_append.contains(&text));
            assert!(panel.status.contains("Append rejected"));
        }
    }

    #[test]
    fn note_drafts_cover_all_endpoints_pending_and_stay_manual() {
        let root =
            std::env::temp_dir().join(format!("herdr-note-draft-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut panel = Panel::default();
        let local = ClientEndpointId::Local;
        let remote = ssh_endpoint();
        let now = Instant::now();

        panel.bind(&local);
        let global = wire::Scope::Global;
        panel.load(global.clone());
        panel.apply_result(
            sync::OpKind::Read {
                scope: global.clone(),
            },
            Ok(wire::Reply::Current(note(global.clone(), 1, "base"))),
            now,
        );
        if let Some(editor) = panel.editor(&global) {
            editor.note_replace("local draft".to_owned());
        }
        panel.changed(&global);
        let tab = wire::Scope::Tab("tab_1".to_owned());
        panel.append(tab, "pending append".to_owned());

        panel.bind(&remote);
        let workspace = wire::Scope::Workspace("ws_1".to_owned());
        panel.load(workspace.clone());
        panel.apply_result(
            sync::OpKind::Read {
                scope: workspace.clone(),
            },
            Ok(wire::Reply::Current(note(
                workspace.clone(),
                1,
                "remote base",
            ))),
            now,
        );
        if let Some(editor) = panel.editor(&workspace) {
            editor.note_replace("remote draft".to_owned());
        }
        panel.changed(&workspace);
        assert!(panel.has_unsynced_note());

        let drafts = panel.preserve_note_drafts_to(&root);
        assert_eq!(drafts.len(), 3);
        let mut found_local = false;
        let mut found_remote = false;
        let mut found_pending = false;
        for (label, result) in drafts {
            let path = result.expect("draft written");
            assert!(path.starts_with(&root));
            let text = std::fs::read_to_string(&path).expect("draft text");
            if label.starts_with("local ") && text == "local draft" {
                found_local = true;
            }
            if label.starts_with("ssh:") && text == "remote draft" {
                found_remote = true;
            }
            if label.starts_with("local ") && text == "pending append" {
                found_pending = true;
            }
        }
        assert!(found_local && found_remote && found_pending);
        let _ = std::fs::remove_dir_all(&root);
    }
}
