//! One independent Windows user process owns the ConPTY, its pipes and job.
//! Neither the control pipe nor a replacement server owns a console handle.
use super::windows;
use control::{Action, Instance, Launch, Reply, Request, Status, CHUNK, FRAME, WINDOW};
use portable_pty::{MasterPty, PtySize};
use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[path = "windows_supervisor/control.rs"]
pub(crate) mod control;
#[path = "windows_supervisor/image.rs"]
mod image;
pub(crate) use image::require_bundle;
#[path = "windows_supervisor/runtime.rs"]
pub(crate) mod runtime;
#[path = "pty_supervisor/tail.rs"]
mod tail;

use interprocess::os::windows::security_descriptor::AsSecurityDescriptorExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE},
    Security::SECURITY_ATTRIBUTES,
    Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
    System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_REJECT_REMOTE_CLIENTS,
    },
};

fn listen(name: &str, first: bool) -> io::Result<File> {
    let name = widestring::U16CString::from_str(control::path(name)?).map_err(io::Error::other)?;
    let descriptor = windows::supervisor_descriptor(false)?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 0,
    };
    descriptor.write_to_security_attributes(&mut attributes);
    let flags = if first {
        FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        0
    };
    // SAFETY: name and descriptor outlive the synchronous call, no inheritance.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | flags,
            PIPE_REJECT_REMOTE_CLIENTS,
            10,
            FRAME as u32 + 4,
            if first {
                control::BOOT as u32 + 4
            } else {
                FRAME as u32 + 4
            },
            100,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn accept(pipe: &File) -> io::Result<u32> {
    let handle = pipe.as_raw_handle();
    if unsafe { ConnectNamedPipe(handle, null_mut()) } == 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32) {
            return Err(err);
        }
    }
    let mut pid = 0;
    if unsafe { GetNamedPipeClientProcessId(handle, &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pid)
}

struct Session {
    callbacks: crate::integration::callback::Host,
    state: Status,
    peers: HashSet<u64>,
    output: VecDeque<u8>,
    history: VecDeque<u8>,
    boundary: tail::Boundary,
    masking: Option<tail::Boundary>,
    truncated: bool,
    cursor: u64,
    waiting: bool,
    live_wait: bool,
    stopping: bool,
    delivered: u64,
    input: mpsc::SyncSender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
}

type Shared = Arc<(Mutex<Session>, Condvar)>;

fn size(rows: u16, cols: u16) -> io::Result<PtySize> {
    if rows == 0 || cols == 0 || rows > i16::MAX as u16 || cols > i16::MAX as u16 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })
}

impl Session {
    fn acquire(&mut self, peer: u64, cursor: u64) -> Reply {
        if !(self.state.retained..=self.state.end).contains(&cursor) || self.state.exit.is_some() {
            return Reply::Rejected;
        }
        if self.truncated && self.waiting && self.masking.is_none() {
            let mut boundary = std::mem::take(&mut self.boundary);
            let (a, b) = self.output.as_mut_slices();
            if !boundary.mask(a) && !boundary.mask(b) {
                self.masking = Some(boundary);
            }
        }
        self.state.owner = Some(peer);
        self.callbacks.clear();
        self.state.generation += 1;
        self.cursor = cursor;
        self.waiting = false;
        self.live_wait = false;
        Reply::State(self.state.clone())
    }

    fn output(&mut self, bytes: &mut [u8]) {
        if self.masking.as_mut().is_some_and(|b| b.mask(bytes)) {
            self.masking = None;
        }
        let discard = (self.output.len() + bytes.len()).saturating_sub(WINDOW);
        if discard > 0 {
            self.history.clear();
            self.truncated = true;
            for byte in self.output.drain(..discard) {
                self.boundary.advance(byte);
            }
            self.state.retained += discard as u64;
        }
        self.output.extend(bytes.iter().copied());
        self.state.end += bytes.len() as u64;
    }

    fn acknowledge(&mut self, ack: u64) -> bool {
        if !(self.state.retained..=self.cursor).contains(&ack) {
            return false;
        }
        if ack > self.state.retained {
            let n = (ack - self.state.retained) as usize;
            let (first, second) = self.output.as_slices();
            self.boundary.observe(&first[..first.len().min(n)]);
            self.boundary
                .observe(&second[..n.saturating_sub(first.len())]);
            self.history.extend(self.output.drain(..n));
            self.history
                .drain(..self.history.len().saturating_sub(CHUNK));
            self.state.retained = ack;
            self.truncated = false;
        }
        true
    }

    fn read(&mut self, ack: u64, limit: u16) -> Reply {
        if limit == 0 || !self.acknowledge(ack) {
            return Reply::Rejected;
        }
        let offset = self.cursor;
        let bytes: Vec<_> = self
            .output
            .range((offset - ack) as usize..)
            .take(CHUNK.min(limit as usize))
            .copied()
            .collect();
        self.cursor += bytes.len() as u64;
        if bytes.is_empty() && self.state.exit.is_some() {
            return Reply::Closed;
        }
        Reply::Output(offset, bytes)
    }

    fn handle(&mut self, peer: u64, request: Request) -> Reply {
        if self.stopping
            || (self.state.exit.is_some()
                && matches!(
                    request,
                    Request::Control(_, Action::Write(..) | Action::Resize(..))
                ))
        {
            return Reply::Closed;
        }
        self.peers.insert(peer);
        self.state.connection = peer;
        match request {
            Request::ProbeLiveWait => Reply::Ok,
            Request::Status => Reply::State(self.state.clone()),
            Request::Claim(g) if g == self.state.generation && self.state.owner.is_none() => {
                self.acquire(peer, self.state.retained)
            }
            Request::Control(g, action)
                if self.state.owner == Some(peer) && g == self.state.generation =>
            {
                match action {
                    Action::BindCallbacks { home, socket } => {
                        if self.state.exit.is_none()
                            && self.callbacks.bind(self.state.generation, &home, socket)
                        {
                            Reply::Ok
                        } else {
                            Reply::Rejected
                        }
                    }
                    Action::Read(ack, limit) => self.read(ack, limit),
                    Action::Write(offset, bytes)
                        if offset == self.state.written
                            && !bytes.is_empty()
                            && bytes.len() <= CHUNK =>
                    {
                        // Do not replay already answered terminal queries on recovery.
                        self.acknowledge(self.cursor);
                        let n = bytes.len();
                        match self.input.try_send(bytes) {
                            Ok(()) => {
                                self.state.written += n as u64;
                                Reply::Written(self.state.written)
                            }
                            Err(mpsc::TrySendError::Full(_)) => Reply::Blocked,
                            Err(mpsc::TrySendError::Disconnected(_)) => Reply::Closed,
                        }
                    }
                    Action::Resize(rows, cols) => {
                        let Ok(size) = size(rows, cols) else {
                            return Reply::Rejected;
                        };
                        if self.master.resize(size).is_err() {
                            return Reply::Rejected;
                        }
                        self.state.rows = rows;
                        self.state.cols = cols;
                        Reply::Ok
                    }
                    Action::Transfer(target, cursor)
                        if target != peer
                            && self.peers.contains(&target)
                            && cursor <= self.cursor =>
                    {
                        self.acquire(target, cursor)
                    }
                    Action::PrepareWait | Action::EnterWait | Action::LiveWait => {
                        if self.state.exit.is_some() || image::verify().is_err() {
                            return Reply::Rejected;
                        }
                        if matches!(action, Action::LiveWait) {
                            // The source froze and drained the parser before
                            // its snapshot. Do not replay the last read.
                            if !self.acknowledge(self.cursor) {
                                return Reply::Rejected;
                            }
                            self.live_wait = true;
                        }
                        if matches!(action, Action::EnterWait) {
                            self.waiting = true;
                        }
                        Reply::Ok
                    }
                    Action::CancelWait => {
                        self.live_wait = false;
                        self.waiting = false;
                        Reply::Ok
                    }
                    Action::History if self.truncated => Reply::Truncated,
                    Action::History => Reply::Output(
                        self.state.retained - self.history.len() as u64,
                        self.history.iter().copied().collect(),
                    ),
                    Action::Drain if self.delivered == self.state.written => Reply::Ok,
                    Action::Drain => Reply::Blocked,
                    Action::Stop => {
                        self.stopping = true;
                        Reply::Ok
                    }
                    _ => Reply::Rejected,
                }
            }
            _ => Reply::Rejected,
        }
    }
}

fn reader(shared: Shared, mut source: impl Read) {
    let mut buf = [0; CHUNK];
    while let Ok(n) = source.read(&mut buf) {
        if n == 0 {
            break;
        }
        let mut s = shared.0.lock().unwrap_or_else(|e| e.into_inner());
        while s.output.len() + n > WINDOW && (!s.waiting || s.state.owner.is_some()) && !s.stopping
        {
            s = shared.1.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.stopping {
            return;
        }
        s.output(&mut buf[..n]);
    }
}

fn serve(shared: Shared, pipe: File, key: Instance, id: u64) {
    while let Ok((instance, request)) = control::receive::<FRAME, (Instance, Request)>(&pipe) {
        if instance != key {
            break;
        }
        let reply = shared
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .handle(id, request);
        shared.1.notify_one();
        if control::send::<FRAME>(&pipe, reply).is_err() {
            break;
        }
    }
    let mut s = shared.0.lock().unwrap_or_else(|e| e.into_inner());
    s.peers.remove(&id);
    if s.state.owner == Some(id) {
        // A lost controller needs the same bounded tail as explicit wait.
        s.callbacks.clear();
        s.state.owner = None;
        // For an online cutover, apply backpressure instead of dropping
        // bytes from the tail between source release and the next claim.
        s.waiting = !s.live_wait;
        shared.1.notify_one();
    }
}

pub(crate) fn run(path: &Path, _pane: bool) -> io::Result<()> {
    let (name, parent) = path
        .to_str()
        .and_then(|s| s.split_once('-'))
        .ok_or(io::ErrorKind::InvalidInput)?;
    let parent = parent.parse::<u32>().map_err(io::Error::other)?;
    image::isolate(name)?;
    // Keep a kernel-owned presence marker even before the first checkpoint.
    // The standalone pipe test has no server-side recovery directory.
    let _presence = std::env::args_os()
        .nth(3)
        .map(|dir| {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
            let dir = Path::new(&dir);
            windows::handoff::check_directory(dir)?;
            File::options()
                .create_new(true)
                .write(true)
                .share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .open(dir.join(format!("host-{name}")))
        })
        .transpose()?;
    let pipe = listen(name, true)?;
    // A failed launcher cannot leave an idle host waiting forever.
    let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ready = started.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(30));
        if !ready.load(std::sync::atomic::Ordering::Acquire) {
            std::process::exit(1);
        }
    });
    if accept(&pipe)? != parent {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut launch = control::receive::<{ control::BOOT }, Launch>(&pipe)?;
    let _owner = std::env::args_os().nth(3).map(|dir| {
        runtime::OwnerRecord(
            Path::new(&dir).join(format!("{name}.owner")),
            launch.instance,
        )
    });
    let callbacks = if _presence.is_some() {
        crate::integration::callback::Host::start(&mut launch.command, launch.instance, path)?
    } else {
        Default::default()
    };
    let pair = portable_pty::native_pty_system()
        .openpty(size(launch.rows, launch.cols)?)
        .map_err(io::Error::other)?;
    image::verify()?;
    let source = pair.master.try_clone_reader().map_err(io::Error::other)?;
    let mut sink = pair.master.take_writer().map_err(io::Error::other)?;
    let mut child = pair
        .slave
        .spawn_command(launch.command)
        .map_err(io::Error::other)?;
    drop(pair.slave);
    let state = Status {
        connection: 1,
        owner: None,
        generation: 0,
        pid: child.process_id().ok_or(io::ErrorKind::NotFound)?,
        rows: launch.rows,
        cols: launch.cols,
        retained: 0,
        end: 0,
        written: 0,
        exit: None,
    };
    let (input, rx) = mpsc::sync_channel::<Vec<u8>>(16);
    let shared = Arc::new((
        Mutex::new(Session {
            callbacks,
            state: state.clone(),
            peers: HashSet::new(),
            output: VecDeque::new(),
            history: VecDeque::new(),
            boundary: tail::Boundary::default(),
            masking: None,
            truncated: false,
            cursor: 0,
            waiting: false,
            live_wait: false,
            stopping: false,
            delivered: 0,
            input,
            master: pair.master,
        }),
        Condvar::new(),
    ));
    let read = shared.clone();
    std::thread::spawn(move || reader(read, source));
    let written = shared.clone();
    std::thread::spawn(move || {
        for bytes in rx {
            if sink.write_all(&bytes).is_err() {
                break;
            }
            written
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .delivered += bytes.len() as u64;
        }
    });
    let key = launch.instance;
    let mut next = listen(name, false)?;
    control::send::<FRAME>(&pipe, Reply::State(state))?;
    let first = shared.clone();
    std::thread::spawn(move || serve(first, pipe, key, 1));
    let listener = shared.clone();
    let name = name.to_owned();
    std::thread::spawn(move || {
        for id in 2.. {
            let accepted = accept(&next).is_ok();
            let pipe = next;
            // Always hold one server handle so the name cannot be replaced.
            next = loop {
                if let Ok(new) = listen(&name, false) {
                    break new;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            if accepted {
                let peer = listener.clone();
                std::thread::spawn(move || serve(peer, pipe, key, id));
            }
        }
    });
    let mut exiting = None;
    loop {
        {
            let mut s = shared.0.lock().unwrap_or_else(|e| e.into_inner());
            if s.state.generation != 0 && !started.load(std::sync::atomic::Ordering::Relaxed) {
                started.store(true, std::sync::atomic::Ordering::Release);
            }
            if s.stopping {
                let _ = child.kill();
                break;
            }
            if s.state.exit.is_none() {
                if let Some(status) = child.try_wait()? {
                    s.state.exit = Some((status.exit_code(), None));
                    exiting = Some(Instant::now());
                }
            }
            if exiting.is_some_and(|t| t.elapsed() >= Duration::from_secs(5)) {
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Allow the stopping peer to read the receipt before this process exits.
    std::thread::sleep(Duration::from_millis(100));
    Ok(())
}
