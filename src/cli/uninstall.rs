use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::home::{HomeLayout, OwnedInstallFile};

const USAGE: &str =
    "usage: herdr uninstall [--json] [--inspect] [--purge-data] [--confirm PLAN_DIGEST] [--confirm-data DATA_DIGEST]";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct Plan {
    user: String,
    host: String,
    root: PathBuf,
    version: String,
    files: Vec<OwnedInstallFile>,
    data_files: Vec<PathBuf>,
    purge_data: bool,
    digest: String,
    data_digest: Option<String>,
    #[serde(skip)]
    data_hashes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct Inspection<'a> {
    installed: bool,
    user: &'a str,
    host: &'a str,
    root: &'a Path,
    version: Option<&'a str>,
    files: &'a [OwnedInstallFile],
    data_files: &'a [PathBuf],
    purge_data: bool,
    plan_digest: Option<&'a str>,
    data_plan_digest: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
struct InventoryEntry {
    path: PathBuf,
    version: String,
    sha256: String,
}

pub(crate) fn run(args: &[String]) -> io::Result<i32> {
    let options = match Options::parse(args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return Ok(2);
        }
    };
    if options.help {
        return Ok(0);
    }
    if options.confirm_data.is_some() && !options.purge_data {
        eprintln!("--confirm-data requires --purge-data");
        return Ok(2);
    }
    if options.inspect && (options.confirm.is_some() || options.confirm_data.is_some()) {
        eprintln!("--inspect cannot be combined with --confirm");
        return Ok(2);
    }

    let layout = crate::home::layout();
    let mut plan = match build_plan(&layout, options.purge_data) {
        Ok(Some(plan)) => plan,
        Ok(None) => {
            if options.json {
                print_json(&Inspection {
                    installed: false,
                    user: &current_user(),
                    host: &current_host(),
                    root: &layout.root,
                    version: None,
                    files: &[],
                    data_files: &[],
                    purge_data: options.purge_data,
                    plan_digest: None,
                    data_plan_digest: None,
                })?;
            } else {
                println!("No managed Herdr installation found; nothing was removed.");
            }
            return Ok(0);
        }
        Err(error) => {
            eprintln!("cannot inspect the managed installation: {error}");
            return Ok(1);
        }
    };

    if options.confirm.is_none() {
        if options.inspect || options.json || !io::stdin().is_terminal() {
            if options.json {
                print_json(&Inspection {
                    installed: true,
                    user: &plan.user,
                    host: &plan.host,
                    root: &plan.root,
                    version: Some(&plan.version),
                    files: &plan.files,
                    data_files: &plan.data_files,
                    purge_data: plan.purge_data,
                    plan_digest: Some(&plan.digest),
                    data_plan_digest: plan.data_digest.as_deref(),
                })?;
            } else {
                print_plan(&plan);
            }
            return Ok(0);
        }
        print_plan(&plan);
        if !confirm_prompt("Stop Herdr sessions and remove the reviewed program files?")? {
            println!("Uninstall cancelled.");
            return Ok(0);
        }
        if plan.purge_data
            && !confirm_prompt("Also remove the separately listed Herdr data files?")?
        {
            plan = build_plan(&layout, false)
                .map_err(io::Error::other)?
                .ok_or_else(|| io::Error::other("managed installation disappeared"))?;
        }
        if plan.purge_data {
            // Interactive data approval is the separate data confirmation.
            if plan.data_digest.is_none() {
                return Err(io::Error::other("data confirmation plan is unavailable"));
            }
        }
        let expected = plan.digest.clone();
        let expected_data = plan.data_digest.clone();
        let options = Options {
            confirm: Some(expected),
            confirm_data: expected_data,
            ..options
        };
        return execute_plan(&layout, plan, options);
    }

    execute_plan(&layout, plan, options)
}

fn execute_plan(layout: &HomeLayout, plan: Plan, options: Options) -> io::Result<i32> {
    if options.confirm.is_none() {
        if options.json {
            print_plan(&plan);
        }
        return Ok(0);
    }

    let expected = options.confirm.as_deref().unwrap_or_default();
    if expected != plan.digest {
        eprintln!(
            "plan digest does not match; inspect again and confirm the current plan (expected {})",
            plan.digest
        );
        return Ok(1);
    }
    if options.purge_data {
        let Some(expected_data) = options.confirm_data.as_deref() else {
            eprintln!(
                "purging data requires a separate --confirm-data {} confirmation",
                plan.data_digest.as_deref().unwrap_or("unavailable")
            );
            return Ok(1);
        };
        if Some(expected_data) != plan.data_digest.as_deref() {
            eprintln!("data plan digest does not match; no files were removed");
            return Ok(1);
        }
    }

    // The confirmation covers both stopping sessions and removing the reviewed
    // files. Data is a separate choice because it is never implied by removal.
    let stop_report = crate::cli::stop_all::stop_all_sessions();
    if !stop_report.is_success() {
        eprintln!("not removing files because one or more sessions could not be stopped");
        return Ok(1);
    }

    let current = build_plan(layout, options.purge_data)
        .map_err(io::Error::other)?
        .ok_or_else(|| io::Error::other("managed installation disappeared after confirmation"))?;
    if current.digest != plan.digest || current.data_digest != plan.data_digest {
        eprintln!("installation changed after confirmation; no files were removed");
        return Ok(1);
    }

    remove_plan(layout, &current)?;
    if options.json {
        print_json(&serde_json::json!({
            "removed": true,
            "user": current.user,
            "host": current.host,
            "root": current.root,
            "version": current.version,
            "files": current.files,
            "data_files": current.data_files,
            "purge_data": current.purge_data,
            "plan_digest": current.digest,
            "data_plan_digest": current.data_digest,
        }))?;
    } else {
        println!("Removed the reviewed Herdr installation.");
        if current.purge_data {
            println!("Removed the reviewed Herdr data files.");
        } else {
            println!("Herdr data and migration decisions were kept.");
        }
    }
    Ok(0)
}

#[derive(Debug, Default)]
struct Options {
    json: bool,
    inspect: bool,
    purge_data: bool,
    confirm: Option<String>,
    confirm_data: Option<String>,
    help: bool,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut index = 0;
        while let Some(arg) = args.get(index) {
            match arg.as_str() {
                "--json" => options.json = true,
                "--inspect" => options.inspect = true,
                "--purge-data" => options.purge_data = true,
                value if value.starts_with("--confirm=") => {
                    let digest = value.trim_start_matches("--confirm=");
                    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                        return Err("confirmation must be a SHA-256 plan digest".to_string());
                    }
                    options.confirm = Some(digest.to_string());
                }
                value if value.starts_with("--confirm-data=") => {
                    let digest = value.trim_start_matches("--confirm-data=");
                    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                        return Err("data confirmation must be a SHA-256 plan digest".to_string());
                    }
                    options.confirm_data = Some(digest.to_string());
                }
                "--confirm" => {
                    index += 1;
                    let Some(digest) = args.get(index) else {
                        return Err(USAGE.to_string());
                    };
                    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                        return Err("confirmation must be a SHA-256 plan digest".to_string());
                    }
                    options.confirm = Some(digest.clone());
                }
                "--confirm-data" => {
                    index += 1;
                    let Some(digest) = args.get(index) else {
                        return Err(USAGE.to_string());
                    };
                    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                        return Err("data confirmation must be a SHA-256 plan digest".to_string());
                    }
                    options.confirm_data = Some(digest.clone());
                }
                "help" | "--help" | "-h" => {
                    eprintln!("{USAGE}");
                    options.help = true;
                }
                _ => return Err(format!("unknown uninstall option: {arg}\n{USAGE}")),
            }
            index += 1;
        }
        Ok(options)
    }
}

fn build_plan(layout: &HomeLayout, purge_data: bool) -> Result<Option<Plan>, String> {
    reject_external_xdg_paths(layout)?;
    reject_legacy_layout(layout)?;
    reject_path_ancestors(&layout.root)?;
    let inventory_dir = layout.state.join("installations");
    let Some(version) = find_single_inventory(&inventory_dir)? else {
        return Ok(None);
    };
    let inventory_path = inventory_dir.join(format!("{version}.json"));
    let files = read_inventory(layout, &version, &inventory_path)?;
    let data_files = if purge_data {
        collect_data_files(layout)?
    } else {
        Vec::new()
    };
    let user = current_user();
    let host = current_host();
    let mut plan = Plan {
        user,
        host,
        root: layout.root.clone(),
        version,
        files,
        data_files,
        purge_data,
        digest: String::new(),
        data_digest: None,
        data_hashes: Vec::new(),
    };
    let data_files_for_digest = plan.data_files.clone();
    plan.purge_data = false;
    plan.data_files.clear();
    plan.digest = plan_digest(&plan)?;
    plan.data_files = data_files_for_digest;
    plan.data_hashes = plan
        .data_files
        .iter()
        .map(|path| file_digest(path))
        .collect::<Result<Vec<_>, _>>()?;
    if purge_data {
        plan.purge_data = true;
        plan.data_digest = Some(data_plan_digest(&plan)?);
    }
    Ok(Some(plan))
}

fn reject_external_xdg_paths(layout: &HomeLayout) -> Result<(), String> {
    for (name, path) in [
        ("state", &layout.state),
        ("config", &layout.config),
        ("data", &layout.data),
        ("logs", &layout.logs),
        ("packages", &layout.packages),
    ] {
        if !path.is_absolute() || !path.starts_with(&layout.root) {
            return Err(format!(
                "resolved {name} path points outside the selected Herdr home: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

fn find_single_inventory(directory: &Path) -> Result<Option<String>, String> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("installation inventory directory is not a normal directory".to_string());
    }

    let mut versions = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if file_type.is_symlink() {
            return Err(format!(
                "inventory contains a symbolic link: {}",
                entry.path().display()
            ));
        }
        if !file_type.is_file() {
            return Err(format!(
                "inventory contains a non-file: {}",
                entry.path().display()
            ));
        }
        let Some(version) = name.strip_suffix(".json") else {
            return Err(format!(
                "unknown inventory file: {}",
                entry.path().display()
            ));
        };
        validate_version(version)?;
        versions.push(version.to_string());
    }
    versions.sort();
    versions.dedup();
    match versions.as_slice() {
        [] => Ok(None),
        [version] => Ok(Some(version.clone())),
        _ => Err("more than one managed installation is present; ownership is ambiguous".into()),
    }
}

fn read_inventory(
    layout: &HomeLayout,
    version: &str,
    inventory_path: &Path,
) -> Result<Vec<OwnedInstallFile>, String> {
    validate_owned_file(inventory_path)?;
    let entries: Vec<InventoryEntry> =
        serde_json::from_slice(&fs::read(inventory_path).map_err(|error| error.to_string())?)
            .map_err(|error| format!("invalid installation inventory: {error}"))?;
    if entries.len() != 1 {
        return Err("installation inventory must contain exactly the managed herdr file".into());
    }

    let install_root = layout.packages.join("installed").join(version);
    reject_path_ancestors(&install_root)?;
    let mut seen = BTreeSet::new();
    let mut files = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.version != version || entry.sha256.len() != 64 {
            return Err("installation inventory has an invalid version or digest".into());
        }
        if !entry.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("installation inventory has a non-hex digest".into());
        }
        let expected_path = install_root.join("herdr");
        if entry.path != expected_path
            || !entry.path.is_absolute()
            || !entry.path.starts_with(&install_root)
            || entry
                .path
                .components()
                .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
        {
            return Err(format!(
                "inventory path is outside the managed install: {}",
                entry.path.display()
            ));
        }
        if !seen.insert(entry.path.clone()) {
            return Err(format!(
                "inventory contains a duplicate path: {}",
                entry.path.display()
            ));
        }
        validate_owned_file(&entry.path)?;
        let digest = file_digest(&entry.path)?;
        if !digest.eq_ignore_ascii_case(&entry.sha256) {
            return Err(format!(
                "managed file digest changed: {}",
                entry.path.display()
            ));
        }
        files.push(OwnedInstallFile {
            path: entry.path,
            version: entry.version,
            sha256: entry.sha256.to_ascii_lowercase(),
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

fn collect_data_files(layout: &HomeLayout) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for path in [
        layout.config.join("config.toml"),
        layout.config.join("plugins.json"),
        layout.data.join("session.json"),
        layout.data.join("session-history.json"),
        layout.state.join("migration-check.json"),
        layout.logs.join("herdr.log"),
        layout.logs.join("herdr-client.log"),
        layout.logs.join("herdr-server.log"),
    ] {
        add_known_data_file(&path, &mut files)?;
    }
    collect_known_session_files(
        &layout.data.join("sessions"),
        &mut files,
        &["session.json", "session-history.json"],
    )?;
    collect_known_session_files(
        &layout.logs.join("sessions"),
        &mut files,
        &["herdr.log", "herdr-client.log", "herdr-server.log"],
    )?;
    collect_migration_owned_plugins(layout, &mut files)?;
    collect_verified_package_cache(layout, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_migration_owned_plugins(
    layout: &HomeLayout,
    files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let record_path = layout.state.join("migration-check.json");
    let content = match fs::read_to_string(&record_path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Ok(()),
    };
    let Ok(records) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Ok(());
    };
    let Some(records) = records.as_array() else {
        return Ok(());
    };
    let plugin_root = layout.config.join("plugins");
    for record in records {
        let Some(items) = record.get("items").and_then(serde_json::Value::as_array) else {
            continue;
        };
        for item in items {
            if item.get("status").and_then(serde_json::Value::as_str) != Some("copied") {
                continue;
            }
            let Some(path) = item.get("target").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let path = PathBuf::from(path);
            if !path.is_absolute()
                || !path.starts_with(&plugin_root)
                || path
                    .components()
                    .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
            {
                continue;
            }
            let Some(digest) = item.get("sha256").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                continue;
            }
            validate_owned_file(&path)?;
            if file_digest(&path)?.eq_ignore_ascii_case(digest) && !files.contains(&path) {
                files.push(path);
            }
        }
    }
    Ok(())
}

fn collect_verified_package_cache(
    layout: &HomeLayout,
    files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let remote_root = layout.packages.join("remote");
    let metadata = match fs::symlink_metadata(&remote_root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("remote package cache is not a normal directory".into());
    }
    for version_entry in fs::read_dir(&remote_root).map_err(|error| error.to_string())? {
        let version_entry = version_entry.map_err(|error| error.to_string())?;
        if version_entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_symlink()
        {
            continue;
        }
        let version = version_entry.file_name().to_string_lossy().into_owned();
        if !valid_session_component(&version) || !version_entry.path().is_dir() {
            continue;
        }
        for archive_entry in
            fs::read_dir(version_entry.path()).map_err(|error| error.to_string())?
        {
            let archive_entry = archive_entry.map_err(|error| error.to_string())?;
            if archive_entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_symlink()
            {
                continue;
            }
            let archive = archive_entry.path();
            if !archive.is_file()
                || archive.extension().and_then(|value| value.to_str()) == Some("meta")
            {
                continue;
            }
            let metadata_path = archive.with_extension("meta");
            match fs::symlink_metadata(&metadata_path) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(format!(
                        "package cache metadata is a symbolic link: {}",
                        metadata_path.display()
                    ));
                }
                Ok(metadata) if !metadata.is_file() => {
                    return Err(format!(
                        "package cache metadata is not a regular file: {}",
                        metadata_path.display()
                    ));
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            }
            validate_owned_file(&metadata_path)?;
            let Ok(content) = fs::read_to_string(&metadata_path) else {
                continue;
            };
            let fields = content
                .lines()
                .filter_map(|line| line.split_once('='))
                .collect::<BTreeMap<_, _>>();
            let Some(target) = fields.get("target").copied() else {
                continue;
            };
            let Some(suffix) = package_suffix(target) else {
                continue;
            };
            let expected_name = format!("herdr-{version}-{target}{suffix}");
            if fields.get("version").copied() != Some(version.as_str())
                || archive.file_name().and_then(|value| value.to_str())
                    != Some(expected_name.as_str())
                || fields
                    .get("size")
                    .and_then(|value| value.parse::<u64>().ok())
                    != fs::metadata(&archive).ok().map(|value| value.len())
                || fields
                    .get("sha256")
                    .is_none_or(|value| file_digest(&archive).ok().as_deref() != Some(*value))
            {
                continue;
            }
            validate_owned_file(&archive)?;
            files.push(archive);
            files.push(metadata_path);
        }
    }
    Ok(())
}

fn package_suffix(target: &str) -> Option<&'static str> {
    match target {
        "linux-x86_64" | "linux-aarch64" | "macos-x86_64" | "macos-aarch64" | "windows-aarch64" => {
            Some(".tar.gz")
        }
        "windows-x86_64" => Some(".zip"),
        _ => None,
    }
}

fn add_known_data_file(path: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if metadata.file_type().is_symlink() {
        return Err(format!("data path is a symbolic link: {}", path.display()));
    }
    if !metadata.is_file() {
        return Err(format!(
            "known data path is not a regular file: {}",
            path.display()
        ));
    }
    validate_owned_file(path)?;
    files.push(path.to_path_buf());
    Ok(())
}

fn collect_known_session_files(
    directory: &Path,
    files: &mut Vec<PathBuf>,
    file_names: &[&str],
) -> Result<(), String> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "session data path is not a normal directory: {}",
            directory.display()
        ));
    }
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_symlink()
        {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !valid_session_component(&name) {
            continue;
        }
        let session_dir = entry.path();
        let session_type = entry.file_type().map_err(|error| error.to_string())?;
        if !session_type.is_dir() {
            continue;
        }
        for file_name in file_names {
            add_known_data_file(&session_dir.join(*file_name), files)?;
        }
    }
    Ok(())
}

fn valid_session_component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn remove_plan(layout: &HomeLayout, plan: &Plan) -> Result<(), io::Error> {
    for (file, expected_digest) in plan.data_files.iter().zip(&plan.data_hashes) {
        validate_owned_file(file).map_err(io::Error::other)?;
        if file_digest(file).map_err(io::Error::other)? != *expected_digest {
            return Err(io::Error::other(format!(
                "data file changed before removal: {}",
                file.display()
            )));
        }
    }
    for file in &plan.files {
        validate_owned_file(&file.path).map_err(io::Error::other)?;
        if file_digest(&file.path).map_err(io::Error::other)? != file.sha256 {
            return Err(io::Error::other(format!(
                "managed file changed before removal: {}",
                file.path.display()
            )));
        }
        fs::remove_file(&file.path)?;
    }
    if plan.purge_data {
        for path in &plan.data_files {
            fs::remove_file(path)?;
        }
    }
    let inventory = layout
        .state
        .join("installations")
        .join(format!("{}.json", plan.version));
    validate_owned_file(&inventory).map_err(io::Error::other)?;
    fs::remove_file(inventory)?;

    Ok(())
}

fn reject_legacy_layout(layout: &HomeLayout) -> Result<(), String> {
    if layout.config == layout.root || layout.data == layout.root || layout.logs == layout.root {
        return Err("legacy Herdr layout is not managed by uninstall".into());
    }
    Ok(())
}

fn reject_path_ancestors(path: &Path) -> Result<(), String> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "managed path contains a symbolic link: {}",
                    current.display()
                ))
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn validate_owned_file(path: &Path) -> Result<(), String> {
    reject_path_ancestors(path)?;
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "managed path is not a regular file: {}",
            path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // The current uid is the local ownership boundary for destructive CLI work.
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err(format!(
                "managed path belongs to another user: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

fn validate_version(version: &str) -> Result<(), String> {
    if version.is_empty()
        || version == "."
        || version == ".."
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("invalid installation version".into());
    }
    Ok(())
}

fn file_digest(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn plan_digest(plan: &Plan) -> Result<String, String> {
    let mut unsigned = plan.clone();
    unsigned.digest.clear();
    let bytes = serde_json::to_vec(&unsigned).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn data_plan_digest(plan: &Plan) -> Result<String, String> {
    let mut unsigned = plan.clone();
    unsigned.digest.clear();
    unsigned.data_digest = None;
    let mut bytes = serde_json::to_vec(&unsigned).map_err(|error| error.to_string())?;
    bytes.extend(serde_json::to_vec(&plan.data_hashes).map_err(|error| error.to_string())?);
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn current_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "unknown".to_string())
}

fn current_host() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(crate::platform::hostname)
        .unwrap_or_else(|| "unknown".to_string())
}

fn print_plan(plan: &Plan) {
    println!("Herdr uninstall plan");
    println!("  host: {}", plan.host);
    println!("  user: {}", plan.user);
    println!("  root: {}", plan.root.display());
    println!("  version: {}", plan.version);
    println!("  files:");
    for file in &plan.files {
        println!("    {}", file.path.display());
    }
    if plan.purge_data {
        println!("  data files:");
        for file in &plan.data_files {
            println!("    {}", file.display());
        }
        println!(
            "  data plan digest: {}",
            plan.data_digest.as_deref().unwrap_or("unavailable")
        );
    } else {
        println!("  data: keep (including migration decisions)");
    }
    println!("  plan digest: {}", plan.digest);
    println!("  confirmation explicitly approves stopping sessions and removing these files.");
}

fn print_json<T: Serialize>(value: &T) -> io::Result<()> {
    println!(
        "{}",
        serde_json::to_string(value).map_err(io::Error::other)?
    );
    Ok(())
}

fn confirm_prompt(question: &str) -> io::Result<bool> {
    print!("{question} [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}
