//! Visible editor refreshes borrow the idle browser read channel. A foreground
//! browse always preempts a poll, as both share one cancellation slot on the host.
use super::*;
use std::collections::VecDeque;

const INTERVAL: Duration = Duration::from_secs(1);
pub(in crate::client) const PAUSED: &str = "Refresh paused · return to the source pane and folder";
pub(in crate::client) const UNAVAILABLE: &str = "Refresh unavailable · check file and permissions";

pub(in crate::client) struct Target {
    pub(in crate::client) id: u64,
    pub(in crate::client) origin: String,
    pub(in crate::client) staged: Option<bool>,
    pub(in crate::client) version: String,
}

#[derive(Clone)]
pub(in crate::client) enum Update {
    Document(Vec<u8>, String),
    Patch(String),
    Message(&'static str),
}

pub(in crate::client) fn same_origin(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (Ok(mut a), Ok(b)) = (
        serde_json::from_str::<Source>(a),
        serde_json::from_str::<Source>(b),
    ) else {
        return false;
    };
    // A return to this pane can renew the grant. Never use this comparison
    // to authorize a read or save.
    a.token = b.token;
    a == b
}

// A drop may select an existing tab, never renew its authorization.
pub(in crate::client) fn matches_drop(
    origin: &str,
    shell: &ClientShellState,
    local: bool,
    root: &str,
    path: &str,
) -> bool {
    let (Ok(source), Some(snapshot)) = (
        serde_json::from_str::<Source>(origin),
        shell.remote_dock_snapshot(),
    ) else {
        return false;
    };
    shell.files_generation() == Some(source.generation)
        && snapshot.boot_id == source.boot
        && snapshot.focused_workspace_id.as_ref() == Some(&source.workspace)
        && snapshot.focused_pane_id.as_ref() == Some(&source.pane)
        && source.local == local
        && source.root == root
        && source.path == path
}

struct Pending {
    id: u64,
    target: Target,
    source: Source,
    reply: Option<Result<Payload, String>>,
}

#[derive(Default)]
pub(in crate::client::file_connection) struct Live {
    pending: Option<Pending>,
    queue: VecDeque<Target>,
    next: Option<Instant>,
}

impl Live {
    pub(in crate::client::file_connection) fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|deadline| now >= deadline)
    }

    pub(in crate::client::file_connection) fn preempt(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.queue.push_front(pending.target);
            self.next = Some(Instant::now() + Duration::from_millis(100));
        }
    }

    pub(in crate::client::file_connection) fn expects(&self, generation: u64, id: u64) -> bool {
        self.pending.as_ref().is_some_and(|pending| {
            pending.source.generation == generation && pending.id == id && pending.reply.is_none()
        })
    }

    pub(in crate::client::file_connection) fn receive(&mut self, reply: Reply) {
        if let Some(pending) = self.pending.as_mut() {
            pending.reply = Some(reply.result);
            self.next = Some(Instant::now());
        }
    }
}

impl Source {
    fn for_read(&mut self, files: &FileConnection) -> bool {
        // Hiding the tree parks its token, while the visible editor remains open.
        let Some(token) = files.token.or(files.hidden_token) else {
            return false;
        };
        if files
            .identity
            .as_ref()
            .is_none_or(|(generation, boot)| self.generation != *generation || self.boot != *boot)
            || files.workspace.as_ref() != Some(&self.workspace)
            || files.focus.as_ref() != Some(&self.pane)
            || self.local != files.browser.local
            || self.root != files.browser.document_root()
            || self.root.is_empty()
            || files.pinned != files.browser.pinned()
            || !crate::remote_files::valid(&self.path)
        {
            return false;
        }
        self.token = token;
        true
    }
}

impl FileConnection {
    pub(in crate::client::file_connection) fn diff_origin(
        &self,
        token: u64,
        query: &Query,
    ) -> Option<(String, bool)> {
        let Query::Diff { path, staged } = query else {
            return None;
        };
        let (generation, boot) = self.identity.as_ref()?;
        let source = Source {
            local: self.browser.local,
            boot: boot.clone(),
            workspace: self.workspace.clone()?,
            pane: self.focus.clone()?,
            root: self.browser.document_root().into(),
            path: path.clone(),
            generation: *generation,
            token,
        };
        Some((serde_json::to_string(&source).ok()?, *staged))
    }

    fn live_update(&mut self, pending: &mut Pending) -> Update {
        let unavailable = Update::Message(UNAVAILABLE);
        let source = &pending.source;
        match (pending.target.staged, pending.reply.take()) {
            (None, Some(Ok(Payload::Edit(response)))) => match decode_document(response) {
                Ok((path, bytes, version)) if path == source.path => {
                    Update::Document(bytes, version)
                }
                _ => unavailable,
            },
            (
                Some(staged),
                Some(Ok(Payload::Data(files::Data::Diff {
                    lines,
                    truncated,
                    changes,
                }))),
            ) => {
                if !self.browser.live_diff_status(&source.path, staged, changes) {
                    return Update::Patch("Change no longer present".into());
                }
                let mut text = lines.join("\n");
                text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
                if truncated {
                    text.push_str("\n[truncated]");
                }
                Update::Patch(text)
            }
            _ => unavailable,
        }
    }

    pub(in crate::client::file_connection) fn drive_live(
        &mut self,
        shell: &mut ClientShellState,
        endpoints: &mut EndpointRegistry,
        now: Instant,
        editing: bool,
        diff: bool,
        outcome: &mut ClientShellInput,
    ) {
        if self.live.next.is_some_and(|deadline| deadline > now) {
            return;
        }
        if let Some(mut pending) = self.live.pending.take() {
            let token = pending.source.token;
            if pending.source.for_read(self) && token == pending.source.token {
                let update = self.live_update(&mut pending);
                // One read can service multiple visible views of this exact source.
                // Each view still checks its own reader identity and baseline.
                self.live.queue.retain(|other| {
                    if other.staged != pending.target.staged
                        || !same_origin(&other.origin, &pending.target.origin)
                    {
                        return true;
                    }
                    outcome.repaint |= shell.refresh_editor(other, update.clone());
                    false
                });
                outcome.repaint |= shell.refresh_editor(&pending.target, update);
            }
            if self.live.queue.is_empty() {
                self.live.next = Some(now + INTERVAL);
                return;
            }
        }
        if self.pending.is_some() || self.editor.active.is_some() || self.search.is_some() {
            self.live.next = Some(now + Duration::from_millis(100));
            return;
        }
        let visible = shell.live_editor_targets();
        self.live.queue.retain(|key| {
            visible
                .iter()
                .any(|v| v.id == key.id && v.version == key.version)
        });
        if self.live.queue.is_empty() {
            self.live.queue.extend(visible);
        }
        self.live.next = None;
        while let Some(target) = self.live.queue.pop_front() {
            let Ok(mut source) = serde_json::from_str::<Source>(&target.origin) else {
                continue;
            };
            if !source.for_read(self) {
                outcome.repaint |= shell.refresh_editor(&target, Update::Message(PAUSED));
                continue;
            }
            let token = source.token;
            let path = source.path.clone();
            let action = match target.staged {
                Some(staged) if diff => Action::Fetch {
                    token,
                    query: Query::Diff { path, staged },
                },
                None if editing => Action::Edit {
                    token,
                    step: Step::Open { path },
                },
                _ => continue,
            };
            self.send(endpoints, action);
            self.live.next = Some(now + INTERVAL);
            if let Some((request, _, deadline)) = self.pending.take() {
                self.live.pending = Some(Pending {
                    id: request.id,
                    target,
                    source,
                    reply: None,
                });
                self.live.next = Some(deadline);
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_live_requests_recheck_pane_root_generation_and_parked_token() {
        let mut files = FileConnection {
            identity: Some((1, "boot".into())),
            hidden_token: Some(76),
            focus: Some("pane".into()),
            workspace: Some("workspace".into()),
            ..Default::default()
        };
        files.browser.set_root("/repo".into());
        let query = Query::Diff {
            path: "file".into(),
            staged: false,
        };
        let (origin, _) = files.diff_origin(42, &query).unwrap();
        let mut source: Source = serde_json::from_str(&origin).unwrap();
        assert!(source.for_read(&files));
        assert_eq!(source.token, 76);
        assert!(
            !source.matches(&files),
            "parked reads cannot authorize writes"
        );
        files.browser.set_root("/elsewhere".into());
        assert!(!source.for_read(&files));
        files.browser.set_root("/repo".into());
        files.focus = Some("other".into());
        assert!(!source.for_read(&files));
        files.focus = Some("pane".into());
        files.identity = Some((2, "boot".into()));
        assert!(!source.for_read(&files));
        let (after_reconnect, _) = files.diff_origin(76, &query).unwrap();
        assert!(!same_origin(&origin, &after_reconnect));
    }
}
