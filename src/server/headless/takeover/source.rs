use super::*;
use std::sync::mpsc::Sender;

impl HeadlessServer {
    pub(super) fn export_terminal(
        &mut self,
        params: AgentExportParams,
        reply: &Sender<String>,
        id: &str,
    ) -> io::Result<String> {
        let _guard = batch::reserve_takeover()?;
        let exchange = Exchange::new(params.transaction)?;
        if batch::directory()?
            .join(exchange.file("group"))
            .try_exists()?
        {
            return self.export_group(&exchange, reply, id);
        }
        let request: Reservation = journal::read(&exchange.file("request"))?;
        let tid = request.terminal.clone();
        if request.source_api()? != api::socket_path()
            || request.target_api()? == api::socket_path()
            || request.boot != batch::boot_id()?
            || request.transaction != exchange.0
            || !tid.valid()
        {
            return Err(io::Error::other("invalid reservation for this session"));
        }
        journal::reconcile_takeover(&request.target_api()?)?;
        let bindings = self.app.state.terminal_bindings();
        let (bound, event_source) = self.export_candidate(&tid, &bindings)?;
        let runtime = self
            .app
            .terminal_runtimes
            .get(&tid)
            .ok_or(io::ErrorKind::NotFound)?;
        runtime.pause_handoff_reader(Duration::from_secs(2))?;
        // After the offer response the API channel no longer delivers
        // failures. Keep a source-side diagnostic without logging the record.
        let result = self.offer_terminal(request, &exchange, reply, id).inspect_err(|error| {
            tracing::warn!(kind = ?error.kind(), os = ?error.raw_os_error(), "takeover source failed");
        });
        if !matches!(result, Ok(true)) {
            if let Some(runtime) = self.app.terminal_runtimes.get(&tid) {
                runtime.set_handoff_reader_paused(false);
            }
        }
        if result? {
            // No intervening input or API dispatch since background_candidate.
            // Unpublish the old route before releasing the source actor. Never
            // run normal close/stop on the transferred supervisor.
            if let Some(target) = bound {
                self.app.background_agent(String::new(), target);
            }
            self.shutdown_terminal_stream_clients(tid.as_str(), "terminal transferred".into());
            if let Some(runtime) = self.app.terminal_runtimes.remove(&tid) {
                runtime.preserve_for_handoff();
            }
            if !self.app.retire_pool_runtime(event_source) {
                self.suspend_takeover();
                return Err(io::Error::other("source binding could not be retired"));
            }
        }
        // The export response was already sent when the private offer was ready.
        Ok(String::new())
    }

    fn offer_terminal(
        &mut self,
        request: Reservation,
        exchange: &Exchange,
        reply: &Sender<String>,
        id: &str,
    ) -> io::Result<bool> {
        let mut source = self.takeover_checkpoint()?;
        let offer = layout::extract(&mut source, &request.terminal)?;
        let runtime = self
            .app
            .terminal_runtimes
            .get(&request.terminal)
            .ok_or(io::ErrorKind::NotFound)?;
        #[cfg(unix)]
        let offer = {
            let mut offer = offer;
            offer.state.initial_history_ansi = runtime.handoff_history_ansi();
            offer
        };
        let status = offer.ticket.inspect()?;
        if status.owner.is_none()
            || status.exit.is_some()
            || status.generation != offer.ticket.generation
            || offer.ticket.cursor < status.retained
            || offer.ticket.cursor > status.end
        {
            return Err(io::Error::other(
                "source supervisor or output cursor changed",
            ));
        }
        journal::write(&exchange.file("offer"), &offer)?;
        reply
            .send(ok(id.to_owned())?)
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        let (connection, target): (u64, HandoffManifest) =
            self.wait_for_ready(exchange, "request")?;
        let mut decision = journal::Decision {
            progress: Default::default(),
            request,
            ticket: offer.ticket,
            source,
            target,
            connection: journal::Connections::Single(connection),
        };
        let link = runtime.supervisor().ok_or(io::ErrorKind::NotConnected)?;
        if let Err(error) = decision.prepare() {
            if decision.published() {
                self.suspend_takeover();
            }
            return Err(error);
        }
        #[cfg(debug_assertions)]
        if std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref()
            == Ok("takeover_before_transfer")
        {
            std::process::exit(85);
        }
        let transfer = link.transfer(connection).inspect_err(|error| {
            tracing::warn!(%error, "takeover transfer needs host reconciliation");
        });
        #[cfg(debug_assertions)]
        if transfer.is_ok()
            && std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref()
                == Ok("takeover_after_transfer")
        {
            std::process::exit(86);
        }
        // A missing response is not a rollback. Only this exact standby
        // and the predicted generation may win the decision.
        let committed = match decision.committed() {
            Ok(committed) => committed,
            Err(error) => {
                self.suspend_takeover();
                return Err(error);
            }
        };
        if let Err(error) = decision.finish(committed) {
            self.suspend_takeover();
            return Err(error);
        }
        if !committed {
            // A disconnected source cannot safely resume its local actor.
            // Keep the original checkpoint for a fresh authenticated claim.
            if !decision.ticket.inspect().is_ok_and(|s| {
                s.owner == status.owner && s.generation == status.generation && s.exit.is_none()
            }) {
                self.suspend_takeover();
            }
            transfer?;
        }
        Ok(committed)
    }

    pub(super) fn export_candidate(
        &self,
        tid: &TerminalId,
        bindings: &HashMap<&TerminalId, String>,
    ) -> io::Result<(Option<PaneTarget>, crate::layout::PaneId)> {
        if self.terminal_attach_owners.contains_key(tid.as_str())
            || self
                .pending_alt_screen_reads
                .iter()
                .any(|read| read.terminal_id == *tid)
            || self.app.state.direct_attach_resize_locks.contains(tid)
        {
            return Err(io::Error::other(
                "terminal is controlled or being read by another client",
            ));
        }
        let bound = bindings.get(tid).map(|pane_id| PaneTarget {
            pane_id: pane_id.clone(),
        });
        if let Some(target) = &bound {
            let (_, _, resolved) = self
                .app
                .background_candidate(target)
                .map_err(|(_, reason)| io::Error::other(reason))?;
            if resolved != *tid {
                return Err(io::Error::other("terminal binding changed"));
            }
        } else if !self.app.is_pool_terminal(tid) {
            return Err(io::Error::other("terminal not found in source session"));
        }
        let runtime = self
            .app
            .terminal_runtimes
            .get(tid)
            .ok_or(io::ErrorKind::NotFound)?;
        let link = runtime.supervisor().ok_or(io::ErrorKind::Unsupported)?;
        if link.stop_pending() {
            return Err(io::Error::other("terminal is stopping"));
        }
        if !link.ticket()?.supports_callbacks() {
            return Err(io::Error::other(
                "source terminal lacks transferable callbacks",
            ));
        }
        Ok((bound, runtime.event_source()))
    }

    pub(super) fn wait_for_ready<T: serde::de::DeserializeOwned>(
        &self,
        exchange: &Exchange,
        request: &str,
    ) -> io::Result<T> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let dir = batch::directory()?;
        let ready = exchange.file("ready");
        let ready_path = dir.join(&ready);
        let request_path = dir.join(exchange.file(request));
        loop {
            self.takeover_available()?;
            // The target publishes by atomic rename. Avoid repeatedly
            // pinning its publication directory while it builds the import.
            if ready_path.try_exists()? {
                return journal::read(&ready).inspect_err(|error| {
                    tracing::warn!(%error, "takeover source could not read standby record");
                });
            }
            if Instant::now() >= deadline || !request_path.try_exists()? {
                tracing::warn!("takeover standby timed out or was cancelled");
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
