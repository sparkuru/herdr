//! The live manifest is separate from cold session persistence. Never fall
//! through to cold spawn on an authentication or ownership failure.
use super::*;
use crate::platform::pty_supervisor::runtime;
use crate::server::handoff::HandoffManifest;

pub(in crate::server) const VERSION: u32 = 2;

pub(in crate::server) fn validate(manifest: &HandoffManifest) -> io::Result<()> {
    if !runtime::enabled() {
        return Err(io::Error::other("supervision disabled"));
    }
    validate_mapping(manifest)
}

pub(in crate::server) fn validate_mapping(manifest: &HandoffManifest) -> io::Result<()> {
    if manifest.version != VERSION
        || manifest.supervisors.len() != manifest.panes.len()
        || manifest.panes.is_empty()
    {
        return Err(io::Error::other("invalid supervised handoff manifest"));
    }
    let stored = manifest
        .snapshot
        .workspaces
        .iter()
        .flat_map(|ws| &ws.tabs)
        .flat_map(|tab| tab.panes.keys().copied())
        .collect::<HashSet<_>>();
    let mut mapped: HashSet<_> = manifest.supervisors.keys().copied().collect();
    if let Some(identity) = &manifest.recovery {
        let mut detached = HashSet::new();
        for (key, (id, _)) in &identity.detached {
            if !mapped.remove(key)
                || stored.contains(key)
                || !detached.insert(id)
                || identity.bindings.get(id) != Some(&None)
            {
                return Err(io::Error::other("invalid detached terminal slot"));
            }
        }
        if identity.dormant.keys().any(|id| !mapped.insert(*id)) {
            return Err(io::Error::other("dormant pane has a supervisor"));
        }
    }
    // Older manifests and launch registrations may lack metadata. If
    // present, it must identify an actual unbound holder before any claim.
    let mut aliases = HashSet::new();
    for (id, saved) in &manifest.snapshot.pool {
        if saved.terminal.terminal_id.as_ref() != Some(id)
            || manifest.recovery.as_ref().and_then(|r| r.bindings.get(id)) != Some(&None)
        {
            return Err(io::Error::other("invalid background terminal binding"));
        }
        for alias in &saved.aliases {
            if !aliases.insert(alias.as_str()) || !alias.contains(":p") {
                return Err(io::Error::other("invalid background terminal alias"));
            }
        }
    }
    if !aliases.is_empty() {
        for ws in &manifest.snapshot.workspaces {
            let Some(id) = &ws.id else { continue };
            for number in ws.public_pane_numbers.values() {
                let public = crate::workspace::public_pane_id_for_number(id, *number);
                if aliases.contains(public.as_str()) {
                    return Err(io::Error::other("background alias shadows a live pane"));
                }
            }
        }
    }
    if stored != mapped {
        return Err(io::Error::other("incomplete supervisor mapping"));
    }
    let mut ids = HashSet::new();
    let mut panes = HashSet::new();
    let mut hosts = HashSet::new();
    for state in &manifest.panes {
        let ticket = manifest
            .supervisors
            .get(&state.pane_id)
            .ok_or_else(|| io::Error::other("missing supervisor ticket"))?;
        if ticket.pid == 0 || ticket.pid != state.child_pid || !ids.insert(state.child_pid) {
            return Err(io::Error::other("supervisor pane identity mismatch"));
        }
        if ticket.host_key().len() != 32
            || !ticket.host_key().bytes().all(|b| b.is_ascii_hexdigit())
            || !panes.insert(state.pane_id)
            || !hosts.insert(ticket.host_key())
        {
            return Err(io::Error::other("duplicate supervisor binding"));
        }
    }
    let mut layout = Vec::new();
    let mut saved_count = 0;
    for tab in manifest.snapshot.workspaces.iter().flat_map(|ws| &ws.tabs) {
        saved_count += tab.panes.len();
        let mut stack = vec![&tab.layout];
        while let Some(node) = stack.pop() {
            match node {
                crate::persist::LayoutSnapshot::Pane(id) => layout.push(*id),
                crate::persist::LayoutSnapshot::Split { first, second, .. } => {
                    stack.push(first);
                    stack.push(second);
                }
            }
        }
    }
    if saved_count != stored.len()
        || layout.len() != stored.len()
        || layout.into_iter().collect::<HashSet<_>>() != stored
    {
        return Err(io::Error::other("mismatched supervised layout"));
    }
    if let Some(identity) = &manifest.recovery {
        for tab in manifest.snapshot.workspaces.iter().flat_map(|ws| &ws.tabs) {
            for (raw, pane) in &tab.panes {
                if let Some(id) = &pane.terminal_id {
                    if identity.bindings.get(id) != Some(&Some(*raw)) {
                        return Err(io::Error::other("terminal identity mismatch"));
                    }
                } else if identity.dormant.contains_key(raw) {
                    return Err(io::Error::other("unknown dormant terminal"));
                }
            }
        }
        if identity.bindings.keys().any(|id| !id.valid())
            || identity.bindings.len() != stored.len() + identity.detached.len()
            || identity
                .bindings
                .values()
                .flatten()
                .copied()
                .collect::<HashSet<_>>()
                != stored
        {
            return Err(io::Error::other("invalid terminal binding set"));
        }
    }
    Ok(())
}

// Like staged PTY imports, recovery and the server loop run on the same
// thread. A background session may have no active shell until much later.
thread_local! {
    static TRUNCATED_PANES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn prepare(manifest: &mut HandoffManifest, crash: bool) -> io::Result<Vec<i32>> {
    validate(manifest)?;
    if let Some(identity) = &manifest.recovery {
        let by_pane: HashMap<_, _> = identity
            .bindings
            .iter()
            .filter_map(|(id, raw)| raw.map(|raw| (raw, id)))
            .collect();
        for tab in manifest
            .snapshot
            .workspaces
            .iter_mut()
            .flat_map(|ws| &mut ws.tabs)
        {
            for (raw, pane) in &mut tab.panes {
                pane.terminal_id = by_pane.get(raw).copied().cloned();
                pane.dormant = identity.dormant.get(raw).copied();
            }
        }
    }
    for ticket in manifest.supervisors.values() {
        let status = ticket.inspect()?;
        if status.generation != ticket.generation
            || status.exit.is_some()
            || ticket.cursor > status.end
            || (!crash && (status.owner.is_none() || ticket.cursor < status.retained))
        {
            return Err(io::Error::other(
                "supervisor ownership or output position changed",
            ));
        }
    }
    let mut controllers = if crash {
        let ids = manifest.supervisors.keys().copied().collect();
        crate::server::batch::claim_all(&api::socket_path(), manifest, &ids)?.into_iter()
    } else {
        Vec::new().into_iter()
    };
    let mut fds = Vec::new();
    let mut truncated = 0;
    let result = (|| -> io::Result<()> {
        for state in &mut manifest.panes {
            let ticket = &manifest.supervisors[&state.pane_id];
            let controller = if crash {
                let mut controller = controllers
                    .next()
                    .ok_or_else(|| io::Error::other("missing supervisor claim"))?;
                controller.restore_history(state)?;
                truncated += usize::from(state.initial_history_ansi.is_none());
                Some(controller)
            } else {
                None
            };
            fds.push(runtime::stage(ticket.clone(), controller)?);
        }
        Ok(())
    })();
    if let Err(error) = result {
        for fd in fds {
            runtime::discard_stage(fd);
        }
        return Err(error);
    }
    TRUNCATED_PANES.set(truncated);
    Ok(fds)
}

pub(super) fn restore_bindings(
    app: &mut app::App,
    identity: &crate::server::batch::Recovery,
    snapshot: &crate::persist::SessionSnapshot,
    mut detached: HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
) -> io::Result<()> {
    for (key, (id, cwd)) in &identity.detached {
        let mut import = detached.remove(key).ok_or(io::ErrorKind::InvalidData)?;
        let mut state = match snapshot.pool.get(id) {
            Some(saved) => saved.terminal.pool_terminal(id.clone()),
            None => crate::terminal::TerminalState::new(id.clone(), cwd.clone()),
        };
        if let Some(agent) = import.state.agent_state.take() {
            state.restore_handoff_agent_state(agent);
        }
        if let Some(program) = import.state.program_status.take() {
            state.restore_handoff_program_status(program);
        }
        // The actor needs a unique event source, but no PaneState or public
        // route is created for an unbound terminal.
        import.state.pane_id = crate::layout::PaneId::alloc().raw();
        let runtime = crate::terminal::TerminalRuntime::from_handoff_fd(
            import,
            app.state.pane_scrollback_limit_bytes,
            app.state.host_terminal_theme,
            None,
            app.event_tx.clone(),
            app.render_notify.clone(),
            app.render_dirty.clone(),
        )?;
        runtime.sync_detection_authority(&state);
        app.terminal_runtimes.insert(id.clone(), runtime);
        app.state.terminals.insert(id.clone(), state);
    }
    // Surviving children still report their original public pane IDs.
    // Never import process-local raw event sources as aliases.
    crate::workspace::reserve_workspace_names(
        snapshot
            .pool
            .values()
            .flat_map(|item| &item.aliases)
            .filter_map(|alias| alias.split_once(":p").map(|(ws, _)| ws)),
    );
    // IDs are imported before constructing terminal state. Validate the
    // result without moving runtimes out of the app on an error path.
    for (terminal, pane) in &identity.bindings {
        let Some(raw) = *pane else { continue };
        let id = app
            .state
            .pane_id_aliases
            .get(&raw)
            .copied()
            .unwrap_or_else(|| crate::layout::PaneId::from_raw(raw));
        let restored = app
            .state
            .workspaces
            .iter()
            .find_map(|ws| ws.terminal_id(id));
        if restored != Some(terminal)
            || !app.state.terminals.contains_key(terminal)
            || app.terminal_runtimes.get(terminal).is_some() == identity.dormant.contains_key(&raw)
        {
            return Err(io::Error::other("invalid restored terminal binding"));
        }
    }
    if identity.bindings.len() != app.state.terminals.len()
        || app.terminal_runtimes.len() + identity.dormant.len() != identity.bindings.len()
    {
        return Err(io::Error::other("incomplete terminal recovery"));
    }
    Ok(())
}

impl HeadlessServer {
    pub(super) fn checkpoint_supervisors(&mut self) -> io::Result<()> {
        let count = TRUNCATED_PANES.get();
        if count != 0 && !self.handoff_in_progress {
            self.notify_truncated_history(count);
        }
        if self.handoff_in_progress || !runtime::DIRTY.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        #[cfg(debug_assertions)]
        if matches!(
            (
                std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref(),
                self.app.terminal_runtimes.len()
            ),
            (Ok("before_first_checkpoint"), 1) | (Ok("before_second_checkpoint"), 2)
        ) {
            return Ok(());
        }
        self.write_supervisors(self.recovered_batch.clone(), false)
            .map(drop)
            .inspect_err(|_| runtime::DIRTY.store(true, Ordering::Release))
    }

    fn notify_truncated_history(&mut self, count: usize) {
        let Some(id) = self.foreground_client_id else {
            return;
        };
        if !self
            .clients
            .get(&id)
            .is_some_and(|client| client.is_active_shell_client() && client.writer.is_some())
        {
            return;
        }
        let panes = if count == 1 { "pane" } else { "panes" };
        let notice = protocol::SemanticNotification {
            kind: protocol::SemanticNotificationKind::Custom,
            title: "Terminal history truncated during handoff".into(),
            body: Some(format!(
                "Only recent output was retained for {count} {panes}."
            )),
            sound: None,
            agent: None,
            workspace_id: None,
            tab_id: None,
            pane_id: None,
            position: None,
        };
        if self.send_to_client(id, ServerMessage::SemanticNotification(notice)) {
            TRUNCATED_PANES.set(0);
        }
    }

    pub(super) fn recovery_mapping(
        &self,
        batch: Option<String>,
        strict: bool,
    ) -> io::Result<crate::server::batch::Recovery> {
        let mut recovery = crate::server::batch::Recovery {
            boot: crate::server::batch::boot_id()?,
            scope: Some(crate::server::registration::scope(
                &crate::api::socket_path(),
            )?),
            batch,
            bindings: HashMap::new(),
            dormant: HashMap::new(),
            detached: HashMap::new(),
            observed_at: strict.then(SystemTime::now),
            observed_states: HashMap::new(),
        };
        let mut used = HashSet::new();
        for tab in self.app.state.workspaces.iter().flat_map(|ws| &ws.tabs) {
            for (id, pane) in &tab.panes {
                let terminal = &pane.attached_terminal_id;
                used.insert(id.raw());
                recovery.bindings.insert(terminal.clone(), Some(id.raw()));
                if self.app.terminal_runtimes.get(terminal).is_none() {
                    let state = self
                        .app
                        .state
                        .terminals
                        .get(terminal)
                        .ok_or_else(|| io::Error::other("missing dormant terminal"))?;
                    recovery
                        .dormant
                        .insert(id.raw(), state.pending_agent_resume_plan.is_some());
                }
            }
        }
        let mut slots = (0..=u32::MAX).rev().filter(|key| !used.contains(key));
        for (id, runtime) in self.app.terminal_runtimes.iter() {
            if runtime.supervisor().is_none() || recovery.bindings.contains_key(id) {
                continue;
            }
            let terminal = self
                .app
                .state
                .terminals
                .get(id)
                .ok_or_else(|| io::Error::other("missing detached terminal state"))?;
            let slot = slots.next().ok_or(io::ErrorKind::InvalidData)?;
            recovery.bindings.insert(id.clone(), None);
            recovery
                .detached
                .insert(slot, (id.clone(), terminal.cwd.clone()));
        }
        Ok(recovery)
    }

    #[cfg(unix)]
    pub(super) fn map_live_dormant(&self, manifest: &mut HandoffManifest) -> io::Result<()> {
        let recovery = self.recovery_mapping(None, false)?;
        if !recovery.dormant.is_empty() {
            self.app.preserve_pending_sizes(&mut manifest.snapshot);
            manifest.recovery = Some(recovery);
        }
        validate(manifest)
    }

    pub(super) fn write_supervisors(
        &self,
        batch: Option<String>,
        strict: bool,
    ) -> io::Result<Option<HandoffManifest>> {
        let mut recovery = self.recovery_mapping(batch, strict)?;
        let mut panes = Vec::new();
        let mut supervisors = HashMap::new();
        let bound = recovery
            .bindings
            .iter()
            .filter_map(|(id, pane)| pane.map(|raw| (raw, id)));
        let detached = recovery.detached.iter().map(|(slot, (id, _))| (*slot, id));
        for (slot, id) in bound.chain(detached) {
            let Some(terminal) = self.app.terminal_runtimes.get(id) else {
                continue;
            };
            let Some(link) = terminal.supervisor() else {
                continue;
            };
            let mut state = terminal.handoff_runtime_state(slot);
            if let Some(metadata) = self.app.state.terminals.get(id) {
                if strict {
                    recovery.observed_states.insert(id.clone(), metadata.state);
                }
                state.agent_state = metadata.handoff_agent_state();
                state.program_status =
                    metadata.handoff_program_status(terminal.latest_program_status_report());
            }
            supervisors.insert(slot, link.ticket()?);
            panes.push(state);
        }
        if supervisors.is_empty() {
            if strict {
                return Err(io::Error::other("session has no supervised panes"));
            }
            runtime::save(None)?;
            return Ok(None);
        }
        let mut snapshot = self.app.capture_session_snapshot();
        for route in self.app.state.pool_routes.values() {
            if let Some(saved) = snapshot.pool.get_mut(&route.terminal_id) {
                saved.aliases.clone_from(&route.aliases);
                saved.aliases.sort_unstable();
                saved.aliases.dedup();
            }
        }
        let mut manifest = crate::server::handoff::manifest_for(
            snapshot,
            panes,
            None,
            None,
            self.api_window_title.clone(),
            self.host_shutdown_intent.get(),
        );
        manifest.version = VERSION;
        manifest.supervisors = supervisors;
        manifest.recovery = Some(recovery);
        validate(&manifest)?;
        if strict && manifest.panes.len() != self.app.terminal_runtimes.len() {
            return Err(io::Error::other("unmapped terminal runtime"));
        }
        runtime::save(Some(&serde_json::to_vec(&manifest)?))?;
        crate::server::registration::checkpointed(&manifest)?;
        Ok(Some(manifest))
    }
}
