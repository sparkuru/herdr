//! A short, exclusive reservation on the headless event loop. Client input
//! stays queued. Do not use live-handoff's eager client disconnection here.
use super::*;
use crate::api::schema::{
    ErrorBody, ErrorResponse, HandoffPhase as Phase, Method, ResponseResult, ServerHandoffParams,
    SuccessResponse,
};
use crate::server::batch;

impl HeadlessServer {
    fn handoff_reply(&self, msg: api::ApiRequestMessage, result: io::Result<()>) -> bool {
        let id = msg.request.id;
        let response = match result {
            Ok(()) => serde_json::to_string(&SuccessResponse {
                id,
                result: ResponseResult::ServerHandoff {
                    pid: std::process::id(),
                    boot: self.client_shell_boot_id.clone(),
                    recovered_batch: self.recovered_batch.clone(),
                },
            }),
            Err(error) => serde_json::to_string(&ErrorResponse {
                id,
                error: ErrorBody {
                    code: "handoff_failed".into(),
                    message: error.to_string(),
                },
            }),
        };
        #[cfg(debug_assertions)]
        if self.shutting_down
            && std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("lost_wait_ack")
        {
            return false;
        }
        if msg.respond_to.send(response.unwrap_or_default()).is_err() {
            return false;
        }
        if self.shutting_down {
            wait_for_live_handoff_response_write(msg.response_write_complete);
        }
        true
    }

    fn check_supervisors(&self) -> io::Result<()> {
        if self.server_stop.is_requested()
            || self.host_shutdown_requested()
            || self.app.state.should_quit
            || self.handoff_in_progress
        {
            return Err(io::Error::other("server already stopping or transferring"));
        }
        if self.clients.values().any(|c| c.terminal_host.is_some()) {
            return Err(io::Error::other("close independent plugin terminals first"));
        }
        for runtime in self.app.terminal_runtimes.values() {
            runtime.prepare_wait().map_err(|err| {
                io::Error::other(format!("unmanaged or unavailable terminal: {err}"))
            })?;
        }
        Ok(())
    }

    fn prepare_deferred(&mut self, id: &str) -> io::Result<()> {
        if !batch::coordinator_active()? {
            return Err(io::Error::other("missing handoff coordinator"));
        }
        self.check_supervisors()?;
        for runtime in self.app.terminal_runtimes.values() {
            runtime.pause_handoff_reader(Duration::from_secs(2))?;
        }
        let manifest = self
            .write_supervisors(Some(id.into()), true)?
            .ok_or_else(|| io::Error::other("missing supervisor checkpoint"))?;
        self.app.save_for_handoff(&manifest.snapshot)
    }

    fn release_deferred(&mut self, id: &str) -> io::Result<()> {
        self.check_supervisors()?;
        let mut fence = batch::exit_guard(&self.client_shell_boot_id, id)?;
        #[cfg(windows)]
        let live = batch::live_cutover(id)?;
        #[cfg(windows)]
        if live {
            for runtime in self.app.terminal_runtimes.values() {
                runtime
                    .supervisor()
                    .ok_or(io::ErrorKind::Unsupported)?
                    .check_live_wait()?;
            }
        }
        let mut entered = Vec::new();
        let transition = (|| -> io::Result<()> {
            use std::io::Write as _;
            for runtime in self.app.terminal_runtimes.values() {
                entered.push(runtime);
                #[cfg(windows)]
                if live {
                    runtime
                        .supervisor()
                        .ok_or(io::ErrorKind::Unsupported)?
                        .enter_live_wait()?;
                    continue;
                }
                runtime.enter_wait()?;
            }
            // An interrupted coordinator can distinguish a rejected transition
            // from a lost final response without replaying the commit.
            fence.write_all(id.as_bytes())?;
            fence.sync_all()
        })();
        if let Err(err) = transition {
            // A lost reply can mean the last transition also committed.
            let mut failures = Vec::new();
            for link in entered.into_iter().rev() {
                if let Err(cancel) = link.cancel_wait() {
                    failures.push(cancel.to_string());
                }
            }
            if failures.is_empty() {
                return Err(err);
            }
            return Err(io::Error::other(format!(
                "wait failed: {err}, control rollback uncertain: {}",
                failures.join(", ")
            )));
        }
        // No fallible work between releasing the first and the last controller.
        // Complete_shutdown will notify clients and leave the tickets intact.
        self.handoff_in_progress = true;
        #[cfg(windows)]
        if live {
            self.disconnect_all_clients_for_handoff();
        }
        for (_, runtime) in self.app.terminal_runtimes.drain_for_handoff() {
            runtime.preserve_for_handoff();
        }
        self.finish_live_handoff_shutdown();
        self.should_quit.store(true, Ordering::Release);
        // Only the kernel closing the process descriptors releases this fence.
        std::mem::forget(fence);
        Ok(())
    }

    pub(super) fn deferred_handoff(
        &mut self,
        params: ServerHandoffParams,
        msg: api::ApiRequestMessage,
    ) -> bool {
        if params.phase != Phase::Prepare {
            let result = match params.phase {
                Phase::Inspect | Phase::Cancel => self.check_supervisors(),
                _ => Err(io::Error::other("no matching handoff reservation")),
            };
            self.handoff_reply(msg, result);
            return false;
        }
        if !batch::valid_id(&params.batch) {
            self.handoff_reply(msg, Err(io::ErrorKind::InvalidInput.into()));
            return false;
        }
        if !self.notes_queue.is_idle() {
            self.handoff_reply(
                msg,
                Err(io::Error::other(format!(
                    "notes are busy; retry ({})",
                    super::handoff_preflight::REASON_NOTES_BUSY
                ))),
            );
            return false;
        }
        if let Err(err) = self.server_stop.reserve() {
            self.handoff_reply(msg, Err(err));
            return false;
        }
        let result = self.prepare_deferred(&params.batch);
        let ready = result.is_ok();
        if self.handoff_reply(msg, result) && ready {
            self.await_decision(&params.batch);
        }
        if !self.shutting_down {
            // A cancelled prepare may have installed a provisional batch ID.
            // Refresh the live checkpoint using this server's actual identity.
            crate::platform::pty_supervisor::runtime::DIRTY.store(true, Ordering::Release);
            self.app.unpause_handoff_readers();
            self.server_stop.cancel_reservation();
        }
        self.shutting_down
    }

    fn await_decision(&mut self, id: &str) {
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut heartbeat = Instant::now();
        while Instant::now() < deadline
            && !self.server_stop.is_requested()
            && !self.host_shutdown_requested()
        {
            if heartbeat.elapsed() >= Duration::from_millis(250) {
                if !batch::coordinator_active().unwrap_or(false) {
                    break;
                }
                heartbeat = Instant::now();
            }
            let Ok(msg) = self.app.api_rx.try_recv() else {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            };
            let phase = match &msg.request.method {
                Method::ServerHandoff(params) if params.batch == id => params.phase,
                _ => {
                    self.handoff_reply(msg, Err(io::Error::other("session reserved for handoff")));
                    continue;
                }
            };
            let result = match phase {
                Phase::Check => self.check_supervisors(),
                Phase::Commit => self.release_deferred(id),
                Phase::Cancel => Ok(()),
                _ => Err(io::Error::other("session already reserved")),
            };
            self.handoff_reply(msg, result);
            if matches!(phase, Phase::Cancel | Phase::Commit) {
                break;
            }
        }
    }
}
