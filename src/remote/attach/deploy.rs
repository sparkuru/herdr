//! Small, side-effect-free deployment policy helpers.

use super::{RemoteHerdr, RemoteSsh};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

#[derive(serde::Deserialize)]
struct RemoteMigrationInspection {
    source: Option<String>,
    target: PathBuf,
    #[serde(default)]
    items: Vec<crate::migration::MigrationItem>,
    pending: bool,
}

pub(super) fn handle_remote_migration(ssh: &RemoteSsh, remote: &RemoteHerdr) -> io::Result<()> {
    if !matches!(
        super::remote_server_status(ssh, remote, false)?,
        super::RemoteServerStatus::NotRunning
    ) {
        return Ok(());
    }
    let command = remote.executable.command(&["migration", "inspect"]);
    let output = ssh.shell_output(&remote.platform, &command)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        let stdout = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
        if output.status.code() != Some(255)
            && (stderr.contains("unknown command")
                || stderr.contains("usage: herdr migration")
                || stdout.contains("unknown command")
                || stdout.contains("usage: herdr migration"))
        {
            // Upstream-compatible installations predate the migration command.
            return Ok(());
        }
        return Err(io::Error::other(format!(
            "remote migration inspection failed: {}",
            stderr.trim()
        )));
    }
    let inspection: RemoteMigrationInspection =
        serde_json::from_slice(&output.stdout).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid remote migration inspection: {error}"),
            )
        })?;
    if !migration_requires_decision(inspection.pending, io::stdin().is_terminal())
        .map_err(io::Error::other)?
    {
        return Ok(());
    }

    eprintln!(
        "remote migration is pending for {} -> {} ({} item(s))",
        inspection.source.as_deref().unwrap_or("unknown source"),
        inspection.target.display(),
        inspection.items.len()
    );
    for item in &inspection.items {
        eprintln!(
            "  {} -> {} ({})",
            item.source.display(),
            item.target.display(),
            item.status
        );
    }

    eprint!("copy the listed migration data before starting the remote server? [y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let decision = match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => "accept",
        "n" | "no" => "decline",
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "remote migration cancelled: expected an explicit yes or no",
            ))
        }
    };
    let command = remote.executable.command(&["migration", decision]);
    let output = ssh.shell_output(&remote.platform, &command)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "remote migration {decision} failed"
        )))
    }
}

pub(super) fn safe_version(version: &str) -> Result<&str, String> {
    if version.is_empty()
        || version == "."
        || version == ".."
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("remote installation version must be one safe path component".to_string());
    }
    Ok(version)
}

pub(super) fn managed_install_relative_path(version: &str) -> Result<PathBuf, String> {
    safe_version(version)?;
    Ok(Path::new("packages")
        .join("installed")
        .join(version)
        .join("herdr"))
}

pub(super) fn migration_requires_decision(
    pending: bool,
    interactive: bool,
) -> Result<bool, String> {
    if pending && !interactive {
        return Err(
            "remote migration is pending; run the remote attach from an interactive terminal to accept or decline it"
                .to_string(),
        );
    }
    Ok(pending)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_install_path_is_scoped_to_version() {
        let version = crate::build_info::version();
        assert_eq!(
            managed_install_relative_path(&version).unwrap(),
            PathBuf::from("packages/installed")
                .join(version)
                .join("herdr")
        );
    }

    #[test]
    fn unsafe_versions_are_rejected() {
        for version in ["", ".", "..", "../native", "v/one", "v one"] {
            assert!(safe_version(version).is_err());
        }
    }

    #[test]
    fn pending_migration_fails_closed_without_interaction() {
        assert!(migration_requires_decision(true, false).is_err());
        assert!(migration_requires_decision(true, true).unwrap());
        assert!(!migration_requires_decision(false, false).unwrap());
    }
}
