use serde_json::Value;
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
                "herdr-lifecycle-uninstall-{label}-{}-{attempt}",
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => attempt += 1,
                Err(error) => panic!("fixture root: {error}"),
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
            .env("HOSTNAME", "uninstall-test-host")
            .env("USER", "uninstall-test-user")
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

    fn install(&self) -> PathBuf {
        let executable = self.root.join("packages/installed/v1/herdr");
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::write(&executable, b"managed executable").unwrap();
        let digest = format!("{:x}", sha2::Sha256::digest(fs::read(&executable).unwrap()));
        let inventory = self.root.join("state/installations/v1.json");
        fs::create_dir_all(inventory.parent().unwrap()).unwrap();
        fs::write(
            inventory,
            serde_json::to_vec(&vec![serde_json::json!({
                "path": executable.display().to_string(),
                "version": "v1",
                "sha256": digest,
            })])
            .unwrap(),
        )
        .unwrap();
        executable
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn json(output: &std::process::Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "expected JSON ({error}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

#[test]
fn inspection_is_json_and_does_not_remove_or_start_cleanup() {
    let fixture = Fixture::new("inspect");
    let executable = fixture.install();
    let output = fixture
        .command()
        .args(["uninstall", "--inspect", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let value = json(&output);
    assert_eq!(value["installed"], true);
    assert_eq!(value["host"], "uninstall-test-host");
    assert_eq!(value["user"], "uninstall-test-user");
    assert_eq!(value["version"], "v1");
    assert!(value["plan_digest"].as_str().unwrap().len() == 64);
    assert!(executable.exists());
}

#[test]
fn confirmation_uses_the_same_plan_digest_and_keeps_data_by_default() {
    let fixture = Fixture::new("confirm");
    let executable = fixture.install();
    let data = fixture.root.join("data/sessions/session.json");
    fs::create_dir_all(data.parent().unwrap()).unwrap();
    fs::write(&data, b"keep").unwrap();

    let inspection = fixture
        .command()
        .args(["uninstall", "--json"])
        .output()
        .unwrap();
    let digest = json(&inspection)["plan_digest"]
        .as_str()
        .unwrap()
        .to_string();
    let removed = fixture
        .command()
        .args(["uninstall", "--confirm", &digest])
        .output()
        .unwrap();
    assert!(removed.status.success());
    assert!(!executable.exists());
    assert!(data.exists());

    let repeated = fixture
        .command()
        .args(["uninstall", "--json"])
        .output()
        .unwrap();
    assert_eq!(json(&repeated)["installed"], false);
}

#[test]
fn purge_is_explicit_and_does_not_claim_unknown_root_files() {
    let fixture = Fixture::new("purge");
    let executable = fixture.install();
    let plugin_registry = fixture.root.join("config/plugins.json");
    let plugin = fixture.root.join("config/plugins/example.env");
    let unknown_plugin_file = fixture.root.join("config/plugins/nested/user-project.txt");
    let project = fixture.root.join("project.txt");
    let cached_archive = fixture
        .root
        .join("packages/remote/v1/herdr-v1-linux-x86_64.tar.gz");
    let unknown_cache = fixture.root.join("packages/remote/v1/user-file.bin");
    let session_file = fixture.root.join("data/sessions/work/session.json");
    let session_history = fixture.root.join("data/sessions/work/session-history.json");
    let session_log = fixture.root.join("logs/sessions/work/herdr.log");
    fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    fs::write(&plugin_registry, b"[]").unwrap();
    fs::write(&plugin, b"plugin").unwrap();
    fs::create_dir_all(unknown_plugin_file.parent().unwrap()).unwrap();
    fs::write(&unknown_plugin_file, b"user-owned").unwrap();
    fs::write(&project, b"user project").unwrap();
    fs::create_dir_all(cached_archive.parent().unwrap()).unwrap();
    fs::write(&cached_archive, b"verified archive").unwrap();
    let archive_digest = format!(
        "{:x}",
        sha2::Sha256::digest(fs::read(&cached_archive).unwrap())
    );
    fs::write(
        cached_archive.with_extension("meta"),
        format!(
            "version=v1\ntarget=linux-x86_64\nsize={}\nsha256={archive_digest}\n",
            fs::metadata(&cached_archive).unwrap().len()
        ),
    )
    .unwrap();
    fs::write(&unknown_cache, b"unknown").unwrap();
    fs::create_dir_all(session_file.parent().unwrap()).unwrap();
    fs::write(&session_file, b"session").unwrap();
    fs::write(&session_history, b"history").unwrap();
    fs::create_dir_all(session_log.parent().unwrap()).unwrap();
    fs::write(&session_log, b"log").unwrap();

    let inspection = fixture
        .command()
        .args(["uninstall", "--purge-data", "--json"])
        .output()
        .unwrap();
    let value = json(&inspection);
    let digest = value["plan_digest"].as_str().unwrap().to_string();
    let data_digest = value["data_plan_digest"].as_str().unwrap().to_string();
    let registry_string = plugin_registry.display().to_string();
    assert!(value["data_files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|path| path.as_str() == Some(registry_string.as_str())));
    let removed = fixture
        .command()
        .args(["uninstall", "--purge-data", "--confirm", &digest])
        .output()
        .unwrap();
    assert!(!removed.status.success());
    assert!(executable.exists());
    let removed = fixture
        .command()
        .args([
            "uninstall",
            "--purge-data",
            "--confirm",
            &digest,
            "--confirm-data",
            &data_digest,
        ])
        .output()
        .unwrap();
    assert!(removed.status.success());
    assert!(!executable.exists());
    assert!(!plugin_registry.exists());
    assert!(plugin.exists());
    assert!(unknown_plugin_file.exists());
    assert!(project.exists());
    assert!(!cached_archive.exists());
    assert!(!cached_archive.with_extension("meta").exists());
    assert!(unknown_cache.exists());
    assert!(!session_file.exists());
    assert!(!session_history.exists());
    assert!(!session_log.exists());
}

#[test]
fn edited_migrated_plugin_is_preserved_during_purge() {
    let fixture = Fixture::new("migration-purge");
    let target = fixture.root.join("target");
    let executable = target.join("packages/installed/v1/herdr");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::write(&executable, b"managed executable").unwrap();
    let digest = format!("{:x}", sha2::Sha256::digest(fs::read(&executable).unwrap()));
    let inventory = target.join("state/installations/v1.json");
    fs::create_dir_all(inventory.parent().unwrap()).unwrap();
    fs::write(
        &inventory,
        serde_json::to_vec(&vec![serde_json::json!({
            "path": executable.display().to_string(),
            "version": "v1",
            "sha256": digest,
        })])
        .unwrap(),
    )
    .unwrap();

    let source_plugin = fixture.root.join(".config/herdr-dev/plugins/migrated.env");
    fs::create_dir_all(source_plugin.parent().unwrap()).unwrap();
    fs::write(&source_plugin, b"migrated plugin").unwrap();
    let migrated = fixture
        .command()
        .env("HERDR_HOME", &target)
        .args(["migration", "accept"])
        .output()
        .unwrap();
    assert!(migrated.status.success());

    let migrated_plugin = target.join("config/plugins/migrated.env");
    assert!(migrated_plugin.exists());
    fs::write(&migrated_plugin, b"user edited plugin").unwrap();

    let inspection = fixture
        .command()
        .env("HERDR_HOME", &target)
        .args(["uninstall", "--purge-data", "--json"])
        .output()
        .unwrap();
    let value = json(&inspection);
    let plan_digest = value["plan_digest"].as_str().unwrap().to_string();
    let data_digest = value["data_plan_digest"].as_str().unwrap().to_string();
    let removed = fixture
        .command()
        .env("HERDR_HOME", &target)
        .args([
            "uninstall",
            "--purge-data",
            "--confirm",
            &plan_digest,
            "--confirm-data",
            &data_digest,
        ])
        .output()
        .unwrap();
    assert!(removed.status.success());
    assert!(!executable.exists());
    assert!(migrated_plugin.exists());
}

#[test]
fn changed_digest_and_symlink_inventory_are_rejected_without_removal() {
    let fixture = Fixture::new("reject");
    let executable = fixture.install();
    fs::write(&executable, b"altered").unwrap();
    let output = fixture
        .command()
        .args(["uninstall", "--confirm", &"0".repeat(64)])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(executable.exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = fixture.root.join("outside");
        fs::write(&outside, b"protected").unwrap();
        let linked = fixture.root.join("packages/installed/v1/herdr");
        let _ = fs::remove_file(&linked);
        symlink(&outside, &linked).unwrap();
        let output = fixture
            .command()
            .args(["uninstall", "--json"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(outside.exists());
    }
}

#[test]
fn legacy_layout_is_not_activated() {
    let fixture = Fixture::new("legacy");
    let legacy = fixture.root.join("legacy");
    fs::create_dir_all(legacy.join("state/installations")).unwrap();
    fs::write(legacy.join("state/installations/v1.json"), b"[]").unwrap();
    let output = fixture
        .command()
        .env("HERDR_HOME", &legacy)
        .args(["uninstall", "--json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(legacy.exists());
}

#[test]
fn noninteractive_default_only_inspects_without_confirmation() {
    let fixture = Fixture::new("noninteractive");
    let executable = fixture.install();
    let output = fixture.command().args(["uninstall"]).output().unwrap();
    assert!(output.status.success());
    assert!(executable.exists());
    assert!(String::from_utf8_lossy(&output.stdout).contains("plan digest"));
}

use sha2::Digest;
