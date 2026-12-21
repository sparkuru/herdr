//! Keep one OpenSSH process from direct interactive setup through the first bridge.

use super::{posix_base64_command, OwnedSshChild};
use base64::Engine as _;
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::process::{ChildStdin, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[cfg(all(test, unix))]
#[path = "single_ssh_tests.rs"]
mod tests;

const LIMIT: usize = 16 * 1024 * 1024;
const READY: &str = "herdr-posix-ready:1";

// posix_base64_command supplies the original stdin on fd 3. Only this loop
// reads it. A command sees EOF on stdin and an optional exact-size file on 3.
// Never feed uploads to a shell parser, even on early installer failure.
const DRIVER: &str = r#"
set -eu
umask 077
work=$(mktemp -d "${TMPDIR:-/tmp}/herdr-ssh.XXXXXXXX")
clean() { rm -f "$work/out" "$work/err" "$work/in"; rmdir "$work"; }
trap clean EXIT
trap 'exit 1' HUP INT TERM
if printf 'eA==' | base64 -d >/dev/null 2>&1; then decoder=-d; else decoder=-D; fi
printf '\nherdr-posix-ready:1\n'
while IFS=' ' read -r op size body <&3; do
    command=$(printf '%s' "$body" | base64 "$decoder")
    case "$op" in
        bridge)
            clean
            trap - EXIT HUP INT TERM
            exec /bin/sh -c "$command" <&3 3<&-
            ;;
        run)
            input=/dev/null
            if [ "$size" != 0 ]; then
                head -c "$size" <&3 >"$work/in"
                [ "$(wc -c <"$work/in" | tr -d ' ')" = "$size" ] || exit 74
                input=$work/in
            fi
            status=0
            /bin/sh -c "$command" </dev/null 3<"$input" >"$work/out" 2>"$work/err" || status=$?
            rm -f "$work/in"
            printf 'result %s %s %s\n' "$status" "$(wc -c <"$work/out")" "$(wc -c <"$work/err")"
            cat "$work/out" "$work/err"
            ;;
        *) exit 64 ;;
    esac
done
"#;

// cmd.exe has an 8191 character limit. Send the full Windows driver only
// after its loader has identified itself, before sending any requests.
const WINDOWS_DRIVER: &str = include_str!("windows_driver.ps1");
const WINDOWS_LOADER: &str = r#"
$ErrorActionPreference='Stop'
[Console]::Out.WriteLine()
[Console]::Out.WriteLine('herdr-windows-load:1')
[Console]::Out.Flush()
$source=[Convert]::FromBase64String([Console]::ReadLine())
& ([ScriptBlock]::Create([Text.Encoding]::UTF8.GetString($source)))
"#;

fn bootstrap_command() -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(
        WINDOWS_LOADER
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let windows =
        format!("powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}");
    // MSYS, Git Bash and Cygwin start in a POSIX shell on a Windows host.
    // Switch before framing any requests and retain the original input.
    let posix = posix_base64_command(&format!(
        "case $(uname -s) in MINGW*|MSYS*|CYGWIN*) exec {windows} <&3 3<&- ;; esac\n{DRIVER}"
    ));
    // POSIX interprets the escaped quote literally, executes sh and ignores
    // everything after #. PowerShell quotes the POSIX branch and stops at
    // the second #. cmd echoes through the final & and runs only the last
    // command. Both payloads are fixed, encoded scripts without user data.
    format!(r#"echo \" ; exec {posix} # " ; {windows} # & {windows}"#)
}

pub(super) struct Session {
    child: OwnedSshChild,
    pub(super) windows_arch: Option<String>,
}

impl Session {
    pub(super) fn start(mut command: Command) -> io::Result<Self> {
        let child = command
            .arg(bootstrap_command())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut session = Self {
            child: OwnedSshChild(child),
            windows_arch: None,
        };
        session.windows_arch = session.exchange(Duration::from_secs(120), |input, output| {
            let mut reader = io::BufReader::new(output.take(64 * 1024));
            let mut line = Vec::new();
            let mut loading = false;
            while reader.read_until(b'\n', &mut line)? != 0 {
                let marker = line.trim_ascii();
                if !loading && marker == READY.as_bytes() {
                    return Ok(None);
                }
                if !loading && marker == b"herdr-windows-load:1" {
                    let encoded = base64::engine::general_purpose::STANDARD.encode(WINDOWS_DRIVER);
                    writeln!(input, "{encoded}")?;
                    loading = true;
                } else if loading {
                    if let Some(arch) = marker.strip_prefix(b"herdr-windows-ready:1:") {
                        return Ok(Some(String::from_utf8_lossy(arch).into_owned()));
                    }
                }
                line.clear();
            }
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "SSH closed before remote setup was ready; check authentication and the remote shell",
            ))
        })?;
        Ok(session)
    }

    // A blocked read or upload must not outlive a failed setup. Reap only
    // our ssh child. Do not shut down any existing multiplex master.
    fn exchange<T>(
        &mut self,
        timeout: Duration,
        operation: impl FnOnce(&mut ChildStdin, &mut ChildStdout) -> io::Result<T>,
    ) -> io::Result<T> {
        let child = &mut self.child.0;
        let mut input = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("SSH channel closed"))?;
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("SSH channel closed"))?;
        let (done, wait) = mpsc::channel();
        let (result, timed_out) = std::thread::scope(|scope| {
            let process = &mut *child;
            let watchdog = scope.spawn(move || {
                if matches!(
                    wait.recv_timeout(timeout),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    let _ = process.kill();
                    return true;
                }
                false
            });
            let result = operation(&mut input, &mut output);
            let _ = done.send(());
            (result, watchdog.join().unwrap_or(true))
        });
        if timed_out {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "SSH operation timed out",
            ));
        }
        if result.is_ok() {
            child.stdin = Some(input);
            child.stdout = Some(output);
        }
        result.map_err(|err| {
            // Keep OpenSSH diagnostics on the terminal. A pipe can close
            // just before the process exits, so allow a bounded reap window.
            for _ in 0..10 {
                match child.try_wait() {
                    Ok(Some(status)) if status.code() == Some(255) => {
                        return io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "SSH connection failed (SSH exit 255); see the OpenSSH diagnostic above",
                        );
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                    _ => break,
                }
            }
            io::Error::new(
                io::ErrorKind::ConnectionAborted,
                format!("SSH connection failed: {err}"),
            )
        })
    }

    pub(super) fn execute(
        &mut self,
        script: &str,
        source: Option<&mut File>,
    ) -> io::Result<Output> {
        self.request("run", script, source)
    }

    pub(super) fn upload(&mut self, destination: &str, source: &mut File) -> io::Result<()> {
        let output = self.request("upload", destination, Some(source))?;
        if !output.status.success() {
            return Err(super::ssh_command_failed(
                "remote file transfer failed",
                &output,
            ));
        }
        Ok(())
    }

    fn request(&mut self, op: &str, script: &str, source: Option<&mut File>) -> io::Result<Output> {
        let timeout = if source.is_some() { 600 } else { 60 };
        self.exchange(Duration::from_secs(timeout), |input, output| {
            let size = match &source {
                Some(file) => file.metadata()?.len(),
                None => 0,
            };
            let body = base64::engine::general_purpose::STANDARD.encode(script);
            writeln!(input, "{op} {size} {body}")?;
            if let Some(file) = source {
                if io::copy(&mut file.take(size), input)? != size {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "short SSH upload",
                    ));
                }
            }
            read_result(output)
        })
    }

    pub(super) fn into_bridge(mut self, command: &str) -> io::Result<OwnedSshChild> {
        let body = base64::engine::general_purpose::STANDARD.encode(command);
        self.exchange(Duration::from_secs(10), |input, _| {
            writeln!(input, "bridge 0 {body}")
        })?;
        Ok(self.child)
    }
}

fn read_result(output: impl Read) -> io::Result<Output> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid SSH response frame");
    let mut reader = io::BufReader::new(output);
    let mut header = String::new();
    reader.by_ref().take(128).read_line(&mut header)?;
    let mut fields = header.split_ascii_whitespace();
    if !header.ends_with('\n') || fields.next() != Some("result") {
        return Err(invalid());
    }
    let mut number = || {
        fields
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(invalid)
    };
    let code = u8::try_from(number()?).map_err(|_| invalid())?;
    let out = number()?;
    let err = number()?;
    if fields.next().is_some() || out.saturating_add(err) > LIMIT {
        return Err(invalid());
    }
    let mut stdout = vec![0; out];
    let mut stderr = vec![0; err];
    reader.read_exact(&mut stdout)?;
    reader.read_exact(&mut stderr)?;
    #[cfg(unix)]
    let status =
        <ExitStatus as std::os::unix::process::ExitStatusExt>::from_raw(i32::from(code) << 8);
    #[cfg(windows)]
    let status =
        <ExitStatus as std::os::windows::process::ExitStatusExt>::from_raw(u32::from(code));
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}
