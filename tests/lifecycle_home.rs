use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let base = std::env::temp_dir();
        let mut attempt = 0u32;
        let root = loop {
            let candidate = base.join(format!(
                "herdr-lifecycle-home-{label}-{}-{attempt}",
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    attempt += 1;
                }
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
            .env_remove("HERDR_HOME")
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

    fn explicit_command(&self, home: &Path) -> Command {
        let mut command = self.command();
        command.env("HERDR_HOME", home);
        command
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "expected JSON, got {error}: {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

#[test]
fn fresh_status_and_session_list_are_read_only() {
    let fixture = Fixture::new("fresh");
    #[cfg(unix)]
    let original_mode = {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&fixture.root).unwrap().permissions();
        let mode = permissions.mode();
        permissions.set_mode(0o500);
        fs::set_permissions(&fixture.root, permissions).unwrap();
        mode
    };

    let status = fixture
        .command()
        .args(["status", "--json"])
        .output()
        .unwrap();
    assert!(status.status.success());
    assert!(json(&status)["target"]["session"].is_string());

    let sessions = fixture
        .command()
        .args(["session", "list", "--json"])
        .output()
        .unwrap();
    assert!(sessions.status.success());
    assert!(json(&sessions)["sessions"].is_array());
    assert!(!fixture.root.join(".herdr-dev").exists());
    assert!(!fixture.root.join(".config").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&fixture.root).unwrap().permissions();
        permissions.set_mode(original_mode);
        fs::set_permissions(&fixture.root, permissions).unwrap();
    }
}

#[test]
fn explicit_home_isolated_from_native_config_and_preserves_profiles() {
    let fixture = Fixture::new("profiles");
    let native = fixture.root.join(".config/herdr-dev");
    fs::create_dir_all(&native).unwrap();
    fs::write(native.join("config.toml"), b"not = [valid").unwrap();

    let first = fixture.root.join("profile-one");
    let second = fixture.root.join("profile-two");
    fs::create_dir_all(first.join("packages/standalone/current")).unwrap();
    fs::create_dir_all(second.join("packages/standalone/current")).unwrap();
    fs::write(
        first.join("packages/standalone/current/herdr"),
        b"profile-one",
    )
    .unwrap();
    fs::write(
        second.join("packages/standalone/current/herdr"),
        b"profile-two",
    )
    .unwrap();

    for (home, contents) in [(&first, b"profile-one"), (&second, b"profile-two")] {
        let output = fixture
            .explicit_command(home)
            .args(["status", "--json"])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            fs::read(home.join("packages/standalone/current/herdr")).unwrap(),
            contents
        );
        assert_eq!(
            json(&output)["server"]["socket"],
            home.join("run/herdr.sock").display().to_string()
        );
    }
    assert!(!first.join("config.toml").exists());
    assert!(!second.join("config.toml").exists());
    assert_eq!(
        fs::read(native.join("config.toml")).unwrap(),
        b"not = [valid"
    );
}

#[test]
fn marker_identifies_old_xdg_layout_without_touching_unrelated_roots() {
    let fixture = Fixture::new("marker");
    let app_name = if cfg!(debug_assertions) {
        "herdr-dev"
    } else {
        "herdr"
    };
    let legacy = fixture.root.join(".config").join(app_name);
    fs::create_dir_all(legacy.join("sessions/old")).unwrap();

    let unmarked = fixture
        .command()
        .args(["session", "list", "--json"])
        .output()
        .unwrap();
    assert!(unmarked.status.success());
    assert!(!json(&unmarked)["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|session| session["name"] == "old"));

    fs::write(legacy.join(".herdr-fork"), b"").unwrap();
    let output = fixture
        .command()
        .args(["session", "list", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let sessions = json(&output)["sessions"].as_array().unwrap().clone();
    assert!(sessions.iter().any(|session| session["name"] == "old"));
    let default_name = if cfg!(debug_assertions) {
        ".herdr-dev"
    } else {
        ".herdr"
    };
    assert!(!fixture.root.join(default_name).exists());
}

#[cfg(unix)]
fn probe_legacy_socket(
    fixture: &Fixture,
    session: Option<&str>,
    explicit_home: Option<&Path>,
    socket: &Path,
    expect_connection: bool,
) -> bool {
    use std::os::unix::net::UnixListener;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use std::thread;
    use std::time::{Duration, Instant};

    fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut command = match explicit_home {
        Some(home) => fixture.explicit_command(home),
        None => fixture.command(),
    };
    if let Some(session) = session {
        command.args(["--session", session]);
    }
    command.args(["status", "--json"]);
    let was_accepted = if expect_connection {
        let accepted = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&accepted);
        let thread = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok(_) => {
                        seen.store(true, Ordering::SeqCst);
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => return,
                }
            }
        });
        let _output = command.output().unwrap();
        thread.join().unwrap();
        accepted.load(Ordering::SeqCst)
    } else {
        let _output = command.output().unwrap();
        listener.accept().is_ok()
    };
    let _ = fs::remove_file(socket);
    was_accepted
}

#[cfg(unix)]
#[test]
fn live_legacy_default_and_named_sockets_are_scoped_and_explicit_home_never_crosses() {
    let fixture = Fixture::new("sockets");
    let app_name = if cfg!(debug_assertions) {
        "herdr-dev"
    } else {
        "herdr"
    };
    let legacy = fixture.root.join(".config").join(app_name);
    assert!(probe_legacy_socket(
        &fixture,
        None,
        None,
        &legacy.join("herdr.sock"),
        true
    ));
    assert!(probe_legacy_socket(
        &fixture,
        Some("named"),
        None,
        &legacy.join("sessions/named/herdr.sock"),
        true
    ));

    let explicit = fixture.root.join("explicit");
    assert!(!probe_legacy_socket(
        &fixture,
        Some("named"),
        Some(&explicit),
        &legacy.join("sessions/named/herdr.sock"),
        false
    ));
}
