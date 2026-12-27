//! Build both post-transfer checkpoints without publishing a pane or
//! changing the original split tree while the handoff is still cancellable.
use super::*;
use crate::persist::{LayoutSnapshot as Layout, TabSnapshot};

fn without(node: Layout, raw: u32) -> Option<Layout> {
    match node {
        Layout::Pane(id) => (id != raw).then_some(Layout::Pane(id)),
        Layout::Split {
            direction,
            ratio,
            first,
            second,
        } => match (without(*first, raw), without(*second, raw)) {
            (Some(a), Some(b)) => Some(Layout::Split {
                direction,
                ratio,
                first: Box::new(a),
                second: Box::new(b),
            }),
            (a, b) => a.or(b),
        },
    }
}

fn shifted(index: usize, removed: usize, remaining: usize) -> usize {
    (index - usize::from(index > removed)).min(remaining.saturating_sub(1))
}

pub(super) fn detach(
    snapshot: &mut crate::persist::SessionSnapshot,
    raw: u32,
    refresh_identity: bool,
) -> io::Result<PaneSnapshot> {
    let (w, t) = snapshot
        .workspaces
        .iter()
        .enumerate()
        .find_map(|(i, ws)| {
            ws.tabs
                .iter()
                .position(|tab| tab.panes.contains_key(&raw))
                .map(|t| (i, t))
        })
        .ok_or(io::ErrorKind::InvalidData)?;
    let ws = &mut snapshot.workspaces[w];
    ws.public_pane_numbers.remove(&raw);
    let tab = &mut ws.tabs[t];
    let saved = tab.panes.remove(&raw).ok_or(io::ErrorKind::InvalidData)?;
    let tree = std::mem::replace(&mut tab.layout, Layout::Pane(raw));
    if let Some(tree) = without(tree, raw) {
        tab.layout = tree;
        let fallback = tab.panes.keys().min().copied();
        if tab.root_pane == Some(raw) {
            tab.root_pane = fallback;
        }
        if tab.focused == Some(raw) {
            tab.focused = tab.root_pane;
            tab.zoomed = false;
        }
    } else {
        if t >= ws.public_tab_numbers.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        ws.tabs.remove(t);
        ws.public_tab_numbers.remove(t);
        ws.active_tab = shifted(ws.active_tab, t, ws.tabs.len());
        if ws.tabs.is_empty() {
            snapshot.workspaces.remove(w);
            let n = snapshot.workspaces.len();
            snapshot.active = snapshot.active.filter(|_| n != 0).map(|i| shifted(i, w, n));
            snapshot.selected = shifted(snapshot.selected, w, n);
            return Ok(saved);
        }
    }
    // Mirror capture_workspace when the first root has moved. A crash
    // before the next autosave must not restore the departed pane's cwd.
    if refresh_identity {
        if let Some(root) = ws
            .tabs
            .first()
            .and_then(|tab| tab.panes.get(&tab.root_pane?))
        {
            ws.identity_cwd.clone_from(&root.cwd);
        }
    }
    Ok(saved)
}

pub(super) fn extract(manifest: &mut HandoffManifest, id: &TerminalId) -> io::Result<Offer> {
    let offer = extract_member(manifest, id)?;
    if !manifest.supervisors.is_empty() {
        reattach::validate_mapping(manifest)?;
    }
    Ok(offer)
}

pub(super) fn extract_member(manifest: &mut HandoffManifest, id: &TerminalId) -> io::Result<Offer> {
    let identity = manifest
        .recovery
        .as_mut()
        .ok_or(io::ErrorKind::InvalidData)?;
    let (raw, mut pane) = match identity
        .bindings
        .remove(id)
        .ok_or(io::ErrorKind::NotFound)?
    {
        Some(raw) => (raw, detach(&mut manifest.snapshot, raw, true)?),
        None => {
            let slot = identity
                .detached
                .iter()
                .find_map(|(k, (tid, _))| (tid == id).then_some(*k))
                .ok_or(io::ErrorKind::InvalidData)?;
            identity.detached.remove(&slot);
            (
                slot,
                manifest
                    .snapshot
                    .pool
                    .remove(id)
                    .ok_or(io::ErrorKind::InvalidData)?
                    .terminal,
            )
        }
    };
    pane.launch_argv = None;
    identity.observed_states.remove(id);
    let mut ticket = manifest
        .supervisors
        .remove(&raw)
        .ok_or(io::ErrorKind::NotFound)?;
    ticket.pin_origin(&api::socket_path())?;
    let index = manifest
        .panes
        .iter()
        .position(|p| p.pane_id == raw)
        .ok_or(io::ErrorKind::InvalidData)?;
    let state = manifest.panes.remove(index);
    Ok(Offer {
        ticket,
        pane,
        state,
    })
}

pub(super) fn mount(
    manifest: &mut HandoffManifest,
    workspace: &str,
    id: &TerminalId,
    offer: Offer,
) -> io::Result<()> {
    let raw = offer.state.pane_id;
    let pane = bind(manifest, id, offer)?;
    let snapshot = &mut manifest.snapshot;
    let w = snapshot
        .workspaces
        .iter()
        .position(|ws| ws.id.as_deref() == Some(workspace))
        .ok_or(io::ErrorKind::NotFound)?;
    let ws = &mut snapshot.workspaces[w];
    ws.public_pane_numbers
        .insert(raw, ws.next_public_pane_number);
    ws.next_public_pane_number = ws
        .next_public_pane_number
        .checked_add(1)
        .ok_or(io::ErrorKind::InvalidData)?;
    ws.public_tab_numbers.push(ws.next_public_tab_number);
    ws.next_public_tab_number = ws
        .next_public_tab_number
        .checked_add(1)
        .ok_or(io::ErrorKind::InvalidData)?;
    ws.active_tab = ws.tabs.len();
    ws.tabs.push(TabSnapshot {
        custom_name: None,
        layout: Layout::Pane(raw),
        panes: HashMap::from([(raw, pane)]),
        zoomed: false,
        focused: Some(raw),
        root_pane: Some(raw),
    });
    snapshot.active = Some(w);
    snapshot.selected = w;
    reattach::validate_mapping(manifest)
}

pub(super) fn bind(
    manifest: &mut HandoffManifest,
    id: &TerminalId,
    offer: Offer,
) -> io::Result<PaneSnapshot> {
    let Offer {
        mut ticket,
        pane,
        mut state,
    } = offer;
    let raw = state.pane_id;
    let identity = manifest
        .recovery
        .as_mut()
        .ok_or(io::ErrorKind::InvalidData)?;
    if identity.bindings.insert(id.clone(), Some(raw)).is_some()
        || manifest
            .supervisors
            .values()
            .any(|existing| existing.same_host(&ticket))
    {
        return Err(io::Error::other(
            "terminal already present in target session",
        ));
    }
    state.initial_history_ansi = None;
    manifest.panes.push(state);
    ticket.generation = ticket
        .generation
        .checked_add(1)
        .ok_or(io::ErrorKind::InvalidData)?;
    if manifest.supervisors.insert(raw, ticket).is_some() {
        return Err(io::Error::other("target supervisor slot collision"));
    }
    Ok(pane)
}
