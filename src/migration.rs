use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

const RECORD_FILE: &str = "migration-check.json";
const LOCK_FILE: &str = "migration-check.lock";

#[derive(Clone, Debug)]
struct Source {
    id: String,
    roots: Vec<(PathBuf, PathBuf)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MigrationItem {
    pub source: PathBuf,
    pub target: PathBuf,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MigrationInspection {
    pub source: Option<String>,
    pub target: PathBuf,
    pub items: Vec<MigrationItem>,
    pub pending: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct MigrationRecord {
    source: String,
    target: PathBuf,
    decision: String,
    completed: bool,
    timestamp: u64,
    version: String,
    items: Vec<MigrationItem>,
}

struct Lock(File);

impl Lock {
    fn acquire(path: &Path) -> io::Result<Self> {
        reject_symlink_path(path)?;
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("migration lock has no parent"))?;
        reject_symlink_path(parent)?;
        fs::create_dir_all(parent)?;
        reject_symlink_path(path)?;
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        file.lock()?;
        Ok(Self(file))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn target_root() -> PathBuf {
    crate::home::layout().root
}

fn source_candidates() -> Vec<Source> {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let Some(home) = home else {
        return Vec::new();
    };
    let app = crate::config::app_dir_name();
    let config_base = if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
    };
    let data_base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("share"))
    };
    let state_base = if cfg!(windows) {
        data_base.clone()
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("state"))
    };
    let config = config_base.join(app);
    let data = data_base.join(app);
    let state = state_base.join(app);
    if has_fork_marker(&config)
        || [config.as_path(), data.as_path(), state.as_path()]
            .iter()
            .any(|path| paths_overlap(path, &target_root()))
    {
        return Vec::new();
    }
    if ![config.as_path(), data.as_path(), state.as_path()]
        .iter()
        .any(|path| safe_directory(path).is_some())
    {
        return Vec::new();
    }
    let mut roots = Vec::new();
    if safe_directory(&config).is_some() {
        roots.push((config.clone(), target_root().join("config")));
    }
    if safe_directory(&data).is_some() {
        roots.push((data.clone(), target_root().join("data")));
    }
    if safe_directory(&state).is_some() {
        roots.push((state.clone(), target_root().join("state")));
    }
    vec![Source {
        id: format!(
            "{}|{}|{}",
            config.display(),
            data.display(),
            state.display()
        ),
        roots,
    }]
}

fn safe_directory(path: &Path) -> Option<PathBuf> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|metadata| {
            metadata.is_dir() && !metadata.file_type().is_symlink() && !has_symlink_component(path)
        })
        .map(|_| path.to_path_buf())
}

fn has_fork_marker(path: &Path) -> bool {
    [".herdr-fork", "herdr-fork.toml"]
        .iter()
        .any(|name| fs::symlink_metadata(path.join(name)).is_ok_and(|m| m.is_file()))
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    let left = normalized_absolute(left);
    let right = normalized_absolute(right);
    left.starts_with(&right) || right.starts_with(&left)
}

fn normalized_absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    }
}

fn relative_items(source: &Source, target: &Path) -> io::Result<Vec<MigrationItem>> {
    let mut items = Vec::new();
    for (root, destination) in &source.roots {
        collect(root, root, destination, target, &mut items)?;
    }
    Ok(items)
}

fn ignored(name: &str) -> bool {
    name == RECORD_FILE
        || name == LOCK_FILE
        || name == ".locks"
        || name == "locks"
        || name == "installations"
        || name.ends_with(".lock")
        || name.ends_with(".tmp")
        || name.ends_with(".temp")
        || name.ends_with(".swp")
        || name.ends_with(".sock")
}

fn collect(
    root: &Path,
    current: &Path,
    destination: &Path,
    target_root: &Path,
    items: &mut Vec<MigrationItem>,
) -> io::Result<()> {
    let metadata = fs::symlink_metadata(current)?;
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    let Some(name) = current.file_name().and_then(|name| name.to_str()) else {
        return Ok(());
    };
    if current != root && ignored(name) {
        return Ok(());
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(current)? {
            collect(root, &entry?.path(), destination, target_root, items)?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Ok(());
    }
    let relative = current.strip_prefix(root).map_err(io::Error::other)?;
    let target = destination.join(relative);

    // The old persistence layout put these in the config directory, but they
    // are runtime data in the new layout.
    let config_root = destination.ends_with("config");
    let route_to_data = config_root
        && (relative == Path::new("session.json")
            || relative == Path::new("session-history.json")
            || relative.starts_with("sessions"));
    let target = if route_to_data {
        target_root.join("data").join(relative)
    } else {
        target
    };
    if config_root
        && !route_to_data
        && relative != Path::new("config.toml")
        && relative != Path::new("plugins.json")
        && !relative.starts_with("plugins")
    {
        return Ok(());
    }
    items.push(MigrationItem {
        source: current.to_path_buf(),
        target,
        status: "pending".to_string(),
        sha256: None,
    });
    Ok(())
}

fn record_path() -> PathBuf {
    target_root().join("state").join(RECORD_FILE)
}

fn read_records() -> io::Result<Vec<MigrationRecord>> {
    let path = record_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    reject_symlink_path(&path)?;
    serde_json::from_slice(&fs::read(path)?).map_err(io::Error::other)
}

fn write_records(records: &[MigrationRecord]) -> io::Result<()> {
    let path = record_path();
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing migration state directory"))?;
    reject_symlink_path(parent)?;
    fs::create_dir_all(parent)?;
    reject_symlink_path(parent)?;
    let temporary = parent.join(format!(
        "{RECORD_FILE}.tmp-{}-{}",
        std::process::id(),
        unique_suffix()
    ));
    reject_symlink_path(&temporary)?;
    let bytes = serde_json::to_vec_pretty(records).map_err(io::Error::other)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    if fs::read(&temporary)? != bytes {
        let _ = fs::remove_file(&temporary);
        return Err(io::Error::other("migration record verification failed"));
    }
    fs::rename(temporary, path)
}

fn inspection() -> io::Result<MigrationInspection> {
    let target = target_root();
    let source = source_candidates().into_iter().next();
    let records = read_records()?;
    let Some(source) = source else {
        return Ok(MigrationInspection {
            source: None,
            target,
            items: Vec::new(),
            pending: false,
        });
    };
    if let Some(record) = records
        .iter()
        .find(|record| record.source == source.id && record.target == target)
    {
        return Ok(MigrationInspection {
            source: Some(record.source.clone()),
            target,
            items: record.items.clone(),
            pending: !record.completed,
        });
    }
    let items = relative_items(&source, &target)?;
    Ok(MigrationInspection {
        source: Some(source.id),
        target,
        pending: !items.is_empty(),
        items,
    })
}

pub fn run_command(args: &[String]) -> io::Result<i32> {
    match args {
        [command] if command == "inspect" => {
            println!(
                "{}",
                serde_json::to_string(&inspection()?).map_err(io::Error::other)?
            );
            Ok(0)
        }
        [command] if command == "accept" || command == "decline" => decide(command, true),
        [command] if matches!(command.as_str(), "help" | "--help" | "-h") => {
            eprintln!("usage: herdr migration inspect|accept|decline");
            Ok(0)
        }
        _ => {
            eprintln!("usage: herdr migration inspect|accept|decline");
            Ok(2)
        }
    }
}

fn decide(decision: &str, explicit: bool) -> io::Result<i32> {
    let target = target_root();
    if source_candidates().is_empty() {
        eprintln!("no eligible migration source");
        return Ok(1);
    }
    let _lock = Lock::acquire(&target.join("state").join(LOCK_FILE))?;
    let source = source_candidates().into_iter().next();
    let Some(source) = source else {
        eprintln!("no eligible migration source");
        return Ok(1);
    };
    let mut records = read_records()?;
    let previous = records
        .iter()
        .find(|record| record.source == source.id && record.target == target);
    // An explicit retry can reverse a refusal. A stale startup prompt must
    // respect a decision made by another process while waiting for input.
    if previous.is_some_and(|record| {
        record.completed && !(explicit && decision == "accept" && record.decision == "decline")
    }) {
        return Ok(0);
    }
    let owned_plugins: std::collections::HashMap<_, _> = previous
        .into_iter()
        .flat_map(|record| &record.items)
        .filter(|item| item.status == "copied" && is_plugin_target(&target, &item.target))
        .filter_map(|item| Some((&item.target, item.sha256.as_ref()?)))
        .collect();
    let mut items = relative_items(&source, &target)?;
    if decision == "accept" {
        for item in &mut items {
            if has_symlink_ancestor(&target, &item.target) {
                item.status = "failed: unsafe migration destination".to_string();
                continue;
            }
            match copy_verified_no_replace(&item.source, &item.target) {
                Ok((status, digest)) => {
                    if status != "conflict"
                        && is_plugin_target(&target, &item.target)
                        && (status == "copied"
                            || owned_plugins.get(&item.target).copied() == Some(&digest))
                    {
                        item.sha256 = Some(digest);
                        item.status = "copied".to_string();
                    } else {
                        item.status = status;
                    }
                }
                Err(error) => {
                    item.status = format!("failed: {error}");
                }
            }
        }
    } else {
        for item in &mut items {
            if let Some(digest) = owned_plugins.get(&item.target) {
                item.sha256 = Some((*digest).clone());
                item.status = "copied".to_string();
            } else {
                item.status = "declined".to_string();
            }
        }
    }
    let completed = decision == "decline"
        || items
            .iter()
            .all(|item| matches!(item.status.as_str(), "copied" | "already_present"));
    let mut failed = false;
    if !completed {
        for item in &items {
            if !matches!(item.status.as_str(), "copied" | "already_present") {
                failed |= item.status != "conflict";
                eprintln!("{}: {}", item.status, item.target.display());
            }
        }
        eprintln!(
            "Migration incomplete. Existing files were kept. Review `herdr migration inspect`, resolve conflicts and retry with `herdr migration accept`."
        );
    }
    let config_path = target.join("config/config.toml");
    if items
        .iter()
        .any(|item| item.status == "copied" && item.target == config_path)
    {
        eprintln!(
            "Configuration copied. If a Herdr server was already running, restart it when safe to apply startup settings such as terminal.kitty_graphics."
        );
    }
    records.retain(|old| old.source != source.id || old.target != target);
    let record = MigrationRecord {
        source: source.id,
        target,
        decision: decision.to_string(),
        completed,
        timestamp: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_secs())
            .unwrap_or(0),
        version: crate::build_info::version().to_string(),
        items,
    };
    records.push(record);
    write_records(&records)?;
    Ok(i32::from(!completed && (explicit || failed)))
}

fn has_symlink_ancestor(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return true;
    };
    let mut current = root.to_path_buf();
    if fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return true;
    }
    for component in relative.components() {
        if !matches!(component, Component::Normal(_)) {
            return true;
        }
        current.push(component);
        if fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

fn reject_symlink_path(path: &Path) -> io::Result<()> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(io::Error::other(format!(
                "migration path contains symlink: {}",
                current.display()
            )));
        }
    }
    Ok(())
}

fn has_symlink_component(path: &Path) -> bool {
    let mut current = PathBuf::new();
    path.components().any(|component| {
        current.push(component);
        fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_symlink())
    })
}

fn copy_verified_no_replace(source: &Path, target: &Path) -> io::Result<(String, String)> {
    reject_symlink_path(source)?;
    reject_symlink_path(target)?;
    if let Some(parent) = target.parent() {
        reject_symlink_path(parent)?;
        fs::create_dir_all(parent)?;
        reject_symlink_path(parent)?;
    } else {
        return Err(io::Error::other("migration destination has no parent"));
    }
    let bytes = fs::read(source)?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if let Ok(existing) = fs::read(target) {
        return if existing == bytes {
            Ok(("already_present".to_string(), digest))
        } else {
            Ok(("conflict".to_string(), digest))
        };
    }
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    let temporary = parent.join(format!(
        ".migration-copy-{}-{}",
        std::process::id(),
        unique_suffix()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&temporary)?;
    let source_permissions = fs::metadata(source)?.permissions();
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        if fs::read(&temporary)? != bytes {
            return Err(io::Error::other("migration copy verification failed"));
        }
        fs::set_permissions(&temporary, source_permissions)?;
        match fs::hard_link(&temporary, target) {
            Ok(()) => Ok(("copied".to_string(), digest.clone())),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                reject_symlink_path(target)?;
                let existing = fs::read(target)?;
                if existing == bytes {
                    Ok(("already_present".to_string(), digest.clone()))
                } else {
                    Ok(("conflict".to_string(), digest))
                }
            }
            Err(error) => Err(error),
        }
    })();
    let _ = fs::remove_file(&temporary);
    result
}

fn is_plugin_target(target_root: &Path, target: &Path) -> bool {
    target.starts_with(target_root.join("config").join("plugins"))
}

fn unique_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0)
}

pub fn maybe_run_startup() -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Ok(());
    }
    let report = inspection()?;
    if !report.pending {
        return Ok(());
    }
    eprintln!(
        "Herdr found existing data.\nSource: {}\nTarget: {}",
        report.source.as_deref().unwrap_or("unknown"),
        report.target.display()
    );
    for item in &report.items {
        eprintln!("  {} -> {}", item.source.display(), item.target.display());
    }
    eprintln!("Copy existing data? [y/yes or n/no]");
    let mut answer = String::new();
    if io::stdin().lock().read_line(&mut answer)? == 0 {
        return Ok(());
    }
    let decision = match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => "accept",
        "n" | "no" => "decline",
        _ => return Ok(()),
    };
    let code = decide(decision, false)?;
    if code != 0 {
        return Err(io::Error::other(
            "migration did not complete; retry with `herdr migration accept`",
        ));
    }
    Ok(())
}
