pub(crate) const REMOTE_PREFERENCES_ENV_VAR: &str = "HERDR_REMOTE_PREFERENCES_IDENTITY";
pub(crate) const REATTACH_COMMAND_ENV_VAR: &str = "HERDR_REATTACH_COMMAND";
pub(crate) const REMOTE_KEYBINDINGS_ENV_VAR: &str = "HERDR_REMOTE_KEYBINDINGS";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteKeybindings {
    Local,
    Server,
}

impl RemoteKeybindings {
    pub(super) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "local" => Ok(Self::Local),
            "server" => Ok(Self::Server),
            _ => Err("--remote-keybindings must be 'local' or 'server'".to_string()),
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Server => "server",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteLaunch {
    pub(crate) target: String,
    pub(crate) keybindings: RemoteKeybindings,
    pub(crate) live_handoff: bool,
    pub(crate) identity: Option<std::path::PathBuf>,
}

pub(crate) fn extract_remote_args(
    args: &[String],
) -> Result<(Vec<String>, Option<RemoteLaunch>), String> {
    let mut cleaned = Vec::with_capacity(args.len());
    if let Some(program) = args.first() {
        cleaned.push(program.clone());
    }

    let mut remote_target = None;
    let mut keybindings = RemoteKeybindings::Local;
    let mut keybindings_seen = false;
    let mut live_handoff = false;
    let mut identity = None;
    let mut identity_seen = false;
    // Only interpret `-i` as a remote identity when this invocation really has a
    // `--remote` option before any `--` separator. Otherwise it belongs to
    // another command (for example a child command's own arguments).
    let remote_option_present = args
        .iter()
        .skip(1)
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| arg == "--remote" || arg.starts_with("--remote="));
    let mut index = 1;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            cleaned.extend_from_slice(&args[index..]);
            break;
        }
        if arg == "--handoff" {
            live_handoff = true;
            index += 1;
            continue;
        }
        if remote_option_present && arg == "-i" {
            if identity_seen {
                return Err("-i can only be specified once".to_string());
            }
            let Some(value) = args.get(index + 1) else {
                return Err("missing value for -i".to_string());
            };
            identity = Some(std::path::PathBuf::from(validate_remote_identity(value)?));
            identity_seen = true;
            index += 2;
            continue;
        }
        if arg == "--remote" {
            if remote_target.is_some() {
                return Err("--remote can only be specified once".to_string());
            }
            let Some(value) = args.get(index + 1) else {
                return Err("missing value for --remote".to_string());
            };
            remote_target = Some(validate_remote_target(value)?.to_owned());
            index += 2;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--remote=") {
            if remote_target.is_some() {
                return Err("--remote can only be specified once".to_string());
            }
            remote_target = Some(validate_remote_target(value)?.to_owned());
            index += 1;
            continue;
        }
        if arg == "--remote-keybindings" {
            if keybindings_seen {
                return Err("--remote-keybindings can only be specified once".to_string());
            }
            let Some(value) = args.get(index + 1) else {
                return Err("missing value for --remote-keybindings".to_string());
            };
            keybindings = RemoteKeybindings::parse(value)?;
            keybindings_seen = true;
            index += 2;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--remote-keybindings=") {
            if keybindings_seen {
                return Err("--remote-keybindings can only be specified once".to_string());
            }
            keybindings = RemoteKeybindings::parse(value)?;
            keybindings_seen = true;
            index += 1;
            continue;
        }

        cleaned.push(arg.clone());
        index += 1;
    }

    let remote_stop_all = cleaned
        .get(1..)
        .is_some_and(|command| parse_remote_server_stop_all(command) == Ok(true));
    let restricted_remote_command = cleaned.get(1).is_some_and(|command| {
        matches!(
            command.as_str(),
            "status" | "ports" | "workgroup" | "uninstall"
        ) || remote_stop_all
    });
    if remote_target.is_some() && restricted_remote_command && (live_handoff || keybindings_seen) {
        return Err(format!(
            "remote {} does not accept --handoff or --remote-keybindings",
            cleaned[1]
        ));
    }
    let remote = remote_target.map(|target| RemoteLaunch {
        target,
        keybindings,
        live_handoff,
        identity,
    });
    if remote.is_none() && keybindings_seen {
        return Err("--remote-keybindings requires --remote".to_string());
    }
    if remote.is_none() && live_handoff {
        cleaned.push("--handoff".to_string());
    }

    Ok((cleaned, remote))
}

pub(crate) fn validate_remote_target(target: &str) -> Result<&str, String> {
    if target.is_empty() {
        return Err("missing value for --remote".to_string());
    }
    if target.starts_with('-') {
        return Err("--remote target must not start with '-'".to_string());
    }
    Ok(target)
}

pub(crate) fn validate_remote_identity(identity: &str) -> Result<&str, String> {
    if identity.is_empty() || identity.starts_with('-') {
        return Err("missing value for -i".to_string());
    }
    if identity.chars().any(char::is_control) {
        return Err("-i identity path must not contain control characters".to_string());
    }
    Ok(identity)
}

/// Recognize the only remote all-session stop syntax without executing it.
pub(crate) fn parse_remote_server_stop_all(args: &[String]) -> Result<bool, String> {
    match args {
        [command, subcommand, flag]
            if command == "server" && subcommand == "stop" && flag == "--all" =>
        {
            Ok(true)
        }
        [command, subcommand] if command == "server" && subcommand == "stop" => Ok(false),
        [command, subcommand, ..] if command == "server" && subcommand == "stop" => {
            Err("remote server stop accepts only --all".to_string())
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn remote_all_stop_requires_exact_server_syntax() {
        assert_eq!(
            parse_remote_server_stop_all(&args(&["server", "stop", "--all"])),
            Ok(true)
        );
        assert_eq!(
            parse_remote_server_stop_all(&args(&["server", "stop"])),
            Ok(false)
        );
        assert!(
            parse_remote_server_stop_all(&args(&["server", "stop", "--all", "extra"])).is_err()
        );
        assert_eq!(
            parse_remote_server_stop_all(&args(&["stop", "--all"])),
            Ok(false)
        );
    }

    #[test]
    fn remote_uninstall_rejects_attach_only_options() {
        let input = args(&[
            "herdr",
            "--remote",
            "host",
            "--handoff",
            "uninstall",
            "--inspect",
        ]);
        assert!(extract_remote_args(&input).is_err());
        assert!(extract_remote_args(&args(&[
            "herdr",
            "--remote",
            "host",
            "uninstall",
            "--inspect",
        ]))
        .is_ok());
    }
}
