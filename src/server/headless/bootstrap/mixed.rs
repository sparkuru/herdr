//! Destination-side helpers for a v3 mixed handoff import.
#[cfg(herdr_pty_supervisor)]
use super::*;
use std::collections::{HashMap, HashSet};
use std::io;
#[cfg(herdr_pty_supervisor)]
use std::time::{Duration, Instant};

fn close_fds(fds: &mut Vec<std::os::fd::RawFd>) {
    for fd in fds.drain(..) {
        let _ = unsafe { libc::close(fd) };
    }
}

pub(super) fn validate_pane_fd_pairing(pane_ids: &[u32], fd_count: usize) -> io::Result<Vec<u32>> {
    let mut seen = HashSet::new();
    for pane_id in pane_ids {
        if !seen.insert(*pane_id) {
            return Err(io::Error::other(
                "handoff manifest has duplicate pane identity",
            ));
        }
    }
    if pane_ids.len() != fd_count {
        return Err(io::Error::other(format!(
            "handoff prepared {} descriptors for {} panes",
            fd_count,
            pane_ids.len()
        )));
    }
    Ok(pane_ids.to_vec())
}

pub(super) fn build_imports(
    manifest: &mut crate::server::handoff::HandoffManifest,
    mut fds: Vec<std::os::fd::RawFd>,
) -> io::Result<HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>> {
    let pane_ids = manifest
        .panes
        .iter()
        .map(|pane| pane.pane_id)
        .collect::<Vec<_>>();
    if let Err(err) = validate_pane_fd_pairing(&pane_ids, fds.len()) {
        close_fds(&mut fds);
        return Err(err);
    }
    let panes = std::mem::take(&mut manifest.panes);
    let expected = panes.len();
    let mut imports = HashMap::with_capacity(expected);
    for (pane, master_fd) in panes.into_iter().zip(fds) {
        let pane_id = pane.pane_id;
        imports.insert(
            pane_id,
            crate::handoff_runtime::ImportedHandoffRuntime {
                master_fd,
                state: pane,
            },
        );
    }
    if imports.len() != expected {
        for import in imports.into_values() {
            let _ = unsafe { libc::close(import.master_fd) };
        }
        return Err(io::Error::other(
            "handoff did not account for every imported runtime",
        ));
    }
    Ok(imports)
}

pub(super) fn ensure_imports_consumed(
    imports: &HashMap<u32, crate::handoff_runtime::ImportedHandoffRuntime>,
) -> io::Result<()> {
    if imports.is_empty() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "handoff left {} prepared runtimes unconsumed",
        imports.len()
    )))
}

#[cfg(herdr_pty_supervisor)]
pub(super) fn claim_supervisors(
    server: &HeadlessServer,
    manifest: &crate::server::handoff::HandoffManifest,
    targets: &HashMap<u32, u64>,
) -> io::Result<()> {
    let fault = std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").ok();
    let mut supervised = manifest.supervisors.keys().copied().collect::<Vec<_>>();
    supervised.sort_unstable();
    let expected_total = supervised.len();
    if expected_total == 0 {
        return Ok(());
    }
    let imported_supervisors = server
        .app
        .terminal_runtimes
        .values()
        .filter(|runtime| runtime.supervisor().is_some())
        .count();
    if imported_supervisors != expected_total {
        return Err(io::Error::other(
            "imported supervisor runtime count does not match handoff tickets",
        ));
    }
    let mut claimed = HashSet::new();
    let mut injected_partial = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut last_error: Option<io::Error> = None;
    loop {
        let mut retryable_pause = false;
        for pane_id in &supervised {
            if claimed.contains(pane_id) {
                continue;
            }
            let ticket = manifest
                .supervisors
                .get(pane_id)
                .ok_or_else(|| io::Error::other("missing supervisor ticket"))?;
            let target = *targets
                .get(&ticket.pid)
                .ok_or_else(|| io::Error::other("missing supervisor handoff target"))?;
            let status = ticket.inspect()?;
            let still_matching = status.pid == ticket.pid
                && status.exit.is_none()
                && (status.generation == ticket.generation
                    || (ticket.generation.checked_add(1) == Some(status.generation)
                        && status.owner == Some(target)));
            if !still_matching {
                return Err(io::Error::other(
                    "supervisor generation changed during partial handoff claim",
                ));
            }
            let mut matched = server.app.terminal_runtimes.values().filter(|runtime| {
                runtime.supervisor().is_some() && runtime.child_pid() == Some(ticket.pid)
            });
            let runtime = matched
                .next()
                .ok_or_else(|| io::Error::other("missing imported supervisor runtime"))?;
            if matched.next().is_some() {
                return Err(io::Error::other(
                    "multiple imported supervisor runtimes match one ticket",
                ));
            }
            let link = runtime
                .supervisor()
                .ok_or_else(|| io::Error::other("missing imported supervisor link"))?;
            match link.claim() {
                Ok(()) => {
                    claimed.insert(*pane_id);
                    if fault.as_deref() == Some("partial_claim")
                        && claimed.len() == 1
                        && !injected_partial
                    {
                        injected_partial = true;
                        last_error = Some(io::Error::other(
                            "test injected retryable failure after first supervisor claim",
                        ));
                        retryable_pause = true;
                        break;
                    }
                }
                Err(err) => {
                    last_error = Some(err);
                    retryable_pause = true;
                    break;
                }
            }
        }
        if claimed.len() == expected_total && !retryable_pause {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(last_error
                .unwrap_or_else(|| io::Error::other("timed out claiming partial mixed handoff")));
        }
        if retryable_pause {
            std::thread::sleep(Duration::from_millis(25));
            continue;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn pane_fd_pairing_rejects_duplicates_and_truncation() {
        assert_eq!(
            validate_pane_fd_pairing(&[3, 1, 2], 3).unwrap(),
            vec![3, 1, 2]
        );
        assert!(validate_pane_fd_pairing(&[3, 1, 3], 3).is_err());
        assert!(validate_pane_fd_pairing(&[3, 1, 2], 2).is_err());
        assert!(validate_pane_fd_pairing(&[3, 1], 3).is_err());
    }
}
