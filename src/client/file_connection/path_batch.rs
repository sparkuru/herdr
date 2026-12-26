//! One drop is one request. Never split, defer or replay a paste.
use super::*;
use crate::protocol::files::PathSelection;

impl FileConnection {
    pub(super) fn send_path_batch(
        &mut self,
        endpoints: &mut EndpointRegistry,
        shell: &ClientShellState,
        supported: bool,
        selections: Vec<PathSelection>,
    ) {
        let focused = shell.dock_is_focused()
            && shell.remote_dock_snapshot().is_some_and(|snapshot| {
                self.identity.as_ref().is_some_and(|(generation, boot)| {
                    shell.files_generation() == Some(*generation) && boot == &snapshot.boot_id
                }) && self.focus.is_some()
                    && self.focus == snapshot.focused_pane_id
                    && self.workspace.is_some()
                    && self.workspace == snapshot.focused_workspace_id
            });
        match self.path_batch_action(supported, focused, selections) {
            Ok(action) => self.send(endpoints, action),
            Err(message) => self.browser.path_notice(message),
        }
    }

    fn path_batch_action(
        &self,
        supported: bool,
        focused: bool,
        selections: Vec<PathSelection>,
    ) -> Result<Action, &'static str> {
        if !supported {
            return Err("Server lacks multiple path insertion");
        }
        let token = self
            .token
            .filter(|_| {
                focused
                    && self.pending.is_none()
                    && self.hidden_token.is_none()
                    && self.pinned == self.browser.pinned()
            })
            .ok_or("Target changed or busy")?;
        if selections.len() < 2
            || selections
                .iter()
                .any(|s| !s.absolute || !s.insert || !crate::remote_files::valid(&s.path))
        {
            return Err("Invalid path selection");
        }
        Ok(Action::PathBatch {
            token,
            paths: selections.into_iter().map(|s| s.path).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_files_path_batch_old_endpoint_and_stale_context_never_fall_back() {
        let mut connection = FileConnection {
            token: Some(23),
            ..Default::default()
        };
        let selections = || {
            ["z z", "dir/a'b"]
                .into_iter()
                .map(|path| PathSelection {
                    path: path.into(),
                    absolute: true,
                    insert: true,
                })
                .collect::<Vec<_>>()
        };
        let action = connection
            .path_batch_action(true, true, selections())
            .unwrap();
        let request = Request {
            id: 42,
            boot: "server".into(),
            action,
        };
        let json = serde_json::to_string(&request).unwrap();
        let decoded: Request = serde_json::from_str(&json).unwrap();
        assert!(
            matches!(decoded.action, Action::PathBatch { token: 23, paths }
            if paths == ["z z", "dir/a'b"])
        );
        for (supported, focused) in [(false, true), (true, false)] {
            assert!(connection
                .path_batch_action(supported, focused, selections())
                .is_err());
        }
        let mut mixed = selections();
        mixed[1].insert = false;
        assert!(connection.path_batch_action(true, true, mixed).is_err());
        connection.hidden_token = Some(23);
        assert!(connection
            .path_batch_action(true, true, selections())
            .is_err());
        connection.hidden_token = None;
        connection.identity = Some((7, "server".into()));
        connection.pending = Some((request, connection.browser.revision(), Instant::now()));
        assert!(connection
            .path_batch_action(true, true, selections())
            .is_err());
        let receipt = || Reply {
            id: 42,
            result: Ok(Payload::PathQueued),
        };
        connection.receive(6, receipt());
        assert!(connection.pending.is_some());
        connection.receive(7, receipt());
        assert!(connection.pending.is_none());
        assert!(connection.clipboard.is_none());
    }
}
