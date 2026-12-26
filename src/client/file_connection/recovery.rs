//! Direct SSH reconnects launch a new client process. Keep the reviewed queue
//! and its cursor outside the UI, scoped to the launch identity and origin.
use super::{
    next_id,
    ownership::{Batch, Origin, Proof},
    transfer::{dispatch, READY},
    Action, EndpointRegistry, FileConnection, Payload, Reply,
};
use crate::{
    client::remote_browser::TransferAction,
    platform::workspace_files::resume::{self, Store},
    protocol::files::{
        resume::{Command, Response},
        Commitment,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    time::{Duration, Instant},
};
mod worker;

const WAIT: Duration = Duration::from_secs(60);

#[derive(Serialize, Deserialize)]
struct Plan {
    key: Commitment,
    scope: Commitment,
    upload: bool,
    jobs: Vec<Proof>,
}

#[derive(Default, Serialize, Deserialize)]
struct Cursor {
    completed: usize,
    skipped: Vec<usize>,
    opened: bool,
    remote: Option<Commitment>,
    finishing: bool,
}

struct Job {
    store: Store,
    plan: Plan,
    cursor: Cursor,
}

fn identity(origin: &Origin, runtime: Option<Commitment>) -> Option<Commitment> {
    let endpoint = std::env::var(crate::remote::REMOTE_PREFERENCES_ENV_VAR).ok()?;
    let (host, session): (String, String) = serde_json::from_str(&endpoint).ok()?;
    resume::fingerprint(&(host, session, runtime?, &origin.root, origin.pinned)).ok()
}

enum Event {
    Request(u64, Box<Command>, Option<(u64, u64)>),
    Saved(bool),
    Done(io::Result<()>),
}

struct Lane {
    generation: u64,
    events: Receiver<Event>,
    replies: Option<SyncSender<Result<Payload, String>>>,
    cancel: Arc<AtomicBool>,
    pending: Option<u64>,
    deadline: Instant,
    finishing: bool,
    inspect: Option<u64>,
    reason: Option<&'static str>,
    sample: Option<(Instant, u64)>,
}

#[derive(Default)]
pub(super) struct Recovery {
    pub(super) enabled: bool,
    pub(super) runtime: Option<Commitment>,
    checked: Option<(u64, Commitment)>,
    probe: Option<Receiver<io::Result<Option<Job>>>>,
    lane: Option<Lane>,
}

impl Recovery {
    pub(super) fn due(&self, now: Instant) -> bool {
        self.lane.as_ref().is_some_and(|lane| now >= lane.deadline)
    }

    pub(super) fn expects(&self, generation: u64, id: u64) -> bool {
        self.lane
            .as_ref()
            .is_some_and(|lane| lane.generation == generation && lane.pending == Some(id))
    }

    pub(super) fn receive(&mut self, reply: Reply) {
        if let Some(lane) = &mut self.lane {
            lane.pending = None;
            if let Some(tx) = &lane.replies {
                let _ = tx.try_send(reply.result);
            }
        }
    }

    pub(super) fn detach(&mut self) -> bool {
        self.runtime = None;
        self.checked = None;
        self.probe = None;
        self.lane.take().is_some()
    }

    fn launch(
        &mut self,
        generation: u64,
        token: u64,
        now: Instant,
        load: impl FnOnce() -> io::Result<Job> + Send + 'static,
    ) -> io::Result<()> {
        let (events, rx) = mpsc::sync_channel(1);
        let (tx, replies) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker = worker::Worker {
            events,
            replies,
            cancel: cancel.clone(),
        };
        std::thread::Builder::new()
            .name("files-recovery".into())
            .spawn(move || {
                let result = load().and_then(|job| worker.run(job, token));
                let _ = worker.emit(Event::Done(result));
            })?;
        self.lane = Some(Lane {
            generation,
            events: rx,
            replies: Some(tx),
            cancel,
            pending: None,
            deadline: now + WAIT,
            finishing: false,
            inspect: None,
            reason: None,
            sample: None,
        });
        Ok(())
    }
}

fn find(id: Commitment) -> io::Result<Option<Job>> {
    let store = match Store::open(false, id, false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let Some(plan) = store.get::<Plan>("plan")? else {
        return Ok(None);
    };
    let cursor = store.get::<Cursor>("cursor")?.ok_or_else(resume::changed)?;
    if cursor.completed == plan.jobs.len() {
        store.clear()?;
        return Ok(None);
    }
    if cursor.completed > plan.jobs.len() || plan.scope != id {
        return Err(resume::changed());
    }
    Ok(Some(Job {
        store,
        plan,
        cursor,
    }))
}

impl FileConnection {
    pub(super) fn start_recovery(&mut self, action: &TransferAction, now: Instant) -> bool {
        let Some(batch) = self.ownership.batch.as_ref() else {
            return false;
        };
        if !self.recovery.enabled || (batch.upload && !batch.tree) {
            return false;
        }
        let Some(id) = identity(&batch.origin, self.recovery.runtime) else {
            return false;
        };
        let Some((generation, _)) = self.identity.as_ref() else {
            return false;
        };
        let mut jobs = batch.proofs.clone();
        jobs.reverse();
        let upload = batch.upload;
        self.browser.begin_transfer(action.clone());
        if let Err(error) = self
            .recovery
            .launch(*generation, batch.token, now, move || {
                let store = Store::open(false, id, true)?;
                if store.get::<Plan>("plan")?.is_some() {
                    return Err(io::Error::other(
                        "Previous transfer pending · reconnect to check",
                    ));
                }
                store.clear()?;
                let plan = Plan {
                    key: resume::key()?,
                    scope: id,
                    upload,
                    jobs,
                };
                let cursor = Cursor::default();
                store.put("cursor", &cursor)?;
                store.put("plan", &plan)?;
                Ok(Job {
                    store,
                    plan,
                    cursor,
                })
            })
        {
            self.browser.stop_batch();
            self.browser
                .end_transfer(error.to_string(), false, false, None);
            self.browser.own_transfers(false);
            self.ownership.batch = None;
        }
        true
    }

    fn probe_recovery(&mut self, download: bool, upload: bool, now: Instant) -> bool {
        if !self.recovery.enabled
            || self.transfer.is_some()
            || self.ownership.batch.is_some()
            || !self.browser.visible()
        {
            return false;
        }
        let (Some(token), Some(origin), Some((generation, _))) = (
            self.token,
            self.ownership.visible.as_ref(),
            self.identity.as_ref(),
        ) else {
            return false;
        };
        let Some(runtime) = self.recovery.runtime else {
            return false;
        };
        if self.recovery.checked == Some((token, runtime)) && self.recovery.probe.is_none() {
            return false;
        }
        let Some(id) = identity(origin, Some(runtime)) else {
            return false;
        };
        if self.recovery.checked != Some((token, runtime)) {
            self.recovery.checked = Some((token, runtime));
            let (tx, rx) = mpsc::sync_channel(1);
            self.recovery.probe = Some(rx);
            if std::thread::Builder::new()
                .name("files-check-transfer".into())
                .spawn(move || {
                    let _ = tx.send(find(id));
                    READY.notify_one();
                })
                .is_err()
            {
                self.recovery.probe = None;
                self.browser.path_notice("Cannot check previous transfer");
                return false;
            }
        }
        let Some(probe) = self.recovery.probe.as_ref() else {
            return false;
        };
        let result = match probe.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(_) => Err(resume::changed()),
        };
        self.recovery.probe = None;
        let job = match result {
            Ok(Some(job)) => job,
            Ok(None) => return false,
            Err(error) => {
                self.browser
                    .path_notice(&format!("Transfer recovery · {error}"));
                return false;
            }
        };
        let sending = job.plan.upload;
        if job.plan.scope != id
            || (sending && (!upload || !self.ownership.tree))
            || (!sending && !download)
        {
            self.browser.path_notice("Transfer recovery unavailable");
            return true;
        }
        let actions = job.plan.jobs.iter().map(|p| p.action.clone()).collect();
        let completed = job.cursor.completed;
        let skipped = job.cursor.skipped.clone();
        if self
            .recovery
            .launch(*generation, token, now, move || Ok(job))
            .is_err()
        {
            self.browser.path_notice("Transfer worker unavailable");
            return true;
        }
        self.ownership.batch = Some(Batch {
            origin: origin.clone(),
            id: next_id(),
            token,
            revoked: false,
            upload: sending,
            tree: sending,
            proofs: Vec::new(),
        });
        self.browser.restore_batch(actions, completed, &skipped);
        true
    }

    pub(super) fn drive_recovery(
        &mut self,
        endpoints: &mut EndpointRegistry,
        download: bool,
        upload: bool,
        now: Instant,
    ) -> bool {
        let Some(mut lane) = self.recovery.lane.take() else {
            return self.probe_recovery(download, upload, now);
        };
        let (Some(batch), Some(identity)) = (&self.ownership.batch, &self.identity) else {
            return true;
        };
        let revoked = batch.revoked
            || !self.recovery.enabled
            || if batch.upload {
                !upload || !self.ownership.tree
            } else {
                !download
            };
        let sending = batch.upload;
        let batch = batch.id;
        let background = self.ownership.background();
        let browser = if let Some(view) = background {
            if self.browser.take_transfer_action().is_some() {
                self.browser.stop_batch();
                self.browser.path_notice("Transfer busy in another pane");
            }
            view
        } else {
            &mut self.browser
        };
        let cancelled = matches!(browser.take_transfer_action(), Some(TransferAction::Cancel));
        if lane.reason.is_none() && (cancelled || revoked) {
            lane.reason = Some(if lane.finishing {
                "Transfer result unknown · check destination"
            } else if revoked {
                "Transfer target changed"
            } else {
                "Cancelled"
            });
            lane.cancel.store(true, Ordering::Release);
            lane.replies = None;
            lane.pending = None;
            browser.stop_batch();
            browser.set_transfer_status(Some("Cancelling…".into()));
            let _ = dispatch(
                endpoints,
                identity,
                Action::Resume {
                    batch,
                    operation: 0,
                    command: Box::new(Command::Cancel),
                },
            );
        }
        let mut end = None;
        let mut paused = false;
        if lane.pending.is_some() && now >= lane.deadline {
            // A lost Finish response is never a reason to send Finish again.
            if let Some(operation) = lane.inspect.take() {
                lane.pending = dispatch(
                    endpoints,
                    identity,
                    Action::Resume {
                        batch,
                        operation,
                        command: Box::new(Command::Inspect),
                    },
                );
                lane.deadline = now + WAIT;
            } else {
                lane.pending = None;
            }
            if lane.pending.is_none() {
                paused = true;
                end = Some(Err(io::Error::other(
                    "Transfer paused · reconnect to check",
                )));
            }
        }
        while end.is_none() && lane.pending.is_none() {
            match lane.events.try_recv() {
                Ok(Event::Request(operation, command, progress)) => {
                    if lane.reason.is_some() {
                        continue;
                    }
                    if let Some((offset, size)) = progress {
                        let (since, previous) = lane.sample.unwrap_or((now, offset));
                        let elapsed = now.saturating_duration_since(since).as_secs_f64();
                        if lane.sample.is_none() || elapsed >= 0.15 || offset == size {
                            browser.transfer_progress(
                                offset,
                                size,
                                offset.saturating_sub(previous) as f64 / elapsed.max(0.001),
                            );
                            lane.sample = Some((now, offset));
                        }
                    }
                    lane.finishing = matches!(command.as_ref(), Command::Finish(_));
                    lane.inspect = lane.finishing.then_some(operation);
                    lane.pending = dispatch(
                        endpoints,
                        identity,
                        Action::Resume {
                            batch,
                            operation,
                            command,
                        },
                    );
                    if lane.pending.is_none() {
                        paused = true;
                        end = Some(Err(io::Error::other(
                            "Transfer paused · reconnect to check",
                        )));
                        break;
                    }
                    lane.deadline = now + WAIT;
                }
                Ok(Event::Saved(saved)) => {
                    lane.finishing = false;
                    lane.sample = None;
                    if sending {
                        browser.refresh_uploaded_root();
                    }
                    let message = if !saved {
                        "Skipped: destination already exists"
                    } else if sending {
                        "Upload complete"
                    } else {
                        "Download complete"
                    };
                    if browser.end_transfer(message.into(), saved, false, None) {
                        if let Some(action) = browser.take_transfer_action() {
                            browser.begin_transfer(action);
                        }
                    }
                }
                Ok(Event::Done(result)) => {
                    paused = lane.reason.is_none()
                        && matches!(&result, Err(e) if e.kind() == io::ErrorKind::NotConnected);
                    end = Some(result);
                    break;
                }
                Err(mpsc::TryRecvError::Empty) if now < lane.deadline => break,
                Err(_) => {
                    paused = true;
                    end = Some(Err(io::Error::other(
                        "Transfer interrupted · reconnect to check",
                    )));
                    break;
                }
            }
        }
        if let Some(result) = end {
            if let Err(error) = result {
                let message = if lane.finishing {
                    resume::unknown().to_string()
                } else {
                    lane.reason
                        .map(str::to_owned)
                        .unwrap_or_else(|| error.to_string())
                };
                browser.stop_batch();
                browser.end_transfer(message, false, false, None);
            }
            if paused {
                browser.own_transfers(false);
                self.ownership.batch = None;
            } else {
                self.release_batch(endpoints);
            }
        } else {
            self.recovery.lane = Some(lane);
        }
        true
    }
}
