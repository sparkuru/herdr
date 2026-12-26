//! One non-recursive subscription on the file host. Events are hints only:
//! reauthorize each listing against the current pane, root and generation.
use std::io;
use std::path::{Component, Path};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
use self::windows as native;
#[cfg(target_os = "linux")]
use linux as native;
#[cfg(target_os = "macos")]
use macos as native;

const LIMIT: usize = 128;
const WINDOW: Duration = Duration::from_millis(300);

pub(crate) struct Watch {
    source: native::Source,
    paths: Vec<String>,
    pending: Pending,
}

impl Watch {
    /// Supply the authorized absolute root and slash-separated expanded paths.
    /// The root ("") is always included. Drop on hide or subscription change.
    pub(crate) fn new(root: &Path, directories: &[String]) -> io::Result<Self> {
        if !root.is_absolute()
            || root.components().any(|c| c == Component::ParentDir)
            || directories.len() > LIMIT
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut paths = vec![String::new()];
        for path in directories {
            if path.is_empty() {
                continue;
            }
            if !crate::remote_files::valid(path) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            if !paths.contains(path) {
                paths.push(path.clone());
            }
        }
        if paths.len() > LIMIT {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            source: native::Source::new(root, &paths)?,
            paths,
            pending: Pending::default(),
        })
    }

    /// Poll periodically even during a quiet interval to flush the trailing
    /// batch. Lost coverage returns all paths once, then BrokenPipe. Rebuild
    /// and resync on loss or error, with manual refresh if registration fails.
    pub(crate) fn poll(&mut self) -> io::Result<Vec<String>> {
        if self.pending.lost {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if let Err(error) = self.source.poll(&mut self.pending) {
            self.pending.lost = true;
            return Err(error);
        }
        Ok(self.pending.take(&self.paths, Instant::now()))
    }
}

#[derive(Default)]
struct Pending {
    dirty: u128,
    since: Option<Instant>,
    lost: bool,
}

impl Pending {
    fn mark(&mut self, index: usize, now: Instant) {
        self.dirty |= 1u128 << index;
        // A fixed window bounds latency even if every poll observes writes.
        self.since.get_or_insert(now);
    }

    fn take(&mut self, paths: &[String], now: Instant) -> Vec<String> {
        if self.lost {
            return paths.to_vec();
        }
        if self
            .since
            .is_none_or(|start| now.duration_since(start) < WINDOW)
        {
            return Vec::new();
        }
        self.since = None;
        let mut result = Vec::new();
        while self.dirty != 0 {
            let index = self.dirty.trailing_zeros() as usize;
            self.dirty &= self.dirty - 1;
            result.push(paths[index].clone());
        }
        result
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn descend(parent: &std::fs::File, path: &Path) -> io::Result<std::fs::File> {
    use std::ffi::CString;
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    let mut dir = parent.try_clone()?;
    for part in path.components() {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let name = CString::new(name.as_bytes())?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: one component relative to a live directory, no link traversal.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned a fresh descriptor.
        dir = unsafe { File::from_raw_fd(fd) };
    }
    Ok(dir)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod native {
    use super::*;

    pub(super) struct Source;

    impl Source {
        pub(super) fn new(_: &Path, _: &[String]) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub(super) fn poll(&mut self, _: &mut Pending) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
mod tests;
