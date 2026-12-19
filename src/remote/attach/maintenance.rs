use super::*;
use std::io::{self, Write};

/// Stop all sessions on an already-installed remote Herdr without bootstrapping
/// or launching the normal remote attach flow.
pub(crate) fn run_remote_stop_all(target: &str) -> io::Result<i32> {
    crate::remote::validate_remote_target(target)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;

    let ssh = RemoteSsh::new_noninteractive(target.to_owned());
    let remote = find_installed_remote_herdr(&ssh)?;
    let command = remote.executable.command(&["server", "stop", "--all"]);
    let output = ssh.shell_output(&remote.platform, &command)?;

    io::stdout().write_all(&output.stdout)?;
    io::stderr().write_all(&output.stderr)?;
    if output.status.code() == Some(255) {
        return Err(command_failed("remote SSH connection failed", &output));
    }
    Ok(i32::from(!output.status.success()))
}
