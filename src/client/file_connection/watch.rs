//! Independent long poll, including for pinned SSH roots without a cwd timer.
//! A reply consumes its request ID. Only reconcile can grant another reply.
use super::*;
use crate::client::endpoint::ClientEndpointId;

pub(super) struct Subscription {
    token: u64,
    tree: u64,
    paths: Vec<String>,
    id: u64,
    pending: Option<u64>,
    deadline: Instant,
    retry: bool,
}

impl Subscription {
    pub(super) fn due(&self, now: Instant) -> bool {
        now >= self.deadline
    }

    fn request(
        &self,
        endpoints: &mut EndpointRegistry,
        boot: &str,
        directories: Option<Vec<String>>,
    ) -> Option<u64> {
        let id = next_id();
        let data = serde_json::to_string(&Request {
            boot: boot.to_owned(),
            id,
            action: Action::Watch {
                token: self.token,
                subscription: self.id,
                directories,
            },
        })
        .ok()?;
        if data.len() > files::REQUEST_LIMIT {
            return None;
        }
        let message = ClientMessage::EndpointControl {
            kind: files::REQUEST.into(),
            data,
        };
        (endpoints.send_to(&ClientEndpointId::Local, &message) == EndpointSendOutcome::Sent)
            .then_some(id)
    }
}

impl FileConnection {
    pub(super) fn stop_watch(&mut self, endpoints: &mut EndpointRegistry) {
        let Some(old) = self.subscription.take() else {
            return;
        };
        self.browser.clear_invalidations();
        if let Some((generation, boot)) = &self.identity {
            if endpoints
                .connection(&ClientEndpointId::Local)
                .is_some_and(|c| c.generation == *generation)
            {
                old.request(endpoints, boot, Some(Vec::new()));
            }
        }
    }

    pub(super) fn receive_watch(&mut self, generation: u64, reply: &Reply) -> bool {
        let Some(s) = &mut self.subscription else {
            return false;
        };
        if s.pending != Some(reply.id) || self.identity.as_ref().map(|v| v.0) != Some(generation) {
            return false;
        }
        s.pending = None;
        if self.token != Some(s.token) || self.browser.watch_tree() != Some(s.tree) {
            return true;
        }
        match &reply.result {
            Ok(Payload::Invalidated(paths)) if paths.len() <= s.paths.len() => {
                s.retry = false;
                self.browser.invalidate_directories(paths, &s.paths);
            }
            _ => {
                // Registration may race removal of an expanded child. Repair
                // the tree once, never turn persistent failure into list polling.
                if !s.retry {
                    self.browser.invalidate_directories(&s.paths, &s.paths);
                }
                s.retry = true;
                s.deadline = Instant::now() + Duration::from_secs(5);
            }
        }
        true
    }

    pub(super) fn drive_watch(
        &mut self,
        endpoints: &mut EndpointRegistry,
        enabled: bool,
        now: Instant,
    ) {
        let Some((token, tree)) = self.token.zip(self.browser.watch_tree()).filter(|_| {
            enabled && self.hidden_token.is_none() && self.pinned == self.browser.pinned()
        }) else {
            self.stop_watch(endpoints);
            return;
        };
        if let Some(s) = &mut self.subscription {
            if s.token == token && s.tree != tree {
                let paths = self.browser.watch_paths();
                if paths == s.paths {
                    s.tree = tree;
                }
            }
            if s.token != token || s.tree != tree {
                self.stop_watch(endpoints);
            }
        }
        let Some((_, boot)) = &self.identity else {
            return;
        };
        let s = self.subscription.get_or_insert_with(|| Subscription {
            token,
            tree,
            paths: self.browser.watch_paths(),
            id: 0,
            pending: None,
            deadline: now,
            retry: false,
        });
        if (s.pending.is_some() || s.retry) && now < s.deadline {
            return;
        }
        let open = s.id == 0 || s.pending.is_some() || s.retry;
        if open {
            s.id = next_id();
        }
        s.pending = s.request(endpoints, boot, open.then(|| s.paths.clone()));
        s.deadline = now + Duration::from_secs(20);
        s.retry |= s.pending.is_none();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_files_watch_late_reply_cannot_steal_a_browse_request() {
        let now = Instant::now();
        let mut connection = FileConnection {
            identity: Some((3, "boot".into())),
            token: Some(8),
            subscription: Some(Subscription {
                token: 7,
                tree: 1,
                paths: vec![String::new()],
                id: 22,
                pending: Some(23),
                deadline: now + Duration::from_secs(10),
                retry: false,
            }),
            ..Default::default()
        };
        let request = Request {
            boot: "boot".into(),
            id: 24,
            action: Action::Context,
        };
        connection.pending = Some((request, connection.browser.revision(), now));
        let reply = || Reply {
            id: 23,
            result: Ok(Payload::Invalidated(vec![String::new()])),
        };
        connection.receive(2, reply());
        assert_eq!(connection.subscription.as_ref().unwrap().pending, Some(23));
        connection.receive(3, reply());
        assert!(connection.subscription.as_ref().unwrap().pending.is_none());
        assert!(!connection.browser.watch_queued());
        assert_eq!(connection.pending.unwrap().0.id, 24);
    }
}
