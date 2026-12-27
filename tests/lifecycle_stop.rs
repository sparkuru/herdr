use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let mut attempt = 0u32;
        let root = loop {
            let candidate = std::env::temp_dir().join(format!(
                "herdr-lifecycle-stop-{label}-{}-{attempt}",
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => attempt += 1,
                Err(error) => panic!("failed to create fixture: {error}"),
            }
        };
        Self { root }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_herdr"));
        command
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("HERDR_HOME", &self.root)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_STATE_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("APPDATA")
            .env_remove("LOCALAPPDATA")
            .env_remove("HERDR_SOCKET_PATH")
            .env_remove("HERDR_CLIENT_SOCKET_PATH")
            .env_remove("HERDR_SESSION");
        command
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn stop_all_is_idempotent_and_preserves_session_data() {
    let fixture = Fixture::new("idempotent");
    let data = fixture.root.join("data/sessions/work");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("session.json"), b"keep").unwrap();

    let first = fixture
        .command()
        .args(["server", "stop", "--all"])
        .output()
        .unwrap();
    assert!(first.status.success());
    assert!(String::from_utf8_lossy(&first.stderr).contains("warning"));
    assert_eq!(fs::read(data.join("session.json")).unwrap(), b"keep");

    let second = fixture
        .command()
        .args(["server", "stop", "--all"])
        .output()
        .unwrap();
    assert!(second.status.success());
    assert!(String::from_utf8_lossy(&second.stdout).contains("already stopped"));
}

#[test]
fn stop_all_rejects_non_exact_arguments_without_touching_fixture() {
    let fixture = Fixture::new("syntax");
    let output = fixture
        .command()
        .args(["server", "stop", "--all", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!fixture.root.join("run").exists());
}

#[test]
fn stop_all_reports_partial_failure_for_invalid_socket_path() {
    let fixture = Fixture::new("partial");
    let data = fixture.root.join("data/sessions/good");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("session.json"), b"keep").unwrap();

    let invalid_socket = fixture.root.join("run/sessions/bad/herdr.sock");
    fs::create_dir_all(invalid_socket.parent().unwrap()).unwrap();
    fs::write(&invalid_socket, b"not a socket").unwrap();

    let output = fixture
        .command()
        .args(["server", "stop", "--all"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("bad"));
    assert_eq!(fs::read(data.join("session.json")).unwrap(), b"keep");
}

#[test]
fn server_handoff_help_and_arguments_distinguish_wait_from_live_handoff() {
    let fixture = Fixture::new("handoff-help");
    let server = fixture
        .command()
        .args(["server", "--help"])
        .output()
        .unwrap();
    assert!(server.status.success());
    let help = String::from_utf8(server.stdout).unwrap();
    assert!(help.contains("handoff"));
    assert!(!help.contains("live-handoff"));
    let handoff = fixture
        .command()
        .args(["server", "handoff", "--help"])
        .output()
        .unwrap();
    assert!(handoff.status.success());
    let help = String::from_utf8(handoff.stdout).unwrap();
    assert!(help.contains("--all"));
    assert!(!help.contains("--now"));
    for flag in ["--now", "--expected-version", "--import-exe"] {
        let output = fixture
            .command()
            .args(["server", "handoff", flag])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
    }
    assert!(!fixture.root.join("run").exists());
}
