//! Private Linux helper transport. Never serialize these types into endpoint snapshots.
//! Persist the socket path and instance together in a user-private runtime record.
//! A timed-out exchange poisons this connection. Reconnect and inspect Status before
//! deciding whether a write or a transfer committed.
use bincode::{Decode, Encode};
use portable_pty::CommandBuilder;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub const ENTRY: &str = "--internal-pty-supervisor-v1";
pub const FRAME: usize = 32 * 1024;
pub const CHUNK: usize = 16 * 1024;
pub const WINDOW: usize = 1024 * 1024;
pub type Instance = [u8; 16];

#[derive(Encode, Decode)]
pub struct Launch {
    pub instance: Instance,
    pub rows: u16,
    pub cols: u16,
    pub argv: Vec<Vec<u8>>,
    pub cwd: Option<Vec<u8>>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Encode, Decode)]
pub enum Request {
    Status,
    Claim { expected: u64, cursor: u64 },
    Control { generation: u64, action: Action },
    // Probe on a disposable connection. A legacy helper closes that peer on
    // unknown tags, so probing must never use the live controller socket.
    WaitStatus,
    ClaimRetained { expected: u64 },
    // Probe only on a disposable connection, as with WaitStatus.
    StreamStatus,
}

#[derive(Debug, Encode, Decode)]
pub enum Action {
    // Acknowledge only bytes durably consumed. Reading advances the connection's
    // delivery cursor. A new generation may resume anywhere in the retained window.
    Read { ack: u64 },
    Write { offset: u64, bytes: Vec<u8> },
    Resize { rows: u16, cols: u16 },
    Transfer { target: u64, cursor: u64 },
    Stop,
    History,
    TransferBuffered { target: u64, cursor: u64 },
    Acknowledge { ack: u64 },
    EnterWait,
    CancelWait,
    BindCallbacks { home: String, socket: String },
    StartStream,
    StreamPosition { paused: bool },
}

#[derive(Clone, Debug, Encode, Decode)]
pub struct Status {
    pub connection: u64,
    pub owner: Option<u64>,
    pub generation: u64,
    pub pid: u32,
    pub rows: u16,
    pub cols: u16,
    pub retained: u64,
    pub end: u64,
    pub written: u64,
    pub exit: Option<(u32, Option<String>)>,
}

#[derive(Debug, Encode, Decode)]
pub enum Reply {
    State(Status),
    Output { offset: u64, bytes: Vec<u8> },
    Written(u64),
    Ok,
    Busy,
    Stale,
    Invalid,
    Blocked,
    Closed,
    HistoryTruncated,
    Position(u64),
}

// Anchor all filesystem operations to the checked directory, including cleanup.
// This also keeps deep runtime roots out of sockaddr_un's length limit.
pub fn private_socket(path: &Path) -> io::Result<(fs::File, PathBuf)> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let directory = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(dir)?;
    let meta = directory.metadata()?;
    if !path.is_absolute()
        || !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let short = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd())).join(name);
    Ok((directory, short))
}

pub fn check_peer(stream: &UnixStream) -> io::Result<()> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let size = std::mem::size_of_val(&cred) as libc::socklen_t;
    let mut len = size;
    // SAFETY: the live socket and writable ucred match SO_PEERCRED's ABI.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            std::ptr::addr_of_mut!(cred).cast(),
            &mut len,
        )
    };
    if rc != 0 || len != size || cred.pid <= 0 || cred.uid != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(super) const LAUNCH_LIMIT: usize = 1024 * 1024;

pub fn packet<const LIMIT: usize>(value: impl Encode) -> io::Result<Vec<u8>> {
    let data =
        bincode::encode_to_vec(value, bincode::config::standard()).map_err(io::Error::other)?;
    if data.len() > LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut frame = Vec::with_capacity(4 + data.len());
    frame.extend_from_slice(&(data.len() as u32).to_be_bytes());
    frame.extend(data);
    Ok(frame)
}

pub fn decode<const LIMIT: usize, T: Decode<()>>(data: &[u8]) -> io::Result<T> {
    let (value, used) =
        bincode::decode_from_slice(data, bincode::config::standard().with_limit::<LIMIT>())
            .map_err(io::Error::other)?;
    if used != data.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(value)
}

pub(super) fn receive<const LIMIT: usize, T: Decode<()>>(mut input: impl Read) -> io::Result<T> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let len = u32::from_be_bytes(size) as usize;
    if len > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    decode::<LIMIT, T>(&data)
}

pub fn bootstrap() -> io::Result<Launch> {
    receive::<LAUNCH_LIMIT, _>(io::stdin().lock())
}

/// Caller owns waiting for the helper while the launching server is alive.
/// Pass a fresh socket name. Never unlink an existing listener on launch failure.
pub fn spawn(
    executable: &Path,
    path: &Path,
    command: &CommandBuilder,
    rows: u16,
    cols: u16,
) -> io::Result<(Child, Instance)> {
    private_socket(path)?;
    if !command.get_controlling_tty() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut instance = [0; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut instance)?;
    let launch = Launch {
        instance,
        rows,
        cols,
        argv: command
            .get_argv()
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect(),
        cwd: command.get_cwd().map(|s| s.as_bytes().to_vec()),
        env: command
            .iter_full_env_as_str()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
    };
    let frame = packet::<LAUNCH_LIMIT>(launch)?;
    let mut child = Command::new(executable)
        .arg(ENTRY)
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))
        .and_then(|mut pipe| pipe.write_all(&frame));
    if let Err(err) = sent {
        let _ = child.wait();
        return Err(err);
    }
    Ok((child, instance))
}

pub struct Connection {
    socket: Option<UnixStream>,
    instance: Instance,
}

impl Connection {
    pub(super) fn socket(&self) -> io::Result<&UnixStream> {
        self.socket
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected.into())
    }

    // The second half of StartStream has a separate receipt. Poison the
    // controller on any ambiguous send or reply, just like call().
    pub(super) fn finish_stream(
        &mut self,
        send: impl FnOnce(&UnixStream) -> io::Result<()>,
    ) -> io::Result<()> {
        let socket = self.socket.take().ok_or(io::ErrorKind::NotConnected)?;
        send(&socket)?;
        if !matches!(receive::<FRAME, Reply>(&socket)?, Reply::Ok) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.socket = Some(socket);
        Ok(())
    }

    pub fn connect(path: &Path, instance: Instance) -> io::Result<Self> {
        let (_directory, path) = private_socket(path)?;
        let socket = UnixStream::connect(path)?;
        check_peer(&socket)?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        Ok(Self {
            socket: Some(socket),
            instance,
        })
    }

    pub fn call(&mut self, request: Request) -> io::Result<Reply> {
        let frame = packet::<FRAME>((self.instance, request))?;
        let mut socket = self.socket.take().ok_or(io::ErrorKind::NotConnected)?;
        socket.write_all(&frame)?;
        let response = receive::<FRAME, _>(&socket)?;
        self.socket = Some(socket);
        Ok(response)
    }
}
