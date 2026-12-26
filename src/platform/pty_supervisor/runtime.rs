//! Server side of the private supervisor protocol. No credentials in session
//! JSON, logs, environment or argv. Each API socket has its own recovery file.
use super::control::{self, Action, Connection, Instance, Reply, Request, Status, CHUNK};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, IntoRawFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) fn enabled() -> bool {
    std::env::var_os("HERDR_PTY_SUPERVISOR").as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn directory() -> io::Result<PathBuf> {
    let mut path = std::path::absolute(crate::api::socket_path())?.into_os_string();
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

pub(crate) fn load() -> io::Result<Option<Vec<u8>>> {
    let path = directory()?.join("session");
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    {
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

pub(crate) fn save(bytes: Option<&[u8]>) -> io::Result<()> {
    let dir = directory()?;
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
        .and_then(|()| fs::rename(&temp, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(temp);
        })
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Ticket {
    name: String,
    instance: Instance,
    pub(crate) pid: u32,
    pub(crate) cursor: u64,
    pub(crate) generation: u64,
}

impl Ticket {
    fn path(&self) -> io::Result<PathBuf> {
        if self.name.len() != 32 || !self.name.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(directory()?.join(&self.name))
    }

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
    written: u64,
    ack: u64,
}

impl Controller {
    pub(crate) fn launch(
        argv: &[String],
        rows: u16,
        cols: u16,
        start_helper: impl FnOnce(&[String]) -> io::Result<crate::pane::PaneRuntime>,
    ) -> io::Result<Self> {
        let name = nonce()?;
        let instance = nonce()?.to_ne_bytes();
        let path = directory()?.join(format!("{name:032x}"));
        let bootstrap = path.with_extension("start");
        let args = [
            std::env::current_exe()?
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
        let ticket = Ticket {
            name: format!("{name:032x}"),
            instance,
            pid: state.pid,
            cursor: 0,
            generation: 0,
        };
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
        match conn.call(Request::Claim {
            expected: state.generation,
            cursor,
        })? {
            Reply::State(s) if s.owner == Some(state.connection) && s.pid == ticket.pid => {
                ticket.generation = s.generation;
                Ok(Self {
                    conn,
                    ticket,
                    written: s.written,
                    ack: cursor,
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

    fn read(&mut self) -> io::Result<Vec<u8>> {
        match self.call(Action::Read { ack: self.ack })? {
            Reply::Output { offset, bytes } if offset == self.ticket.cursor => {
                self.ticket.cursor += bytes.len() as u64;
                Ok(bytes)
            }
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let offset = self.written;
        let len = buf.len().min(CHUNK);
        match self.call(Action::Write {
            offset,
            bytes: buf[..len].to_vec(),
        })? {
            Reply::Written(end) if end > offset && end - offset <= len as u64 => {
                self.written = end;
                Ok((end - offset) as usize)
            }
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

    fn stop(&mut self) {
        if !matches!(self.call(Action::Stop), Ok(Reply::Ok)) {
            tracing::warn!(pid = self.ticket.pid, "supervisor stop not acknowledged");
        }
    }
}

pub(crate) const ENTRY: &str = "--internal-pty-pane-v1";

struct Bootstrap(PathBuf);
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
    peer: UnixStream,
    actor: UnixStream,
    input: Vec<u8>,
    output: Vec<u8>,
    controller: Option<Controller>,
    paused: bool,
    finished: bool,
    resize: Arc<Mutex<Option<Resize>>>,
}

fn queued(stream: &UnixStream) -> io::Result<usize> {
    let mut n: libc::c_int = 0;
    if unsafe { libc::ioctl(stream.as_raw_fd(), libc::FIONREAD, &mut n) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n as usize)
}

impl Pump {
    fn cursor(&self) -> io::Result<u64> {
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
                Ok(n) => self.input.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        // Publish consumption before forwarding responses. A crash must
        // not feed an already answered query into the live parser again.
        if self.output.is_empty() {
            c.ack = c
                .ticket
                .cursor
                .checked_sub(queued(&self.actor)? as u64)
                .ok_or(io::ErrorKind::InvalidData)?;
            self.output = c.read()?;
        } else if !self.input.is_empty() {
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
                Ok(n) => {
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
    resize: Arc<Mutex<Option<Resize>>>,
    pump: Arc<Mutex<Pump>>,
    ticket: Ticket,
    standby: Mutex<Option<Connection>>,
    owned: bool,
}

impl Link {
    fn prepare(ticket: Ticket, controller: Option<Controller>) -> io::Result<(Self, RawFd)> {
        let (actor, peer) = UnixStream::pair()?;
        peer.set_nonblocking(true)?;
        let resize = Arc::new(Mutex::new(None));
        let pump = Arc::new(Mutex::new(Pump {
            resize: resize.clone(),
            peer,
            actor: actor.try_clone()?,
            input: Vec::new(),
            output: Vec::new(),
            controller,
            paused: true,
            finished: false,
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
                                let _ = p.peer.shutdown(std::net::Shutdown::Both);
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
                                let _ = p.peer.shutdown(std::net::Shutdown::Both);
                                p.finished = true;
                                break;
                            }
                        }
                    } else {
                        idle = 25;
                    }
                    drop(p);
                    if idle != 0 {
                        std::thread::sleep(Duration::from_millis(idle));
                    }
                }
            })?;
        let link = Self {
            resize,
            pump,
            ticket,
            standby: Mutex::new(None),
            owned: false,
        };
        Ok((link, actor.into_raw_fd()))
    }

    // The replacement authenticates a second connection but cannot read or
    // write until the source commits and the helper advances the generation.
    pub(crate) fn standby(&self) -> io::Result<(u32, u64)> {
        let mut conn = Connection::connect(&self.ticket.path()?, self.ticket.instance)?;
        let status = self.ticket.status(&mut conn)?;
        if status.generation != self.ticket.generation || status.owner.is_none() {
            return Err(io::Error::other("supervisor source changed during prepare"));
        }
        *self.standby.lock().unwrap_or_else(|e| e.into_inner()) = Some(conn);
        Ok((status.pid, status.connection))
    }

    pub(crate) fn transfer(&self, target: u64) -> io::Result<()> {
        let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        let cursor = p.cursor()?;
        let c = p.controller.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let action = if cursor == c.ticket.cursor {
            Action::Transfer { target, cursor }
        } else {
            Action::TransferBuffered { target, cursor }
        };
        match c.call(action) {
            Ok(Reply::State(s)) if s.owner == Some(target) => Ok(()),
            _ if c.ticket.inspect()?.owner == Some(target) => Ok(()),
            _ => Err(io::Error::other("supervisor did not confirm transfer")),
        }
    }

    pub(crate) fn claim(&self) -> io::Result<()> {
        let mut conn = self
            .standby
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or(io::ErrorKind::NotConnected)?;
        let start = Instant::now();
        let mut ticket = self.ticket.clone();
        let controller = loop {
            let s = ticket.status(&mut conn)?;
            if s.owner == Some(s.connection) && s.generation == ticket.generation + 1 {
                ticket.generation = s.generation;
                break Controller {
                    conn,
                    written: s.written,
                    ack: ticket.cursor,
                    ticket,
                };
            }
            // Source died after writing commit but before promoting this peer.
            if s.owner.is_none() && s.generation == ticket.generation {
                break Controller::acquire(ticket, conn, s)?;
            }
            if s.generation != ticket.generation || start.elapsed() >= Duration::from_secs(5) {
                return Err(io::Error::other("supervisor did not grant ownership"));
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        self.pump
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .controller = Some(controller);
        Ok(())
    }

    pub(crate) fn own(&mut self) {
        self.owned = true;
        DIRTY.store(true, Ordering::Release);
    }

    pub(crate) fn resume(&self) {
        self.pump.lock().unwrap_or_else(|e| e.into_inner()).paused = false;
    }

    pub(crate) fn pause(&self) -> io::Result<()> {
        let start = Instant::now();
        loop {
            let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
            if p.finished || start.elapsed() >= Duration::from_secs(2) {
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
                p.paused = true;
                return Ok(());
            }
            drop(p);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn ticket(&self) -> io::Result<Ticket> {
        let p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        let mut ticket = p
            .controller
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected)?
            .ticket
            .clone();
        ticket.cursor = p.cursor()?;
        Ok(ticket)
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
    }

    pub(crate) fn release(&mut self) {
        self.owned = false;
        let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        p.finished = true;
        p.controller.take();
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if self.owned {
            DIRTY.store(true, Ordering::Release);
            if !std::thread::panicking() {
                let mut p = self.pump.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(c) = p.controller.as_mut() {
                    c.stop();
                }
            }
        }
        self.release();
    }
}

impl Controller {
    pub(crate) fn recover(
        mut ticket: Ticket,
        state: &mut crate::handoff_runtime::HandoffRuntimeState,
    ) -> io::Result<Self> {
        let status = ticket.inspect()?;
        if status.pid != state.child_pid || status.exit.is_some() {
            return Err(io::Error::other("supervised pane unavailable"));
        }
        ticket.generation = status.generation;
        let mut c = Self::reconnect(ticket)?;
        let Reply::Output { bytes, .. } = c.call(Action::History)? else {
            return Err(io::Error::other("supervisor history unavailable"));
        };
        state.initial_history_ansi = Some(String::from_utf8_lossy(&bytes).into_owned());
        state.rows = status.rows;
        state.cols = status.cols;
        Ok(c)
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
