use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::session;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StopAllResult {
    pub name: String,
    pub outcome: StopAllOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StopAllOutcome {
    Stopped,
    AlreadyStopped,
    Failed(String),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct StopAllReport {
    pub results: Vec<StopAllResult>,
    pub errors: Vec<String>,
}

impl StopAllReport {
    pub(crate) fn is_success(&self) -> bool {
        self.errors.is_empty()
            && self
                .results
                .iter()
                .all(|result| !matches!(result.outcome, StopAllOutcome::Failed(_)))
    }
}

pub(crate) fn run(args: &[String]) -> std::io::Result<i32> {
    if args != ["--all"] {
        eprintln!("usage: herdr server stop --all");
        return Ok(2);
    }

    eprintln!("warning: stopping all sessions will terminate their pane processes.");
    let report = stop_all_sessions();
    print_report(&report);
    Ok(i32::from(!report.is_success()))
}

/// Stop every session belonging to the current Herdr home and user.
///
/// This deliberately uses raw, derived session socket paths rather than
/// active-session or environment-overridden paths. Waiting sessions use the
/// authenticated supervisor stop path. Keep ordinary saved layouts intact.
pub(crate) fn stop_all_sessions() -> StopAllReport {
    let mut report = StopAllReport::default();
    let names = session_names(&mut report.errors);
    for name in names {
        let display_name = name
            .as_deref()
            .unwrap_or(session::DEFAULT_SESSION_NAME)
            .to_string();
        let outcome = stop_one(name.as_deref(), &display_name);
        report.results.push(StopAllResult {
            name: display_name,
            outcome,
        });
    }
    report
}

pub(crate) fn session_names(errors: &mut Vec<String>) -> BTreeSet<Option<String>> {
    let mut names = BTreeSet::from([None]);

    for (root, label) in [
        (crate::config::data_dir().join("sessions"), "data"),
        (crate::config::run_dir().join("sessions"), "run"),
    ] {
        if let Err(error) = reject_socket_symlink_ancestors(&root) {
            errors.push(format!(
                "cannot inspect {label} sessions at {}: {error}",
                root.display()
            ));
            continue;
        }
        match session_names_in(&root) {
            Ok(found) => names.extend(found.into_iter().map(Some)),
            Err(error) => errors.push(format!(
                "cannot enumerate {label} sessions at {}: {error}",
                root.display()
            )),
        }
    }

    names
}

fn stop_one(name: Option<&str>, display_name: &str) -> StopAllOutcome {
    let (_, client_socket) = match raw_session_paths(name) {
        Ok(paths) => paths,
        Err(error) => return StopAllOutcome::Failed(error),
    };
    let info = session::session_info(name);
    if let Some(error) = info.connection_error {
        StopAllOutcome::Failed(error)
    } else if !info.running && socket_reachable(&client_socket) {
        StopAllOutcome::Failed(format!(
            "session {display_name} API is stopped but its client socket is still reachable"
        ))
    } else if !info.running {
        #[cfg(herdr_pty_supervisor)]
        match crate::server::batch::stop_waiting(&session::api_socket_path_for(name)) {
            Ok(true) => return StopAllOutcome::Stopped,
            Err(error) => return StopAllOutcome::Failed(error.to_string()),
            Ok(false) => {}
        }
        StopAllOutcome::AlreadyStopped
    } else {
        match session::stop_session(name) {
            Ok(_) => StopAllOutcome::Stopped,
            Err(error) => StopAllOutcome::Failed(error),
        }
    }
}

pub(crate) fn socket_reachable(path: &Path) -> bool {
    crate::ipc::connect_local_stream(path).is_ok()
}

fn print_report(report: &StopAllReport) {
    for result in &report.results {
        match &result.outcome {
            StopAllOutcome::Stopped => println!("stopped session {}", result.name),
            StopAllOutcome::AlreadyStopped => {
                println!("session {} already stopped", result.name)
            }
            StopAllOutcome::Failed(error) => {
                eprintln!("failed to stop session {}: {error}", result.name)
            }
        }
    }
    for error in &report.errors {
        eprintln!("{error}");
    }
}

fn session_names_in(sessions_dir: &Path) -> Result<Vec<String>, String> {
    match std::fs::symlink_metadata(sessions_dir) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err("session directory is a symbolic link".to_string())
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err("session path is not a directory".to_string())
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    }

    let entries = std::fs::read_dir(sessions_dir).map_err(|error| error.to_string())?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let metadata = entry
            .file_type()
            .map_err(|error| format!("{}: {error}", entry.path().display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == session::DEFAULT_SESSION_NAME {
            continue;
        }
        if metadata.is_symlink() {
            return Err(format!(
                "session path may not be a symbolic link: {}",
                entry.path().display()
            ));
        }
        if !metadata.is_dir() {
            continue;
        }
        session::validate_name(&name)
            .map_err(|error| format!("unsafe session path {}: {error}", entry.path().display()))?;
        names.push(name);
    }
    Ok(names)
}

pub(crate) fn raw_session_paths(name: Option<&str>) -> Result<(PathBuf, PathBuf), String> {
    let api = session::api_socket_path_for(name);
    let client = session::client_socket_path_for(name);
    let run_root = crate::config::run_dir();
    let expected_parent = match name {
        Some(name) => run_root.join("sessions").join(name),
        None => run_root.clone(),
    };
    for path in [&api, &client] {
        if path.parent() != Some(expected_parent.as_path()) {
            return Err(format!("unsafe socket path: {}", path.display()));
        }
        reject_socket_symlink_ancestors(path)?;
        reject_invalid_socket_entry(path)?;
    }
    Ok((api, client))
}

pub(super) fn reject_socket_symlink_ancestors(path: &Path) -> Result<(), String> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        #[cfg(windows)]
        if matches!(component, std::path::Component::Prefix(_)) {
            continue;
        }
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "unsafe socket path contains a symbolic link: {}",
                    current.display()
                ))
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot inspect {}: {error}", current.display())),
        }
    }
    Ok(())
}

fn reject_invalid_socket_entry(path: &Path) -> Result<(), String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
        // geteuid is the ownership boundary for local IPC; this read-only libc
        // query has no pointers or mutable state and cannot fail.
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err(format!(
                "socket is not owned by the current user: {}",
                path.display()
            ));
        }
        if !metadata.file_type().is_socket() {
            return Err(format!("socket path is not a socket: {}", path.display()));
        }
    }
    #[cfg(windows)]
    {
        if !metadata.is_file() {
            return Err(format!(
                "expected a Windows socket marker: {}",
                path.display()
            ));
        }
        let marker = std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read socket marker {}: {error}", path.display()))?;
        let valid = marker
            .trim_end_matches(['\r', '\n'])
            .split_once(':')
            .is_some_and(|(pid, nanos)| {
                !pid.is_empty()
                    && !nanos.is_empty()
                    && pid.parse::<u32>().is_ok()
                    && nanos.parse::<u128>().is_ok()
            });
        if !valid {
            return Err(format!(
                "socket path is an invalid Windows socket marker: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_is_successful_for_stopped_results() {
        let report = StopAllReport {
            results: vec![StopAllResult {
                name: "default".to_string(),
                outcome: StopAllOutcome::AlreadyStopped,
            }],
            errors: Vec::new(),
        };
        assert!(report.is_success());
    }

    #[test]
    fn report_is_failed_when_one_session_fails() {
        let report = StopAllReport {
            results: vec![StopAllResult {
                name: "work".to_string(),
                outcome: StopAllOutcome::Failed("not reachable".to_string()),
            }],
            errors: Vec::new(),
        };
        assert!(!report.is_success());
    }
}
