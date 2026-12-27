//! Controller-side lease checks and native private callback endpoints.
use super::{Action, Link, Reply, Ticket};
use crate::ipc::LocalStream;
use std::io;
use std::path::PathBuf;

impl Ticket {
    pub(crate) fn supports_callbacks(&self) -> bool {
        self.callback_home.as_deref() == Some(crate::integration::callback::home().as_str())
    }
}

impl Link {
    // Cross-session import must check supports_callbacks before transfer
    // and bind only after the host confirms this controller.
    pub(crate) fn bind_callbacks(&self) -> io::Result<()> {
        if !self.owned || !self.ticket.supports_callbacks() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let socket = std::path::absolute(crate::api::socket_path())?
            .into_os_string()
            .into_string()
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        #[cfg(unix)]
        let mut state = self.pump.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(windows)]
        let mut state = self.proxy.lock();
        let controller = state
            .controller
            .as_mut()
            .ok_or(io::ErrorKind::NotConnected)?;
        match controller.call(Action::BindCallbacks {
            home: crate::integration::callback::home(),
            socket,
        })? {
            Reply::Ok => Ok(()),
            _ => Err(io::Error::other("host rejected callback route")),
        }
    }

    pub(crate) fn accepts_callback(&self, id: &str, address: &str) -> bool {
        if !self.owned || !self.ticket.supports_callbacks() {
            return false;
        }
        let (ticket, connection) = {
            #[cfg(unix)]
            let state = self.pump.lock().unwrap_or_else(|e| e.into_inner());
            #[cfg(windows)]
            let state = self.proxy.lock();
            let Some(c) = &state.controller else {
                return false;
            };
            (c.ticket.clone(), c.connection)
        };
        address == crate::integration::callback::address(&ticket.instance, ticket.generation, id)
            && ticket.inspect().is_ok_and(|s| {
                s.owner == Some(connection) && s.generation == ticket.generation && s.exit.is_none()
            })
    }
}

#[derive(Default)]
pub(crate) struct Endpoint {
    #[cfg(unix)]
    directory: Option<PathBuf>,
}

#[cfg(unix)]
impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Some(dir) = &self.directory {
            let _ = std::fs::remove_file(dir.join("api"));
            let _ = std::fs::remove_dir(dir);
        }
    }
}

impl Endpoint {
    #[cfg(unix)]
    pub(crate) fn listen(
        &mut self,
        key: &str,
        control: &std::path::Path,
    ) -> io::Result<(
        impl Fn() -> io::Result<LocalStream> + Send + 'static,
        PathBuf,
    )> {
        use interprocess::local_socket::traits::Listener as _;
        use std::os::unix::fs::DirBuilderExt as _;
        // Use the control socket's checked directory, independent of the
        // child cwd and of any inherited API path override.
        let mut directory = control
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?
            .join(format!("cb-{}", &key[..32]));
        // Native Python and Node clients cannot use our long-path shim.
        if directory.join("api").as_os_str().len() >= 108 {
            directory = PathBuf::from(format!("/tmp/herdr-{key}"));
        }
        std::fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let path = directory.join("api");
        self.directory = Some(directory);
        let listener = crate::ipc::bind_private_local_listener(&path)?;
        crate::ipc::restrict_socket_permissions(&path, 0o600)?;
        Ok((move || listener.accept(), path))
    }

    #[cfg(windows)]
    pub(crate) fn listen(
        &mut self,
        key: &str,
        _control: &std::path::Path,
    ) -> io::Result<(
        impl Fn() -> io::Result<LocalStream> + Send + 'static,
        PathBuf,
    )> {
        let path = PathBuf::from(format!("herdr-callback-{key}"));
        let listener = crate::platform::PrivateLocalListener::bind(&path)?;
        Ok((move || listener.accept(), path))
    }
}
