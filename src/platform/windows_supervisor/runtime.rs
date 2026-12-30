//! Server side. The Windows actor consumes a MasterPty proxy and a child
//! watcher. Import handles are local table keys, never OS handles or PIDs.
use super::control::{Action, Connection, Instance, Launch, Reply, Request, Status, CHUNK};
use super::{image, windows};
use portable_pty::{Child, ChildKiller, CommandBuilder, ExitStatus, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(crate) const ENTRY: &str = super::control::ENTRY;
pub(crate) static DIRTY: AtomicBool = AtomicBool::new(false);
const LIMIT: usize = 16 * 1024 * 1024;

#[path = "../pty_supervisor/callback.rs"]
pub(crate) mod callback;
#[path = "../pty_supervisor/ownership.rs"]
mod ownership;

pub(super) use ownership::OwnerRecord;

pub(crate) fn enabled() -> bool {
    !cfg!(test)
        && std::env::var_os("HERDR_PTY_SUPERVISOR").as_deref() != Some(std::ffi::OsStr::new("0"))
        && std::env::var("HERDR_WINDOWS_CONPTY").as_deref() != Ok("system")
        && image::bundle_present()
}

fn nonce() -> io::Result<u128> {
    Ok(u128::from_ne_bytes(image::random()?))
}

fn directory() -> io::Result<PathBuf> {
    directory_for(&crate::api::socket_path())
}

pub(crate) fn records_dir(socket: &std::path::Path) -> io::Result<Option<PathBuf>> {
    let key = Sha256::digest(socket.as_os_str().as_encoded_bytes());
    let dir = crate::config::state_dir().join(format!("conpty-v1-{key:x}"));
    if !dir.try_exists()? {
        return Ok(None);
    }
    windows::handoff::check_directory(&dir)?;
    Ok(Some(dir))
}

fn directory_for(socket: &std::path::Path) -> io::Result<PathBuf> {
    let base = crate::config::state_dir();
    fs::create_dir_all(&base)?;
    image::checked(&base, true)?;
    let key = Sha256::digest(socket.as_os_str().as_encoded_bytes());
    let dir = base.join(format!("conpty-v1-{key:x}"));
    match windows::create_supervisor_dir(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    image::checked(&dir, true)?;
    Ok(dir)
}

pub(crate) fn load_for(socket: &std::path::Path) -> io::Result<Option<Vec<u8>>> {
    let saved = read_checkpoint(socket)?;
    if saved.is_none() {
        verify_hosts(socket, None, false)?;
    }
    Ok(saved)
}

pub(crate) fn read_checkpoint(socket: &std::path::Path) -> io::Result<Option<Vec<u8>>> {
    let Some(dir) = records_dir(socket)? else {
        return Ok(None);
    };
    let file = match crate::platform::private_draft::read(&dir, "session") {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

// A marker is delete-on-close. A surviving marker cannot be dismissed
// merely because the persisted layout came from a different boot.
pub(crate) fn verify_hosts(
    socket: &std::path::Path,
    manifest: Option<&mut crate::server::handoff::HandoffManifest>,
    expired: bool,
) -> io::Result<()> {
    let mut live = std::collections::HashSet::new();
    let dir = directory_for(socket)?;
    for entry in fs::read_dir(&dir)? {
        if let Some(name) = entry?.file_name().to_string_lossy().strip_prefix("host-") {
            live.insert(name.to_owned());
        }
    }
    let mut retired = Vec::new();
    if expired && manifest.is_none() {
        // An orderly OS teardown may already have removed every marker.
        // An unreadable legacy ticket then prevents image cleanup only.
        let markers_present = !live.is_empty();
        match reap_expired_markers(socket, &dir, &mut live) {
            Ok(tickets) => retired = tickets,
            Err(error) if !markers_present => {
                tracing::warn!(%error, "retaining unverifiable previous-boot ConPTY images");
            }
            Err(error) => return Err(error),
        }
    }
    if let Some(saved) = manifest {
        for ticket in saved.supervisors.values_mut() {
            if ticket.local_host(socket)? && live.remove(&ticket.name) {
                let status = ticket.inspect().map_err(|error| {
                    io::Error::other(format!("cannot verify live ConPTY host: {error}"))
                })?;
                if status.generation != ticket.generation {
                    return Err(io::Error::other("stale ConPTY recovery ticket"));
                }
            }
        }
    }
    for name in live {
        if !ownership::exported(&dir, socket, &name)? {
            return Err(io::Error::other(
                "unaccounted live ConPTY host, refusing cold start",
            ));
        }
    }
    if !retired.is_empty() {
        // The caller clears the expired checkpoint next. Keep only this
        // verified set and never scan LOCALAPPDATA for candidate images.
        if let Err(error) = crate::thread_spawn::spawn_named("herdr-retire-conpty", move || {
            for ticket in retired {
                if let Err(error) = cleanup_expired_image(&dir, &ticket) {
                    tracing::warn!(%error, host = %ticket.name, "previous-boot ConPTY image cleanup unconfirmed");
                }
            }
        }) {
            tracing::warn!(%error, "could not schedule previous-boot ConPTY image cleanup");
        }
    }
    Ok(())
}

fn cleanup_expired_image(dir: &std::path::Path, ticket: &Ticket) -> io::Result<()> {
    if ticket.name.len() != 32
        || !ticket
            .name
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || ticket.host == 0
        || ticket.start == 0
        || ticket.digest == [0; 32]
        || windows::process_start_token(ticket.host) == Some(ticket.start)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    match fs::symlink_metadata(dir.join(format!("host-{}", ticket.name))) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
        Ok(_) => return Err(io::Error::other("ConPTY host marker still present")),
    }
    require_absent_pipe(&ticket.name)?;
    image::cleanup(&ticket.name, ticket.digest)
}

// Windows can leave a delete-on-close file behind on reboot. Never infer
// expiry from an unlocked marker. Match it to a previous-boot record from
// this exact session, then hold the same exclusive handle through deletion.
fn reap_expired_markers(
    socket: &std::path::Path,
    dir: &std::path::Path,
    live: &mut std::collections::HashSet<String>,
) -> io::Result<Vec<Ticket>> {
    #[derive(Deserialize)]
    struct Identity {
        #[serde(deserialize_with = "windows::handoff::read_boot")]
        boot: String,
        scope: [u8; 32],
    }
    #[derive(Deserialize)]
    struct Checkpoint {
        recovery: Identity,
        supervisors: std::collections::HashMap<u32, Ticket>,
    }
    let current = windows::handoff::boot_id()?;
    let scope: [u8; 32] =
        Sha256::digest(std::path::absolute(socket)?.as_os_str().as_encoded_bytes()).into();
    let previous_boot = |boot: &str| {
        boot != current
            && boot.len() == 36
            && boot.get(14..23) == Some("8d01-8000")
            && boot.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    };
    let expired = |record: &Identity| record.scope == scope && previous_boot(&record.boot);
    let mut tickets = std::collections::HashMap::new();
    if let Some(bytes) = read_checkpoint(socket)? {
        let saved: Checkpoint = serde_json::from_slice(&bytes)?;
        if !expired(&saved.recovery) {
            return Err(io::Error::other(
                "cannot prove expired ConPTY checkpoint scope",
            ));
        }
        for ticket in saved.supervisors.into_values() {
            if ticket.origin()?.is_none_or(|origin| origin == socket)
                && tickets.insert(ticket.name.clone(), ticket).is_some()
            {
                return Err(io::Error::other("duplicate expired ConPTY host identity"));
            }
        }
    }
    let mut retired = Vec::new();
    for name in live.clone() {
        if name.len() != 32
            || !name
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(io::Error::other("invalid ConPTY host marker name"));
        }
        let ticket = if let Some(ticket) = tickets.remove(&name) {
            ticket
        } else if let Some((ticket, _)) = ownership::export_record(dir, socket, &name)? {
            // A transferred host keeps its kernel marker in the origin
            // directory, but only the destination checkpoints its ticket.
            // export_record checked the original API path against this home.
            let Some(boot) = ticket.route.as_ref().and_then(|r| r.boot.as_deref()) else {
                continue;
            };
            if !previous_boot(boot) {
                continue;
            }
            ticket
        } else {
            // A host may have started before its first layout checkpoint.
            let file = match crate::platform::private_draft::read(dir, &format!("{name}.launch")) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            if file.metadata()?.len() > 64 * 1024 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let (record, ticket): (Identity, Ticket) = serde_json::from_reader(file.take(65537))?;
            if !expired(&record) || ticket.name != name || ticket.route.is_some() {
                return Err(io::Error::other("unverified expired ConPTY launch"));
            }
            ticket
        };
        if ticket.host == 0
            || ticket.start == 0
            || windows::process_start_token(ticket.host) == Some(ticket.start)
        {
            return Err(io::Error::other(
                "ConPTY host identity still present or uncertain",
            ));
        }
        remove_expired_marker(dir, &name).map_err(|e| {
            io::Error::other(format!(
                "cannot retire expired ConPTY marker host-{name}: {e}"
            ))
        })?;
        if ticket.route.is_some() {
            drop(OwnerRecord(
                dir.join(format!("{name}.owner")),
                ticket.instance,
            ));
        }
        live.remove(&name);
        retired.push(ticket);
    }
    // Include local checkpoint entries whose kernel markers disappeared on
    // exit. A routed host also needs evidence of an expired route.
    retired.extend(tickets.into_values());
    retired.retain(|ticket| {
        ticket
            .route
            .as_ref()
            .is_none_or(|route| route.boot.as_deref().is_some_and(previous_boot))
    });
    Ok(retired)
}

fn remove_expired_marker(dir: &std::path::Path, name: &str) -> io::Result<()> {
    use crate::platform::workspace_files::upload::identity;
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, GetFileInformationByHandle, SetFileInformationByHandle,
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ,
    };

    let leaf = format!("host-{name}");
    // private_draft walks every ancestor without following reparse points.
    let original = identity(&crate::platform::private_draft::read(dir, &leaf)?)?;
    let file = fs::File::options()
        .access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join(&leaf))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.len() != 0
        || info.nNumberOfLinks != 1
        || identity(&file)? != original
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    require_absent_pipe(name)?;
    let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
    // Mark only the validated file object. Never reopen the path to delete.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&delete).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn require_absent_pipe(name: &str) -> io::Result<()> {
    use windows_sys::Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Pipes::WaitNamedPipeW};
    let pipe =
        widestring::U16CString::from_str(super::control::path(name)?).map_err(io::Error::other)?;
    // A busy pipe or a failed permission check is not evidence of absence.
    if unsafe { WaitNamedPipeW(pipe.as_ptr(), 1) } != 0 {
        return Err(io::Error::other("ConPTY host pipe still listening"));
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32) {
        return Err(error);
    }
    Ok(())
}

pub(crate) fn clear_for(socket: &std::path::Path) -> io::Result<()> {
    match fs::remove_file(directory_for(socket)?.join("session")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(crate) fn save(bytes: Option<&[u8]>) -> io::Result<()> {
    save_for(&crate::api::socket_path(), bytes)
}

pub(crate) fn save_for(socket: &std::path::Path, bytes: Option<&[u8]>) -> io::Result<()> {
    let Some(bytes) = bytes else {
        return clear_for(socket);
    };
    let dir = directory_for(socket)?;
    let path = dir.join("session");
    if bytes.len() > LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let temp = dir.join(format!(
        "{:032x}.tmp",
        u128::from_ne_bytes(image::random()?)
    ));
    let mut out = windows::create_config_temporary(&temp, true)?;
    let result = out.write_all(bytes).and_then(|()| out.sync_all());
    drop(out);
    result
        .and_then(|()| windows::replace_file(&temp, &path))
        .inspect_err(|_| {
            let _ = fs::remove_file(temp);
        })
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Ticket {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<ownership::Route>,
    // Missing on legacy hosts, which must never receive new control tags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    callback_home: Option<String>,
    #[serde(default)]
    live_wait_v1: bool,
    name: String,
    instance: Instance,
    host: u32,
    start: u64,
    digest: [u8; 32],
    #[serde(default)]
    pub(crate) powershell: bool,
    pub(crate) pid: u32,
    pub(crate) cursor: u64,
    pub(crate) generation: u64,
}

impl Ticket {
    pub(crate) fn host_key(&self) -> &str {
        &self.name
    }

    pub(crate) fn same_host(&self, other: &Self) -> bool {
        self.name == other.name && self.instance == other.instance
    }

    pub(crate) fn resolve_launch(&mut self, _dir: &std::path::Path) -> io::Result<Status> {
        if self.route.is_some() || self.pid != 0 || self.generation != 0 || self.cursor != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut conn = self.connect()?;
        match conn.call(Request::Status)? {
            Reply::State(s) if s.pid != 0 && s.generation <= 1 && s.exit.is_none() => {
                self.pid = s.pid;
                self.generation = s.generation;
                self.cursor = s.retained;
                Ok(s)
            }
            _ => Err(io::Error::other("unexpected supervisor launch identity")),
        }
    }

    fn connect(&self) -> io::Result<Connection> {
        let _ = self.origin_dir()?;
        let conn = Connection::open(&self.name, self.host, self.instance)?;
        image::pin(self.host, self.start)?;
        Ok(conn)
    }

    fn status(&self, conn: &mut Connection) -> io::Result<Status> {
        match conn.call(Request::Status)? {
            Reply::State(s) if s.pid == self.pid && s.generation >= self.generation => Ok(s),
            _ => Err(io::Error::other("ConPTY identity mismatch")),
        }
    }

    pub(crate) fn inspect(&self) -> io::Result<Status> {
        self.status(&mut self.connect()?)
    }
}

pub(crate) struct Controller {
    pub(crate) ticket: Ticket,
    conn: Connection,
    connection: u64,
    written: u64,
    provisional: bool,
}

impl Controller {
    pub(crate) fn launch(
        command: CommandBuilder,
        rows: u16,
        cols: u16,
        powershell: bool,
        registration: &crate::server::registration::Launch,
    ) -> io::Result<Self> {
        super::size(rows, cols)?;
        if !command
            .get_cwd()
            .is_some_and(|p| std::path::Path::new(p).is_absolute())
            || !command.get_controlling_tty()
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name = format!("{:032x}", u128::from_ne_bytes(image::random()?));
        let instance = image::random()?;
        let (host, digest) = image::launch(&name, &directory()?)?;
        let start = windows::process_start_token(host).ok_or(io::ErrorKind::NotFound)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut conn = loop {
            match Connection::open(&name, host, instance) {
                Ok(c) => break c,
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        && Instant::now() < deadline
                        && windows::process_start_token(host) == Some(start) =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e),
            }
        };
        image::pin(host, start)?;
        let mut ticket = Ticket {
            route: None,
            callback_home: Some(crate::integration::callback::home()),
            live_wait_v1: true,
            name,
            instance,
            host,
            start,
            digest,
            powershell,
            pid: 0,
            cursor: 0,
            generation: 0,
        };
        registration.publish(&directory()?, &ticket, "launch")?;
        let s = conn.bootstrap(Launch {
            instance,
            rows,
            cols,
            command,
        })?;
        ticket.pid = s.pid;
        Self::acquire(ticket, conn, s)
    }

    fn acquire(mut ticket: Ticket, mut conn: Connection, state: Status) -> io::Result<Self> {
        match conn.call(Request::Claim(state.generation))? {
            Reply::State(s)
                if s.owner == Some(state.connection)
                    && s.pid == ticket.pid
                    && state.generation.checked_add(1) == Some(s.generation) =>
            {
                ticket.generation = s.generation;
                ticket.cursor = s.retained;
                Ok(Self {
                    ticket,
                    conn,
                    connection: s.connection,
                    written: s.written,
                    provisional: false,
                })
            }
            _ => Err(io::Error::other("ConPTY ownership claim rejected")),
        }
    }

    pub(crate) fn recover(
        ticket: Ticket,
        state: &mut crate::handoff_runtime::HandoffRuntimeState,
    ) -> io::Result<Self> {
        let mut conn = ticket.connect()?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut status = ticket.status(&mut conn)?;
        let generation = ticket.generation;
        while status.owner.is_some() && status.generation == generation && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
            status = ticket.status(&mut conn)?;
        }
        if status.pid != state.child_pid
            || status.exit.is_some()
            || status.owner.is_some()
            || status.generation != generation
        {
            return Err(io::Error::other("ConPTY unavailable or already owned"));
        }
        state.rows = status.rows;
        state.cols = status.cols;
        let mut controller = Self::acquire(ticket, conn, status)?;
        // Disconnect automatically restores wait on Windows, including
        // recovery of an interrupted launch whose first claim is ours.
        controller.provisional = true;
        controller.ticket.refresh_owner();
        Ok(controller)
    }

    pub(crate) fn restore_history(
        &mut self,
        state: &mut crate::handoff_runtime::HandoffRuntimeState,
    ) -> io::Result<()> {
        state.initial_history_ansi = match self.call(Action::History)? {
            Reply::Output(_, bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            Reply::Truncated => None,
            _ => return Err(io::Error::other("ConPTY history unavailable")),
        };
        Ok(())
    }

    fn call(&mut self, action: Action) -> io::Result<Reply> {
        self.conn
            .call(Request::Control(self.ticket.generation, action))
    }

    fn confirm(&mut self, action: Action) -> io::Result<()> {
        match self.call(action)? {
            Reply::Ok => Ok(()),
            _ => Err(io::Error::other("ConPTY control request rejected")),
        }
    }

    pub(crate) fn stop(&mut self) -> io::Result<()> {
        self.stop_with_handle(&mut None)
    }

    fn stop_with_handle(
        &mut self,
        stopping: &mut Option<std::os::windows::io::OwnedHandle>,
    ) -> io::Result<()> {
        // A retry after an ACK must wait on the same host even if its PID
        // has since been recycled or only image cleanup remains.
        let process = match stopping {
            Some(process) => process,
            None => {
                let process = image::pin(self.ticket.host, self.ticket.start)?;
                self.confirm(Action::Stop)?;
                stopping.insert(process)
            }
        };
        image::wait(process)?;
        image::cleanup(&self.ticket.name, self.ticket.digest)
    }
}

struct State {
    controller: Option<Controller>,
    paused: bool,
    freeze_reads: bool,
    parsing: bool,
    released: bool,
    stop_pending: bool,
    confirmed_stop: bool,
    waiting: bool,
    exit: Option<u32>,
}

#[derive(Clone)]
struct Proxy(Arc<Mutex<State>>);

impl Proxy {
    fn set_size(&self, rows: u16, cols: u16) -> io::Result<()> {
        let mut state = self.lock();
        if state.paused {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        state.active()?.confirm(Action::Resize(rows, cols))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl State {
    fn active(&mut self) -> io::Result<&mut Controller> {
        self.controller
            .as_mut()
            .ok_or(io::ErrorKind::NotConnected.into())
    }
}

struct Resize {
    rows: u16,
    cols: u16,
    nudge: bool,
    done: Option<tokio::sync::oneshot::Sender<io::Result<()>>>,
}

#[derive(Default)]
struct Resizes {
    running: bool,
    pending: Option<Resize>,
}

pub(crate) struct Link {
    resizes: Arc<Mutex<Resizes>>,
    proxy: Proxy,
    standby: Mutex<Option<Connection>>,
    ticket: Ticket,
    owned: bool,
    stopping: Option<std::os::windows::io::OwnedHandle>,
}

impl Link {
    pub(crate) fn powershell(&self) -> bool {
        self.ticket.powershell
    }

    pub(crate) fn prepare_wait(&self) -> io::Result<()> {
        self.wait_action(Action::PrepareWait, None)
    }

    pub(crate) fn check_live_wait(&self) -> io::Result<()> {
        // Older private hosts reject an unknown request by closing the
        // pipe. Always negotiate on a disposable connection.
        let ticket = self.ticket()?;
        if !ticket.live_wait_v1 {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let mut probe = ticket.connect()?;
        let state = ticket.status(&mut probe)?;
        if state.generation != ticket.generation
            || state.owner.is_none()
            || state.exit.is_some()
            || !matches!(probe.call(Request::ProbeLiveWait)?, Reply::Ok)
        {
            return Err(io::Error::other("ConPTY live wait unavailable"));
        }
        Ok(())
    }

    pub(crate) fn enter_live_wait(&self) -> io::Result<()> {
        self.wait_action(Action::LiveWait, Some(true))
    }

    pub(crate) fn enter_wait(&self) -> io::Result<()> {
        self.wait_action(Action::EnterWait, Some(true))
    }

    pub(crate) fn cancel_wait(&self) -> io::Result<()> {
        self.wait_action(Action::CancelWait, Some(false))
    }

    fn wait_action(&self, action: Action, waiting: Option<bool>) -> io::Result<()> {
        if !self.owned {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if !matches!(action, Action::CancelWait) {
            windows::check_pane_install_paths(self.ticket.pid)?;
        }
        let mut state = self.proxy.lock();
        state.active()?.confirm(action)?;
        if let Some(waiting) = waiting {
            state.waiting = waiting;
        }
        Ok(())
    }

    pub(crate) fn transfer(&self, target: u64) -> io::Result<()> {
        let mut state = self.proxy.lock();
        if !state.paused || state.parsing {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let c = state.active()?;
        let reply = c.call(Action::Transfer(target, c.ticket.cursor));
        c.confirm_transfer(reply, target)
    }

    pub(crate) fn claim(&self) -> io::Result<()> {
        let mut state = self.proxy.lock();
        if state.controller.is_some() || state.released || !state.paused {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let controller = self.claim_controller()?;
        controller.ticket.refresh_owner();
        state.controller = Some(controller);
        Ok(())
    }

    pub(crate) fn ticket(&self) -> io::Result<Ticket> {
        Ok(self.proxy.lock().active()?.ticket.clone())
    }

    pub(crate) fn own(&mut self) {
        self.owned = true;
        if self.ticket.callback_home.is_some() && self.bind_callbacks().is_err() {
            tracing::warn!("supervised terminal callback route unavailable");
        }
        DIRTY.store(true, Ordering::Release);
    }

    pub(crate) fn resume(&self) {
        let mut state = self.proxy.lock();
        state.paused = false;
        state.freeze_reads = false;
    }

    // The reader starts its next read only after publishing every response
    // to the previous buffer. Fence that producer before draining the actor.
    pub(crate) fn freeze_reads(&self, timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            let mut state = self.proxy.lock();
            state.freeze_reads = true;
            if !state.parsing {
                return Ok(());
            }
            if Instant::now() >= deadline {
                state.freeze_reads = false;
                return Err(io::ErrorKind::TimedOut.into());
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    // Layout only replaces the pending request. Pipe I/O and the redraw
    // nudge run serially off the render thread.
    pub(crate) fn resize(
        &self,
        rows: u16,
        cols: u16,
        nudge: bool,
        done: Option<tokio::sync::oneshot::Sender<io::Result<()>>>,
    ) {
        let mut queue = self.resizes.lock().unwrap_or_else(|e| e.into_inner());
        queue.pending = Some(Resize {
            rows,
            cols,
            nudge,
            done,
        });
        if queue.running {
            return;
        }
        queue.running = true;
        drop(queue);
        let proxy = self.proxy.clone();
        let resizes = self.resizes.clone();
        tokio::task::spawn_blocking(move || loop {
            let mut queue = resizes.lock().unwrap_or_else(|e| e.into_inner());
            let Some(request) = queue.pending.take() else {
                queue.running = false;
                return;
            };
            drop(queue);
            if request.nudge {
                let _ = proxy.set_size(request.rows.saturating_sub(1).max(1), request.cols);
                std::thread::sleep(Duration::from_millis(30));
            }
            let result = proxy.set_size(request.rows, request.cols);
            if let Some(done) = request.done {
                let _ = done.send(result);
            } else if let Err(e) = result {
                tracing::warn!(%e, "ConPTY resize failed");
            }
        });
    }

    pub(crate) fn pause(&self) -> io::Result<()> {
        let mut state = self.proxy.lock();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match state.active()?.call(Action::Drain)? {
                Reply::Ok => break,
                Reply::Blocked if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => return Err(io::Error::other("ConPTY input drain unconfirmed")),
            }
        }
        state.paused = true;
        Ok(())
    }

    pub(crate) fn stop_pending(&self) -> bool {
        self.stopping.is_some()
    }

    pub(crate) fn pool_exit_confirmed(&self) -> bool {
        // An accepted stop still owns its pinned handle until cleanup succeeds.
        self.stopping.is_none() && self.proxy.lock().exit.is_some()
    }

    pub(crate) fn stop_owned(&self) -> io::Result<()> {
        if !self.owned {
            return Err(io::Error::other("cannot stop an unowned ConPTY"));
        }
        let mut state = self.proxy.lock();
        let mut controller = state.controller.take().ok_or(io::ErrorKind::NotConnected)?;
        // While the controller is out of the slot the watcher stays pending.
        // A release alone (handoff or disconnect) does not prove job exit.
        state.released = true;
        state.stop_pending = true;
        drop(state);
        let result = controller.stop();
        let mut state = self.proxy.lock();
        state.stop_pending = false;
        state.confirmed_stop = result.is_ok();
        result
    }

    pub(crate) fn stop(&mut self) -> io::Result<()> {
        let mut state = self.proxy.lock();
        if !self.owned || state.waiting || state.released {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        state.active()?.stop_with_handle(&mut self.stopping)?;
        state.confirmed_stop = true;
        drop(state);
        DIRTY.store(true, Ordering::Release);
        self.release();
        Ok(())
    }

    pub(crate) fn release(&mut self) {
        self.owned = false;
        let mut state = self.proxy.lock();
        state.released = true;
        state.controller.take();
    }

    pub(crate) fn spawned(&self) -> crate::pty::backend::SpawnedPty {
        crate::pty::backend::SpawnedPty {
            master: Box::new(self.proxy.clone()),
            child: Box::new(Watcher(self.proxy.clone(), self.ticket.pid)),
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if self.owned && !std::thread::panicking() {
            DIRTY.store(true, Ordering::Release);
            let mut state = self.proxy.lock();
            if !state.waiting {
                if let Some(mut c) = state.controller.take() {
                    drop(state);
                    match c.stop_with_handle(&mut self.stopping) {
                        Ok(()) => self.proxy.lock().confirmed_stop = true,
                        Err(e) => tracing::warn!(%e, "ConPTY stop not confirmed"),
                    }
                }
            }
        }
        self.release();
    }
}

thread_local! {
    static IMPORTS: std::cell::RefCell<std::collections::HashMap<i32, Link>> = std::cell::RefCell::default();
}

pub(crate) fn stage(ticket: Ticket, controller: Option<Controller>) -> io::Result<i32> {
    static NEXT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);
    let id = NEXT
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| io::Error::other("ConPTY import table exhausted"))?;
    // A failed new actor must terminate its just-launched job. Imported
    // actors become owners only after the complete layout is restored.
    let owned = ticket.generation == 1
        && controller
            .as_ref()
            .is_some_and(|c| !c.provisional && c.ticket.generation == ticket.generation);
    let link = Link {
        resizes: Arc::default(),
        standby: Mutex::new(None),
        ticket,
        owned,
        stopping: None,
        proxy: Proxy(Arc::new(Mutex::new(State {
            controller,
            paused: true,
            freeze_reads: false,
            parsing: false,
            waiting: false,
            released: false,
            stop_pending: false,
            confirmed_stop: false,
            exit: None,
        }))),
    };
    IMPORTS.with_borrow_mut(|table| table.insert(id, link));
    Ok(id)
}

pub(crate) fn take(id: i32) -> Option<Link> {
    IMPORTS.with_borrow_mut(|table| table.remove(&id))
}

impl Read for Proxy {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let limit = buf.len().min(CHUNK) as u16;
        let mut idle = 1;
        loop {
            let mut state = self.lock();
            if state.released {
                return Ok(0);
            }
            state.parsing = false;
            if !state.paused && !state.freeze_reads {
                let c = state.active()?;
                let cursor = c.ticket.cursor;
                match c.call(Action::Read(cursor, limit))? {
                    Reply::Output(offset, bytes)
                        if offset == cursor && bytes.len() <= buf.len() =>
                    {
                        if !bytes.is_empty() {
                            buf[..bytes.len()].copy_from_slice(&bytes);
                            c.ticket.cursor += bytes.len() as u64;
                            state.parsing = true;
                            return Ok(bytes.len());
                        }
                    }
                    Reply::Closed => return Ok(0),
                    _ => return Err(io::ErrorKind::BrokenPipe.into()),
                }
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(idle));
            idle = (idle + 1).min(25);
        }
    }
}

impl Write for Proxy {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let n = bytes.len().min(CHUNK);
        loop {
            let mut state = self.lock();
            if state.paused {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let c = state.active()?;
            match c.call(Action::Write(c.written, bytes[..n].to_vec()))? {
                Reply::Written(end) if end == c.written + n as u64 => {
                    c.written = end;
                    return Ok(n);
                }
                Reply::Blocked => {}
                _ => return Err(io::ErrorKind::BrokenPipe.into()),
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl MasterPty for Proxy {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        self.set_size(size.rows, size.cols)?;
        Ok(())
    }

    fn get_size(&self) -> anyhow::Result<PtySize> {
        let mut state = self.lock();
        let c = state.active()?;
        let s = c.ticket.status(&mut c.conn)?;
        Ok(super::size(s.rows, s.cols)?)
    }

    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn Read + Send>> {
        Ok(Box::new(self.clone()))
    }

    fn take_writer(&self) -> anyhow::Result<Box<dyn Write + Send>> {
        Ok(Box::new(self.clone()))
    }
}

#[derive(Clone)]
struct Watcher(Proxy, u32);

impl std::fmt::Debug for Watcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ConPTY").field(&self.1).finish()
    }
}

impl ChildKiller for Watcher {
    fn kill(&mut self) -> io::Result<()> {
        // Only the Link can explicitly terminate a supervised job.
        Err(io::ErrorKind::PermissionDenied.into())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(self.clone())
    }
}

impl Child for Watcher {
    fn process_id(&self) -> Option<u32> {
        Some(self.1)
    }

    fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
        None
    }

    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let mut state = self.0.lock();
        if state.stop_pending {
            return Ok(None);
        }
        if state.confirmed_stop {
            // Preserve an observed exit code, but never invent a successful
            // process exit for a job explicitly terminated by its host.
            return Ok(Some(state.exit.map_or_else(
                || ExitStatus::with_signal("ConPTY job stopped"),
                ExitStatus::with_exit_code,
            )));
        }
        if state.released {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if state.exit.is_none() {
            if let Some(c) = &mut state.controller {
                // Losing the control channel is not proof the shell died.
                // A false PaneDied would erase the only recovery record.
                let status = match c.ticket.status(&mut c.conn) {
                    Ok(status) => status,
                    Err(_) => match c.ticket.inspect() {
                        Ok(status) => status,
                        Err(_) => return Ok(None),
                    },
                };
                if status.generation == c.ticket.generation {
                    state.exit = status.exit.map(|(code, _)| code);
                }
            }
        }
        Ok(state.exit.map(ExitStatus::with_exit_code))
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        loop {
            if let Some(exit) = self.try_wait()? {
                return Ok(exit);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

pub(crate) fn discard_stage(id: i32) {
    drop(take(id));
}
