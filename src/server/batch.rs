//! Deferred handoff is local to a Herdr home. The coordinator alone updates
//! the index. Supervisor tickets stay in each session's private runtime store.
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::headless::reconcile_takeover;
use crate::api::client::{ApiClient, ConnectionTarget};
use crate::api::schema::{
    HandoffPhase as Phase, Method, Request, ResponseResult, ServerHandoffParams,
};
use crate::cli::stop_all;
#[cfg(unix)]
use crate::platform::pty_supervisor::control;
use crate::platform::pty_supervisor::runtime;
use crate::{api, platform, session};

pub(super) mod active;
#[cfg(windows)]
mod windows_live;
#[cfg(windows)]
pub(super) use windows_live::live_cutover;
#[cfg(windows)]
pub(crate) use windows_live::windows_live_handoff;

const TIMEOUT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(25);

// A cold Windows restore stages an independent ConPTY image per pane
// before the client listener exists. This budget is per recovering daemon,
// never per probe, control RPC, lock acquisition or shutdown.
#[cfg(windows)]
const COLD_START_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Serialize, Deserialize)]
pub(crate) struct Recovery {
    pub boot: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<[u8; 32]>,
    pub batch: Option<String>,
    pub bindings: HashMap<crate::terminal::TerminalId, Option<u32>>,
    // Explicit negative evidence. A missing ticket alone never means dormant.
    // true means a resume plan was pending. A failed or ambiguous resume
    // must not be attempted again on a same-boot import.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub dormant: HashMap<u32, bool>,
    // Keys are manifest-local import slots, never public pane identifiers.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub detached: HashMap<u32, (crate::terminal::TerminalId, PathBuf)>,
    // Only an explicit handoff records these observations. They do not
    // describe job state at a later shutdown or authorize replaying input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<SystemTime>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub observed_states: HashMap<crate::terminal::TerminalId, crate::detect::AgentState>,
}

pub(super) fn boot_id() -> io::Result<String> {
    static BOOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(id) = BOOT.get() {
        return Ok(id.clone());
    }
    #[cfg(windows)]
    let id = platform::handoff::boot_id()?;
    #[cfg(unix)]
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let id = id.trim();
    if !valid_boot(id) {
        return Err(io::Error::other("unknown system boot identity"));
    }
    Ok(BOOT.get_or_init(|| id.to_owned()).clone())
}

pub(super) fn valid_boot(id: &str) -> bool {
    id != "00000000-0000-0000-0000-000000000000"
        && id.len() == 36
        && id.bytes().enumerate().all(|(position, byte)| {
            if matches!(position, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn nonce() -> io::Result<String> {
    Ok(format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos()
    ))
}

#[derive(Clone, Serialize, Deserialize)]
struct Target {
    name: Option<String>,
    api: PathBuf,
    client: PathBuf,
}

impl Target {
    fn active() -> Self {
        Self {
            name: session::active_name(),
            api: api::socket_path(),
            client: super::socket_paths::client_socket_path(),
        }
    }

    fn display(&self) -> &str {
        self.name
            .as_deref()
            .unwrap_or(session::DEFAULT_SESSION_NAME)
    }

    fn standard(&self) -> bool {
        self.api == session::api_socket_path_for(self.name.as_deref())
            && self.client == session::client_socket_path_for(self.name.as_deref())
    }

    fn configure(&self, command: &mut Command) {
        command
            .env(session::SESSION_ENV_VAR, self.display())
            .env("HERDR_PTY_SUPERVISOR", "1")
            .env_remove(api::SOCKET_PATH_ENV_VAR)
            .env_remove("HERDR_CLIENT_SOCKET_PATH")
            .env_remove(super::autodetect::STARTUP_CWD_ENV_VAR);
        if self.api != session::api_socket_path_for(self.name.as_deref()) {
            command.env(api::SOCKET_PATH_ENV_VAR, &self.api);
        } else if !self.standard() {
            command.env("HERDR_CLIENT_SOCKET_PATH", &self.client);
        }
    }

    fn running(&self) -> io::Result<bool> {
        self.running_with(|path| crate::ipc::connect_local_stream(path).map(drop))
    }

    fn running_with(&self, probe: impl Fn(&Path) -> io::Result<()>) -> io::Result<bool> {
        let reachable = |path: &Path| match probe(path) {
            Ok(_) => Ok(true),
            Err(err) if crate::cli::server_not_running_error(&err) => Ok(false),
            Err(err) => Err(err),
        };
        if reachable(&self.api)? {
            return Ok(true);
        }
        if reachable(&self.client)? {
            return Err(io::Error::other("client socket is live without an API"));
        }
        Ok(false)
    }

    fn call(&self, batch: &str, phase: Phase) -> io::Result<Reply> {
        let client = ApiClient::for_target(ConnectionTarget::SocketPath(self.api.clone()));
        let response = client
            .request_value_with_deadline(
                &Request {
                    id: "cli:server:handoff".into(),
                    method: Method::ServerHandoff(ServerHandoffParams {
                        batch: batch.into(),
                        phase,
                    }),
                },
                TIMEOUT,
            )
            .and_then(api::client::parse_response_value)
            .map_err(io::Error::other)?;
        match response.result {
            ResponseResult::ServerHandoff {
                pid,
                boot,
                recovered_batch,
            } if pid > 0 && valid_id(&boot) => Ok(Reply {
                pid,
                boot,
                recovered_batch,
            }),
            _ => Err(io::Error::other("invalid handoff response")),
        }
    }
}

struct Reply {
    pid: u32,
    boot: String,
    recovered_batch: Option<String>,
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Progress {
    Cold,
    Reserved,
    Releasing,
    Waiting,
    Stopping,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    target: Target,
    source: String,
    batch: String,
    #[cfg_attr(
        windows,
        serde(deserialize_with = "crate::platform::handoff::read_boot")
    )]
    boot: String,
    all: bool,
    progress: Progress,
    #[cfg(windows)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    live_pid: Option<u32>,
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    entries: Vec<Entry>,
}

fn state_directory() -> PathBuf {
    // Legacy XDG configurations can share a state root across distinct
    // Herdr homes. Never mix their batch indexes or locks.
    let state = crate::config::state_dir();
    if state == crate::home::layout().root.join("state") {
        state.join("handoff-v1")
    } else {
        use sha2::{Digest, Sha256};
        let home = crate::config::run_dir();
        state.join(format!(
            "handoff-v1-{:x}",
            Sha256::digest(home.as_os_str().as_encoded_bytes())
        ))
    }
}

pub(super) fn directory() -> io::Result<PathBuf> {
    let dir = state_directory();
    fs::create_dir_all(crate::config::state_dir())?;
    match platform::create_remote_private_dir(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    #[cfg(windows)]
    platform::handoff::check_directory(&dir)?;
    #[cfg(unix)]
    control::private_socket(&dir.join("index"))?;
    Ok(dir)
}

fn coordinator_file() -> io::Result<File> {
    #[cfg(windows)]
    return platform::handoff::lock_file(&directory()?);
    #[cfg(unix)]
    File::open(directory()?)
}

pub(super) fn coordinator_active() -> io::Result<bool> {
    match coordinator_file()?.try_lock() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(err)) => Err(err),
    }
}

pub(super) fn reserve_takeover() -> io::Result<File> {
    let file = coordinator_file()?;
    file.try_lock()
        .map_err(|_| io::Error::other("another handoff is in progress"))?;
    reconcile_takeover(&api::socket_path())?;
    Ok(file)
}

pub(super) fn lock() -> io::Result<File> {
    lock_coordinator(coordinator_file()?)
}

// Open before the source starts polling the private exchange. On Windows
// the effective FILE_ADD_FILE check conflicts with a read-pinned directory.
// Only acquire the lock after publishing ready, or the source cannot export.
pub(super) fn takeover_waiter() -> io::Result<impl FnOnce() -> io::Result<File>> {
    let file = coordinator_file()?;
    Ok(move || {
        let guard = lock_coordinator(file)?;
        #[cfg(debug_assertions)]
        if std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref()
            == Ok("takeover_before_reconcile")
        {
            std::process::exit(91);
        }
        reconcile_takeover(&api::socket_path())?;
        Ok(guard)
    })
}

fn lock_coordinator(file: File) -> io::Result<File> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(POLL);
            }
            Err(error) => return Err(io::Error::other(format!("handoff busy: {error}"))),
        }
    }
}

impl Index {
    fn load() -> io::Result<Self> {
        let path = directory()?.join("index");
        match fs::symlink_metadata(&path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Ok(meta) if meta.is_file() && meta.len() <= 4 * 1024 * 1024 => {}
            _ => return Err(io::Error::other("invalid handoff index")),
        }
        let index: Self = serde_json::from_slice(&fs::read(path)?)?;
        let mut sockets = std::collections::HashSet::new();
        for item in &index.entries {
            session::parse_target_name(item.target.display()).map_err(io::Error::other)?;
            if !valid_boot(&item.boot)
                || !valid_id(&item.batch)
                || !valid_id(&item.source)
                || !sockets.insert(&item.target.api)
                || !item.target.api.is_absolute()
                || !item.target.client.is_absolute()
                || (item.all && !item.target.standard())
            {
                return Err(io::Error::other("invalid handoff session identity"));
            }
        }
        Ok(index)
    }

    fn save(&self) -> io::Result<()> {
        let dir = directory()?;
        let tmp = dir.join(nonce()?);
        let mut file = platform::create_private_state_file(&tmp)?;
        let result = (|| {
            let data = serde_json::to_vec(self)?;
            if data.len() > 4 * 1024 * 1024 {
                return Err(io::Error::other("handoff index too large"));
            }
            file.write_all(&data)?;
            file.sync_all()?;
            drop(file);
            platform::replace_file(&tmp, &dir.join("index"))?;
            platform::sync_parent_directory(&dir)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    fn get(&self, api: &Path) -> Option<&Entry> {
        self.entries.iter().find(|e| e.target.api == api)
    }

    fn finish(&mut self, item: &Entry) -> io::Result<()> {
        self.entries.retain(|e| e.target.api != item.target.api);
        self.save()?;
        let _ = fs::remove_file(exit_path(&item.source)?);
        Ok(())
    }

    fn set(&mut self, item: &Entry, progress: Progress) -> io::Result<()> {
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.target.api == item.target.api)
            .ok_or_else(|| io::Error::other("missing handoff session"))?;
        entry.progress = progress;
        self.save()
    }
}

fn exit_path(source: &str) -> io::Result<PathBuf> {
    if !valid_id(source) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(directory()?.join(format!("source-{source}")))
}

// Held through process exit, including logging and runtime teardown. Unlike
// kill(pid, 0), the lock is also released by an unreaped zombie.
pub(super) fn exit_guard(source: &str, batch: &str) -> io::Result<File> {
    let entry = Index::load()?
        .get(&api::socket_path())
        .cloned()
        .ok_or_else(|| io::Error::other("missing handoff reservation"))?;
    if entry.source != source
        || entry.batch != batch
        || entry.boot != boot_id()?
        || entry.progress != Progress::Releasing
        || entry.target.name != session::active_name()
        || entry.target.client != super::socket_paths::client_socket_path()
    {
        return Err(io::Error::other("stale handoff reservation"));
    }
    let file = platform::create_private_state_file(&exit_path(source)?)?;
    file.try_lock().map_err(io::Error::other)?;
    Ok(file)
}

fn released(entry: &Entry) -> io::Result<bool> {
    let path = exit_path(&entry.source)?;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    match file.try_lock() {
        Ok(()) => Ok(!entry.target.running()?),
        Err(fs::TryLockError::WouldBlock) => Ok(false),
        Err(err) => Err(io::Error::other(err)),
    }
}

// Keep an open reference to the exact running image for rollback. Never
// execute a path provided by a peer or by a persisted recovery record.
struct Reservation {
    entry: Entry,
    image: File,
}

fn reserve(target: &Target, batch: &str, all: bool) -> io::Result<Reservation> {
    // Probe the actual transport. A Windows named pipe need not have a
    // corresponding filesystem entry at the session's logical socket path.
    let client = ApiClient::for_target(ConnectionTarget::SocketPath(target.api.clone()));
    let response = client
        .request_value_with_timeout(
            &Request {
                id: "cli:server:handoff:ping".into(),
                method: Method::Ping(api::schema::PingParams::default()),
            },
            Duration::from_secs(2),
        )
        .and_then(api::client::parse_response_value)
        .map_err(io::Error::other)?;
    if !matches!(response.result, ResponseResult::Pong {
        capabilities: Some(capabilities), ..
    } if capabilities.deferred_handoff_v1)
    {
        return Err(io::Error::other(
            "server does not support deferred handoff v1",
        ));
    }
    let result = reserve_supported(target, batch, all);
    if result.is_err() {
        let _ = target.call(batch, Phase::Cancel);
    }
    result
}

fn reserve_supported(target: &Target, batch: &str, all: bool) -> io::Result<Reservation> {
    let reply = target.call(batch, Phase::Prepare)?;
    #[cfg(windows)]
    let image = platform::handoff::reserve_source(reply.pid)?;
    #[cfg(unix)]
    let image = File::open(format!("/proc/{}/exe", reply.pid))?;
    Ok(Reservation {
        entry: Entry {
            target: target.clone(),
            source: reply.boot,
            boot: boot_id()?,
            batch: batch.into(),
            all,
            progress: Progress::Reserved,
            #[cfg(windows)]
            live_pid: None,
        },
        image,
    })
}

fn discover(all: bool) -> io::Result<Vec<Target>> {
    if !all {
        let target = Target::active();
        if !target.api.is_absolute() || !target.client.is_absolute() {
            return Err(io::Error::other("handoff requires absolute socket paths"));
        }
        if !target.running()? {
            return Err(io::Error::other(format!(
                "{} is not running",
                target.display()
            )));
        }
        return Ok(vec![target]);
    }
    let mut errors = Vec::new();
    let mut targets = Vec::new();
    for name in stop_all::session_names(&mut errors) {
        let (api, client) = match stop_all::raw_session_paths(name.as_deref()) {
            Ok(paths) => paths,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        let target = Target { name, api, client };
        match target.running() {
            Ok(true) => targets.push(target),
            Ok(false) => {}
            Err(err) => errors.push(format!("{}: {err}", target.display())),
        }
    }
    if !errors.is_empty() {
        return Err(io::Error::other(errors.join("\n")));
    }
    Ok(targets)
}

fn wait_for_release(entry: &Entry) -> io::Result<()> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if released(entry)? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("source exit not confirmed"));
        }
        std::thread::sleep(POLL);
    }
}

fn commit(index: &mut Index, reservation: &Reservation) -> io::Result<()> {
    let step = |name: &'static str| {
        move |error: io::Error| {
            #[cfg(windows)]
            {
                io::Error::new(
                    error.kind(),
                    format!("{name} in {}: {error}", state_directory().display()),
                )
            }
            #[cfg(unix)]
            {
                let _ = name;
                error
            }
        }
    };
    let entry = &reservation.entry;
    index
        .set(entry, Progress::Releasing)
        .map_err(step("publish releasing index"))?;
    let reply = entry
        .target
        .call(&entry.batch, Phase::Commit)
        .map_err(step("request source commit"));
    // An absent response is not proof of rejection. Only the source exit
    // fence and an authenticated, unowned supervisor set establish success.
    if let Err(err) = reply {
        if !exit_path(&entry.source)?
            .try_exists()
            .map_err(step("inspect source exit fence"))?
            || entry.target.call(&entry.batch, Phase::Inspect).is_ok()
        {
            return Err(err);
        }
    }
    wait_for_release(entry).map_err(step("wait for source exit"))?;
    if fs::read(exit_path(&entry.source)?).map_err(step("read source exit fence"))?
        != entry.batch.as_bytes()
    {
        return Err(io::Error::other("wait transition not confirmed"));
    }
    helper(entry, "--inspect-waiting").map_err(step("inspect waiting supervisors"))?;
    index
        .set(entry, Progress::Waiting)
        .map_err(step("publish waiting index"))
}

fn rollback(index: &mut Index, reservation: &Reservation) -> io::Result<&'static str> {
    let entry = &reservation.entry;
    let target = &entry.target;
    if let Ok(reply) = target.call(&entry.batch, Phase::Cancel) {
        if reply.boot == entry.source {
            index.finish(entry)?;
            return Ok("source still online");
        }
    }
    wait_for_release(entry)?;
    #[cfg(windows)]
    let image = {
        reservation.image.metadata()?;
        std::env::current_exe()?
    };
    #[cfg(unix)]
    let image = PathBuf::from(format!("/proc/self/fd/{}", reservation.image.as_raw_fd()));
    launch(entry, image)?;
    index.finish(entry)?;
    Ok("original server restored")
}

pub(crate) fn handoff(all: bool) -> io::Result<()> {
    let _lock = lock()?;
    let mut index = Index::load()?;
    let targets = discover(all)?;
    let batch = nonce()?;
    let mut reservations = Vec::new();
    let mut errors = Vec::new();
    if targets.is_empty() {
        if index.entries.is_empty() {
            #[cfg(windows)]
            if all {
                platform::handoff::verify_installation_released().map_err(|err| {
                    io::Error::other(format!("Windows installation release: {err}"))
                })?;
            }
            println!("no running sessions");
            return Ok(());
        }
        return Err(io::Error::other("a previous handoff is still pending"));
    }
    for target in &targets {
        if let Err(error) = reconcile_takeover(&target.api) {
            errors.push(format!("{}: {error}", target.display()));
            continue;
        }
        if index.get(&target.api).is_some() {
            errors.push(format!("{}: previous handoff unresolved", target.display()));
            continue;
        }
        match reserve(target, &batch, all) {
            Ok(item) => reservations.push(item),
            Err(err) => {
                errors.push(format!("{}: {err}", target.display()));
            }
        }
    }
    let result = (|| {
        if !errors.is_empty() {
            return Err(io::Error::other(errors.join("\n")));
        }
        if discover(all)?
            .iter()
            .map(|t| &t.api)
            .ne(targets.iter().map(|t| &t.api))
        {
            return Err(io::Error::other("running sessions changed during handoff"));
        }
        for item in &reservations {
            let target = &item.entry.target;
            let reply = target
                .call(&batch, Phase::Check)
                .map_err(|err| io::Error::other(format!("{}: {err}", target.display())))?;
            if reply.boot != item.entry.source {
                return Err(io::Error::other("source changed during handoff"));
            }
            index.entries.push(item.entry.clone());
        }
        index.save()
    })();
    if let Err(err) = result {
        for item in reservations {
            let _ = item.entry.target.call(&batch, Phase::Cancel);
        }
        return Err(err);
    }

    for item in &reservations {
        let result = commit(&mut index, item)
            .map_err(|err| io::Error::other(format!("{}: {err}", item.entry.target.display())));
        #[cfg(windows)]
        let result = result.and_then(|()| {
            if all
                && reservations
                    .last()
                    .is_some_and(|last| std::ptr::eq(last, item))
            {
                platform::handoff::verify_installation_released().map_err(|err| {
                    io::Error::other(format!("Windows installation release: {err}"))
                })?;
            }
            Ok(())
        });
        if let Err(err) = result {
            for other in reservations.iter().rev() {
                let name = other.entry.target.display();
                match rollback(&mut index, other) {
                    Ok(state) => eprintln!("{name}: {state}"),
                    Err(error) => eprintln!("{name}: rollback failed, recovery retained: {error}"),
                }
            }
            return Err(err);
        }
    }
    for item in reservations {
        println!("{}: waiting for next launch", item.entry.target.display());
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn foreground_start_timeout(normal: Duration) -> io::Result<Duration> {
    // Even a brand-new session stages its first ConPTY host before listening.
    if runtime::enabled() {
        return Ok(COLD_START_TIMEOUT);
    }
    let target = Target::active();
    if target.standard() && active::previous(&directory()?, &target.api, &boot_id()?)?.is_some() {
        return Ok(COLD_START_TIMEOUT);
    }
    Ok(normal)
}

#[cfg(windows)]
fn wait_for_recovery(target: &Target, pid: Option<u32>, timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let log = session::logs_dir_for(target.name.as_deref()).join("herdr-server.log");
    let daemon = pid.map_or_else(|| "existing server".to_owned(), |id| format!("PID {id}"));
    // The API is bound before layout restore. Even on a retry, do not
    // spend the Inspect RPC budget until the client pipe is ready.
    loop {
        if pid.is_some_and(|id| !platform::process_exists(id)) {
            return Err(io::Error::other(format!(
                "recovery {daemon} exited before client readiness (log: {})",
                log.display()
            )));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "recovery {daemon} did not open client pipe {} within {}s (log: {})",
                    target.client.display(),
                    timeout.as_secs(),
                    log.display()
                ),
            ));
        }
        let probe = remaining.clamp(Duration::from_millis(1), Duration::from_millis(500));
        match platform::connect_local_stream_with_timeout(&target.client, probe) {
            Ok(_) => return Ok(()),
            Err(err)
                if crate::cli::server_not_running_error(&err)
                    || matches!(
                        err.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
            Err(err) => {
                return Err(io::Error::new(
                    err.kind(),
                    format!(
                        "probe recovery {daemon} client pipe {}: {err}",
                        target.client.display()
                    ),
                ))
            }
        }
        std::thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

fn launch(entry: &Entry, exe: PathBuf) -> io::Result<()> {
    let target = &entry.target;
    #[cfg(windows)]
    let cold = entry.boot != boot_id()?;
    #[cfg(windows)]
    let running = target.running_with(|path| {
        platform::probe_local_server(path).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("probe recovery endpoint {}: {e}", path.display()),
            )
        })
    })?;
    #[cfg(unix)]
    let running = target.running()?;
    if !running {
        let mut command = super::autodetect::build_server_daemon_command(exe);
        target.configure(&mut command);
        command.args(["--recover-batch", &entry.batch]);
        #[cfg(windows)]
        {
            let pid = platform::launch_server_daemon_command(&mut command)
                .map_err(|e| io::Error::new(e.kind(), format!("launch recovery daemon: {e}")))?;
            let timeout = if cold { COLD_START_TIMEOUT } else { TIMEOUT };
            wait_for_recovery(target, Some(pid), timeout)?;
        }
        #[cfg(unix)]
        {
            let mut child = command.spawn()?;
            let deadline = Instant::now() + TIMEOUT;
            while !stop_all::socket_reachable(&target.client) || !target.running()? {
                if child.try_wait()?.is_some() || Instant::now() >= deadline {
                    return Err(io::Error::other(
                        "server did not reclaim supervised terminals",
                    ));
                }
                std::thread::sleep(POLL);
            }
        }
    }
    #[cfg(windows)]
    if running && cold {
        wait_for_recovery(target, None, COLD_START_TIMEOUT)?;
    }
    let reply = target.call(&entry.batch, Phase::Inspect);
    #[cfg(windows)]
    let reply = reply.map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "inspect recovery via {} (RPC timeout {}s): {e}",
                target.api.display(),
                TIMEOUT.as_secs()
            ),
        )
    })?;
    #[cfg(unix)]
    let reply = reply?;
    if reply.recovered_batch.as_deref() != Some(&entry.batch) && reply.boot != entry.source {
        return Err(io::Error::other("unrelated server owns session socket"));
    }
    Ok(())
}

pub(crate) fn resume_on_launch() -> io::Result<()> {
    let _lock = lock()?;
    let mut index = Index::load()?;
    let active = Target::active();
    reconcile_takeover(&active.api)?;
    let ordinary =
        active.name.is_none() && active.standard() && !session::explicit_session_requested();
    let mut errors = Vec::new();
    let boot = boot_id()?;
    if ordinary {
        active::enqueue(&mut index, &boot, &mut errors)?;
    }
    for entry in index.entries.clone() {
        // Even a single-session wait was active at shutdown. Same-boot
        // launches keep their original single-session targeting semantics.
        if entry.target.api != active.api
            && !(ordinary && (entry.all || (entry.boot != boot && entry.target.standard())))
        {
            continue;
        }
        if entry.target.api != active.api {
            if let Err(error) = reconcile_takeover(&entry.target.api) {
                // Keep the reservation retryable without blocking the foreground session.
                eprintln!(
                    "{}: takeover recovery pending: {error}",
                    entry.target.display()
                );
                continue;
            }
        }
        let result = if entry.progress == Progress::Stopping {
            Err(io::Error::other("stop incomplete, repeat server stop"))
        } else {
            launch(&entry, std::env::current_exe()?)
        };
        match result {
            Ok(()) => index.finish(&entry)?,
            Err(err) => errors.push(format!("{}: {err}", entry.target.display())),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(errors.join("\n")))
    }
}

pub(super) struct Startup {
    // A coordinated daemon starts under its parent's exclusive lock. An
    // independent server holds the same lock until its listener is ready.
    guard: Option<File>,
    entry: Option<Entry>,
}

impl Startup {
    pub(super) fn begin(coordinated: Option<&str>) -> io::Result<Self> {
        let guard = if coordinated.is_none() {
            Some(lock()?)
        } else {
            None
        };
        let entry = Index::load()?.get(&api::socket_path()).cloned();
        if let Some(batch) = coordinated {
            if !coordinator_active()? || entry.as_ref().map(|e| e.batch.as_str()) != Some(batch) {
                return Err(io::Error::other("handoff batch no longer active"));
            }
        }
        if let Some(e) = &entry {
            if e.progress == Progress::Stopping
                || e.target.name != session::active_name()
                || e.target.client != super::socket_paths::client_socket_path()
            {
                return Err(io::Error::other("handoff target changed or stopping"));
            }
        }
        if guard.is_some() {
            // Coordinated launches are reconciled by the parent under its lock.
            reconcile_takeover(&api::socket_path())?;
        }
        let startup = Self { guard, entry };
        #[cfg(windows)]
        windows_live::wait_for_commit(&startup)?;
        Ok(startup)
    }

    pub(super) fn reboot(&self) -> io::Result<Option<crate::app::Reboot>> {
        use crate::app::Reboot;
        let boot = boot_id()?;
        if let Some(entry) = &self.entry {
            return Ok((entry.boot != boot).then_some(match entry.progress {
                Progress::Releasing | Progress::Waiting => Reboot::Waiting,
                _ => Reboot::Running,
            }));
        }
        let target = Target::active();
        if target.standard() && active::previous(&directory()?, &target.api, &boot)?.is_some() {
            return Ok(Some(Reboot::Running));
        }
        Ok(None)
    }

    pub(super) fn recovery(&self) -> io::Result<Option<super::handoff::HandoffManifest>> {
        let manifest = load_runtime()?;
        if let Some(entry) = &self.entry {
            if entry.boot != boot_id()? {
                // A new OS boot invalidates every previous controller ticket.
                if manifest.is_some() {
                    return Err(io::Error::other("unexpected live recovery after reboot"));
                }
                return Ok(None);
            }
            let record = manifest
                .as_ref()
                .and_then(|m| m.recovery.as_ref())
                .ok_or_else(|| {
                    io::Error::other("missing private supervisor record, refusing cold start")
                })?;
            if record.batch.as_deref() != Some(&entry.batch) {
                return Err(io::Error::other("supervisor batch mismatch"));
            }
        }
        // A server crash can leave a checkpoint after the last job exits.
        // Only reclaim a cold layout when every host and every child is
        // demonstrably gone. An unsupported or unauthenticated peer is live
        // evidence, even if its PID no longer appears in the process table.
        if let Some(saved) = &manifest {
            super::headless::validate_supervisors(saved)?;
            if saved.supervisors.values().all(|ticket| {
                !platform::process_exists(ticket.pid)
                    && ticket
                        .inspect()
                        .is_err_and(|err| crate::cli::server_not_running_error(&err))
            }) {
                if self.entry.is_some() {
                    return Err(io::Error::other(
                        "waiting terminals ended, stop the pending handoff first",
                    ));
                }
                runtime::save(None)?;
                return Ok(None);
            }
        }
        Ok(manifest)
    }

    pub(super) fn complete(self) -> io::Result<Option<String>> {
        active::register()?;
        let Some(entry) = self.entry else {
            return Ok(None);
        };
        if self.guard.is_some() {
            Index::load()?.finish(&entry)?;
        }
        Ok(Some(entry.batch))
    }
}

fn load_runtime() -> io::Result<Option<super::handoff::HandoffManifest>> {
    load_runtime_for(&api::socket_path())
}

fn load_runtime_for(path: &Path) -> io::Result<Option<super::handoff::HandoffManifest>> {
    if runtime::records_dir(path)?.is_none() {
        return Ok(None);
    }
    let boot = boot_id()?;
    let saved = runtime::read_checkpoint(path)?;
    let Some(bytes) = super::registration::merge(path, saved, &boot)? else {
        let expired = active::previous(&directory()?, path, &boot)?.is_some()
            || Index::load()?.get(path).is_some_and(|e| e.boot != boot);
        runtime::verify_hosts(path, None, expired)?;
        return Ok(None);
    };
    // Parse only identity before deciding whether this build needs to
    // understand the ticket format. A legacy record has no boot identity.
    let legacy = match runtime_boot(&bytes)? {
        Some(id) if id != boot => {
            runtime::verify_hosts(path, None, true)?;
            runtime::save_for(path, None)?;
            return Ok(None);
        }
        Some(_) => false,
        None => true,
    };
    let mut manifest: super::handoff::HandoffManifest = serde_json::from_slice(&bytes)
        .map_err(|_| io::Error::other("invalid private supervisor checkpoint"))?;
    super::registration::check_scope(path, &manifest)?;
    runtime::verify_hosts(path, Some(&mut manifest), false)?;
    if legacy {
        // Legacy v2 is live-only. Never infer death or permit cold restore
        // from a missing boot ID, a recycled PID, or an absent socket.
        super::headless::validate_supervisors(&manifest)?;
        for ticket in manifest.supervisors.values() {
            let status = ticket.inspect()?;
            if status.generation != ticket.generation || status.exit.is_some() {
                return Err(io::Error::other("legacy supervisor identity unavailable"));
            }
        }
    }
    if !runtime::enabled() {
        return Err(io::Error::other(
            "supervised terminals exist but supervision is disabled",
        ));
    }
    Ok(Some(manifest))
}

#[cfg(test)]
fn runtime_from_this_boot(bytes: &[u8], current: &str) -> io::Result<bool> {
    Ok(runtime_boot(bytes)?.ok_or(io::ErrorKind::InvalidData)? == current)
}

pub(super) fn runtime_boot(bytes: &[u8]) -> io::Result<Option<String>> {
    #[derive(Deserialize)]
    struct Header {
        recovery: Option<Identity>,
    }
    #[derive(Deserialize)]
    struct Identity {
        #[cfg_attr(
            windows,
            serde(deserialize_with = "crate::platform::handoff::read_boot")
        )]
        boot: String,
    }
    let header: Header = serde_json::from_slice(bytes)
        .map_err(|_| io::Error::other("invalid private supervisor header"))?;
    let Some(identity) = header.recovery else {
        return Ok(None);
    };
    if !valid_boot(&identity.boot) {
        return Err(io::Error::other("invalid supervisor boot identity"));
    }
    Ok(Some(identity.boot))
}

fn helper(entry: &Entry, action: &str) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    entry.target.configure(&mut command);
    let status = command.args(["server", action, &entry.batch]).status()?;
    if !status.success() {
        return Err(io::Error::other("could not confirm supervisor state"));
    }
    Ok(())
}

pub(crate) fn guard_delete(path: &Path) -> io::Result<Option<File>> {
    let guard = lock()?;
    reconcile_takeover(path)?;
    if Index::load()?.get(path).is_some() {
        return Err(io::Error::other(
            "session has a pending handoff, stop it before deleting",
        ));
    }
    match crate::ipc::connect_local_stream(path) {
        Ok(_) => {
            return Err(io::Error::other(
                "session is running; stop it before deleting",
            ))
        }
        Err(err) if crate::cli::server_not_running_error(&err) => {}
        Err(err) => return Err(err),
    }
    if load_runtime_for(path)?.is_some() {
        return Err(io::Error::other(
            "session has supervised terminals, stop it before deleting",
        ));
    }
    Ok(Some(guard))
}

pub(crate) fn stop_waiting(path: &Path) -> io::Result<bool> {
    let _lock = lock()?;
    reconcile_takeover(path)?;
    let mut index = Index::load()?;
    let Some(entry) = index.get(path).cloned() else {
        if runtime::records_dir(path)?.is_none() {
            return active::cancel_previous(path);
        }
        match crate::ipc::connect_local_stream(path) {
            Ok(_) => return Ok(false),
            Err(error) if crate::cli::server_not_running_error(&error) => {}
            Err(error) => return Err(error),
        }
        if let Some(mut saved) = load_runtime_for(path)? {
            // Crash recovery has no batch. Serialize it against startup and
            // authenticate the entire set before stopping the first child.
            inspect_supervisors(path, &mut saved, true)?;
            runtime::save_for(path, None)?;
            active::forget(&directory()?, path)?;
            return Ok(true);
        }
        return active::cancel_previous(path);
    };
    if entry.target.running()? {
        let reply = entry.target.call(&entry.batch, Phase::Inspect)?;
        if reply.boot != entry.source && reply.recovered_batch.as_deref() != Some(&entry.batch) {
            return Err(io::Error::other("cannot stop unrelated server"));
        }
        index.finish(&entry)?;
        return Ok(false);
    }
    index.set(&entry, Progress::Stopping)?;
    if entry.boot == boot_id()? {
        helper(&entry, "--stop-waiting")?;
    } else if load_runtime_for(path)?.is_some() {
        return Err(io::Error::other("unexpected live supervisor after reboot"));
    }
    active::forget(&directory()?, path)?;
    index.finish(&entry)?;
    Ok(true)
}

// Run with the target's session environment in a short-lived process. Never
// start a server, create a workspace, or put a ticket on the command line.
pub(crate) fn inspect_target(batch: &str, stop: bool) -> io::Result<()> {
    let index = Index::load()?;
    let entry = index
        .get(&api::socket_path())
        .ok_or_else(|| io::Error::other("unknown handoff target"))?;
    if !coordinator_active()?
        || entry.batch != batch
        || entry.boot != boot_id()?
        || entry.target.running()?
        || entry.target.name != session::active_name()
        || stop != (entry.progress == Progress::Stopping)
    {
        return Err(io::Error::other("invalid waiting session"));
    }
    let mut manifest =
        load_runtime()?.ok_or_else(|| io::Error::other("missing supervisor record"))?;
    if manifest.recovery.as_ref().and_then(|r| r.batch.as_deref()) != Some(batch) {
        return Err(io::Error::other("waiting supervisor identity mismatch"));
    }
    inspect_supervisors(&entry.target.api, &mut manifest, stop)?;
    if stop {
        runtime::save(None)?;
    }
    Ok(())
}

// A claim advances the generation even if a later claim fails. Save only
// generations acknowledged on our authenticated connections. Never promote
// an older ticket just because a status probe reported a larger number.
pub(super) fn claim_all(
    path: &Path,
    manifest: &mut super::handoff::HandoffManifest,
    ids: &std::collections::HashSet<u32>,
) -> io::Result<Vec<runtime::Controller>> {
    let mut claims = Vec::with_capacity(ids.len());
    let result = (|| -> io::Result<()> {
        for state in &mut manifest.panes {
            if !ids.contains(&state.pane_id) {
                continue;
            }
            #[cfg(debug_assertions)]
            if claims.len() == 1
                && std::env::var("HERDR_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("second_claim")
            {
                return Err(io::Error::other("injected second claim failure"));
            }
            let ticket = manifest
                .supervisors
                .get_mut(&state.pane_id)
                .ok_or_else(|| io::Error::other("missing supervisor identity"))?;
            let controller = runtime::Controller::recover(ticket.clone(), state)?;
            *ticket = controller.ticket.clone();
            claims.push(controller);
        }
        Ok(())
    })();
    if !claims.is_empty() {
        runtime::save_for(path, Some(&serde_json::to_vec(manifest)?))?;
    }
    result?;
    Ok(claims)
}

fn inspect_supervisors(
    path: &Path,
    manifest: &mut super::handoff::HandoffManifest,
    stop: bool,
) -> io::Result<()> {
    super::headless::validate_supervisors(manifest)?;
    // Inspect the whole set before claiming anything. An interrupted stop
    // may have released a subset, so accept proven exits only during stop.
    let mut live = std::collections::HashSet::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    for state in &mut manifest.panes {
        let ticket = &manifest.supervisors[&state.pane_id];
        let mut status = match ticket.inspect() {
            Ok(status) => status,
            Err(err)
                if stop
                    && crate::cli::server_not_running_error(&err)
                    && !platform::process_exists(ticket.pid) =>
            {
                continue
            }
            Err(err) => return Err(err),
        };
        while status.owner.is_some()
            && status.generation == ticket.generation
            && Instant::now() < deadline
        {
            std::thread::sleep(POLL);
            status = ticket.inspect()?;
        }
        if status.owner.is_some() || status.exit.is_some() || status.generation != ticket.generation
        {
            return Err(io::Error::other(
                "supervisor is unavailable or ownership changed",
            ));
        }
        live.insert(state.pane_id);
    }
    if stop {
        let mut controllers = claim_all(path, manifest, &live)?;
        for controller in &mut controllers {
            controller.stop()?;
        }
        drop(controllers);
        let deadline = Instant::now() + TIMEOUT;
        for ticket in manifest.supervisors.values() {
            while platform::process_exists(ticket.pid)
                || !ticket
                    .inspect()
                    .is_err_and(|err| crate::cli::server_not_running_error(&err))
            {
                if Instant::now() >= deadline {
                    return Err(io::Error::other("supervisor shutdown not confirmed"));
                }
                std::thread::sleep(POLL);
            }
        }
    }
    Ok(())
}
