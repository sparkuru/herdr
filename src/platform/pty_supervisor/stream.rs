//! Output only. The actor still sends input through the server's ordered
//! pump. Neither the master nor a controller socket crosses this boundary.
use super::{Session, CHUNK};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;

pub(super) struct Stream {
    peer: OwnedFd,
    actor: OwnedFd,
    pub(super) paused: bool,
    closed: bool,
}

pub(super) fn queued(fd: &impl AsRawFd) -> io::Result<usize> {
    let mut n: libc::c_int = 0;
    if unsafe { libc::ioctl(fd.as_raw_fd(), libc::FIONREAD, &mut n) } < 0 {
        return Err(io::Error::last_os_error());
    }
    usize::try_from(n).map_err(io::Error::other)
}

impl Stream {
    pub(super) fn receive(socket: &UnixStream) -> io::Result<Self> {
        let mut fds = crate::server::handoff::recv_fd_batch(socket, 2)?
            .into_iter()
            // SAFETY: recvmsg installed fresh descriptors owned by this batch.
            .map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
        let peer = fds.next().ok_or(io::ErrorKind::UnexpectedEof)?;
        let actor = fds.next().ok_or(io::ErrorKind::UnexpectedEof)?;
        Ok(Self {
            peer,
            actor,
            paused: false,
            closed: false,
        })
    }
}

impl Session {
    // The sole writer knows exactly how many bytes it submitted. Subtract
    // unread bytes just as the legacy pump does, including at a pause fence.
    pub(super) fn stream_ack(&mut self) -> io::Result<u64> {
        let stream = self.stream.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        let ack = self
            .cursor
            .checked_sub(queued(&stream.actor)? as u64)
            .ok_or(io::ErrorKind::InvalidData)?;
        if !self.acknowledge(ack) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(ack)
    }

    pub(super) fn stream_writable(&self) -> Option<i32> {
        let stream = self.stream.as_ref()?;
        (!stream.paused && self.cursor < self.state.end).then(|| stream.peer.as_raw_fd())
    }

    pub(super) fn flush_stream(&mut self) -> io::Result<()> {
        let Some(stream) = &self.stream else {
            return Ok(());
        };
        if stream.paused || stream.closed {
            return Ok(());
        }
        if self.cursor != self.state.retained {
            self.stream_ack()?;
        }
        let stream = self.stream.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        if self.cursor < self.state.end {
            let start = (self.cursor - self.state.retained) as usize;
            let (front, back) = self.output.as_slices();
            let bytes = if start < front.len() {
                &front[start..]
            } else {
                &back[start - front.len()..]
            };
            // SAFETY: the slice stays live through send. Never block the
            // supervisor, even if the supplied fd has blocking file flags.
            let sent = unsafe {
                libc::send(
                    stream.peer.as_raw_fd(),
                    bytes.as_ptr().cast(),
                    bytes.len().min(CHUNK),
                    libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                )
            };
            if sent < 0 {
                let err = io::Error::last_os_error();
                if super::retryable(&err) {
                    return Ok(());
                }
                return Err(err);
            }
            self.cursor += sent as u64;
        }
        if self.eof && self.cursor == self.state.end {
            // The actor drains queued bytes before observing EOF. The pump
            // observes the same half-close via POLLRDHUP without reading.
            if unsafe { libc::shutdown(stream.peer.as_raw_fd(), libc::SHUT_WR) } < 0 {
                return Err(io::Error::last_os_error());
            }
            stream.closed = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{control, Action, Peer, Reply, Request, Status, FRAME, WINDOW};
    use super::*;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    fn fixture() -> (Session, UnixStream) {
        let (mut sender, receiver) = UnixStream::pair().unwrap();
        sender
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        receiver.set_nonblocking(true).unwrap();
        let (actor, peer) = UnixStream::pair().unwrap();
        actor.set_nonblocking(true).unwrap();
        let mut session = Session {
            callbacks: Default::default(),
            master: File::options().write(true).open("/dev/null").unwrap(),
            state: Status {
                connection: 1,
                owner: Some(1),
                generation: 1,
                pid: 42,
                rows: 24,
                cols: 80,
                retained: 0,
                end: 0,
                written: 0,
                exit: None,
            },
            output: Default::default(),
            stream: None,
            history: Default::default(),
            waiting: false,
            truncated: false,
            boundary: Default::default(),
            masking: None,
            cursor: 0,
            eof: false,
            detached: Instant::now(),
            stopping: None,
        };
        let mut owner = Peer::new(1, receiver);
        let key = [7u8; 16];
        let packet = control::packet::<FRAME>((key, control(Action::StartStream))).unwrap();
        sender.write_all(&packet).unwrap();
        // Header, authenticated body, then exactly one descriptor batch.
        owner.service(&mut session, &[], key).unwrap();
        owner.service(&mut session, &[], key).unwrap();
        assert!(matches!(
            control::receive::<FRAME, Reply>(&sender).unwrap(),
            Reply::Ok
        ));
        assert!(session.stream.is_none());
        crate::server::handoff::send_fd_batch(&sender, &[peer.as_raw_fd(), actor.as_raw_fd()])
            .unwrap();
        owner.service(&mut session, &[], key).unwrap();
        assert!(matches!(
            control::receive::<FRAME, Reply>(&sender).unwrap(),
            Reply::Ok
        ));
        (session, actor)
    }

    fn control(action: Action) -> Request {
        Request::Control {
            generation: 1,
            action,
        }
    }

    #[test]
    fn pty_supervisor_stream_rejects_bad_fd_counts_without_retaining_handles() {
        for count in [0, 1, 3, 16] {
            let (mut sender, receiver) = UnixStream::pair().unwrap();
            let (passed, mut witness) = UnixStream::pair().unwrap();
            witness.set_nonblocking(true).unwrap();
            if count == 0 {
                sender.write_all(b"F").unwrap();
            } else {
                crate::server::handoff::send_fd_batch(&sender, &vec![passed.as_raw_fd(); count])
                    .unwrap();
            }
            drop(passed);
            assert!(Stream::receive(&receiver).is_err());
            // EOF proves every copy was closed, independent of other tests'
            // concurrent file descriptor usage.
            assert_eq!(witness.read(&mut [0]).unwrap(), 0);
        }
    }

    #[test]
    fn pty_supervisor_stream_ack_before_input_and_transfer_unread_suffix() {
        let (mut host, mut actor) = fixture();
        host.output.extend(b"querytail");
        host.state.end = 9;
        host.flush_stream().unwrap();
        let mut query = [0; 5];
        actor.read_exact(&mut query).unwrap();
        assert_eq!(&query, b"query");
        let write = control(Action::Write {
            offset: 0,
            bytes: vec![1],
        });
        assert!(matches!(host.handle(1, write, &[]), Reply::Written(1)));
        assert_eq!(host.state.retained, 5);
        let pause = control(Action::StreamPosition { paused: true });
        assert!(matches!(host.handle(1, pause, &[]), Reply::Position(5)));
        host.output.extend(b"later");
        host.state.end += 5;
        host.flush_stream().unwrap();
        assert_eq!(queued(&actor).unwrap(), 4);

        let (socket, _client) = UnixStream::pair().unwrap();
        let mut target = Peer::new(2, socket);
        target.authenticated = true;
        let transfer = control(Action::TransferBuffered {
            target: 2,
            cursor: 5,
        });
        assert!(matches!(
            host.handle(1, transfer, &[target]),
            Reply::State(_)
        ));
        assert!(host.stream.is_none());
        assert!(matches!(
            host.read(5),
            Reply::Output { offset: 5, bytes } if bytes == b"taillater"
        ));
        let resume = control(Action::StreamPosition { paused: false });
        assert!(matches!(host.handle(1, resume, &[]), Reply::Stale));
    }

    #[test]
    fn pty_supervisor_stream_backpressure_resume_and_eof_preserve_bytes() {
        let (mut host, mut actor) = fixture();
        let expected: Vec<_> = (0..WINDOW).map(|i| (i % 251) as u8).collect();
        host.output.extend(&expected);
        host.state.end = WINDOW as u64;
        host.eof = true;
        for _ in 0..WINDOW / CHUNK + 2 {
            host.flush_stream().unwrap();
        }
        assert_eq!(host.state.retained, 0);
        assert_eq!(host.output.len(), WINDOW);
        let pause = control(Action::StreamPosition { paused: true });
        assert!(matches!(host.handle(1, pause, &[]), Reply::Position(0)));
        let mut received = Vec::new();
        let mut buf = [0; 8192];
        while let Ok(n) = actor.read(&mut buf) {
            if n == 0 {
                break;
            }
            received.extend_from_slice(&buf[..n]);
        }
        host.flush_stream().unwrap();
        assert_eq!(queued(&actor).unwrap(), 0);
        let resume = control(Action::StreamPosition { paused: false });
        assert!(matches!(
            host.handle(1, resume, &[]),
            Reply::Position(n) if n == received.len() as u64
        ));
        loop {
            host.flush_stream().unwrap();
            let n = actor.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            received.extend_from_slice(&buf[..n]);
        }
        assert_eq!(received, expected);
    }
}
