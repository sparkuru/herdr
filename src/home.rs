use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const HERDR_HOME_ENV_VAR: &str = "HERDR_HOME";

const LEGACY_FORK_MARKERS: &[&str] = &[".herdr-fork", "herdr-fork.toml"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeLayout {
    pub root: PathBuf,
    pub bin: PathBuf,
    pub packages: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
    pub logs: PathBuf,
    pub run: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct OwnedInstallFile {
    pub path: PathBuf,
    pub version: String,
    pub sha256: String,
}

/// Build an ownership inventory for files explicitly installed by Herdr.
///
/// Native files are deliberately not discoverable through this API. Callers
/// must provide a version and relative paths, and an absolute HERDR_HOME must
/// be explicitly selected for the inventory to exist.
#[allow(dead_code)] // The deployment stage consumes this production API.
pub fn explicit_install_inventory(
    version: &str,
    relative_paths: &[PathBuf],
) -> Result<Vec<OwnedInstallFile>, String> {
    if !layout().root.is_absolute() {
        return Err("install inventory requires an absolute home".to_string());
    }
    if version.is_empty()
        || version == "."
        || version == ".."
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("install version must be one path component".to_string());
    }

    let install_root = crate::config::packages_dir()
        .join("installed")
        .join(version);
    reject_symlink_ancestors(&install_root)?;
    let mut inventory = Vec::with_capacity(relative_paths.len());
    for path in relative_paths {
        validate_relative_install_path(path)?;
        let absolute_path = install_root.join(path);
        validate_install_file(&install_root, path, &absolute_path)?;
        let bytes = std::fs::read(&absolute_path).map_err(|error| {
            format!(
                "failed to read explicitly installed file {}: {error}",
                absolute_path.display()
            )
        })?;
        use sha2::{Digest as _, Sha256};
        let digest = Sha256::digest(bytes);
        inventory.push(OwnedInstallFile {
            path: absolute_path,
            version: version.to_string(),
            sha256: format!("{digest:x}"),
        });
    }

    let inventory_path = layout()
        .state
        .join("installations")
        .join(format!("{version}.json"));
    reject_symlink_ancestors(&inventory_path)?;
    if let Some(parent) = inventory_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create install inventory directory: {error}"))?;
    }
    let json = serde_json::to_vec_pretty(&inventory)
        .map_err(|error| format!("failed to serialize install inventory: {error}"))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&inventory_path)
        .map_err(|error| {
            format!(
                "failed to create install inventory {}: {error}",
                inventory_path.display()
            )
        })?;
    file.write_all(&json)
        .map_err(|error| format!("failed to write install inventory: {error}"))?;
    Ok(inventory)
}

/// Hidden command used by an installed binary to publish its own ownership
/// record after a no-replace remote installation.
pub fn record_installation(args: &[String]) -> std::io::Result<()> {
    let mut version = None;
    let mut path = None;
    let mut sha256 = None;
    let mut remaining = args;
    while let Some((flag, value)) = remaining.split_first_chunk::<2>() {
        match flag[0].as_str() {
            "--version" => version = Some(flag[1].clone()),
            "--path" => path = Some(flag[1].clone()),
            "--sha256" => sha256 = Some(flag[1].clone()),
            _ => return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "usage: herdr installation record --version <version> --path <path> --sha256 <sha256>")),
        }
        remaining = value;
    }
    if !remaining.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "usage: herdr installation record --version <version> --path <path> --sha256 <sha256>",
        ));
    }
    let version = version.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "missing installation version",
        )
    })?;
    let path = PathBuf::from(path.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "missing installation path",
        )
    })?);
    let expected = sha256.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "missing installation digest",
        )
    })?;
    if crate::build_info::version() != version {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "installation version does not match this executable",
        ));
    }
    if path.file_name().and_then(|name| name.to_str()) != Some("herdr") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "installation path must end in herdr",
        ));
    }
    let install_root = crate::config::packages_dir()
        .join("installed")
        .join(&version);
    let relative = path.strip_prefix(&install_root).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "installation path is outside the managed version directory",
        )
    })?;
    if relative != std::path::Path::new("herdr") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "installation path must be the managed herdr executable",
        ));
    }
    let current_exe = std::env::current_exe()?;
    if std::fs::canonicalize(&current_exe)? != std::fs::canonicalize(&path)? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "installation record must be written by its own executable",
        ));
    }
    let bytes = std::fs::read(&path)?;
    use sha2::{Digest as _, Sha256};
    let actual = format!("{:x}", Sha256::digest(bytes));
    if actual != expected {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "installation digest does not match",
        ));
    }
    let _ = explicit_install_inventory(&version, &[relative.to_path_buf()])
        .map_err(std::io::Error::other)?;
    Ok(())
}

fn validate_relative_install_path(path: &std::path::Path) -> Result<(), String> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Err(format!(
            "installed file path must be relative and scoped: {}",
            path.display()
        ));
    }
    Ok(())
}

fn validate_install_file(
    install_root: &std::path::Path,
    relative_path: &std::path::Path,
    absolute_path: &std::path::Path,
) -> Result<(), String> {
    let mut current = install_root.to_path_buf();
    for component in relative_path.components() {
        let std::path::Component::Normal(component) = component else {
            return Err(format!(
                "installed file path must be relative and scoped: {}",
                relative_path.display()
            ));
        };
        current.push(component);
        let metadata = std::fs::symlink_metadata(&current).map_err(|error| {
            format!(
                "failed to inspect installed file {}: {error}",
                current.display()
            )
        })?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "installed file path may not contain symlinks: {}",
                relative_path.display()
            ));
        }
    }
    if !std::fs::symlink_metadata(absolute_path)
        .map_err(|error| format!("failed to inspect installed file: {error}"))?
        .file_type()
        .is_file()
    {
        return Err(format!(
            "installed path is not a regular file: {}",
            relative_path.display()
        ));
    }
    Ok(())
}

fn reject_symlink_ancestors(path: &std::path::Path) -> Result<(), String> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "scoped install path may not contain symlink ancestors: {}",
                    current.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "failed to inspect scoped install path {}: {error}",
                    current.display()
                ));
            }
        }
    }
    Ok(())
}

impl HomeLayout {
    fn new(root: PathBuf) -> Self {
        Self {
            bin: root.join("bin"),
            packages: root.join("packages"),
            config: root.join("config"),
            data: root.join("data"),
            state: root.join("state"),
            cache: root.join("cache"),
            logs: root.join("logs"),
            run: root.join("run"),
            root,
        }
    }

    fn with_state(mut self, state: PathBuf) -> Self {
        self.state = state;
        self
    }

    fn legacy(root: PathBuf, state: PathBuf) -> Self {
        Self {
            root: root.clone(),
            bin: root.join("bin"),
            packages: root.join("packages"),
            config: root.clone(),
            data: root.clone(),
            state,
            cache: root.join("cache"),
            logs: root.clone(),
            run: root,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Inputs {
    explicit_home: Option<PathBuf>,
    home: Option<PathBuf>,
    xdg_config: Option<PathBuf>,
    xdg_state: Option<PathBuf>,
    appdata: Option<PathBuf>,
    local_appdata: Option<PathBuf>,
    app_name: &'static str,
}

static CACHE: OnceLock<Mutex<Option<(Inputs, HomeLayout)>>> = OnceLock::new();

pub fn layout() -> HomeLayout {
    let inputs = Inputs {
        explicit_home: env_path(HERDR_HOME_ENV_VAR),
        home: env_path(if cfg!(windows) { "USERPROFILE" } else { "HOME" }),
        xdg_config: env_path("XDG_CONFIG_HOME"),
        xdg_state: env_path("XDG_STATE_HOME"),
        appdata: env_path("APPDATA"),
        local_appdata: env_path("LOCALAPPDATA"),
        app_name: crate::config::app_dir_name(),
    };

    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut cached) = cache.lock() {
        if let Some((previous, layout)) = cached.as_ref() {
            if previous == &inputs {
                return layout.clone();
            }
        }
        let resolved = resolve(&inputs);
        *cached = Some((inputs, resolved.clone()));
        resolved
    } else {
        resolve(&inputs)
    }
}

fn resolve(inputs: &Inputs) -> HomeLayout {
    if let Some(explicit) = inputs
        .explicit_home
        .as_ref()
        .filter(|path| path.is_absolute())
    {
        return HomeLayout::new(explicit.clone());
    }

    if cfg!(debug_assertions) && inputs.xdg_config.is_some() {
        if let (Some(root), Some(state)) = (legacy_root(inputs), legacy_state_root(inputs)) {
            return HomeLayout::legacy(root, state);
        }
    }

    let default_root =
        inputs
            .home
            .clone()
            .unwrap_or_else(std::env::temp_dir)
            .join(if cfg!(debug_assertions) {
                ".herdr-dev"
            } else {
                ".herdr"
            });

    let layout = legacy_layout(inputs).unwrap_or_else(|| HomeLayout::new(default_root));
    if cfg!(debug_assertions) && inputs.xdg_state.is_some() {
        if let Some(state) = legacy_state_root(inputs) {
            return layout.with_state(state);
        }
    }
    layout
}

fn legacy_layout(inputs: &Inputs) -> Option<HomeLayout> {
    let legacy_root = legacy_root(inputs)?;
    if !legacy_root.is_dir() {
        return None;
    }

    let has_marker = LEGACY_FORK_MARKERS.iter().any(|marker| {
        std::fs::symlink_metadata(legacy_root.join(marker))
            .is_ok_and(|metadata| metadata.file_type().is_file())
    });
    if !has_marker {
        return None;
    }

    let state_root = legacy_state_root(inputs)?;
    Some(HomeLayout::legacy(legacy_root, state_root))
}

fn legacy_state_root(inputs: &Inputs) -> Option<PathBuf> {
    let state_root = inputs
        .xdg_state
        .clone()
        .or_else(|| {
            if cfg!(windows) {
                inputs.local_appdata.clone()
            } else {
                None
            }
        })
        .or_else(|| {
            inputs
                .home
                .clone()
                .map(|home| home.join(".local").join("state"))
        })
        .unwrap_or_else(std::env::temp_dir)
        .join(inputs.app_name);
    Some(state_root)
}

pub(crate) fn legacy_session_socket_path(name: Option<&str>, client: bool) -> Option<PathBuf> {
    if env_path(HERDR_HOME_ENV_VAR).is_some() {
        return None;
    }
    let root = legacy_root(&Inputs {
        explicit_home: env_path(HERDR_HOME_ENV_VAR),
        home: env_path(if cfg!(windows) { "USERPROFILE" } else { "HOME" }),
        xdg_config: env_path("XDG_CONFIG_HOME"),
        xdg_state: env_path("XDG_STATE_HOME"),
        appdata: env_path("APPDATA"),
        local_appdata: env_path("LOCALAPPDATA"),
        app_name: crate::config::app_dir_name(),
    })?;
    let root = match name {
        Some(name) => root.join("sessions").join(name),
        None => root,
    };
    Some(root.join(if client {
        "herdr-client.sock"
    } else {
        "herdr.sock"
    }))
}

fn legacy_root(inputs: &Inputs) -> Option<PathBuf> {
    let config_root = inputs
        .xdg_config
        .clone()
        .or_else(|| {
            if cfg!(windows) {
                inputs.appdata.clone()
            } else {
                None
            }
        })
        .or_else(|| inputs.home.clone().map(|home| home.join(".config")))?;
    Some(config_root.join(inputs.app_name))
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_absolute_home_wins_over_legacy_xdg() {
        let explicit = std::env::temp_dir().join("herdr-explicit");
        let inputs = Inputs {
            explicit_home: Some(explicit.clone()),
            home: Some(PathBuf::from("/tmp/user")),
            xdg_config: Some(PathBuf::from("/tmp/legacy")),
            xdg_state: None,
            appdata: None,
            local_appdata: None,
            app_name: "herdr",
        };
        assert_eq!(resolve(&inputs).root, explicit);
    }

    #[test]
    fn layout_has_separate_runtime_directories() {
        let layout = HomeLayout::new(PathBuf::from("/tmp/herdr"));
        assert_ne!(layout.config, layout.data);
        assert_ne!(layout.data, layout.state);
        assert_ne!(layout.state, layout.run);
        assert_ne!(layout.cache, layout.logs);
    }

    #[test]
    fn explicit_inventory_rejects_native_or_unscoped_paths() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let previous = std::env::var_os(HERDR_HOME_ENV_VAR);
        let root =
            std::env::temp_dir().join(format!("herdr-explicit-inventory-{}", std::process::id()));
        let file = root.join("packages/installed/1/herdr");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"herdr").unwrap();
        std::env::set_var(HERDR_HOME_ENV_VAR, &root);
        assert!(explicit_install_inventory("1", &[PathBuf::from("../native")]).is_err());
        assert!(explicit_install_inventory("1", &[PathBuf::from("/etc/herdr")]).is_err());
        let inventory = explicit_install_inventory("1", &[PathBuf::from("herdr")]).unwrap();
        assert_eq!(inventory[0].path, file);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(
                &std::fs::read(root.join("state/installations/1.json")).unwrap()
            )
            .unwrap()[0]["sha256"]
                .as_str()
                .unwrap()
                .len(),
            64
        );
        assert!(explicit_install_inventory("1", &[PathBuf::from("herdr")]).is_err());
        match previous {
            Some(value) => std::env::set_var(HERDR_HOME_ENV_VAR, value),
            None => std::env::remove_var(HERDR_HOME_ENV_VAR),
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_layout_requires_a_fork_marker_when_not_running() {
        let root = std::env::temp_dir().join(format!("herdr-home-legacy-{}", std::process::id()));
        let legacy = root.join("herdr");
        std::fs::create_dir_all(&legacy).unwrap();
        let inputs = Inputs {
            explicit_home: None,
            home: Some(root.clone()),
            xdg_config: Some(root.clone()),
            xdg_state: None,
            appdata: None,
            local_appdata: None,
            app_name: "herdr",
        };
        assert!(legacy_layout(&inputs).is_none());
        std::fs::write(legacy.join(".herdr-fork"), b"").unwrap();
        assert_eq!(legacy_layout(&inputs).unwrap().config, legacy);
        let _ = std::fs::remove_dir_all(root);
    }
}
