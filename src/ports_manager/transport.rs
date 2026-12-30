//! The manager's transport is local to this user and independent of Sessions.

#[cfg(windows)]
pub(super) use crate::platform::ports_manager::Stream;
use std::io;
#[cfg(unix)]
pub(super) use std::os::unix::net::UnixStream as Stream;

pub(super) use crate::platform::ports_manager::Server;

pub(super) fn connect() -> io::Result<Stream> {
    crate::platform::ports_manager::connect()
}

pub(super) fn bind() -> io::Result<Server> {
    crate::platform::ports_manager::bind()
}

pub(super) fn spawn() -> io::Result<()> {
    crate::platform::ports_manager::spawn()
}
