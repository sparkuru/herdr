//! Lazily started, single-threaded FIFO for note requests and Tab note moves.
//! The server loop only admits jobs; file I/O and persistence stay on the worker.
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
#[cfg(test)]
use std::time::{Duration, Instant};

/// Maximum outstanding ordinary note requests (queued plus running).
pub(super) const ORDINARY_LIMIT: usize = 32;

type BoxedJob = Box<dyn FnOnce() + Send + 'static>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server::headless) enum SubmitError {
    Full,
    Unavailable,
}

struct Job {
    ordinary: bool,
    run: BoxedJob,
}

#[derive(Default)]
struct State {
    jobs: VecDeque<Job>,
    ordinary: usize,
    busy: bool,
    closed: bool,
    wake: Option<SyncSender<()>>,
    worker: Option<JoinHandle<()>>,
    #[cfg(test)]
    idle_waiters: Vec<mpsc::Sender<()>>,
}

impl State {
    fn is_idle(&self) -> bool {
        self.jobs.is_empty() && !self.busy
    }
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|err| err.into_inner())
    }
}

/// One queue per `HeadlessServer`; the worker thread is created on first use.
#[derive(Default)]
pub(in crate::server::headless) struct NotesQueue {
    inner: Arc<Inner>,
}

impl NotesQueue {
    pub(in crate::server::headless) fn submit_ordinary<F>(&self, run: F) -> Result<(), SubmitError>
    where
        F: FnOnce() + Send + 'static,
    {
        self.submit(Box::new(run), true)
    }

    /// Successful Tab moves use a separate accounting bucket so ordinary
    /// requests can never occupy their capacity or cause them to be dropped.
    pub(super) fn submit_migration<F>(&self, run: F) -> Result<(), SubmitError>
    where
        F: FnOnce() + Send + 'static,
    {
        self.submit(Box::new(run), false)
    }

    fn submit(&self, run: BoxedJob, ordinary: bool) -> Result<(), SubmitError> {
        let mut state = self.inner.lock();
        if state.closed {
            return Err(SubmitError::Unavailable);
        }
        if ordinary && state.ordinary >= ORDINARY_LIMIT {
            return Err(SubmitError::Full);
        }
        if state.wake.is_none() {
            let (wake_tx, wake_rx) = mpsc::sync_channel::<()>(1);
            let inner = Arc::clone(&self.inner);
            match crate::thread_spawn::spawn_named("herdr-notes", move || {
                worker_loop(inner, wake_rx)
            }) {
                Ok(handle) => {
                    state.worker = Some(handle);
                    state.wake = Some(wake_tx);
                }
                Err(err) => {
                    tracing::warn!(%err, "could not start notes worker");
                    return Err(SubmitError::Unavailable);
                }
            }
        }
        if ordinary {
            state.ordinary = state.ordinary.saturating_add(1);
        }
        state.jobs.push_back(Job { ordinary, run });
        if let Some(wake) = &state.wake {
            let _ = wake.try_send(());
        }
        Ok(())
    }

    pub(in crate::server::headless) fn is_idle(&self) -> bool {
        self.inner.lock().is_idle()
    }

    #[cfg(test)]
    pub(in crate::server::headless) fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let receiver = {
                let mut state = self.inner.lock();
                if state.is_idle() {
                    return true;
                }
                let (sender, receiver) = mpsc::channel();
                state.idle_waiters.push(sender);
                receiver
            };
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            if remaining.is_zero() || receiver.recv_timeout(remaining).is_err() {
                return false;
            }
        }
    }

    /// Stop intake, process all accepted jobs in order, and join the worker.
    pub(in crate::server::headless) fn finish(&self) {
        let handle = {
            let mut state = self.inner.lock();
            state.closed = true;
            if let Some(wake) = &state.wake {
                let _ = wake.try_send(());
            }
            state.worker.take()
        };
        if let Some(handle) = handle {
            if handle.join().is_err() {
                tracing::warn!("notes worker panicked");
            }
        }
    }
}

impl Drop for NotesQueue {
    fn drop(&mut self) {
        self.finish();
    }
}

fn worker_loop(inner: Arc<Inner>, wake: Receiver<()>) {
    loop {
        let job = {
            let mut state = inner.lock();
            if let Some(job) = state.jobs.pop_front() {
                state.busy = true;
                Some(job)
            } else if state.closed {
                None
            } else {
                drop(state);
                let _ = wake.recv();
                continue;
            }
        };
        let Some(job) = job else {
            break;
        };
        if catch_unwind(AssertUnwindSafe(|| (job.run)())).is_err() {
            tracing::warn!("notes job panicked");
        }
        let mut state = inner.lock();
        state.busy = false;
        if job.ordinary {
            state.ordinary = state.ordinary.saturating_sub(1);
        }
        #[cfg(test)]
        if state.is_idle() {
            for waiter in state.idle_waiters.drain(..) {
                let _ = waiter.send(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::notes as store;
    use super::{NotesQueue, SubmitError, ORDINARY_LIMIT};
    use crate::protocol::files::notes::{Command, Note, Reply, Scope};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "herdr-notes-queue-{}-{}",
                std::process::id(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn live_for(workspaces: &[(&str, &str)]) -> store::Live {
        let mut live = store::Live::with_global();
        for (public_id, state_key) in workspaces {
            live.add_workspace(public_id, state_key);
        }
        live
    }

    fn live_for_tab(
        workspace_public_id: &str,
        state_key: &str,
        number: usize,
        tab_public_id: &str,
    ) -> store::Live {
        let mut live = live_for(&[(workspace_public_id, state_key)]);
        live.add_tab(state_key, number, tab_public_id);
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

    fn read_tab_note(
        root: &Path,
        workspace_public_id: &str,
        state_key: &str,
        number: usize,
        tab_public_id: &str,
    ) -> Note {
        let reply = store::handle(
            root,
            Command::Read(Scope::Tab(tab_public_id.into())),
            &live_for_tab(workspace_public_id, state_key, number, tab_public_id),
            2,
        )
        .unwrap();
        let Reply::Current(note) = reply else {
            panic!("expected current note");
        };
        note
    }

    #[test]
    fn notes_queue_caps_ordinary_requests_and_reserves_moves() {
        let queue = NotesQueue::default();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let order_block = Arc::clone(&order);
        queue
            .submit_ordinary(move || {
                let _ = started_tx.send(());
                let _ = release_rx.recv();
                order_block.lock().unwrap().push("block");
            })
            .unwrap();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        for _ in 1..ORDINARY_LIMIT {
            let order = Arc::clone(&order);
            queue
                .submit_ordinary(move || order.lock().unwrap().push("ordinary"))
                .unwrap();
        }
        let order_overflow = Arc::clone(&order);
        assert_eq!(
            queue.submit_ordinary(move || order_overflow.lock().unwrap().push("overflow")),
            Err(SubmitError::Full)
        );
        let order_move = Arc::clone(&order);
        queue
            .submit_migration(move || order_move.lock().unwrap().push("move"))
            .unwrap();
        assert!(!queue.wait_idle(Duration::from_millis(30)));
        release_tx.send(()).unwrap();
        assert!(queue.wait_idle(Duration::from_secs(2)));
        let order = order.lock().unwrap().clone();
        assert_eq!(order.first(), Some(&"block"));
        assert_eq!(order.last(), Some(&"move"));
        assert_eq!(order.len(), ORDINARY_LIMIT + 1);
        queue.finish();
    }

    #[test]
    fn notes_queue_drains_on_drop_and_reopens_independent_stores() {
        let first = Temp::new();
        let second = Temp::new();
        let first_queue = NotesQueue::default();
        let second_queue = NotesQueue::default();

        let source_key = store::tab_key("state-a", 1);
        let target_key = store::tab_key("state-b", 1);
        let (write_tx, write_rx) = mpsc::channel();
        let root = first.0.clone();
        let source_key_job = source_key.clone();
        let live = live_for_tab("wa", "state-a", 1, "tab-a");
        first_queue
            .submit_ordinary(move || {
                let result = store::handle(
                    &root,
                    Command::Write(note(
                        Scope::Tab("tab-a".into()),
                        &source_key_job,
                        0,
                        "独立正文",
                    )),
                    &live,
                    1,
                );
                let _ = write_tx.send(result);
            })
            .unwrap();
        let (migrate_tx, migrate_rx) = mpsc::channel();
        let root = first.0.clone();
        let source_key_job = source_key.clone();
        let target_key_job = target_key.clone();
        let target_live = live_for_tab("wb", "state-b", 1, "tab-b");
        first_queue
            .submit_migration(move || {
                let result = store::migrate_tab(
                    &root,
                    &source_key_job,
                    &target_key_job,
                    &Scope::Tab("tab-b".into()),
                    &target_live,
                );
                let _ = migrate_tx.send(result);
            })
            .unwrap();

        let (independent_tx, independent_rx) = mpsc::channel();
        let root = second.0.clone();
        let independent_key = store::tab_key("state-c", 1);
        let independent_key_job = independent_key.clone();
        let live = live_for_tab("wc", "state-c", 1, "tab-c");
        second_queue
            .submit_ordinary(move || {
                let result = store::handle(
                    &root,
                    Command::Write(note(
                        Scope::Tab("tab-c".into()),
                        &independent_key_job,
                        0,
                        "另一个",
                    )),
                    &live,
                    1,
                );
                let _ = independent_tx.send(result);
            })
            .unwrap();

        // Drop drains accepted work without an explicit shutdown call.
        drop(first_queue);
        drop(second_queue);

        let written = write_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let Ok(Reply::Current(written)) = written else {
            panic!("expected first write success, got {written:?}");
        };
        assert_eq!(written.version, 1);
        migrate_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        let independent = independent_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let Ok(Reply::Current(independent)) = independent else {
            panic!("expected independent write success, got {independent:?}");
        };
        assert_eq!(independent.version, 1);

        let migrated = read_tab_note(&first.0, "wb", "state-b", 1, "tab-b");
        assert_eq!(migrated.key, target_key);
        assert_eq!(migrated.scope, Scope::Tab("tab-b".into()));
        assert_eq!(migrated.version, 1);
        assert_eq!(migrated.text, "独立正文");
        let reopened = read_tab_note(&second.0, "wc", "state-c", 1, "tab-c");
        assert_eq!(reopened.key, independent_key);
        assert_eq!(reopened.scope, Scope::Tab("tab-c".into()));
        assert_eq!(reopened.version, 1);
        assert_eq!(reopened.text, "另一个");
    }

    #[test]
    fn notes_queue_recovers_after_invalid_store_failure() {
        let corrupt = Temp::new();
        let valid = Temp::new();
        let original = br#"{"notes": {"broken": }"#.to_vec();
        let corrupt_path = corrupt.0.join("notes.json");
        std::fs::write(&corrupt_path, &original).unwrap();
        let queue = NotesQueue::default();

        let (failed_tx, failed_rx) = mpsc::channel();
        let root = corrupt.0.clone();
        let live = live_for_tab("wa", "state-a", 1, "tab-a");
        queue
            .submit_ordinary(move || {
                let result = store::handle(
                    &root,
                    Command::Write(note(
                        Scope::Tab("tab-a".into()),
                        &store::tab_key("state-a", 1),
                        0,
                        "不能写入",
                    )),
                    &live,
                    1,
                );
                let _ = failed_tx.send(result);
            })
            .unwrap();

        let (ok_tx, ok_rx) = mpsc::channel();
        let root = valid.0.clone();
        let live = live_for_tab("wb", "state-b", 1, "tab-b");
        queue
            .submit_ordinary(move || {
                let result = store::handle(
                    &root,
                    Command::Write(note(
                        Scope::Tab("tab-b".into()),
                        &store::tab_key("state-b", 1),
                        0,
                        "有效写入",
                    )),
                    &live,
                    1,
                );
                let _ = ok_tx.send(result);
            })
            .unwrap();

        let failed = failed_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(failed.is_err(), "expected failure, got {failed:?}");
        let succeeded = ok_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let Ok(Reply::Current(note)) = succeeded else {
            panic!("expected queued write success, got {succeeded:?}");
        };
        assert_eq!(note.version, 1);
        assert_eq!(note.text, "有效写入");
        queue.finish();

        assert_eq!(std::fs::read(&corrupt_path).unwrap(), original);
        let reopened = read_tab_note(&valid.0, "wb", "state-b", 1, "tab-b");
        assert_eq!(reopened.key, store::tab_key("state-b", 1));
        assert_eq!(reopened.scope, Scope::Tab("tab-b".into()));
        assert_eq!(reopened.version, 1);
        assert_eq!(reopened.text, "有效写入");
    }
}
