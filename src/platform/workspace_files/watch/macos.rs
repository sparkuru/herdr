use super::{descend, Pending, LIMIT};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::Path;
use std::ptr;
use std::time::Instant;

const LOST: u32 = libc::NOTE_DELETE | libc::NOTE_RENAME | libc::NOTE_REVOKE;

pub(super) struct Source {
    queue: File,
    // Closing a vnode descriptor removes its filter.
    directories: Vec<File>,
}

impl Source {
    pub(super) fn new(root: &Path, paths: &[String]) -> io::Result<Self> {
        let base = root
            .strip_prefix("/")
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        // Same fixed Darwin aliases as workspace_files/macos.rs.
        let mut anchor = File::open("/")?;
        if matches!(
            base.iter().next().and_then(|p| p.to_str()),
            Some("tmp" | "var" | "etc")
        ) {
            anchor = descend(&anchor, Path::new("private"))?;
        }
        let root = descend(&anchor, base)?;
        // SAFETY: kqueue takes no arguments.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fresh descriptor, closed on any initialization failure.
        let queue = unsafe { File::from_raw_fd(fd) };
        // SAFETY: set the close-on-exec flag on our own queue.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut directories = Vec::with_capacity(paths.len());
        for path in paths {
            let dir = descend(&root, Path::new(path))?;
            let change = libc::kevent {
                ident: dir.as_raw_fd() as usize,
                filter: libc::EVFILT_VNODE,
                flags: libc::EV_ADD | libc::EV_CLEAR,
                fflags: LOST | libc::NOTE_WRITE | libc::NOTE_ATTRIB | libc::NOTE_LINK,
                data: 0,
                udata: ptr::null_mut(),
            };
            // SAFETY: one input change, no output list or retained pointers.
            if unsafe { libc::kevent(fd, &change, 1, ptr::null_mut(), 0, ptr::null()) } < 0 {
                return Err(io::Error::last_os_error());
            }
            directories.push(dir);
        }
        Ok(Self { queue, directories })
    }

    pub(super) fn poll(&mut self, pending: &mut Pending) -> io::Result<()> {
        // SAFETY: zero is valid for the integer and raw pointer fields.
        let mut events: [libc::kevent; LIMIT] = unsafe { std::mem::zeroed() };
        let timeout = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: output storage covers every registered filter. Zero timeout.
        let n = unsafe {
            libc::kevent(
                self.queue.as_raw_fd(),
                ptr::null(),
                0,
                events.as_mut_ptr(),
                LIMIT as i32,
                &timeout,
            )
        };
        if n < 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::Interrupted {
                Ok(())
            } else {
                Err(error)
            };
        }
        let now = Instant::now();
        for event in &events[..n as usize] {
            if event.flags & (libc::EV_ERROR | libc::EV_EOF) != 0 || event.fflags & LOST != 0 {
                pending.lost = true;
                break;
            }
            let index = self
                .directories
                .iter()
                .position(|dir| dir.as_raw_fd() as usize == event.ident)
                .ok_or(io::ErrorKind::InvalidData)?;
            pending.mark(index, now);
        }
        Ok(())
    }
}
