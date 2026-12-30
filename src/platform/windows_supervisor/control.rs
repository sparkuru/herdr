//! Private byte-mode pipe. Authenticate the server before sending even the
//! bootstrap packet. Close a connection on any incomplete frame, never retry it.
use bincode::{Decode, Encode};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Pipes::{
    GetNamedPipeServerProcessId, SetNamedPipeHandleState, PIPE_NOWAIT,
};

pub(crate) const ENTRY: &str = "--internal-conpty-host-v1";
pub(super) const FRAME: usize = 32768;
pub(super) const BOOT: usize = 1024 * 1024;
pub(super) const CHUNK: usize = 8192;
pub(super) const WINDOW: usize = 1024 * 1024;
pub(super) type Instance = [u8; 16];

#[derive(Encode, Decode)]
pub(super) struct Launch {
    pub instance: Instance,
    pub rows: u16,
    pub cols: u16,
    #[bincode(with_serde)]
    pub command: portable_pty::CommandBuilder,
}

#[derive(Encode, Decode)]
pub(super) enum Request {
    Status,
    Claim(u64),
    Control(u64, Action),
    ProbeLiveWait,
}

#[derive(Encode, Decode)]
pub(super) enum Action {
    Read(u64, u16),
    Write(u64, Vec<u8>),
    Resize(u16, u16),
    Transfer(u64, u64),
    PrepareWait,
    EnterWait,
    CancelWait,
    History,
    Stop,
    Drain,
    BindCallbacks { home: String, socket: String },
    LiveWait,
}

#[derive(Clone, Encode, Decode)]
pub(crate) struct Status {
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

#[derive(Encode, Decode)]
pub(super) enum Reply {
    State(Status),
    Output(u64, Vec<u8>),
    Written(u64),
    Truncated,
    Blocked,
    Closed,
    Ok,
    Rejected,
}

pub(super) fn path(name: &str) -> io::Result<String> {
    if name.len() != 32 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(format!(r"\\.\pipe\herdr-conpty-v1-{name}"))
}

pub(super) fn send<const LIMIT: usize>(mut out: impl Write, value: impl Encode) -> io::Result<()> {
    let data =
        bincode::encode_to_vec(value, bincode::config::standard()).map_err(io::Error::other)?;
    if data.len() > LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    out.write_all(&(data.len() as u32).to_le_bytes())?;
    out.write_all(&data)
}

pub(super) fn receive<const LIMIT: usize, T: Decode<()>>(mut input: impl Read) -> io::Result<T> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let size = u32::from_le_bytes(size) as usize;
    if size > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    let (value, used) =
        bincode::decode_from_slice(&bytes, bincode::config::standard().with_limit::<LIMIT>())
            .map_err(io::Error::other)?;
    if used != size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(value)
}

struct Deadline<'a>(&'a File, Instant);

impl Read for Deadline<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        use windows_sys::Win32::System::Pipes::PeekNamedPipe;
        loop {
            let mut available = 0;
            if unsafe {
                PeekNamedPipe(
                    self.0.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            if available > 0 {
                let n = bytes.len().min(available as usize);
                return self.0.read(&mut bytes[..n]);
            }
            if Instant::now() >= self.1 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

pub(super) struct Connection {
    pipe: Option<File>,
    instance: Instance,
}

impl Connection {
    pub fn open(name: &str, pid: u32, instance: Instance) -> io::Result<Self> {
        use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
        let path = path(name)?;
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut options = File::options();
        // SECURITY_ANONYMOUS. Only retry opening, before sending any bytes.
        options.read(true).write(true).security_qos_flags(0);
        let pipe = loop {
            match options.open(&path) {
                Ok(pipe) => break pipe,
                Err(e)
                    if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e),
            }
        };
        let mut peer = 0;
        let handle = pipe.as_raw_handle();
        if unsafe { GetNamedPipeServerProcessId(handle, &mut peer) } == 0 || peer != pid {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if unsafe { SetNamedPipeHandleState(handle, &PIPE_NOWAIT, null_mut(), null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            pipe: Some(pipe),
            instance,
        })
    }

    pub fn bootstrap(&mut self, launch: Launch) -> io::Result<Status> {
        let pipe = self.pipe.take().ok_or(io::ErrorKind::NotConnected)?;
        send::<BOOT>(&pipe, launch)?;
        let reply =
            receive::<FRAME, Reply>(Deadline(&pipe, Instant::now() + Duration::from_secs(15)))?;
        let Reply::State(status) = reply else {
            return Err(io::Error::other("ConPTY startup rejected"));
        };
        self.pipe = Some(pipe);
        Ok(status)
    }

    pub fn call(&mut self, request: Request) -> io::Result<Reply> {
        let pipe = self.pipe.take().ok_or(io::ErrorKind::NotConnected)?;
        send::<FRAME>(&pipe, (self.instance, request))?;
        let reply =
            receive::<FRAME, Reply>(Deadline(&pipe, Instant::now() + Duration::from_secs(3)))?;
        self.pipe = Some(pipe);
        Ok(reply)
    }
}
