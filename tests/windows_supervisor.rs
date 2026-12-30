#![cfg(all(windows, herdr_pty_supervisor))]

//! Stage herdr.exe and the complete pinned conpty/ next to the test binary
//! in the disposable Windows guest. No installed files are touched.
#[path = "../src/platform/windows_supervisor/control.rs"]
mod control;

use control::{Action, Connection, Launch, Reply, Request, Status};
use portable_pty::CommandBuilder;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, DETACHED_PROCESS};

fn until<T>(mut poll: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(Instant::now() < deadline, "ConPTY deadline expired");
        std::thread::sleep(Duration::from_millis(10));
    }
}

struct Host {
    root: PathBuf,
    name: String,
    process: Option<Child>,
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(child) = &mut self.process {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Host {
    fn start() -> Self {
        let name = format!(
            "{:032x}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(format!("herdr-test-{name}"));
        fs::create_dir(&root).unwrap();
        let mut host = Self {
            root,
            name,
            process: None,
        };
        let dir = host.root.join(format!("Herdr-ConPTY-{}", host.name));
        // Cross-built tests carry the builder's path. Native Cargo puts the
        // test in deps/ and supplies the absolute executable path instead.
        let adjacent = std::env::current_exe().unwrap().with_file_name("herdr.exe");
        let exe = if adjacent.try_exists().unwrap() {
            adjacent
        } else {
            let native = PathBuf::from(env!("CARGO_BIN_EXE_herdr"));
            assert!(
                native.is_absolute(),
                "stage herdr.exe at {}",
                adjacent.display()
            );
            native
        };
        let package = exe.parent().unwrap();
        for file in [
            "herdr.exe",
            "conpty/conpty.dll",
            "conpty/herdr-conpty.json",
            "conpty/x64/OpenConsole.exe",
            "conpty/arm64/OpenConsole.exe",
        ] {
            let dst = dir.join(file);
            fs::create_dir_all(dst.parent().unwrap()).unwrap();
            let src = if file == "herdr.exe" {
                exe.clone()
            } else {
                package.join(file)
            };
            fs::copy(&src, dst).unwrap_or_else(|err| panic!("copy {}: {err}", src.display()));
        }
        host.process = Some(
            Command::new(dir.join("herdr.exe"))
                .arg(control::ENTRY)
                .arg(format!("{}-{}", host.name, std::process::id()))
                .creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB)
                .env("LOCALAPPDATA", &host.root)
                .env_remove("HERDR_WINDOWS_CONPTY")
                .current_dir(dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        host
    }

    fn connect(&mut self, key: [u8; 16]) -> Connection {
        let process = self.process.as_mut().unwrap();
        until(|| {
            assert!(process.try_wait().unwrap().is_none(), "host exited");
            Connection::open(&self.name, process.id(), key).ok()
        })
    }
}

fn state(c: &mut Connection, r: Request) -> Status {
    let Reply::State(s) = c.call(r).unwrap() else {
        panic!("expected state")
    };
    s
}

fn action(c: &mut Connection, generation: u64, action: Action) -> Reply {
    c.call(Request::Control(generation, action)).unwrap()
}

#[test]
fn windows_supervisor_handoff_launch_frame_preserves_raw_command_and_cwd() {
    let mut cmd = CommandBuilder::new("cmd.exe");
    cmd.args(["/d", "/c"]);
    cmd.raw_arg(r#"echo "directory with spaces""#);
    cmd.cwd(r"C:\测试");
    cmd.env("HERDR_TEST", "a=b");
    let mut packet = Vec::new();
    control::send::<{ control::BOOT }>(
        &mut packet,
        Launch {
            instance: [0; 16],
            command: cmd.clone(),
            rows: 24,
            cols: 80,
        },
    )
    .unwrap();
    let decoded = control::receive::<{ control::BOOT }, Launch>(&packet[..]).unwrap();
    assert!(decoded.command == cmd);
    packet.push(1);
    let len = (packet.len() - 4) as u32;
    packet[..4].copy_from_slice(&len.to_le_bytes());
    assert!(control::receive::<{ control::BOOT }, Launch>(&packet[..]).is_err());
}

#[test]
#[ignore = "requires complete Windows package and a job permitting detached processes"]
fn windows_supervisor_handoff_fences_writers_and_recovers_after_disconnect() {
    let mut host = Host::start();
    let key = [7; 16];
    let mut c = host.connect(key);
    let mut command = CommandBuilder::new("cmd.exe");
    command.args(["/d", "/q"]);
    command.cwd(&host.root);
    let initial = c
        .bootstrap(Launch {
            command,
            rows: 24,
            cols: 80,
            instance: key,
        })
        .unwrap();
    let original = state(&mut c, Request::Claim(0));
    assert_eq!(initial.pid, original.pid);
    assert_eq!(original.generation, 1);
    assert!(host.connect([8; 16]).call(Request::Status).is_err());
    let mut second = host.connect(key);
    let target = state(&mut second, Request::Status);
    assert_eq!(target.owner, Some(original.connection));
    assert!(matches!(
        second.call(Request::Claim(1)),
        Ok(Reply::Rejected)
    ));
    assert!(matches!(action(&mut c, 1, Action::PrepareWait), Reply::Ok));
    assert!(matches!(action(&mut c, 1, Action::EnterWait), Reply::Ok));
    assert!(matches!(action(&mut c, 1, Action::CancelWait), Reply::Ok));
    assert!(matches!(
        action(&mut c, 1, Action::Transfer(target.connection, 0)),
        Reply::State(_)
    ));
    let input = b"echo once>>count.txt\r".to_vec();
    assert!(matches!(
        action(&mut c, 1, Action::Write(0, input.clone())),
        Reply::Rejected
    ));
    assert!(matches!(
        action(&mut second, 2, Action::Write(0, input.clone())),
        Reply::Written(_)
    ));
    assert!(matches!(
        action(&mut second, 2, Action::Write(0, input.clone())),
        Reply::Rejected
    ));
    drop(second);
    until(|| state(&mut c, Request::Status).owner.is_none().then_some(()));
    let current = state(&mut c, Request::Claim(2));
    assert_eq!(current.pid, original.pid);
    assert_eq!(current.written, input.len() as u64);
    assert!(matches!(
        action(&mut c, 3, Action::Resize(30, 100)),
        Reply::Ok
    ));
    // Vary the entire row to prevent ConPTY from emitting only short diffs.
    let flood =
        b"for /L %i in (1,1,32768) do @echo %iabcde%iabcde%iabcde%iabcde%iabcde%iabcde%iabcde\r"
            .to_vec();
    assert!(matches!(
        action(&mut c, 3, Action::Write(current.written, flood)),
        Reply::Written(_)
    ));
    assert!(matches!(action(&mut c, 3, Action::EnterWait), Reply::Ok));
    drop(c);
    let mut next = host.connect(key);
    until(|| {
        let s = state(&mut next, Request::Status);
        (s.owner.is_none()
            && s.retained > current.end
            && s.end > current.end + control::WINDOW as u64)
            .then_some(())
    });
    let recovered = state(&mut next, Request::Claim(3));
    assert_eq!(recovered.pid, original.pid);
    assert!(recovered.end - recovered.retained <= control::WINDOW as u64);
    assert!(matches!(
        action(&mut next, 4, Action::History),
        Reply::Truncated
    ));
    let mut cursor = recovered.retained;
    let mut output = Vec::new();
    until(|| {
        let Reply::Output(offset, bytes) =
            action(&mut next, 4, Action::Read(cursor, control::CHUNK as u16))
        else {
            panic!("missing ConPTY output")
        };
        assert_eq!(offset, cursor);
        cursor += bytes.len() as u64;
        let marker = b"32768abcde";
        let start = output.len().saturating_sub(marker.len() - 1);
        output.extend(bytes);
        output[start..]
            .windows(marker.len())
            .any(|w| w == marker)
            .then_some(())
    });
    assert!(matches!(
        action(
            &mut next,
            4,
            Action::Write(recovered.written, b"echo again>>count.txt\r".to_vec())
        ),
        Reply::Written(_)
    ));
    until(|| {
        let text = fs::read_to_string(host.root.join("count.txt")).ok()?;
        (text.lines().collect::<Vec<_>>() == ["once", "again"]).then_some(())
    });
    assert!(matches!(action(&mut next, 4, Action::Stop), Reply::Ok));
    until(|| host.process.as_mut().unwrap().try_wait().unwrap());
}

#[test]
#[ignore = "requires complete Windows package and a job permitting detached processes"]
fn windows_live_wait_preserves_unread_output_and_fences_claims() {
    let mut host = Host::start();
    let key = [9; 16];
    let mut source = host.connect(key);
    let mut command = CommandBuilder::new("cmd.exe");
    command.args(["/d", "/q"]);
    command.cwd(&host.root);
    source
        .bootstrap(Launch {
            command,
            rows: 24,
            cols: 80,
            instance: key,
        })
        .unwrap();
    let owner = state(&mut source, Request::Claim(0));
    let mut next = host.connect(key);
    assert!(matches!(next.call(Request::ProbeLiveWait), Ok(Reply::Ok)));
    assert!(matches!(
        action(&mut source, 1, Action::LiveWait),
        Reply::Ok
    ));
    assert!(matches!(next.call(Request::Claim(1)), Ok(Reply::Rejected)));
    assert!(matches!(
        action(&mut source, 1, Action::CancelWait),
        Reply::Ok
    ));
    let flood =
        b"for /L %i in (1,1,32768) do @echo %iabcde%iabcde%iabcde%iabcde%iabcde%iabcde%iabcde\r"
            .to_vec();
    assert!(matches!(
        action(&mut source, 1, Action::Write(0, flood)),
        Reply::Written(_)
    ));
    assert!(matches!(
        action(&mut source, 1, Action::LiveWait),
        Reply::Ok
    ));
    drop(source);
    until(|| {
        let s = state(&mut next, Request::Status);
        (s.owner.is_none() && s.end >= (control::WINDOW - control::CHUNK) as u64).then_some(())
    });
    let claimed = state(&mut next, Request::Claim(1));
    assert_eq!(claimed.pid, owner.pid);
    assert_eq!(claimed.retained, owner.retained);
    let mut cursor = claimed.retained;
    until(|| {
        let Reply::Output(offset, bytes) =
            action(&mut next, 2, Action::Read(cursor, control::CHUNK as u16))
        else {
            panic!("missing live ConPTY output")
        };
        assert_eq!(offset, cursor);
        cursor += bytes.len() as u64;
        (cursor > control::WINDOW as u64).then_some(())
    });
    assert!(matches!(action(&mut next, 2, Action::Stop), Reply::Ok));
    until(|| host.process.as_mut().unwrap().try_wait().unwrap());
}
