use std::path::Path;

mod args;
mod attach;
mod host;
mod ports;
mod workgroup;
pub(crate) use workgroup::run_workgroup;
mod process;
mod restart_policy;
mod saved;
#[cfg(unix)]
mod ssh_agent;

pub(crate) use args::*;
pub(crate) use attach::*;
pub(crate) use host::run_remote_client_bridge;
pub(crate) use ports::run_remote_ports;
// Unsupported targets retain the forwarding stub even without a native manager.
#[cfg_attr(not(any(unix, windows)), allow(unused_imports))]
pub(crate) use ports::PortForward;
pub(crate) use saved::*;

pub(crate) fn run_remote_api_bridge(args: &[String]) -> std::io::Result<()> {
    match args {
        [] => {
            let path = crate::api::socket_path();
            let stream = crate::ipc::connect_local_stream(&path).map_err(|error| {
                std::io::Error::new(
                    error.kind(),
                    format!(
                        "failed to connect to remote Herdr API socket {}: {error}",
                        path.display()
                    ),
                )
            })?;
            crate::platform::forward_remote_bridge_stdio(stream, false)
        }
        [flag] if flag == "--check" => {
            println!("herdr-api-bridge-v1");
            Ok(())
        }
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "usage: herdr remote-api-bridge [--check]",
        )),
    }
}

pub(crate) fn print_saved_ssh_error_hint(err: &std::io::Error, target: &str) {
    if is_remote_host_key_error(err) {
        eprintln!(
            "hint: saved machines use strict host-key checking; add the host key to the configured known_hosts file, then retry."
        );
    } else {
        print_remote_error_hint(err, target, None);
    }
}

pub(crate) fn print_remote_error_hint(err: &std::io::Error, target: &str, identity: Option<&Path>) {
    if is_remote_host_key_error(err) {
        eprintln!(
            "hint: Herdr never accepts or replaces host keys for you. Verify the host fingerprint out of band, then run `{}` once and review the prompt.",
            ssh_check_command(target, identity, false)
        );
        return;
    }
    if !is_remote_auth_error(err) {
        return;
    }
    eprintln!(
        "hint: check non-interactive SSH access with `{} true`.",
        ssh_check_command(target, identity, true)
    );
    match identity {
        Some(identity) => eprintln!(
            "hint: for a passphrase-protected key, run `ssh-add {}` first.",
            shell_quote(&identity.to_string_lossy())
        ),
        None => eprintln!("hint: for a passphrase-protected key, run `ssh-add` first."),
    }
    eprintln!(
        "hint: status cannot prompt for a password or passphrase. Use a key, ssh-agent, or an existing shared connection, or authenticate once with an interactive `{}`.",
        remote_attach_command(target, identity)
    );
}

fn remote_attach_command(target: &str, identity: Option<&Path>) -> String {
    let mut command = format!("herdr --remote {}", shell_quote(target));
    if let Some(identity) = identity {
        command.push_str(" -i ");
        command.push_str(&shell_quote(&identity.to_string_lossy()));
    }
    command
}

fn is_remote_host_key_error(err: &std::io::Error) -> bool {
    let message = err.to_string().to_ascii_lowercase();
    message.contains("host key verification failed")
        || message.contains("remote host identification has changed")
        || message.contains("(host key failure")
        || message.contains("no matching host key")
}

fn is_remote_auth_error(err: &std::io::Error) -> bool {
    let message = err.to_string();
    let lowercase = message.to_ascii_lowercase();
    if lowercase.contains("host key verification failed")
        || lowercase.contains("remote host identification has changed")
    {
        return false;
    }
    (lowercase.contains("permission denied")
        && (lowercase.contains("(publickey")
            || lowercase.contains("(keyboard-interactive")
            || lowercase.contains("(password")))
        || lowercase.contains("(authentication failure")
        || lowercase.contains("no supported authentication methods")
        || lowercase.contains("too many authentication failures")
}

fn ssh_check_command(target: &str, identity: Option<&Path>, batch: bool) -> String {
    let mut command = String::from("ssh");
    if batch {
        command.push_str(
            " -o BatchMode=yes -o ConnectTimeout=10 -o StrictHostKeyChecking=yes -o UpdateHostKeys=no",
        );
    }
    if let Some(identity) = identity {
        command.push_str(" -i ");
        command.push_str(&shell_quote(&identity.to_string_lossy()));
    }
    command.push(' ');
    command.push_str(&shell_quote(target));
    command
}

/// Explicit identities must be usable before any SSH process starts. This
/// checks only that the path is an openable regular file and never reads the
/// key, so agents and other valid OpenSSH identities keep working.
pub(crate) fn validate_remote_identity_file(identity: &Path) -> std::io::Result<()> {
    let metadata = std::fs::metadata(identity).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!(
                "-i identity file is not accessible at {}: {error}",
                identity.display()
            ),
        )
    })?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "-i identity path is not a regular file: {}",
                identity.display()
            ),
        ));
    }
    std::fs::File::open(identity).map(|_| ()).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!(
                "-i identity file cannot be opened at {}: {error}",
                identity.display()
            ),
        )
    })
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '@' | '%' | '_' | '+' | '=' | ':' | ',' | '.' | '/' | '-'
                )
        })
    {
        return value.to_string();
    }

    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_host_key_error_matches_ssh_diagnostics() {
        for message in [
            "Host key verification failed.",
            "REMOTE HOST IDENTIFICATION HAS CHANGED!",
        ] {
            assert!(is_remote_host_key_error(&std::io::Error::other(message)));
        }
        assert!(!is_remote_host_key_error(&std::io::Error::other(
            "server closed connection"
        )));
    }

    #[test]
    fn remote_auth_error_matches_ssh_auth_denied() {
        let err = std::io::Error::other(
            "remote platform detection failed: user@host: Permission denied (publickey).",
        );

        assert!(is_remote_auth_error(&err));
    }

    #[test]
    fn remote_auth_error_matches_keyboard_interactive_denied() {
        let err = std::io::Error::other(
            "remote server status failed: user@host: Permission denied (keyboard-interactive).",
        );

        assert!(is_remote_auth_error(&err));
    }

    #[test]
    fn remote_auth_error_matches_classified_ssh_failure() {
        let err = std::io::Error::other(
            "remote platform detection failed (authentication failure, SSH exit 255): Permission denied (password).",
        );

        assert!(is_remote_auth_error(&err));
    }

    #[test]
    fn remote_auth_error_ignores_non_auth_errors() {
        let err = std::io::Error::other("remote platform detection failed: unsupported platform");

        assert!(!is_remote_auth_error(&err));
    }

    #[test]
    fn ssh_check_command_quotes_remote_target() {
        assert_eq!(
            ssh_check_command("host name", None, false),
            "ssh 'host name'"
        );
        assert_eq!(
            ssh_check_command("host", Some(std::path::Path::new("/keys/id 密钥")), true),
            "ssh -o BatchMode=yes -o ConnectTimeout=10 -o StrictHostKeyChecking=yes -o UpdateHostKeys=no -i '/keys/id 密钥' host"
        );
    }

    #[test]
    fn identity_file_validation_requires_an_openable_regular_file() {
        let base = std::env::temp_dir().join(format!(
            "herdr-identity-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).expect("create identity fixture");
        let missing = base.join("missing key-1221");
        assert!(validate_remote_identity_file(&missing).is_err());
        assert!(validate_remote_identity_file(&base).is_err());
        let key = base.join("id ed25519 密钥");
        std::fs::write(&key, b"contents are never read").expect("write identity fixture");
        assert!(validate_remote_identity_file(&key).is_ok());
        std::fs::remove_dir_all(base).expect("remove identity fixture");
    }
}
