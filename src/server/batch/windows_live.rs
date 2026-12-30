//! A pre-started receiver uses the existing authenticated batch recovery path.
//! No executable supplied by an API peer or by a checkpoint is ever launched.
use super::*;
use crate::api::schema::{EmptyParams, LiveHandoffReadinessState, PingParams};

const RECEIVER_BATCH: &str = "HERDR_INTERNAL_CONPTY_RECEIVER_BATCH";

fn marker(batch: &str) -> io::Result<PathBuf> {
    if !valid_id(batch) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(directory()?.join(format!("live-ready-{batch}")))
}

fn live_receiver(batch: &str) -> io::Result<Option<u32>> {
    let bytes = match fs::read(marker(batch)?) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let pid = u32::from_le_bytes(bytes.try_into().map_err(|_| io::ErrorKind::InvalidData)?);
    if !platform::process_exists(pid) {
        return Err(io::Error::other("live receiver exited"));
    }
    Ok(Some(pid))
}

pub(in crate::server) fn live_cutover(batch: &str) -> io::Result<bool> {
    let index = Index::load()?;
    let entry = index
        .get(&api::socket_path())
        .filter(|entry| entry.batch == batch && entry.progress == Progress::Releasing)
        .ok_or_else(|| io::Error::other("missing cutover reservation"))?;
    match entry.live_pid {
        None => Ok(false),
        Some(pid) if live_receiver(batch)? == Some(pid) => Ok(true),
        Some(_) => Err(io::Error::other("live receiver no longer ready")),
    }
}

struct ReadyFile(PathBuf);

impl Drop for ReadyFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(super) fn wait_for_commit(startup: &Startup) -> io::Result<()> {
    let Some(entry) = &startup.entry else {
        return Ok(());
    };
    if startup.guard.is_some()
        || entry.progress != Progress::Reserved
        || std::env::var(RECEIVER_BATCH).as_deref() != Ok(entry.batch.as_str())
    {
        return Ok(());
    }
    platform::pty_supervisor::require_bundle()?;
    let manifest = startup
        .recovery()?
        .ok_or_else(|| io::Error::other("missing live ConPTY manifest"))?;
    for ticket in manifest.supervisors.values() {
        let state = ticket.inspect()?;
        if state.owner.is_none()
            || state.generation != ticket.generation
            || state.exit.is_some()
            || !(state.retained..=state.end).contains(&ticket.cursor)
        {
            return Err(io::Error::other("source no longer owns ConPTY"));
        }
    }
    #[cfg(debug_assertions)]
    if std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("live_before_ready") {
        return Err(io::Error::other("injected receiver failure"));
    }
    #[cfg(debug_assertions)]
    if std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("live_timeout") {
        // Withhold readiness until the coordinator cancels the reservation.
        let deadline = Instant::now() + TIMEOUT + Duration::from_secs(2);
        while Instant::now() < deadline && coordinator_active()? {
            std::thread::sleep(POLL);
        }
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "injected readiness timeout",
        ));
    }
    let path = marker(&entry.batch)?;
    let mut file = platform::create_private_state_file(&path)?;
    let _cleanup = ReadyFile(path);
    file.write_all(&std::process::id().to_le_bytes())?;
    file.sync_all()?;
    drop(file);
    let deadline = Instant::now() + Duration::from_secs(90);
    while Instant::now() < deadline && coordinator_active()? {
        let index = Index::load()?;
        let Some(current) = index.get(&entry.target.api) else {
            break;
        };
        if current.batch != entry.batch || current.source != entry.source {
            break;
        }
        if current.progress == Progress::Waiting && current.live_pid == Some(std::process::id()) {
            return Ok(());
        }
        std::thread::sleep(POLL);
    }
    Err(io::Error::other("live handoff cancelled or timed out"))
}

fn check_source(target: &Target, expected: &str) -> io::Result<()> {
    let client = ApiClient::for_target(ConnectionTarget::SocketPath(target.api.clone()));
    let request = |method| {
        client
            .request_value_with_deadline(
                &Request {
                    id: "live:conpty".into(),
                    method,
                },
                TIMEOUT,
            )
            .and_then(api::client::parse_response_value)
            .map(|response| response.result)
            .map_err(io::Error::other)
    };
    if !matches!(request(Method::Ping(PingParams::default()))?, ResponseResult::Pong {
        version, protocol, capabilities: Some(caps)
    } if version == expected && protocol == crate::protocol::PROTOCOL_VERSION
        && caps.deferred_handoff_v1 && caps.live_handoff_preflight_v1 && caps.live_handoff_conpty_v1)
    {
        return Err(io::Error::other("source version or capabilities changed"));
    }
    if !matches!(
        request(Method::ServerLiveHandoffPreflight(EmptyParams {}))?,
        ResponseResult::LiveHandoffReadiness(state)
            if state.state == LiveHandoffReadinessState::Ready
    ) {
        return Err(io::Error::other(
            "session is not ready for live ConPTY handoff",
        ));
    }
    Ok(())
}

pub(crate) fn windows_live_handoff(expected_source_version: &str) -> io::Result<()> {
    let mut clean = true;
    coordinate(expected_source_version, &mut clean).map_err(|error| {
        if clean {
            io::Error::new(io::ErrorKind::ConnectionRefused, error)
        } else {
            io::Error::other(error)
        }
    })
}

fn coordinate(expected_source_version: &str, clean: &mut bool) -> io::Result<()> {
    let _lock = lock()?;
    let target = Target::active();
    reconcile_takeover(&target.api)?;
    let mut index = Index::load()?;
    if index.get(&target.api).is_some() {
        return Err(io::Error::other("an earlier handoff is pending"));
    }
    let batch = nonce()?;
    let boot = boot_id()?;
    let exe = std::env::current_exe()?;
    let _receiver_image = platform::handoff::reserve_source(std::process::id())?;
    let source = target.call(&batch, Phase::Inspect)?;
    check_source(&target, expected_source_version)?;
    let image = platform::handoff::pin_live_source(source.pid)?;
    let reservation = Reservation {
        entry: Entry {
            target: target.clone(),
            source: source.boot,
            batch: batch.clone(),
            boot,
            all: false,
            progress: Progress::Reserved,
            live_pid: None,
        },
        image,
    };
    let entry = &reservation.entry;
    *clean = false;
    let result = (|| -> io::Result<u32> {
        let prepared = target.call(&batch, Phase::Prepare)?;
        if prepared.boot != entry.source || prepared.pid != source.pid {
            return Err(io::Error::other("source changed during preparation"));
        }
        index.entries.push(entry.clone());
        index.save()?;
        let mut command = super::super::autodetect::build_server_daemon_command(exe);
        target.configure(&mut command);
        command
            .args(["--recover-batch", &batch])
            .env(RECEIVER_BATCH, &batch);
        let pid = platform::launch_server_daemon_command(&mut command)?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if !platform::process_exists(pid) || Instant::now() >= deadline {
                return Err(io::Error::other("receiver failed before cutover"));
            }
            match live_receiver(&batch) {
                Ok(Some(id)) if id == pid => break,
                Ok(None) => {}
                Err(err) if err.kind() == io::ErrorKind::InvalidData => {}
                _ => return Err(io::Error::other("live receiver identity changed")),
            }
            std::thread::sleep(POLL);
        }
        if target.call(&batch, Phase::Check)?.boot != entry.source {
            return Err(io::Error::other("source changed before cutover"));
        }
        index
            .entries
            .iter_mut()
            .find(|item| item.batch == batch)
            .ok_or(io::ErrorKind::NotFound)?
            .live_pid = Some(pid);
        commit(&mut index, &reservation)?;
        Ok(pid)
    })();
    let pid = match result {
        Ok(pid) => pid,
        Err(error) => {
            if target
                .call(&batch, Phase::Cancel)
                .is_ok_and(|reply| reply.boot == entry.source)
            {
                if index.get(&target.api).is_some() {
                    index.finish(entry)?;
                }
                *clean = true;
                return Err(error);
            }
            return Err(io::Error::other(format!(
                "{error}; handoff ownership uncertain, inspect status before recovery"
            )));
        }
    };
    // Never launch a second daemon after losing an acknowledgement.
    wait_for_recovery(&target, Some(pid), TIMEOUT)?;
    let reply = target.call(&batch, Phase::Inspect)?;
    if reply.pid != pid || reply.recovered_batch.as_deref() != Some(batch.as_str()) {
        return Err(io::Error::other("live recovery not confirmed"));
    }
    index.finish(entry)
}
