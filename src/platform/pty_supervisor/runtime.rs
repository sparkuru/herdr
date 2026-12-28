//! Server side of the private supervisor protocol. No credentials in session
//! JSON, logs, environment or argv. Each API socket has its own recovery file.
use super::control::{self, Action, Connection, Instance, Reply, Request, Status, CHUNK};
use super::stream::queued;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "callback.rs"]
pub(crate) mod callback;
#[path = "ownership.rs"]
mod ownership;
pub(super) use ownership::OwnerRecord;

pub(crate) fn enabled() -> bool {
    // The unit-test harness cannot dispatch the helper via current_exe().
    !cfg!(test)
        && std::env::var_os("HERDR_PTY_SUPERVISOR").as_deref() != Some(std::ffi::OsStr::new("0"))
}

fn directory() -> io::Result<PathBuf> {
    directory_for(&crate::api::socket_path())
}

pub(crate) fn records_dir(socket: &std::path::Path) -> io::Result<Option<PathBuf>> {
    let mut path = std::path::absolute(socket)?.into_os_string();
    path.push(".pty-v1");
    let dir = PathBuf::from(path);
    if !dir.try_exists()? {
        return Ok(None);
    }
    control::private_socket(&dir.join("session"))?;
    Ok(Some(dir))
}

fn directory_for(socket: &std::path::Path) -> io::Result<PathBuf> {
    let mut path = std::path::absolute(socket)?.into_os_string();
    path.push(".pty-v1");
    let path = PathBuf::from(path);
    match fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    control::private_socket(&path.join("session"))?;
    Ok(path)
}

fn nonce() -> io::Result<u128> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(u128::from_ne_bytes(bytes))
}

pub(crate) fn read_checkpoint(socket: &std::path::Path) -> io::Result<Option<Vec<u8>>> {
    let Some(dir) = records_dir(socket)? else {
        return Ok(None);
    };
    let file = match crate::platform::private_draft::read(&dir, "session") {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(16 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

pub(crate) fn verify_hosts(
    socket: &std::path::Path,
    manifest: Option<&mut crate::server::handoff::HandoffManifest>,
    expired: bool,
) -> io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    let dir = directory_for(socket)?;
    let mut known = std::collections::HashSet::new();
    if let Some(saved) = manifest {
        for ticket in saved.supervisors.values_mut() {
            ticket.use_directory(&dir);
            if ticket.local_host(socket)? {
                known.insert(ticket.name.clone());
            }
        }
    }
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let bytes = name.as_encoded_bytes();
        if bytes.len() != 32
            || !bytes.iter().all(u8::is_ascii_hexdigit)
            || name.to_str().is_some_and(|name| known.contains(name))
        {
            continue;
        }
        // A stale Unix socket survives reboot. Never unlink an accessible
        // peer or treat an unexplained connection error as evidence of exit.
        if expired && entry.file_type()?.is_socket() {
            let (_anchor, path) = control::private_socket(&entry.path())?;
            let identity = crate::ipc::socket_file_identity(&path)?;
            if UnixStream::connect(&path)
                .is_err_and(|e| e.kind() == io::ErrorKind::ConnectionRefused)
            {
                crate::ipc::remove_socket_file_if_owned(&path, &identity)?;
                if !path.try_exists()? {
                    continue;
                }
            }
        }
        if entry.file_type()?.is_socket()
            && ownership::exported(&dir, socket, &name.to_string_lossy())?
        {
            continue;
        }
        return Err(io::Error::other("supervisor without recovery ticket"));
    }
    Ok(())
}

pub(crate) fn save(bytes: Option<&[u8]>) -> io::Result<()> {
    save_for(&crate::api::socket_path(), bytes)
}

pub(crate) fn save_for(socket: &std::path::Path, bytes: Option<&[u8]>) -> io::Result<()> {
    let dir = directory_for(socket)?;
    let path = dir.join("session");
    let Some(bytes) = bytes else {
        return match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    };
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let temp = dir.join(format!("{:032x}.tmp", nonce()?));
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temp, path))
        .and_then(|()| File::open(dir)?.sync_all())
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
    // Set only by the coordinator for another session in this home.
    #[serde(skip)]
    directory: Option<PathBuf>,
    name: String,
    instance: Instance,
    pub(crate) pid: u32,
    pub(crate) cursor: u64,
    pub(crate) generation: u64,
}

impl Ticket {
    pub(crate) fn use_directory(&mut self, dir: &std::path::Path) {
        self.directory = Some(dir.to_owned());
    }

    pub(crate) fn host_key(&self) -> &str {
        &self.name
    }

    pub(crate) fn same_host(&self, other: &Self) -> bool {
        self.name == other.name && self.instance == other.instance
    }

    pub(crate) fn resolve_launch(&mut self, dir: &std::path::Path) -> io::Result<Status> {
        if self.route.is_some() || self.pid != 0 || self.generation != 0 || self.cursor != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.directory = Some(dir.to_owned());
        let mut conn = Connection::connect(&self.path()?, self.instance)?;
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

    fn path(&self) -> io::Result<PathBuf> {
        if self.name.len() != 32 || !self.name.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Some(dir) = self.origin_dir()? {
            return Ok(dir.join(&self.name));
        }
        Ok(match &self.directory {
            Some(dir) => dir.join(&self.name),
            None => directory()?.join(&self.name),
        })
    }

    fn connect(&self) -> io::Result<Connection> {
        Connection::connect(&self.path()?, self.instance)
    }

    // Live transfer uses this read-only probe to reconcile a lost ACK at
    // generation + 1. Recovery and stop must match the saved generation.
    pub(crate) fn inspect(&self) -> io::Result<Status> {
        let mut conn = Connection::connect(&self.path()?, self.instance)?;
        self.status(&mut conn)
    }

    fn status(&self, conn: &mut Connection) -> io::Result<Status> {
        match conn.call(Request::Status)? {
            Reply::State(s) if s.pid == self.pid && s.generation >= self.generation => Ok(s),
            _ => Err(io::Error::other("supervisor identity mismatch")),
        }
    }
}

pub(crate) struct Controller {
    pub(crate) ticket: Ticket,
    conn: Connection,
    connection: u64,
    written: u64,
    ack: u64,
    provisional: bool,
}

impl Drop for Controller {
    fn drop(&mut self) {
        if self.provisional && !matches!(self.call(Action::EnterWait), Ok(Reply::Ok)) {
            tracing::warn!(
                pid = self.ticket.pid,
                "failed to restore supervisor waiting state"
            );
        }
    }
}

impl Controller {
    fn prepare_wait(&self) -> io::Result<()> {
        // Even a timed-out probe must leave the active connection usable.
        let mut probe = Connection::connect(&self.ticket.path()?, self.ticket.instance)?;
        match probe.call(Request::WaitStatus) {
            Ok(Reply::State(s))
                if s.owner == Some(self.connection)
                    && s.pid == self.ticket.pid
                    && s.generation == self.ticket.generation
                    && s.exit.is_none() =>
            {
                Ok(())
            }
            Ok(Reply::State(_) | Reply::Closed) => Err(io::Error::other(
                "supervisor ownership changed or PTY exited",
            )),
            Err(e)
                if !matches!(
                    e.kind(),
                    io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
                ) =>
            {
                Err(e)
            }
            _ => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    pub(crate) fn launch(
        argv: &[String],
        rows: u16,
        cols: u16,
        registration: &crate::server::registration::Launch,
        start_helper: impl FnOnce(&[String]) -> io::Result<crate::pane::PaneRuntime>,
    ) -> io::Result<Self> {
        let name = nonce()?;
        let instance = nonce()?.to_ne_bytes();
        let path = directory()?.join(format!("{name:032x}"));
        let bootstrap = path.with_extension("start");
        // build.rs enables `herdr_pty_supervisor` only for linux/windows x86_64, and
        // mod.rs routes Windows to `windows_supervisor/runtime.rs`. This Linux x86_64
        // private helper launch uses the running image directly so atomic binary
        // replacement cannot break spawn, race path checks, or execute a replaced path.
        let executable = PathBuf::from(format!("/proc/{}/exe", std::process::id()));
        let args = [
            executable
                .into_os_string()
                .into_string()
                .map_err(|_| io::ErrorKind::InvalidInput)?,
            ENTRY.to_owned(),
            path.to_str().ok_or(io::ErrorKind::InvalidInput)?.to_owned(),
        ];
        // Use the normal pane launcher to apply its complete, private launch
        // environment. Its temporary terminal is detached before the helper
        // opens the actual PTY. Never put the instance or command in argv.
        let packet = control::packet::<{ control::LAUNCH_LIMIT }>(control::Launch {
            instance,
            rows,
            cols,
            argv: argv.iter().map(|s| s.as_bytes().to_vec()).collect(),
            env: Vec::new(),
            cwd: None,
        })?;
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&bootstrap)?;
        let _cleanup = Bootstrap(bootstrap);
        file.write_all(&packet)?;
        drop(file);
        let mut ticket = Ticket {
            route: None,
            callback_home: Some(crate::integration::callback::home()),
            directory: None,
            name: format!("{name:032x}"),
            instance,
            pid: 0,
            cursor: 0,
            generation: 0,
        };
        registration.publish(&directory()?, &ticket, "pending")?;
        let _pending = Bootstrap(path.with_extension("pending"));
        let launcher = start_helper(&args)?;
        let start = Instant::now();
        let mut conn = loop {
            match Connection::connect(&path, instance) {
                Ok(conn) => break conn,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) && start.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => {
                    launcher.preserve_for_handoff();
                    return Err(e);
                }
            }
        };
        launcher.preserve_for_handoff();
        let Reply::State(state) = conn.call(Request::Status)? else {
            return Err(io::Error::other("supervisor not ready"));
        };
        ticket.pid = state.pid;
        Self::acquire(ticket, conn, state)
    }

    fn reconnect(mut ticket: Ticket) -> io::Result<Self> {
        let mut conn = Connection::connect(&ticket.path()?, ticket.instance)?;
        let start = Instant::now();
        loop {
            let state = ticket.status(&mut conn)?;
            if state.generation != ticket.generation || state.exit.is_some() {
                return Err(io::Error::other(
                    "supervisor ownership changed during recovery",
                ));
            }
            if state.owner.is_none() {
                ticket.cursor = state.retained;
                return Self::acquire(ticket, conn, state);
            }
            if start.elapsed() > Duration::from_secs(2) {
                return Err(io::Error::other("PTY still owned by another server"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn acquire(mut ticket: Ticket, mut conn: Connection, state: Status) -> io::Result<Self> {
        let cursor = ticket.cursor;
        let mut reply = conn.call(Request::Claim {
            expected: state.generation,
            cursor,
        })?;
        // Recovery can race a moving floor. An invalid claim never changed
        // ownership. Never retry an ambiguous claim or a stale generation.
        if matches!(reply, Reply::Invalid) && cursor == state.retained && state.owner.is_none() {
            reply = conn.call(Request::ClaimRetained {
                expected: state.generation,
            })?;
            if let Reply::State(s) = &reply {
                ticket.cursor = s.retained;
            }
        }
        match reply {
            Reply::State(s)
                if s.owner == Some(state.connection)
                    && s.pid == ticket.pid
                    && state.generation.checked_add(1) == Some(s.generation) =>
            {
                ticket.generation = s.generation;
                Ok(Self {
                    conn,
                    connection: state.connection,
                    written: s.written,
                    ack: ticket.cursor,
                    provisional: false,
                    ticket,
                })
            }
            _ => Err(io::Error::other("PTY ownership claim rejected")),
        }
    }

    fn call(&mut self, action: Action) -> io::Result<Reply> {
        self.conn.call(Request::Control {
            generation: self.ticket.generation,
            action,
        })
    }

    fn read(&mut self) -> io::Result<Option<Vec<u8>>> {
        match self.call(Action::Read { ack: self.ack })? {
            Reply::Output { offset, bytes } if offset == self.ticket.cursor => {
                self.ticket.cursor += bytes.len() as u64;
                Ok(Some(bytes))
            }
            Reply::Closed => Ok(None),
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn write(&mut self, buf: &[u8]) -> io::Result<Option<usize>> {
        let offset = self.written;
        let len = buf.len().min(CHUNK);
        match self.call(Action::Write {
            offset,
            bytes: buf[..len].to_vec(),
        })? {
            Reply::Written(end) if end > offset && end - offset <= len as u64 => {
                self.written = end;
                Ok(Some((end - offset) as usize))
            }
            Reply::Closed => Ok(None),
            Reply::Blocked => Err(io::ErrorKind::WouldBlock.into()),
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) -> io::Result<()> {
        match self.call(Action::Resize { rows, cols })? {
            Reply::Ok => Ok(()),
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    pub(crate) fn stop(&mut self) -> io::Result<()> {
        if !matches!(self.call(Action::Stop)?, Reply::Ok) {
            return Err(io::Error::other("supervisor stop not acknowledged"));
        }
        self.provisional = false;
        Ok(())
    }
}

pub(crate) const ENTRY: &str = "--internal-pty-pane-v1";

pub(super) struct Bootstrap(pub(super) PathBuf);
impl Drop for Bootstrap {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(super) fn pane_launch(path: &std::path::Path) -> io::Result<control::Launch> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.with_extension("start"))?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut launch: control::Launch = control::receive::<{ control::LAUNCH_LIMIT }, _>(file)?;
    fs::remove_file(path.with_extension("start"))?;
    // portable-pty has already made us the session leader. Drop the
    // launch terminal without propagating its hangup to the new shell.
    if unsafe {
        libc::getsid(0) != libc::getpid()
            || libc::signal(libc::SIGHUP, libc::SIG_IGN) == libc::SIG_ERR
            || libc::ioctl(0, libc::TIOCNOTTY) < 0
    } {
        return Err(io::Error::last_os_error());
    }
    let null = File::options().read(true).write(true).open("/dev/null")?;
    for fd in 0..=2 {
        if unsafe { libc::dup2(null.as_raw_fd(), fd) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_DFL);
    }
    launch.env = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    launch.cwd = Some(
        std::env::current_dir()?
            .into_os_string()
            .into_encoded_bytes(),
    );
    Ok(launch)
}

// The actor already has an ordered, bounded input queue and a quiesce
// barrier. A socketpair lets it retain those semantics without ever giving
// it a reference to the master. Only this pump talks to the controller.
struct Pump {
    delivery: Delivery,
    peer: UnixStream,
    actor: UnixStream,
    input: Vec<u8>,
    output: Vec<u8>,
    controller: Option<Controller>,
    paused: bool,
    waiting: bool,
    finished: bool,
    host_eof: bool,
    input_closed: bool,
    resize: Arc<Mutex<Option<Resize>>>,
}

#[derive(PartialEq, Eq)]
enum Delivery {
    Probe,
    Legacy,
    Streaming,
    Frozen,
}

impl Controller {
    fn start_stream(&mut self, peer: &UnixStream, actor: &UnixStream) -> io::Result<bool> {
        // Unknown request tags close the peer on older helpers. Never probe
        // on the owner socket or infer support from a persisted ticket.
        let supported = self.ticket.connect().is_ok_and(|mut probe| {
            matches!(
                probe.call(Request::StreamStatus),
                Ok(Reply::State(s)) if s.owner == Some(self.connection)
                    && s.generation == self.ticket.generation && s.pid == self.ticket.pid
            )
        });
        if !supported {
            return Ok(false);
        }
        if !matches!(self.call(Action::StartStream)?, Reply::Ok) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.conn.finish_stream(|socket| {
            crate::server::handoff::send_fd_batch(socket, &[peer.as_raw_fd(), actor.as_raw_fd()])
        })?;
        Ok(true)
    }

    fn stream_position(&mut self, paused: bool) -> io::Result<u64> {
        match self.call(Action::StreamPosition { paused })? {
            Reply::Position(cursor) if cursor >= self.ticket.cursor => {
                self.ticket.cursor = cursor;
                Ok(cursor)
            }
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
}

impl Pump {
    fn cursor(&self) -> io::Result<u64> {
        if self.delivery == Delivery::Frozen {
            return self
                .controller
                .as_ref()
                .map(|c| c.ticket.cursor)
                .ok_or(io::ErrorKind::NotConnected.into());
        }
        let c = self
            .controller
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected)?;
        c.ticket
            .cursor
            .checked_sub((self.output.len() + queued(&self.actor)?) as u64)
            .ok_or_else(|| io::Error::other("invalid supervisor output cursor"))
    }

    fn tick(&mut self) -> io::Result<bool> {
        let c = self
            .controller
            .as_mut()
            .ok_or(io::ErrorKind::NotConnected)?;
        match self.delivery {
            Delivery::Probe => {
                self.delivery = if c.start_stream(&self.peer, &self.actor)? {
                    Delivery::Streaming
                } else {
                    Delivery::Legacy
                };
            }
            Delivery::Frozen => {
                c.stream_position(false)?;
                self.delivery = Delivery::Streaming;
            }
            _ => {}
        }
        let mut busy = false;
        let resize = self.resize.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(resize) = resize {
            if resize.nudge {
                let _ = c.resize(resize.rows.saturating_sub(1).max(1), resize.cols);
                std::thread::sleep(Duration::from_millis(30));
            }
            let result = c.resize(resize.rows, resize.cols);
            if let Some(done) = resize.done {
                let _ = done.send(result);
            } else if let Err(err) = result {
                tracing::warn!(%err, "supervisor resize failed");
            }
        }
        if self.input.is_empty() {
            let mut buf = [0; CHUNK];
            match self.peer.read(&mut buf) {
                Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                // Keep accepting terminal replies while draining final output.
                // An EPIPE here would make the actor abort its read loop.
                Ok(_) if self.input_closed => {}
                Ok(n) => self.input.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        // Publish consumption before forwarding responses. A crash must
        // not feed an already answered query into the live parser again.
        // Streaming helpers sample the actor queue before each Write.
        if self.delivery == Delivery::Legacy && self.output.is_empty() {
            c.ack = c
                .ticket
                .cursor
                .checked_sub(queued(&self.actor)? as u64)
                .ok_or(io::ErrorKind::InvalidData)?;
            let Some(bytes) = c.read()? else {
                self.host_eof = true;
                return Err(io::ErrorKind::BrokenPipe.into());
            };
            self.output = bytes;
        } else if self.delivery == Delivery::Legacy && !self.input.is_empty() {
            let ack = c
                .ticket
                .cursor
                .checked_sub((self.output.len() + queued(&self.actor)?) as u64)
                .ok_or(io::ErrorKind::InvalidData)?;
            if !matches!(c.call(Action::Acknowledge { ack })?, Reply::Ok) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
        }
        if !self.input.is_empty() {
            match c.write(&self.input) {
                Ok(None) => {
                    // Closed is a definitive rejection of input, not EOF on
                    // the output side. Never retry these bytes.
                    self.input_closed = true;
                    self.input.clear();
                }
                Ok(Some(n)) => {
                    self.input.drain(..n);
                    busy = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        if !self.output.is_empty() {
            match self.peer.write(&self.output) {
                Ok(n) => {
                    self.output.drain(..n);
                    busy = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        Ok(busy)
    }
}

pub(crate) static DIRTY: AtomicBool = AtomicBool::new(false);

struct Resize {
    rows: u16,
    cols: u16,
    nudge: bool,
    done: Option<tokio::sync::oneshot::Sender<io::Result<()>>>,
}

pub(crate) struct Link {
    wake: UnixStream,
    // Read independently of the pump lock, which can be held across RPCs.
    checkpoint: Mutex<Option<Ticket>>,
    resize: Arc<Mutex<Option<Resize>>>,
    pump: Arc<Mutex<Pump>>,
    ticket: Ticket,
    standby: Mutex<Option<Connection>>,
    owned: bool,
    stop_accepted: bool,
}

impl Link {
    fn wake(&self) {
        // A full nonblocking socket already contains a pending wakeup.
        loop {
            match (&self.wake).write(&[1]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                _ => break,
            }
        }
    }

    pub(crate) fn prepare_wait(&self) -> io::Result<()> {
        let p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        if !self.owned || p.finished {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let c = p.controller.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        c.prepare_wait()
    }

    pub(crate) fn enter_wait(&self) -> io::Result<()> {
        self.set_wait(true)
    }

    pub(crate) fn cancel_wait(&self) -> io::Result<()> {
        self.set_wait(false)
    }

    fn set_wait(&self, waiting: bool) -> io::Result<()> {
        let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        if !self.owned || p.finished {
            return Err(io::ErrorKind::NotConnected.into());
        }
        // After EnterWait has succeeded the owner connection is known to
        // support cancellation. Rollback must not need a free peer slot.
        let supported = p.waiting;
        let c = p.controller.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        if !supported {
            c.prepare_wait()?;
        }
        let action = if waiting {
            Action::EnterWait
        } else {
            Action::CancelWait
        };
        match c.call(action)? {
            Reply::Ok => {
                p.waiting = waiting;
                Ok(())
            }
            Reply::Invalid => Err(io::ErrorKind::Unsupported.into()),
            _ => Err(io::Error::other("supervisor rejected wait transition")),
        }
    }

    fn prepare(ticket: Ticket, controller: Option<Controller>) -> io::Result<(Self, RawFd)> {
        let (wake, mut signal) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        signal.set_nonblocking(true)?;
        let (actor, peer) = UnixStream::pair()?;
        peer.set_nonblocking(true)?;
        let resize = Arc::new(Mutex::new(None));
        let checkpoint = Mutex::new(controller.as_ref().map(|c| c.ticket.clone()));
        let pump = Arc::new(Mutex::new(Pump {
            delivery: Delivery::Probe,
            resize: resize.clone(),
            peer,
            actor: actor.try_clone()?,
            input: Vec::new(),
            output: Vec::new(),
            controller,
            paused: true,
            waiting: false,
            finished: false,
            host_eof: false,
            input_closed: false,
        }));
        let worker = pump.clone();
        std::thread::Builder::new()
            .name("herdr-pty-control".into())
            .spawn(move || {
                let mut idle = 1;
                let mut heartbeat = Instant::now();
                loop {
                    let mut p = worker.lock().unwrap_or_else(|e| e.into_inner());
                    if p.finished {
                        break;
                    }
                    if heartbeat.elapsed() > Duration::from_secs(5) {
                        if let Some(c) = p.controller.as_mut() {
                            if c.ticket.status(&mut c.conn).is_err() {
                                let _ = p.peer.shutdown(std::net::Shutdown::Write);
                                p.finished = true;
                                break;
                            }
                        }
                        heartbeat = Instant::now();
                    }
                    if !p.paused {
                        match p.tick() {
                            Ok(true) => idle = 0,
                            Ok(false) => idle = (idle + 1).min(25),
                            Err(e) => {
                                tracing::debug!(%e, "supervised PTY stream ended");
                                let _ = p.peer.shutdown(std::net::Shutdown::Write);
                                p.finished = true;
                                break;
                            }
                        }
                    } else {
                        idle = 25;
                    }
                    let streaming = !p.paused && p.delivery == Delivery::Streaming;
                    let input = !p.paused && p.input.is_empty();
                    let timeout = if p.paused || (streaming && input) {
                        Duration::from_secs(5)
                            .saturating_sub(heartbeat.elapsed())
                            .as_millis()
                            .max(1) as i32
                    } else {
                        idle
                    };
                    let disabled = super::poll_fd(-1, 0);
                    let mut fds = [disabled; 4];
                    fds[0] = super::poll_fd(signal.as_raw_fd(), libc::POLLIN);
                    if input {
                        fds[1] = super::poll_fd(p.peer.as_raw_fd(), libc::POLLIN);
                    }
                    if streaming {
                        fds[2] = super::poll_fd(p.actor.as_raw_fd(), libc::POLLRDHUP);
                        if let Some(socket) =
                            p.controller.as_ref().and_then(|c| c.conn.socket().ok())
                        {
                            fds[3] = super::poll_fd(socket.as_raw_fd(), 0);
                        }
                    }
                    drop(p);
                    if timeout == 0 {
                        continue;
                    }
                    // Never wait under the pump lock. A concurrent release
                    // wakes this poll and marks the controller finished.
                    let rc = unsafe { libc::poll(fds.as_mut_ptr(), 4, timeout) };
                    if rc < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    if fds[0].revents != 0 {
                        let _ = signal.read(&mut [0; 256]);
                    }
                    if rc < 0 || fds[2].revents != 0 || fds[3].revents != 0 {
                        let mut p = worker.lock().unwrap_or_else(|e| e.into_inner());
                        if !p.finished {
                            p.host_eof = fds[2].revents & libc::POLLRDHUP != 0;
                            let _ = p.peer.shutdown(std::net::Shutdown::Write);
                            p.finished = true;
                        }
                        break;
                    }
                }
            })?;
        let link = Self {
            checkpoint,
            wake,
            resize,
            pump,
            ticket,
            standby: Mutex::new(None),
            owned: false,
            stop_accepted: false,
        };
        Ok((link, actor.into_raw_fd()))
    }

    pub(crate) fn transfer(&self, target: u64) -> io::Result<()> {
        let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        if !p.paused || p.finished {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let cursor = p.cursor()?;
        // The frozen ticket records consumption. The helper may also have
        // submitted an unread suffix to the old actor.
        let frozen = p.delivery == Delivery::Frozen;
        let c = p.controller.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let action = if !frozen && cursor == c.ticket.cursor {
            Action::Transfer { target, cursor }
        } else {
            Action::TransferBuffered { target, cursor }
        };
        let reply = c.call(action);
        c.confirm_transfer(reply, target)
    }

    pub(crate) fn claim(&self) -> io::Result<()> {
        let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        if p.controller.is_some() || p.finished || !p.paused {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let controller = self.claim_controller()?;
        controller.ticket.refresh_owner();
        *self.checkpoint.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(controller.ticket.clone());
        p.controller = Some(controller);
        Ok(())
    }

    pub(crate) fn own(&mut self) {
        if let Some(c) = self
            .pump
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .controller
            .as_mut()
        {
            c.provisional = false;
        }
        self.owned = true;
        if self.ticket.callback_home.is_some() && self.bind_callbacks().is_err() {
            tracing::warn!("supervised terminal callback route unavailable");
        }
        DIRTY.store(true, Ordering::Release);
    }

    pub(crate) fn resume(&self) {
        self.pump.lock().unwrap_or_else(|e| e.into_inner()).paused = false;
        self.wake();
    }

    pub(crate) fn pause(&self) -> io::Result<()> {
        let start = Instant::now();
        loop {
            let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
            if p.finished || p.input_closed || start.elapsed() >= Duration::from_secs(2) {
                return Err(io::Error::other("supervisor could not drain input"));
            }
            if p.input.is_empty()
                && queued(&p.peer)? == 0
                && self
                    .resize
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_none()
            {
                if p.delivery == Delivery::Streaming {
                    p.controller
                        .as_mut()
                        .ok_or(io::ErrorKind::NotConnected)?
                        .stream_position(true)?;
                    p.delivery = Delivery::Frozen;
                }
                let mut checkpoint = self.checkpoint.lock().unwrap_or_else(|e| e.into_inner());
                checkpoint
                    .as_mut()
                    .ok_or(io::ErrorKind::NotConnected)?
                    .cursor = p.cursor()?;
                p.paused = true;
                self.wake();
                return Ok(());
            }
            drop(p);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn ticket(&self) -> io::Result<Ticket> {
        // Crash recovery reclaims the helper's retained floor. Only a
        // quiesced transfer needs the exact cursor published by pause().
        self.checkpoint
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or(io::ErrorKind::NotConnected.into())
    }

    // Layout never waits for socket I/O or for an outstanding control call.
    pub(crate) fn resize(
        &self,
        rows: u16,
        cols: u16,
        nudge: bool,
        done: Option<tokio::sync::oneshot::Sender<io::Result<()>>>,
    ) {
        *self.resize.lock().unwrap_or_else(|e| e.into_inner()) = Some(Resize {
            rows,
            cols,
            nudge,
            done,
        });
        self.wake();
    }

    pub(crate) fn stop_pending(&self) -> bool {
        self.stop_accepted
    }

    pub(crate) fn pool_exit_confirmed(&self) -> bool {
        // The actor also reports EOF when a control exchange fails. Only
        // the host's own EOF or a vanished child proves the PTY is gone.
        let p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        // The actor may observe the helper's half-close before poll wakes.
        let mut fd = super::poll_fd(p.actor.as_raw_fd(), libc::POLLRDHUP);
        let half_closed = !p.finished
            && p.delivery == Delivery::Streaming
            && unsafe { libc::poll(&mut fd, 1, 0) } > 0
            && fd.revents & libc::POLLRDHUP != 0;
        !self.stop_accepted
            && (p.host_eof || half_closed || !crate::platform::process_exists(self.ticket.pid))
    }

    pub(crate) fn stop(&mut self) -> io::Result<()> {
        let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        if !self.owned || p.waiting {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let controller = p.controller.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let path = controller.ticket.path()?;
        let pid = controller.ticket.pid;
        if !self.stop_accepted {
            controller.stop()?;
            self.stop_accepted = true;
        }
        // The ACK precedes subreaper cleanup. On timeout keep the controller
        // and retry the observation without sending a second Stop.
        p.paused = true;
        let deadline = Instant::now() + Duration::from_secs(2);
        while crate::platform::process_exists(pid) || path.try_exists()? {
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(p);
        DIRTY.store(true, Ordering::Release);
        self.release();
        Ok(())
    }

    pub(crate) fn release(&mut self) {
        self.owned = false;
        let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        p.finished = true;
        self.checkpoint
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        p.controller.take();
        self.wake();
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if self.owned {
            DIRTY.store(true, Ordering::Release);
            if !std::thread::panicking() {
                let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
                if !p.waiting && !self.stop_accepted {
                    if let Some(c) = p.controller.as_mut() {
                        if let Err(error) = c.stop() {
                            tracing::warn!(%error, "supervisor stop not acknowledged");
                        }
                    }
                }
            }
        }
        self.release();
    }
}

impl Controller {
    pub(crate) fn recover(
        ticket: Ticket,
        state: &mut crate::handoff_runtime::HandoffRuntimeState,
    ) -> io::Result<Self> {
        let status = ticket.inspect()?;
        if status.generation != ticket.generation
            || status.pid != state.child_pid
            || status.exit.is_some()
        {
            return Err(io::Error::other("supervised pane unavailable"));
        }
        let mut c = Self::reconnect(ticket)?;
        c.provisional = true;
        c.ticket.refresh_owner();
        state.rows = status.rows;
        state.cols = status.cols;
        Ok(c)
    }

    pub(crate) fn restore_history(
        &mut self,
        state: &mut crate::handoff_runtime::HandoffRuntimeState,
    ) -> io::Result<()> {
        // Even empty, intact history is Some. A gap is reported separately
        // by the server so replay cannot scroll the warning out of view.
        state.initial_history_ansi = match self.call(Action::History)? {
            Reply::Output { bytes, .. } => Some(String::from_utf8_lossy(&bytes).into_owned()),
            Reply::HistoryTruncated => {
                tracing::warn!(
                    pid = self.ticket.pid,
                    "terminal history truncated during handoff"
                );
                None
            }
            _ => return Err(io::Error::other("supervisor history unavailable")),
        };
        Ok(())
    }
}

// Import constructs the actor synchronously on the server thread. Associate
// the new socket with its controller by descriptor, never by remapped pane id.
thread_local! {
    static IMPORTS: std::cell::RefCell<std::collections::HashMap<RawFd, Link>> = std::cell::RefCell::default();
}

pub(crate) fn stage(ticket: Ticket, controller: Option<Controller>) -> io::Result<RawFd> {
    let (link, fd) = Link::prepare(ticket, controller)?;
    IMPORTS.with_borrow_mut(|imports| imports.insert(fd, link));
    Ok(fd)
}

pub(crate) fn take(fd: RawFd) -> Option<Link> {
    IMPORTS.with_borrow_mut(|imports| imports.remove(&fd))
}

pub(crate) fn discard_stage(fd: RawFd) {
    if let Some(link) = take(fd) {
        drop(link);
        // A staged descriptor has not yet been handed to an actor.
        drop(unsafe { UnixStream::from_raw_fd(fd) });
    }
}
