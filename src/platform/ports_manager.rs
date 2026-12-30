//! User-private Unix transport for the independent local ports manager.
//!
//! The lock inode is never unlinked. A separately published record names the
//! exact socket inode, so an unrelated file or listener is never reclaimed.

use std::ffi::{CStr, CString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use interprocess::local_socket::{ConnectOptions, GenericFilePath, ToFsName};
use interprocess::ConnectWaitMode;

const DIRECTORY: &CStr = c"ports-manager";
const LOCK: &CStr = c"lock";
const CURRENT: &CStr = c"current";
const LOCK_MAGIC: &[u8] = b"herdr-ports-manager-lock-v1\n";
const RECORD_MAGIC: &str = "herdr-ports-manager-socket-v1";
const RECORD_LIMIT: u64 = 256;
const ENTRY: &str = "__ports-manager-v1";
const INHERITED_ENV: &[&str] = &[
    "HOME",
    "HERDR_HOME",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "PATH",
    "TMPDIR",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
}

impl Identity {
    fn of(metadata: &fs::Metadata) -> Self {
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Record {
    token: String,
    socket: Identity,
}

impl Record {
    fn socket_name(&self) -> io::Result<CString> {
        CString::new(format!("s-{}", self.token)).map_err(io::Error::other)
    }

    fn encode(&self) -> String {
        format!(
            "{RECORD_MAGIC}\n{}\n{}\n{}\n",
            self.token, self.socket.dev, self.socket.ino
        )
    }
}

struct Published {
    record: Record,
    identity: Identity,
}

struct PrivateDir {
    parent: File,
    dir: File,
    parent_path: PathBuf,
    path: PathBuf,
}

impl PrivateDir {
    fn open(parent_path: &Path, create: bool) -> io::Result<Self> {
        if !parent_path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ports manager requires an absolute run directory",
            ));
        }
        if create {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(0o700).create(parent_path)?;
        }
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(parent_path)?;
        let meta = parent.metadata()?;
        if !meta.is_dir() || meta.uid() != euid() {
            return Err(private_error(
                "ports run directory is not owned by this user",
            ));
        }
        if create {
            // SAFETY: parent is an open directory and DIRECTORY is a constant C string.
            if unsafe { libc::mkdirat(parent.as_raw_fd(), DIRECTORY.as_ptr(), 0o700) } != 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
            }
        }
        let dir = open_at(
            &parent,
            DIRECTORY,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )?;
        let meta = dir.metadata()?;
        if !meta.is_dir() || meta.uid() != euid() || meta.mode() & 0o7777 != 0o700 {
            return Err(private_error("ports manager directory is not private"));
        }
        let private = Self {
            parent,
            dir,
            parent_path: parent_path.to_path_buf(),
            path: parent_path.join("ports-manager"),
        };
        private.check_path()?;
        Ok(private)
    }

    // Socket APIs take pathnames on both Linux and macOS. All other operations
    // are relative to pinned directory descriptors; reject path replacement.
    fn check_path(&self) -> io::Result<()> {
        let parent = fs::symlink_metadata(&self.parent_path)?;
        let child = fs::symlink_metadata(&self.path)?;
        if !parent.is_dir()
            || !child.is_dir()
            || parent.uid() != euid()
            || child.uid() != euid()
            || child.mode() & 0o7777 != 0o700
            || Identity::of(&parent) != Identity::of(&self.parent.metadata()?)
            || Identity::of(&child) != Identity::of(&self.dir.metadata()?)
        {
            return Err(private_error("ports manager directory changed"));
        }
        Ok(())
    }

    fn socket_path(&self, name: &CStr) -> PathBuf {
        use std::os::unix::ffi::OsStrExt;
        self.path.join(std::ffi::OsStr::from_bytes(name.to_bytes()))
    }

    // Device and inode types differ across the supported Unix platforms.
    #[allow(clippy::unnecessary_cast)]
    fn socket_identity(&self, name: &CStr, require_private: bool) -> io::Result<Identity> {
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: the descriptor and name are valid and stat is writable.
        if unsafe {
            libc::fstatat(
                self.dir.as_raw_fd(),
                name.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        if stat.st_mode & libc::S_IFMT != libc::S_IFSOCK
            || stat.st_uid != euid()
            || (require_private && stat.st_mode & 0o7777 != 0o600)
        {
            return Err(private_error("ports socket is not owned by this user"));
        }
        Ok(Identity {
            dev: stat.st_dev as u64,
            ino: stat.st_ino as u64,
        })
    }

    fn read_current(&self) -> io::Result<Published> {
        let mut file = open_at(
            &self.dir,
            CURRENT,
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            0,
        )?;
        let metadata = file.metadata()?;
        validate_file(&metadata)?;
        let mut bytes = Vec::new();
        (&mut file).take(RECORD_LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > RECORD_LIMIT {
            return Err(invalid_record());
        }
        Ok(Published {
            record: decode_record(&bytes)?,
            identity: Identity::of(&metadata),
        })
    }

    fn remove_socket(&self, name: &CStr, expected: Identity) -> io::Result<()> {
        match self.socket_identity(name, false) {
            Ok(actual) if actual == expected => unlink_at(&self.dir, name),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Ok(_) => Err(private_error("ports socket was replaced")),
            Err(error) => Err(error),
        }
    }

    // Called with the singleton lock. Never remove a replacement record or socket.
    fn remove_published(&self, published: &Published) -> io::Result<()> {
        let current = self.read_current()?;
        if current.identity != published.identity || current.record != published.record {
            return Err(private_error("ports manager record was replaced"));
        }
        self.remove_socket(&current.record.socket_name()?, current.record.socket)?;
        unlink_at(&self.dir, CURRENT)
    }
}

fn euid() -> libc::uid_t {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

fn private_error(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn invalid_record() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid ports manager record")
}

fn validate_file(metadata: &fs::Metadata) -> io::Result<()> {
    if !metadata.is_file() || metadata.uid() != euid() || metadata.mode() & 0o7777 != 0o600 {
        return Err(private_error("ports manager file is not private"));
    }
    Ok(())
}

fn decode_record(bytes: &[u8]) -> io::Result<Record> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid_record())?;
    let mut parts = text.split('\n');
    if parts.next() != Some(RECORD_MAGIC) {
        return Err(invalid_record());
    }
    let token = parts.next().ok_or_else(invalid_record)?;
    if token.len() != 16
        || !token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid_record());
    }
    let dev = parts
        .next()
        .ok_or_else(invalid_record)?
        .parse()
        .map_err(|_| invalid_record())?;
    let ino = parts
        .next()
        .ok_or_else(invalid_record)?
        .parse()
        .map_err(|_| invalid_record())?;
    if parts.next() != Some("") || parts.next().is_some() {
        return Err(invalid_record());
    }
    Ok(Record {
        token: token.to_string(),
        socket: Identity { dev, ino },
    })
}

fn open_at(dir: &File, name: &CStr, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
    // SAFETY: dir is open, name is NUL-terminated, and openat returns a new fd.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, mode) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a newly created, uniquely owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn unlink_at(dir: &File, name: &CStr) -> io::Result<()> {
    // SAFETY: dir is open and name is NUL-terminated.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn link_at(dir: &File, old: &CStr, new: &CStr) -> io::Result<()> {
    // SAFETY: both names are relative to the same pinned directory.
    if unsafe {
        libc::linkat(
            dir.as_raw_fd(),
            old.as_ptr(),
            dir.as_raw_fd(),
            new.as_ptr(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn random_id() -> io::Result<[u8; 8]> {
    let mut bytes = [0_u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn random_token() -> io::Result<String> {
    let bytes = random_id()?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut token = String::with_capacity(16);
    for byte in bytes {
        token.push(HEX[(byte >> 4) as usize] as char);
        token.push(HEX[(byte & 15) as usize] as char);
    }
    Ok(token)
}

fn temporary_name(prefix: &str) -> io::Result<CString> {
    CString::new(format!("{prefix}-{}", random_token()?)).map_err(io::Error::other)
}

fn new_private_file(dir: &PrivateDir, name: &CStr) -> io::Result<File> {
    let file = open_at(
        &dir.dir,
        name,
        libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0o600,
    )?;
    // SAFETY: file is our freshly created, uniquely opened regular file.
    if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

fn remove_regular_if_owned(dir: &PrivateDir, name: &CStr, expected: Identity) -> io::Result<()> {
    let file = open_at(
        &dir.dir,
        name,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        0,
    )?;
    let metadata = file.metadata()?;
    validate_file(&metadata)?;
    if Identity::of(&metadata) != expected {
        return Err(private_error("ports manager temporary file was replaced"));
    }
    unlink_at(&dir.dir, name)
}

fn lock_file(file: &File) -> io::Result<()> {
    // SAFETY: flock operates on the live file descriptor.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::WouldBlock {
            Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "ports manager already running",
            ))
        } else {
            Err(error)
        };
    }
    Ok(())
}

fn existing_lock(dir: &PrivateDir) -> io::Result<File> {
    let mut file = open_at(
        &dir.dir,
        LOCK,
        libc::O_RDWR | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        0,
    )?;
    validate_file(&file.metadata()?)?;
    lock_file(&file)?;
    let mut contents = Vec::new();
    (&mut file)
        .take((LOCK_MAGIC.len() + 1) as u64)
        .read_to_end(&mut contents)?;
    if contents != LOCK_MAGIC {
        return Err(private_error("unknown ports manager lock"));
    }
    Ok(file)
}

fn acquire_lock(dir: &PrivateDir) -> io::Result<File> {
    match existing_lock(dir) {
        Ok(file) => return Ok(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // Prepare and lock a complete inode before publishing it. Competing
    // starters either see this same locked inode or fail the exclusive link.
    let name = temporary_name("lock")?;
    let mut file = new_private_file(dir, &name)?;
    let identity = Identity::of(&file.metadata()?);
    let result = (|| {
        file.write_all(LOCK_MAGIC)?;
        file.sync_all()?;
        lock_file(&file)?;
        link_at(&dir.dir, &name, LOCK)
    })();
    let _ = remove_regular_if_owned(dir, &name, identity);
    match result {
        Ok(()) => Ok(file),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            drop(file);
            existing_lock(dir)
        }
        Err(error) => Err(error),
    }
}

fn publish(dir: &PrivateDir, record: Record) -> io::Result<Published> {
    let name = temporary_name("record")?;
    let mut file = new_private_file(dir, &name)?;
    let identity = Identity::of(&file.metadata()?);
    let result = (|| {
        file.write_all(record.encode().as_bytes())?;
        file.sync_all()?;
        link_at(&dir.dir, &name, CURRENT)
    })();
    let _ = remove_regular_if_owned(dir, &name, identity);
    result?;
    Ok(Published { record, identity })
}

fn reclaim_stale(dir: &PrivateDir) -> io::Result<()> {
    let published = match dir.read_current() {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let name = published.record.socket_name()?;
    match dir.socket_identity(&name, true) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Ok(actual) if actual == published.record.socket => {
            dir.check_path()?;
            let path = dir.socket_path(&name);
            let socket_name = path.to_fs_name::<GenericFilePath>()?;
            let probe = ConnectOptions::new()
                .name(socket_name)
                .wait_mode(ConnectWaitMode::Timeout(Duration::ZERO))
                .nonblocking_stream(true)
                .connect_sync();
            match probe {
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {}
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        "ports socket is live",
                    ));
                }
                Err(error) => return Err(error),
            }
            dir.check_path()?;
        }
        Ok(_) => return Err(private_error("ports socket was replaced")),
        Err(error) => return Err(error),
    }
    dir.remove_published(&published)
}

pub(crate) struct Server {
    listener: UnixListener,
    directory: PrivateDir,
    published: Published,
    // Keep the same lock inode open until after Drop has checked the record.
    _lock: File,
}

impl Server {
    pub(crate) fn accept(&self) -> io::Result<UnixStream> {
        let (stream, _) = self.listener.accept()?;
        stream.set_nonblocking(false)?;
        if let Err(error) = authenticate(&stream) {
            // A rejected connection must not stop a manager with live forwards.
            if error.kind() == io::ErrorKind::PermissionDenied {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            return Err(error);
        }
        Ok(stream)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.directory.remove_published(&self.published);
    }
}

fn bind_at(run_dir: &Path) -> io::Result<Server> {
    let directory = PrivateDir::open(run_dir, true)?;
    let lock = acquire_lock(&directory)?;
    reclaim_stale(&directory)?;
    let token = random_token()?;
    let record_name = Record {
        token,
        socket: Identity { dev: 0, ino: 0 },
    };
    let name = record_name.socket_name()?;
    directory.check_path()?;
    let path = directory.socket_path(&name);
    let listener = UnixListener::bind(&path)?;
    let identity = directory.socket_identity(&name, false)?;
    let result = (|| {
        // The pinned directory is 0700. Address the socket relative to that
        // descriptor so a rename of the parent cannot redirect chmod.
        // SAFETY: the fd is an open private directory and name is a C string.
        if unsafe { libc::fchmodat(directory.dir.as_raw_fd(), name.as_ptr(), 0o600, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if directory.socket_identity(&name, true)? != identity {
            return Err(private_error("ports socket was replaced"));
        }
        directory.check_path()?;
        listener.set_nonblocking(true)?;
        publish(
            &directory,
            Record {
                token: record_name.token,
                socket: identity,
            },
        )
    })();
    match result {
        Ok(published) => Ok(Server {
            listener,
            directory,
            published,
            _lock: lock,
        }),
        Err(error) => {
            let _ = directory.remove_socket(&name, identity);
            Err(error)
        }
    }
}

fn connect_at(run_dir: &Path) -> io::Result<UnixStream> {
    let directory = PrivateDir::open(run_dir, false)?;
    let published = directory.read_current()?;
    let name = published.record.socket_name()?;
    if directory.socket_identity(&name, true)? != published.record.socket {
        return Err(private_error("ports socket was replaced"));
    }
    directory.check_path()?;
    let stream = UnixStream::connect(directory.socket_path(&name))?;
    directory.check_path()?;
    if directory.socket_identity(&name, true)? != published.record.socket {
        return Err(private_error("ports socket was replaced"));
    }
    authenticate(&stream)?;
    Ok(stream)
}

pub(crate) fn connect() -> io::Result<UnixStream> {
    connect_at(&crate::config::run_dir())
}

pub(crate) fn bind() -> io::Result<Server> {
    #[cfg(target_os = "macos")]
    {
        if let Some(warning) = super::leave_launcher_job() {
            return Err(io::Error::other(warning));
        }
        super::prepare_server_process(false)?;
    }
    bind_at(&crate::config::run_dir())
}

#[cfg(target_os = "linux")]
fn authenticate(stream: &UnixStream) -> io::Result<()> {
    let mut credential: libc::ucred = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the descriptor is a connected Unix socket and the buffer has
    // exactly the size and alignment required by SO_PEERCRED.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credential as *mut libc::ucred).cast(),
            &mut size,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if size as usize != std::mem::size_of::<libc::ucred>() || credential.uid != euid() {
        return Err(private_error("ports peer belongs to another user"));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn authenticate(stream: &UnixStream) -> io::Result<()> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: stream is connected and both output pointers are valid.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if uid != euid() {
        return Err(private_error("ports peer belongs to another user"));
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn authenticate(_stream: &UnixStream) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "ports peer authentication is unavailable",
    ))
}

fn isolated_command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in INHERITED_ENV {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
}

fn manager_command(executable: &Path) -> Command {
    let mut command = isolated_command(executable);
    command.arg(ENTRY);
    command
}

#[cfg(target_os = "macos")]
fn launchd_manager(executable: &Path) -> io::Result<()> {
    // launchd supplies its own environment. /usr/bin/env -i clears that too,
    // before the real executable starts and before it creates SSH children.
    let mut command = Command::new("/usr/bin/env");
    for (key, _) in std::env::vars_os() {
        command.env_remove(key);
    }
    command.arg("-i");
    for key in INHERITED_ENV {
        if let Some(value) = std::env::var_os(key) {
            let mut assignment = std::ffi::OsString::from(format!("{key}="));
            assignment.push(value);
            command.arg(assignment);
        }
    }
    command
        .arg("HERDR_LAUNCHD_DETACH=1")
        .arg("HERDR_MACOS_SERVER_CONTEXT=user")
        .arg(executable)
        .arg(ENTRY)
        .current_dir("/");
    super::macos::spawn_launchd_job(&command).map(|_| ())
}

pub(crate) fn spawn() -> io::Result<()> {
    if !crate::config::run_dir().is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ports run directory must be absolute",
        ));
    }
    #[cfg(target_os = "linux")]
    let executable = PathBuf::from("/proc/self/exe");
    #[cfg(not(target_os = "linux"))]
    let executable = std::env::current_exe()?;
    #[cfg(target_os = "macos")]
    if launchd_manager(&executable).is_ok() {
        return Ok(());
    }
    let mut command = manager_command(&executable);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    super::detach_server_daemon_command(&mut command);
    let mut child = command.spawn()?;
    // A competing starter may exit immediately after losing the lock.
    // Reap it even if the launching window remains open for a long time.
    let _ = std::thread::Builder::new()
        .name("ports-manager-reaper".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::sync::{Arc, Barrier};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            // A short path also fits macOS's smaller sockaddr_un limit.
            let path = PathBuf::from("/tmp").join(format!(
                "herdr-ports-{}-{}",
                std::process::id(),
                random_token().expect("random fixture name")
            ));
            let mut builder = fs::DirBuilder::new();
            builder
                .mode(0o700)
                .create(&path)
                .expect("fixture directory");
            Self(path)
        }

        fn run(&self) -> PathBuf {
            self.0.join("run")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_manager_does_not_create_a_runtime_directory() {
        let fixture = Fixture::new();
        let run = fixture.run();
        assert_eq!(
            connect_at(&run).expect_err("no manager").kind(),
            io::ErrorKind::NotFound
        );
        assert!(!run.exists());
    }

    #[test]
    fn authenticated_streams_are_blocking_and_drop_releases_the_name() {
        let fixture = Fixture::new();
        let run = fixture.run();
        let server = bind_at(&run).expect("bind");
        assert_eq!(
            server.accept().expect_err("empty listener").kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(
            bind_at(&run).err().expect("singleton").kind(),
            io::ErrorKind::AddrInUse
        );

        let mut client = connect_at(&run).expect("connect");
        let mut peer = server.accept().expect("accept");
        // SAFETY: fcntl reads flags from a live descriptor.
        let flags = unsafe { libc::fcntl(peer.as_raw_fd(), libc::F_GETFL) };
        assert!(flags >= 0);
        assert_eq!(flags & libc::O_NONBLOCK, 0);
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("client timeout");
        peer.set_read_timeout(Some(Duration::from_secs(2)))
            .expect("peer timeout");
        client.write_all(b"ping").expect("write request");
        let mut request = [0; 4];
        peer.read_exact(&mut request).expect("read request");
        assert_eq!(&request, b"ping");
        peer.write_all(b"pong").expect("write response");
        let mut response = [0; 4];
        client.read_exact(&mut response).expect("read response");
        assert_eq!(&response, b"pong");

        drop(server);
        assert_eq!(
            connect_at(&run).expect_err("removed record").kind(),
            io::ErrorKind::NotFound
        );
        assert!(bind_at(&run).is_ok());
    }

    #[test]
    fn group_writable_run_directory_uses_a_private_child() {
        let fixture = Fixture::new();
        let run = fixture.run();
        fs::create_dir(&run).expect("run directory");
        fs::set_permissions(&run, fs::Permissions::from_mode(0o775)).expect("run permissions");
        let server = bind_at(&run).expect("bind below group-writable run directory");
        let private = fs::metadata(run.join("ports-manager")).expect("private directory");
        assert_eq!(private.mode() & 0o777, 0o700);
        let _client = connect_at(&run).expect("connect");
        assert!(server.accept().is_ok());
    }

    #[test]
    fn simultaneous_starters_cannot_both_own_the_manager() {
        let fixture = Fixture::new();
        let run = fixture.run();
        let barrier = Arc::new(Barrier::new(8));
        let mut workers = Vec::new();
        for _ in 0..8 {
            let path = run.clone();
            let barrier = barrier.clone();
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                bind_at(&path)
            }));
        }
        let mut owners = Vec::new();
        for worker in workers {
            match worker.join().expect("starter thread") {
                Ok(server) => owners.push(server),
                Err(error) => assert_eq!(error.kind(), io::ErrorKind::AddrInUse),
            }
        }
        assert_eq!(owners.len(), 1);
        let _client = connect_at(&run).expect("winner is reachable");
        assert!(owners[0].accept().is_ok());
    }

    const CRASH_FIXTURE: &str = "HERDR_PORTS_TRANSPORT_CRASH_FIXTURE";
    const ENV_FIXTURE: &str = "HERDR_PORTS_TRANSPORT_ENV_FIXTURE";

    #[test]
    fn ports_transport_crash_fixture() {
        let Some(path) = std::env::var_os(CRASH_FIXTURE) else {
            return;
        };
        let _server = bind_at(Path::new(&path)).expect("crash fixture bind");
        // Do not run destructors: this reproduces OS descriptor cleanup after
        // an abrupt manager exit while retaining its on-disk socket and record.
        std::process::exit(0);
    }

    #[test]
    fn crash_record_is_reclaimed_only_after_the_listener_is_gone() {
        let fixture = Fixture::new();
        let run = fixture.run();
        let status = Command::new(std::env::current_exe().expect("test executable"))
            .arg("--exact")
            .arg("platform::ports_manager::tests::ports_transport_crash_fixture")
            .arg("--nocapture")
            .env(CRASH_FIXTURE, &run)
            .status()
            .expect("crash fixture process");
        assert!(status.success());
        assert_eq!(
            connect_at(&run).expect_err("dead socket").kind(),
            io::ErrorKind::ConnectionRefused
        );
        let server = bind_at(&run).expect("reclaim stale owned socket");
        let _client = connect_at(&run).expect("reconnected manager");
        assert!(server.accept().is_ok());
    }

    #[test]
    fn ports_transport_environment_fixture() {
        if std::env::var_os(ENV_FIXTURE).is_none() {
            return;
        }
        let output = isolated_command(Path::new("/usr/bin/env"))
            .stdout(Stdio::piped())
            .output()
            .expect("inspect child environment");
        assert!(output.status.success());
        let output = String::from_utf8(output.stdout).expect("environment output");
        let keys: Vec<_> = output
            .lines()
            .filter_map(|line| line.split_once('=').map(|(key, _)| key))
            .collect();
        assert!(keys.contains(&"HOME"));
        assert!(keys.contains(&"HERDR_HOME"));
        assert!(keys.contains(&"PATH"));
        assert!(keys.iter().all(|key| INHERITED_ENV.contains(key)));
        assert!(!keys.contains(&"SSH_AUTH_SOCK"));
        assert!(!keys.contains(&"HERDR_PORTS_SSH_IDENTITY"));
        assert!(!keys.contains(&"HERDR_SOCKET_PATH"));
    }

    #[test]
    fn manager_spawn_does_not_inherit_the_launchers_identity_or_session() {
        let status = Command::new(std::env::current_exe().expect("test executable"))
            .arg("--exact")
            .arg("platform::ports_manager::tests::ports_transport_environment_fixture")
            .arg("--nocapture")
            .env(ENV_FIXTURE, "1")
            .env("HOME", "/tmp")
            .env("HERDR_HOME", "/tmp/ports-home")
            .env("PATH", "/usr/bin:/bin")
            .env("SSH_AUTH_SOCK", "/tmp/example-agent")
            .env("HERDR_PORTS_SSH_IDENTITY", "/tmp/example-key")
            .env("HERDR_SOCKET_PATH", "/tmp/example-session")
            .status()
            .expect("environment fixture process");
        assert!(status.success());
    }

    #[test]
    fn a_live_record_is_not_reclaimed_even_if_the_lock_is_available() {
        let fixture = Fixture::new();
        let run = fixture.run();
        let directory = PrivateDir::open(&run, true).expect("private directory");
        let record = Record {
            token: random_token().expect("socket name"),
            socket: Identity { dev: 0, ino: 0 },
        };
        let name = record.socket_name().expect("socket name");
        let path = directory.socket_path(&name);
        let listener = UnixListener::bind(&path).expect("existing listener");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("socket permissions");
        let socket = directory
            .socket_identity(&name, true)
            .expect("socket identity");
        let published = publish(
            &directory,
            Record {
                token: record.token,
                socket,
            },
        )
        .expect("record");

        assert_eq!(
            bind_at(&run).err().expect("live listener").kind(),
            io::ErrorKind::AddrInUse
        );
        assert_eq!(
            directory
                .socket_identity(&name, true)
                .expect("original socket"),
            socket
        );
        assert_eq!(
            directory.read_current().expect("original record").identity,
            published.identity
        );
        assert!(listener.accept().is_ok());
    }

    #[test]
    fn unknown_record_and_socket_replacement_are_preserved() {
        let fixture = Fixture::new();
        let run = fixture.run();
        let directory = PrivateDir::open(&run, true).expect("private directory");
        let current = directory.path.join("current");
        fs::write(&current, b"unrelated user data").expect("unknown record");
        fs::set_permissions(&current, fs::Permissions::from_mode(0o600))
            .expect("record permissions");
        assert_eq!(
            bind_at(&run).err().expect("unknown record").kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            fs::read(&current).expect("preserved record"),
            b"unrelated user data"
        );
        fs::remove_file(&current).expect("remove fixture record");

        let server = bind_at(&run).expect("bind");
        let socket = server
            .directory
            .socket_path(&server.published.record.socket_name().expect("socket name"));
        fs::remove_file(&socket).expect("simulate replacement");
        fs::write(&socket, b"replacement").expect("replacement file");
        drop(server);
        assert_eq!(
            fs::read(&socket).expect("replacement survived"),
            b"replacement"
        );
        assert!(current.exists());
        assert!(bind_at(&run).is_err());
        assert_eq!(fs::read(&socket).expect("still preserved"), b"replacement");
    }

    #[test]
    fn linked_private_directory_is_rejected_without_changing_its_target() {
        let fixture = Fixture::new();
        let run = fixture.run();
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700).create(&run).expect("run directory");
        let target = fixture.0.join("target");
        builder.create(&target).expect("target directory");
        fs::write(target.join("keep"), b"keep").expect("sentinel");
        symlink(&target, run.join("ports-manager")).expect("directory symlink");
        assert!(bind_at(&run).is_err());
        assert_eq!(
            fs::read(target.join("keep")).expect("preserved target"),
            b"keep"
        );
    }

    #[test]
    fn linked_lock_and_record_do_not_modify_their_targets() {
        let fixture = Fixture::new();
        let run = fixture.run();
        let directory = PrivateDir::open(&run, true).expect("private directory");
        let target = fixture.0.join("user-file");
        fs::write(&target, b"keep").expect("sentinel");
        let lock = directory.path.join("lock");
        symlink(&target, &lock).expect("lock symlink");
        assert!(bind_at(&run).is_err());
        assert_eq!(fs::read(&target).expect("target unchanged"), b"keep");
        fs::remove_file(&lock).expect("remove fixture symlink");

        let current = directory.path.join("current");
        symlink(&target, current).expect("record symlink");
        assert!(bind_at(&run).is_err());
        assert_eq!(fs::read(&target).expect("target unchanged"), b"keep");
    }
}
