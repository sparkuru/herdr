//! The live manifest is separate from cold session persistence. Never fall
//! through to cold spawn on an authentication or ownership failure.
use super::*;
use crate::platform::pty_supervisor::runtime;
use crate::server::handoff::HandoffManifest;

pub(in crate::server) const VERSION: u32 = 2;
/// Mixed direct and supervisor panes use a separate private manifest version.
#[cfg(unix)]
pub(in crate::server) const MIXED_VERSION: u32 = 3;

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

#[cfg(unix)]
fn validate_mixed_mapping(manifest: &HandoffManifest) -> io::Result<()> {
    if manifest.version != MIXED_VERSION
        || manifest.panes.is_empty()
        || manifest.supervisors.is_empty()
        || manifest.supervisors.len() >= manifest.panes.len()
    {
        return Err(io::Error::other("invalid mixed handoff manifest"));
    }
    let stored = manifest
        .snapshot
        .workspaces
        .iter()
        .flat_map(|ws| &ws.tabs)
        .flat_map(|tab| tab.panes.keys().copied())
        .collect::<HashSet<_>>();
    let mut dormant = HashSet::new();
    if let Some(identity) = &manifest.recovery {
        if !identity.detached.is_empty() {
            return Err(io::Error::other(
                "mixed handoff does not support detached terminals",
            ));
        }
        for id in identity.dormant.keys() {
            if manifest.supervisors.contains_key(id) {
                return Err(io::Error::other("dormant pane has a supervisor"));
            }
            if !stored.contains(id) {
                return Err(io::Error::other("invalid dormant terminal slot"));
            }
            dormant.insert(*id);
        }
    }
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
    let mut ids = HashSet::new();
    let mut panes = HashSet::new();
    let mut hosts = HashSet::new();
    for state in &manifest.panes {
        if !panes.insert(state.pane_id) {
            return Err(io::Error::other("duplicate mixed pane mapping"));
        }
        if state.child_pid == 0 || !ids.insert(state.child_pid) {
            return Err(io::Error::other("mixed pane identity mismatch"));
        }
        if let Some(ticket) = manifest.supervisors.get(&state.pane_id) {
            if ticket.pid != state.child_pid {
                return Err(io::Error::other("supervisor pane identity mismatch"));
            }
            if ticket.host_key().len() != 32
                || !ticket.host_key().bytes().all(|b| b.is_ascii_hexdigit())
                || !hosts.insert(ticket.host_key())
            {
                return Err(io::Error::other("duplicate supervisor binding"));
            }
        }
    }
    if manifest
        .supervisors
        .keys()
        .any(|pane_id| !panes.contains(pane_id))
    {
        return Err(io::Error::other("unmapped supervisor ticket"));
    }
    if panes.iter().any(|pane_id| dormant.contains(pane_id)) {
        return Err(io::Error::other("dormant pane in handoff mapping"));
    }
    let mut expected = stored.clone();
    for pane_id in &dormant {
        expected.remove(pane_id);
    }
    if panes != expected {
        return Err(io::Error::other("incomplete mixed handoff mapping"));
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

fn rewrite_snapshot_bindings(manifest: &mut HandoffManifest) {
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
}

fn inspect_supervisor(ticket: &runtime::Ticket, crash: bool) -> io::Result<()> {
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
    Ok(())
}

#[cfg(unix)]
struct DirectFdGuard {
    fds: Vec<i32>,
    armed: bool,
}

#[cfg(unix)]
impl DirectFdGuard {
    fn new(fds: Vec<i32>) -> Self {
        Self { fds, armed: true }
    }

    fn fds(&self) -> &[i32] {
        &self.fds
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

#[cfg(unix)]
impl Drop for DirectFdGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut seen = HashSet::new();
        for &fd in &self.fds {
            if fd >= 0 && seen.insert(fd) {
                let _ = unsafe { libc::close(fd) };
            }
        }
    }
}

// Like staged PTY imports, recovery and the server loop run on the same
// thread. A background session may have no active shell until much later.
thread_local! {
    static TRUNCATED_PANES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn prepare(manifest: &mut HandoffManifest, crash: bool) -> io::Result<Vec<i32>> {
    if manifest.version != VERSION {
        return Err(io::Error::other("invalid supervised handoff manifest"));
    }
    validate(manifest)?;
    rewrite_snapshot_bindings(manifest);
    for ticket in manifest.supervisors.values() {
        inspect_supervisor(ticket, crash)?;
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

#[cfg(unix)]
pub(super) fn prepare_mixed(
    manifest: &mut HandoffManifest,
    direct_fds: Vec<i32>,
) -> io::Result<Vec<i32>> {
    let direct = DirectFdGuard::new(direct_fds);
    if !runtime::enabled() {
        return Err(io::Error::other("supervision disabled"));
    }
    prepare_mixed_ready(
        manifest,
        direct,
        |ticket| inspect_supervisor(ticket, false),
        |ticket| runtime::stage(ticket.clone(), None),
        runtime::discard_stage,
    )
}

#[cfg(unix)]
fn prepare_mixed_ready<I, F, D>(
    manifest: &mut HandoffManifest,
    direct: DirectFdGuard,
    mut inspect: I,
    mut stage: F,
    mut discard: D,
) -> io::Result<Vec<i32>>
where
    I: FnMut(&runtime::Ticket) -> io::Result<()>,
    F: FnMut(&runtime::Ticket) -> io::Result<i32>,
    D: FnMut(i32),
{
    validate_mixed_mapping(manifest)?;
    {
        let mut seen = HashSet::new();
        for &fd in direct.fds() {
            if fd < 0 || !seen.insert(fd) {
                return Err(io::Error::other(
                    "invalid or duplicate direct handoff descriptor",
                ));
            }
        }
    }
    let direct_count = manifest
        .panes
        .iter()
        .filter(|state| !manifest.supervisors.contains_key(&state.pane_id))
        .count();
    if direct.fds().len() != direct_count {
        return Err(io::Error::other(
            "direct handoff descriptor count does not match panes",
        ));
    }
    rewrite_snapshot_bindings(manifest);
    for ticket in manifest.supervisors.values() {
        inspect(ticket)?;
    }
    let result = {
        let direct_fds = direct.fds();
        let mut next_direct = direct_fds.iter().copied();
        let mut used: HashSet<i32> = direct_fds.iter().copied().collect();
        let mut staged = Vec::new();
        let prepared = (|| -> io::Result<Vec<i32>> {
            let mut fds = Vec::with_capacity(manifest.panes.len());
            for state in &manifest.panes {
                if let Some(ticket) = manifest.supervisors.get(&state.pane_id) {
                    let fd = stage(ticket)?;
                    if fd < 0 || !used.insert(fd) {
                        return Err(io::Error::other(
                            "duplicate or invalid staged handoff descriptor",
                        ));
                    }
                    staged.push(fd);
                    fds.push(fd);
                } else {
                    let fd = next_direct
                        .next()
                        .ok_or_else(|| io::Error::other("missing direct handoff descriptor"))?;
                    fds.push(fd);
                }
            }
            if next_direct.next().is_some() {
                return Err(io::Error::other("extra direct handoff descriptor"));
            }
            Ok(fds)
        })();
        if prepared.is_err() {
            for fd in staged {
                discard(fd);
            }
        }
        prepared
    };
    match result {
        Ok(fds) => {
            TRUNCATED_PANES.set(0);
            direct.disarm();
            Ok(fds)
        }
        Err(error) => Err(error),
    }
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
        if manifest.version == MIXED_VERSION {
            if !runtime::enabled() {
                return Err(io::Error::other("supervision disabled"));
            }
            return validate_mixed_mapping(manifest);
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::platform::pty_supervisor::runtime::Ticket;

    fn pane_state(pane_id: u32, child_pid: u32) -> crate::handoff_runtime::HandoffRuntimeState {
        crate::handoff_runtime::HandoffRuntimeState {
            pane_id,
            child_pid,
            rows: 24,
            cols: 80,
            cell_width_px: 0,
            cell_height_px: 0,
            keyboard_protocol_flags: 0,
            keyboard_protocol_ansi: None,
            input_state: None,
            terminal_title: None,
            initial_history_ansi: None,
            agent_state: None,
            program_status: None,
        }
    }

    fn snapshot_with_panes(ids: &[u32]) -> crate::persist::SessionSnapshot {
        let tabs = ids
            .iter()
            .map(|&id| crate::persist::TabSnapshot {
                custom_name: None,
                layout: crate::persist::LayoutSnapshot::Pane(id),
                panes: HashMap::from([(
                    id,
                    crate::persist::snapshot::PaneSnapshot {
                        dormant: None,
                        terminal_id: None,
                        cwd: std::path::PathBuf::from("/tmp"),
                        label: None,
                        agent_name: None,
                        managed_agent_kind: None,
                        agent_session: None,
                        agent_resume: None,
                        launch_argv: None,
                        terminal_size: None,
                        last_agent: None,
                    },
                )]),
                zoomed: false,
                focused: Some(id),
                root_pane: Some(id),
            })
            .collect();
        let workspace = crate::persist::WorkspaceSnapshot {
            id: None,
            state_nonce: None,
            custom_name: None,
            identity_cwd: std::path::PathBuf::from("/tmp"),
            worktree_space: None,
            public_pane_numbers: HashMap::new(),
            next_public_pane_number: 0,
            public_tab_numbers: Vec::new(),
            next_public_tab_number: 0,
            tabs,
            active_tab: 0,
        };
        crate::persist::SessionSnapshot {
            version: 3,
            workspaces: vec![workspace],
            pool: HashMap::new(),
            active: None,
            selected: 0,
            sidebar_width: None,
            sidebar_section_split: None,
            collapsed_space_keys: HashSet::new(),
        }
    }

    fn ticket(host: u32, pid: u32) -> Ticket {
        serde_json::from_value(serde_json::json!({
            "name": format!("{host:032x}"),
            "instance": vec![host as u8; 16],
            "pid": pid,
            "generation": 3,
            "cursor": 5,
        }))
        .expect("test ticket")
    }

    fn mixed_manifest(
        snapshot_ids: &[u32],
        panes: &[(u32, u32)],
        supervisors: &[(u32, u32, u32)],
    ) -> HandoffManifest {
        let states = panes
            .iter()
            .map(|&(pane_id, child_pid)| pane_state(pane_id, child_pid))
            .collect();
        let mut manifest = crate::server::handoff::manifest_for(
            snapshot_with_panes(snapshot_ids),
            states,
            None,
            None,
            None,
            None,
        );
        manifest.version = MIXED_VERSION;
        for &(pane_id, host, pid) in supervisors {
            manifest.supervisors.insert(pane_id, ticket(host, pid));
        }
        manifest
    }

    fn attach_identity(
        manifest: &mut HandoffManifest,
    ) -> HashMap<u32, crate::terminal::TerminalId> {
        let mut by_raw = HashMap::new();
        let mut bindings = HashMap::new();
        for ws in &mut manifest.snapshot.workspaces {
            for tab in &mut ws.tabs {
                for (raw, pane) in &mut tab.panes {
                    let id = crate::terminal::TerminalId::alloc();
                    pane.terminal_id = Some(id.clone());
                    bindings.insert(id.clone(), Some(*raw));
                    by_raw.insert(*raw, id);
                }
            }
        }
        manifest.recovery = Some(crate::server::batch::Recovery {
            boot: "test-boot".into(),
            scope: None,
            batch: None,
            bindings,
            dormant: HashMap::new(),
            detached: HashMap::new(),
            observed_at: None,
            observed_states: HashMap::new(),
        });
        by_raw
    }

    fn open_pipe() -> (i32, i32) {
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        (fds[0], fds[1])
    }

    fn assert_fd_open(fd: i32) {
        assert!(
            unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0,
            "fd {fd} should be open"
        );
    }

    fn assert_fd_closed(fd: i32) {
        assert_eq!(
            unsafe { libc::fcntl(fd, libc::F_GETFD) },
            -1,
            "fd {fd} should be closed"
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EBADF)
        );
    }

    #[test]
    fn mixed_prepare_maps_direct_descriptors_in_pane_order() {
        let mut manifest = mixed_manifest(
            &[10, 11, 13, 12],
            &[(10, 100), (11, 200), (13, 400), (12, 300)],
            &[(11, 1, 200), (13, 2, 400)],
        );
        let terminals = attach_identity(&mut manifest);
        for ws in &mut manifest.snapshot.workspaces {
            for tab in &mut ws.tabs {
                for pane in tab.panes.values_mut() {
                    pane.terminal_id = None;
                }
            }
        }
        let first = open_pipe();
        let second = open_pipe();
        let mut staged = [0x7001, 0x7002].into_iter();
        let mut inspected = 0;
        let fds = prepare_mixed_ready(
            &mut manifest,
            DirectFdGuard::new(vec![first.0, second.0]),
            |_| {
                inspected += 1;
                Ok(())
            },
            |_| Ok(staged.next().expect("staged descriptor")),
            |_| panic!("successful preparation must not discard a descriptor"),
        )
        .expect("mixed preparation should succeed");

        assert_eq!(inspected, 2);
        assert_eq!(fds, vec![first.0, 0x7001, 0x7002, second.0]);
        assert_fd_open(first.0);
        assert_fd_open(second.0);

        let mut restored = HashMap::new();
        for ws in &manifest.snapshot.workspaces {
            for tab in &ws.tabs {
                for (raw, pane) in &tab.panes {
                    restored.insert(*raw, pane.terminal_id.clone());
                }
            }
        }
        for (raw, id) in terminals {
            assert_eq!(restored[&raw].as_ref(), Some(&id));
        }

        unsafe {
            libc::close(first.0);
            libc::close(first.1);
            libc::close(second.0);
            libc::close(second.1);
        }
    }

    #[test]
    fn mixed_prepare_rolls_back_staged_and_direct_fds_on_stage_failure() {
        let mut manifest = mixed_manifest(
            &[10, 11, 13, 12],
            &[(10, 100), (11, 200), (13, 400), (12, 300)],
            &[(11, 1, 200), (13, 2, 400)],
        );
        let first = open_pipe();
        let second = open_pipe();
        let staged = open_pipe();
        let mut calls = 0;
        let mut discarded = Vec::new();
        let result = prepare_mixed_ready(
            &mut manifest,
            DirectFdGuard::new(vec![first.0, second.0]),
            |_| Ok(()),
            |_| {
                calls += 1;
                if calls == 1 {
                    Ok(staged.0)
                } else {
                    Err(io::Error::other("stage failed"))
                }
            },
            |fd| {
                discarded.push(fd);
                let _ = unsafe { libc::close(fd) };
            },
        );

        assert!(result.is_err());
        assert_eq!(discarded, vec![staged.0]);
        assert_fd_closed(staged.0);
        assert_fd_closed(first.0);
        assert_fd_closed(second.0);
        assert_fd_open(first.1);
        assert_fd_open(second.1);
        assert_fd_open(staged.1);
        unsafe {
            libc::close(first.1);
            libc::close(second.1);
            libc::close(staged.1);
        }
    }

    #[test]
    fn mixed_prepare_closes_direct_fds_when_ticket_inspection_fails() {
        let mut manifest = mixed_manifest(&[10, 11], &[(10, 100), (11, 200)], &[(11, 1, 200)]);
        let direct = open_pipe();
        let result = prepare_mixed_ready(
            &mut manifest,
            DirectFdGuard::new(vec![direct.0]),
            |_| Err(io::Error::other("stale ticket")),
            |_| panic!("inspection failure must not stage"),
            |_| panic!("inspection failure must not discard"),
        );

        assert!(result.is_err());
        assert_fd_closed(direct.0);
        assert_fd_open(direct.1);
        unsafe { libc::close(direct.1) };
    }

    #[test]
    fn mixed_prepare_rejects_descriptor_count_mismatch_and_closes_all() {
        let mut manifest = mixed_manifest(&[10, 11], &[(10, 100), (11, 200)], &[(11, 1, 200)]);
        let first = open_pipe();
        let second = open_pipe();
        let result = prepare_mixed_ready(
            &mut manifest,
            DirectFdGuard::new(vec![first.0, second.0]),
            |_| panic!("count mismatch must not inspect"),
            |_| panic!("count mismatch must not stage"),
            |_| panic!("count mismatch must not discard"),
        );

        assert!(result.is_err());
        assert_fd_closed(first.0);
        assert_fd_closed(second.0);
        assert_fd_open(first.1);
        assert_fd_open(second.1);
        unsafe {
            libc::close(first.1);
            libc::close(second.1);
        }
    }

    #[test]
    fn mixed_prepare_rejects_duplicate_direct_fds() {
        let mut manifest = mixed_manifest(
            &[10, 11, 12],
            &[(10, 100), (11, 200), (12, 300)],
            &[(11, 1, 200)],
        );
        let direct = open_pipe();
        let result = prepare_mixed_ready(
            &mut manifest,
            DirectFdGuard::new(vec![direct.0, direct.0]),
            |_| panic!("duplicate descriptors must not inspect"),
            |_| panic!("duplicate descriptors must not stage"),
            |_| panic!("duplicate descriptors must not discard"),
        );

        assert!(result.is_err());
        assert_fd_closed(direct.0);
        assert_fd_open(direct.1);
        unsafe { libc::close(direct.1) };
    }

    #[test]
    fn public_prepare_mixed_closes_direct_fds_when_supervision_disabled() {
        let mut manifest = mixed_manifest(&[10, 11], &[(10, 100), (11, 200)], &[(11, 1, 200)]);
        let direct = open_pipe();
        let result = prepare_mixed(&mut manifest, vec![direct.0]);

        assert!(result.is_err());
        assert_fd_closed(direct.0);
        assert_fd_open(direct.1);
        unsafe { libc::close(direct.1) };
    }

    #[test]
    fn mixed_prepare_rejects_v2_manifest_and_closes_direct_fds() {
        let mut manifest = mixed_manifest(
            &[10, 11],
            &[(10, 100), (11, 200)],
            &[(10, 1, 100), (11, 2, 200)],
        );
        manifest.version = VERSION;
        let direct = open_pipe();
        let result = prepare_mixed_ready(
            &mut manifest,
            DirectFdGuard::new(vec![direct.0]),
            |_| panic!("v2 must not inspect"),
            |_| panic!("v2 must not stage"),
            |_| panic!("v2 must not discard"),
        );

        assert!(result.is_err());
        assert_fd_closed(direct.0);
        assert_fd_open(direct.1);
        unsafe { libc::close(direct.1) };
        let mut mixed = mixed_manifest(&[10, 11], &[(10, 100), (11, 200)], &[(11, 1, 200)]);
        assert!(prepare(&mut mixed, false).is_err());
    }

    #[test]
    fn mixed_mapping_accepts_dormant_rejects_detached_and_v2_rejects_v3() {
        let mut manifest = mixed_manifest(&[10, 11, 12], &[(10, 100), (11, 200)], &[(11, 1, 200)]);
        attach_identity(&mut manifest);
        manifest
            .recovery
            .as_mut()
            .expect("recovery")
            .dormant
            .insert(12, true);
        validate_mixed_mapping(&manifest).expect("mixed mapping with dormant pane");
        assert!(validate_mapping(&manifest).is_err());

        let mut detached = mixed_manifest(&[10, 11, 12], &[(10, 100), (11, 200)], &[(11, 1, 200)]);
        attach_identity(&mut detached);
        {
            let recovery = detached.recovery.as_mut().expect("recovery");
            let terminal = crate::terminal::TerminalId::alloc();
            recovery.bindings.insert(terminal.clone(), None);
            recovery
                .detached
                .insert(900, (terminal, std::path::PathBuf::from("/tmp")));
        }
        detached.supervisors.insert(900, ticket(9, 500));
        detached.panes.push(pane_state(900, 500));
        assert!(validate_mixed_mapping(&detached).is_err());

        let direct_only = mixed_manifest(&[10, 11], &[(10, 100), (11, 200)], &[]);
        assert!(validate_mixed_mapping(&direct_only).is_err());

        let mut supervised_only = mixed_manifest(
            &[10, 11],
            &[(10, 100), (11, 200)],
            &[(10, 1, 100), (11, 2, 200)],
        );
        assert!(validate_mixed_mapping(&supervised_only).is_err());
        supervised_only.version = VERSION;
        validate_mapping(&supervised_only).expect("v2 remains valid");
    }

    #[test]
    fn mixed_mapping_rejects_dormant_duplicate_and_misaligned_bindings() {
        let mut dormant_supervisor = mixed_manifest(
            &[10, 11, 12],
            &[(10, 100), (11, 200), (12, 300)],
            &[(11, 1, 200)],
        );
        attach_identity(&mut dormant_supervisor);
        dormant_supervisor
            .recovery
            .as_mut()
            .expect("recovery")
            .dormant
            .insert(12, true);
        dormant_supervisor.supervisors.insert(12, ticket(3, 300));
        assert!(validate_mixed_mapping(&dormant_supervisor).is_err());

        let mut dormant_direct = mixed_manifest(
            &[10, 11, 12],
            &[(10, 100), (11, 200), (12, 300)],
            &[(11, 1, 200)],
        );
        attach_identity(&mut dormant_direct);
        dormant_direct
            .recovery
            .as_mut()
            .expect("recovery")
            .dormant
            .insert(12, true);
        assert!(validate_mixed_mapping(&dormant_direct).is_err());

        let duplicate_panes = mixed_manifest(
            &[10, 11],
            &[(10, 100), (11, 200), (11, 201)],
            &[(11, 1, 200)],
        );
        assert!(validate_mixed_mapping(&duplicate_panes).is_err());

        let duplicate_pids = mixed_manifest(&[10, 11], &[(10, 200), (11, 200)], &[(11, 1, 200)]);
        assert!(validate_mixed_mapping(&duplicate_pids).is_err());

        let mismatched_pid = mixed_manifest(&[10, 11], &[(10, 100), (11, 200)], &[(11, 1, 999)]);
        assert!(validate_mixed_mapping(&mismatched_pid).is_err());

        let orphan_ticket = mixed_manifest(
            &[10, 11, 12],
            &[(10, 100), (11, 200), (12, 300)],
            &[(11, 1, 200), (99, 2, 999)],
        );
        assert!(validate_mixed_mapping(&orphan_ticket).is_err());

        let duplicate_hosts = mixed_manifest(
            &[10, 11, 12],
            &[(10, 100), (11, 200), (12, 300)],
            &[(10, 1, 100), (11, 1, 200)],
        );
        assert!(validate_mixed_mapping(&duplicate_hosts).is_err());
    }
}
