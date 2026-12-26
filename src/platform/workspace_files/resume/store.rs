use super::*;
use serde::de::DeserializeOwned;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
const TTL: Duration = Duration::from_secs(3600);
const LIMIT: u64 = 64 << 20;

// Linux pins the private directory for the lifetime of the lock. Separate
// opens conflict across both connections and overlapping server generations.
pub(crate) struct Store {
    _lock: File,
    path: PathBuf,
}

#[cfg(target_os = "linux")]
mod native {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    pub(crate) fn key() -> io::Result<Commitment> {
        let mut bytes = [0; 32];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn lock(path: &Path) -> io::Result<Store> {
        let file = super::super::super::upload::directory(path)?;
        let meta = file.metadata()?;
        // SAFETY: geteuid has no parameters or memory requirements.
        if meta.uid() != unsafe { libc::geteuid() } || meta.permissions().mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        file.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => {
                io::Error::new(io::ErrorKind::WouldBlock, "Transfer in use")
            }
            std::fs::TryLockError::Error(error) => error,
        })?;
        let path = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        Ok(Store { path, _lock: file })
    }

    pub(super) fn file(path: &Path, create: bool) -> io::Result<File> {
        let handle = File::options()
            .read(true)
            .write(true)
            .create_new(create)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let meta = handle.metadata()?;
        // SAFETY: geteuid has no parameters or memory requirements.
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
        {
            return Err(changed());
        }
        Ok(handle)
    }

    fn mkdir(path: &Path) -> io::Result<()> {
        match super::super::super::private_directory(path) {
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            result => result,
        }
    }

    fn sweep(base: &Path, exclude: Option<&Path>) -> io::Result<usize> {
        let mut count = 0;
        for entry in std::fs::read_dir(base)?.take(256).flatten() {
            let name = entry.file_name();
            if name.len() != 43
                || !name
                    .as_encoded_bytes()
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
            {
                continue;
            }
            count += 1;
            if Some(entry.path().as_path()) != exclude {
                if let Ok(store) = lock(&entry.path()) {
                    if store.expired()? || !store.path.join("plan").try_exists()? {
                        store.clear()?;
                        if std::fs::remove_dir(entry.path()).is_ok() {
                            count -= 1;
                        }
                    }
                }
            }
        }
        Ok(count)
    }

    pub(super) fn collect(base: &Path) {
        if let Ok(_guard) = lock(base) {
            if let Err(error) = sweep(base, None) {
                tracing::warn!(%error, "transfer recovery cleanup failed");
            }
        }
    }

    pub(super) fn open(base: &Path, id: Commitment, create: bool) -> io::Result<Store> {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
        std::fs::create_dir_all(base.parent().ok_or_else(changed)?)?;
        mkdir(base)?;
        let _guard = lock(base)?;
        let path = base.join(URL_SAFE_NO_PAD.encode(id));
        let count = sweep(base, Some(&path))?;
        if create && !path.try_exists()? {
            if count >= 64 {
                return Err(io::Error::other("Too many suspended transfers"));
            }
            mkdir(&path)?;
        }
        let store = lock(&path)?;
        if store.expired()? {
            store.clear()?;
            if !create {
                return Err(io::Error::other("Transfer expired"));
            }
        }
        Ok(store)
    }
}

#[cfg(not(target_os = "linux"))]
mod native {
    use super::*;
    pub(crate) fn key() -> io::Result<Commitment> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub(super) fn file(_: &Path, _: bool) -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub(super) fn open(_: &Path, _: Commitment, _: bool) -> io::Result<Store> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
pub(crate) use native::key;

impl Store {
    // Periodic cleanup also covers a server restarted without a returning
    // client. Locked jobs are never collected, including during handoff.
    pub(crate) fn start_cleanup() {
        #[cfg(target_os = "linux")]
        tokio::spawn(async {
            loop {
                let _ = tokio::task::spawn_blocking(|| {
                    let state = crate::config::state_dir();
                    for name in ["transfer-server-v1", "transfer-client-v1"] {
                        native::collect(&state.join(name));
                    }
                })
                .await;
                tokio::time::sleep(Duration::from_secs(300)).await;
            }
        });
    }

    pub(crate) fn open(server: bool, id: Commitment, create: bool) -> io::Result<Self> {
        let base = crate::config::state_dir().join(if server {
            "transfer-server-v1"
        } else {
            "transfer-client-v1"
        });
        native::open(&base, id, create)
    }

    #[cfg(target_os = "linux")]
    fn expired(&self) -> io::Result<bool> {
        let age = self
            ._lock
            .metadata()?
            .modified()?
            .elapsed()
            .map_err(io::Error::other)?;
        Ok(age > TTL)
    }

    pub(crate) fn get<T: DeserializeOwned>(&self, name: &str) -> io::Result<Option<T>> {
        let mut file = match native::file(&self.path.join(name), false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        if file.metadata()?.len() > LIMIT {
            return Err(changed());
        }
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        serde_json::from_slice(&data)
            .map(Some)
            .map_err(io::Error::other)
    }

    pub(crate) fn put(&self, name: &str, value: &impl Serialize) -> io::Result<()> {
        let data = serde_json::to_vec(value).map_err(io::Error::other)?;
        if data.len() as u64 > LIMIT {
            return Err(changed());
        }
        self.remove("next")?;
        let path = self.path.join("next");
        let mut file = native::file(&path, true)?;
        file.write_all(&data)?;
        // Atomic for process failure. Publication separately syncs the final file.
        std::fs::rename(path, self.path.join(name))
    }

    pub(crate) fn remove(&self, name: &str) -> io::Result<()> {
        match std::fs::remove_file(self.path.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub(crate) fn clear(&self) -> io::Result<()> {
        for name in ["plan", "cursor", "stream", "bytes", "next"] {
            self.remove(name)?;
        }
        Ok(())
    }

    pub(super) fn spool(&self, create: bool) -> io::Result<File> {
        native::file(&self.path.join("bytes"), create)
    }

    #[cfg(test)]
    pub(crate) fn test_open(base: &Path, create: bool) -> io::Result<Self> {
        native::open(base, [9; 32], create)
    }
}
