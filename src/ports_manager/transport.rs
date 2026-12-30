//! The manager's transport is local to this user and independent of Sessions.

use std::io;
use std::os::unix::net::UnixStream;

pub(super) use crate::platform::ports_manager::Server;

pub(super) fn connect() -> io::Result<UnixStream> {
    crate::platform::ports_manager::connect()
}

pub(super) fn bind() -> io::Result<Server> {
    crate::platform::ports_manager::bind()
}

pub(super) fn spawn() -> io::Result<()> {
    crate::platform::ports_manager::spawn()
}
