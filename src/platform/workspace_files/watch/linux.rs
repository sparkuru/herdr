use super::{descend, Pending};
use std::collections::HashMap;
use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::Path;
use std::time::Instant;

const MASK: u32 = libc::IN_ONLYDIR
    | libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_ATTRIB
    | libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;
const LOST: u32 = libc::IN_Q_OVERFLOW
    | libc::IN_IGNORED
    | libc::IN_UNMOUNT
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

pub(super) struct Source {
    queue: File,
    indices: HashMap<i32, usize>,
}

impl Source {
    pub(super) fn new(root: &Path, paths: &[String]) -> io::Result<Self> {
        let base = root
            .strip_prefix("/")
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let root = descend(&File::open("/")?, base)?;
        // SAFETY: valid flags, no borrowed storage.
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the new descriptor owns the queue and all its registrations.
        let queue = unsafe { File::from_raw_fd(fd) };
        let mut indices = HashMap::new();
        for (index, path) in paths.iter().enumerate() {
            let dir = descend(&root, Path::new(path))?;
            // Only follow our own pinned descriptor, never reopen a user path.
            let name = CString::new(format!("/proc/self/fd/{}", dir.as_raw_fd()))?;
            // SAFETY: both descriptors and the terminated string remain live.
            let wd = unsafe { libc::inotify_add_watch(fd, name.as_ptr(), MASK) };
            if wd < 0 {
                return Err(io::Error::last_os_error());
            }
            if indices.insert(wd, index).is_some() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        Ok(Self { queue, indices })
    }

    pub(super) fn poll(&mut self, pending: &mut Pending) -> io::Result<()> {
        let mut buffer = [0u8; 16384];
        let now = Instant::now();
        // Bound work even if producers refill the queue faster than we drain.
        for _ in 0..4 {
            let count = match self.queue.read(&mut buffer) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            self.consume(&buffer[..count], pending, now)?;
            if pending.lost {
                break;
            }
        }
        Ok(())
    }

    fn consume(&self, mut bytes: &[u8], pending: &mut Pending, now: Instant) -> io::Result<()> {
        while !bytes.is_empty() {
            let Some((header, tail)) = bytes.split_at_checked(size_of::<libc::inotify_event>())
            else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            // SAFETY: a complete fixed integer header, possibly unaligned.
            let event = unsafe {
                header
                    .as_ptr()
                    .cast::<libc::inotify_event>()
                    .read_unaligned()
            };
            if event.mask & LOST != 0 {
                pending.lost = true;
                break;
            }
            let Some(&index) = self.indices.get(&event.wd) else {
                pending.lost = true;
                break;
            };
            pending.mark(index, now);
            bytes = tail
                .get(event.len as usize..)
                .ok_or(io::ErrorKind::InvalidData)?;
        }
        Ok(())
    }
}

#[test]
fn workspace_files_watch_queue_overflow_invalidates_every_directory() {
    let source = Source {
        queue: File::open("/").unwrap(),
        indices: HashMap::from([(1, 0)]),
    };
    let now = Instant::now();
    let mut pending = Pending::default();
    let mut bytes = [0u8; size_of::<libc::inotify_event>()];
    bytes[..4].copy_from_slice(&1i32.to_ne_bytes());
    bytes[4..8].copy_from_slice(&libc::IN_MODIFY.to_ne_bytes());
    source.consume(&bytes, &mut pending, now).unwrap();
    assert!(!pending.lost);
    bytes[..4].copy_from_slice(&(-1i32).to_ne_bytes());
    bytes[4..8].copy_from_slice(&libc::IN_Q_OVERFLOW.to_ne_bytes());
    source.consume(&bytes, &mut pending, now).unwrap();
    assert_eq!(pending.take(&[String::new(), "a".into()], now), ["", "a"]);
}
