//! One independent session per supervised PTY. Only the control loop touches
//! the master. The separate callback listener handles local API requests and never
//! receives the master. Keep it out of the live-handoff FD list.
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use portable_pty::CommandBuilder;

// The optional server-side launcher and connection are consumed by runtime reattach.
#[allow(dead_code)]
pub(crate) mod control;
pub(crate) mod runtime;
mod stream;
mod tail;
use control::{Action, Instance, Reply, Request, Status, CHUNK, FRAME, WINDOW};

const MAX_PEERS: usize = 8;
const LEASE: Duration = Duration::from_secs(30);
const DETACHED: Duration = Duration::from_secs(24 * 3600);
const EXIT_GRACE: Duration = Duration::from_secs(5);

struct Socket<'a> {
    path: &'a Path,
    identity: (u64, u64),
}

impl Drop for Socket<'_> {
    fn drop(&mut self) {
        if fs::symlink_metadata(self.path).is_ok_and(|m| (m.dev(), m.ino()) == self.identity) {
            let _ = fs::remove_file(self.path);
        }
    }
}

// This process has no other children. Reap adopted grandchildren as well, including
// jobs that entered a new process group or session. Only signal direct, unreaped
// children: their PIDs cannot be recycled between enumeration and kill.
struct Subreaper;

impl Drop for Subreaper {
    fn drop(&mut self) {
        loop {
            let pid = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
            if pid > 0 {
                continue;
            }
            if pid < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            let Ok(children) = fs::read_to_string("/proc/thread-self/children") else {
                break;
            };
            for child in children
                .split_whitespace()
                .filter_map(|s| s.parse::<i32>().ok())
            {
                if child > 0 {
                    unsafe { libc::kill(child, libc::SIGKILL) };
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

pub(crate) fn run(path: &Path, pane: bool) -> io::Result<()> {
    let control_path = path;
    let (_directory, anchored) = control::private_socket(path)?;
    let path = anchored.as_path();
    let launch = if pane {
        runtime::pane_launch(path)?
    } else {
        control::bootstrap()?
    };
    if launch.rows == 0 || launch.cols == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Leave the server's session before opening the PTY. waitpid and the
    // direct-child enumeration below require the same PID namespace.
    let proc_pid = fs::read_link("/proc/self")?;
    if proc_pid.to_str().and_then(|pid| pid.parse::<u32>().ok()) != Some(std::process::id()) {
        return Err(io::Error::other("supervisor requires a matching procfs"));
    }
    // A parent with SIGCHLD ignored would allow automatic child reaping.
    if unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) } == libc::SIG_ERR {
        return Err(io::Error::last_os_error());
    }
    if (!pane && unsafe { libc::setsid() } == -1)
        || unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } == -1
    {
        return Err(io::Error::last_os_error());
    }
    fs::read_to_string("/proc/thread-self/children")?;
    let shutdown = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        signal_hook::flag::register(signal, shutdown.clone())?;
    }
    let listener = UnixListener::bind(path)?;
    let meta = fs::symlink_metadata(path)?;
    let _socket = Socket {
        path,
        identity: (meta.dev(), meta.ino()),
    };
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let mut cmd =
        CommandBuilder::from_argv(launch.argv.into_iter().map(OsString::from_vec).collect());
    cmd.env_clear();
    for (key, value) in launch.env {
        cmd.env(key, value);
    }
    if let Some(cwd) = launch.cwd {
        cmd.cwd(OsString::from_vec(cwd));
    }

    // Publish the authenticated launch record after binding but before
    // spawning. Recovery can revoke a pending launch by unlinking it.
    let _registration = if pane {
        let record = path.with_extension("launch");
        fs::rename(path.with_extension("pending"), &record)?;
        Some(runtime::Bootstrap(record))
    } else {
        None
    };
    let _owner = pane.then(|| runtime::OwnerRecord(path.with_extension("owner"), launch.instance));
    let callbacks = if pane {
        crate::integration::callback::Host::start(&mut cmd, launch.instance, control_path)?
    } else {
        Default::default()
    };
    let _reaper = Subreaper;
    let spawned = crate::pty::backend::spawn_with_portable_pty(launch.rows, launch.cols, cmd)?;
    let master = File::from(spawned.master_fd);
    crate::pty::fd::set_nonblocking(master.as_raw_fd())?;
    let pid = spawned.child.process_id().ok_or(io::ErrorKind::NotFound)?;
    let mut session = Session {
        callbacks,
        master,
        state: Status {
            connection: 0,
            owner: None,
            generation: 0,
            pid,
            rows: launch.rows,
            cols: launch.cols,
            retained: 0,
            end: 0,
            written: 0,
            exit: None,
        },
        output: VecDeque::new(),
        stream: None,
        history: VecDeque::new(),
        waiting: false,
        truncated: false,
        boundary: tail::Boundary::default(),
        masking: None,
        cursor: 0,
        eof: false,
        detached: Instant::now(),
        stopping: None,
    };
    session.serve(listener, launch.instance, &shutdown)
}

struct Session {
    callbacks: crate::integration::callback::Host,
    master: File,
    state: Status,
    output: VecDeque<u8>,
    stream: Option<stream::Stream>,
    history: VecDeque<u8>,
    waiting: bool,
    truncated: bool,
    boundary: tail::Boundary,
    masking: Option<tail::Boundary>,
    cursor: u64,
    eof: bool,
    detached: Instant,
    stopping: Option<(u64, Instant)>,
}

impl Session {
    fn draining(&self) -> bool {
        self.waiting && self.state.owner.is_none()
    }

    fn acquire(&mut self, id: u64, cursor: u64) -> Reply {
        if !(self.state.retained..=self.state.end).contains(&cursor) {
            return Reply::Invalid;
        }
        if self.truncated && self.waiting {
            let mut boundary = std::mem::take(&mut self.boundary);
            let (first, second) = self.output.as_mut_slices();
            if boundary.mask(first) || boundary.mask(second) {
                self.masking = None;
            } else if self.masking.is_none() {
                self.masking = Some(boundary);
            }
        }
        self.waiting = false;
        self.stream = None;
        self.callbacks.clear();
        self.state.generation += 1;
        self.state.owner = Some(id);
        self.cursor = cursor;
        Reply::State(self.state.clone())
    }

    fn handle(&mut self, id: u64, request: Request, peers: &[Peer]) -> Reply {
        self.state.connection = id;
        match request {
            Request::WaitStatus if self.eof || self.stopping.is_some() => Reply::Closed,
            Request::Status | Request::WaitStatus | Request::StreamStatus => {
                Reply::State(self.state.clone())
            }
            Request::ClaimRetained { expected } | Request::Claim { expected, .. } => {
                if expected != self.state.generation {
                    Reply::Stale
                } else if self.state.owner.is_some() {
                    Reply::Busy
                } else if let Request::Claim { cursor, .. } = request {
                    self.acquire(id, cursor)
                } else {
                    self.acquire(id, self.state.retained)
                }
            }
            Request::Control { generation, action } => {
                if self.state.owner != Some(id) || self.state.generation != generation {
                    return Reply::Stale;
                }
                match action {
                    Action::StartStream if self.stream.is_none() => Reply::Ok,
                    Action::StartStream => Reply::Invalid,
                    Action::StreamPosition { paused } => match self.stream_ack() {
                        Ok(ack) => {
                            if let Some(stream) = &mut self.stream {
                                stream.paused = paused;
                            }
                            Reply::Position(ack)
                        }
                        Err(_) => Reply::Invalid,
                    },
                    Action::Read { .. } | Action::Acknowledge { .. } if self.stream.is_some() => {
                        Reply::Invalid
                    }
                    // Publish consumption before submitting terminal responses.
                    Action::Write { .. } if self.stream.is_some() && self.stream_ack().is_err() => {
                        Reply::Invalid
                    }
                    Action::BindCallbacks { home, socket } => {
                        if self.state.exit.is_none()
                            && self.callbacks.bind(self.state.generation, &home, socket)
                        {
                            Reply::Ok
                        } else {
                            Reply::Invalid
                        }
                    }
                    Action::EnterWait if self.eof || self.state.exit.is_some() => Reply::Closed,
                    Action::EnterWait | Action::CancelWait => {
                        // Keep normal ACK and rollback semantics until disconnect.
                        self.waiting = matches!(action, Action::EnterWait);
                        Reply::Ok
                    }
                    Action::Read { ack } => self.read(ack),
                    Action::Write { offset, bytes } => self.write(offset, &bytes),
                    Action::Resize { rows, cols } => self.resize(rows, cols),
                    Action::Transfer { cursor, .. } if cursor != self.cursor => Reply::Invalid,
                    Action::Transfer { target, cursor }
                    | Action::TransferBuffered { target, cursor } => {
                        let ready = peers
                            .iter()
                            .any(|p| p.id == target && p.authenticated && p.last.elapsed() < LEASE);
                        if cursor > self.cursor || !ready {
                            return Reply::Invalid;
                        }
                        self.acquire(target, cursor)
                    }
                    Action::Acknowledge { ack } => {
                        if self.acknowledge(ack) {
                            Reply::Ok
                        } else {
                            Reply::Invalid
                        }
                    }
                    Action::History if self.truncated => Reply::HistoryTruncated,
                    Action::History => Reply::Output {
                        offset: self.state.retained - self.history.len() as u64,
                        bytes: self.history.iter().copied().collect(),
                    },
                    Action::Stop => {
                        self.stopping = Some((id, Instant::now()));
                        Reply::Ok
                    }
                }
            }
        }
    }

    fn acknowledge(&mut self, ack: u64) -> bool {
        if !(self.state.retained..=self.cursor).contains(&ack) {
            return false;
        }
        let count = (ack - self.state.retained) as usize;
        if count > 0 {
            self.truncated = false;
            let (front, back) = self.output.as_slices();
            self.boundary.observe(&front[..count.min(front.len())]);
            self.boundary
                .observe(&back[..count.saturating_sub(front.len())]);
            self.history.extend(self.output.drain(..count));
            self.history
                .drain(..self.history.len().saturating_sub(CHUNK));
            self.state.retained = ack;
        }
        true
    }

    fn read(&mut self, ack: u64) -> Reply {
        if !self.acknowledge(ack) {
            return Reply::Invalid;
        }
        let offset = self.cursor;
        let start = (offset - ack) as usize;
        let end = (start + CHUNK).min(self.output.len());
        let bytes = self.output.range(start..end).copied().collect::<Vec<_>>();
        self.cursor += bytes.len() as u64;
        if bytes.is_empty() && self.eof {
            return Reply::Closed;
        }
        Reply::Output { offset, bytes }
    }

    fn write(&mut self, offset: u64, bytes: &[u8]) -> Reply {
        if offset != self.state.written {
            return Reply::Stale;
        }
        if bytes.is_empty() || bytes.len() > CHUNK {
            return Reply::Invalid;
        }
        if self.eof || self.state.exit.is_some() {
            return Reply::Closed;
        }
        match self.master.write(bytes) {
            Ok(0) => Reply::Closed,
            Ok(n) => {
                self.state.written += n as u64;
                Reply::Written(self.state.written)
            }
            Err(e) if retryable(&e) => Reply::Blocked,
            Err(_) => Reply::Closed,
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) -> Reply {
        if rows == 0 || cols == 0 {
            return Reply::Invalid;
        }
        let size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        if self.state.exit.is_some()
            || unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) } < 0
        {
            return Reply::Closed;
        }
        self.state.rows = rows;
        self.state.cols = cols;
        Reply::Ok
    }

    fn pump(&mut self) -> io::Result<()> {
        let mut buf = [0; CHUNK];
        let limit = if self.draining() {
            CHUNK
        } else {
            CHUNK.min(WINDOW - self.output.len())
        };
        match self.master.read(&mut buf[..limit]) {
            Ok(0) => self.eof = true,
            Ok(n) => {
                if let Some(boundary) = &mut self.masking {
                    if boundary.mask(&mut buf[..n]) {
                        self.masking = None;
                    }
                }
                let lost = (self.output.len() + n).saturating_sub(WINDOW);
                if lost > 0 {
                    for byte in self.output.drain(..lost) {
                        self.boundary.advance(byte);
                    }
                    self.state.retained += lost as u64;
                    self.history.clear();
                    self.truncated = true;
                }
                self.output.extend(&buf[..n]);
                self.state.end += n as u64;
            }
            Err(e) if e.raw_os_error() == Some(libc::EIO) => self.eof = true,
            Err(e) if retryable(&e) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }

    fn reap(&mut self) -> io::Result<()> {
        loop {
            let mut status = 0;
            let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
            if pid < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::ECHILD) || retryable(&err) {
                    return Ok(());
                }
                return Err(err);
            }
            if pid == 0 {
                return Ok(());
            }
            if pid as u32 == self.state.pid && self.state.exit.is_none() {
                self.state.exit = Some(if libc::WIFSIGNALED(status) {
                    let signal = libc::WTERMSIG(status);
                    (128 + signal as u32, Some(signal.to_string()))
                } else {
                    (libc::WEXITSTATUS(status) as u32, None)
                });
            }
        }
    }

    fn serve(
        &mut self,
        listener: UnixListener,
        instance: Instance,
        shutdown: &AtomicBool,
    ) -> io::Result<()> {
        let mut peers = Vec::<Peer>::new();
        let mut next = 1;
        let mut exited = None;
        while !shutdown.load(Ordering::Relaxed) {
            self.reap()?;
            if self.state.exit.is_some() {
                // Give a slow actor time to drain the bounded exit backlog.
                // Descendants producing fresh output must not extend the
                // grace period indefinitely. At PTY EOF the end is final.
                let (since, previous, limit) =
                    exited.get_or_insert_with(|| (Instant::now(), self.cursor, self.state.end));
                if self.stream.is_some()
                    && self.cursor > *previous
                    && (self.eof || *previous < *limit)
                {
                    *since = Instant::now();
                }
                *previous = self.cursor;
                if since.elapsed() >= EXIT_GRACE {
                    break;
                }
            }
            if self.state.owner.is_none() && !self.waiting {
                let limit = if self.state.generation == 0 {
                    LEASE
                } else {
                    DETACHED
                };
                if self.detached.elapsed() >= limit {
                    break;
                }
            }
            if let Some((id, since)) = self.stopping {
                if since.elapsed() >= Duration::from_secs(1)
                    || !peers.iter().any(|p| p.id == id && !p.tx.is_empty())
                {
                    break;
                }
            }

            // Only explicit detached wait may evict unacknowledged output. Continue to
            // service control sockets, even when the slave or a client is blocked.
            if self.flush_stream().is_err() {
                // A broken output channel revokes only this controller.
                if let Some(id) = self.state.owner.take() {
                    peers.retain(|peer| peer.id != id);
                    self.callbacks.clear();
                    self.detached = Instant::now();
                }
                self.stream = None;
            }
            let mut fds = [poll_fd(-1, 0); MAX_PEERS + 3];
            fds[0] = poll_fd(listener.as_raw_fd(), libc::POLLIN);
            if !self.eof && (self.draining() || self.output.len() < WINDOW) {
                fds[1] = poll_fd(self.master.as_raw_fd(), libc::POLLIN);
            }
            for (slot, peer) in fds[2..].iter_mut().zip(&peers) {
                let event = if peer.tx.is_empty() {
                    libc::POLLIN
                } else {
                    libc::POLLOUT
                };
                *slot = poll_fd(peer.socket.as_raw_fd(), event);
            }
            if let Some(fd) = self.stream_writable() {
                fds[2 + peers.len()] = poll_fd(fd, libc::POLLOUT);
            }
            let count = (3 + peers.len()) as libc::nfds_t;
            if unsafe { libc::poll(fds.as_mut_ptr(), count, 250) } < 0 {
                let err = io::Error::last_os_error();
                if retryable(&err) {
                    continue;
                }
                return Err(err);
            }
            if fds[1].revents != 0 {
                self.pump()?;
            }
            for i in (0..peers.len()).rev() {
                let events = fds[i + 2].revents;
                if events == 0 && peers[i].last.elapsed() < LEASE {
                    continue;
                }
                let mut peer = peers.swap_remove(i);
                let alive = peer.last.elapsed() < LEASE
                    && events & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) == 0
                    && self.stopping.is_none_or(|(id, _)| id == peer.id)
                    && peer.service(self, &peers, instance).is_ok();
                if alive {
                    peers.push(peer);
                } else if self.state.owner == Some(peer.id) {
                    // The helper still holds both socket ends after a server
                    // crash. Sample consumption before dropping them. A
                    // frozen handoff must retain its exact checkpoint.
                    if self.stream.as_ref().is_some_and(|stream| !stream.paused) {
                        let _ = self.stream_ack();
                    }
                    self.stream = None;
                    self.callbacks.clear();
                    self.state.owner = None;
                    self.detached = Instant::now();
                }
            }
            if fds[0].revents == 0 {
                continue;
            }
            let Ok((socket, _)) = listener.accept() else {
                continue;
            };
            if peers.len() < MAX_PEERS
                && control::check_peer(&socket).is_ok()
                && socket.set_nonblocking(true).is_ok()
            {
                peers.push(Peer::new(next, socket));
                next += 1;
            }
        }
        Ok(())
    }
}

fn poll_fd(fd: RawFd, events: i16) -> libc::pollfd {
    libc::pollfd {
        fd,
        events,
        revents: 0,
    }
}

fn retryable(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

struct Peer {
    id: u64,
    socket: UnixStream,
    last: Instant,
    authenticated: bool,
    stream_generation: Option<u64>,
    want: usize,
    rx: Vec<u8>,
    tx: Vec<u8>,
}

impl Peer {
    fn new(id: u64, socket: UnixStream) -> Self {
        Self {
            id,
            socket,
            last: Instant::now(),
            authenticated: false,
            stream_generation: None,
            want: 4,
            rx: Vec::new(),
            tx: Vec::new(),
        }
    }

    // Never block all panes on a slow reader, partial request or oversized length.
    // Limit to one outstanding request and one response per connection.
    fn service(
        &mut self,
        session: &mut Session,
        peers: &[Peer],
        instance: Instance,
    ) -> io::Result<()> {
        if self.tx.is_empty() && self.stream_generation.is_some() {
            if session.state.owner != Some(self.id)
                || self.stream_generation != Some(session.state.generation)
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            match stream::Stream::receive(&self.socket) {
                Ok(stream) => session.stream = Some(stream),
                Err(e) if retryable(&e) => return Ok(()),
                Err(e) => return Err(e),
            }
            self.stream_generation = None;
            self.tx = control::packet::<FRAME>(Reply::Ok)?;
        } else if self.tx.is_empty() {
            let mut buf = [0; FRAME + 4];
            match self.socket.read(&mut buf[..self.want - self.rx.len()]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => self.rx.extend_from_slice(&buf[..n]),
                Err(e) if retryable(&e) => return Ok(()),
                Err(e) => return Err(e),
            }
            if self.rx.len() < self.want {
                return Ok(());
            }
            if self.want == 4 {
                let mut header = [0; 4];
                header.copy_from_slice(&self.rx);
                let len = u32::from_be_bytes(header) as usize;
                if len == 0 || len > FRAME {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.want += len;
                return Ok(());
            }
            self.want = 4;
            let (key, request): (Instance, Request) = control::decode::<FRAME, _>(&self.rx[4..])?;
            if key != instance {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.rx.clear();
            self.authenticated = true;
            self.last = Instant::now();
            let offer = matches!(
                request,
                Request::Control {
                    action: Action::StartStream,
                    ..
                }
            );
            let reply = session.handle(self.id, request, peers);
            if offer && matches!(reply, Reply::Ok) {
                self.stream_generation = Some(session.state.generation);
            }
            self.tx = control::packet::<FRAME>(reply)?;
        }
        match self.socket.write(&self.tx) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                self.tx.drain(..n);
            }
            Err(e) if retryable(&e) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
}
