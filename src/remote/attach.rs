//! Remote thin-client launcher over SSH command stdio.

#[cfg(unix)]
use super::process::wait_with_output_limit;
use super::{
    args::*,
    process::{wait_with_output_timeout, CancellablePipe, OwnedSshChild, PipeControl},
    restart_policy::*,
    shell_quote,
};
use base64::Engine as _;
#[cfg(test)]
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use crate::api::schema::{parse_handoff_readiness_value, LiveHandoffReadiness};
#[cfg(unix)]
use interprocess::local_socket::traits::Listener as _;
#[cfg(test)]
use interprocess::local_socket::traits::Stream as _;
use interprocess::local_socket::ListenerNonblockingMode;
use interprocess::TryClone as _;
use serde::Deserialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[path = "attach/deploy.rs"]
mod deploy;
#[path = "attach/packages.rs"]
mod packages;
#[path = "attach/single_ssh.rs"]
mod single_ssh;

const BRIDGE_ACCEPT_POLL: Duration = Duration::from_millis(50);
const BRIDGE_IO_POLL: Duration = Duration::from_millis(1);
const BRIDGE_SOCKET_PERMISSION_MODE: u32 = 0o600;
const REMOTE_SERVER_SHUTDOWN_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);
const NONINTERACTIVE_SSH_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
#[cfg(unix)]
const SSH_CONTROL_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(unix)]
// Diagnostic commands may print remote-controlled banners; drain them with a
// fixed memory budget. An oversized local configuration is never parsed.
const SSH_DIAGNOSTIC_OUTPUT_LIMIT: usize = 256 * 1024;
const NONINTERACTIVE_SSH_STDERR_LIMIT: usize = 16 * 1024;
const BRIDGE_FAILURE_REPORT_TIMEOUT: Duration = Duration::from_secs(1);
const REMOTE_SERVER_SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(100);
#[cfg(test)]
const CURRENT_PROTOCOL: u32 = crate::protocol::PROTOCOL_VERSION;
const REMOTE_BINARY_ENV_VAR: &str = "HERDR_REMOTE_BINARY";
// This is local client context, not part of the SSH or server protocol.
const PORTS_SSH_IDENTITY_ENV_VAR: &str = "HERDR_PORTS_SSH_IDENTITY";
const REMOTE_OUTPUT_READY_MARKER: &str = "herdr-remote-output-ready:1";
const WINDOWS_REMOTE_PATH_MARKER: &str = "herdr-remote-path:1:";
const WINDOWS_REMOTE_INSTALL_DIR_MARKER: &str = "herdr-remote-install-dir:1:";
const WINDOWS_REMOTE_INSTALL_RESULT_MARKER: &str = "herdr-remote-install-result:1:";
const SSH_CONTROL_SOCKET_NAME: &str = "ctl";
pub(crate) fn run_remote(remote: RemoteLaunch) -> io::Result<()> {
    let session_name = crate::session::active_name()
        .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_string());
    let local_socket = local_forward_socket_path(&remote.target, &session_name);
    let program = std::env::args()
        .next()
        .unwrap_or_else(|| "herdr".to_string());
    let reattach_command = reattach_command(
        &program,
        &remote.target,
        &session_name,
        remote.keybindings,
        remote.live_handoff,
        remote.identity.as_deref(),
    );
    let manage_ssh_config = crate::config::Config::load()
        .config
        .remote
        .manage_ssh_config;
    let require_surface_interest = crate::client::endpoint::EndpointCatalog::load()
        .map(|catalog| catalog.contains_enabled_target_session(&remote.target, &session_name))
        .unwrap_or(false);
    let mut remote_ssh = RemoteSsh::new_with_identity(
        remote.target.clone(),
        manage_ssh_config,
        session_name.clone(),
        remote.identity.clone(),
    );
    if std::env::var_os("HERDR_REMOTE_POSIX_SINGLE_SSH").as_deref()
        != Some(std::ffi::OsStr::new("0"))
    {
        let channel = single_ssh::Session::start(remote_ssh.command())?;
        remote_ssh.single = Some(std::cell::RefCell::new(channel));
    }
    let prepared_remote =
        prepare_remote_herdr(&remote_ssh, remote.live_handoff, require_surface_interest)?;
    deploy::handle_remote_migration(&remote_ssh, &prepared_remote.remote_herdr)?;
    ensure_remote_server_ready(
        &remote_ssh,
        &prepared_remote.remote_herdr,
        prepared_remote.stop_after_install_approved,
        remote.live_handoff,
        require_surface_interest,
    )?;

    let first_session = remote_ssh.single.take().map(std::cell::RefCell::into_inner);
    let _bridge = SshStdioBridge::start_with_session(
        remote.target.clone(),
        prepared_remote
            .remote_herdr
            .executable
            .bridge_command(&session_name),
        local_socket.clone(),
        remote_ssh.options(),
        remote_ssh.identity(),
        false,
        Arc::new(AtomicBool::new(false)),
        first_session,
    )?;

    run_client_process(
        &local_socket,
        &reattach_command,
        remote.keybindings,
        &remote.target,
        &session_name,
        remote.identity.as_deref(),
    )
}

/// Read the installed binary's status directly. Neither preparation nor a bridge
/// is safe for this query, since both can change the target session.
pub(crate) fn remote_status(
    target: &str,
    session: &str,
    identity: Option<&Path>,
) -> io::Result<RemoteStatus> {
    let mut ssh = RemoteSsh::new_noninteractive_with_identity(
        target.to_owned(),
        identity.map(Path::to_path_buf),
    );
    ssh.session_name = session.to_owned();
    let host = RemoteHerdr::for_platform(detect_remote_platform(&ssh)?.platform);
    let candidates = remote_binary_candidates(&ssh, &host)?;
    if candidates.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "Herdr not found on {} ({})",
                target,
                host.platform.asset_key()
            ),
        ));
    }

    let mut failure = io::Error::new(
        io::ErrorKind::Unsupported,
        "incompatible remote Herdr binary",
    );
    let mut fallback = None;
    for candidate in candidates {
        let command = candidate
            .executable
            .session_command(session, &["status", "--json"]);
        let output = ssh.shell_output(&host.platform, &command)?;
        if output.status.code() == Some(255) {
            return Err(ssh_command_failed("remote SSH connection failed", &output));
        }
        if !output.status.success() {
            failure = command_failed("remote Herdr status failed", &output);
            continue;
        }
        let Ok(report) = serde_json::from_slice::<RemoteStatusReport>(&output.stdout) else {
            failure = io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid remote Herdr status JSON",
            );
            continue;
        };
        let compatible = report
            .client
            .supports_endpoint_requirement(&host.platform, false);
        let result = RemoteStatus {
            os: host.platform.os,
            arch: host.platform.arch,
            version: report.client.version,
            compatible,
            server: report.server,
        };
        if compatible {
            return Ok(result);
        }
        // An older helper can still report a stopped or incompatible server.
        fallback.get_or_insert(result);
    }
    fallback.ok_or(failure)
}

pub(crate) struct RemoteStatus {
    pub os: &'static str,
    pub arch: &'static str,
    pub version: Option<String>,
    pub compatible: bool,
    pub server: RemoteStatusServer,
}

#[derive(Deserialize)]
struct RemoteStatusReport {
    client: RemoteClientStatusJson,
    server: RemoteStatusServer,
}

#[derive(Deserialize)]
pub(crate) struct RemoteStatusServer {
    pub running: bool,
    pub version: Option<String>,
    pub protocol: Option<u32>,
    pub capabilities: Option<crate::api::schema::ServerCapabilities>,
    #[serde(default, deserialize_with = "deserialize_optional_handoff_readiness")]
    pub live_handoff_readiness: Option<LiveHandoffReadiness>,
}

pub(crate) fn check_saved_ssh(target: &str, session: &str) -> io::Result<()> {
    super::validate_remote_target(target)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    crate::session::validate_name(session)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let mut ssh = RemoteSsh::new_noninteractive(target.to_owned());
    ssh.session_name = session.to_owned();
    let check = || {
        let remote = find_installed_remote_herdr(&ssh)?;
        match remote_server_status(&ssh, &remote, false)? {
            RemoteServerStatus::Running {
                endpoint_protocol_generation,
                surface_interest,
                health_check,
                detached_server_daemon,
                ..
            } if remote_server_restart_reason(
                endpoint_protocol_generation,
                detached_server_daemon,
                true,
                surface_interest,
                health_check,
            )
            .is_none() =>
            {
                Ok(())
            }
            _ => Err(io::Error::other(format!(
                "remote Herdr server is stopped or incompatible; run `{}`",
                super::saved_ssh_bootstrap_command(target, session),
            ))),
        }
    };
    match check() {
        Err(_) if ssh.prepare_shared_transport().unwrap_or(false) => check(),
        result => result,
    }
}

pub(crate) struct SavedSshSetup {
    ssh: RemoteSsh,
    remote_herdr: RemoteHerdr,
    candidates: Vec<RemoteHerdr>,
}

impl SavedSshSetup {
    pub(crate) fn connect(target: &str) -> io::Result<Self> {
        super::validate_remote_target(target)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let manage = crate::config::Config::load()
            .config
            .remote
            .manage_ssh_config;
        let ssh = RemoteSsh::new(
            target.to_owned(),
            manage,
            crate::session::DEFAULT_SESSION_NAME.to_owned(),
        );
        let remote_herdr =
            RemoteHerdr::for_platform(detect_remote_platform(&ssh)?.into_setup_platform());
        let candidates = remote_binary_candidates(&ssh, &remote_herdr)?;
        Ok(Self {
            ssh,
            remote_herdr,
            candidates,
        })
    }

    pub(crate) fn running_sessions(&self) -> io::Result<Vec<String>> {
        // A fresh host must still reach the normal installation approval.
        if self.candidates.is_empty() {
            return Ok(Vec::new());
        }
        let mut failure = String::new();
        for candidate in &self.candidates {
            let output = self.ssh.shell_output(
                &candidate.platform,
                &candidate.executable.command(&["session", "list", "--json"]),
            )?;
            if output.status.code() == Some(255) {
                return Err(ssh_command_failed("remote SSH connection failed", &output));
            }
            if !output.status.success() {
                failure = command_failed("remote session query failed", &output).to_string();
                continue;
            }
            match serde_json::from_slice::<RemoteSessionListJson>(&output.stdout) {
                Ok(list) => {
                    return Ok(list
                        .sessions
                        .into_iter()
                        .filter(|session| {
                            session.running && crate::session::validate_name(&session.name).is_ok()
                        })
                        .map(|session| session.name)
                        .collect())
                }
                Err(error) => failure = format!("invalid remote session list: {error}"),
            }
        }
        Err(io::Error::other(format!(
            "could not discover remote Herdr sessions: {failure}; specify --remote-session to continue"
        )))
    }

    pub(crate) fn prepare(
        mut self,
        session_name: &str,
    ) -> io::Result<Option<crate::client::endpoint::SshMachineMetadata>> {
        crate::session::validate_name(session_name)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        self.ssh.session_name = session_name.to_owned();
        let Self {
            ssh,
            remote_herdr,
            candidates,
        } = self;
        let prepared =
            prepare_discovered_remote_herdr(&ssh, remote_herdr, &candidates, false, true)?;
        deploy::handle_remote_migration(&ssh, &prepared.remote_herdr)?;
        ensure_remote_server_ready(
            &ssh,
            &prepared.remote_herdr,
            prepared.stop_after_install_approved,
            false,
            true,
        )?;

        // The bridge already owns daemon startup. EOF closes only this temporary attachment,
        // leaving the named server running even when no local TUI is open yet.
        let command = prepared
            .remote_herdr
            .executable
            .saved_bridge_command(session_name);
        let output = ssh.shell_output(&prepared.remote_herdr.platform, &command)?;
        if !output.status.success() {
            return Err(ssh_command_failed("remote server startup failed", &output));
        }
        match remote_server_status(&ssh, &prepared.remote_herdr, true)? {
            RemoteServerStatus::Running {
                endpoint_protocol_generation,
                surface_interest,
                health_check,
                detached_server_daemon,
                ..
            } if remote_server_restart_reason(
                endpoint_protocol_generation,
                detached_server_daemon,
                true,
                surface_interest,
                health_check,
            )
            .is_none() =>
            {
                Ok(prepared.remote_herdr.machine_metadata().or_else(|| {
                    discover_remote_api_metadata(&ssh, session_name)
                        .inspect_err(
                            |error| tracing::debug!(%error, "could not capture SSH setup metadata"),
                        )
                        .ok()
                }))
            }
            _ => Err(io::Error::other(
                "remote server is not ready for saved machines",
            )),
        }
    }
}

#[derive(Deserialize)]
struct RemoteSessionListJson {
    sessions: Vec<RemoteSessionJson>,
}

#[derive(Deserialize)]
struct RemoteSessionJson {
    name: String,
    running: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct DetectedRemotePlatform {
    platform: RemotePlatform,
    setup_note: Option<&'static str>,
}

impl DetectedRemotePlatform {
    fn into_setup_platform(self) -> RemotePlatform {
        if let Some(note) = self.setup_note {
            eprintln!("note: {note}");
        }
        self.platform
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RemotePlatform {
    os: &'static str,
    arch: &'static str,
}

impl RemotePlatform {
    fn from_uname(os: &str, arch: &str) -> Option<Self> {
        let os = match os.trim() {
            "Linux" => "linux",
            "Darwin" => "macos",
            _ => return None,
        };
        let arch = match arch.trim() {
            "x86_64" | "amd64" => "x86_64",
            "aarch64" | "arm64" => "aarch64",
            _ => return None,
        };
        Some(Self { os, arch })
    }

    fn local() -> Self {
        let os = if cfg!(target_os = "linux") {
            "linux"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else if cfg!(target_os = "windows") {
            "windows"
        } else {
            "unknown"
        };

        let arch = if cfg!(target_arch = "x86_64") {
            "x86_64"
        } else if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else {
            "unknown"
        };

        Self { os, arch }
    }

    fn asset_key(&self) -> String {
        format!("{}-{}", self.os, self.arch)
    }

    fn is_windows(&self) -> bool {
        self.os == "windows"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RemoteExecutable {
    PosixShellPath(String),
    WindowsPath(String),
}

impl RemoteExecutable {
    fn display(&self) -> &str {
        match self {
            Self::PosixShellPath(path) | Self::WindowsPath(path) => path,
        }
    }

    fn command(&self, args: &[&str]) -> String {
        match self {
            Self::PosixShellPath(path) => {
                let mut command = path.clone();
                for arg in args {
                    command.push(' ');
                    command.push_str(&shell_quote(arg));
                }
                command
            }
            Self::WindowsPath(path) => windows_powershell_script_command(
                &windows_powershell_application_script(path, args),
            ),
        }
    }

    fn session_command(&self, session_name: &str, args: &[&str]) -> String {
        self.command(&Self::session_args(session_name, args))
    }

    fn session_args<'a>(session_name: &'a str, args: &[&'a str]) -> Vec<&'a str> {
        let mut session_args = Vec::with_capacity(args.len() + 2);
        if session_name != crate::session::DEFAULT_SESSION_NAME {
            session_args.extend(["--session", session_name]);
        }
        session_args.extend_from_slice(args);
        session_args
    }

    fn exists_command(&self) -> String {
        match self {
            Self::PosixShellPath(path) => format!("test -x {path}"),
            Self::WindowsPath(path) => windows_powershell_script_command(&format!(
                "if ($null -ne (Get-Command {} -CommandType Application -ErrorAction SilentlyContinue)) {{ exit 0 }}; exit 1",
                crate::platform::quote_powershell_arg(path)
            )),
        }
    }

    fn status_client_command(&self) -> String {
        match self {
            Self::PosixShellPath(path) => format!(
                "test -x {path} && {}",
                self.command(&["status", "client", "--json"])
            ),
            Self::WindowsPath(_) => self.command(&["status", "client", "--json"]),
        }
    }

    fn bridge_command(&self, session_name: &str) -> String {
        self.bridge_command_with_idle_timeout(session_name, false)
    }

    fn bridge_command_with_idle_timeout(&self, session_name: &str, idle_timeout: bool) -> String {
        let command = if idle_timeout {
            &["remote-client-bridge", "--idle-timeout-v1"][..]
        } else {
            &["remote-client-bridge"][..]
        };
        let args = Self::session_args(session_name, command);
        match self {
            Self::PosixShellPath(_) => {
                posix_remote_output_command(&format!("exec {}", self.command(&args)))
            }
            Self::WindowsPath(path) => {
                windows_powershell_streaming_application_command(path, &args)
            }
        }
    }

    fn saved_bridge_command(&self, session_name: &str) -> String {
        let args = Self::session_args(session_name, &["remote-client-bridge"]);
        match self {
            Self::PosixShellPath(_) => format!("exec {} </dev/null", self.command(&args)),
            Self::WindowsPath(path) => {
                windows_powershell_streaming_application_command(path, &args)
            }
        }
    }

    fn live_handoff_command(&self, session_name: &str, protocol: u32, version: &str) -> String {
        let protocol = protocol.to_string();
        match self {
            Self::PosixShellPath(path) => format!(
                "{} --import-exe {path} --expected-protocol {} --expected-version {}",
                self.session_command(session_name, &["server", "live-handoff"]),
                shell_quote(&protocol),
                shell_quote(version),
            ),
            Self::WindowsPath(path) => self.session_command(
                session_name,
                &[
                    "server",
                    "live-handoff",
                    "--import-exe",
                    path,
                    "--expected-protocol",
                    &protocol,
                    "--expected-version",
                    version,
                ],
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct RemoteHerdr {
    executable: RemoteExecutable,
    resolved_executable: Option<String>,
    platform: RemotePlatform,
    bridge_idle_timeout: bool,
}

impl RemoteHerdr {
    pub(super) fn machine_metadata(&self) -> Option<crate::client::endpoint::SshMachineMetadata> {
        let executable = self.resolved_executable.clone()?;
        let metadata = crate::client::endpoint::SshMachineMetadata {
            os: self.platform.os.to_owned(),
            executable,
        };
        metadata.is_valid().then_some(metadata)
    }

    fn for_platform(platform: RemotePlatform) -> Self {
        let executable = if platform.is_windows() {
            RemoteExecutable::WindowsPath("herdr.exe".to_string())
        } else {
            let shell_path = format!(
                "\"${{HERDR_HOME:-$HOME/.herdr}}/packages/installed/{}/herdr\"",
                current_version()
            );
            RemoteExecutable::PosixShellPath(shell_path)
        };
        Self {
            executable,
            resolved_executable: None,
            platform,
            bridge_idle_timeout: false,
        }
    }

    fn with_posix_path(mut self, path: &str) -> Self {
        self.executable = RemoteExecutable::PosixShellPath(shell_quote(path));
        self.resolved_executable = Some(path.to_owned());
        self
    }

    fn with_windows_path(mut self, path: String) -> Self {
        self.resolved_executable = Some(path.clone());
        self.executable = RemoteExecutable::WindowsPath(path);
        self
    }
}

fn windows_powershell_application_script(path: &str, args: &[&str]) -> String {
    let mut script = format!("& {}", crate::platform::quote_powershell_arg(path));
    for arg in args {
        script.push(' ');
        script.push_str(&crate::platform::quote_powershell_arg(arg));
    }
    script.push_str("; exit $LASTEXITCODE");
    script
}

fn windows_powershell_streaming_application_command(path: &str, args: &[&str]) -> String {
    windows_powershell_script_command(&windows_powershell_streaming_application_script(path, args))
}

fn windows_powershell_streaming_application_script(path: &str, args: &[&str]) -> String {
    let command_line = args
        .iter()
        .map(|arg| crate::platform::quote_windows_command_line_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    // Start-Process -Wait waits for descendants, including a cold-started server.
    // Retain the handle so Windows PowerShell 5.1 keeps the application's exit code.
    format!(
        "$process = Start-Process -FilePath {} -ArgumentList {} -NoNewWindow -PassThru -ErrorAction Stop; $null = $process.Handle; $process.WaitForExit(); exit $process.ExitCode",
        crate::platform::quote_powershell_arg(path),
        crate::platform::quote_powershell_arg(&command_line),
    )
}

fn posix_remote_output_command(command: &str) -> String {
    format!("printf '\\n%s\\n' '{REMOTE_OUTPUT_READY_MARKER}'\n{command}")
}

fn posix_base64_command(script: &str) -> String {
    // OpenSSH for Windows hands the SSH command argument to the login shell
    // wrapped in double quotes, which expands `$`, backticks, and `"` inside the
    // command even when it is single-quoted, and does so for any value it embeds
    // (such as a discovered executable path). Base64 keeps the whole script out
    // of the command argument. The decoded script runs from `/bin/sh -s`; its
    // stdin carries the script, so the API payload is preserved on fd 3 and
    // handed to the bridge explicitly. Duplicate fd 0 inside the POSIX body
    // because the SSH login shell is not guaranteed to be POSIX either.
    let encoded = base64::engine::general_purpose::STANDARD.encode(script);
    format!(
        "/bin/sh -c 'exec 3<&0; echo {encoded} | (base64 --decode 2>/dev/null || base64 -d 2>/dev/null || base64 -D 2>/dev/null) | /bin/sh -s'"
    )
}

fn windows_powershell_script_command(script: &str) -> String {
    let encoded = windows_powershell_encoded_script(script);
    format!("powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}")
}

fn windows_powershell_encoded_script(script: &str) -> String {
    // `$ProgressPreference = 'SilentlyContinue'` stops PowerShell from
    // serializing progress records (for example module auto-loading's
    // "Preparing modules for first use.") into the stderr CLIXML stream that
    // Herdr forwards to the terminal.
    let script = format!(
        "[Console]::Out.WriteLine(); [Console]::Out.WriteLine('{REMOTE_OUTPUT_READY_MARKER}'); [Console]::Out.Flush(); $ProgressPreference = 'SilentlyContinue'; {script}"
    );
    let utf16 = script
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    base64::engine::general_purpose::STANDARD.encode(utf16)
}

#[cfg(test)]
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum RemoteAssetRef {
    Url(String),
    Object { url: String, sha256: Option<String> },
}

#[cfg(test)]
impl RemoteAssetRef {
    fn url(&self) -> &str {
        match self {
            Self::Url(url) => url,
            Self::Object { url, .. } => url,
        }
    }

    fn sha256(&self) -> Option<&str> {
        match self {
            Self::Url(_) => None,
            Self::Object { sha256, .. } => {
                sha256.as_deref().filter(|value| !value.trim().is_empty())
            }
        }
    }
}

#[cfg(test)]
#[derive(Deserialize)]
struct RemoteUpdateManifest {
    version: String,
    protocol: Option<u32>,
    assets: BTreeMap<String, RemoteAssetRef>,
    #[serde(default)]
    sha256: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "deserialize_remote_manifest_releases")]
    releases: BTreeMap<String, RemoteReleaseMetadata>,
}

#[cfg(test)]
#[derive(Deserialize)]
struct RemoteReleaseMetadata {
    protocol: Option<u32>,
    #[serde(default)]
    assets: BTreeMap<String, RemoteAssetRef>,
    #[serde(default)]
    sha256: BTreeMap<String, String>,
}

#[cfg(test)]
#[derive(Deserialize)]
struct RemotePreviewManifest {
    build_id: String,
    protocol: u32,
    assets: BTreeMap<String, RemoteAssetRef>,
    #[serde(default)]
    builds: BTreeMap<String, RemotePreviewBuildMetadata>,
}

#[cfg(test)]
#[derive(Deserialize)]
struct RemotePreviewBuildMetadata {
    protocol: u32,
    assets: BTreeMap<String, RemoteAssetRef>,
}

#[cfg(test)]
fn deserialize_remote_manifest_releases<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, RemoteReleaseMetadata>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(serde_json::Value::Object(object)) => object
            .into_iter()
            .filter_map(|(version, release)| {
                serde_json::from_value::<RemoteReleaseMetadata>(release)
                    .ok()
                    .map(|metadata| (version, metadata))
            })
            .collect(),
        _ => BTreeMap::new(),
    })
}

#[cfg(test)]
impl RemoteUpdateManifest {
    fn release_for_version(&self, version: &str) -> Option<RemoteManifestReleaseRef<'_>> {
        if self.version.trim_start_matches('v') == version {
            return Some(RemoteManifestReleaseRef {
                protocol: self.protocol,
                assets: &self.assets,
                sha256: &self.sha256,
            });
        }

        self.releases.get(version).and_then(|release| {
            (!release.assets.is_empty()).then_some(RemoteManifestReleaseRef {
                protocol: release.protocol,
                assets: &release.assets,
                sha256: &release.sha256,
            })
        })
    }
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct RemoteManifestReleaseRef<'a> {
    protocol: Option<u32>,
    assets: &'a BTreeMap<String, RemoteAssetRef>,
    sha256: &'a BTreeMap<String, String>,
}

fn current_version() -> String {
    crate::build_info::version()
}

fn current_channel() -> &'static str {
    // The bundled Windows installer accepts only its upstream channel names,
    // even when it is installing an explicitly supplied local fork package.
    installer_channel(crate::build_info::channel())
}

fn installer_channel(channel: &str) -> &'static str {
    match channel {
        "preview" => "preview",
        _ => "stable",
    }
}

struct InstallSource {
    path: PathBuf,
    temporary_dir: Option<PathBuf>,
}

pub(super) struct PreparedRemoteHerdr {
    pub(super) remote_herdr: RemoteHerdr,
    stop_after_install_approved: bool,
}

#[derive(Clone)]
pub(super) struct ManagedSshOptions {
    config_path: PathBuf,
    control_path: Option<PathBuf>,
    // Bridge workers may launch SSH after the helper that created this config
    // has gone away. The last options owner removes only the temporary config.
    _directory: Arc<ManagedSshConfigDirectory>,
}

struct ManagedSshConfig {
    options: ManagedSshOptions,
}

struct ManagedSshConfigDirectory(PathBuf);

impl Drop for ManagedSshConfigDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Classify only SSH authentication diagnostics, not transport failures or
/// unknown/changed host keys. This does not imply permission to prompt.
pub(crate) fn ssh_error_requires_authentication(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    if message.contains("host key verification failed")
        || message.contains("remote host identification has changed")
    {
        return false;
    }
    (message.contains("permission denied")
        && ["(publickey", "(keyboard-interactive", "(password"]
            .iter()
            .any(|method| message.contains(method)))
        || message.contains("(authentication failure")
        || message.contains("no supported authentication methods")
        || message.contains("too many authentication failures")
        || (message.contains("signing failed")
            && (message.contains("sign_and_send_pubkey") || message.contains("agent")))
}

/// Keep this owner alive until the child has exited: OpenSSH reads its temporary
/// config after spawn. Dropping it never stops the shared authenticated master.
pub(crate) struct SshAuthenticationCommand {
    pub(crate) command: Command,
    _config: ManagedSshConfig,
}

pub(crate) fn ssh_authentication_command(target: &str) -> io::Result<SshAuthenticationCommand> {
    if target.is_empty() || target.starts_with('-') || target.chars().any(char::is_control) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid SSH target",
        ));
    }
    if !crate::platform::remote_ssh_config_paths().multiplexing {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "interactive SSH recovery requires Unix OpenSSH multiplexing; authenticate outside Herdr on this platform"));
    }
    if !crate::config::Config::load()
        .config
        .remote
        .manage_ssh_config
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "interactive SSH recovery requires remote.manage_ssh_config=true",
        ));
    }
    let config = write_managed_ssh_config(target, None)?;
    Ok(authentication_command_with_config(target, config))
}

fn authentication_command_with_config(
    target: &str,
    config: ManagedSshConfig,
) -> SshAuthenticationCommand {
    let mut command = Command::new("ssh");
    command.env_remove(PORTS_SSH_IDENTITY_ENV_VAR);
    apply_managed_ssh_options(&mut command, Some(&config.options), false);
    command
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env_remove("SSH_ASKPASS")
        .arg("-o")
        .arg("BatchMode=no")
        .arg("-o")
        .arg("StrictHostKeyChecking=yes")
        .arg("-o")
        .arg("NumberOfPasswordPrompts=3")
        .arg("-T")
        .arg(target)
        .arg("exit");
    SshAuthenticationCommand {
        command,
        _config: config,
    }
}

pub(super) struct RemoteSsh {
    single: Option<std::cell::RefCell<single_ssh::Session>>,
    target: String,
    session_name: String,
    identity: Option<PathBuf>,
    managed_config: Option<ManagedSshConfig>,
    noninteractive: bool,
    pub(super) cancelled: Arc<AtomicBool>,
}

impl RemoteSsh {
    fn new(target: String, manage_ssh_config: bool, session_name: String) -> Self {
        Self::new_with_identity(target, manage_ssh_config, session_name, None)
    }

    fn new_with_identity(
        target: String,
        manage_ssh_config: bool,
        session_name: String,
        identity: Option<PathBuf>,
    ) -> Self {
        let managed_config = if manage_ssh_config {
            write_managed_ssh_config(&target, identity.as_deref())
                .inspect_err(|err| {
                    tracing::debug!(%err, "could not write managed ssh config; using plain ssh");
                })
                .ok()
        } else {
            None
        };

        Self {
            single: None,
            target,
            session_name,
            identity,
            managed_config,
            noninteractive: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn new_noninteractive(target: String) -> Self {
        Self::new_noninteractive_with_identity(target, None)
    }

    pub(super) fn new_noninteractive_with_identity(
        target: String,
        identity: Option<PathBuf>,
    ) -> Self {
        let manage = crate::platform::remote_ssh_config_paths().multiplexing
            && crate::config::Config::load()
                .config
                .remote
                .manage_ssh_config;
        let mut ssh = Self::new_with_identity(
            target,
            manage,
            crate::session::DEFAULT_SESSION_NAME.into(),
            identity,
        );
        ssh.noninteractive = true;
        ssh
    }

    fn target(&self) -> &str {
        &self.target
    }

    pub(super) fn identity(&self) -> Option<&Path> {
        self.identity.as_deref()
    }

    fn destination(&self) -> String {
        format!("{} (session {})", self.target, self.session_name)
    }

    pub(super) fn options(&self) -> Option<&ManagedSshOptions> {
        self.managed_config.as_ref().map(|config| &config.options)
    }

    #[cfg(not(unix))]
    pub(super) fn prepare_shared_transport(&self) -> io::Result<bool> {
        Ok(false)
    }

    #[cfg(unix)]
    // True permits one new connection after retirement, disappearance, or
    // another helper's replacement. It does not prove the old TCP link died.
    pub(super) fn prepare_shared_transport(&self) -> io::Result<bool> {
        let Some(options) = self.options() else {
            return Ok(false);
        };
        let Some(control_path) = &options.control_path else {
            return Ok(false);
        };
        let mut configuration = self.base_command();
        configuration.arg("-G").arg(&self.target);
        let output = self.bounded_control_output(configuration, SSH_CONTROL_TIMEOUT)?;
        if output.stdout.len() > SSH_DIAGNOSTIC_OUTPUT_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SSH configuration output is too large",
            ));
        }
        if !output.status.success() {
            return Err(ssh_command_failed(
                "could not resolve managed SSH configuration",
                &output,
            ));
        }
        let configuration = String::from_utf8_lossy(&output.stdout);
        let Some(path) = configuration
            .lines()
            .find_map(|line| line.strip_prefix("controlpath "))
        else {
            return Ok(false);
        };
        let path = Path::new(path);
        if path.parent() != control_path.parent() {
            return Ok(false);
        }
        let pinned = match crate::platform::PinnedSshControlSocket::new(path) {
            Ok(pinned) => pinned,
            Err(error) => {
                if error.kind() == io::ErrorKind::NotFound {
                    return Ok(true);
                }
                tracing::debug!(%error, "could not pin managed SSH transport; using normal connection");
                return Ok(false);
            }
        };
        let probe = |control: &Path, mux_only: bool| {
            let mut command = self.shared_control_command(options, control);
            if mux_only {
                // A refused mux session otherwise silently falls back to a
                // fresh connection, which cannot prove that reuse worked.
                command.arg("-o").arg("ProxyCommand=false");
            }
            command.arg("-T").arg(&self.target).arg("exit");
            let output =
                self.bounded_control_output(command, NONINTERACTIVE_SSH_COMMAND_TIMEOUT)?;
            if output.status.success() {
                Ok(())
            } else {
                Err(ssh_command_failed("remote SSH connection failed", &output))
            }
        };
        if probe(&pinned.alias, true).is_ok() {
            return Ok(false);
        }
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        if !pinned.is_current()? {
            return Ok(true);
        }
        // Identical allowances keep slow shell startup from proving failed reuse.
        let fresh = probe(Path::new("none"), false);
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        if !pinned.is_current()? {
            return Ok(true);
        }
        fresh?;
        let mut command = self.shared_control_command(options, &pinned.alias);
        command.arg("-O").arg("stop").arg(&self.target);
        let output = self.bounded_control_output(command, SSH_CONTROL_TIMEOUT);
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        if !pinned.is_current()? {
            return Ok(true);
        }
        let output = output?;
        if !output.status.success() {
            return Err(ssh_command_failed(
                "could not retire stale managed SSH transport",
                &output,
            ));
        }
        Ok(true)
    }

    #[cfg(unix)]
    fn shared_control_command(&self, options: &ManagedSshOptions, control: &Path) -> Command {
        let mut command = Command::new("ssh");
        command.env_remove(PORTS_SSH_IDENTITY_ENV_VAR);
        command
            .arg("-C")
            .arg("-F")
            .arg(&options.config_path)
            .arg("-S")
            .arg(control)
            .arg("-o")
            .arg("ControlMaster=no")
            .arg("-o")
            .arg("ControlPersist=no");
        apply_identity(&mut command, self.identity());
        apply_noninteractive_ssh_options(&mut command);
        command
    }

    #[cfg(unix)]
    fn bounded_control_output(
        &self,
        mut command: Command,
        timeout: Duration,
    ) -> io::Result<Output> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        wait_with_output_limit(
            command.spawn()?,
            timeout,
            Arc::clone(&self.cancelled),
            SSH_DIAGNOSTIC_OUTPUT_LIMIT,
        )
    }

    fn command(&self) -> Command {
        let mut command = self.command_options();
        command.arg("-T").arg(&self.target);
        command
    }

    fn command_options(&self) -> Command {
        let mut command = self.base_command();
        if self.noninteractive {
            apply_noninteractive_ssh_options(&mut command);
        }
        apply_identity_control_isolation(&mut command, self.identity(), self.options());
        command
    }

    fn base_command(&self) -> Command {
        let mut command = Command::new("ssh");
        command.env_remove(PORTS_SSH_IDENTITY_ENV_VAR);
        apply_managed_ssh_options(&mut command, self.options(), self.noninteractive);
        apply_identity(&mut command, self.identity());
        command
    }

    fn scp_command(&self) -> Command {
        let mut command = Command::new("scp");
        command.env_remove(PORTS_SSH_IDENTITY_ENV_VAR);
        apply_managed_scp_options(&mut command, self.options(), self.noninteractive);
        apply_identity(&mut command, self.identity());
        if self.noninteractive {
            apply_noninteractive_ssh_options(&mut command);
        }
        apply_identity_control_isolation(&mut command, self.identity(), self.options());
        command
    }

    pub(super) fn sh_output(&self, script: &str) -> io::Result<Output> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        if let Some(session) = &self.single {
            return session.borrow_mut().execute(script, None);
        }
        let script = posix_remote_output_command(script);
        // With redirected stdio Windows OpenSSH can hang waiting for stdin
        // EOF. Supply the framed probe in the command and use ssh -n.
        #[cfg(windows)]
        if self.noninteractive && crate::platform::ssh_stdio_redirected() {
            return self.framed_user_shell_output(&posix_base64_command(&script));
        }
        let mut command = self.command();
        command
            .arg("/bin/sh -s")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if !self.noninteractive {
            return normalize_remote_output(output_with_forwarded_stderr(
                command.spawn()?,
                Some(script.as_bytes()),
            )?);
        }

        let output = wait_with_output_timeout(
            command.spawn()?,
            Some(script.into_bytes()),
            NONINTERACTIVE_SSH_COMMAND_TIMEOUT,
            Arc::clone(&self.cancelled),
        )?;
        normalize_remote_output(output)
    }

    fn framed_user_shell_output(&self, remote_command: &str) -> io::Result<Output> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(super::process::cancelled());
        }
        if let Some(session) = &self.single {
            return normalize_remote_output(session.borrow_mut().execute(remote_command, None)?);
        }
        #[cfg(windows)]
        if self.noninteractive && crate::platform::ssh_stdio_redirected() {
            // Windows OpenSSH can stall mid host-key warning even with file-backed stderr.
            let log = crate::platform::SshDiagnosticLog::new()?;
            let mut command = self.command_options();
            command
                .args(["-n", "-T", "-E"])
                .arg(log.path())
                .arg(&self.target)
                .arg(remote_command);
            let output = super::process::run_with_capture(
                &mut command,
                NONINTERACTIVE_SSH_COMMAND_TIMEOUT,
                Arc::clone(&self.cancelled),
                [
                    crate::platform::ssh_output_capture()?,
                    crate::platform::ssh_output_capture()?,
                ],
                log.file(),
                || log.reader(),
            )?;
            return normalize_remote_output(output);
        }
        let mut command = self.command();
        command
            // Windows OpenSSH can still read the console with stdin redirected to NUL.
            .arg("-n")
            .arg(remote_command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = if self.noninteractive {
            wait_with_output_timeout(
                command.spawn()?,
                None,
                NONINTERACTIVE_SSH_COMMAND_TIMEOUT,
                Arc::clone(&self.cancelled),
            )
        } else {
            output_with_forwarded_stderr(command.spawn()?, None)
        }?;
        normalize_remote_output(output)
    }

    fn posix_user_shell_output(&self, remote_command: &str) -> io::Result<Output> {
        if self.single.is_some() {
            return self.sh_output(remote_command);
        }
        self.framed_user_shell_output(&posix_remote_output_command(remote_command))
    }

    fn shell_output(&self, platform: &RemotePlatform, remote_command: &str) -> io::Result<Output> {
        if platform.is_windows() {
            self.framed_user_shell_output(remote_command)
        } else {
            self.sh_output(remote_command)
        }
    }

    fn install_herdr(&self, _remote_herdr: &RemoteHerdr, source_path: &Path) -> io::Result<String> {
        let version = current_version();
        let digest = crate::checksum::file_sha256(source_path)?;
        let mut source = File::open(source_path)?;
        if let Some(session) = &self.single {
            let output = session
                .borrow_mut()
                .execute(&remote_install_script(&version, &digest), Some(&mut source))?;
            if !output.status.success() {
                return Err(ssh_command_failed("remote install failed", &output));
            }
            return parse_remote_install_result(&output.stdout);
        }
        let mut child = self
            .command()
            .arg(posix_remote_output_command(&posix_base64_command(
                &remote_install_script(&version, &digest),
            )))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|err| {
                io::Error::new(err.kind(), format!("failed to start ssh install: {err}"))
            })?;

        let copy_result = if let Some(mut stdin) = child.stdin.take() {
            io::copy(&mut source, &mut stdin).map(|_| ())
        } else {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "ssh install stdin missing",
            ))
        };
        let mut output = child.wait_with_output().map_err(|err| {
            io::Error::new(err.kind(), format!("failed to collect ssh install: {err}"))
        })?;
        copy_result?;
        let status = output.status;
        normalize_remote_stdout(&mut output.stdout, status.success())?;
        if status.success() {
            parse_remote_install_result(&output.stdout)
        } else if status.code() == Some(255) {
            Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "remote install failed (SSH exit 255): the SSH connection or authentication failed; nothing was installed",
            ))
        } else {
            Err(io::Error::other(format!(
                "remote install exited with {status}"
            )))
        }
    }

    fn copy_windows_file(&self, source_path: &Path, remote_path: &str) -> io::Result<()> {
        if let Some(session) = &self.single {
            return session
                .borrow_mut()
                .upload(remote_path, &mut File::open(source_path)?);
        }
        let status = self
            .scp_command()
            .arg(source_path)
            .arg(windows_scp_target(&self.target, remote_path))
            .status()
            .map_err(|err| io::Error::new(err.kind(), format!("failed to start scp: {err}")))?;
        if status.success() {
            Ok(())
        } else if status.code() == Some(255) {
            Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "remote file transfer failed (SSH exit 255): the SSH connection or authentication failed",
            ))
        } else {
            Err(io::Error::other(format!("scp exited with {status}")))
        }
    }

    fn install_windows_herdr(
        &self,
        remote_herdr: &RemoteHerdr,
        source_path: &Path,
        identity: &str,
        sha256: &str,
    ) -> io::Result<RemoteHerdr> {
        let installer_dir = private_download_dir("windows-installer")?;
        let local_installer_path = installer_dir.join("install.ps1");
        if let Err(err) = fs::write(&local_installer_path, crate::update::WINDOWS_INSTALLER) {
            let _ = fs::remove_dir_all(&installer_dir);
            return Err(err);
        }

        let result = (|| {
            let output = self.framed_user_shell_output(&windows_remote_install_prepare_command())?;
            if !output.status.success() {
                return Err(ssh_command_failed(
                    "remote install preparation failed",
                    &output,
                ));
            }
            let remote_dir = parse_windows_remote_path(
                &String::from_utf8_lossy(&output.stdout),
                WINDOWS_REMOTE_INSTALL_DIR_MARKER,
            )?;
            let install_result = (|| {
                self.copy_windows_file(
                    &local_installer_path,
                    &format!(r"{remote_dir}\install.ps1"),
                )?;
                self.copy_windows_file(
                    source_path,
                    &format!(r"{remote_dir}\herdr-windows-x86_64.zip"),
                )?;

                let output = self.framed_user_shell_output(&windows_remote_install_command(
                    &remote_dir,
                    identity,
                    sha256,
                ))?;
                if !output.status.success() {
                    return Err(ssh_command_failed("remote Windows install failed", &output));
                }
                parse_windows_remote_path(
                    &String::from_utf8_lossy(&output.stdout),
                    WINDOWS_REMOTE_INSTALL_RESULT_MARKER,
                )
                .map(|path| remote_herdr.clone().with_windows_path(path))
            })();

            let cleanup =
                self.framed_user_shell_output(&windows_remote_install_cleanup_command(&remote_dir));
            match install_result {
                Err(err) => Err(err),
                Ok(installed) => {
                    let output = cleanup?;
                    if output.status.success() {
                        Ok(installed)
                    } else {
                        Err(ssh_command_failed("remote install cleanup failed", &output))
                    }
                }
            }
        })();
        let _ = fs::remove_dir_all(installer_dir);
        result
    }
}

// Only interactive setup uses this relay. Background probes retain their
// capture-only timeout path so SSH diagnostics cannot overwrite the active TUI.
fn output_with_forwarded_stderr(mut child: Child, stdin: Option<&[u8]>) -> io::Result<Output> {
    let mut child_stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "ssh command stderr missing"))?;
    let stderr_relay = thread::spawn(move || -> io::Result<Vec<u8>> {
        let mut captured = Vec::new();
        let mut buffer = [0_u8; 8 * 1024];
        let mut destination = io::stderr();

        loop {
            let read = child_stderr.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            captured.extend_from_slice(&buffer[..read]);
            if destination.write_all(&buffer[..read]).is_ok() {
                let _ = destination.flush();
            }
        }

        Ok(captured)
    });

    let write_result = if let Some(bytes) = stdin {
        if let Some(mut child_stdin) = child.stdin.take() {
            child_stdin.write_all(bytes)
        } else {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "ssh bootstrap stdin missing",
            ))
        }
    } else {
        Ok(())
    };
    let output_result = child.wait_with_output();
    let stderr_result = stderr_relay
        .join()
        .map_err(|_| io::Error::other("ssh stderr relay panicked"))?;

    let mut output = output_result?;
    write_result?;
    output.stderr = stderr_result?;
    Ok(output)
}

fn normalize_remote_output(mut output: Output) -> io::Result<Output> {
    normalize_remote_stdout(&mut output.stdout, output.status.success())?;
    Ok(output)
}

fn normalize_remote_stdout(stdout: &mut Vec<u8>, command_succeeded: bool) -> io::Result<()> {
    let consumed = {
        let mut reader = io::Cursor::new(stdout.as_slice());
        match discard_remote_output_preamble(&mut reader) {
            Ok(()) => reader.position() as usize,
            Err(_) if !command_succeeded => return Ok(()),
            Err(err) => return Err(err),
        }
    };
    stdout.drain(..consumed);
    Ok(())
}

fn remote_install_script(version: &str, digest: &str) -> String {
    let relative = match deploy::managed_install_relative_path(version) {
        Ok(path) => path,
        Err(error) => return format!("printf '%s\\n' {} >&2; exit 64", shell_quote(&error)),
    };
    let relative_dir = match relative.parent() {
        Some(path) => path,
        None => return "exit 64".to_string(),
    };
    format!(
        r#"set -eu
umask 077
root=${{HERDR_HOME:-$HOME/.herdr}}
case "$root" in /*) ;; *) exit 74 ;; esac
case "$root" in "/"|*/../*|*/..|*/./*|*/.) exit 74 ;; esac
for component in "$root" "$root/packages" "$root/packages/installed"; do
    [ ! -L "$component" ] || exit 74
done
dir="$root/{relative_dir}"
mkdir -p "$dir"
for component in "$root" "$root/packages" "$root/packages/installed" "$root/{relative_dir}"; do
    [ ! -L "$component" ] || exit 74
done
dest="$root/{relative}"
if [ -e "$dest" ] || [ -L "$dest" ]; then
    exit 73
fi
tmp=$(mktemp "$dir/.herdr-upload.XXXXXX")
published=0
cleanup() {{
    status=$?
    rm -f "$tmp"
    if [ "$published" -eq 1 ]; then rm -f "$dest"; fi
    exit "$status"
}}
trap cleanup EXIT HUP INT TERM
cat <&3 >"$tmp"
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp" | awk '{{print $1}}')
elif command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 "$tmp" | awk '{{print $1}}')
else
    exit 75
fi
[ "$actual" = {digest} ]
chmod 755 "$tmp"
ln "$tmp" "$dest"
published=1
"$dest" installation record --version {version} --path "$dest" --sha256 "$actual"
rm -f "$tmp"
published=0
trap - EXIT HUP INT TERM
printf '%s\0' "$dest"
"#,
        relative = relative.display(),
        relative_dir = relative_dir.display(),
        digest = shell_quote(digest),
        version = shell_quote(version),
    )
}

fn parse_remote_install_result(stdout: &[u8]) -> io::Result<String> {
    let path = stdout.split(|byte| *byte == 0).next().unwrap_or_default();
    if path.is_empty() {
        return Err(io::Error::other(
            "remote install did not return its published path",
        ));
    }
    String::from_utf8(path.to_vec())
        .map_err(|error| io::Error::other(format!("remote install path is not UTF-8: {error}")))
}

fn windows_remote_install_prepare_command() -> String {
    windows_powershell_script_command(&format!(
        "$remoteInstallDir = Join-Path ([System.IO.Path]::GetTempPath()) ('herdr-remote-' + [System.Guid]::NewGuid().ToString('N')); [System.IO.Directory]::CreateDirectory($remoteInstallDir) | Out-Null; $encodedInstallDir = [System.Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($remoteInstallDir)); [Console]::Out.WriteLine('{WINDOWS_REMOTE_INSTALL_DIR_MARKER}' + $encodedInstallDir); exit 0"
    ))
}

fn windows_scp_target(target: &str, remote_path: &str) -> String {
    let remote_path = remote_path.replace('\\', "/");
    match target.strip_prefix("ssh://") {
        Some(authority) => {
            let mut encoded = String::new();
            for byte in remote_path.bytes() {
                if byte.is_ascii_alphanumeric() || b"-_.~/:".contains(&byte) {
                    encoded.push(char::from(byte));
                } else {
                    encoded.push_str(&format!("%{byte:02X}"));
                }
            }
            format!("scp://{authority}/{encoded}")
        }
        None => format!("{target}:{remote_path}"),
    }
}

fn windows_remote_install_command(remote_dir: &str, identity: &str, sha256: &str) -> String {
    let installer = crate::platform::quote_powershell_arg(&format!(r"{remote_dir}\install.ps1"));
    let package =
        crate::platform::quote_powershell_arg(&format!(r"{remote_dir}\herdr-windows-x86_64.zip"));
    windows_powershell_script_command(&format!(
        r#"$herdrInstaller = {installer}; $herdrPackage = {package}; & powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $herdrInstaller -Channel {channel} -LocalPackagePath $herdrPackage -LocalPackageFormat zip -LocalPackageIdentity {identity} -LocalPackageSha256 {sha256}; if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}; $herdrHome = if ([string]::IsNullOrWhiteSpace($env:HERDR_HOME)) {{ Join-Path $env:USERPROFILE '.herdr' }} else {{ $env:HERDR_HOME }}; $activeJunction = Join-Path $herdrHome 'packages\standalone\current'; $activeTarget = [string](Get-Item -LiteralPath $activeJunction -Force -ErrorAction Stop).Target; if ([string]::IsNullOrWhiteSpace($activeTarget)) {{ throw 'Herdr installer did not activate a concrete release.' }}; $installedHerdr = Join-Path $activeTarget 'herdr.exe'; if (-not (Test-Path -LiteralPath $installedHerdr -PathType Leaf)) {{ throw 'Herdr installer result does not contain herdr.exe.' }}; $encodedResult = [System.Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes([System.IO.Path]::GetFullPath($installedHerdr))); [Console]::Out.WriteLine('{WINDOWS_REMOTE_INSTALL_RESULT_MARKER}' + $encodedResult); exit 0"#,
        channel = crate::platform::quote_powershell_arg(current_channel()),
        identity = crate::platform::quote_powershell_arg(identity),
        sha256 = crate::platform::quote_powershell_arg(sha256),
    ))
}

fn windows_remote_install_cleanup_command(remote_dir: &str) -> String {
    windows_powershell_script_command(&format!(
        "Remove-Item -LiteralPath {} -Recurse -Force -ErrorAction Stop; exit 0",
        crate::platform::quote_powershell_arg(remote_dir)
    ))
}

fn parse_windows_remote_path(stdout: &str, marker: &str) -> io::Result<String> {
    let encoded = stdout
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix(marker))
        .ok_or_else(|| io::Error::other(format!("remote command did not return {marker}")))?;
    decode_windows_remote_path(encoded)
}

fn decode_windows_remote_path(encoded: &str) -> io::Result<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|err| {
            io::Error::other(format!("remote path result is not valid base64: {err}"))
        })?;
    let path = String::from_utf8(bytes)
        .map_err(|err| io::Error::other(format!("remote path result is not valid UTF-8: {err}")))?;
    if path.is_empty() {
        return Err(io::Error::other("remote path result is empty"));
    }
    Ok(path)
}

fn apply_identity(command: &mut Command, identity: Option<&Path>) {
    if let Some(identity) = identity {
        // Pass the path as one argument. The local shell never parses it, so
        // spaces, non-ASCII characters and relative paths stay intact.
        command.arg("-i").arg(identity);
    }
}

fn apply_noninteractive_ssh_options(command: &mut Command) {
    command
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env_remove("SSH_ASKPASS")
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("NumberOfPasswordPrompts=0")
        .arg("-o")
        .arg("StrictHostKeyChecking=yes")
        // Even a known host must not rewrite known_hosts from a read-only check.
        .arg("-o")
        .arg("UpdateHostKeys=no")
        // Reuse an existing master if one is already there, but never create one
        // from a background or status connection.
        .arg("-o")
        .arg("ControlMaster=no")
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("-o")
        .arg("ConnectionAttempts=1")
        .arg("-o")
        .arg("ServerAliveInterval=15")
        .arg("-o")
        .arg("ServerAliveCountMax=4");
}

/// Without a Herdr-scoped control socket, an explicit identity must not attach
/// to a user master that may have authenticated with a different key.
fn apply_identity_control_isolation(
    command: &mut Command,
    identity: Option<&Path>,
    ssh_options: Option<&ManagedSshOptions>,
) {
    if identity.is_some()
        && ssh_options
            .and_then(|options| options.control_path.as_ref())
            .is_none()
    {
        command.arg("-o").arg("ControlPath=none");
    }
}

fn apply_managed_ssh_options(
    command: &mut Command,
    options: Option<&ManagedSshOptions>,
    reuse_only: bool,
) {
    // Compress the first connection too: multiplexed bridges inherit the master's transport.
    command.arg("-C");
    let Some(options) = options else {
        return;
    };

    command.arg("-F").arg(&options.config_path);
    if let Some(control_path) = &options.control_path {
        // User ControlPaths may be shared across isolated Herdr configs (or
        // explicitly disabled). Managed auth must use our scoped transport;
        // never stop or unlink a master belonging to the user's SSH setup.
        command
            .arg("-S")
            .arg(control_path)
            .arg("-o")
            .arg(if reuse_only {
                "ControlMaster=no"
            } else {
                "ControlMaster=auto"
            });
        if !reuse_only {
            command.arg("-o").arg("ControlPersist=600");
        }
    }
}

fn apply_managed_scp_options(
    command: &mut Command,
    options: Option<&ManagedSshOptions>,
    reuse_only: bool,
) {
    command.arg("-C");
    let Some(options) = options else {
        return;
    };

    command.arg("-F").arg(&options.config_path);
    if let Some(control_path) = &options.control_path {
        command
            .arg("-o")
            .arg(format!(
                "ControlPath={}",
                ssh_config_quote(&control_path.to_string_lossy())
            ))
            .arg("-o")
            .arg(if reuse_only {
                "ControlMaster=no"
            } else {
                "ControlMaster=auto"
            });
        if !reuse_only {
            command.arg("-o").arg("ControlPersist=600");
        }
    }
}

impl InstallSource {
    fn persistent(path: PathBuf) -> Self {
        Self {
            path,
            temporary_dir: None,
        }
    }

    fn temporary(path: PathBuf, temporary_dir: PathBuf) -> Self {
        Self {
            path,
            temporary_dir: Some(temporary_dir),
        }
    }

    fn cleanup(&self) {
        if let Some(dir) = &self.temporary_dir {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

pub(super) fn prepare_remote_herdr(
    ssh: &RemoteSsh,
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> io::Result<PreparedRemoteHerdr> {
    let platform = detect_remote_platform(ssh)?.into_setup_platform();
    let remote_herdr = RemoteHerdr::for_platform(platform);
    let candidates = remote_binary_candidates(ssh, &remote_herdr)?;
    prepare_discovered_remote_herdr(
        ssh,
        remote_herdr,
        &candidates,
        live_handoff_enabled,
        require_surface_interest,
    )
}

fn prepare_discovered_remote_herdr(
    ssh: &RemoteSsh,
    remote_herdr: RemoteHerdr,
    candidates: &[RemoteHerdr],
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> io::Result<PreparedRemoteHerdr> {
    if remote_herdr.platform.is_windows() {
        return prepare_windows_remote_herdr(
            ssh,
            remote_herdr,
            candidates,
            live_handoff_enabled,
            require_surface_interest,
        );
    }
    let override_binary = remote_binary_override_path()?;

    if override_binary.is_none() {
        for candidate in candidates {
            if remote_binary_supports_endpoint_requirement(
                ssh,
                candidate,
                require_surface_interest,
            )? {
                return Ok(PreparedRemoteHerdr {
                    remote_herdr: candidate.clone(),
                    stop_after_install_approved: false,
                });
            }
        }
        if remote_binary_supports_endpoint_requirement(
            ssh,
            &remote_herdr,
            require_surface_interest,
        )? {
            return Ok(PreparedRemoteHerdr {
                remote_herdr,
                stop_after_install_approved: false,
            });
        }
    }
    if !packages::can_resolve_install_source(&remote_herdr.platform, override_binary.as_deref())? {
        return Err(missing_fork_install_source(&remote_herdr.platform));
    }

    let mut stop_after_install_approved = false;
    let status_probe_herdr = match candidates.first() {
        Some(candidate) => Some(candidate),
        None if remote_binary_exists(ssh, &remote_herdr)? => Some(&remote_herdr),
        None => None,
    };
    if let Some(status_probe_herdr) = status_probe_herdr {
        stop_after_install_approved = confirm_remote_install_with_running_server(
            ssh,
            status_probe_herdr,
            live_handoff_enabled,
            require_surface_interest,
        )?;
    }
    confirm_remote_install(
        ssh,
        &ssh.destination(),
        &remote_herdr,
        &install_source_description(&remote_herdr.platform, override_binary.as_deref()),
    )?;
    let source = resolve_install_source(&remote_herdr.platform, override_binary)?;
    let install_result = ssh.install_herdr(&remote_herdr, &source.path);
    source.cleanup();
    let installed_path = install_result?;
    let remote_herdr = remote_herdr.with_posix_path(&installed_path);

    if !remote_binary_supports_endpoint_requirement(ssh, &remote_herdr, require_surface_interest)? {
        return Err(io::Error::other(format!(
            "installed remote herdr at {}, but it does not support saved SSH endpoint federation",
            remote_herdr.executable.display()
        )));
    }
    warn_if_remote_bin_not_on_path(ssh)?;

    Ok(PreparedRemoteHerdr {
        remote_herdr,
        stop_after_install_approved,
    })
}

pub(super) fn find_installed_remote_herdr(ssh: &RemoteSsh) -> io::Result<RemoteHerdr> {
    let platform = detect_remote_platform(ssh)?.platform;
    let remote_herdr = RemoteHerdr::for_platform(platform);
    let candidates = remote_binary_candidates(ssh, &remote_herdr)?;
    for mut candidate in candidates {
        if let Some(status) = remote_client_status(ssh, &candidate)? {
            if status.supports_endpoint_requirement(&candidate.platform, true) {
                candidate.bridge_idle_timeout = status.remote_bridge_idle_timeout;
                return Ok(candidate);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "matching Herdr is not ready on {}; run `herdr --remote {}` interactively to install or update it",
            ssh.target(),
            ssh.target()
        ),
    ))
}

fn prepare_windows_remote_herdr(
    ssh: &RemoteSsh,
    remote_herdr: RemoteHerdr,
    candidates: &[RemoteHerdr],
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> io::Result<PreparedRemoteHerdr> {
    let override_package = remote_binary_override_path()?;
    let custom_package = override_package.is_some();
    if !custom_package {
        for candidate in candidates {
            if remote_binary_supports_endpoint_requirement(
                ssh,
                candidate,
                require_surface_interest,
            )? {
                return Ok(PreparedRemoteHerdr {
                    remote_herdr: candidate.clone(),
                    stop_after_install_approved: false,
                });
            }
        }
    }
    if !packages::can_resolve_install_source(&remote_herdr.platform, override_package.as_deref())? {
        return Err(missing_fork_install_source(&remote_herdr.platform));
    }

    let stop_after_install_approved = if let Some(candidate) = candidates.first() {
        confirm_remote_install_with_running_server(
            ssh,
            candidate,
            live_handoff_enabled,
            require_surface_interest,
        )?
    } else {
        false
    };
    confirm_remote_install(
        ssh,
        &ssh.destination(),
        &remote_herdr,
        &install_source_description(&remote_herdr.platform, override_package.as_deref()),
    )?;
    // Windows needs the complete package, including its app-local ConPTY runtime.
    let source = resolve_install_source(&remote_herdr.platform, override_package)?;
    let install_result = (|| {
        let sha256 = crate::checksum::file_sha256(&source.path)?;
        ssh.install_windows_herdr(
            &remote_herdr,
            &source.path,
            &windows_package_identity(custom_package, &sha256),
            &sha256,
        )
    })();
    source.cleanup();
    let remote_herdr = install_result?;
    if !remote_binary_supports_endpoint_requirement(ssh, &remote_herdr, require_surface_interest)? {
        return Err(io::Error::other(format!(
            "installed remote herdr at {}, but it does not support the required remote hosting capabilities",
            remote_herdr.executable.display()
        )));
    }
    Ok(PreparedRemoteHerdr {
        remote_herdr,
        stop_after_install_approved,
    })
}

pub(super) fn discover_remote_api_metadata(
    ssh: &RemoteSsh,
    session: &str,
) -> io::Result<crate::client::endpoint::SshMachineMetadata> {
    let platform = detect_remote_platform(ssh)?.platform;
    if !platform.is_windows() {
        // sh_output uses stdin or base64 so the login shell cannot expand
        // the discovery script before the intended /bin/sh parses it.
        let output = ssh.sh_output(&posix_remote_api_discovery_script(&platform, session))?;
        if !output.status.success() {
            return Err(ssh_command_failed(
                "remote binary discovery failed",
                &output,
            ));
        }
        let metadata = crate::client::endpoint::SshMachineMetadata {
            os: platform.os.to_owned(),
            executable: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        };
        if !metadata.is_valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid remote Herdr executable path",
            ));
        }
        return Ok(metadata);
    }
    let remote_herdr = RemoteHerdr::for_platform(platform);
    let candidates = remote_binary_candidates(ssh, &remote_herdr)?;
    for candidate in candidates {
        let probe =
            ssh.framed_user_shell_output(&remote_api_bridge_command(&candidate, session, true))?;
        if probe.status.code() == Some(255) {
            return Err(ssh_command_failed("remote SSH connection failed", &probe));
        }
        if probe.status.success()
            && String::from_utf8_lossy(&probe.stdout).trim() == "herdr-api-bridge-v1"
        {
            return Ok(crate::client::endpoint::SshMachineMetadata {
                os: "windows".into(),
                executable: candidate.executable.display().to_owned(),
            });
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "remote Herdr does not support machine API forwarding; update Herdr on this machine",
    ))
}

fn detect_remote_platform(ssh: &RemoteSsh) -> io::Result<DetectedRemotePlatform> {
    if let Some(session) = &ssh.single {
        if let Some(arch) = &session.borrow().windows_arch {
            return parse_windows_platform_probe(&format!("herdr-windows:{arch}"))
                .map_err(io::Error::other)?
                .ok_or_else(|| io::Error::other("missing Windows architecture"));
        }
    }
    // Interactive setup forwards SSH stderr to the terminal, so a Windows host
    // whose default shell is PowerShell would print a raw
    // `CommandNotFoundException` for the POSIX `/bin/sh` probe below. Probe for
    // Windows first there so such hosts never receive a `/bin/sh` command.
    // Background bridges capture stderr instead, so they keep the POSIX-first
    // probe to avoid an extra round trip on Unix hosts.
    if ssh.single.is_none() && !ssh.noninteractive {
        if let Some(platform) = detect_windows_remote_platform(ssh, true)? {
            return Ok(platform);
        }
    }

    let output = ssh.sh_output("uname -s\nuname -m\n")?;
    let mut windows_uname_hint = false;
    let posix_error = if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut lines = stdout.lines();
        let os = lines.next().unwrap_or_default();
        let arch = lines.next().unwrap_or_default();
        if let Some(platform) = RemotePlatform::from_uname(os, arch) {
            return Ok(DetectedRemotePlatform {
                platform,
                setup_note: None,
            });
        }
        windows_uname_hint = looks_like_windows_uname(os);
        io::Error::other(format!(
            "unsupported remote platform: {} {}",
            os.trim(),
            arch.trim()
        ))
    } else {
        ssh_command_failed("remote platform detection failed", &output)
    };

    // A POSIX-compatible shell on Windows (MINGW/MSYS/Cygwin) reports a Windows
    // `uname`; retry the direct probe for hosts the first attempt could not
    // confirm so the hint is not lost.
    if ssh.single.is_none()
        && should_try_windows_probe(
            output.status.success(),
            output.status.code(),
            windows_uname_hint,
            ssh.noninteractive,
        )
    {
        if let Some(platform) = detect_windows_remote_platform(ssh, !windows_uname_hint)? {
            return Ok(platform);
        }
    }
    Err(posix_error)
}

fn detect_windows_remote_platform(
    ssh: &RemoteSsh,
    native_shell_only: bool,
) -> io::Result<Option<DetectedRemotePlatform>> {
    // Capture a Unix login shell's expected "command not found" in stdout;
    // an ordinary failed probe is discarded without printing that diagnostic.
    let command = format!("{} 2>&1", windows_platform_probe_command(native_shell_only));
    // Propagate cancellation, spawn failures, and SSH transport failures (exit
    // 255) rather than retrying them against the POSIX probe, which would repeat
    // an authentication failure. An ordinary command failure means "not Windows".
    let output = ssh.framed_user_shell_output(&command)?;
    if output.status.code() == Some(255) {
        return Err(ssh_command_failed(
            "remote platform detection failed",
            &output,
        ));
    }
    if !output.status.success() {
        return Ok(None);
    }
    parse_windows_platform_probe(&String::from_utf8_lossy(&output.stdout)).map_err(io::Error::other)
}

fn should_try_windows_probe(
    success: bool,
    exit_code: Option<i32>,
    windows_uname_hint: bool,
    noninteractive: bool,
) -> bool {
    (success && windows_uname_hint)
        || (noninteractive && !success && exit_code.is_some_and(|code| code != 255))
}

fn looks_like_windows_uname(os: &str) -> bool {
    let os = os.trim().to_ascii_uppercase();
    ["MINGW", "MSYS", "CYGWIN"]
        .iter()
        .any(|prefix| os.starts_with(prefix))
}

fn windows_platform_probe_command(native_shell_only: bool) -> String {
    let script = "$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }; [Console]::Out.WriteLine('herdr-windows:' + $arch); exit 0";
    if !native_shell_only {
        return windows_powershell_script_command(script);
    }
    // Expand in the SSH login shell, before launching Windows PowerShell:
    // PowerShell yields Windows_NT|%OS%, cmd yields $env:OS|Windows_NT,
    // and POSIX/fish retain :OS|%OS%, including WSL on Windows-mounted drives.
    let encoded = windows_powershell_encoded_script(script);
    format!(
        "powershell.exe -NoLogo -NoProfile -NonInteractive -Command \"if ('$env:OS|%OS%' -ne 'Windows_NT|%OS%' -and '$env:OS|%OS%' -ne ([string][char]36 + 'env:OS|Windows_NT')) {{ exit 1 }}; & ([ScriptBlock]::Create([Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{encoded}'))))\""
    )
}

fn parse_windows_platform_probe(stdout: &str) -> Result<Option<DetectedRemotePlatform>, String> {
    let Some(arch) = stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("herdr-windows:"))
    else {
        return Ok(None);
    };
    let setup_note = match arch.trim().to_ascii_uppercase().as_str() {
        "AMD64" | "X86_64" => None,
        "ARM64" => Some(
            "Windows ARM64 support is best-effort and uses x64 emulation; bugs and issues are expected.",
        ),
        arch => return Err(format!("unsupported remote platform: Windows {arch}")),
    };
    Ok(Some(DetectedRemotePlatform {
        platform: RemotePlatform {
            os: "windows",
            arch: "x86_64",
        },
        setup_note,
    }))
}

fn remote_binary_candidates(
    ssh: &RemoteSsh,
    remote_herdr: &RemoteHerdr,
) -> io::Result<Vec<RemoteHerdr>> {
    if remote_herdr.platform.is_windows() {
        let output = ssh.framed_user_shell_output(&windows_remote_binary_candidate_command())?;
        if !output.status.success() {
            return Err(ssh_command_failed(
                "remote binary discovery failed",
                &output,
            ));
        }
        return Ok(windows_remote_binary_candidates(
            remote_herdr,
            &String::from_utf8_lossy(&output.stdout),
        ));
    }

    let mut candidates = Vec::new();

    if let Some(path_candidate) = remote_binary_on_path_any(ssh, remote_herdr)? {
        push_if_new_remote_binary_candidate(&mut candidates, path_candidate);
    }

    let output = ssh.sh_output(&known_remote_binary_candidate_script(
        &remote_herdr.platform,
    ))?;
    if !output.status.success() {
        return Err(ssh_command_failed(
            "remote binary discovery failed",
            &output,
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for candidate in remote_herdrs_from_path_discovery(remote_herdr, &stdout) {
        push_if_new_remote_binary_candidate(&mut candidates, candidate);
    }

    Ok(candidates)
}

fn windows_remote_binary_candidate_command() -> String {
    windows_powershell_script_command(&format!(
        r#"function Emit-HerdrPath([string]$CandidatePath) {{ if ([string]::IsNullOrWhiteSpace($CandidatePath) -or -not (Test-Path -LiteralPath $CandidatePath -PathType Leaf)) {{ return }}; $candidateFullPath = [System.IO.Path]::GetFullPath($CandidatePath); $encodedCandidate = [System.Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($candidateFullPath)); [Console]::Out.WriteLine('{WINDOWS_REMOTE_PATH_MARKER}' + $encodedCandidate) }}; $pathCommand = Get-Command herdr.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1; if ($null -ne $pathCommand) {{ Emit-HerdrPath $pathCommand.Source }}; $userSid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value; Get-CimInstance Win32_Process -Filter "Name = 'herdr.exe' OR Name = 'herdr-dev.exe'" -ErrorAction SilentlyContinue | ForEach-Object {{ $owner = Invoke-CimMethod -InputObject $_ -MethodName GetOwnerSid -ErrorAction SilentlyContinue; if ($owner.ReturnValue -eq 0 -and $owner.Sid -eq $userSid) {{ Emit-HerdrPath $_.ExecutablePath }} }}; $herdrHome = if ([string]::IsNullOrWhiteSpace($env:HERDR_HOME)) {{ Join-Path $env:USERPROFILE '.herdr' }} else {{ $env:HERDR_HOME }}; $activeJunction = Get-Item -LiteralPath (Join-Path $herdrHome 'packages\standalone\current') -Force -ErrorAction SilentlyContinue; if ($null -ne $activeJunction -and -not [string]::IsNullOrWhiteSpace([string]$activeJunction.Target)) {{ Emit-HerdrPath (Join-Path ([string]$activeJunction.Target) 'herdr.exe') }}; exit 0"#
    ))
}

fn windows_remote_binary_candidates(remote_herdr: &RemoteHerdr, stdout: &str) -> Vec<RemoteHerdr> {
    let mut candidates = Vec::new();
    for path in stdout.lines().filter_map(|line| {
        line.trim()
            .strip_prefix(WINDOWS_REMOTE_PATH_MARKER)
            .and_then(|encoded| decode_windows_remote_path(encoded).ok())
    }) {
        push_if_new_remote_binary_candidate(
            &mut candidates,
            remote_herdr.clone().with_windows_path(path),
        );
    }
    candidates
}

fn push_if_new_remote_binary_candidate(candidates: &mut Vec<RemoteHerdr>, candidate: RemoteHerdr) {
    if !candidates
        .iter()
        .any(|existing| existing.executable == candidate.executable)
    {
        candidates.push(candidate);
    }
}

fn known_remote_binary_candidate_script(platform: &RemotePlatform) -> String {
    let mut script = String::from(
        r#"home=${HOME:-}
user=${USER:-}
version="#,
    );
    script.push_str(&shell_quote(&current_version()));
    script.push_str(
        r#"
emit() {
    path=$1
    if [ -n "$path" ] && [ -x "$path" ]; then
        printf '%s\n' "$path"
    fi
}
if [ -n "$home" ]; then
        root=${HERDR_HOME:-$home/.herdr}
        case "$root" in /*) ;; *) root="$home/.herdr" ;; esac
        for installed in "$root"/packages/installed/*/herdr; do
            [ -f "$installed" ] && [ ! -L "$installed" ] && emit "$installed"
        done
        emit "$home/.local/bin/herdr"
fi
"#,
    );
    if platform.os == "macos" {
        script.push_str(
            r#"    emit "/opt/homebrew/bin/herdr"
    emit "/usr/local/bin/herdr"
"#,
        );
    } else if platform.os == "linux" {
        script.push_str(
            r#"    emit "/home/linuxbrew/.linuxbrew/bin/herdr"
"#,
        );
    }
    script.push_str(
        r#"if [ -n "$home" ]; then
    emit "$home/.local/share/mise/installs/herdr/$version/bin/herdr"
    emit "$home/.local/share/mise/installs/herdr/$version/herdr"
    emit "$home/.local/share/mise/installs/github-ogulcancelik-herdr/$version/herdr"
    emit "$home/.nix-profile/bin/herdr"
fi
if [ -n "$user" ]; then
    emit "/etc/profiles/per-user/$user/bin/herdr"
fi
emit "/nix/var/nix/profiles/default/bin/herdr"
emit "/run/current-system/sw/bin/herdr"
"#,
    );

    script
}

fn remote_binary_on_path_any(
    ssh: &RemoteSsh,
    remote_herdr: &RemoteHerdr,
) -> io::Result<Option<RemoteHerdr>> {
    let output = ssh.posix_user_shell_output("command -v herdr")?;
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if let Some(candidate) = remote_herdr_from_path_discovery(remote_herdr, &stdout) {
            return Ok(Some(candidate));
        }
    } else if output.status.code() == Some(255) {
        // Do not retry a failed SSH transport: it would prompt for the same
        // credentials again and could hide the real connection failure.
        return Err(ssh_command_failed(
            "remote binary discovery failed",
            &output,
        ));
    }

    // Non-POSIX login shells such as xonsh reject `command -v`; retry through
    // /bin/sh while retaining the login-shell probe for shell-initialized PATHs.
    let output = ssh.sh_output("command -v herdr\n")?;
    if !output.status.success() {
        if output.status.code() == Some(255) {
            return Err(ssh_command_failed(
                "remote binary discovery failed",
                &output,
            ));
        }
        return Ok(None);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(remote_herdr_from_path_discovery(remote_herdr, &stdout))
}

fn remote_herdrs_from_path_discovery(remote_herdr: &RemoteHerdr, stdout: &str) -> Vec<RemoteHerdr> {
    stdout
        .lines()
        .filter_map(|path| remote_herdr_from_path(remote_herdr, path))
        .collect()
}

fn remote_herdr_from_path_discovery(
    remote_herdr: &RemoteHerdr,
    stdout: &str,
) -> Option<RemoteHerdr> {
    stdout
        .lines()
        .find_map(|path| remote_herdr_from_path(remote_herdr, path))
}

fn remote_herdr_from_path(remote_herdr: &RemoteHerdr, path: &str) -> Option<RemoteHerdr> {
    let path = path.trim();
    if !path.starts_with('/') {
        return None;
    }
    if is_mise_shim_path(path) {
        return None;
    }
    Some(remote_herdr.clone().with_posix_path(path))
}

fn is_mise_shim_path(path: &str) -> bool {
    path.ends_with("/mise/shims/herdr")
}

fn remote_client_status(
    ssh: &RemoteSsh,
    remote_herdr: &RemoteHerdr,
) -> io::Result<Option<RemoteClientStatusJson>> {
    let command = remote_herdr.executable.status_client_command();
    let output = ssh.shell_output(&remote_herdr.platform, &command)?;
    if !output.status.success() {
        if output.status.code() == Some(255) {
            return Err(ssh_command_failed("remote SSH connection failed", &output));
        }
        return Ok(None);
    }
    Ok(parse_client_status_json(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

fn remote_binary_supports_endpoint_requirement(
    ssh: &RemoteSsh,
    remote_herdr: &RemoteHerdr,
    require_surface_interest: bool,
) -> io::Result<bool> {
    Ok(
        remote_client_status(ssh, remote_herdr)?.is_some_and(|status| {
            status.supports_endpoint_requirement(&remote_herdr.platform, require_surface_interest)
        }),
    )
}

fn remote_binary_exists(ssh: &RemoteSsh, remote_herdr: &RemoteHerdr) -> io::Result<bool> {
    let command = remote_herdr.executable.exists_command();
    let output = ssh.shell_output(&remote_herdr.platform, &command)?;
    if output.status.code() == Some(255) {
        return Err(ssh_command_failed("remote binary check failed", &output));
    }
    Ok(output.status.success())
}

fn remote_binary_override_path() -> io::Result<Option<PathBuf>> {
    let Some(value) = std::env::var_os(REMOTE_BINARY_ENV_VAR) else {
        return Ok(None);
    };
    if value.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{REMOTE_BINARY_ENV_VAR} must not be empty"),
        ));
    }

    let path = PathBuf::from(value);
    let metadata = fs::metadata(&path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "failed to inspect {REMOTE_BINARY_ENV_VAR} path {}: {err}",
                path.display()
            ),
        )
    })?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{REMOTE_BINARY_ENV_VAR} path is not a file: {}",
                path.display()
            ),
        ));
    }

    Ok(Some(path))
}

fn install_source_description(platform: &RemotePlatform, override_binary: Option<&Path>) -> String {
    if override_binary.is_none() {
        return format!(
            "sparkuru/herdr fork {} for {} (cache: {})",
            current_version(),
            platform.asset_key(),
            crate::home::layout()
                .packages
                .join("remote")
                .join(current_version())
                .display()
        );
    }
    install_source_description_for(
        platform,
        override_binary,
        local_binary_can_seed_remote(platform),
    )
}

fn install_source_description_for(
    platform: &RemotePlatform,
    override_binary: Option<&Path>,
    local_binary_can_seed_remote: bool,
) -> String {
    if let Some(path) = override_binary {
        return format!("{REMOTE_BINARY_ENV_VAR} ({})", path.display());
    }

    if local_binary_can_seed_remote {
        "the current local herdr binary".to_string()
    } else {
        format!(
            "a manually supplied fork release for {}",
            platform.asset_key()
        )
    }
}

fn missing_fork_install_source(platform: &RemotePlatform) -> io::Error {
    let artifact = if platform.is_windows() {
        "a complete Windows fork ZIP including ConPTY"
    } else {
        "a fork executable for the remote platform"
    };
    io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "no suitable fork binary for {}; install Herdr on the remote host or set {REMOTE_BINARY_ENV_VAR} to {artifact}",
            platform.asset_key()
        ),
    )
}

fn resolve_install_source(
    platform: &RemotePlatform,
    override_binary: Option<PathBuf>,
) -> io::Result<InstallSource> {
    packages::resolve_install_source(platform, override_binary)
}

fn local_binary_can_seed_remote(platform: &RemotePlatform) -> bool {
    if platform.is_windows() || *platform != RemotePlatform::local() {
        return false;
    }

    std::env::current_exe()
        .map(|path| !crate::update::is_package_manager_managed_exe_path(&path))
        .unwrap_or(false)
}

fn windows_package_identity(custom: bool, sha256: &str) -> String {
    if custom {
        format!("{}-custom.{sha256}", current_version())
    } else {
        current_version()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RemoteServerStatus {
    Running {
        version: Option<String>,
        endpoint_protocol_generation: Option<u32>,
        surface_interest: bool,
        health_check: bool,
        live_handoff: bool,
        live_handoff_preflight_v1: bool,
        live_handoff_mixed_v1: bool,
        live_handoff_readiness: LiveHandoffReadiness,
        detached_server_daemon: bool,
    },
    NotRunning,
}

impl RemoteServerStatus {
    fn with_endpoint_negotiation(
        mut self,
        negotiation: &crate::client::endpoint::EndpointNegotiation,
    ) -> Self {
        if let Self::Running {
            surface_interest,
            health_check,
            ..
        } = &mut self
        {
            *surface_interest = negotiation.supports_surface_interest();
            *health_check = negotiation.supports_health_check();
        }
        self
    }
}

fn ensure_remote_server_ready(
    ssh: &RemoteSsh,
    remote_herdr: &RemoteHerdr,
    stop_after_install_approved: bool,
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> io::Result<()> {
    let status = remote_server_status(ssh, remote_herdr, require_surface_interest)?;
    let RemoteServerStatus::Running {
        version,
        endpoint_protocol_generation,
        surface_interest,
        health_check,
        live_handoff,
        live_handoff_preflight_v1,
        live_handoff_mixed_v1,
        live_handoff_readiness,
        detached_server_daemon,
    } = status
    else {
        return Ok(());
    };

    let Some(reason) = remote_server_restart_reason(
        endpoint_protocol_generation,
        detached_server_daemon,
        require_surface_interest,
        surface_interest,
        health_check,
    ) else {
        return Ok(());
    };

    if live_handoff_enabled {
        let handoff = RemoteLiveHandoffCapabilities {
            live_handoff,
            live_handoff_preflight_v1,
            live_handoff_mixed_v1,
            readiness: &live_handoff_readiness,
        };
        if let Some(unavailable) = remote_live_handoff_unavailable(&handoff) {
            return Err(io::Error::other(format!(
                "cannot live-hand off the remote herdr server on {}: {}; the running server was left untouched and was not stopped",
                ssh.target(),
                unavailable.describe()
            )));
        }
        // The checked remote CLI method revalidates the same session before
        // disconnecting clients. A rejection or failure never falls back to stop.
        return match live_handoff_remote_server(ssh, remote_herdr) {
            Ok(()) => Ok(()),
            Err(err) => Err(io::Error::new(
                err.kind(),
                format!(
                    "remote live handoff failed on {}: {err}; no stop request was sent afterward. Check `herdr --remote {} status` before retrying",
                    ssh.target(),
                    ssh.target()
                ),
            )),
        };
    }

    if stop_after_install_approved {
        stop_remote_server(ssh, remote_herdr)?;
        return Ok(());
    }

    if confirm_remote_server_stop(&ssh.destination(), version.as_deref(), reason)? {
        stop_remote_server(ssh, remote_herdr)?;
    }
    Ok(())
}

fn handoff_unavailable_install_error(
    target: &str,
    unavailable: &RemoteHandoffUnavailable,
) -> String {
    format!(
        "remote herdr server on {target} cannot be live-handed off: {}; the running server was left untouched and was not stopped. Run without --handoff to approve a normal restart",
        unavailable.describe()
    )
}

fn confirm_remote_install_with_running_server(
    ssh: &RemoteSsh,
    remote_herdr: &RemoteHerdr,
    live_handoff_enabled: bool,
    require_surface_interest: bool,
) -> io::Result<bool> {
    let target = ssh.destination();
    let status = match remote_server_status(ssh, remote_herdr, require_surface_interest) {
        Ok(status) => status,
        Err(err) => {
            // A failed SSH transport, host-key or authentication check cannot be
            // fixed by installing, so do not offer an install after it.
            if is_ssh_connection_failure(&err) {
                return Err(io::Error::new(
                    err.kind(),
                    format!("cannot install on {target}: {err}"),
                ));
            }
            if live_handoff_enabled {
                return Err(io::Error::new(
                    err.kind(),
                    format!(
                        "could not verify remote live handoff readiness on {target} before installing: {err}; the running server was left untouched and was not stopped"
                    ),
                ));
            }
            if !io::stdin().is_terminal() {
                return Err(io::Error::other(format!(
                    "could not inspect the running remote herdr server on {target} before installing: {err}; run from an interactive terminal to approve updating the remote binary"
                )));
            }
            eprintln!(
                "could not inspect the running remote herdr server on {target} before installing: {err}"
            );
            eprint!("continue installing the remote herdr binary? [y/N] ");
            io::stderr().flush()?;

            let mut answer = String::new();
            io::stdin().read_line(&mut answer)?;
            let answer = answer.trim().to_ascii_lowercase();
            if answer != "y" && answer != "yes" {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "remote herdr install cancelled",
                ));
            }
            return Ok(false);
        }
    };
    let RemoteServerStatus::Running {
        version,
        endpoint_protocol_generation,
        surface_interest,
        health_check,
        live_handoff,
        live_handoff_preflight_v1,
        live_handoff_mixed_v1,
        live_handoff_readiness,
        detached_server_daemon,
    } = &status
    else {
        return Ok(false);
    };
    let handoff = RemoteLiveHandoffCapabilities {
        live_handoff: *live_handoff,
        live_handoff_preflight_v1: *live_handoff_preflight_v1,
        live_handoff_mixed_v1: *live_handoff_mixed_v1,
        readiness: live_handoff_readiness,
    };
    let plan = remote_install_running_server_plan(
        *endpoint_protocol_generation,
        *detached_server_daemon,
        *surface_interest,
        *health_check,
        &handoff,
        live_handoff_enabled,
        require_surface_interest,
    );

    match plan {
        RemoteInstallRunningServerPlan::KeepRunning => {
            if io::stdin().is_terminal() {
                eprintln!("remote herdr server on {target} is already compatible:");
                eprintln!("  server: v{}", version_label(version.as_deref()));
                eprintln!(
                    "Herdr will install {} without stopping the running remote server.",
                    current_version()
                );
            }
            return Ok(false);
        }
        RemoteInstallRunningServerPlan::HandoffUnavailable(unavailable) => {
            return Err(io::Error::other(handoff_unavailable_install_error(
                &target,
                &unavailable,
            )));
        }
        RemoteInstallRunningServerPlan::LiveHandoff => {
            if io::stdin().is_terminal() {
                eprintln!("remote herdr server on {target} is currently running:");
                eprintln!("  server: v{}", version_label(version.as_deref()));
                eprintln!("Herdr will install {} and hand off live pane processes to the prepared server.", current_version());
            }
            return Ok(false);
        }
        RemoteInstallRunningServerPlan::StopRequired(_) => {
            if !io::stdin().is_terminal() {
                return Err(io::Error::other(format!(
                    "remote herdr server on {target} is running v{}; run from an interactive terminal to approve stopping it for the update",
                    version_label(version.as_deref())
                )));
            }
        }
    }

    eprintln!("remote herdr server on {target} is currently running:");
    eprintln!("  server: v{}", version_label(version.as_deref()));
    eprintln!(
        "To complete the remote update, Herdr must stop the running remote server after installing."
    );
    eprintln!("This stops active remote pane processes, including shells, agents, dev servers, and tests.");
    eprintln!();
    eprint!(
        "Install {} and stop the remote server now? [y/N] ",
        current_version()
    );
    io::stderr().flush()?;

    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let answer = answer.trim().to_ascii_lowercase();
    if answer != "y" && answer != "yes" {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote herdr install cancelled",
        ));
    }

    Ok(true)
}

fn remote_server_status(
    ssh: &RemoteSsh,
    remote_herdr: &RemoteHerdr,
    require_surface_interest: bool,
) -> io::Result<RemoteServerStatus> {
    let command = remote_herdr
        .executable
        .session_command(&ssh.session_name, &["status", "server", "--json"]);
    let output = ssh.shell_output(&remote_herdr.platform, &command)?;
    if !output.status.success() {
        return Err(ssh_command_failed("remote server status failed", &output));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let status = parse_remote_server_status_json(stdout.trim())?;
    if require_surface_interest
        && matches!(
            status,
            RemoteServerStatus::Running {
                endpoint_protocol_generation: Some(
                    crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION
                ),
                surface_interest: true,
                health_check: true,
                ..
            }
        )
    {
        // Older status helpers omit newer capabilities. Ask the live endpoint rather than
        // assuming that the installed binary and the running daemon support the same features.
        let negotiation = probe_remote_endpoint(ssh, remote_herdr)?;
        return Ok(status.with_endpoint_negotiation(&negotiation));
    }
    Ok(status)
}

fn probe_remote_endpoint(
    ssh: &RemoteSsh,
    remote_herdr: &RemoteHerdr,
) -> io::Result<crate::client::endpoint::EndpointNegotiation> {
    // Select once, before attempting either handshake. Inspect the exact helper
    // here because pre-install inspection may use a different binary.
    let inline = if ssh.single.is_some() {
        remote_client_status(ssh, remote_herdr)
            .map_err(endpoint_probe_error)?
            .ok_or_else(|| endpoint_probe_error("missing client status"))?
            .remote_endpoint_probe_v1
    } else {
        false
    };
    if inline {
        // Keep the authenticated child available for the first interactive bridge.
        // A failed live probe must also stop the pre-install path, not invite an
        // install or silently retry through a second SSH process.
        let command = remote_herdr.executable.session_command(
            &ssh.session_name,
            &["remote-client-bridge", super::host::PROBE_OPTION],
        );
        let output = ssh
            .shell_output(&remote_herdr.platform, &command)
            .map_err(endpoint_probe_error)?;
        if !output.status.success() {
            return Err(endpoint_probe_error(format_args!(
                "remote helper unavailable or handshake rejected ({})",
                output.status
            )));
        }
        let probe: super::host::EndpointProbe = serde_json::from_slice(&output.stdout)
            .map_err(|_| endpoint_probe_error("invalid probe response"))?;
        if probe.generation != crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION
            || probe.session != ssh.session_name
        {
            return Err(endpoint_probe_error("generation or session mismatch"));
        }
        return Ok(crate::client::endpoint::EndpointNegotiation::new(
            probe.methods,
            probe.capabilities,
        ));
    }
    let path = local_forward_socket_path(ssh.target(), &ssh.session_name);
    let bridge = SshStdioBridge::start(
        ssh.target.clone(),
        remote_herdr.clone(),
        path.clone(),
        ssh.session_name.clone(),
        ssh.options(),
        ssh.identity(),
        true,
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut stream = crate::ipc::connect_local_stream(&path)?;
    // Use the saved client's noninteractive path. This metadata-only attachment never
    // acquires a surface or sends pane input.
    match crate::client::probe_endpoint_negotiation(&mut stream) {
        Ok(negotiation) => Ok(negotiation),
        Err(probe_error) => Err(bridge.reported_failure().unwrap_or(probe_error)),
    }
}

fn endpoint_probe_error(detail: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::ConnectionAborted,
        format!("remote live endpoint probe failed: {detail}"),
    )
}

#[derive(Debug, Deserialize)]
struct RemoteClientStatusJson {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    protocol: Option<u32>,
    #[serde(default)]
    endpoint_protocol_generation: Option<u32>,
    #[serde(default)]
    endpoint_capabilities: Vec<String>,
    #[serde(default)]
    remote_host_bridge: bool,
    #[serde(default)]
    remote_bridge_idle_timeout: bool,
    #[serde(default)]
    remote_endpoint_probe_v1: bool,
}

impl RemoteClientStatusJson {
    fn supports_endpoint_requirement(
        &self,
        platform: &RemotePlatform,
        require_surface_interest: bool,
    ) -> bool {
        self.endpoint_protocol_generation
            == Some(crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION)
            && (!platform.is_windows() || self.remote_host_bridge)
            && (!require_surface_interest
                || [
                    crate::protocol::endpoint::SURFACE_INTEREST_CAPABILITY,
                    crate::protocol::endpoint::PRESENTATION_EFFECTS_FENCE_CAPABILITY,
                    crate::protocol::endpoint::HEALTH_CHECK_CAPABILITY,
                ]
                .iter()
                .all(|required| {
                    self.endpoint_capabilities
                        .iter()
                        .any(|capability| capability == required)
                }))
    }
}

#[derive(Debug, Deserialize)]
struct RemoteServerStatusJson {
    running: bool,
    version: Option<String>,
    capabilities: Option<RemoteServerCapabilitiesJson>,
    #[serde(default, deserialize_with = "deserialize_optional_handoff_readiness")]
    live_handoff_readiness: Option<LiveHandoffReadiness>,
}

#[derive(Debug, Deserialize)]
struct RemoteServerCapabilitiesJson {
    live_handoff: bool,
    #[serde(default)]
    live_handoff_preflight_v1: bool,
    #[serde(default)]
    live_handoff_mixed_v1: bool,
    #[serde(default)]
    detached_server_daemon: bool,
    #[serde(default)]
    endpoint_protocol_generation: Option<u32>,
    #[serde(default)]
    surface_interest: bool,
    #[serde(default)]
    health_check: bool,
}

fn deserialize_optional_handoff_readiness<'de, D>(
    deserializer: D,
) -> Result<Option<LiveHandoffReadiness>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    Ok(Some(parse_handoff_readiness_value(&value)))
}

fn parse_client_status_json(status: &str) -> Option<RemoteClientStatusJson> {
    status
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<RemoteClientStatusJson>(line).ok())
        .find(|status| {
            status.version.is_some()
                || status.protocol.is_some()
                || status.endpoint_protocol_generation.is_some()
                || !status.endpoint_capabilities.is_empty()
        })
}

fn parse_remote_server_status_json(status: &str) -> io::Result<RemoteServerStatus> {
    let parsed: RemoteServerStatusJson = serde_json::from_str(status).map_err(|err| {
        io::Error::other(format!(
            "could not parse remote server status JSON from `{status}`: {err}"
        ))
    })?;
    if !parsed.running {
        return Ok(RemoteServerStatus::NotRunning);
    }

    let capabilities = parsed.capabilities;

    Ok(RemoteServerStatus::Running {
        version: parsed.version,
        endpoint_protocol_generation: capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.endpoint_protocol_generation),
        surface_interest: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.surface_interest),
        health_check: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.health_check),
        live_handoff: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.live_handoff),
        live_handoff_preflight_v1: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.live_handoff_preflight_v1),
        live_handoff_mixed_v1: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.live_handoff_mixed_v1),
        live_handoff_readiness: parsed.live_handoff_readiness.unwrap_or_default(),
        detached_server_daemon: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.detached_server_daemon),
    })
}

fn confirm_remote_server_stop(
    target: &str,
    version: Option<&str>,
    reason: RemoteServerRestartReason,
) -> io::Result<bool> {
    let required_upgrade = matches!(
        reason,
        RemoteServerRestartReason::EndpointProtocol
            | RemoteServerRestartReason::SurfaceInterest
            | RemoteServerRestartReason::HealthCheck
    );
    if !io::stdin().is_terminal() {
        if required_upgrade {
            return Err(io::Error::other(format!(
                "remote herdr server on {target} needs one final update before this client can attach; run from an interactive terminal to approve updating it"
            )));
        }

        eprintln!(
            "remote herdr server on {target} is still running v{}; it will use {} after it restarts.",
            version_label(version),
            current_version()
        );
        return Ok(false);
    }

    eprintln!("remote herdr server on {target} is currently running:");
    eprintln!("  server: v{}", version_label(version));
    eprintln!("  prepared binary: {}", current_version());
    eprintln!();

    match reason {
        RemoteServerRestartReason::EndpointProtocol => {
            eprintln!(
                "the remote server predates Herdr's stable endpoint protocol and must update before this client can attach."
            );
        }
        RemoteServerRestartReason::SurfaceInterest => {
            eprintln!(
                "the remote server must restart before it can join saved SSH endpoint federation."
            );
        }
        RemoteServerRestartReason::HealthCheck => {
            eprintln!("the remote server must restart to enable saved SSH endpoint health checks.");
        }
        RemoteServerRestartReason::DaemonDetach => {
            eprintln!(
                "the remote server was started by a herdr build that may not survive SSH connection loss. restart it so network drops disconnect only this client."
            );
        }
    }

    eprintln!("This stops active remote pane processes, including shells, agents, dev servers, and tests.");
    let prompt = if required_upgrade {
        "stop and update the remote server, then continue attaching? [y/N] "
    } else {
        "restart the remote server now? [y/N] "
    };
    eprint!("{prompt}");
    io::stderr().flush()?;

    if read_remote_confirmation(&mut io::stdin().lock(), false)? {
        return Ok(true);
    }
    if required_upgrade {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote herdr server stop cancelled",
        ));
    }

    Ok(false)
}

fn live_handoff_remote_server(ssh: &RemoteSsh, remote_herdr: &RemoteHerdr) -> io::Result<()> {
    let status = remote_client_status(ssh, remote_herdr)?.ok_or_else(|| {
        io::Error::other("could not inspect the prepared remote herdr binary before live handoff")
    })?;
    let protocol = status.protocol.ok_or_else(|| {
        io::Error::other("prepared remote herdr did not report its private protocol")
    })?;
    let version = status
        .version
        .filter(|version| !version.is_empty())
        .ok_or_else(|| io::Error::other("prepared remote herdr did not report its version"))?;
    let command =
        remote_herdr
            .executable
            .live_handoff_command(&ssh.session_name, protocol, &version);
    let output = ssh.shell_output(&remote_herdr.platform, &command)?;
    if !output.status.success() {
        return Err(ssh_command_failed(
            "remote server live handoff failed",
            &output,
        ));
    }

    eprintln!(
        "handed off the remote herdr server on {}; reconnecting to the prepared server.",
        ssh.target()
    );
    Ok(())
}

fn stop_remote_server(ssh: &RemoteSsh, remote_herdr: &RemoteHerdr) -> io::Result<()> {
    let command = remote_herdr
        .executable
        .session_command(&ssh.session_name, &["server", "stop"]);
    let output = ssh.shell_output(&remote_herdr.platform, &command)?;
    if !output.status.success() {
        return Err(ssh_command_failed("remote server stop failed", &output));
    }

    wait_for_remote_server_shutdown(ssh, remote_herdr)?;
    eprintln!(
        "stopped the remote herdr server on {}; it will restart when the remote client bridge attaches.",
        ssh.target()
    );
    Ok(())
}

fn wait_for_remote_server_shutdown(ssh: &RemoteSsh, remote_herdr: &RemoteHerdr) -> io::Result<()> {
    let deadline = Instant::now() + REMOTE_SERVER_SHUTDOWN_CONFIRM_TIMEOUT;
    loop {
        if remote_server_status(ssh, remote_herdr, false)? == RemoteServerStatus::NotRunning {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "shutdown was requested, but the old remote herdr server on {target} is still responding after {} seconds",
                    REMOTE_SERVER_SHUTDOWN_CONFIRM_TIMEOUT.as_secs(),
                    target = ssh.target()
                ),
            ));
        }
        thread::sleep(REMOTE_SERVER_SHUTDOWN_POLL_INTERVAL);
    }
}

fn version_label(version: Option<&str>) -> &str {
    version.unwrap_or("unknown")
}

fn warn_if_remote_bin_not_on_path(ssh: &RemoteSsh) -> io::Result<()> {
    let output = ssh.posix_user_shell_output("command -v herdr")?;
    if output.status.code() == Some(255) {
        return Err(ssh_command_failed("remote SSH connection failed", &output));
    }
    if output.status.success()
        && remote_shell_resolves_managed_install(&String::from_utf8_lossy(&output.stdout))
    {
        return Ok(());
    }

    eprintln!(
        "herdr: installed remote binary under HERDR_HOME/packages/installed; the native `herdr` PATH was not changed"
    );
    Ok(())
}

fn remote_shell_resolves_managed_install(stdout: &str) -> bool {
    stdout
        .lines()
        .next()
        .map(str::trim)
        .is_some_and(|path| path.contains("/packages/installed/") && path.ends_with("/herdr"))
}

#[cfg(test)]
fn preview_assets_for_build<'a>(
    manifest: &'a RemotePreviewManifest,
    build_id: &str,
) -> io::Result<(u32, &'a BTreeMap<String, RemoteAssetRef>)> {
    if manifest.build_id == build_id {
        return Ok((manifest.protocol, &manifest.assets));
    }
    let build = manifest.builds.get(build_id).ok_or_else(|| {
        io::Error::other(format!(
            "preview manifest no longer includes build {build_id}; run `herdr update` locally or set {REMOTE_BINARY_ENV_VAR}=target/release/herdr"
        ))
    })?;
    Ok((build.protocol, &build.assets))
}

fn private_download_dir(asset_key: &str) -> io::Result<PathBuf> {
    let base = crate::platform::remote_private_temp_base();
    fs::create_dir_all(&base)?;
    for attempt in 0..100 {
        let dir = base.join(format!(
            "herdr-remote-{}-{}-{attempt}",
            std::process::id(),
            asset_key
        ));
        match crate::platform::create_remote_private_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to create private herdr remote download directory",
    ))
}

fn read_remote_confirmation(reader: &mut impl io::BufRead, default: bool) -> io::Result<bool> {
    let mut answer = String::new();
    if reader.read_line(&mut answer)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote setup cancelled",
        ));
    }
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Ok(true),
        "n" | "no" => Ok(false),
        "" => Ok(default),
        _ => Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote setup cancelled: expected yes or no",
        )),
    }
}

fn confirm_remote_install(
    ssh: &RemoteSsh,
    target: &str,
    remote_herdr: &RemoteHerdr,
    source_description: &str,
) -> io::Result<()> {
    if !io::stdin().is_terminal() {
        return Err(io::Error::other(format!(
            "matching remote herdr {} is not installed at {}; run from an interactive terminal to approve installation",
            current_version(),
            remote_herdr.executable.display()
        )));
    }

    eprintln!(
        "matching herdr {} is not installed on {target} for {}.",
        current_version(),
        remote_herdr.platform.asset_key()
    );
    if !remote_herdr.platform.is_windows() {
        let preview = ssh.sh_output(&format!(
            "root=${{HERDR_HOME:-$HOME/.herdr}}; case \"$root\" in /*) ;; *) root=\"$HOME/.herdr\" ;; esac; dest=\"$root/packages/installed/{}/herdr\"; printf '%s\\0%s\\0%s\\0%s\\0' \"$(hostname)\" \"$(id -un)\" \"$dest\" {}",
            current_version(),
            shell_quote(&current_version())
        ))?;
        if !preview.status.success() {
            return Err(ssh_command_failed(
                "remote install preview failed",
                &preview,
            ));
        }
        let preview_text = String::from_utf8_lossy(&preview.stdout);
        let mut fields = preview_text.split('\0');
        let host = fields.next().unwrap_or("unknown");
        let user = fields.next().unwrap_or("unknown");
        let path = fields.next().unwrap_or("unknown");
        let version = fields.next().unwrap_or("unknown");
        if host.is_empty()
            || user.is_empty()
            || !path.starts_with('/')
            || version != current_version()
            || !path.ends_with(&format!("/packages/installed/{version}/herdr"))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "remote install preview did not return an exact host, user, path, and version",
            ));
        }
        eprintln!(
            "target identity: host={} user={} path={} version={}",
            host, user, path, version
        );
    }
    eprint!(
        "Install {} to {}? [Y/n] ",
        source_description,
        remote_herdr.executable.display()
    );
    io::stderr().flush()?;

    if !read_remote_confirmation(&mut io::stdin().lock(), true)? {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote herdr installation cancelled",
        ));
    }

    Ok(())
}

fn posix_remote_api_discovery_script(platform: &RemotePlatform, session: &str) -> String {
    format!(
        r#"set +f
candidates=$(
command -v herdr
{discovery}
)
IFS='
'
for candidate in $candidates; do
    case "$candidate" in
        */mise/shims/herdr) continue ;;
        /*) ;;
        *) continue ;;
    esac
    [ -x "$candidate" ] || continue
    if capability=$("$candidate" --session {session} remote-api-bridge --check </dev/null 2>/dev/null) && [ "$capability" = herdr-api-bridge-v1 ]; then
        printf '%s\n' "$candidate"
        exit 0
    fi
done
printf '%s\n' 'remote Herdr does not support machine API forwarding; update Herdr on this machine' >&2
exit 2"#,
        discovery = known_remote_binary_candidate_script(platform),
        session = shell_quote(session),
    )
}

pub(super) const STALE_API_METADATA: &str = "herdr-machine-metadata-stale-v1";

pub(super) fn cached_remote_api_command(
    metadata: &crate::client::endpoint::SshMachineMetadata,
    session: &str,
) -> String {
    if metadata.os == "windows" {
        let path = crate::platform::quote_powershell_arg(&metadata.executable);
        let session_arg = crate::platform::quote_powershell_arg(session);
        let probe = format!(
            "$capability = & {path} --session {session_arg} remote-api-bridge --check 2>$null; if ($LASTEXITCODE -ne 0 -or $capability -ne 'herdr-api-bridge-v1') {{ [Console]::Error.WriteLine('{STALE_API_METADATA}'); exit 78 }}; "
        );
        return windows_powershell_script_command(&format!(
            "{probe}{}",
            windows_powershell_streaming_application_script(
                &metadata.executable,
                &["--session", session, "remote-api-bridge"]
            ),
        ));
    }
    let path = shell_quote(&metadata.executable);
    let session = shell_quote(session);
    let script = format!(
        "if capability=$({path} --session {session} remote-api-bridge --check </dev/null 2>/dev/null) && [ \"$capability\" = herdr-api-bridge-v1 ]; then\n{}\nelse\n    printf '%s\\n' '{STALE_API_METADATA}' >&2\n    exit 78\nfi",
        posix_remote_output_command(&format!(
            "exec {path} --session {session} remote-api-bridge <&3"
        )),
    );
    posix_base64_command(&script)
}

pub(super) fn remote_api_bridge_command(
    remote_herdr: &RemoteHerdr,
    session_name: &str,
    check: bool,
) -> String {
    let mut args = vec!["--session", session_name, "remote-api-bridge"];
    if check {
        args.push("--check");
    }
    match &remote_herdr.executable {
        RemoteExecutable::PosixShellPath(_) => {
            posix_remote_output_command(&format!("exec {}", remote_herdr.executable.command(&args)))
        }
        RemoteExecutable::WindowsPath(path) => {
            windows_powershell_streaming_application_command(path, &args)
        }
    }
}
fn reattach_command(
    program: &str,
    target: &str,
    session_name: &str,
    keybindings: RemoteKeybindings,
    live_handoff: bool,
    identity: Option<&Path>,
) -> String {
    let program = crate::platform::remote_reattach_program(program);
    let target = crate::platform::remote_reattach_argument(target);
    let mut command = format!("{program} --remote {target}");
    if let Some(identity) = identity {
        command.push_str(" -i ");
        command.push_str(&crate::platform::remote_reattach_argument(
            &identity.to_string_lossy(),
        ));
    }
    if keybindings != RemoteKeybindings::Local {
        command.push_str(" --remote-keybindings ");
        command.push_str(keybindings.as_str());
    }
    if live_handoff {
        command.push_str(" --handoff");
    }
    if session_name != crate::session::DEFAULT_SESSION_NAME {
        command.push_str(" --session ");
        command.push_str(&crate::platform::remote_reattach_argument(session_name));
    }
    command
}

fn command_failed(context: &str, output: &Output) -> io::Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        io::Error::other(format!("{context}: {}", output.status))
    } else {
        io::Error::other(format!("{context}: {stderr}"))
    }
}

/// OpenSSH exits 255 for its own connection/authentication failures, before or
/// instead of running the remote command. Keep that distinct from a remote
/// command's ordinary exit code so a transport failure is never read as
/// "program missing" and never triggers an install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SshFailureClass {
    HostKey,
    Authentication,
    Network,
    Transport,
}

impl SshFailureClass {
    fn label(self) -> &'static str {
        match self {
            Self::HostKey => "host key",
            Self::Authentication => "authentication",
            Self::Network => "network",
            Self::Transport => "SSH transport",
        }
    }

    fn error_kind(self) -> io::ErrorKind {
        match self {
            Self::HostKey | Self::Authentication => io::ErrorKind::PermissionDenied,
            Self::Network | Self::Transport => io::ErrorKind::ConnectionAborted,
        }
    }
}

fn classify_ssh_stderr(stderr: &str) -> SshFailureClass {
    let stderr = stderr.to_ascii_lowercase();
    if [
        "host key verification failed",
        "remote host identification has changed",
        "no matching host key",
        "host key for",
    ]
    .iter()
    .any(|needle| stderr.contains(needle))
    {
        return SshFailureClass::HostKey;
    }
    if [
        "permission denied",
        "no supported authentication methods",
        "signing failed",
        "too many authentication failures",
        "authentication failed",
    ]
    .iter()
    .any(|needle| stderr.contains(needle))
    {
        return SshFailureClass::Authentication;
    }
    if [
        "could not resolve hostname",
        "temporary failure in name resolution",
        "name or service not known",
        "connection refused",
        "connection timed out",
        "operation timed out",
        "no route to host",
        "network is unreachable",
        "connection reset",
        "broken pipe",
        "kex_exchange_identification",
        "ssh_exchange_identification",
        "connection closed by",
    ]
    .iter()
    .any(|needle| stderr.contains(needle))
    {
        return SshFailureClass::Network;
    }
    SshFailureClass::Transport
}

fn sanitized_ssh_stderr(stderr: &[u8]) -> String {
    // Keep one line: SSH diagnostics can mix banners, prompts and the real
    // failure. Collapsing whitespace preserves the reason without letting
    // remote text break the surrounding error or notice layout.
    String::from_utf8_lossy(stderr)
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn ssh_command_failed(context: &str, output: &Output) -> io::Error {
    if output.status.code() != Some(255) {
        return command_failed(context, output);
    }
    let stderr = sanitized_ssh_stderr(&output.stderr);
    let class = classify_ssh_stderr(&stderr);
    let detail = if stderr.is_empty() {
        "no SSH diagnostic output".to_string()
    } else {
        stderr
    };
    io::Error::new(
        class.error_kind(),
        format!(
            "{context} ({} failure, SSH exit 255): {detail}",
            class.label()
        ),
    )
}

fn is_ssh_connection_failure(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ConnectionAborted
    )
}

pub(super) struct SshStdioBridge {
    local_socket: PathBuf,
    socket_identity: crate::ipc::SocketFileIdentity,
    should_stop: Arc<AtomicBool>,
    failure_rx: mpsc::Receiver<io::Error>,
    thread: Option<JoinHandle<()>>,
}

impl SshStdioBridge {
    pub(super) fn start(
        target: String,
        remote_herdr: RemoteHerdr,
        local_socket: PathBuf,
        session_name: String,
        ssh_options: Option<&ManagedSshOptions>,
        identity: Option<&Path>,
        noninteractive: bool,
        should_stop: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        Self::start_command(
            target,
            if noninteractive && remote_herdr.bridge_idle_timeout {
                remote_herdr
                    .executable
                    .bridge_command_with_idle_timeout(&session_name, true)
            } else {
                remote_herdr.executable.bridge_command(&session_name)
            },
            local_socket,
            ssh_options,
            identity,
            noninteractive,
            should_stop,
        )
    }

    pub(super) fn start_command(
        target: String,
        remote_command: String,
        local_socket: PathBuf,
        ssh_options: Option<&ManagedSshOptions>,
        identity: Option<&Path>,
        noninteractive: bool,
        should_stop: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        Self::start_with_session(
            target,
            remote_command,
            local_socket,
            ssh_options,
            identity,
            noninteractive,
            should_stop,
            None,
        )
    }

    fn start_with_session(
        target: String,
        remote_command: String,
        local_socket: PathBuf,
        ssh_options: Option<&ManagedSshOptions>,
        identity: Option<&Path>,
        noninteractive: bool,
        should_stop: Arc<AtomicBool>,
        mut first_session: Option<single_ssh::Session>,
    ) -> io::Result<Self> {
        let single_mode = first_session.is_some();
        crate::ipc::prepare_socket_path(&local_socket, |path| {
            format!("remote bridge is already listening at {}", path.display())
        })?;
        let listener = crate::ipc::bind_private_local_listener(&local_socket)?;
        let socket_identity = crate::ipc::socket_file_identity(&local_socket)?;
        if let Err(err) =
            crate::ipc::restrict_socket_permissions(&local_socket, BRIDGE_SOCKET_PERMISSION_MODE)
        {
            let _ = crate::ipc::remove_socket_file_if_owned(&local_socket, &socket_identity);
            return Err(err);
        }
        // Keep the accepted pipe nonblocking from the start. The client may
        // already have queued its handshake by the time SSH setup finishes.
        if let Err(err) = listener.set_nonblocking(ListenerNonblockingMode::Both) {
            let _ = crate::ipc::remove_socket_file_if_owned(&local_socket, &socket_identity);
            return Err(err);
        }

        let thread_stop = Arc::clone(&should_stop);
        let thread_ssh_options = ssh_options.cloned();
        let thread_identity = identity.map(Path::to_path_buf);
        let (failure_tx, failure_rx) = mpsc::sync_channel(1);
        let thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok(stream) => {
                        let result = if let Some(session) = first_session.take() {
                            session
                                .into_bridge(&remote_command)
                                .and_then(|child| bridge_owned_child(stream, child, &thread_stop))
                        } else {
                            if single_mode {
                                eprintln!("herdr: opening a new SSH connection after disconnect; authentication may be required again");
                            }
                            bridge_connection(
                                stream,
                                &target,
                                &remote_command,
                                thread_ssh_options.as_ref(),
                                thread_identity.as_deref(),
                                noninteractive,
                                &thread_stop,
                            )
                        };
                        if let Err(err) = result {
                            let _ =
                                failure_tx.try_send(io::Error::new(err.kind(), err.to_string()));
                            if noninteractive {
                                tracing::warn!(error = %err, "saved SSH endpoint bridge failed");
                            } else {
                                eprintln!("herdr: remote bridge failed: {err}");
                            }
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(BRIDGE_ACCEPT_POLL);
                    }
                    Err(err) => {
                        if noninteractive {
                            tracing::warn!(error = %err, "saved SSH endpoint listener failed");
                        } else {
                            eprintln!("herdr: remote bridge listener failed: {err}");
                        }
                        break;
                    }
                }
            }
        });

        Ok(Self {
            local_socket,
            socket_identity,
            should_stop,
            failure_rx,
            thread: Some(thread),
        })
    }

    pub(super) fn reported_failure(&self) -> Option<io::Error> {
        self.failure_rx
            .recv_timeout(BRIDGE_FAILURE_REPORT_TIMEOUT)
            .ok()
    }
}

impl Drop for SshStdioBridge {
    fn drop(&mut self) {
        self.should_stop.store(true, Ordering::Release);
        #[cfg(unix)]
        let _ = crate::ipc::remove_socket_file_if_owned(&self.local_socket, &self.socket_identity);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        #[cfg(windows)]
        let _ = crate::ipc::remove_socket_file_if_owned(&self.local_socket, &self.socket_identity);
    }
}

fn ssh_config_quote(path: &str) -> String {
    format!("\"{path}\"")
}

fn ssh_config_include_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '\\' {
        ssh_config_quote(&path.replace('\\', "/"))
    } else {
        ssh_config_quote(&path)
    }
}

/// Returns the `Include` value for the user's SSH config, or `None` when there
/// is nothing useful to include.
///
/// Git for Windows' OpenSSH (MSYS) does not resolve Windows drive-letter paths
/// inside `Include`, so an absolute `C:/.../.ssh/config` path is silently
/// ignored when herdr runs under Git Bash and host aliases stop resolving.
/// `~/.ssh/config` is expanded by both Windows OpenSSH (to the user profile)
/// and MSYS OpenSSH (through `HOME`), so each shell's `ssh` reads the same user
/// config it would read by default. A missing config is harmless because
/// OpenSSH ignores an `Include` that matches nothing.
#[cfg(windows)]
fn ssh_user_config_include(_path: Option<&Path>) -> Option<String> {
    Some(ssh_config_quote("~/.ssh/config"))
}

#[cfg(not(windows))]
fn ssh_user_config_include(path: Option<&Path>) -> Option<String> {
    path.filter(|path| path.is_file())
        .map(ssh_config_include_path)
}

/// Scope connection reuse to the selected identity. Two keys must never share
/// one authenticated OpenSSH master just because they name the same host.
fn ssh_control_namespace(identity: Option<&Path>) -> PathBuf {
    let mut namespace = crate::config::config_path().into_os_string();
    if let Some(identity) = identity {
        let identity = std::path::absolute(identity).unwrap_or_else(|_| identity.to_owned());
        namespace.push("\0");
        namespace.push(identity.as_os_str());
    }
    PathBuf::from(namespace)
}

/// Builds a temporary ssh config that includes the user's settings first, so
/// OpenSSH's first-value-wins behavior preserves explicit user keepalives.
fn write_managed_ssh_config(target: &str, identity: Option<&Path>) -> io::Result<ManagedSshConfig> {
    let paths = crate::platform::remote_ssh_config_paths();
    let control_path = if paths.multiplexing {
        Some(crate::platform::shared_ssh_control_path(
            &ssh_control_namespace(identity),
            target,
        )?)
    } else {
        None
    };

    let dir = crate::platform::create_remote_ssh_config_dir(SSH_CONTROL_SOCKET_NAME)?;
    let path = dir.join("config");
    let mut contents = String::new();
    if let Some(include) = ssh_user_config_include(paths.user_config.as_deref()) {
        contents.push_str(&format!("Include {include}\n"));
    }
    if let Some(system_config) = paths.system_config.filter(|path| path.is_file()) {
        contents.push_str(&format!(
            "Include {}\n",
            ssh_config_include_path(&system_config)
        ));
    }
    contents.push_str("Host *\n");
    contents.push_str("  ServerAliveInterval 15\n");
    contents.push_str("  ServerAliveCountMax 4\n");

    let write_result = (|| {
        let mut file = crate::platform::create_remote_ssh_config_file(&path)?;
        file.write_all(contents.as_bytes())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_dir_all(&dir);
        return Err(err);
    }
    Ok(ManagedSshConfig {
        options: ManagedSshOptions {
            config_path: path,
            control_path,
            _directory: Arc::new(ManagedSshConfigDirectory(dir)),
        },
    })
}

struct BridgeUploadStop {
    stopped: AtomicBool,
    wake: crate::platform::RemoteBridgeWake,
}

impl BridgeUploadStop {
    fn new() -> io::Result<Self> {
        Ok(Self {
            stopped: AtomicBool::new(false),
            wake: crate::platform::RemoteBridgeWake::new()?,
        })
    }

    fn cancel(&self) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            if let Err(error) = self.wake.cancel() {
                tracing::debug!(%error, "remote bridge read cancellation failed");
            }
        }
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

#[cfg(all(test, unix))]
pub(crate) fn bridge_upload_cancellation_for_test(
    stream: crate::ipc::LocalStream,
    mut writer: impl io::Write + Send + 'static,
) -> impl FnOnce() {
    stream.set_nonblocking(true).unwrap();
    let stop = Arc::new(BridgeUploadStop::new().unwrap());
    let worker_stop = Arc::clone(&stop);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        let closed = AtomicBool::new(false);
        let result = copy_local_stream_to_writer(
            stream,
            &mut writer,
            &worker_stop,
            &AtomicBool::new(false),
            &closed,
        );
        done_tx
            .send((result, closed.load(Ordering::Acquire)))
            .unwrap();
    });
    move || {
        stop.cancel();
        let (result, closed) = done_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.join().unwrap();
        result.unwrap();
        assert!(!closed, "upload cancellation must not report peer EOF");
    }
}

fn bridge_connection(
    stream: crate::ipc::LocalStream,
    target: &str,
    remote_command: &str,
    ssh_options: Option<&ManagedSshOptions>,
    identity: Option<&Path>,
    noninteractive: bool,
    bridge_stop: &Arc<AtomicBool>,
) -> io::Result<()> {
    let command = bridge_ssh_command(
        target,
        remote_command,
        ssh_options,
        identity,
        noninteractive,
    );
    bridge_child(stream, command, bridge_stop)
}

fn bridge_ssh_command(
    target: &str,
    remote_command: &str,
    ssh_options: Option<&ManagedSshOptions>,
    identity: Option<&Path>,
    noninteractive: bool,
) -> Command {
    let mut command = Command::new("ssh");
    command.env_remove(PORTS_SSH_IDENTITY_ENV_VAR);
    apply_managed_ssh_options(&mut command, ssh_options, noninteractive);
    if noninteractive {
        apply_noninteractive_ssh_options(&mut command);
    }
    apply_identity(&mut command, identity);
    apply_identity_control_isolation(&mut command, identity, ssh_options);
    command
        .arg("-T")
        .arg(target)
        .arg(remote_command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if noninteractive {
            Stdio::piped()
        } else {
            Stdio::inherit()
        });
    command
}

fn bridge_child(
    stream: crate::ipc::LocalStream,
    mut command: Command,
    bridge_stop: &Arc<AtomicBool>,
) -> io::Result<()> {
    let child =
        OwnedSshChild(command.spawn().map_err(|err| {
            io::Error::new(err.kind(), format!("failed to start ssh bridge: {err}"))
        })?);
    bridge_owned_child(stream, child, bridge_stop)
}

fn bridge_owned_child(
    stream: crate::ipc::LocalStream,
    mut child: OwnedSshChild,
    bridge_stop: &Arc<AtomicBool>,
) -> io::Result<()> {
    let upload_stop = Arc::new(BridgeUploadStop::new()?);
    let pipe_control = PipeControl::new(Arc::clone(bridge_stop));
    let stdin = child
        .0
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("ssh bridge stdin missing"))?;
    let stdout = child
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("ssh bridge stdout missing"))?;
    let mut child_stdin = CancellablePipe::new(
        crate::platform::ChildPipe::new_writer(stdin)?,
        &pipe_control,
    );
    let child_stdout = CancellablePipe::new(
        crate::platform::ChildPipe::new_reader(stdout)?,
        &pipe_control,
    );
    let stderr = child
        .0
        .stderr
        .take()
        .map(crate::platform::ChildPipe::new_reader)
        .transpose()?
        .map(|pipe| CancellablePipe::new(pipe, &pipe_control));
    let stream_to_child = stream.try_clone()?;
    let stderr_reader = stderr.map(|stderr| thread::spawn(move || capture_ssh_stderr(stderr)));
    let mut child_to_stream = stream;

    let connection_stop = Arc::new(AtomicBool::new(false));
    let client_closed = Arc::new(AtomicBool::new(false));
    let upload_cancel = Arc::clone(&upload_stop);
    let upload_bridge_stop = Arc::clone(bridge_stop);
    let upload_client_closed = Arc::clone(&client_closed);
    let upload = thread::spawn(move || {
        copy_local_stream_to_writer(
            stream_to_child,
            &mut child_stdin,
            &upload_cancel,
            &upload_bridge_stop,
            &upload_client_closed,
        )
    });
    let download_stop = Arc::clone(&connection_stop);
    let download_bridge_stop = Arc::clone(bridge_stop);
    let download_upload_stop = Arc::clone(&upload_stop);
    let download = thread::spawn(move || {
        let mut child_stdout = io::BufReader::new(child_stdout);
        let result = discard_remote_output_preamble(&mut child_stdout).and_then(|()| {
            copy_reader_to_local_stream(
                &mut child_stdout,
                &mut child_to_stream,
                &download_stop,
                &download_bridge_stop,
            )
        });
        download_upload_stop.cancel();
        result
    });

    let mut stopped_at = None;
    let (status_result, child_exited) = loop {
        match child.0.try_wait() {
            Ok(Some(status)) => {
                upload_stop.cancel();
                pipe_control.finish_reads();
                break (Ok(status), true);
            }
            Ok(None) => {}
            Err(err) => {
                connection_stop.store(true, Ordering::Release);
                upload_stop.cancel();
                let _ = child.0.kill();
                let _ = child.0.wait();
                break (Err(err), false);
            }
        }
        if bridge_stop.load(Ordering::Acquire) {
            connection_stop.store(true, Ordering::Release);
            upload_stop.cancel();
            let _ = child.0.kill();
            break (child.0.wait(), false);
        }
        if client_closed.load(Ordering::Acquire) || upload.is_finished() || download.is_finished() {
            upload_stop.cancel();
            let stopped_at = stopped_at.get_or_insert_with(Instant::now);
            if stopped_at.elapsed() >= Duration::from_millis(250) {
                connection_stop.store(true, Ordering::Release);
                let _ = child.0.kill();
                break (child.0.wait(), false);
            }
        }
        thread::sleep(BRIDGE_ACCEPT_POLL);
    };
    upload_stop.cancel();
    if !child_exited {
        connection_stop.store(true, Ordering::Release);
        pipe_control.stop();
    }
    let upload_result = upload
        .join()
        .map_err(|_| io::Error::other("remote bridge upload worker panicked"))?;
    let download_result = download
        .join()
        .map_err(|_| io::Error::other("remote bridge download worker panicked"))?;
    let stderr = match stderr_reader {
        Some(reader) => reader
            .join()
            .map_err(|_| io::Error::other("SSH stderr reader panicked"))??,
        None => Vec::new(),
    };
    let status = status_result?;

    let stopping = bridge_stop.load(Ordering::Acquire);
    let client_closed = client_closed.load(Ordering::Acquire);
    if child_exited && !status.success() && !stopping && !client_closed {
        return Err(ssh_bridge_exit_error(status, &stderr));
    }
    if !stopping && !client_closed {
        upload_result.map_err(|err| {
            io::Error::new(err.kind(), format!("remote bridge upload failed: {err}"))
        })?;
        download_result.map_err(|err| {
            io::Error::new(err.kind(), format!("remote bridge download failed: {err}"))
        })?;
    }

    if status.success() || stopping || client_closed {
        Ok(())
    } else {
        Err(ssh_bridge_exit_error(status, &stderr))
    }
}

fn ssh_bridge_exit_error(status: std::process::ExitStatus, stderr: &[u8]) -> io::Error {
    let stderr = sanitized_ssh_stderr(stderr);
    if status.code() == Some(255) {
        let class = classify_ssh_stderr(&stderr);
        let detail = if stderr.is_empty() {
            "no SSH diagnostic output".to_string()
        } else {
            stderr
        };
        return io::Error::new(
            class.error_kind(),
            format!(
                "remote SSH connection failed ({} failure, SSH exit 255): {detail}",
                class.label()
            ),
        );
    }
    let message = if stderr.is_empty() {
        format!("ssh bridge exited with {status}")
    } else {
        format!("remote SSH connection failed: {stderr}")
    };
    io::Error::new(io::ErrorKind::ConnectionAborted, message)
}

fn capture_ssh_stderr(mut stderr: impl io::Read) -> io::Result<Vec<u8>> {
    let mut captured = Vec::new();
    let mut buffer = [0_u8; 4 * 1024];
    loop {
        let read = stderr.read(&mut buffer)?;
        if read == 0 {
            return Ok(captured);
        }
        let remaining = NONINTERACTIVE_SSH_STDERR_LIMIT.saturating_sub(captured.len());
        captured.extend_from_slice(&buffer[..read.min(remaining)]);
    }
}

fn discard_remote_output_preamble(reader: &mut impl io::BufRead) -> io::Result<()> {
    let marker = REMOTE_OUTPUT_READY_MARKER.as_bytes();
    let mut matched = 0;
    let mut matching = true;
    loop {
        let (consumed, ready) = {
            let buffer = reader.fill_buf()?;
            if buffer.is_empty() {
                if matching && matched == marker.len() {
                    return Ok(());
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "remote command exited before producing its output marker",
                ));
            }

            let mut consumed = 0;
            let mut ready = false;
            for &byte in buffer {
                consumed += 1;
                if byte == b'\n' {
                    if matching && matched == marker.len() {
                        ready = true;
                        break;
                    }
                    matched = 0;
                    matching = true;
                } else if matching && matched < marker.len() && byte == marker[matched] {
                    matched += 1;
                } else if matching && (matched != marker.len() || byte != b'\r') {
                    matching = false;
                }
            }
            (consumed, ready)
        };
        reader.consume(consumed);
        if ready {
            return Ok(());
        }
    }
}

fn copy_reader_to_local_stream<R: io::Read>(
    reader: &mut R,
    stream: &mut crate::ipc::LocalStream,
    connection_stop: &AtomicBool,
    bridge_stop: &AtomicBool,
) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0;

    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        let mut written = 0;
        while written < read {
            if connection_stop.load(Ordering::Acquire) || bridge_stop.load(Ordering::Acquire) {
                return Ok(total);
            }
            // Match the endpoint writer: larger nonblocking Windows writes can make
            // no progress when a client polls its 512-byte named-pipe buffer.
            let chunk_len = (read - written).min(if cfg!(windows) { 512 } else { 4 * 1024 });
            match stream.write(&buffer[written..written + chunk_len]) {
                Ok(0) => thread::sleep(BRIDGE_IO_POLL),
                Ok(count) => written += count,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(BRIDGE_IO_POLL);
                }
                Err(err) => return Err(err),
            }
        }
        stream.flush()?;
        total += read as u64;
    }
}

fn copy_local_stream_to_writer<W: io::Write>(
    mut stream: crate::ipc::LocalStream,
    writer: &mut W,
    connection_stop: &BridgeUploadStop,
    bridge_stop: &AtomicBool,
    client_closed: &AtomicBool,
) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0;

    while !connection_stop.is_stopped() && !bridge_stop.load(Ordering::Acquire) {
        #[cfg(all(test, unix))]
        tests::UPLOAD_READ_ATTEMPTS.with(|attempts| {
            if let Some(attempts) = attempts.borrow().as_ref() {
                attempts.fetch_add(1, Ordering::Relaxed);
            }
        });
        match crate::ipc::poll_local_stream_read_count(&mut stream, &mut buffer)? {
            crate::ipc::LocalStreamReadCount::Data(read) => {
                writer.write_all(&buffer[..read])?;
                writer.flush()?;
                total += read as u64;
            }
            crate::ipc::LocalStreamReadCount::Pending => {
                connection_stop.wake.wait(&stream)?;
            }
            crate::ipc::LocalStreamReadCount::Closed => {
                client_closed.store(true, Ordering::Release);
                break;
            }
        }
    }

    Ok(total)
}

fn run_client_process(
    local_socket: &Path,
    reattach_command: &str,
    keybindings: RemoteKeybindings,
    target: &str,
    session: &str,
    identity: Option<&Path>,
) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command.arg("client");
    configure_remote_client_environment(
        &mut command,
        local_socket,
        reattach_command,
        keybindings,
        target,
        session,
        identity,
    )?;
    let status = command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;

    if status.success() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            format!("remote client exited with {status}"),
        ))
    }
}

fn configure_remote_client_environment(
    command: &mut Command,
    local_socket: &Path,
    reattach_command: &str,
    keybindings: RemoteKeybindings,
    target: &str,
    session: &str,
    identity: Option<&Path>,
) -> io::Result<()> {
    let preference_identity =
        serde_json::to_string(&(target, session)).map_err(io::Error::other)?;
    command
        .env(
            crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR,
            local_socket,
        )
        .env(REMOTE_PREFERENCES_ENV_VAR, preference_identity)
        .env(REATTACH_COMMAND_ENV_VAR, reattach_command)
        .env(REMOTE_KEYBINDINGS_ENV_VAR, keybindings.as_str())
        .env(
            PORTS_SSH_IDENTITY_ENV_VAR,
            identity.unwrap_or_else(|| Path::new("")),
        )
        .env_remove(crate::api::SOCKET_PATH_ENV_VAR);
    Ok(())
}

fn local_forward_socket_path(target: &str, session_name: &str) -> PathBuf {
    let pid = std::process::id();
    let target_clean = sanitize_path_component(target);
    let session_clean = sanitize_path_component(session_name);
    let readable_name = format!("herdr-remote-{pid}-{target_clean}-{session_clean}.sock");
    let target_prefix: String = target_clean.chars().take(8).collect();
    let hash = short_socket_hash(target, session_name);
    let short_name = format!("herdr-r-{pid}-{target_prefix}-{hash}.sock");
    crate::platform::remote_bridge_endpoint_path(&readable_name, &short_name)
}

#[cfg(all(test, unix))]
fn fits_unix_socket_path(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().len() <= 103
}

fn short_socket_hash(target: &str, session: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    target.hash(&mut hasher);
    0u8.hash(&mut hasher);
    session.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn sanitize_path_component(input: &str) -> String {
    let sanitized: String = input
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect();

    sanitized.trim_matches('-').chars().take(32).collect()
}

#[path = "attach/maintenance.rs"]
mod maintenance;
pub(crate) use maintenance::run_remote_stop_all;
pub(crate) use maintenance::run_remote_uninstall;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::LiveHandoffReadinessState;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    #[cfg(unix)]
    use std::process::Output;

    #[cfg(unix)]
    #[test]
    #[ignore = "requires a private loopback OpenSSH fixture"]
    fn shared_transport_loopback_fixture() {
        let config = std::env::var_os("HERDR_SSH_FIXTURE_CONFIG").expect("fixture SSH config");
        let control =
            std::env::var_os("HERDR_SSH_FIXTURE_CONTROL").expect("fixture control socket");
        let directory = crate::platform::create_remote_ssh_config_dir("ctl").unwrap();
        let config_path = directory.join("config");
        fs::copy(config, &config_path).unwrap();
        let ssh = RemoteSsh {
            single: None,
            target: "fixture".into(),
            session_name: "fixture".into(),
            identity: None,
            managed_config: Some(ManagedSshConfig {
                options: ManagedSshOptions {
                    config_path,
                    control_path: Some(PathBuf::from(control)),
                    _directory: Arc::new(ManagedSshConfigDirectory(directory)),
                },
            }),
            noninteractive: true,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let mode = std::env::var("HERDR_SSH_FIXTURE_MODE").unwrap_or_default();
        let outcome = if mode == "baseline" {
            Ok(false)
        } else {
            ssh.prepare_shared_transport()
        };
        let expected = std::env::var("HERDR_SSH_FIXTURE_ERROR").unwrap_or_default();
        if expected.is_empty() {
            outcome.unwrap();
            if !mode.is_empty() {
                let mut command = ssh.command();
                command.arg("exit");
                let output = ssh
                    .bounded_control_output(command, SSH_CONTROL_TIMEOUT)
                    .unwrap();
                assert!(output.status.success());
            }
        } else {
            assert!(outcome.unwrap_err().to_string().contains(&expected));
        }
    }

    #[test]
    fn bridge_cancellation_releases_stalled_preamble_upload_and_download() {
        for mode in ["bridge-preamble", "bridge-input", "bridge-output"] {
            let socket =
                std::env::temp_dir().join(format!("hbridge-{}-{mode}.sock", std::process::id()));
            let listener = crate::ipc::bind_private_local_listener(&socket).unwrap();
            listener
                .set_nonblocking(ListenerNonblockingMode::Stream)
                .unwrap();
            let mut client = crate::ipc::connect_local_stream(&socket).unwrap();
            let server = listener.accept().unwrap();
            drop(listener);
            fs::remove_file(socket).unwrap();
            client.set_nonblocking(true).unwrap();
            let fixture = super::super::process::tests::PipeFixture::new(mode);
            let mut command = fixture.command();
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = Arc::clone(&stop);
            let (done_tx, done_rx) = mpsc::channel();
            let worker = thread::spawn(move || {
                done_tx
                    .send(bridge_child(server, command, &worker_stop))
                    .unwrap();
            });
            let descendant = fixture.ready();
            // Fill upload buffers while the fixture deliberately never reads stdin.
            let deadline = Instant::now() + Duration::from_millis(150);
            while Instant::now() < deadline {
                if mode == "bridge-input" {
                    let _ = client.write(&[b'x'; 16 * 1024]);
                }
                thread::sleep(Duration::from_millis(1));
            }
            stop.store(true, Ordering::Release);
            let result = done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("bridge worker completes");
            worker.join().unwrap();
            assert!(result.is_ok(), "{mode}: {result:?}");
            assert!(
                crate::platform::process_exists(descendant),
                "{mode}: cleanup waited for or killed the independent holder"
            );
        }
    }

    #[test]
    fn bridge_drains_final_output_while_descendant_retains_pipes() {
        let socket =
            std::env::temp_dir().join(format!("hbridge-{}-final.sock", std::process::id()));
        let listener = crate::ipc::bind_private_local_listener(&socket).unwrap();
        listener
            .set_nonblocking(ListenerNonblockingMode::Stream)
            .unwrap();
        let mut client = crate::ipc::connect_local_stream(&socket).unwrap();
        let server = listener.accept().unwrap();
        drop(listener);
        fs::remove_file(socket).unwrap();
        let fixture = super::super::process::tests::PipeFixture::new("bridge-final");
        let mut command = fixture.command();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let worker =
            thread::spawn(move || bridge_child(server, command, &Arc::new(AtomicBool::new(false))));
        let descendant = fixture.ready();
        let mut output = Vec::new();
        client.read_to_end(&mut output).unwrap();
        worker.join().unwrap().unwrap();
        assert!(
            crate::platform::process_exists(descendant),
            "cleanup waited for or killed the independent holder"
        );
        assert!(String::from_utf8_lossy(&output).contains("final child output"));
    }

    #[test]
    fn remote_client_preferences_cross_process_handoff() {
        let root =
            std::env::temp_dir().join(format!("herdr-preference-handoff-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for bridge in ["bridge-100.sock", "bridge-200.sock"] {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "client::shell::tests::keybindings_settings::remote_client_preferences_process_child", "--nocapture"]);
            command
                .env("HERDR_TEST_PREFERENCES_CHILD", "1")
                .env("XDG_STATE_HOME", &root);
            // A stale inherited identity must be replaced by this launch's identity.
            command.env(REMOTE_PREFERENCES_ENV_VAR, r#"["wrong", "session"]"#);
            configure_remote_client_environment(
                &mut command,
                &root.join(bridge),
                "herdr --remote dev",
                RemoteKeybindings::Local,
                "dev",
                "agents",
                None,
            )
            .unwrap();
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "child failed: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "child test did not run: {}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remote_ports_identity_cross_process_handoff() {
        const STAGE: &str = "HERDR_TEST_PORTS_IDENTITY_STAGE";
        const EXPECTED: &str = "HERDR_TEST_PORTS_IDENTITY_EXPECTED";
        const TEST_NAME: &str =
            "remote::attach::tests::remote_ports_identity_cross_process_handoff";

        let run_child = |command: &mut Command| {
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "child failed: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "child test did not run: {}",
                String::from_utf8_lossy(&output.stdout)
            );
        };

        match std::env::var(STAGE).as_deref() {
            Ok("receiver") => {
                let expected = std::env::var_os(EXPECTED).expect("expected identity");
                let identity = std::env::var_os(PORTS_SSH_IDENTITY_ENV_VAR)
                    .expect("identity context must be present, even without -i");
                assert_eq!(identity, expected);
                assert_eq!(
                    std::env::var(REMOTE_PREFERENCES_ENV_VAR).unwrap(),
                    r#"["dev","agents"]"#
                );
            }
            Ok("launcher") => {
                assert_eq!(
                    std::env::var_os(PORTS_SSH_IDENTITY_ENV_VAR),
                    Some("stale-identity".into())
                );
                let identities = vec![Some(PathBuf::from("keys/id 密钥 with spaces")), None];
                #[cfg(unix)]
                let identities = {
                    use std::os::unix::ffi::OsStringExt;
                    let mut identities = identities;
                    identities.push(Some(PathBuf::from(std::ffi::OsString::from_vec(
                        b"keys/id-\xff".to_vec(),
                    ))));
                    identities
                };
                for identity in identities {
                    let mut command = Command::new(std::env::current_exe().unwrap());
                    command
                        .args(["--exact", TEST_NAME, "--nocapture"])
                        .env(STAGE, "receiver")
                        .env(
                            EXPECTED,
                            identity.as_deref().unwrap_or_else(|| Path::new("")),
                        );
                    configure_remote_client_environment(
                        &mut command,
                        Path::new("client.sock"),
                        "herdr --remote dev",
                        RemoteKeybindings::Local,
                        "dev",
                        "agents",
                        identity.as_deref(),
                    )
                    .unwrap();
                    run_child(&mut command);
                }
            }
            _ => {
                let mut command = Command::new(std::env::current_exe().unwrap());
                command
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .env(STAGE, "launcher")
                    .env(PORTS_SSH_IDENTITY_ENV_VAR, "stale-identity");
                run_child(&mut command);
            }
        }
    }

    #[test]
    fn remote_ssh_commands_do_not_inherit_ports_identity() {
        let ssh = RemoteSsh::new("example".into(), false, "main".into());
        for command in [
            ssh.command(),
            ssh.scp_command(),
            bridge_ssh_command("example", "remote-client-bridge", None, None, true),
        ] {
            assert!(command
                .get_envs()
                .any(|(key, value)| key == PORTS_SSH_IDENTITY_ENV_VAR && value.is_none()));
        }
    }

    fn decode_windows_command(command: &str) -> String {
        let encoded = command
            .strip_prefix("powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand ")
            .expect("encoded PowerShell command");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("base64");
        let utf16 = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        String::from_utf16(&utf16).expect("UTF-16LE")
    }

    #[cfg(unix)]
    thread_local! {
        pub(super) static UPLOAD_READ_ATTEMPTS: std::cell::RefCell<Option<Arc<std::sync::atomic::AtomicUsize>>> = const { std::cell::RefCell::new(None) };
    }

    #[cfg(unix)]
    fn upload_test_streams(name: &str) -> (crate::ipc::LocalStream, crate::ipc::LocalStream) {
        let socket = local_forward_socket_path(name, "upload-test");
        let listener = crate::ipc::bind_private_local_listener(&socket).unwrap();
        let client = crate::ipc::connect_local_stream(&socket).unwrap();
        let server = listener.accept().unwrap();
        server.set_nonblocking(true).unwrap();
        drop(listener);
        std::fs::remove_file(socket).unwrap();
        (client, server)
    }

    #[cfg(unix)]
    #[test]
    fn bridge_upload_idle_waits_without_repeated_reads_and_cancels() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::mpsc;

        let (mut client, stream) = upload_test_streams("idle");
        let attempts = Arc::new(AtomicUsize::new(0));
        let worker_attempts = Arc::clone(&attempts);
        let stop = Arc::new(BridgeUploadStop::new().unwrap());
        let worker_stop = Arc::clone(&stop);
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            UPLOAD_READ_ATTEMPTS.with(|slot| *slot.borrow_mut() = Some(worker_attempts));
            let mut output = Vec::new();
            let closed = AtomicBool::new(false);
            let result = copy_local_stream_to_writer(
                stream,
                &mut output,
                &worker_stop,
                &AtomicBool::new(false),
                &closed,
            );
            done_tx
                .send((result, output, closed.load(Ordering::Acquire)))
                .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while attempts.load(Ordering::Relaxed) == 0 {
            assert!(Instant::now() < deadline, "upload worker did not start");
            thread::sleep(Duration::from_millis(1));
        }
        thread::sleep(Duration::from_millis(100));
        let idle_reads = attempts.load(Ordering::Relaxed);
        client.write_all(b"pane input").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while attempts.load(Ordering::Relaxed) < idle_reads + 2 {
            assert!(
                Instant::now() < deadline,
                "input did not wake the upload worker"
            );
            thread::sleep(Duration::from_millis(1));
        }
        thread::sleep(Duration::from_millis(100));
        let reads_after_input = attempts.load(Ordering::Relaxed);
        stop.cancel();
        let (result, output, closed) = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        worker.join().unwrap();
        assert_eq!(result.unwrap(), 10);
        assert_eq!(output, b"pane input");
        assert!(!closed, "cancellation is not a peer disconnect");
        assert_eq!(idle_reads, 1, "idle forwarding must wait, not retry reads");
        assert_eq!(
            reads_after_input, 3,
            "forwarding must sleep again after input"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_upload_cancel_before_wait_preserves_download() {
        use std::io::Read as _;

        let (mut client, stream) = upload_test_streams("cancel-before-wait");
        let mut download = stream.try_clone().unwrap();
        let stop = BridgeUploadStop::new().unwrap();
        stop.cancel();
        stop.cancel();
        let closed = AtomicBool::new(false);
        let count = copy_local_stream_to_writer(
            stream,
            &mut Vec::new(),
            &stop,
            &AtomicBool::new(false),
            &closed,
        )
        .unwrap();
        assert_eq!(count, 0);
        assert!(!closed.load(Ordering::Acquire));
        download.write_all(b"final frame").unwrap();
        let mut output = [0; 11];
        client.read_exact(&mut output).unwrap();
        assert_eq!(&output, b"final frame");
    }

    #[cfg(unix)]
    #[test]
    fn bridge_upload_cancel_between_stop_check_and_wait_is_retained() {
        let (_client, stream) = upload_test_streams("cancel-before-poll");
        let stop = BridgeUploadStop::new().unwrap();
        assert!(!stop.is_stopped());
        stop.cancel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            done_tx.send(stop.wake.wait(&stream)).unwrap();
        });
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        worker.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn bridge_upload_drains_input_before_peer_eof() {
        let (mut client, stream) = upload_test_streams("drain");
        let payload = vec![b'x'; 1024 * 1024];
        let expected = payload.clone();
        let worker = thread::spawn(move || {
            let stop = BridgeUploadStop::new().unwrap();
            let mut output = Vec::new();
            let closed = AtomicBool::new(false);
            let count = copy_local_stream_to_writer(
                stream,
                &mut output,
                &stop,
                &AtomicBool::new(false),
                &closed,
            )
            .unwrap();
            assert!(closed.load(Ordering::Acquire));
            assert_eq!(count, output.len() as u64);
            output
        });
        client.write_all(&payload).unwrap();
        drop(client);
        assert_eq!(worker.join().unwrap(), expected);
    }

    #[cfg(unix)]
    #[test]
    fn bridge_socket_is_user_only() {
        use std::os::unix::fs::PermissionsExt;

        let socket = std::env::temp_dir().join(format!(
            "herdr-bridge-permissions-test-{}.sock",
            std::process::id()
        ));
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let bridge = SshStdioBridge::start(
            "example".to_string(),
            remote_herdr,
            socket.clone(),
            "default".to_string(),
            None,
            None,
            false,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("start bridge listener");

        let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, BRIDGE_SOCKET_PERMISSION_MODE);

        drop(bridge);
        let _ = std::fs::remove_file(socket);
    }

    #[cfg(windows)]
    #[test]
    fn bridge_stream_delivers_large_frame_before_delayed_reply() {
        use std::sync::mpsc;
        use std::time::{SystemTime, UNIX_EPOCH};

        fn read_exact(stream: &mut crate::ipc::LocalStream, mut buffer: &mut [u8]) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !buffer.is_empty() {
                match crate::ipc::poll_local_stream_read_count(stream, buffer).unwrap() {
                    crate::ipc::LocalStreamReadCount::Data(count) => buffer = &mut buffer[count..],
                    crate::ipc::LocalStreamReadCount::Closed => panic!("bridge closed mid-frame"),
                    crate::ipc::LocalStreamReadCount::Pending => {
                        assert!(Instant::now() < deadline, "bridge frame stalled");
                        thread::sleep(BRIDGE_IO_POLL);
                    }
                }
            }
        }

        fn read_frame(stream: &mut crate::ipc::LocalStream) -> Vec<u8> {
            let mut length = [0; 4];
            read_exact(stream, &mut length);
            let length = usize::try_from(u32::from_le_bytes(length)).expect("frame length fits");
            let mut body = vec![0; length];
            read_exact(stream, &mut body);
            body
        }

        fn write_frame(stream: &mut impl io::Write, body: &[u8]) {
            let length = u32::try_from(body.len()).expect("frame length fits");
            stream
                .write_all(&length.to_le_bytes())
                .expect("write frame length");
            stream.write_all(body).expect("write frame body");
        }

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let socket = std::env::temp_dir().join(format!(
            "herdr-bridge-large-frame-{}-{nonce}.sock",
            std::process::id()
        ));
        let listener = crate::ipc::bind_private_local_listener(&socket).expect("bind listener");
        let (large_received_tx, large_received_rx) = mpsc::channel();
        let client_socket = socket.clone();
        let client = thread::spawn(move || {
            let mut stream =
                crate::ipc::connect_local_stream(&client_socket).expect("connect client");
            assert_eq!(read_frame(&mut stream), b"welcome");
            assert_eq!(read_frame(&mut stream), vec![b'x'; 16 * 1024]);
            large_received_tx.send(()).expect("signal large frame");
            assert_eq!(read_frame(&mut stream), b"pong");
        });
        let mut server = listener.accept().expect("accept client");
        server.set_nonblocking(true).unwrap();
        let stopped = AtomicBool::new(false);
        let mut frames = Vec::new();
        write_frame(&mut frames, b"welcome");
        write_frame(&mut frames, &vec![b'x'; 16 * 1024]);
        copy_reader_to_local_stream(&mut frames.as_slice(), &mut server, &stopped, &stopped)
            .unwrap();
        large_received_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("client received large frame");
        frames.clear();
        write_frame(&mut frames, b"pong");
        copy_reader_to_local_stream(&mut frames.as_slice(), &mut server, &stopped, &stopped)
            .unwrap();

        client.join().expect("client thread");
        drop(server);
        drop(listener);
        let _ = std::fs::remove_file(socket);
    }

    #[test]
    fn bridge_drop_while_waiting_for_client_is_bounded() {
        let socket = local_forward_socket_path("drop-test", "default");
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let bridge = SshStdioBridge::start(
            "example".to_string(),
            remote_herdr,
            socket.clone(),
            "default".to_string(),
            None,
            None,
            false,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("start bridge listener");
        let started = Instant::now();

        drop(bridge);

        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(!socket.exists());
    }

    #[cfg(unix)]
    #[test]
    fn managed_ssh_config_includes_user_config_then_fallback() {
        use std::os::unix::fs::PermissionsExt;

        let managed_config =
            write_managed_ssh_config("example", None).expect("write managed config");
        let path = managed_config.options.config_path.clone();
        let control_path = managed_config
            .options
            .control_path
            .clone()
            .expect("Unix managed config has a control path");
        let contents = std::fs::read_to_string(&path).expect("read keepalive config");

        // herdr's fallback transport settings are present...
        assert!(
            contents.contains("Host *"),
            "config should add a Host * fallback block: {contents}"
        );
        assert!(
            contents.contains("ServerAliveInterval 15"),
            "config should set the keepalive interval: {contents}"
        );
        assert!(
            contents.contains("ServerAliveCountMax 4"),
            "config should set the keepalive count: {contents}"
        );
        assert!(!contents.contains("ControlMaster"));
        assert!(!contents.contains("ControlPersist"));
        assert!(!contents.contains("ControlPath"));
        // ...and any user config is Included (quoted) BEFORE it so
        // first-value-wins keeps the user's own settings.
        if let Some(home) = std::env::var_os("HOME") {
            let user_config = PathBuf::from(home).join(".ssh").join("config");
            if user_config.is_file() {
                let include = format!(
                    "Include {}",
                    ssh_config_quote(&user_config.to_string_lossy())
                );
                let include_at = contents.find(&include).expect("user config Included");
                let fallback_at = contents.find("Host *").expect("fallback present");
                assert!(
                    include_at < fallback_at,
                    "user config must be Included before herdr's fallback: {contents}"
                );
            }
        }

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, BRIDGE_SOCKET_PERMISSION_MODE,
            "keepalive config must be user-only"
        );
        // The config lives in a private 0700 dir, not a predictable temp path.
        let dir = path.parent().expect("config has a parent dir");
        let dir_mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "ssh config dir must be user-only");
        assert!(
            fits_unix_socket_path(&control_path),
            "control socket path must fit portable Unix socket limits"
        );

        drop(managed_config);
    }

    #[cfg(unix)]
    #[test]
    fn shared_ssh_transport_survives_helper_config_drop() {
        let first = write_managed_ssh_config("example", None).unwrap();
        let second = write_managed_ssh_config("example", None).unwrap();
        let socket = first.options.control_path.clone().unwrap();
        assert_eq!(Some(&socket), second.options.control_path.as_ref());
        assert_ne!(socket.parent(), first.options.config_path.parent());
        let other_identity =
            write_managed_ssh_config("example", Some(Path::new("/keys/other"))).unwrap();
        assert_ne!(
            Some(&socket),
            other_identity.options.control_path.as_ref(),
            "a different identity must not reuse an authenticated master"
        );
        let config_path = first.options.config_path.clone();
        drop(first);
        assert!(!config_path.exists());
        assert!(socket.parent().unwrap().is_dir());
    }

    #[test]
    fn ssh_authentication_diagnostics_are_narrow() {
        for message in [
            "user@host: Permission denied (publickey).",
            "Permission denied (keyboard-interactive,password).",
            "Permission denied (password).",
            "sign_and_send_pubkey: signing failed for ED25519 from agent: agent refused operation",
            "remote platform detection failed (authentication failure, SSH exit 255): Permission denied (password).",
            "No supported authentication methods available (server sent: publickey)",
            "Too many authentication failures",
        ] {
            assert!(ssh_error_requires_authentication(message), "{message}");
        }
        for message in [
            "Host key verification failed.",
            "REMOTE HOST IDENTIFICATION HAS CHANGED!",
            "Permission denied opening /tmp/file",
            "Connection refused",
            "agent disconnected",
            "Permission denied (publickey). Host key verification failed.",
        ] {
            assert!(!ssh_error_requires_authentication(message), "{message}");
        }
    }

    #[test]
    fn bridge_options_keep_temporary_config_alive_after_helper_drop() {
        let config = write_managed_ssh_config("example", None).unwrap();
        let path = config.options.config_path.clone();
        let worker_options = config.options.clone();
        drop(config);
        assert!(path.is_file());
        drop(worker_options);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn authentication_command_uses_shared_transport_without_askpass_or_host_key_relaxation() {
        let config = write_managed_ssh_config("example", None).unwrap();
        let setup = RemoteSsh::new("example".into(), true, "other-session".into());
        assert_eq!(
            config.options.control_path,
            setup.options().unwrap().control_path
        );
        let options = setup.options().unwrap();
        let control_command = setup.shared_control_command(
            options,
            options.control_path.as_deref().expect("control path"),
        );
        assert!(control_command
            .get_envs()
            .any(|(key, value)| key == PORTS_SSH_IDENTITY_ENV_VAR && value.is_none()));
        let authentication = authentication_command_with_config("example", config);
        let command = &authentication.command;
        assert_eq!(command.get_program(), "ssh");
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>();
        for required in [
            "ControlMaster=auto",
            "ControlPersist=600",
            "BatchMode=no",
            "StrictHostKeyChecking=yes",
        ] {
            assert!(args.iter().any(|arg| arg == required), "missing {required}");
        }
        assert_eq!(&args[args.len() - 3..], &["-T", "example", "exit"]);
        let env = command.get_envs().collect::<Vec<_>>();
        assert!(env.iter().any(
            |(key, value)| *key == std::ffi::OsStr::new("SSH_ASKPASS_REQUIRE")
                && *value == Some(std::ffi::OsStr::new("never"))
        ));
        assert!(env
            .iter()
            .any(|(key, value)| *key == std::ffi::OsStr::new("SSH_ASKPASS") && value.is_none()));
        assert!(env.iter().any(|(key, value)| {
            *key == std::ffi::OsStr::new(PORTS_SSH_IDENTITY_ENV_VAR) && value.is_none()
        }));
    }

    #[test]
    fn authentication_command_rejects_option_injection() {
        assert_eq!(
            ssh_authentication_command("-oProxyCommand=bad")
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn unmanaged_ssh_setup_preserves_plain_transport() {
        let ssh = RemoteSsh::new("example".into(), false, "main".into());
        assert!(ssh.options().is_none());
        assert!(!ssh.command().get_args().any(|arg| arg == "-F"));
    }

    #[test]
    fn ssh_config_quote_wraps_path_with_spaces() {
        assert_eq!(
            ssh_config_quote("/home/a b/.ssh/config"),
            "\"/home/a b/.ssh/config\""
        );
    }

    #[cfg(unix)]
    #[test]
    fn remote_ssh_command_uses_managed_config_when_present() {
        let managed_config =
            write_managed_ssh_config("example", None).expect("write managed config");
        let config_path = managed_config.options.config_path.clone();
        let control_path = managed_config.options.control_path.clone().unwrap();
        let ssh = RemoteSsh {
            single: None,
            target: "example".to_string(),
            session_name: crate::session::DEFAULT_SESSION_NAME.into(),
            identity: None,
            managed_config: Some(managed_config),
            noninteractive: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        };

        let command = ssh.command();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert_eq!(
            args,
            vec![
                "-C".to_string(),
                "-F".to_string(),
                config_path.to_string_lossy().into_owned(),
                "-S".to_string(),
                control_path.to_string_lossy().into_owned(),
                "-o".to_string(),
                "ControlMaster=auto".to_string(),
                "-o".to_string(),
                "ControlPersist=600".to_string(),
                "-T".to_string(),
                "example".to_string(),
            ]
        );

        let scp_args = ssh
            .scp_command()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            scp_args,
            vec![
                "-C".to_string(),
                "-F".to_string(),
                config_path.to_string_lossy().into_owned(),
                "-o".to_string(),
                format!("ControlPath=\"{}\"", control_path.to_string_lossy()),
                "-o".to_string(),
                "ControlMaster=auto".to_string(),
                "-o".to_string(),
                "ControlPersist=600".to_string(),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_managed_ssh_config_uses_keepalives_without_control_socket() {
        let managed_config =
            write_managed_ssh_config("example", None).expect("write managed config");
        let config_path = managed_config.options.config_path.clone();
        assert!(managed_config.options.control_path.is_none());
        let contents = std::fs::read_to_string(&config_path).expect("read managed config");
        assert!(contents.contains("ServerAliveInterval 15"));
        assert!(contents.contains("ServerAliveCountMax 4"));
        // Git Bash's MSYS OpenSSH ignores drive-letter `Include` paths, so the
        // user config must be referenced through `~` for aliases to resolve.
        let include_at = contents
            .find("Include \"~/.ssh/config\"")
            .expect("user config Included through home");
        let fallback_at = contents.find("Host *").expect("fallback present");
        assert!(
            include_at < fallback_at,
            "user config must be Included before herdr's fallback: {contents}"
        );

        let ssh = RemoteSsh {
            single: None,
            target: "example".to_string(),
            session_name: crate::session::DEFAULT_SESSION_NAME.into(),
            identity: None,
            managed_config: Some(managed_config),
            noninteractive: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let args = ssh
            .command()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            args,
            vec![
                "-C".to_string(),
                "-F".to_string(),
                config_path.to_string_lossy().into_owned(),
                "-T".to_string(),
                "example".to_string(),
            ]
        );
        let scp_args = ssh
            .scp_command()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            scp_args,
            vec![
                "-C".to_string(),
                "-F".to_string(),
                config_path.to_string_lossy().into_owned(),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_ssh_config_include_uses_forward_slashes() {
        assert_eq!(
            ssh_config_include_path(Path::new(r"C:\Users\A B\.ssh\config")),
            r#""C:/Users/A B/.ssh/config""#
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_ssh_user_config_include_uses_home_shorthand() {
        // MSYS/Git Bash OpenSSH does not resolve `C:/...` in `Include`, so the
        // user config is referenced through `~` regardless of the profile path.
        assert_eq!(
            ssh_user_config_include(Some(Path::new(r"C:\Users\A B\.ssh\config"))),
            Some(r#""~/.ssh/config""#.to_string())
        );
        assert_eq!(
            ssh_user_config_include(None),
            Some(r#""~/.ssh/config""#.to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn endpoint_probe_preserves_setup_ssh_options() {
        let managed_config =
            write_managed_ssh_config("example", None).expect("write managed config");
        let marker = managed_config
            .options
            .config_path
            .with_file_name("probe-ran");
        fs::write(
            &managed_config.options.config_path,
            format!(
                "Host *\n  ProxyCommand /bin/sh -c {}\n",
                shell_quote(&format!(
                    ": > {}; exit 1",
                    shell_quote(&marker.to_string_lossy())
                ))
            ),
        )
        .expect("write isolated probe config");
        let ssh = RemoteSsh {
            single: None,
            target: "herdr-probe.invalid".into(),
            session_name: "probe-options".into(),
            identity: None,
            managed_config: Some(managed_config),
            noninteractive: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let remote = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });

        let error = probe_remote_endpoint(&ssh, &remote).expect_err("proxy refuses connection");

        assert!(
            marker.exists(),
            "endpoint probe discarded the authenticated setup's SSH options: {error}"
        );
        fs::remove_file(&marker).unwrap();
        let output = ssh
            .framed_user_shell_output("unused")
            .expect("probe teardown must leave setup commands usable");
        assert!(!output.status.success());
        assert!(
            marker.exists(),
            "setup must still reach SSH after probe teardown"
        );
    }

    #[test]
    fn noninteractive_ssh_stderr_capture_is_bounded() {
        let stderr = vec![b'x'; NONINTERACTIVE_SSH_STDERR_LIMIT + 4096];
        let captured = capture_ssh_stderr(stderr.as_slice()).expect("capture stderr");
        assert_eq!(captured.len(), NONINTERACTIVE_SSH_STDERR_LIMIT);
    }

    #[test]
    fn noninteractive_ssh_command_cannot_prompt_or_accept_unknown_hosts() {
        let ssh = RemoteSsh::new_noninteractive("example".into());
        let args = ssh
            .command()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        for required in [
            "-C",
            "BatchMode=yes",
            "NumberOfPasswordPrompts=0",
            "StrictHostKeyChecking=yes",
            "UpdateHostKeys=no",
            "ControlMaster=no",
            "ConnectTimeout=10",
            "ConnectionAttempts=1",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=4",
        ] {
            assert!(args.iter().any(|arg| arg == required), "missing {required}");
        }
        assert_eq!(args.iter().any(|arg| arg == "-F"), ssh.options().is_some());
        // Read-only status may reuse a live master but must never start one.
        assert!(!args.iter().any(|arg| arg == "ControlMaster=auto"));
        assert!(!args.iter().any(|arg| arg == "ControlPersist=600"));
    }

    #[test]
    fn remote_setup_approval_requires_input_and_rejects_unrecognized_answers() {
        for default in [false, true] {
            for input in ["", "maybe\n"] {
                assert_eq!(
                    read_remote_confirmation(&mut input.as_bytes(), default)
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::Interrupted
                );
            }
            assert_eq!(
                read_remote_confirmation(&mut "\n".as_bytes(), default).unwrap(),
                default
            );
            assert!(read_remote_confirmation(&mut "YES\n".as_bytes(), default).unwrap());
            assert!(!read_remote_confirmation(&mut "no\n".as_bytes(), default).unwrap());
        }
    }

    #[test]
    fn saved_machine_compatibility_uses_capabilities_not_release_or_private_protocol() {
        let linux = RemotePlatform {
            os: "linux",
            arch: "x86_64",
        };
        let mut status = RemoteClientStatusJson {
            version: Some("0.1.0".into()),
            protocol: Some(1),
            endpoint_protocol_generation: Some(
                crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION,
            ),
            endpoint_capabilities: vec![
                crate::protocol::endpoint::SURFACE_INTEREST_CAPABILITY.into(),
                crate::protocol::endpoint::PRESENTATION_EFFECTS_FENCE_CAPABILITY.into(),
                crate::protocol::endpoint::HEALTH_CHECK_CAPABILITY.into(),
            ],
            remote_host_bridge: false,
            remote_bridge_idle_timeout: false,
            remote_endpoint_probe_v1: false,
        };
        assert!(status.supports_endpoint_requirement(&linux, true));
        for index in 0..status.endpoint_capabilities.len() {
            let removed = status.endpoint_capabilities.remove(index);
            assert!(!status.supports_endpoint_requirement(&linux, true));
            assert!(status.supports_endpoint_requirement(&linux, false));
            status.endpoint_capabilities.insert(index, removed);
        }
        status.endpoint_protocol_generation = None;
        assert!(!status.supports_endpoint_requirement(&linux, true));
    }

    #[test]
    fn saved_machine_server_commands_are_scoped_to_the_explicit_session() {
        let herdr =
            RemoteHerdr::for_platform(RemotePlatform::from_uname("Linux", "x86_64").unwrap());
        for (args, command) in [
            (&["status", "server", "--json"][..], "status server --json"),
            (&["server", "stop"][..], "server stop"),
            (&["remote-client-bridge"][..], "remote-client-bridge"),
        ] {
            assert_eq!(
                herdr.executable.session_command("agents", args),
                format!("{} --session agents {command}", herdr.executable.display())
            );
            assert_eq!(
                herdr
                    .executable
                    .session_command(crate::session::DEFAULT_SESSION_NAME, args),
                format!("{} {command}", herdr.executable.display())
            );
        }
        assert!(herdr
            .executable
            .live_handoff_command("agents", 19, "0.7.9")
            .starts_with(&format!(
                "{} --session agents server live-handoff",
                herdr.executable.display()
            )));
    }

    #[test]
    fn remote_install_script_is_single_streamed_no_replace_transaction() {
        let version = current_version();
        let script = remote_install_script(&version, "abc");
        assert!(script.contains("umask 077"));
        assert!(script.contains("mktemp"));
        assert!(script.contains("cat <&3"));
        assert!(!script.contains("tee "));
        assert!(script.contains("sha256sum"));
        assert!(script.contains("shasum -a 256"));
        assert!(script.contains("ln \"$tmp\" \"$dest\""));
        assert!(script.contains("published=1"));
    }

    #[cfg(unix)]
    fn run_local_install_script(root: &Path, payload: &[u8], digest: &str) -> Output {
        use std::io::Write as _;
        use std::process::Stdio;

        let script = remote_install_script(&current_version(), digest);
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg(posix_base64_command(&script))
            .env("HERDR_HOME", root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("local deployment shell");
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload);
        }
        child.wait_with_output().expect("local deployment result")
    }

    #[cfg(unix)]
    fn local_install_fixture_root(label: &str) -> PathBuf {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "herdr-attach-deploy-{label}-{}-{suffix}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("fixture root");
        root
    }

    #[cfg(unix)]
    fn local_install_payload(exit_status: u8) -> Vec<u8> {
        format!("#!/bin/sh\nif [ \"$1\" = installation ]; then exit {exit_status}; fi\nexit 0\n")
            .into_bytes()
    }

    #[cfg(unix)]
    #[test]
    fn local_install_rejects_truncated_payload_then_retries_without_temp_files() {
        use sha2::{Digest as _, Sha256};

        let root = local_install_fixture_root("retry");
        let payload = local_install_payload(0);
        let digest = format!("{:x}", Sha256::digest(&payload));
        let truncated = &payload[..payload.len() - 1];
        let failed = run_local_install_script(&root, truncated, &digest);
        assert!(!failed.status.success());
        let path = root
            .join("packages")
            .join("installed")
            .join(current_version())
            .join("herdr");
        assert!(!path.exists());
        let succeeded = run_local_install_script(&root, &payload, &digest);
        assert!(succeeded.status.success());
        assert!(path.is_file());
        assert_eq!(
            fs::read_dir(path.parent().expect("install directory"))
                .expect("install entries")
                .count(),
            1
        );
        fs::remove_dir_all(root).expect("remove retry fixture");
    }

    #[cfg(unix)]
    #[test]
    fn local_install_rolls_back_when_inventory_executable_fails() {
        use sha2::{Digest as _, Sha256};

        let root = local_install_fixture_root("record-failure");
        let payload = local_install_payload(23);
        let digest = format!("{:x}", Sha256::digest(&payload));
        let output = run_local_install_script(&root, &payload, &digest);
        assert!(!output.status.success());
        let directory = root
            .join("packages")
            .join("installed")
            .join(current_version());
        assert!(!directory.join("herdr").exists());
        assert_eq!(
            fs::read_dir(&directory).expect("install entries").count(),
            0
        );
        fs::remove_dir_all(root).expect("remove record failure fixture");
    }

    #[cfg(unix)]
    #[test]
    fn local_install_preserves_preexisting_destination() {
        use sha2::{Digest as _, Sha256};

        let root = local_install_fixture_root("existing");
        let directory = root
            .join("packages")
            .join("installed")
            .join(current_version());
        fs::create_dir_all(&directory).expect("install directory");
        let path = directory.join("herdr");
        fs::write(&path, b"existing").expect("existing executable");
        let payload = local_install_payload(0);
        let digest = format!("{:x}", Sha256::digest(&payload));
        let output = run_local_install_script(&root, &payload, &digest);
        assert!(!output.status.success());
        assert_eq!(fs::read(&path).expect("existing bytes"), b"existing");
        assert_eq!(
            fs::read_dir(&directory).expect("install entries").count(),
            1
        );
        fs::remove_dir_all(root).expect("remove existing fixture");
    }

    #[cfg(unix)]
    #[test]
    fn local_install_rejects_symlinked_managed_ancestor() {
        use sha2::{Digest as _, Sha256};
        use std::os::unix::fs::symlink;

        let root = local_install_fixture_root("symlink");
        let outside = local_install_fixture_root("symlink-target");
        symlink(&outside, root.join("packages")).expect("packages symlink");
        let payload = local_install_payload(0);
        let digest = format!("{:x}", Sha256::digest(&payload));
        let output = run_local_install_script(&root, &payload, &digest);
        assert!(!output.status.success());
        assert!(!outside.join("installed").exists());
        fs::remove_dir_all(root).expect("remove symlink fixture");
        fs::remove_dir_all(outside).expect("remove symlink target fixture");
    }

    #[test]
    fn remote_ssh_commands_compress_without_managed_config() {
        let ssh = RemoteSsh {
            single: None,
            target: "example".to_string(),
            session_name: crate::session::DEFAULT_SESSION_NAME.into(),
            identity: None,
            managed_config: None,
            noninteractive: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        };

        let command = ssh.command();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert_eq!(args, vec!["-C", "-T", "example"]);
        assert_eq!(ssh.scp_command().get_args().collect::<Vec<_>>(), vec!["-C"]);
    }

    #[test]
    fn identity_is_passed_as_one_argument_to_ssh_scp_and_bridge() {
        let identity = PathBuf::from("/keys/id ed25519 密钥");
        let ssh = RemoteSsh {
            single: None,
            target: "example".to_string(),
            session_name: crate::session::DEFAULT_SESSION_NAME.into(),
            identity: Some(identity.clone()),
            managed_config: None,
            noninteractive: false,
            cancelled: Arc::new(AtomicBool::new(false)),
        };

        let args = ssh
            .command()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            args,
            vec![
                "-C",
                "-i",
                identity.to_string_lossy().as_ref(),
                "-o",
                "ControlPath=none",
                "-T",
                "example"
            ]
        );

        let scp_args = ssh
            .scp_command()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            scp_args,
            vec![
                "-C",
                "-i",
                identity.to_string_lossy().as_ref(),
                "-o",
                "ControlPath=none"
            ]
        );

        let bridge = bridge_ssh_command(
            "example",
            "remote-client-bridge",
            None,
            Some(&identity),
            false,
        );
        let bridge_args = bridge
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            bridge_args,
            vec![
                "-C",
                "-i",
                identity.to_string_lossy().as_ref(),
                "-o",
                "ControlPath=none",
                "-T",
                "example",
                "remote-client-bridge"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn noninteractive_identity_reuses_without_starting_a_master() {
        let ssh = RemoteSsh::new_noninteractive_with_identity(
            "example".into(),
            Some(PathBuf::from("/keys/id")),
        );
        let args = ssh
            .command()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(args
            .windows(2)
            .any(|pair| pair[0] == "-i" && pair[1] == "/keys/id"));
        assert!(args.iter().any(|arg| arg == "ControlMaster=no"));
        assert!(!args.iter().any(|arg| arg == "ControlMaster=auto"));
        assert!(!args.iter().any(|arg| arg == "ControlPersist=600"));
        assert!(!args.iter().any(|arg| arg == "ControlPath=none"));
    }

    #[test]
    fn noninteractive_identity_isolates_unmanaged_control_path() {
        let identity = PathBuf::from("/keys/id ed25519 密钥");
        let ssh = RemoteSsh {
            single: None,
            target: "example".to_string(),
            session_name: crate::session::DEFAULT_SESSION_NAME.into(),
            identity: Some(identity.clone()),
            managed_config: None,
            noninteractive: true,
            cancelled: Arc::new(AtomicBool::new(false)),
        };

        for args in [
            ssh.command()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            ssh.scp_command()
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            bridge_ssh_command(
                "example",
                "remote-client-bridge",
                None,
                Some(&identity),
                true,
            )
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        ] {
            assert!(args.iter().any(|arg| arg == "ControlMaster=no"));
            assert!(args.iter().any(|arg| arg == "ControlPath=none"));
        }
    }

    fn exit_status(code: i32) -> std::process::ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code << 8)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code as u32)
        }
    }

    fn output_with_stderr(code: i32, stderr: &str) -> Output {
        Output {
            status: exit_status(code),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn ssh_exit_255_is_classified_instead_of_reported_as_a_missing_program() {
        assert_eq!(
            classify_ssh_stderr("Host key verification failed."),
            SshFailureClass::HostKey
        );
        assert_eq!(
            classify_ssh_stderr("user@host: Permission denied (password)."),
            SshFailureClass::Authentication
        );
        assert_eq!(
            classify_ssh_stderr("ssh: connect to host example port 22: Connection refused"),
            SshFailureClass::Network
        );
        assert_eq!(
            classify_ssh_stderr("kex_exchange_identification: Connection closed by remote host"),
            SshFailureClass::Network
        );
        assert_eq!(
            classify_ssh_stderr("some unexpected transport message"),
            SshFailureClass::Transport
        );

        let auth = ssh_command_failed(
            "remote platform detection failed",
            &output_with_stderr(255, "user@host: Permission denied (password)."),
        );
        assert_eq!(auth.kind(), io::ErrorKind::PermissionDenied);
        assert!(auth.to_string().contains("authentication failure"));
        assert!(auth.to_string().contains("Permission denied"));
        assert!(!auth.to_string().contains("not found"));
        assert!(is_ssh_connection_failure(&auth));

        let host_key = ssh_command_failed(
            "remote binary discovery failed",
            &output_with_stderr(255, "Host key verification failed."),
        );
        assert!(host_key.to_string().contains("host key failure"));

        let network = ssh_command_failed(
            "remote binary discovery failed",
            &output_with_stderr(
                255,
                "ssh: connect to host example port 22: Connection refused",
            ),
        );
        assert!(network.to_string().contains("network failure"));

        let ordinary = ssh_command_failed(
            "remote Herdr status failed",
            &output_with_stderr(1, "unsupported status flag"),
        );
        assert_eq!(ordinary.kind(), io::ErrorKind::Other);
        assert!(!ordinary.to_string().contains("failure, SSH exit 255"));
        assert!(!is_ssh_connection_failure(&ordinary));
    }

    #[test]
    fn extract_remote_args_removes_space_form() {
        let args = vec![
            "herdr".into(),
            "--remote".into(),
            "dev".into(),
            "--help".into(),
        ];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["herdr", "--help"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "dev");
        assert_eq!(remote.keybindings, RemoteKeybindings::Local);
    }

    #[test]
    fn extract_remote_args_accepts_identity_before_and_after_remote() {
        for args in [
            vec!["herdr", "-i", "/keys/id ed25519 密钥", "--remote", "dev"],
            vec!["herdr", "--remote", "dev", "-i", "/keys/id ed25519 密钥"],
            vec![
                "herdr",
                "--remote",
                "dev",
                "status",
                "-i",
                "/keys/id ed25519 密钥",
            ],
        ] {
            let args = args.into_iter().map(String::from).collect::<Vec<_>>();
            let (cleaned, remote) = extract_remote_args(&args).unwrap();
            assert_eq!(cleaned[0], "herdr");
            assert!(!cleaned.iter().any(|arg| arg == "-i"));
            let remote = remote.unwrap();
            assert_eq!(remote.target, "dev");
            assert_eq!(
                remote.identity.as_deref(),
                Some(Path::new("/keys/id ed25519 密钥"))
            );
        }
    }

    #[test]
    fn extract_remote_args_keeps_identity_after_separator_or_without_remote() {
        let child = vec![
            "herdr".to_string(),
            "agent".to_string(),
            "start".to_string(),
            "repro".to_string(),
            "--".to_string(),
            "child".to_string(),
            "-i".to_string(),
            "child-key".to_string(),
        ];
        let (cleaned, remote) = extract_remote_args(&child).unwrap();
        assert_eq!(cleaned, child);
        assert!(remote.is_none());

        let local = vec!["herdr".to_string(), "update".to_string(), "-i".to_string()];
        let (cleaned, remote) = extract_remote_args(&local).unwrap();
        assert_eq!(cleaned, local);
        assert!(remote.is_none());
    }

    #[test]
    fn extract_remote_args_rejects_invalid_identity_options() {
        let duplicate = vec![
            "herdr".to_string(),
            "--remote".to_string(),
            "dev".to_string(),
            "-i".to_string(),
            "one".to_string(),
            "-i".to_string(),
            "two".to_string(),
        ];
        assert_eq!(
            extract_remote_args(&duplicate).unwrap_err(),
            "-i can only be specified once"
        );

        let missing = vec![
            "herdr".to_string(),
            "--remote".to_string(),
            "dev".to_string(),
            "-i".to_string(),
        ];
        assert_eq!(
            extract_remote_args(&missing).unwrap_err(),
            "missing value for -i"
        );

        for option_like in [
            vec![
                "herdr".to_string(),
                "-i".to_string(),
                "--remote".to_string(),
                "dev".to_string(),
            ],
            vec![
                "herdr".to_string(),
                "--remote".to_string(),
                "dev".to_string(),
                "-i".to_string(),
                "--handoff".to_string(),
            ],
        ] {
            assert_eq!(
                extract_remote_args(&option_like).unwrap_err(),
                "missing value for -i"
            );
        }

        let control = vec![
            "herdr".to_string(),
            "--remote".to_string(),
            "dev".to_string(),
            "-i".to_string(),
            "bad\nkey".to_string(),
        ];
        assert_eq!(
            extract_remote_args(&control).unwrap_err(),
            "-i identity path must not contain control characters"
        );
    }

    #[test]
    fn extract_remote_args_removes_equals_form() {
        let args = vec!["herdr".into(), "--remote=user@host".into()];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["herdr"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "user@host");
        assert_eq!(remote.keybindings, RemoteKeybindings::Local);
    }

    #[test]
    fn extract_remote_args_accepts_remote_keybindings_server() {
        let args = vec![
            "herdr".into(),
            "--remote".into(),
            "dev".into(),
            "--remote-keybindings=server".into(),
        ];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["herdr"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "dev");
        assert_eq!(remote.keybindings, RemoteKeybindings::Server);
    }

    #[test]
    fn extract_remote_args_accepts_remote_keybindings_space_form() {
        let args = vec![
            "herdr".into(),
            "--remote=dev".into(),
            "--remote-keybindings".into(),
            "server".into(),
        ];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["herdr"]);
        assert_eq!(remote.unwrap().keybindings, RemoteKeybindings::Server);
    }

    #[test]
    fn extract_remote_args_accepts_explicit_handoff() {
        let args = vec!["herdr".into(), "--remote=dev".into(), "--handoff".into()];

        let (cleaned, remote) = extract_remote_args(&args).unwrap();

        assert_eq!(cleaned, vec!["herdr"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "dev");
        assert!(remote.live_handoff);
    }

    #[test]
    fn extract_remote_args_preserves_child_remote_options_after_separator() {
        let args = vec![
            "herdr".into(),
            "agent".into(),
            "start".into(),
            "repro".into(),
            "--".into(),
            "child".into(),
            "--remote".into(),
            "dev".into(),
            "--remote-keybindings=server".into(),
            "--handoff".into(),
        ];

        let (cleaned, remote) = extract_remote_args(&args).unwrap();

        assert_eq!(cleaned, args);
        assert!(remote.is_none());
    }

    #[test]
    fn extract_remote_args_preserves_handoff_without_remote() {
        let args = vec!["herdr".into(), "update".into(), "--handoff".into()];

        let (cleaned, remote) = extract_remote_args(&args).unwrap();

        assert_eq!(cleaned, args);
        assert!(remote.is_none());
    }

    #[test]
    fn extract_remote_args_rejects_remote_keybindings_without_remote() {
        let args = vec!["herdr".into(), "--remote-keybindings=server".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote-keybindings requires --remote");
    }

    #[test]
    fn extract_remote_args_rejects_duplicate_remote_keybindings() {
        let args = vec![
            "herdr".into(),
            "--remote=dev".into(),
            "--remote-keybindings=local".into(),
            "--remote-keybindings=server".into(),
        ];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote-keybindings can only be specified once");
    }

    #[test]
    fn extract_remote_args_requires_value() {
        let args = vec!["herdr".into(), "--remote".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "missing value for --remote");
    }

    #[test]
    fn extract_remote_args_rejects_empty_value() {
        let args = vec!["herdr".into(), "--remote=".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "missing value for --remote");
    }

    #[test]
    fn extract_remote_args_rejects_duplicate_values() {
        let args = vec![
            "herdr".into(),
            "--remote=dev".into(),
            "--remote=prod".into(),
        ];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote can only be specified once");
    }

    #[test]
    fn extract_remote_args_rejects_option_like_target() {
        let args = vec!["herdr".into(), "--remote".into(), "-oProxyCommand=x".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote target must not start with '-'");
    }

    #[test]
    fn sanitize_path_component_removes_shell_sensitive_chars() {
        assert_eq!(sanitize_path_component("user@host:22"), "user-host-22");
    }

    #[test]
    fn remote_platform_maps_uname_values() {
        assert_eq!(
            RemotePlatform::from_uname("Linux", "amd64")
                .unwrap()
                .asset_key(),
            "linux-x86_64"
        );
        assert_eq!(
            RemotePlatform::from_uname("Darwin", "arm64")
                .unwrap()
                .asset_key(),
            "macos-aarch64"
        );
        assert!(RemotePlatform::from_uname("FreeBSD", "x86_64").is_none());
    }

    #[test]
    fn windows_platform_probe_preserves_native_and_unsupported_architectures() {
        for arch in ["AMD64", "x86_64"] {
            assert_eq!(
                parse_windows_platform_probe(&format!("profile noise\r\nherdr-windows:{arch}\r\n"))
                    .unwrap(),
                Some(DetectedRemotePlatform {
                    platform: RemotePlatform {
                        os: "windows",
                        arch: "x86_64",
                    },
                    setup_note: None,
                })
            );
        }
        assert_eq!(parse_windows_platform_probe("other output").unwrap(), None);
        assert_eq!(
            parse_windows_platform_probe("herdr-windows:x86").unwrap_err(),
            "unsupported remote platform: Windows X86"
        );
    }

    #[test]
    fn windows_arm64_probe_selects_x64_package() {
        let platform = parse_windows_platform_probe("herdr-windows:ARM64")
            .expect("Windows ARM64 should use the x64 build on a best-effort basis")
            .expect("the Windows platform marker should be recognized");
        assert_eq!(platform.platform.asset_key(), "windows-x86_64");
        let note = platform
            .setup_note
            .expect("ARM64 setup must warn about emulation");
        assert!(note.contains("best-effort"));
        assert!(note.contains("x64 emulation"));
        assert!(note.contains("bugs and issues are expected"));
    }

    #[test]
    fn windows_probe_preserves_transport_and_unsupported_unix_failures() {
        let cases = [
            (true, Some(0), false, false, false),
            (true, Some(0), true, false, true),
            (false, Some(255), false, false, false),
            (false, Some(255), false, true, false),
            (false, None, false, true, false),
            (false, Some(1), false, false, false),
            (false, Some(1), false, true, true),
        ];
        for (success, exit_code, windows_uname_hint, noninteractive, expected) in cases {
            assert_eq!(
                should_try_windows_probe(success, exit_code, windows_uname_hint, noninteractive),
                expected,
                "success={success}, exit_code={exit_code:?}, windows_uname_hint={windows_uname_hint}, noninteractive={noninteractive}"
            );
        }

        for (os, expected) in [
            ("MINGW64_NT-10.0-26100", true),
            ("MSYS_NT-10.0", true),
            ("CYGWIN_NT-10.0", true),
            ("FreeBSD", false),
        ] {
            assert_eq!(looks_like_windows_uname(os), expected, "{os}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_bridge_returns_application_exit_while_descendant_is_running() {
        let pid_file = std::env::temp_dir().join(format!(
            "herdr bridge descendant {}-{}.pid",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("current time")
                .as_nanos()
        ));
        let script = format!(
            "$child = Start-Process powershell.exe -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 30' -NoNewWindow -PassThru; Set-Content -LiteralPath {} -Value $child.Id; exit 23",
            crate::platform::quote_powershell_arg(&pid_file.to_string_lossy())
        );
        let encoded = base64::engine::general_purpose::STANDARD.encode(
            script
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let command = windows_powershell_streaming_application_command(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
        );
        let mut launcher = Command::new("powershell.exe");
        launcher
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand"])
            .arg(command.split_whitespace().last().unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        crate::platform::configure_background_command(&mut launcher);
        let mut launcher = launcher.spawn().expect("launch Windows bridge command");
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            let status = launcher.try_wait().expect("poll bridge launcher");
            if status.is_some() || Instant::now() >= deadline {
                break status;
            }
            thread::sleep(Duration::from_millis(20));
        };
        if status.is_none() {
            let mut cleanup = Command::new("taskkill.exe");
            cleanup.args(["/PID", &launcher.id().to_string(), "/T", "/F"]);
            crate::platform::configure_background_command(&mut cleanup);
            let _ = cleanup.output();
            let _ = launcher.kill();
        }
        let _ = launcher.wait();
        // Clean up the launcher before a missing PID can fail the test.
        let descendant = fs::read_to_string(&pid_file);
        let _ = fs::remove_file(pid_file);
        let descendant = descendant.expect("descendant PID");
        let descendant = descendant.trim().parse::<u32>().expect("numeric PID");
        let mut cleanup = Command::new("powershell.exe");
        cleanup
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!("Stop-Process -Id {descendant} -ErrorAction Stop"));
        crate::platform::configure_background_command(&mut cleanup);
        let descendant_was_running = cleanup.status().expect("stop test descendant").success();
        assert!(
            descendant_was_running,
            "descendant must outlive the application"
        );
        assert_eq!(status.and_then(|status| status.code()), Some(23));
    }

    #[test]
    fn machine_metadata_keeps_raw_resolved_paths_not_shell_expressions() {
        let remote = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        assert!(remote.machine_metadata().is_none());
        let path = "/home/user's files/$literal/herdr";
        let resolved = remote.with_posix_path(path);
        assert_eq!(resolved.machine_metadata().unwrap().executable, path);
        assert_eq!(resolved.executable.display(), shell_quote(path));
        let remote = RemoteHerdr::for_platform(RemotePlatform {
            os: "windows",
            arch: "x86_64",
        });
        assert!(remote.machine_metadata().is_none());
        let path = r"C:\Users\A B\herdr.exe";
        assert_eq!(
            remote
                .with_windows_path(path.into())
                .machine_metadata()
                .unwrap()
                .executable,
            path
        );
    }

    #[test]
    fn cached_windows_api_command_checks_before_starting_the_stream() {
        let path = r"C:\Users\A'B\herdr.exe";
        let command = cached_remote_api_command(
            &crate::client::endpoint::SshMachineMetadata {
                os: "windows".into(),
                executable: path.into(),
            },
            "fleet",
        );
        let encoded = command.split_whitespace().last().unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        let words = bytes
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        let script = String::from_utf16(&words).unwrap();
        assert!(script.contains(&crate::platform::quote_powershell_arg(path)));
        assert!(script.contains(STALE_API_METADATA));
        assert!(
            script.find("remote-api-bridge --check").unwrap()
                < script.find("Start-Process").unwrap()
        );
        assert!(script.contains("$LASTEXITCODE -ne 0"));
        assert!(script.contains("-NoNewWindow -PassThru"));
        assert!(script.contains("--session fleet remote-api-bridge"));
    }

    #[test]
    fn cached_posix_api_command_survives_a_double_quoting_login_shell() {
        // OpenSSH for Windows wraps the SSH command argument in double quotes
        // and runs it through the login shell, expanding `$`, backticks, and `"`
        // before `/bin/sh` sees the script. Even the discovered executable path
        // can contain those characters, so the whole script travels base64
        // encoded and the command argument itself must stay free of them.
        for executable in [
            "/opt/herdr",
            "/home/a b/herdr",
            "/home/o'brien/herdr",
            "/opt/herdr-$build/herdr",
            "/opt/herdr`id`/herdr",
            "/opt/herdr\"quote/herdr",
        ] {
            let command = cached_remote_api_command(
                &crate::client::endpoint::SshMachineMetadata {
                    os: "linux".into(),
                    executable: executable.into(),
                },
                "fleet",
            );
            assert!(command.starts_with("/bin/sh -c "), "{command}");
            assert!(command.contains("exec 3<&0; "), "{command}");
            assert!(command.ends_with("| /bin/sh -s'"), "{command}");
            for banned in ['$', '`', '"'] {
                assert!(!command.contains(banned), "{banned} in {command}");
            }
            let encoded = command
                .split_whitespace()
                .nth(5)
                .expect("base64-encoded script");
            let script = String::from_utf8(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .expect("valid base64 script"),
            )
            .expect("UTF-8 script");
            assert!(script.contains(&shell_quote(executable)), "{script}");
            assert!(script.contains("herdr-api-bridge-v1"), "{script}");
            assert!(script.contains(STALE_API_METADATA), "{script}");
            assert!(script.contains("remote-api-bridge <&3"), "{script}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn cached_posix_api_command_forwards_payload_and_exit_status() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;

        let directory =
            std::env::temp_dir().join(format!("herdr-posix-bridge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let executable = directory.join("herdr");
        fs::write(
            &executable,
            "#!/bin/sh\n\
             if [ \"$1\" = \"--session\" ] && [ \"$3\" = \"remote-api-bridge\" ]; then\n\
             \x20 if [ \"$4\" = \"--check\" ]; then printf 'herdr-api-bridge-v1\\n'; exit 0; fi\n\
             \x20 cat\n\
             \x20 exit 23\n\
             fi\n\
             exit 1\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();

        let run = |command: &str, payload: Option<&[u8]>| {
            let mut child = Command::new("/bin/sh")
                .arg("-c")
                .arg(command)
                .stdin(if payload.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            if let Some(bytes) = payload {
                child.stdin.take().unwrap().write_all(bytes).unwrap();
            }
            child.wait_with_output().unwrap()
        };

        let metadata = || crate::client::endpoint::SshMachineMetadata {
            os: "linux".into(),
            executable: executable.display().to_string(),
        };
        let output = run(
            &cached_remote_api_command(&metadata(), "fleet"),
            Some(b"API-PAYLOAD"),
        );
        assert_eq!(output.status.code(), Some(23), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(REMOTE_OUTPUT_READY_MARKER), "{stdout}");
        assert!(stdout.contains("API-PAYLOAD"), "{stdout}");

        fs::remove_file(&executable).unwrap();
        let output = run(&cached_remote_api_command(&metadata(), "fleet"), None);
        assert_eq!(output.status.code(), Some(78), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(STALE_API_METADATA),
            "{output:?}"
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn posix_remote_output_command_supports_tcsh() {
        let output = match Command::new("tcsh")
            .args(["-f", "-c"])
            .arg(posix_remote_output_command("echo probe-ok"))
            .output()
        {
            Ok(output) => output,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => panic!("failed to run tcsh: {error}"),
        };
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(
            output.stdout,
            format!("\n{REMOTE_OUTPUT_READY_MARKER}\nprobe-ok\n").as_bytes()
        );
    }

    #[test]
    fn windows_remote_commands_use_one_encoded_powershell_grammar() {
        let executable = RemoteExecutable::WindowsPath("herdr.exe".to_string());
        let commands = [
            (
                "platform probe",
                windows_platform_probe_command(false),
                "$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }; [Console]::Out.WriteLine('herdr-windows:' + $arch); exit 0",
            ),
            (
                "PATH lookup",
                executable.exists_command(),
                "if ($null -ne (Get-Command herdr.exe -CommandType Application -ErrorAction SilentlyContinue)) { exit 0 }; exit 1",
            ),
            (
                "client status",
                executable.status_client_command(),
                "& herdr.exe status client '--json'; exit $LASTEXITCODE",
            ),
            (
                "named server status",
                executable.session_command("agents", &["status", "server", "--json"]),
                "& herdr.exe '--session' agents status server '--json'; exit $LASTEXITCODE",
            ),
            (
                "server stop",
                executable.session_command("agents", &["server", "stop"]),
                "& herdr.exe '--session' agents server stop; exit $LASTEXITCODE",
            ),
            (
                "direct bridge",
                executable.bridge_command("agents"),
                "$process = Start-Process -FilePath herdr.exe -ArgumentList '--session agents remote-client-bridge' -NoNewWindow -PassThru -ErrorAction Stop; $null = $process.Handle; $process.WaitForExit(); exit $process.ExitCode",
            ),
            (
                "API bridge with explicit default session",
                remote_api_bridge_command(&RemoteHerdr::for_platform(RemotePlatform { os: "windows", arch: "x86_64" }), "default", false),
                "$process = Start-Process -FilePath herdr.exe -ArgumentList '--session default remote-api-bridge' -NoNewWindow -PassThru -ErrorAction Stop; $null = $process.Handle; $process.WaitForExit(); exit $process.ExitCode",
            ),
            (
                "API bridge capability probe",
                remote_api_bridge_command(&RemoteHerdr::for_platform(RemotePlatform { os: "windows", arch: "x86_64" }), "agents", true),
                "$process = Start-Process -FilePath herdr.exe -ArgumentList '--session agents remote-api-bridge --check' -NoNewWindow -PassThru -ErrorAction Stop; $null = $process.Handle; $process.WaitForExit(); exit $process.ExitCode",
            ),
            (
                "saved bridge with closed stdin",
                executable.saved_bridge_command("agents"),
                "$process = Start-Process -FilePath herdr.exe -ArgumentList '--session agents remote-client-bridge' -NoNewWindow -PassThru -ErrorAction Stop; $null = $process.Handle; $process.WaitForExit(); exit $process.ExitCode",
            ),
        ];

        let preamble = format!(
            "[Console]::Out.WriteLine(); [Console]::Out.WriteLine('{REMOTE_OUTPUT_READY_MARKER}'); [Console]::Out.Flush(); $ProgressPreference = 'SilentlyContinue'; "
        );
        for (label, command, expected) in commands {
            let script = decode_windows_command(&command);
            let script = script
                .strip_prefix(&preamble)
                .unwrap_or_else(|| panic!("{label} lacks shared output marker: {script}"));
            assert_eq!(script, expected, "{label}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_platform_probe_distinguishes_native_and_posix_login_shells() {
        use std::os::windows::process::CommandExt;

        let probe = format!("{} 2>&1", windows_platform_probe_command(true));
        let mut powershell = Command::new("powershell.exe");
        powershell.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &probe,
        ]);
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/d", "/s", "/c"]).raw_arg(format!("\"{probe}\""));
        for mut command in [powershell, cmd] {
            crate::platform::configure_background_command(&mut command);
            let output = normalize_remote_output(command.output().unwrap()).unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(output.stderr.is_empty(), "{output:?}");
            assert!(
                parse_windows_platform_probe(&String::from_utf8_lossy(&output.stdout))
                    .unwrap()
                    .is_some(),
                "{output:?}"
            );
        }

        // Git's real POSIX shell launches the same Windows PowerShell executable
        // from a Windows directory, reproducing WSL's mounted-drive ambiguity.
        let git = Command::new("git").arg("--exec-path").output().unwrap();
        assert!(git.status.success(), "{git:?}");
        let exec_path = String::from_utf8(git.stdout).unwrap();
        let shell = Path::new(exec_path.trim())
            .ancestors()
            .nth(3)
            .unwrap()
            .join("usr/bin/sh.exe");
        for env in ["", "Windows_NT", "$env"] {
            let mut command = Command::new(&shell);
            command.args(["-c", &probe]).env("env", env);
            crate::platform::configure_background_command(&mut command);
            let output = command.output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{env}: {output:?}");
            assert!(output.stderr.is_empty(), "{env}: {output:?}");
            assert!(
                !String::from_utf8_lossy(&output.stdout).contains("herdr-windows:"),
                "{env}: {output:?}"
            );
        }
    }

    #[test]
    fn windows_remote_commands_suppress_powershell_progress_records() {
        // PowerShell serializes progress records (such as module auto-loading's
        // "Preparing modules for first use.") to the stderr CLIXML stream when
        // stderr is redirected under `-EncodedCommand`. Herdr forwards that
        // stderr, so the shared preamble must silence progress.
        let script = decode_windows_command(&windows_powershell_script_command("exit 0"));
        let preference = "$ProgressPreference = 'SilentlyContinue'; ";
        assert!(script.contains(preference), "{script}");
        assert!(
            script.find(preference).unwrap() < script.find("exit 0").unwrap(),
            "{script}"
        );
    }

    #[test]
    fn windows_install_commands_copy_zip_and_return_concrete_path() {
        assert_eq!(
            windows_scp_target("ssh://user@example:2222", r"C:\Temp\A+B%20 C\ü\install.ps1"),
            "scp://user@example:2222/C:/Temp/A%2BB%2520%20C/%C3%BC/install.ps1"
        );
        assert_eq!(
            windows_scp_target("example", r"C:\Temp\A+B%20 C\install.ps1"),
            "example:C:/Temp/A+B%20 C/install.ps1"
        );
        let remote_dir = r"C:\Temp\Herdr O'Brien\测试";
        assert_eq!(
            windows_scp_target(
                "user@example",
                &format!(r"{remote_dir}\herdr-windows-x86_64.zip")
            ),
            "user@example:C:/Temp/Herdr O'Brien/测试/herdr-windows-x86_64.zip"
        );
        assert_eq!(
            windows_scp_target("ssh://user@example:2222", r"C:\Temp\install.ps1"),
            "scp://user@example:2222/C:/Temp/install.ps1"
        );

        let command = decode_windows_command(&windows_remote_install_command(
            remote_dir,
            "0.9.0-custom.digest",
            &"a".repeat(64),
        ));
        assert!(command.contains("-LocalPackageFormat zip"));
        assert!(command.contains("-LocalPackageIdentity 0.9.0-custom.digest"));
        assert!(command.contains(".Target"));
        assert!(command.contains(WINDOWS_REMOTE_INSTALL_RESULT_MARKER));

        let installed = r"C:\Users\test\测试\.herdr\packages\standalone\releases\0.9.0\herdr.exe";
        let encoded = base64::engine::general_purpose::STANDARD.encode(installed);
        assert_eq!(
            parse_windows_remote_path(
                &format!("installer chatter\n{WINDOWS_REMOTE_INSTALL_RESULT_MARKER}{encoded}\n"),
                WINDOWS_REMOTE_INSTALL_RESULT_MARKER
            )
            .unwrap(),
            installed
        );
        assert!(parse_windows_remote_path(
            "installer chatter",
            WINDOWS_REMOTE_INSTALL_RESULT_MARKER
        )
        .is_err());
    }

    #[test]
    fn windows_candidate_discovery_prefers_path_then_active_release() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "windows",
            arch: "x86_64",
        });
        let path = r"C:\stale\herdr.exe";
        let active = r"C:\Users\test\.herdr\packages\standalone\releases\current\herdr.exe";
        let stdout = format!(
            "{WINDOWS_REMOTE_PATH_MARKER}{}\nnoise\n{WINDOWS_REMOTE_PATH_MARKER}{}\n{WINDOWS_REMOTE_PATH_MARKER}{}\n",
            base64::engine::general_purpose::STANDARD.encode(path),
            base64::engine::general_purpose::STANDARD.encode(active),
            base64::engine::general_purpose::STANDARD.encode(active),
        );
        let candidates = windows_remote_binary_candidates(&remote_herdr, &stdout);
        assert_eq!(candidates.len(), 2);
        assert_eq!(
            candidates[0].executable,
            RemoteExecutable::WindowsPath(path.to_string())
        );
        assert_eq!(
            candidates[1].executable,
            RemoteExecutable::WindowsPath(active.to_string())
        );

        let command = decode_windows_command(&windows_remote_binary_candidate_command());
        assert!(command.contains("Get-Command herdr.exe"));
        assert!(command.contains("$activeJunction.Target"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_process_candidates_require_a_verified_current_user_owner() {
        // Supply ownership results without needing another Windows account.
        // Execute the real discovery script, including its path validation.
        let fixture = r#"
function Get-Command {}
function Get-Item {}
function Get-CimInstance {
    $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    [pscustomobject]@{ ExecutablePath=$env:HERDR_TEST_EXE; OwnerSid=$sid; OwnerResult=0 }
    [pscustomobject]@{ ExecutablePath="$env:SystemRoot\System32\cmd.exe"; OwnerSid='S-1-0-0'; OwnerResult=0 }
    [pscustomobject]@{ ExecutablePath="$PSHOME\powershell.exe"; OwnerSid=$sid; OwnerResult=2 }
}
function Invoke-CimMethod {
    param($InputObject)
    [pscustomobject]@{ ReturnValue=$InputObject.OwnerResult; Sid=$InputObject.OwnerSid }
}
function Get-Process {
    Get-CimInstance | ForEach-Object { [pscustomobject]@{ Path=$_.ExecutablePath } }
}
"#;
        let executable = std::env::current_exe().unwrap();
        let script = format!(
            "{fixture}\n{}",
            decode_windows_command(&windows_remote_binary_candidate_command())
        );
        let encoded = windows_powershell_script_command(&script);
        let mut command = Command::new("powershell.exe");
        command
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand"])
            .arg(encoded.split_whitespace().last().unwrap())
            .env("HERDR_TEST_EXE", &executable);
        crate::platform::configure_background_command(&mut command);
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let paths = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix(WINDOWS_REMOTE_PATH_MARKER))
            .map(|path| decode_windows_remote_path(path).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(paths, [executable.to_string_lossy().into_owned()]);
    }

    #[test]
    fn remote_output_framing_discards_any_banner_and_preserves_binary() {
        let payload = [0, 1, 2, 0xff, b'\n'];
        let mut input = vec![b'x'; 4 * 1024 * 1024];
        input.extend_from_slice(b"\r\nherdr-remote-output-ready:1\r\n");
        input.extend_from_slice(&payload);
        let mut reader = io::BufReader::with_capacity(17, io::Cursor::new(input));

        discard_remote_output_preamble(&mut reader).unwrap();
        let mut output = Vec::new();
        io::Read::read_to_end(&mut reader, &mut output).unwrap();
        assert_eq!(output, payload);

        let mut missing = b"profile output without marker".to_vec();
        assert!(normalize_remote_stdout(&mut missing, true).is_err());
        normalize_remote_stdout(&mut missing, false).unwrap();
        assert_eq!(missing, b"profile output without marker");

        let mut platform = b"profile output\nherdr-remote-output-ready:1\nLinux\nx86_64\n".to_vec();
        normalize_remote_stdout(&mut platform, true).unwrap();
        let platform = String::from_utf8(platform).unwrap();
        let mut lines = platform.lines();
        assert_eq!(
            RemotePlatform::from_uname(lines.next().unwrap(), lines.next().unwrap()),
            Some(RemotePlatform {
                os: "linux",
                arch: "x86_64"
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn reattach_command_includes_remote_and_session() {
        assert_eq!(
            reattach_command(
                "target/release/herdr",
                "user@host",
                "work",
                RemoteKeybindings::Local,
                false,
                None,
            ),
            "target/release/herdr --remote user@host --session work"
        );
        assert_eq!(
            reattach_command(
                "herdr",
                "host name",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Local,
                false,
                None,
            ),
            "herdr --remote 'host name'"
        );
        assert_eq!(
            reattach_command(
                "herdr",
                "host",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Server,
                false,
                None,
            ),
            "herdr --remote host --remote-keybindings server"
        );
        assert_eq!(
            reattach_command(
                "herdr",
                "host",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Local,
                true,
                None,
            ),
            "herdr --remote host --handoff"
        );
        assert_eq!(
            reattach_command(
                "herdr",
                "host",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Local,
                false,
                Some(Path::new("/keys/id ed25519 密钥")),
            ),
            "herdr --remote host -i '/keys/id ed25519 密钥'"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_reattach_command_uses_current_executable() {
        let executable = std::env::current_exe().expect("current test executable");
        assert_eq!(
            reattach_command(
                r"C:\Program Files\Herdr\herdr.exe",
                "host'name",
                "work'name",
                RemoteKeybindings::Local,
                false,
                None,
            ),
            format!(
                "& '{}' --remote 'host''name' --session 'work''name'",
                executable.display().to_string().replace('\'', "''")
            )
        );
    }

    #[test]
    fn remote_api_bridge_always_selects_the_saved_session() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let executable = remote_herdr.executable.display();
        for session in ["default", "agents"] {
            assert_eq!(
                remote_api_bridge_command(&remote_herdr, session, false),
                posix_remote_output_command(&format!(
                    "exec {executable} --session {session} remote-api-bridge"
                ))
            );
        }
    }

    #[test]
    fn remote_bridge_idle_timeout_requires_explicit_support_and_opt_in() {
        let legacy = parse_client_status_json(r#"{"endpoint_protocol_generation":1}"#).unwrap();
        assert!(!legacy.remote_bridge_idle_timeout);
        let current = parse_client_status_json(
            r#"{"endpoint_protocol_generation":1,"remote_bridge_idle_timeout":true}"#,
        )
        .unwrap();
        assert!(current.remote_bridge_idle_timeout);
        let remote = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        assert!(remote
            .executable
            .bridge_command_with_idle_timeout("agents", true)
            .ends_with(" --session agents remote-client-bridge --idle-timeout-v1"));
    }

    #[test]
    fn remote_bridge_command_uses_installed_binary() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let executable = remote_herdr.executable.display();
        assert_eq!(
            remote_herdr
                .executable
                .bridge_command(crate::session::DEFAULT_SESSION_NAME),
            format!(
                "printf '\\n%s\\n' 'herdr-remote-output-ready:1'\nexec {executable} remote-client-bridge"
            )
        );
        assert_eq!(
            remote_herdr.executable.saved_bridge_command("agents"),
            format!("exec {executable} --session agents remote-client-bridge </dev/null")
        );
    }

    #[test]
    fn remote_path_discovery_uses_path_binary() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_herdr = remote_herdr_from_path_discovery(&remote_herdr, "/usr/bin/herdr\n")
            .expect("path binary");

        assert_eq!(
            remote_herdr
                .executable
                .bridge_command(crate::session::DEFAULT_SESSION_NAME),
            "printf '\\n%s\\n' 'herdr-remote-output-ready:1'\nexec /usr/bin/herdr remote-client-bridge"
        );
    }

    #[test]
    fn remote_path_discovery_quotes_discovered_binary() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_herdr =
            remote_herdr_from_path_discovery(&remote_herdr, "/opt/herdr bin/herdr\n")
                .expect("path binary");

        assert_eq!(
            remote_herdr
                .executable
                .bridge_command(crate::session::DEFAULT_SESSION_NAME),
            "printf '\\n%s\\n' 'herdr-remote-output-ready:1'\nexec '/opt/herdr bin/herdr' remote-client-bridge"
        );
    }

    #[test]
    fn remote_path_discovery_uses_macos_path_binary() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "macos",
            arch: "aarch64",
        });
        let remote_herdr =
            remote_herdr_from_path_discovery(&remote_herdr, "/opt/homebrew/bin/herdr\n")
                .expect("path binary");

        assert_eq!(
            remote_herdr
                .executable
                .bridge_command(crate::session::DEFAULT_SESSION_NAME),
            "printf '\\n%s\\n' 'herdr-remote-output-ready:1'\nexec /opt/homebrew/bin/herdr remote-client-bridge"
        );
        assert_eq!(remote_herdr.platform.asset_key(), "macos-aarch64");
    }

    #[test]
    fn remote_path_discovery_reads_multiple_absolute_paths() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let candidates = remote_herdrs_from_path_discovery(
            &remote_herdr,
            "/usr/bin/herdr\nbin/herdr\n /opt/herdr bin/herdr\n",
        );

        assert_eq!(candidates.len(), 2);
        assert_eq!(
            candidates[0].executable,
            RemoteExecutable::PosixShellPath("/usr/bin/herdr".to_string())
        );
        assert_eq!(
            candidates[1].executable,
            RemoteExecutable::PosixShellPath("'/opt/herdr bin/herdr'".to_string())
        );
    }

    #[test]
    fn remote_path_discovery_ignores_mise_shims() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let candidates = remote_herdrs_from_path_discovery(
            &remote_herdr,
            "/home/can/.local/share/mise/shims/herdr\n/home/can/.local/share/mise/installs/herdr/0.7.1/bin/herdr\n",
        );

        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].executable,
            RemoteExecutable::PosixShellPath(
                "/home/can/.local/share/mise/installs/herdr/0.7.1/bin/herdr".to_string()
            )
        );
    }

    #[test]
    fn known_remote_binary_candidate_script_includes_mise_and_nix_paths() {
        let script = known_remote_binary_candidate_script(&RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });

        assert!(script.contains("emit \"$home/.local/bin/herdr\""));
        assert!(!script.contains("mise/shims/herdr"));
        assert!(script.contains(&format!("version={}", shell_quote(&current_version()))));
        assert!(
            script.contains("emit \"$home/.local/share/mise/installs/herdr/$version/bin/herdr\"")
        );
        assert!(script.contains("emit \"$home/.local/share/mise/installs/herdr/$version/herdr\""));
        assert!(script.contains(
            "emit \"$home/.local/share/mise/installs/github-ogulcancelik-herdr/$version/herdr\""
        ));
        assert!(script.contains("emit \"$home/.nix-profile/bin/herdr\""));
        assert!(script.contains("emit \"/etc/profiles/per-user/$user/bin/herdr\""));
        assert!(script.contains("emit \"/run/current-system/sw/bin/herdr\""));
        assert!(script.contains("emit \"/home/linuxbrew/.linuxbrew/bin/herdr\""));
        assert!(!script.contains("emit \"/opt/homebrew/bin/herdr\""));
    }

    #[test]
    fn known_remote_binary_candidate_script_includes_macos_homebrew_paths() {
        let script = known_remote_binary_candidate_script(&RemotePlatform {
            os: "macos",
            arch: "aarch64",
        });

        assert!(script.contains("emit \"/opt/homebrew/bin/herdr\""));
        assert!(script.contains("emit \"/usr/local/bin/herdr\""));
        assert!(!script.contains("emit \"/home/linuxbrew/.linuxbrew/bin/herdr\""));
    }

    #[test]
    fn remote_path_discovery_quotes_single_quotes_in_discovered_binary() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_herdr =
            remote_herdr_from_path_discovery(&remote_herdr, "/opt/herdr's/bin/herdr\n")
                .expect("path binary");

        assert_eq!(
            remote_herdr
                .executable
                .bridge_command(crate::session::DEFAULT_SESSION_NAME),
            "printf '\\n%s\\n' 'herdr-remote-output-ready:1'\nexec '/opt/herdr'\\''s/bin/herdr' remote-client-bridge"
        );
    }

    #[test]
    fn remote_path_discovery_ignores_relative_paths() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_herdr = remote_herdr_from_path_discovery(&remote_herdr, "bin/herdr\n");

        assert!(remote_herdr.is_none());
    }

    #[test]
    fn remote_path_discovery_ignores_empty_output() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_herdr = remote_herdr_from_path_discovery(&remote_herdr, "\n");

        assert!(remote_herdr.is_none());
    }

    #[test]
    fn remote_shell_path_warning_accepts_managed_install() {
        assert!(remote_shell_resolves_managed_install(&format!(
            "/home/can/.herdr/packages/installed/{}/herdr\n",
            current_version()
        )));
        assert!(remote_shell_resolves_managed_install(&format!(
            "/Users/can/.herdr/packages/installed/{}/herdr\n",
            current_version()
        )));
        assert!(!remote_shell_resolves_managed_install(
            "/home/can/.local/bin/herdr\n"
        ));
        assert!(!remote_shell_resolves_managed_install(
            "/usr/local/bin/herdr\n"
        ));
        assert!(!remote_shell_resolves_managed_install(""));
    }

    #[test]
    fn parse_client_status_json_reads_last_json_record() {
        let status = parse_client_status_json(
            "wrapper output\n{\"version\":\"0.8.0\",\"protocol\":20,\"endpoint_protocol_generation\":1,\"endpoint_capabilities\":[\"surface_interest\",\"health_check\"]}\n{\"wrapper\":true}\n",
        )
        .unwrap();
        assert_eq!(status.version.as_deref(), Some("0.8.0"));
        assert_eq!(status.protocol, Some(20));
        assert_eq!(status.endpoint_protocol_generation, Some(1));
        assert_eq!(
            status.endpoint_capabilities,
            vec!["surface_interest", "health_check"]
        );
        assert!(
            parse_client_status_json(r#"{"endpoint_protocol_generation":"unknown"}"#).is_none()
        );
    }

    #[test]
    fn saved_machine_setup_handoffs_old_server_missing_presentation_fence() {
        let linux = RemotePlatform {
            os: "linux",
            arch: "x86_64",
        };
        // Captured from Rohan after installing a new binary while the old daemon stayed alive.
        let installed = parse_client_status_json(
            r#"{"version":"0.8.2","protocol":22,"endpoint_protocol_generation":1,"endpoint_capabilities":["surface_interest","presentation_effects_fence","health_check"]}"#,
        )
        .unwrap();
        let running_binary = parse_client_status_json(
            r#"{"version":"0.8.2","protocol":22,"endpoint_protocol_generation":1,"endpoint_capabilities":["surface_interest","health_check"]}"#,
        )
        .unwrap();
        assert!(installed.supports_endpoint_requirement(&linux, true));
        assert!(!running_binary.supports_endpoint_requirement(&linux, true));
        for (live_capabilities, expected) in [
            (
                running_binary.endpoint_capabilities,
                RemoteInstallRunningServerPlan::HandoffUnavailable(
                    RemoteHandoffUnavailable::PreflightUnsupported,
                ),
            ),
            (
                installed.endpoint_capabilities,
                RemoteInstallRunningServerPlan::KeepRunning,
            ),
        ] {
            let live_negotiation = crate::client::endpoint::EndpointNegotiation::new(
                vec!["client_shell.surface.set".into()],
                live_capabilities,
            );
            let RemoteServerStatus::Running {
                endpoint_protocol_generation,
                surface_interest,
                health_check,
                live_handoff,
                live_handoff_preflight_v1,
                live_handoff_mixed_v1,
                live_handoff_readiness,
                detached_server_daemon,
                ..
            } = parse_remote_server_status_json(
                r#"{"status":"running","running":true,"version":"0.8.2","protocol":22,"capabilities":{"live_handoff":true,"detached_server_daemon":true,"endpoint_protocol_generation":1,"surface_interest":true,"health_check":true}}"#,
            )
            .unwrap()
            .with_endpoint_negotiation(&live_negotiation) else {
                panic!("captured server must be running");
            };

            let handoff = RemoteLiveHandoffCapabilities {
                live_handoff,
                live_handoff_preflight_v1,
                live_handoff_mixed_v1,
                readiness: &live_handoff_readiness,
            };
            assert_eq!(
                remote_install_running_server_plan(
                    endpoint_protocol_generation,
                    detached_server_daemon,
                    surface_interest,
                    health_check,
                    &handoff,
                    true,
                    true,
                ),
                expected,
                "setup must follow the running server's negotiated capabilities",
            );
        }
    }

    #[test]
    fn windows_reuse_requires_explicit_remote_host_bridge() {
        let windows = RemotePlatform {
            os: "windows",
            arch: "x86_64",
        };
        let linux = RemotePlatform {
            os: "linux",
            arch: "x86_64",
        };
        let old =
            parse_client_status_json(r#"{"version":"0.8.2","endpoint_protocol_generation":1}"#)
                .unwrap();
        let current = parse_client_status_json(
            r#"{"version":"0.9.0","endpoint_protocol_generation":1,"remote_host_bridge":true}"#,
        )
        .unwrap();

        assert!(!old.supports_endpoint_requirement(&windows, false));
        assert!(current.supports_endpoint_requirement(&windows, false));
        assert!(old.supports_endpoint_requirement(&linux, false));
        assert!(!local_binary_can_seed_remote(&windows));
        assert_eq!(
            windows_package_identity(true, &"a".repeat(64)),
            format!("{}-custom.{}", current_version(), "a".repeat(64))
        );
        assert_eq!(
            windows_package_identity(false, "ignored"),
            current_version()
        );
    }

    #[test]
    fn parse_remote_server_status_json_reads_running_server() {
        assert_eq!(
            parse_remote_server_status_json(
                r#"{"status":"running","running":true,"version":"0.6.0","protocol":8,"capabilities":{"live_handoff":true,"detached_server_daemon":true,"endpoint_protocol_generation":1,"surface_interest":true,"health_check":true}}"#
            )
            .unwrap(),
            RemoteServerStatus::Running {
                version: Some("0.6.0".into()),
                endpoint_protocol_generation: Some(1),
                surface_interest: true,
                health_check: true,
                live_handoff: true,
                live_handoff_preflight_v1: false,
                live_handoff_mixed_v1: false,
                live_handoff_readiness: LiveHandoffReadiness::default(),
                detached_server_daemon: true
            }
        );
    }

    #[test]
    fn parse_remote_server_status_json_reads_handoff_preflight_readiness() {
        for (readiness_json, expected_state, expected_reason) in [
            (
                r#"{"state":"ready","reason":null}"#,
                LiveHandoffReadinessState::Ready,
                None,
            ),
            (
                r#"{"state":"blocked","reason":"mixed_pty_ownership"}"#,
                LiveHandoffReadinessState::Blocked,
                Some("mixed_pty_ownership"),
            ),
            (
                r#"{"state":"unknown","reason":"query_failed"}"#,
                LiveHandoffReadinessState::Unknown,
                Some("query_failed"),
            ),
        ] {
            let status = parse_remote_server_status_json(&format!(
                r#"{{"status":"running","running":true,"version":"0.8.2","protocol":22,"capabilities":{{"live_handoff":true,"live_handoff_preflight_v1":true,"live_handoff_mixed_v1":true,"detached_server_daemon":true,"endpoint_protocol_generation":1,"surface_interest":true,"health_check":true}},"live_handoff_readiness":{readiness_json}}}"#
            ))
            .unwrap();
            let RemoteServerStatus::Running {
                live_handoff_preflight_v1,
                live_handoff_mixed_v1,
                live_handoff_readiness,
                ..
            } = status
            else {
                panic!("expected running server");
            };
            assert!(live_handoff_preflight_v1);
            assert!(live_handoff_mixed_v1);
            assert_eq!(live_handoff_readiness.state, expected_state);
            assert_eq!(live_handoff_readiness.reason.as_deref(), expected_reason);
        }
    }

    #[test]
    fn parse_remote_server_status_json_degrades_malformed_readiness_to_unknown() {
        for readiness_json in [
            r#""ready""#,
            r#"{}"#,
            r#"{"state":"future_state","reason":"x"}"#,
            r#"{"state":"ready"}"#,
            r#"{"state":"ready","reason":"unexpected"}"#,
            r#"{"state":"blocked","reason":null}"#,
            r#"{"state":"blocked","reason":"bad\u001breason"}"#,
            r#"{"state":"ready","reason":7}"#,
        ] {
            let status = parse_remote_server_status_json(&format!(
                r#"{{"status":"running","running":true,"version":"0.8.2","protocol":22,"capabilities":{{"live_handoff":true,"live_handoff_preflight_v1":true}},"live_handoff_readiness":{readiness_json}}}"#
            ))
            .unwrap();
            let RemoteServerStatus::Running {
                live_handoff_readiness,
                ..
            } = status
            else {
                panic!("expected running server");
            };
            assert_eq!(
                live_handoff_readiness.state,
                LiveHandoffReadinessState::Unknown,
                "{readiness_json}"
            );
            assert_eq!(
                live_handoff_readiness.reason.as_deref(),
                Some("invalid_response"),
                "{readiness_json}"
            );
        }
    }

    #[test]
    fn remote_status_report_carries_readiness_and_preflight_capability() {
        let report: RemoteStatusReport = serde_json::from_str(
            r#"{
                "client":{"version":"0.8.2","protocol":22,"endpoint_protocol_generation":1},
                "server":{
                    "running":true,
                    "version":"0.8.1",
                    "protocol":22,
                    "capabilities":{"live_handoff":true,"live_handoff_preflight_v1":true,"live_handoff_mixed_v1":true},
                    "live_handoff_readiness":{"state":"blocked","reason":"background_pool"}
                }
            }"#,
        )
        .unwrap();
        assert!(report
            .server
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.live_handoff_preflight_v1));
        assert!(report
            .server
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.live_handoff_mixed_v1));
        let readiness = report
            .server
            .live_handoff_readiness
            .as_ref()
            .expect("reported readiness");
        assert_eq!(readiness.state, LiveHandoffReadinessState::Blocked);
        assert_eq!(readiness.reason.as_deref(), Some("background_pool"));

        let old: RemoteStatusReport = serde_json::from_str(
            r#"{"client":{},"server":{"running":true,"version":"0.7.0","protocol":22,"capabilities":{"live_handoff":true}}}"#,
        )
        .unwrap();
        assert!(old.server.live_handoff_readiness.is_none());
        assert!(!old
            .server
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.live_handoff_preflight_v1));
        assert!(!old
            .server
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.live_handoff_mixed_v1));
    }

    #[test]
    fn parse_remote_server_status_json_treats_missing_capability_as_old_server() {
        assert_eq!(
            parse_remote_server_status_json(
                r#"{"status":"running","running":true,"version":"0.6.0","protocol":8}"#
            )
            .unwrap(),
            RemoteServerStatus::Running {
                version: Some("0.6.0".into()),
                endpoint_protocol_generation: None,
                surface_interest: false,
                health_check: false,
                live_handoff: false,
                live_handoff_preflight_v1: false,
                live_handoff_mixed_v1: false,
                live_handoff_readiness: LiveHandoffReadiness::default(),
                detached_server_daemon: false
            }
        );
    }

    #[test]
    fn parse_remote_server_status_json_reads_stopped_server() {
        assert_eq!(
            parse_remote_server_status_json(
                r#"{"status":"not_running","running":false,"version":null,"protocol":null}"#
            )
            .unwrap(),
            RemoteServerStatus::NotRunning
        );
    }

    #[test]
    fn remote_update_manifest_uses_root_assets_for_latest_version() {
        let manifest: RemoteUpdateManifest = serde_json::from_str(
            r#"{
                "version": "1.2.3",
                "assets": {
                    "linux-x86_64": "https://example.com/latest"
                },
                "sha256": {
                    "linux-x86_64": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "releases": {
                    "1.2.3": {
                        "assets": {
                            "linux-x86_64": "https://example.com/archive"
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        let release = manifest.release_for_version("1.2.3").unwrap();
        assert_eq!(
            release.assets.get("linux-x86_64").map(RemoteAssetRef::url),
            Some("https://example.com/latest")
        );
        assert_eq!(
            release.sha256.get("linux-x86_64").map(String::as_str),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }

    #[test]
    fn remote_update_manifest_reads_archived_release_assets() {
        let manifest: RemoteUpdateManifest = serde_json::from_str(
            r#"{
                "version": "1.2.4",
                "assets": {
                    "linux-x86_64": "https://example.com/latest"
                },
                "releases": {
                    "1.2.3": {
                        "notes": "ignored",
                        "assets": {
                            "linux-x86_64": "https://example.com/archive"
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            manifest
                .release_for_version("1.2.3")
                .and_then(|release| release.assets.get("linux-x86_64"))
                .map(RemoteAssetRef::url),
            Some("https://example.com/archive")
        );
    }

    #[test]
    fn remote_update_manifest_uses_archived_release_protocol() {
        let manifest: RemoteUpdateManifest = serde_json::from_str(
            r#"{
                "version": "1.2.4",
                "protocol": 42,
                "assets": {
                    "linux-x86_64": "https://example.com/latest"
                },
                "releases": {
                    "1.2.3": {
                        "notes": "ignored",
                        "protocol": 41,
                        "assets": {
                            "linux-x86_64": "https://example.com/archive"
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            manifest
                .release_for_version("1.2.3")
                .and_then(|release| release.protocol),
            Some(41)
        );
    }

    #[test]
    fn remote_update_manifest_does_not_inherit_latest_protocol_for_archived_assets() {
        let manifest: RemoteUpdateManifest = serde_json::from_str(
            r#"{
                "version": "1.2.4",
                "protocol": 42,
                "assets": {
                    "linux-x86_64": "https://example.com/latest"
                },
                "releases": {
                    "1.2.3": {
                        "notes": "ignored",
                        "assets": {
                            "linux-x86_64": "https://example.com/archive"
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            manifest
                .release_for_version("1.2.3")
                .and_then(|release| release.protocol),
            None
        );
    }

    #[test]
    fn remote_preview_manifest_falls_back_to_archived_exact_build_assets() {
        let manifest: RemotePreviewManifest = serde_json::from_str(
            r#"{
                "build_id": "2026-06-06-new",
                "protocol": 12,
                "assets": {
                    "linux-x86_64": {
                        "url": "https://example.com/new",
                        "sha256": "new"
                    }
                },
                "builds": {
                    "2026-06-02-old": {
                        "protocol": 11,
                        "assets": {
                            "linux-x86_64": {
                                "url": "https://example.com/old",
                                "sha256": "old"
                            }
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        let (protocol, assets) =
            preview_assets_for_build(&manifest, "2026-06-02-old").expect("archived build");
        let asset = assets.get("linux-x86_64").expect("asset");
        assert_eq!(protocol, 11);
        assert_eq!(asset.url(), "https://example.com/old");
        assert_eq!(asset.sha256(), Some("old"));
    }

    #[test]
    fn remote_live_handoff_uses_prepared_binary_identity() {
        let remote_herdr = RemoteHerdr::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let command = remote_herdr.executable.live_handoff_command(
            crate::session::DEFAULT_SESSION_NAME,
            19,
            "0.7.9",
        );
        assert!(command.contains("--expected-protocol 19"));
        assert!(command.contains("--expected-version 0.7.9"));
        assert!(!command.contains(&format!(
            "--expected-protocol {CURRENT_PROTOCOL} --expected-version {}",
            current_version()
        )));
    }

    #[test]
    fn install_source_description_uses_override_binary() {
        let platform = RemotePlatform {
            os: "linux",
            arch: "aarch64",
        };
        assert_eq!(
            install_source_description_for(&platform, Some(Path::new("/tmp/herdr-aarch64")), false),
            "HERDR_REMOTE_BINARY (/tmp/herdr-aarch64)"
        );
    }

    #[test]
    fn install_source_description_uses_local_binary_when_allowed() {
        let platform = RemotePlatform::local();

        assert_eq!(
            install_source_description_for(&platform, None, true),
            "the current local herdr binary"
        );
    }

    #[test]
    fn install_source_description_asks_for_fork_asset_when_local_binary_cannot_seed_remote() {
        let platform = RemotePlatform::local();

        assert_eq!(
            install_source_description_for(&platform, None, false),
            format!(
                "a manually supplied fork release for {}",
                platform.asset_key()
            )
        );
    }

    #[test]
    fn missing_cross_platform_sources_fail_with_manual_fork_guidance() {
        for platform in [
            RemotePlatform {
                os: "windows",
                arch: "x86_64",
            },
            RemotePlatform {
                os: "linux",
                arch: "unsupported-test-arch",
            },
        ] {
            let error = match resolve_install_source(&platform, None) {
                Err(error) => error,
                Ok(_) => panic!("unexpected install source"),
            };
            let message = error.to_string();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            assert!(message.contains("HERDR_REMOTE_BINARY"));
            assert!(message.contains("fork"));
            if platform.is_windows() {
                assert!(message.contains("ConPTY"));
            }
        }
    }

    #[test]
    fn windows_local_package_uses_supported_installer_channel_for_fork_builds() {
        assert_eq!(installer_channel("fork"), "stable");
        assert_eq!(installer_channel("stable"), "stable");
        assert_eq!(installer_channel("preview"), "preview");
    }

    #[test]
    fn resolve_install_source_uses_override_binary_without_temporary_cleanup() {
        let platform = RemotePlatform {
            os: "linux",
            arch: "aarch64",
        };
        let source = resolve_install_source(&platform, Some(PathBuf::from("/tmp/herdr-aarch64")))
            .expect("override source");
        assert_eq!(source.path, PathBuf::from("/tmp/herdr-aarch64"));
        assert!(source.temporary_dir.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_local_forward_endpoint_uses_private_state_dir() {
        let path = local_forward_socket_path("user@example.com", "work");
        assert!(path.starts_with(crate::platform::remote_private_temp_base()));
        assert!(path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("herdr-r-")));
    }

    #[cfg(unix)]
    fn remote_env_lock() -> &'static std::sync::Mutex<()> {
        static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| std::sync::Mutex::new(()))
    }

    #[cfg(unix)]
    fn socket_path_byte_len(path: &Path) -> usize {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().len()
    }

    #[cfg(unix)]
    #[test]
    fn local_forward_socket_path_uses_readable_name_when_it_fits() {
        let _guard = remote_env_lock().lock().unwrap();
        // Short target + session leave plenty of room — keep the human-
        // readable form so the socket path stays grep-friendly.
        let path = local_forward_socket_path("dev", "default");
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        assert!(
            filename.starts_with("herdr-remote-"),
            "expected readable name, got {filename}"
        );
        assert!(filename.contains("-dev-default."), "got {filename}");
        assert!(
            fits_unix_socket_path(&path),
            "socket path too long: {} ({} bytes)",
            path.display(),
            socket_path_byte_len(&path)
        );
    }

    #[cfg(unix)]
    #[test]
    fn local_forward_socket_path_fits_in_sun_path() {
        let _guard = remote_env_lock().lock().unwrap();
        // Worst case for the readable form: macOS-style 49-char TMPDIR +
        // max-length sanitized components. Should fall back to the hashed
        // short name, which fits under TMPDIR.
        let target = "longish-host.example.com";
        let session = "a-fairly-long-session-name-here";
        let path = local_forward_socket_path(target, session);
        assert!(
            fits_unix_socket_path(&path),
            "socket path too long for sun_path: {} ({} bytes)",
            path.display(),
            socket_path_byte_len(&path)
        );
    }

    #[cfg(unix)]
    #[test]
    fn local_forward_socket_path_falls_back_to_tmp_when_dir_is_long() {
        let _guard = remote_env_lock().lock().unwrap();
        // Force a TMPDIR long enough that even the hashed short name cannot
        // fit inside it. The fallback should drop to /tmp.
        let prior = std::env::var_os("TMPDIR");
        let long_dir = std::env::temp_dir().join("a".repeat(80));
        let _ = fs::create_dir_all(&long_dir);
        std::env::set_var("TMPDIR", &long_dir);

        let path = local_forward_socket_path("longish-host.example.com", "default");
        let fits = fits_unix_socket_path(&path);
        let parent = path.parent().map(Path::to_path_buf);
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();

        match prior {
            Some(v) => std::env::set_var("TMPDIR", v),
            None => std::env::remove_var("TMPDIR"),
        }
        let _ = fs::remove_dir_all(&long_dir);

        assert!(fits, "fallback path still overflows: {}", path.display());
        assert_eq!(parent.as_deref(), Some(Path::new("/tmp")));
        assert!(
            filename.starts_with("herdr-r-"),
            "expected hashed fallback, got {filename}"
        );
    }

    #[test]
    fn install_source_cleanup_removes_temporary_directory() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-install-source-cleanup-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).expect("create temp dir");
        let path = dir.join("herdr.tmp");
        fs::write(&path, b"test").expect("write temp file");

        InstallSource::temporary(path, dir.clone()).cleanup();

        assert!(!dir.exists());
    }
}
