//! One outstanding reply per subscription. Dropping the sender wakes the
//! worker even while idle. Native handles never leave their owning thread.
use super::{files, Mutex, Payload, Roots, Session, Target};
use crate::platform::workspace_files::watch::Watch;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(32);
type Respond = Box<dyn FnOnce(Result<Payload, String>) + Send>;

pub(super) struct Subscription {
    id: u64,
    token: u64,
    owner: Target,
    next: SyncSender<Respond>,
}

impl Session {
    pub(super) fn watch_request(
        &mut self,
        owner: Option<Target>,
        token: u64,
        id: u64,
        directories: Option<Vec<String>>,
        send: Respond,
    ) {
        let matching = self
            .watch
            .as_ref()
            .is_some_and(|s| s.id == id && s.token == token);
        if directories.as_ref().is_some_and(Vec::is_empty) {
            if matching {
                self.watch = None;
            }
            return;
        }
        let Some(owner) = owner else {
            self.watch = None;
            send(Err("No active pane".into()));
            return;
        };
        let Some(paths) = directories else {
            if let Some(active) = &self.watch {
                if matching && active.owner == owner {
                    if let Err(error) = active.next.try_send(send) {
                        self.watch = None;
                        let (mpsc::TrySendError::Full(reply)
                        | mpsc::TrySendError::Disconnected(reply)) = error;
                        reply(Err("Watch expired".into()));
                    }
                    return;
                }
            }
            send(Err("Watch expired".into()));
            return;
        };
        self.watch = None;
        if paths.len() > files::WATCH_LIMIT || paths.first().is_none_or(|p| !p.is_empty()) {
            send(Err("Invalid watch scope".into()));
            return;
        }
        let Ok(permit) = WORKERS.try_acquire() else {
            send(Err("Watch busy".into()));
            return;
        };
        let (next, receiver) = mpsc::sync_channel(1);
        let roots = self.roots.clone();
        let target = owner.clone();
        let worker = std::thread::Builder::new()
            .name("workspace-watch".into())
            .spawn(move || {
                let _permit = permit;
                run(&roots, target, token, paths, receiver, send);
            });
        if worker.is_ok() {
            self.watch = Some(Subscription {
                id,
                token,
                owner,
                next,
            });
        }
    }
}

fn run(
    roots: &Mutex<Roots>,
    owner: Target,
    token: u64,
    paths: Vec<String>,
    receiver: Receiver<Respond>,
    send: Respond,
) {
    let root = roots.lock().ok().and_then(|state| {
        let (current, path) = state.current.as_ref()?;
        (current == &owner && state.token == token).then(|| path.clone())
    });
    let Some(root) = root else {
        send(Err("Folder changed".into()));
        return;
    };
    let Ok(mut source) = Watch::new(&root, &paths) else {
        send(Err("Watch unavailable".into()));
        return;
    };
    // Close the gap between the last listing and native registration.
    send(Ok(Payload::Invalidated(paths)));
    while let Ok(reply) = receiver.recv_timeout(Duration::from_secs(10)) {
        let start = Instant::now();
        loop {
            match receiver.recv_timeout(Duration::from_millis(150)) {
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
                Ok(extra) => {
                    extra(Err("Watch already pending".into()));
                    return;
                }
            }
            if !roots.lock().is_ok_and(|state| state.token == token) {
                reply(Err("Folder changed".into()));
                return;
            }
            let Ok(dirty) = source.poll() else {
                reply(Err("Watch lost".into()));
                return;
            };
            if !dirty.is_empty() || start.elapsed() >= Duration::from_secs(10) {
                reply(Ok(Payload::Invalidated(dirty)));
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn workspace_files_watch_rejects_reused_pane_and_stale_cancellation() {
        let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let (replacement, _other) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        let owner = Target {
            space: "space".into(),
            pane: crate::layout::PaneId::from_raw(7),
            runtime: runtime.runtime_identity(),
        };
        let other = Target {
            runtime: replacement.runtime_identity(),
            ..owner.clone()
        };
        let (next, receiver) = mpsc::sync_channel(1);
        let mut session = Session::default();
        session.watch = Some(Subscription {
            id: 10,
            token: 5,
            owner: owner.clone(),
            next,
        });
        session.watch_request(
            Some(other),
            5,
            10,
            None,
            Box::new(|result| assert!(result.is_err())),
        );
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        session.watch_request(
            Some(owner.clone()),
            5,
            9,
            Some(Vec::new()),
            Box::new(|_| panic!()),
        );
        assert!(session.watch.is_some());
        session.watch_request(Some(owner), 5, 10, Some(Vec::new()), Box::new(|_| panic!()));
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }
}
