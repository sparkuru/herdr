use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Fixture {
    root: PathBuf,
    target: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir();
        let mut attempt = 0u32;
        let root = loop {
            let candidate = base.join(format!(
                "herdr-lifecycle-migration-{}-{attempt}",
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    attempt += 1;
                }
                Err(error) => panic!("fixture root: {error}"),
            }
        };
        let target = root.join("target");
        Self { root, target }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_herdr"));
        command
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("HERDR_HOME", &self.target)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_STATE_HOME");
        command
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn json(output: std::process::Output) -> Value {
    serde_json::from_slice(&output.stdout).expect("migration JSON")
}

fn legacy(fixture: &Fixture) -> PathBuf {
    fixture.root.join(".config/herdr-dev")
}

#[test]
fn inspect_is_read_only_and_maps_config_data_and_state() {
    let fixture = Fixture::new();
    let config = legacy(&fixture);
    fs::create_dir_all(config.join("plugins")).unwrap();
    fs::create_dir_all(config.join("sessions/named")).unwrap();
    fs::create_dir_all(fixture.root.join(".local/share/herdr-dev/sessions")).unwrap();
    fs::create_dir_all(fixture.root.join(".local/state/herdr-dev")).unwrap();
    fs::write(config.join("config.toml"), b"onboarding = false\n").unwrap();
    fs::write(config.join("plugins/example.env"), b"token").unwrap();
    fs::write(config.join("sessions/named/session.json"), b"named").unwrap();
    fs::write(
        fixture
            .root
            .join(".local/share/herdr-dev/sessions/default.json"),
        b"session",
    )
    .unwrap();
    fs::write(
        fixture.root.join(".local/state/herdr-dev/history.json"),
        b"history",
    )
    .unwrap();
    let output = fixture
        .command()
        .args(["migration", "inspect"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let value = json(output);
    assert!(value["pending"].as_bool().unwrap());
    assert_eq!(value["items"].as_array().unwrap().len(), 5);
    assert!(value["items"].as_array().unwrap().iter().any(|item| {
        item["target"]
            .as_str()
            .unwrap()
            .contains("data/sessions/named")
    }));
    assert!(!fixture.target.exists());
    assert!(!fixture.target.join("state/migration-check.json").exists());
}

#[test]
fn accept_is_copy_only_retryable_and_skips_runtime_entries() {
    let fixture = Fixture::new();
    let config = legacy(&fixture);
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(fixture.root.join(".local/share/herdr-dev")).unwrap();
    fs::write(config.join("config.toml"), b"old").unwrap();
    fs::write(config.join("active.sock"), b"socket").unwrap();
    fs::write(config.join("pending.tmp"), b"temp").unwrap();
    fs::write(
        fixture.root.join(".local/share/herdr-dev/history.json"),
        b"history",
    )
    .unwrap();

    let output = fixture
        .command()
        .args(["migration", "accept"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("restart"));
    assert_eq!(fs::read(config.join("config.toml")).unwrap(), b"old");
    assert_eq!(
        fs::read(fixture.target.join("config/config.toml")).unwrap(),
        b"old"
    );
    assert!(!fixture.target.join("config/active.sock").exists());
    assert!(!fixture.target.join("config/pending.tmp").exists());
}

#[test]
fn decline_records_a_stable_decision_and_never_copies() {
    let fixture = Fixture::new();
    let config = legacy(&fixture);
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config.toml"), b"old").unwrap();
    let output = fixture
        .command()
        .args(["migration", "decline"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("restart"));
    assert!(!fixture.target.join("config/config.toml").exists());
    let records = fs::read(fixture.target.join("state/migration-check.json")).unwrap();
    let value: Value = serde_json::from_slice(&records).unwrap();
    assert_eq!(value[0]["decision"], "decline");
    assert!(value[0]["completed"].as_bool().unwrap());
    let second = fixture
        .command()
        .args(["migration", "decline"])
        .output()
        .unwrap();
    assert!(second.status.success());
}

#[test]
fn explicit_accept_reopens_a_completed_decline() {
    let fixture = Fixture::new();
    let config = legacy(&fixture);
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("session.json"), b"legacy").unwrap();
    for decision in ["decline", "accept"] {
        let result = fixture
            .command()
            .args(["migration", decision])
            .output()
            .unwrap();
        assert!(result.status.success());
    }
    assert_eq!(
        fs::read(fixture.target.join("data/session.json")).unwrap(),
        b"legacy"
    );
}

#[test]
fn fork_marker_is_not_adopted_or_duplicated() {
    let fixture = Fixture::new();
    let config = legacy(&fixture);
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join(".herdr-fork"), b"fork").unwrap();
    fs::write(config.join("config.toml"), b"fork config").unwrap();
    let output = fixture
        .command()
        .args(["migration", "inspect"])
        .output()
        .unwrap();
    let value = json(output);
    assert!(!value["pending"].as_bool().unwrap());
    assert!(value["source"].is_null());
}

#[test]
fn inspection_is_not_pending_when_source_has_no_migratable_files() {
    let fixture = Fixture::new();
    let config = legacy(&fixture);
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("unknown-runtime.dat"), b"ignored").unwrap();
    let output = fixture
        .command()
        .args(["migration", "inspect"])
        .output()
        .unwrap();
    let value = json(output);
    assert!(!value["pending"].as_bool().unwrap());
    assert!(value["items"].as_array().unwrap().is_empty());
    assert!(!fixture.target.exists());
}

#[test]
fn concurrent_accepts_are_serialized_and_retryable() {
    let fixture = Fixture::new();
    let config = legacy(&fixture);
    fs::create_dir_all(config.join("sessions")).unwrap();
    fs::write(config.join("config.toml"), b"config").unwrap();
    fs::write(config.join("sessions/default.json"), b"session").unwrap();

    let first = fixture
        .command()
        .args(["migration", "accept"])
        .spawn()
        .unwrap();
    let second = fixture
        .command()
        .args(["migration", "accept"])
        .spawn()
        .unwrap();
    let first = first.wait_with_output().unwrap();
    let second = second.wait_with_output().unwrap();
    assert!(first.status.success() || second.status.success());
    assert!(fixture.target.join("config/config.toml").exists());
    assert!(fixture.target.join("data/sessions/default.json").exists());
}

#[test]
fn partial_conflict_can_be_fixed_and_retried_without_overwrite() {
    let fixture = Fixture::new();
    let config = legacy(&fixture);
    fs::create_dir_all(config.join("sessions/named")).unwrap();
    fs::write(config.join("config.toml"), b"config").unwrap();
    fs::write(config.join("sessions/named/session.json"), b"source").unwrap();
    fs::create_dir_all(fixture.target.join("data/sessions/named")).unwrap();
    fs::write(
        fixture.target.join("data/sessions/named/session.json"),
        b"conflict",
    )
    .unwrap();

    fs::create_dir_all(config.join("plugins")).unwrap();
    fs::write(config.join("plugins/example.env"), b"plugin").unwrap();
    let first = fixture
        .command()
        .args(["migration", "accept"])
        .output()
        .unwrap();
    assert!(!first.status.success());
    assert!(String::from_utf8_lossy(&first.stderr).contains("conflict:"));
    let plugin_record = || {
        let data = json(
            fixture
                .command()
                .args(["migration", "inspect"])
                .output()
                .unwrap(),
        );
        data["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["target"].as_str().unwrap().ends_with("example.env"))
            .unwrap()
            .clone()
    };
    let before = plugin_record();
    assert_eq!(before["status"], "copied");
    assert!(before["sha256"].is_string());
    assert_eq!(
        fs::read(fixture.target.join("data/sessions/named/session.json")).unwrap(),
        b"conflict"
    );
    fs::remove_file(fixture.target.join("data/sessions/named/session.json")).unwrap();
    let second = fixture
        .command()
        .args(["migration", "accept"])
        .output()
        .unwrap();
    assert!(second.status.success());
    assert_eq!(plugin_record(), before);
    assert_eq!(
        fs::read(fixture.target.join("data/sessions/named/session.json")).unwrap(),
        b"source"
    );
}

#[cfg(unix)]
#[test]
fn symlink_destination_is_rejected_without_writing_through_it() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let config = legacy(&fixture);
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config.toml"), b"source").unwrap();
    fs::create_dir_all(fixture.root.join("outside")).unwrap();
    fs::create_dir_all(&fixture.target).unwrap();
    symlink(fixture.root.join("outside"), fixture.target.join("config")).unwrap();

    let output = fixture
        .command()
        .args(["migration", "accept"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("failed:"));
    assert!(!fixture.root.join("outside/config.toml").exists());
}
