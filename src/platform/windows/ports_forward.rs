//! Windows OpenSSH -W accepts redirected byte pipes, not Winsock handles.
//! Each direction owns at most one buffered chunk. A full pipe cannot block
//! the reverse direction, cancellation, or the listener's accept loop.
use super::ChildPipe;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

struct Chunk {
    data: [u8; 16384],
    pos: usize,
    end: usize,
}

enum Progress {
    Pending,
    Moved,
    Eof,
}

impl Chunk {
    fn new() -> Self {
        Self {
            data: [0; 16384],
            pos: 0,
            end: 0,
        }
    }

    fn pump(&mut self, from: &mut impl Read, to: &mut impl Write) -> io::Result<Progress> {
        if self.pos == self.end {
            match from.read(&mut self.data) {
                Ok(0) => return Ok(Progress::Eof),
                Ok(n) => {
                    self.pos = 0;
                    self.end = n;
                }
                Err(e) if pending(&e) => return Ok(Progress::Pending),
                Err(e) => return Err(e),
            }
        }
        // Redirected SSH stdin can have a smaller quota than our read
        // buffer. PIPE_NOWAIT may make no progress on an oversized write.
        let end = self.end.min(self.pos + 4096);
        match to.write(&self.data[self.pos..end]) {
            Ok(0) => Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                self.pos += n;
                Ok(Progress::Moved)
            }
            Err(e) if pending(&e) => Ok(Progress::Pending),
            Err(e) => Err(e),
        }
    }
}

fn pending(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[derive(Default)]
struct Signals {
    cancelled: AtomicBool,
    exited: AtomicBool,
}

fn relay(mut socket: TcpStream, stdin: ChildPipe, stdout: ChildPipe, signals: &Signals) {
    let mut upload = Chunk::new();
    let mut download = Chunk::new();
    let mut input = Some(stdin);
    let mut output = Some(stdout);
    while !signals.cancelled.load(Ordering::Acquire) {
        let mut moved = false;
        let exited = signals.exited.load(Ordering::Acquire);
        if exited {
            input = None;
        }
        if let Some(pipe) = input.as_mut() {
            match upload.pump(&mut socket, pipe) {
                Ok(Progress::Moved) => moved = true,
                Ok(Progress::Pending) => {}
                // Drop just stdin. Servers can send the response after FIN.
                Ok(Progress::Eof) | Err(_) => input = None,
            }
        }
        if let Some(pipe) = output.as_mut() {
            match download.pump(pipe, &mut socket) {
                Ok(Progress::Moved) => moved = true,
                Ok(Progress::Pending) if !exited || download.pos < download.end => {}
                // No buffered tail and the direct child exited. A descendant
                // retaining stdout must not hold the TCP connection open.
                Ok(Progress::Eof | Progress::Pending) => {
                    let _ = socket.shutdown(Shutdown::Write);
                    output = None;
                }
                Err(_) => break,
            }
        }
        if input.is_none() && output.is_none() {
            break;
        }
        if !moved {
            thread::sleep(Duration::from_millis(2));
        }
    }
}

pub(crate) struct Bridge {
    signals: Arc<Signals>,
    worker: Option<JoinHandle<()>>,
    ended: Option<Instant>,
}

impl Bridge {
    pub(crate) fn start(child: &mut Child, socket: TcpStream) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        let input = ChildPipe::new_writer(child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?)?;
        let output = ChildPipe::new_reader(child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?)?;
        let signals = Arc::new(Signals::default());
        let worker_signals = signals.clone();
        let worker = thread::Builder::new()
            .name("herdr-ports-relay".into())
            .spawn(move || relay(socket, input, output, &worker_signals))?;
        Ok(Self {
            signals,
            worker: Some(worker),
            ended: None,
        })
    }

    pub(crate) fn draining(&self) -> bool {
        self.signals.exited.store(true, Ordering::Release);
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }

    // Windows OpenSSH can stall in redirected-stdio teardown. Allow normal
    // exit and error classification first, then reap only this SSH process.
    pub(crate) fn stalled(&mut self) -> bool {
        self.worker.as_ref().is_some_and(JoinHandle::is_finished)
            && self.ended.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(2)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.signals.cancelled.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
