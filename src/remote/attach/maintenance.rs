use super::*;
use serde_json::Value;
use std::io::{self, IsTerminal, Write};

const REMOTE_UNINSTALL_USAGE: &str =
    "usage: herdr --remote TARGET uninstall [--inspect] [--json] [--purge-data] [--confirm PLAN_DIGEST] [--confirm-data DATA_DIGEST]";

/// Stop all sessions on an already-installed remote Herdr without bootstrapping
/// or launching the normal remote attach flow.
pub(crate) fn run_remote_stop_all(
    target: &str,
    identity: Option<&std::path::Path>,
) -> io::Result<i32> {
    crate::remote::validate_remote_target(target)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;

    let ssh = RemoteSsh::new_noninteractive_with_identity(
        target.to_owned(),
        identity.map(std::path::Path::to_path_buf),
    );
    let remote = find_installed_remote_herdr(&ssh)?;
    let command = remote.executable.command(&["server", "stop", "--all"]);
    let output = ssh.shell_output(&remote.platform, &command)?;

    io::stdout().write_all(&output.stdout)?;
    io::stderr().write_all(&output.stderr)?;
    if output.status.code() == Some(255) {
        return Err(ssh_command_failed("remote SSH connection failed", &output));
    }
    Ok(i32::from(!output.status.success()))
}

#[derive(Debug, Default)]
struct UninstallOptions {
    inspect: bool,
    json: bool,
    purge_data: bool,
    confirm: Option<String>,
    confirm_data: Option<String>,
    help: bool,
}

pub(crate) fn run_remote_uninstall(
    target: &str,
    args: &[String],
    identity: Option<&std::path::Path>,
) -> io::Result<i32> {
    crate::remote::validate_remote_target(target)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let options = parse_uninstall_options(args)?;
    if options.help {
        return Ok(0);
    }
    let ssh = RemoteSsh::new_noninteractive_with_identity(
        target.to_owned(),
        identity.map(std::path::Path::to_path_buf),
    );
    let Some((remote, mut inspection)) = discover_remote_uninstall(&ssh, options.purge_data)?
    else {
        if options.json {
            println!(
                "{}",
                serde_json::json!({"target": target, "installed": false})
            );
        } else {
            println!("No managed Herdr installation found on {target}; nothing was removed.");
        }
        return Ok(0);
    };
    inspection["target"] = Value::String(target.to_owned());

    if options.confirm.is_none() && (options.inspect || options.json || !io::stdin().is_terminal())
    {
        if options.json {
            println!(
                "{}",
                serde_json::to_string(&inspection).map_err(io::Error::other)?
            );
        } else {
            print_remote_inspection(target, &inspection);
        }
        return Ok(0);
    }

    let json_output = options.json;
    let mut effective = options;
    if effective.confirm.is_none() {
        print_remote_inspection(target, &inspection);
        if !confirm_prompt("Stop remote Herdr sessions and remove the reviewed program files?")? {
            println!("Remote uninstall cancelled.");
            return Ok(0);
        }
        if effective.purge_data
            && !confirm_prompt("Also remove the separately listed remote Herdr data files?")?
        {
            effective.purge_data = false;
        }
        effective.confirm = Some(plan_digest(&inspection)?);
        if effective.purge_data {
            effective.confirm_data = Some(data_plan_digest(&inspection)?);
        }
    }

    if effective.purge_data && effective.confirm_data.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "purging remote data requires a separate --confirm-data digest",
        ));
    }
    let command_args = remote_uninstall_command_args(&effective);
    let command = remote
        .executable
        .command(&command_args.iter().map(String::as_str).collect::<Vec<_>>());
    let output = ssh.shell_output(&remote.platform, &command)?;
    if output.status.code() == Some(255) {
        return Err(ssh_command_failed("remote SSH connection failed", &output));
    }
    if json_output {
        io::stdout().write_all(&output.stdout)?;
    } else {
        io::stdout().write_all(&output.stdout)?;
        io::stderr().write_all(&output.stderr)?;
    }
    Ok(i32::from(!output.status.success()))
}

fn parse_uninstall_options(args: &[String]) -> io::Result<UninstallOptions> {
    let mut options = UninstallOptions::default();
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        match arg.as_str() {
            "--inspect" => options.inspect = true,
            "--json" => options.json = true,
            "--purge-data" => options.purge_data = true,
            "--confirm" | "--confirm-data" => {
                let is_data = arg == "--confirm-data";
                index += 1;
                let digest = args.get(index).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, REMOTE_UNINSTALL_USAGE)
                })?;
                set_digest(&mut options, digest, is_data)?;
            }
            value if value.starts_with("--confirm=") || value.starts_with("--confirm-data=") => {
                let is_data = value.starts_with("--confirm-data=");
                let digest = value
                    .split_once('=')
                    .map(|(_, value)| value)
                    .unwrap_or_default();
                set_digest(&mut options, digest, is_data)?;
            }
            "help" | "--help" | "-h" => {
                eprintln!("{REMOTE_UNINSTALL_USAGE}");
                options.help = true;
                return Ok(options);
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unknown remote uninstall option: {arg}\n{REMOTE_UNINSTALL_USAGE}"),
                ))
            }
        }
        index += 1;
    }
    if options.confirm_data.is_some() && !options.purge_data {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--confirm-data requires --purge-data",
        ));
    }
    if options.inspect && (options.confirm.is_some() || options.confirm_data.is_some()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--inspect cannot be combined with --confirm",
        ));
    }
    Ok(options)
}

fn set_digest(options: &mut UninstallOptions, value: &str, data: bool) -> io::Result<()> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "confirmation digest must contain exactly 64 hexadecimal characters",
        ));
    }
    if data {
        options.confirm_data = Some(value.to_ascii_lowercase());
    } else {
        options.confirm = Some(value.to_ascii_lowercase());
    }
    Ok(())
}

fn discover_remote_uninstall(
    ssh: &RemoteSsh,
    purge_data: bool,
) -> io::Result<Option<(RemoteHerdr, Value)>> {
    let platform = detect_remote_platform(ssh)?.platform;
    let template = RemoteHerdr::for_platform(platform);
    for candidate in remote_binary_candidates(ssh, &template)? {
        if !managed_candidate(&candidate) {
            continue;
        }
        let mut inspect_args = vec!["uninstall", "--inspect", "--json"];
        if purge_data {
            inspect_args.push("--purge-data");
        }
        let command = candidate.executable.command(&inspect_args);
        let output = ssh.shell_output(&candidate.platform, &command)?;
        if output.status.code() == Some(255) {
            return Err(ssh_command_failed("remote SSH connection failed", &output));
        }
        if !output.status.success() {
            return Err(command_failed(
                "remote uninstall inspection failed",
                &output,
            ));
        }
        let value = serde_json::from_slice::<Value>(&output.stdout).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid remote uninstall inspection: {error}"),
            )
        })?;
        if value["installed"].as_bool() != Some(true) {
            continue;
        }
        if !valid_inspection(&value, purge_data) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "remote uninstall inspection is malformed",
            ));
        }
        return Ok(Some((candidate, value)));
    }
    Ok(None)
}

fn valid_inspection(value: &Value, purge_data: bool) -> bool {
    let strings = ["user", "host", "root", "version"];
    strings
        .iter()
        .all(|key| value.get(key).and_then(Value::as_str).is_some())
        && value.get("files").is_some_and(Value::is_array)
        && value.get("data_files").is_some_and(Value::is_array)
        && valid_digest(value.get("plan_digest"))
        && (!purge_data || valid_digest(value.get("data_plan_digest")))
}

fn valid_digest(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(|digest| {
        digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn managed_candidate(candidate: &RemoteHerdr) -> bool {
    let Some(path) = candidate.resolved_executable.as_deref() else {
        return false;
    };
    let normalized = path.replace('\\', "/");
    let Some((prefix, rest)) = normalized.split_once("/packages/installed/") else {
        return false;
    };
    if !(prefix.starts_with('/')
        || (prefix.len() >= 3
            && prefix.as_bytes()[0].is_ascii_alphabetic()
            && prefix.as_bytes()[1] == b':'
            && prefix.as_bytes()[2] == b'/'))
    {
        return false;
    }
    let mut components = rest.split('/');
    let Some(version) = components.next() else {
        return false;
    };
    let Some(executable) = components.next() else {
        return false;
    };
    components.next().is_none()
        && !version.is_empty()
        && version != "."
        && version != ".."
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        && matches!(executable, "herdr" | "herdr.exe")
}

fn remote_uninstall_command_args(options: &UninstallOptions) -> Vec<String> {
    let mut args = vec!["uninstall".to_string()];
    if options.purge_data {
        args.push("--purge-data".to_string());
    }
    if options.json {
        args.push("--json".to_string());
    }
    if let Some(digest) = &options.confirm {
        args.extend(["--confirm".to_string(), digest.clone()]);
    }
    if let Some(digest) = &options.confirm_data {
        args.extend(["--confirm-data".to_string(), digest.clone()]);
    }
    args
}

fn print_remote_inspection(target: &str, inspection: &Value) {
    println!("Remote Herdr uninstall plan");
    println!("  target: {target}");
    for key in ["user", "host", "root", "version", "files", "data_files"] {
        if let Some(value) = inspection.get(key) {
            println!("  {key}: {value}");
        }
    }
    println!("  plan digest: {}", inspection["plan_digest"]);
    if inspection["data_plan_digest"].is_string() {
        println!("  data plan digest: {}", inspection["data_plan_digest"]);
    }
}

fn plan_digest(inspection: &Value) -> io::Result<String> {
    inspection["plan_digest"]
        .as_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "remote inspection has no plan digest",
            )
        })
}

fn data_plan_digest(inspection: &Value) -> io::Result<String> {
    inspection["data_plan_digest"]
        .as_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "remote inspection has no data plan digest",
            )
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_uninstall_rejects_untrusted_digest_syntax() {
        assert!(parse_uninstall_options(&["--confirm".into(), "not-a-digest".into(),]).is_err());
        assert!(parse_uninstall_options(&["--confirm-data".into(), "a".repeat(64),]).is_err());
    }

    #[test]
    fn remote_uninstall_command_has_no_session_prefix() {
        let options = UninstallOptions {
            purge_data: true,
            confirm: Some("a".repeat(64)),
            confirm_data: Some("b".repeat(64)),
            ..UninstallOptions::default()
        };
        assert_eq!(
            remote_uninstall_command_args(&options),
            vec![
                "uninstall".to_string(),
                "--purge-data".to_string(),
                "--confirm".to_string(),
                "a".repeat(64),
                "--confirm-data".to_string(),
                "b".repeat(64),
            ]
        );
    }

    #[test]
    fn remote_uninstall_forwards_json_only_when_requested() {
        let options = UninstallOptions {
            json: true,
            confirm: Some("a".repeat(64)),
            ..UninstallOptions::default()
        };
        assert_eq!(
            remote_uninstall_command_args(&options),
            vec![
                "uninstall".to_string(),
                "--json".to_string(),
                "--confirm".to_string(),
                "a".repeat(64),
            ]
        );
    }

    #[test]
    fn remote_uninstall_only_accepts_managed_installed_paths() {
        let template = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        assert!(managed_candidate(&template.clone().with_posix_path(
            "/home/user/.herdr/packages/installed/v1/herdr"
        )));
        assert!(!managed_candidate(
            &template.clone().with_posix_path("/usr/bin/herdr")
        ));
        assert!(!managed_candidate(&template.clone()));
    }
}
