//! Lifetime and bounded context delivery for one client-owned terminal resource.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use tokio::sync::watch;

use crate::layout::PaneId;
use crate::protocol::terminal_host::Context;
use crate::terminal::TerminalId;

pub(crate) const MAX_TERMINAL_HOST_INSTANCES: usize = 16;

/// Bounds both running instances and the work needed to reap closed ones.
pub(crate) struct Reaper {
    slots: std::sync::Arc<tokio::sync::Semaphore>,
}

impl Default for Reaper {
    fn default() -> Self {
        Self::new(MAX_TERMINAL_HOST_INSTANCES)
    }
}

impl Reaper {
    fn new(limit: usize) -> Self {
        Self {
            slots: std::sync::Arc::new(tokio::sync::Semaphore::new(limit)),
        }
    }

    pub(crate) fn try_reserve(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.slots.clone().try_acquire_owned().ok()
    }

    pub(crate) fn reap(
        &self,
        permit: tokio::sync::OwnedSemaphorePermit,
        work: impl FnOnce() + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        tokio::task::spawn_blocking(move || {
            work();
            drop(permit);
        })
    }
}

pub(crate) struct Instance {
    pub(crate) terminal_id: TerminalId,
    pub(crate) pane_id: PaneId,
    pub(crate) plugin_id: String,
    pub(crate) entrypoint: String,
    pub(crate) title: String,
    pub(crate) context: Context,
    pub(crate) context_ack: Option<std::sync::Arc<crate::pane::HostContextAck>>,
    pub(crate) ack_notice_deadline: Option<Instant>,
    pub(crate) resize_pending: bool,
    pub(crate) resize_waiter: Option<tokio::task::AbortHandle>,
    pub(crate) resize_retries: u8,
    pub(crate) control_suspended: bool,
    pub(crate) focused: bool,
    pub(crate) focus_active: bool,
    pub(crate) publisher: ContextPublisher,
    // Keep a managed installation alive for as long as its process runs.
    pub(crate) _installation_lease: Option<std::sync::Arc<std::fs::File>>,
    pub(crate) reap_permit: tokio::sync::OwnedSemaphorePermit,
    pub(crate) next_context_check: Instant,
    pub(crate) next_cwd_probe: Instant,
    pub(crate) frame_revision: u64,
    pub(crate) frame_pending: bool,
    pub(crate) cwd_probe_in_flight: Option<u64>,
    pub(crate) next_cwd_probe_id: u64,
}

#[derive(Debug)]
pub(crate) struct CwdObservation {
    pub(crate) client_id: u64,
    pub(crate) instance_id: String,
    pub(crate) pane_id: String,
    pub(crate) pid: u32,
    pub(crate) context_revision: u64,
    pub(crate) probe_id: u64,
    pub(crate) cwd: Option<PathBuf>,
}

#[derive(Debug)]
pub(crate) struct ResizeCompletion {
    pub(crate) client_id: u64,
    pub(crate) instance_id: String,
    pub(crate) context_revision: u64,
    pub(crate) result: Result<(), String>,
    pub(crate) cancelled: bool,
}

pub(crate) fn wait_for_resize(
    sender: tokio::sync::mpsc::Sender<crate::server::client_transport::ServerEvent>,
    target: (u64, String, u64),
    receiver: tokio::sync::oneshot::Receiver<io::Result<()>>,
    timeout: std::time::Duration,
) -> tokio::task::AbortHandle {
    let task = tokio::spawn(async move {
        let (result, cancelled) = match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(Ok(()))) => (Ok(()), false),
            Ok(Ok(Err(error))) => (Err(error.to_string()), false),
            Ok(Err(_)) => (Err("PTY resize was superseded".into()), true),
            Err(_) => (Err("PTY resize timed out".into()), false),
        };
        let completion = ResizeCompletion {
            client_id: target.0,
            instance_id: target.1,
            context_revision: target.2,
            result,
            cancelled,
        };
        let _ = sender
            .send(
                crate::server::client_transport::ServerEvent::TerminalHostResizeCompleted(
                    completion,
                ),
            )
            .await;
    });
    task.abort_handle()
}

/// At most one unsent full context is retained while filesystem I/O is slow.
pub(crate) struct ContextPublisher {
    path: PathBuf,
    updates: watch::Sender<Context>,
}

impl ContextPublisher {
    pub(crate) fn new(
        id: &TerminalId,
        initial: Context,
        client_id: u64,
        server_events: tokio::sync::mpsc::Sender<crate::server::client_transport::ServerEvent>,
    ) -> io::Result<Self> {
        let mut directory = None;
        for attempt in 0..100_u32 {
            let candidate = std::env::temp_dir().join(format!(
                "herdr-terminal-host-{}-{}-{attempt}",
                std::process::id(),
                id.as_str()
            ));
            match crate::platform::create_remote_private_dir(&candidate) {
                Ok(()) => {
                    directory = Some(candidate);
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        let directory = directory.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "no private terminal host directory",
            )
        })?;
        let path = directory.join("context.json");
        if let Err(error) = write_context(&path, &initial) {
            let _ = std::fs::remove_dir(&directory);
            return Err(error);
        }
        let (updates, mut receiver) = watch::channel(initial);
        let worker_path = path.clone();
        let instance_id = id.to_string();
        tokio::spawn(async move {
            while receiver.changed().await.is_ok() {
                let context = receiver.borrow_and_update().clone();
                let path = worker_path.clone();
                let failure =
                    match tokio::task::spawn_blocking(move || write_context(&path, &context)).await
                    {
                        Ok(Ok(())) => None,
                        Ok(Err(error)) => Some(error.to_string()),
                        Err(error) => Some(error.to_string()),
                    };
                if let Some(message) = failure {
                    let _ = server_events.send(crate::server::client_transport::ServerEvent::TerminalHostContextFailed {
                        client_id, instance_id, message,
                    }).await;
                    break;
                }
            }
            let _ = tokio::task::spawn_blocking(move || {
                let _ = std::fs::remove_file(worker_path.with_extension("next"));
                let _ = std::fs::remove_file(worker_path);
                let _ = std::fs::remove_dir(directory);
            })
            .await;
        });
        Ok(Self { path, updates })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn publish(&self, context: Context) {
        self.updates.send_replace(context);
    }
}

fn write_context(path: &Path, context: &Context) -> io::Result<()> {
    let temporary = path.with_extension("next");
    // Only this publisher writes in this freshly created private directory.
    match std::fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut output = crate::platform::create_private_state_file(&temporary)?;
    let result = serde_json::to_writer(&mut output, context)
        .map_err(io::Error::other)
        .and_then(|()| output.flush());
    drop(output);
    if let Err(error) = result.and_then(|()| crate::platform::replace_file(&temporary, path)) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn terminal_host_reaper_is_bounded_and_keeps_the_lease_until_work_finishes() {
        let reaper = Reaper::new(1);
        let permit = reaper.try_reserve().expect("first host slot");
        let lease = std::sync::Arc::new(
            std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
                .expect("lease fixture"),
        );
        let weak_lease = std::sync::Arc::downgrade(&lease);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let finished = reaper.reap(permit, move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv();
            drop(lease);
        });
        started_rx.await.expect("background reaper started");
        assert!(reaper.try_reserve().is_none());
        assert!(weak_lease.upgrade().is_some());
        release_tx.send(()).expect("release reaper");
        finished.await.expect("background reaper finished");
        assert!(weak_lease.upgrade().is_none());
        assert!(reaper.try_reserve().is_some());
    }

    #[tokio::test]
    async fn terminal_host_resize_waiter_reports_timeout_and_cancellation() {
        let (events, mut received) = tokio::sync::mpsc::channel(2);
        let (_held, receiver) = tokio::sync::oneshot::channel();
        let _waiter = wait_for_resize(
            events.clone(),
            (7, "instance".into(), 3),
            receiver,
            std::time::Duration::from_millis(10),
        );
        let event = tokio::time::timeout(std::time::Duration::from_secs(1), received.recv())
            .await
            .expect("timeout event arrived")
            .expect("event");
        let crate::server::client_transport::ServerEvent::TerminalHostResizeCompleted(completion) =
            event
        else {
            panic!("expected resize completion");
        };
        assert_eq!(completion.context_revision, 3);
        assert!(!completion.cancelled);
        assert!(completion.result.unwrap_err().contains("timed out"));

        let (cancelled, receiver) = tokio::sync::oneshot::channel();
        drop(cancelled);
        let _waiter = wait_for_resize(
            events,
            (7, "instance".into(), 4),
            receiver,
            std::time::Duration::from_secs(1),
        );
        let event = tokio::time::timeout(std::time::Duration::from_secs(1), received.recv())
            .await
            .expect("cancellation event arrived")
            .expect("event");
        let crate::server::client_transport::ServerEvent::TerminalHostResizeCompleted(completion) =
            event
        else {
            panic!("expected resize completion");
        };
        assert_eq!(completion.context_revision, 4);
        assert!(completion.cancelled);
    }
}
