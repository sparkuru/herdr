#![cfg(all(unix, herdr_pty_supervisor))]

#[path = "../src/platform/pty_supervisor/control.rs"]
// The launch decoder runs only in the real helper binary.
#[allow(dead_code)]
mod control;
use control::{Action, Connection, Instance, Reply, Request, Status, WINDOW};
use portable_pty::CommandBuilder;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

fn eventually<T>(mut action: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(result) = action() {
            return result;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "timed out");
        sleep(Duration::from_millis(10));
    }
}

struct Fixture {
    dir: PathBuf,
    socket: PathBuf,
    key: Instance,
    child: Child,
}

impl Fixture {
    fn start(script: &str) -> Self {
        let mut id = [0; 8];
        fs::File::open("/dev/urandom")
            .unwrap()
            .read_exact(&mut id)
            .unwrap();
        let dir = PathBuf::from(format!("/tmp/herdr-pty-{:x}", u64::from_ne_bytes(id)));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let socket = dir.join("control");
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", script]);
        command.cwd(&dir);
        let (child, key) = control::spawn(
            Path::new(env!("CARGO_BIN_EXE_herdr")),
            &socket,
            &command,
            24,
            80,
        )
        .unwrap();
        let mut fixture = Self {
            dir,
            socket,
            key,
            child,
        };
        eventually(|| {
            assert!(fixture.child.try_wait().unwrap().is_none());
            Connection::connect(&fixture.socket, fixture.key)
                .ok()
                .map(drop)
        });
        fixture
    }

    fn connect(&self) -> Connection {
        Connection::connect(&self.socket, self.key).unwrap()
    }

    fn wait(&mut self) {
        assert!(eventually(|| self.child.try_wait().unwrap()).success());
        assert!(!self.socket.exists());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            // The unreaped test child owns this PID. Give its subreaper a chance
            // to clean up even when an assertion unwinds.
            unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
            let _ = self.child.wait();
        }
        let _ = fs::remove_file(self.dir.join("ready"));
        let _ = fs::remove_dir(&self.dir);
    }
}

fn state(reply: Reply) -> Status {
    match reply {
        Reply::State(status) => status,
        other => panic!("expected status, got {other:?}"),
    }
}

fn status(c: &mut Connection) -> Status {
    state(c.call(Request::Status).unwrap())
}

fn claim(c: &mut Connection, expected: u64, cursor: u64) -> Status {
    state(c.call(Request::Claim { expected, cursor }).unwrap())
}

fn act(c: &mut Connection, generation: u64, action: Action) -> Reply {
    c.call(Request::Control { generation, action }).unwrap()
}

fn input(offset: u64, bytes: &[u8]) -> Action {
    Action::Write {
        offset,
        bytes: bytes.to_vec(),
    }
}

fn until(c: &mut Connection, generation: u64, cursor: &mut u64, marker: &str) -> String {
    let mut text = String::new();
    eventually(|| {
        match act(c, generation, Action::Read { ack: *cursor }) {
            Reply::Output { offset, bytes } => {
                assert_eq!(offset, *cursor);
                *cursor += bytes.len() as u64;
                text.push_str(std::str::from_utf8(&bytes).unwrap());
            }
            other => panic!("missing {marker:?}: {other:?} after {text:?}"),
        }
        text.contains(marker).then_some(())
    });
    text
}

// Run the same test executable as a disposable controller. It has no master FD
// and never sends a release request. The parent kills only its own verified child.
#[test]
fn pty_supervisor_controller_process() {
    let Some(dir) = std::env::var_os("HERDR_TEST_PTY_CONTROLLER") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let mut key = [0; 16];
    std::io::stdin().read_exact(&mut key).unwrap();
    let mut c = Connection::connect(&dir.join("control"), key).unwrap();
    let initial = claim(&mut c, 0, 0);
    let mut cursor = 0;
    let text = until(&mut c, initial.generation, &mut cursor, "READY");
    assert!(text.contains(&format!("pid={}", initial.pid)));
    // Mirror the real pump's consumption barrier before forwarding input.
    assert!(matches!(
        act(&mut c, 1, Action::Acknowledge { ack: cursor }),
        Reply::Ok
    ));
    assert!(matches!(
        act(&mut c, 1, input(0, b"once\n")),
        Reply::Written(5)
    ));
    fs::write(
        dir.join("ready"),
        format!("{} {cursor}", std::process::id()),
    )
    .unwrap();
    sleep(Duration::from_secs(15));
    panic!("parent failed to terminate test controller");
}

#[test]
fn pty_supervisor_crash_preserves_shell_tty_child_and_offsets() {
    let mut f = Fixture::start(
        r#"
        stty -echo
        sleep 120 & job=$!
        value=preserved
        echo "pid=$$ READY"
        count=0
        while read -r line; do
            count=$((count+1))
            echo "$line $count $$ $value $job $(tty) $(stty size) END"
        done
    "#,
    );
    let mut owner = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "pty_supervisor_controller_process"])
        .env("HERDR_TEST_PTY_CONTROLLER", &f.dir)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    owner.stdin.take().unwrap().write_all(&f.key).unwrap();
    let ready = eventually(|| {
        assert!(owner.try_wait().unwrap().is_none());
        let text = fs::read_to_string(f.dir.join("ready")).ok()?;
        let (pid, cursor) = text.split_once(' ')?;
        Some((pid.parse::<u32>().ok()?, cursor.parse::<u64>().ok()?))
    });
    assert_eq!(ready.0, owner.id());
    let mut c = f.connect();
    let before = status(&mut c);
    let tty = fs::read_link(format!("/proc/{}/fd/0", before.pid)).unwrap();
    assert!(tty.starts_with("/dev/pts"));
    assert!(matches!(
        c.call(Request::Claim {
            expected: 1,
            cursor: ready.1
        }),
        Ok(Reply::Busy)
    ));
    owner.kill().unwrap();
    owner.wait().unwrap();
    let detached = eventually(|| {
        let s = status(&mut c);
        s.owner.is_none().then_some(s)
    });
    assert_eq!(detached.retained, ready.1);
    let mut cursor = detached.retained;
    let after = claim(&mut c, 1, cursor);
    let Reply::Output { offset, bytes } = act(&mut c, 2, Action::History) else {
        panic!("missing acknowledged history after controller crash");
    };
    assert_eq!(offset, 0);
    assert_eq!(bytes.len() as u64, cursor);
    assert!(std::str::from_utf8(&bytes).unwrap().contains("READY"));
    assert_eq!(
        (after.generation, after.pid, after.written),
        (2, before.pid, 5)
    );
    assert!(matches!(act(&mut c, 2, input(0, b"once\n")), Reply::Stale));
    let first = until(&mut c, 2, &mut cursor, "END");
    let first = first.trim();
    let job: u32 = first.split_whitespace().nth(4).unwrap().parse().unwrap();
    let identity = format!("{} preserved {job} {}", before.pid, tty.display());
    assert_eq!(first, format!("once 1 {identity} 24 80 END"));
    assert!(Path::new(&format!("/proc/{job}")).exists());
    assert!(matches!(
        act(&mut c, 2, Action::Resize { rows: 31, cols: 91 }),
        Reply::Ok
    ));
    assert!(matches!(
        act(&mut c, 2, input(5, b"twice\n")),
        Reply::Written(11)
    ));
    assert_eq!(
        until(&mut c, 2, &mut cursor, "END").trim(),
        format!("twice 2 {identity} 31 91 END")
    );
    assert!(matches!(act(&mut c, 2, Action::Stop), Reply::Ok));
    f.wait();
    for pid in [before.pid, job] {
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }
}

#[test]
fn pty_supervisor_transfer_fences_old_owner_and_rejects_foreign_instance() {
    let mut f = Fixture::start("stty -echo; echo READY; exec cat");
    let mut old = f.connect();
    let start = claim(&mut old, 0, 0);
    assert_eq!(
        fs::metadata(&f.socket).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut foreign = f.key;
    foreign[0] ^= 1;
    let mut wrong = Connection::connect(&f.socket, foreign).unwrap();
    assert!(wrong.call(Request::Status).is_err());
    let mut slow = UnixStream::connect(&f.socket).unwrap();
    slow.write_all(&[0, 0]).unwrap();
    let mut oversized = UnixStream::connect(&f.socket).unwrap();
    oversized
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    oversized.write_all(&u32::MAX.to_be_bytes()).unwrap();
    assert_eq!(oversized.read(&mut [0]).unwrap(), 0);
    // A partial header must not stall another controller.
    let mut cursor = 0;
    until(&mut old, 1, &mut cursor, "READY");
    let mut next = f.connect();
    let target = status(&mut next).connection;
    assert!(matches!(act(&mut next, 1, Action::Stop), Reply::Stale));
    assert!(matches!(
        act(&mut old, 1, Action::Transfer { target: 0, cursor }),
        Reply::Invalid
    ));
    assert_eq!(status(&mut old).owner, Some(start.connection));
    let _receipt = act(&mut old, 1, Action::Transfer { target, cursor });
    let committed = status(&mut next);
    assert_eq!((committed.owner, committed.generation), (Some(target), 2));
    assert!(matches!(
        act(&mut old, 1, input(0, b"wrong\n")),
        Reply::Stale
    ));
    assert!(matches!(act(&mut old, 2, Action::Stop), Reply::Stale));
    assert!(matches!(act(&mut next, 1, Action::Stop), Reply::Stale));
    assert!(matches!(
        act(&mut next, 2, input(0, b"right\n")),
        Reply::Written(6)
    ));
    assert_eq!(until(&mut next, 2, &mut cursor, "right").trim(), "right");
    assert!(matches!(act(&mut next, 2, Action::Stop), Reply::Ok));
    f.wait();
}

#[test]
fn pty_supervisor_detached_backpressure_replay_and_normal_exit() {
    let mut f = Fixture::start(&format!(
        "head -c {} /dev/zero; printf DONE; exit 17",
        WINDOW + 100_000
    ));
    let mut first = f.connect();
    let initial = claim(&mut first, 0, 0);
    drop(first);
    let mut c = f.connect();
    eventually(|| {
        let snapshot = status(&mut c);
        assert_eq!(snapshot.retained, 0);
        assert!(snapshot.end <= WINDOW as u64);
        assert!(snapshot.exit.is_none());
        (snapshot.owner.is_none() && snapshot.end == WINDOW as u64).then_some(())
    });
    assert!(matches!(
        c.call(Request::Claim {
            expected: 0,
            cursor: 0
        }),
        Ok(Reply::Stale)
    ));
    assert!(matches!(
        c.call(Request::Claim {
            expected: 1,
            cursor: u64::MAX
        }),
        Ok(Reply::Invalid)
    ));
    let current = claim(&mut c, 1, 0);
    assert_eq!(initial.pid, current.pid);
    let mut cursor = 0;
    let text = until(&mut c, 2, &mut cursor, "DONE");
    assert_eq!(text.len(), WINDOW + 100_004);
    assert!(text.as_bytes()[..WINDOW + 100_000].iter().all(|b| *b == 0));
    let exit = eventually(|| status(&mut c).exit);
    assert_eq!(exit, (17, None));
    f.wait();
    assert!(!Path::new(&format!("/proc/{}", initial.pid)).exists());
}

#[test]
fn pty_supervisor_single_winner_and_lost_transfer_receipt() {
    let mut f = Fixture::start("exec cat");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let contenders = [f.connect(), f.connect()].map(|mut peer| {
        let start = barrier.clone();
        std::thread::spawn(move || {
            start.wait();
            let reply = peer
                .call(Request::Claim {
                    expected: 0,
                    cursor: 0,
                })
                .unwrap();
            (peer, reply)
        })
    });
    let results = contenders.map(|thread| thread.join().unwrap());
    assert_eq!(
        results
            .iter()
            .filter(|(_, r)| matches!(r, Reply::State(_)))
            .count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .filter(|(_, r)| matches!(r, Reply::Stale))
            .count(),
        1
    );
    drop(results);

    let mut next = f.connect();
    let target = eventually(|| {
        let s = status(&mut next);
        s.owner.is_none().then_some(s.connection)
    });
    // Use the wire directly to leave the commit response unread. The importer
    // must be able to decide ownership without any message from the exporter.
    let mut exporter = UnixStream::connect(&f.socket).unwrap();
    exporter
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let send = |sock: &mut UnixStream, request: Request| {
        let frame = control::packet::<{ control::FRAME }>((f.key, request)).unwrap();
        sock.write_all(&frame).unwrap();
    };
    send(
        &mut exporter,
        Request::Claim {
            expected: 1,
            cursor: 0,
        },
    );
    let mut header = [0; 4];
    exporter.read_exact(&mut header).unwrap();
    let len = u32::from_be_bytes(header) as usize;
    assert!(len <= control::FRAME);
    let mut data = vec![0; len];
    exporter.read_exact(&mut data).unwrap();
    let owner = state(control::decode::<{ control::FRAME }, Reply>(&data).unwrap());
    send(
        &mut exporter,
        Request::Control {
            generation: owner.generation,
            action: Action::Transfer { target, cursor: 0 },
        },
    );
    eventually(|| (status(&mut next).owner == Some(target)).then_some(()));
    drop(exporter);
    assert_eq!(status(&mut next).generation, 3);
    assert!(matches!(act(&mut next, 3, Action::Stop), Reply::Ok));
    f.wait();
}

#[test]
fn pty_supervisor_rejects_shared_directory_and_preserves_replacement() {
    let mut f = Fixture::start("exec cat");
    let mut owner = f.connect();
    claim(&mut owner, 0, 0);
    fs::set_permissions(&f.dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        Connection::connect(&f.socket, f.key),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied
    ));
    fs::set_permissions(&f.dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::remove_file(&f.socket).unwrap();
    fs::write(&f.socket, b"replacement").unwrap();
    assert!(matches!(act(&mut owner, 1, Action::Stop), Reply::Ok));
    assert!(eventually(|| f.child.try_wait().unwrap()).success());
    assert_eq!(fs::read(&f.socket).unwrap(), b"replacement");
    fs::remove_file(&f.socket).unwrap();
}

#[test]
fn pty_supervisor_wait_drains_and_resumes_at_a_safe_tail() {
    let mut f = Fixture::start(&format!(
        r#"
        stty -echo -opost
        value=preserved
        echo READY
        read -r line
        printf '\033]0;'
        head -c {} /dev/zero | tr '\000' x
        printf '\nold-title\007LATEST\n'
        read -r next
        echo "$line $next $$ $value $(tty) $(stty size) END"
        exec cat
        "#,
        2 * WINDOW
    ));
    let mut source = f.connect();
    let initial = claim(&mut source, 0, 0);
    let tty = fs::read_link(format!("/proc/{}/fd/0", initial.pid)).unwrap();
    let mut cursor = 0;
    until(&mut source, 1, &mut cursor, "READY\n");
    let mut next = f.connect();
    let probe = state(next.call(Request::WaitStatus).unwrap());
    assert_eq!(probe.owner, Some(initial.connection));
    assert!(matches!(act(&mut next, 1, Action::EnterWait), Reply::Stale));
    assert!(matches!(act(&mut source, 1, Action::EnterWait), Reply::Ok));
    assert!(matches!(
        act(&mut source, 1, input(0, b"go\n")),
        Reply::Written(3)
    ));
    drop(source);

    // The writer must finish before a new owner starts to drain the window.
    let end = cursor + (4 + 2 * WINDOW + b"\nold-title\x07LATEST\n".len()) as u64;
    let detached = eventually(|| {
        let s = status(&mut next);
        (s.owner.is_none() && s.end == end).then_some(s)
    });
    assert_eq!(detached.retained, end - WINDOW as u64);
    assert!(matches!(
        next.call(Request::Claim {
            expected: 1,
            cursor,
        }),
        Ok(Reply::Invalid)
    ));
    let resumed = state(next.call(Request::ClaimRetained { expected: 1 }).unwrap());
    assert_eq!(resumed.pid, initial.pid);
    assert_eq!(resumed.generation, 2);
    assert_eq!(resumed.written, 3);
    assert!(matches!(
        act(&mut next, 2, Action::History),
        Reply::HistoryTruncated
    ));
    cursor = resumed.retained;
    let tail = until(&mut next, 2, &mut cursor, "LATEST\n");
    assert_eq!(cursor, end);
    assert_eq!(tail.trim_start_matches('\0'), "LATEST\n");
    assert!(matches!(act(&mut next, 2, input(0, b"go\n")), Reply::Stale));
    assert!(matches!(
        act(&mut next, 2, Action::Resize { rows: 37, cols: 92 }),
        Reply::Ok
    ));
    assert!(matches!(
        act(&mut next, 2, input(3, b"once\n")),
        Reply::Written(8)
    ));
    assert_eq!(
        until(&mut next, 2, &mut cursor, "END").trim(),
        format!(
            "go once {} preserved {} 37 92 END",
            initial.pid,
            tty.display()
        )
    );
    assert!(matches!(act(&mut next, 2, Action::Stop), Reply::Ok));
    f.wait();
}

#[test]
fn pty_supervisor_cancel_wait_preserves_online_and_crash_backpressure() {
    let mut f = Fixture::start(&format!(
        "head -c {} /dev/zero; printf DONE; exec cat",
        WINDOW + 100_000
    ));
    let mut source = f.connect();
    claim(&mut source, 0, 0);
    assert!(matches!(act(&mut source, 1, Action::EnterWait), Reply::Ok));
    eventually(|| (status(&mut source).end == WINDOW as u64).then_some(()));
    assert!(matches!(act(&mut source, 1, Action::CancelWait), Reply::Ok));
    drop(source);
    let mut next = f.connect();
    eventually(|| status(&mut next).owner.is_none().then_some(()));
    let resumed = claim(&mut next, 1, 0);
    assert_eq!(resumed.end, WINDOW as u64);
    let mut cursor = 0;
    let tail = until(&mut next, 2, &mut cursor, "DONE");
    assert_eq!(tail.len(), WINDOW + 100_004);
    assert!(matches!(act(&mut next, 2, Action::Stop), Reply::Ok));
    f.wait();
}
