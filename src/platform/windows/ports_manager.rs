//! Per-user, per-runtime-root byte pipe. The first instance owns the name
//! until the final listener closes. No discoverable socket file is required.
use super::{current_user_sid, isolated, process_elevated, process_user_sid, ProcessHandle};
use interprocess::os::windows::security_descriptor::AsSecurityDescriptorExt;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::process::Command;
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use widestring::U16CString;
use windows_sys::Win32::{
    Foundation::{
        ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING,
        INVALID_HANDLE_VALUE,
    },
    Security::SECURITY_ATTRIBUTES,
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
        SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PeekNamedPipe, SetNamedPipeHandleState, PIPE_NOWAIT,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES,
        },
        Threading::{GetCurrentProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

pub(crate) fn random_id() -> io::Result<[u8; 8]> {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&isolated::random()?[..8]);
    Ok(bytes)
}

fn name(run: &Path) -> io::Result<String> {
    if !run.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let root = std::path::absolute(run)?;
    let path = root.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    let mut hash = Sha256::new();
    hash.update(current_user_sid()?);
    hash.update([0]);
    hash.update(path.trim_start_matches(r"\\?\").to_lowercase());
    Ok(format!(r"\\.\pipe\herdr-ports-v1-{:x}", hash.finalize()))
}

fn authenticate(file: &File, server: bool) -> io::Result<()> {
    let mut pid = 0;
    // Ask the kernel about this connected instance, never trust a PID on the wire.
    let ok = unsafe {
        if server {
            GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid)
        } else {
            GetNamedPipeClientProcessId(file.as_raw_handle(), &mut pid)
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let peer = ProcessHandle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)
        .ok_or(io::ErrorKind::PermissionDenied)?;
    if process_user_sid(peer.0)? != current_user_sid()?
        || process_elevated(peer.0)? != process_elevated(unsafe { GetCurrentProcess() })?
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub(crate) struct Stream {
    file: File,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
}

impl Stream {
    fn new(file: File) -> Self {
        Self {
            file,
            read_timeout: None,
            write_timeout: None,
        }
    }

    pub(crate) fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.read_timeout = checked_timeout(timeout)?;
        Ok(())
    }

    pub(crate) fn set_write_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.write_timeout = checked_timeout(timeout)?;
        Ok(())
    }
}

fn checked_timeout(timeout: Option<Duration>) -> io::Result<Option<Duration>> {
    if timeout == Some(Duration::ZERO) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(timeout)
}

fn wait(start: Instant, timeout: Option<Duration>) -> io::Result<()> {
    if timeout.is_some_and(|limit| start.elapsed() >= limit) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    std::thread::sleep(Duration::from_millis(5));
    Ok(())
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let start = Instant::now();
        loop {
            let mut available = 0;
            // This stream has one reader. Peek distinguishes an idle pipe
            // from a disconnected lease, including after a partial frame.
            if unsafe {
                PeekNamedPipe(
                    self.file.as_raw_handle(),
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
            if available != 0 {
                let n = buf.len().min(available as usize);
                return self.file.read(&mut buf[..n]);
            }
            wait(start, self.read_timeout)?;
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let start = Instant::now();
        // A PIPE_NOWAIT write larger than the pipe quota can repeatedly
        // succeed with zero bytes even when the reader is waiting. Keep
        // each request below the 64 KiB buffer; write_all owns the offset.
        let chunk = &buf[..buf.len().min(16 * 1024)];
        loop {
            match self.file.write(chunk) {
                Ok(0) if !buf.is_empty() => wait(start, self.write_timeout)?,
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        // FlushFileBuffers would block until the peer consumes all data.
        Ok(())
    }
}

fn connect_to(path: &str) -> io::Result<Stream> {
    let start = Instant::now();
    let file = loop {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
            .open(path)
        {
            Ok(file) => break file,
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                wait(start, Some(Duration::from_secs(2)))?;
            }
            Err(error) => return Err(error),
        }
    };
    authenticate(&file, true)?;
    if unsafe {
        SetNamedPipeHandleState(file.as_raw_handle(), &PIPE_NOWAIT, null_mut(), null_mut())
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Stream::new(file))
}

pub(crate) fn connect() -> io::Result<Stream> {
    connect_to(&name(&crate::config::run_dir())?)
}

fn listen(name: &U16CString, first: bool) -> io::Result<File> {
    let descriptor = super::local_server_security_descriptor()?;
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
    // Byte-mode nonblocking I/O bounds handshake and write times. Reject
    // remote clients even if they authenticate as the same domain user.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | flags,
            PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT,
            PIPE_UNLIMITED_INSTANCES,
            65536,
            65536,
            100,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

pub(crate) struct Server {
    name: U16CString,
    pending: RefCell<File>,
}

impl Server {
    fn bind(path: &str) -> io::Result<Self> {
        let name = U16CString::from_str(path).map_err(io::Error::other)?;
        let pending = RefCell::new(listen(&name, true)?);
        Ok(Self { name, pending })
    }

    pub(crate) fn accept(&self) -> io::Result<Stream> {
        let mut pending = self.pending.borrow_mut();
        if unsafe { ConnectNamedPipe(pending.as_raw_handle(), null_mut()) } == 0 {
            let err = io::Error::last_os_error();
            match err.raw_os_error().map(|code| code as u32) {
                Some(ERROR_PIPE_LISTENING) => return Err(io::ErrorKind::WouldBlock.into()),
                Some(ERROR_PIPE_CONNECTED) => {}
                Some(ERROR_NO_DATA) => {
                    *pending = listen(&self.name, false)?;
                    return Err(io::ErrorKind::ConnectionAborted.into());
                }
                _ => return Err(err),
            }
        }
        // Never release the last instance between clients. A peer that
        // disconnects during authorization cannot take down other forwards.
        let file = std::mem::replace(&mut *pending, listen(&self.name, false)?);
        authenticate(&file, false).map_err(|_| io::ErrorKind::ConnectionAborted)?;
        Ok(Stream::new(file))
    }
}

pub(crate) fn bind() -> io::Result<Server> {
    let server = Server::bind(&name(&crate::config::run_dir())?)?;
    if super::current_process_is_in_job()? {
        return Err(io::Error::other("ports manager is not isolated"));
    }
    isolated::own_children()?;
    Ok(server)
}

pub(crate) fn spawn() -> io::Result<()> {
    launch(&std::env::current_exe()?)
}

pub(crate) fn launch(executable: &Path) -> io::Result<()> {
    let image = super::ports_store::Image::prepare(&crate::config::run_dir(), executable)?;
    let mut cmd = Command::new(&image.path);
    cmd.arg("__ports-manager-v1")
        .current_dir(image.path.parent().ok_or(io::ErrorKind::InvalidInput)?);
    // Independent launch reconstructs the environment using get_envs().
    // Explicit removals keep session sockets, agents and keys out of it.
    for (key, _) in std::env::vars_os() {
        if !matches!(
            key.to_string_lossy().to_ascii_uppercase().as_str(),
            "SYSTEMROOT"
                | "WINDIR"
                | "SYSTEMDRIVE"
                | "COMSPEC"
                | "PATH"
                | "PATHEXT"
                | "USERPROFILE"
                | "HOMEDRIVE"
                | "HOMEPATH"
                | "USERNAME"
                | "USERDOMAIN"
                | "TEMP"
                | "TMP"
                | "APPDATA"
                | "LOCALAPPDATA"
                | "PROGRAMDATA"
                | "PROGRAMFILES"
                | "PROGRAMFILES(X86)"
                | "HOME"
                | "HERDR_HOME"
                | "XDG_CONFIG_HOME"
                | "XDG_STATE_HOME"
        ) {
            cmd.env_remove(key);
        }
    }
    super::launch_server_daemon_command(&mut cmd).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_pipe_is_exclusive_and_handles_backpressure_and_disconnect() {
        let path = name(&std::env::temp_dir().join(format!(
            "ports-pipe-{:016x}",
            u64::from_ne_bytes(random_id().unwrap())
        )))
        .unwrap();
        let listener = Server::bind(&path).unwrap();
        assert!(Server::bind(&path).is_err());
        assert!(matches!(listener.accept(), Err(err) if err.kind() == io::ErrorKind::WouldBlock));
        let mut client = connect_to(&path).unwrap();
        let mut peer = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_millis(30)))
            .unwrap();
        let mut byte = [0];
        assert_eq!(
            peer.read(&mut byte).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let writer = std::thread::spawn(move || {
            client
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            client.write_all(&vec![42; 256 * 1024]).unwrap();
        });
        let mut bytes = vec![0; 256 * 1024];
        peer.read_exact(&mut bytes).unwrap();
        assert!(bytes.into_iter().all(|byte| byte == 42));
        writer.join().unwrap();
        assert!(peer.read_exact(&mut byte).is_err());
        drop(peer);
        drop(listener);
        let _replacement = Server::bind(&path).unwrap();
    }
}
