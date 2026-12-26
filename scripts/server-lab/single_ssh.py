"""Check that a password-only remote attach asks for the password once.

Run on lab-aio from the checkout against an existing ``herdr-lab:linux`` image::

    python3 scripts/server-lab/single_ssh.py "$RUN"

The private RUN directory must contain the x86_64 ``herdr`` build under test.
The script creates and verifies one fresh ``full`` device through
``devices.py`` and always destroys it again. A temporary client container uses
native OpenSSH with the device's pinned host key, no key, agent or connection
multiplexing, and ``HERDR_REMOTE_POSIX_SINGLE_SSH=1``. A one-time password is
generated in memory and passed only through pipes and a PTY, so it is never
written to a file, a log or a command line. Its only on-disk trace is the
ephemeral shadow entry in the disposable device, which is destroyed at the end.

Only a sanitized JSON summary is written to the private RUN directory.
"""

from __future__ import annotations

import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import re
import secrets
import select
import struct
import subprocess
import termios
import time

import devices


PROFILE = "full"
CLIENT_IMAGE = "herdr-lab:linux"
CLIENT_BINARY = "/usr/local/bin/herdr"
SWITCH = "HERDR_REMOTE_POSIX_SINGLE_SSH"
ROWS, COLUMNS = 40, 130
ATTACH_TIMEOUT = 90.0
SETTLE = 2.0
BUFFER_LIMIT = 256 * 1024
PROMPT = re.compile(rb"password:", re.IGNORECASE)
TUI_MARKER = b"\x1b[?1049h"
ANSI = re.compile(rb"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07]*(?:\x07|\x1b\\)")
CONTAINER_ID = re.compile(r"[a-f0-9]{64}")

# The password reaches chpasswd on stdin only; it is never an argument.
SSHD_PASSWORD_ONLY = """\
pid="$(cat /run/sshd.pid 2>/dev/null || true)"
test -n "$pid"
kill "$pid"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 50 ]; do
    sleep 0.1
    i=$((i+1))
done
if kill -0 "$pid" 2>/dev/null; then kill -9 "$pid"; fi
sleep 0.2
exec /usr/sbin/sshd \
    -o PasswordAuthentication=yes \
    -o KbdInteractiveAuthentication=no \
    -o PubkeyAuthentication=no \
    -o AuthenticationMethods=password \
    -o AllowUsers=tester
"""

SSH_CONFIG = """\
Host {alias}
    HostName 127.0.0.1
    Port {port}
    User tester
    HostKeyAlias {alias}
    UserKnownHostsFile /root/.ssh/known_hosts
    GlobalKnownHostsFile /dev/null
    StrictHostKeyChecking yes
    UpdateHostKeys no
    IdentityAgent none
    IdentityFile none
    IdentitiesOnly yes
    PubkeyAuthentication no
    PreferredAuthentications password
    PasswordAuthentication yes
    KbdInteractiveAuthentication no
    GSSAPIAuthentication no
    HostbasedAuthentication no
    ControlMaster no
    ControlPath none
    ControlPersist no
    ForwardAgent no
    ForwardX11 no
    BatchMode no
    ConnectTimeout 5
    ServerAliveInterval 15
    ServerAliveCountMax 3
"""

NATIVE_SSH = """\
test "$(command -v ssh)" = /usr/bin/ssh
test "$(head -c 4 /usr/bin/ssh | od -An -tx1 | tr -d ' \\n')" = 7f454c46
"""


class HarnessError(RuntimeError):
    """Raised when the acceptance contract is not met."""


def require(condition: bool, message: str) -> None:
    """Stop with a concise message when a contract is not met."""
    if not condition:
        raise HarnessError(message)


def describe(error: BaseException) -> str:
    """Return a short single-line description without captured output."""
    text = re.sub(r"\s+", " ", f"{type(error).__name__}: {error}").strip()
    return text[:400]


def cmd(*args: object, input_text: str | None = None, timeout: int = 60,
        check: bool = True) -> subprocess.CompletedProcess[str]:
    """Run one local command with a timeout and without a shell."""
    result = subprocess.run([str(arg) for arg in args], input=input_text,
                            capture_output=True, text=True, timeout=timeout)
    if check and result.returncode:
        raise HarnessError(f"command failed ({result.returncode}): {args[0]}")
    return result


def digest(path: Path) -> str:
    """Return the SHA-256 digest of a local file."""
    value = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            value.update(block)
    return value.hexdigest()


def device_action(action: str, run: Path, timeout: int = 900) -> dict | None:
    """Drive the existing device lifecycle API and decode its manifest."""
    result = cmd("python3", Path(__file__).with_name("devices.py"), action, run,
                 timeout=timeout)
    if action == "destroy":
        return None
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise HarnessError(f"devices.py {action} returned invalid JSON") from error


def client_exec(client: str, *args: str, timeout: int = 60,
                check: bool = True) -> subprocess.CompletedProcess[str]:
    """Run a command inside the disposable client container."""
    return cmd("docker", "exec", client, *args, timeout=timeout, check=check)


def create_client(device: dict) -> str:
    """Start the temporary client container owned by this device."""
    client = cmd("docker", "run", "-d", "--init", "--network=host",
                 "--label", f"dev.herdr.lab.client={device['id']}",
                 CLIENT_IMAGE, "sleep", "infinity", timeout=120).stdout.strip()
    require(CONTAINER_ID.fullmatch(client) is not None,
            "Unexpected client container ID")
    return client


def prepare_client(client: str, run: Path, report: Path, device: dict) -> dict:
    """Install the binary, pinned host key and password-only SSH config."""
    folder = run / PROFILE
    alias = device["alias"]
    (report / "config").write_text(SSH_CONFIG.format(alias=alias, port=device["port"]))
    (report / "known_hosts").write_text((folder / "known_hosts").read_text())
    client_exec(client, "mkdir", "-p", "/root/.ssh", "/root/.herdr/config",
                "/root/.herdr-dev/config", "/root/.config/herdr")
    cmd("docker", "cp", run / "herdr", f"{client}:{CLIENT_BINARY}", timeout=600)
    cmd("docker", "cp", report / "config", f"{client}:/root/.ssh/config")
    cmd("docker", "cp", report / "known_hosts", f"{client}:/root/.ssh/known_hosts")
    client_exec(client, "chmod", "755", CLIENT_BINARY)
    client_exec(client, "chmod", "600", "/root/.ssh/config")
    client_exec(client, "sh", "-ec",
                "printf '%s\\n' 'onboarding = false' > /root/.herdr/config/config.toml && "
                "cp /root/.herdr/config/config.toml /root/.herdr-dev/config/config.toml && "
                "cp /root/.herdr/config/config.toml /root/.config/herdr/config.toml")
    client_hash = client_exec(client, "sha256sum", CLIENT_BINARY,
                              timeout=300).stdout.split()[0]
    require(client_hash == device["sha256"],
            "Client binary differs from the device binary")
    host_hash = client_exec(client, "sha256sum",
                            "/root/.ssh/known_hosts").stdout.split()[0]
    require(host_hash == digest(folder / "known_hosts"),
            "Pinned host key changed in transit")
    require(client_exec(client, "sh", "-ec", NATIVE_SSH, check=False).returncode == 0,
            "Native OpenSSH executable not found at /usr/bin/ssh")
    ssh_version = client_exec(client, "ssh", "-V", check=False).stderr.strip()
    version = client_exec(client, CLIENT_BINARY, "--version", check=False)
    lines = (version.stdout or version.stderr).strip().splitlines()
    return {"open_ssh": ssh_version, "herdr_version": lines[0] if lines else None}


def configure_password(device: dict, password: str) -> None:
    """Set the one-time password and restart the device SSH service."""
    container = device["id"]
    cmd("docker", "exec", "-i", container, "chpasswd",
        input_text=f"tester:{password}\n", timeout=30)
    cmd("docker", "exec", container, "sh", "-ec", SSHD_PASSWORD_ONLY, timeout=30)


def assert_password_only(client: str, alias: str) -> str:
    """Confirm the target advertises password as its only method."""
    result = client_exec(client, "env", "-i", "HOME=/root",
                         "PATH=/usr/local/bin:/usr/bin:/bin",
                         "ssh", "-F", "/root/.ssh/config",
                         "-o", "BatchMode=yes", alias, "true",
                         check=False, timeout=30)
    detail = (result.stderr or "") + (result.stdout or "")
    match = re.search(r"Permission denied \(([^)]*)\)", detail)
    require(result.returncode != 0 and match is not None
            and match.group(1) == "password",
            "Unexpected non-interactive SSH result: "
            + (f"methods={match.group(1)}" if match else "no methods reported"))
    return match.group(1)


def inspect_ssh(client: str) -> dict:
    """Record live SSH client processes and any multiplexing options."""
    listing = cmd("docker", "top", client, "-ww", "-eo", "args", timeout=15).stdout
    lines = [line for line in listing.splitlines()
             if line.split() and line.split()[0].rsplit("/", 1)[-1] == "ssh"]
    multiplexing = any(
        token.startswith(("ControlMaster=", "ControlPath=", "ControlPersist="))
        for line in lines for token in line.split())
    return {"ssh_processes": len(lines), "multiplexing_options": multiplexing}


def attach(client: str, alias: str, password: str) -> dict:
    """Drive one interactive attach through a PTY and count password prompts."""
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ,
                    struct.pack("HHHH", ROWS, COLUMNS, 0, 0))
        attributes = termios.tcgetattr(slave)
        attributes[3] &= ~termios.ECHO
        termios.tcsetattr(slave, termios.TCSANOW, attributes)
        environment = ["HOME=/root", "PATH=/usr/local/bin:/usr/bin:/bin",
                       "TERM=xterm-256color", "LANG=C.UTF-8", f"{SWITCH}=1"]
        process = subprocess.Popen(
            ["docker", "exec", "-it", client, "env", "-i", *environment,
             CLIENT_BINARY, "--remote", alias],
            stdin=slave, stdout=slave, stderr=slave)
    except BaseException:
        os.close(slave)
        os.close(master)
        raise
    os.close(slave)

    secret = password.encode()
    window = bytearray()
    prompts = 0
    prompts_at_tui = 0
    sent = 0
    tui_seen = False
    tui_at = None
    ssh_info: dict = {}
    started = time.monotonic()
    try:
        while time.monotonic() - started < ATTACH_TIMEOUT:
            readable, _, _ = select.select([master], [], [], 0.25)
            if readable:
                try:
                    chunk = os.read(master, 65536)
                except OSError:
                    break
                if not chunk:
                    break
                window.extend(chunk)
                del window[:-BUFFER_LIMIT]
                found = len(PROMPT.findall(ANSI.sub(b"", bytes(window))))
                if found > prompts:
                    prompts = found
                    if not tui_seen:
                        if sent == 0:
                            os.write(master, secret + b"\n")
                            sent = 1
                        else:
                            break
                if TUI_MARKER in window and not tui_seen:
                    tui_seen = True
                    tui_at = time.monotonic()
                    prompts_at_tui = prompts
                    ssh_info = inspect_ssh(client)
            elif process.poll() is not None:
                break
            if tui_seen and time.monotonic() - tui_at >= SETTLE:
                break
        alive = process.poll() is None
        status = process.poll()
    finally:
        if process.poll() is None:
            process.kill()
        try:
            process.wait(timeout=15)
        except subprocess.TimeoutExpired:
            pass
        try:
            os.close(master)
        except OSError:
            pass
    return {
        "password_prompts": prompts,
        "tui_seen": tui_seen,
        "tui_seconds": round(tui_at - started, 1) if tui_at else None,
        "prompts_after_tui": max(0, prompts - prompts_at_tui) if tui_seen else 0,
        "client_alive_at_end": alive,
        "client_exit_status": status,
        **ssh_info,
    }


def remote_servers(container: str) -> int:
    """Count Herdr server processes on the disposable device."""
    listing = cmd("docker", "top", container, "-eo", "args", timeout=15).stdout
    return sum(1 for line in listing.splitlines() if "herdr server" in line)


def run_check(run: Path) -> int:
    """Run the acceptance check and return its process status."""
    devices.validate_run(run)
    folder = run / PROFILE
    require(not folder.exists() and not folder.is_symlink(),
            f"Already present: {folder}")
    binary = run / "herdr"
    require(binary.is_file() and not binary.is_symlink(),
            f"Missing regular file: {binary}")

    report = run / f"single-ssh-{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}"
    report.mkdir(mode=0o700)
    summary: dict = {
        "schema": 1,
        "profile": PROFILE,
        "platform": "Linux x86_64 Docker guest",
        "client_image": CLIENT_IMAGE,
        "switch": {"name": SWITCH, "value": "1"},
        "evidence": str(report),
        "result": "failed",
    }
    device = None
    client = None
    started = time.monotonic()
    try:
        device = device_action("create", run)
        device_action("verify", run)
        require(device.get("address") == "127.0.0.1",
                "Device is not bound to loopback")
        password = secrets.token_hex(16)
        summary.update(
            device_image=device.get("image"),
            device_cpu=device.get("cpu"),
            address=device.get("address"),
            port=device.get("port"),
            binary_sha256=device.get("sha256"),
        )
        client = create_client(device)
        summary.update(prepare_client(client, run, report, device))
        configure_password(device, password)
        summary["advertised_methods"] = assert_password_only(client, device["alias"])
        facts = attach(client, device["alias"], password)
        summary.update(facts)
        require(facts["password_prompts"] == 1,
                f"Expected one password prompt, saw {facts['password_prompts']}")
        require(facts["tui_seen"], "Herdr TUI did not appear before the deadline")
        require(facts["prompts_after_tui"] == 0,
                f"Saw {facts['prompts_after_tui']} password prompt(s) after the TUI appeared")
        require(facts["client_alive_at_end"],
                "Herdr client exited before the TUI settled")
        require(facts.get("ssh_processes", 0) >= 1,
                "No SSH process observed while the TUI ran")
        require(not facts.get("multiplexing_options", False),
                "SSH multiplexing was active; the prompt count is not attributable")
        servers = remote_servers(device["id"])
        summary["remote_server_processes"] = servers
        require(servers >= 1, "No remote Herdr server process was running")
        summary["result"] = "passed"
    except Exception as error:
        summary["error"] = describe(error)
    finally:
        cleanup: dict = {}
        if client is not None:
            try:
                cmd("docker", "rm", "-f", client, timeout=120)
                cleanup["client"] = "removed"
            except Exception as error:
                cleanup["client"] = describe(error)
        if device is not None:
            try:
                device_action("destroy", run, timeout=300)
                cleanup["device"] = "destroyed"
            except Exception as error:
                cleanup["device"] = describe(error)
        summary["cleanup"] = cleanup
        summary["duration_seconds"] = round(time.monotonic() - started, 1)
        if any(value not in ("removed", "destroyed")
               for value in cleanup.values()):
            summary["result"] = "failed"
            summary.setdefault("error", "cleanup failed")
        (report / "summary.json").write_text(
            json.dumps(summary, indent=2, sort_keys=True) + "\n")
        print(json.dumps(summary, sort_keys=True), flush=True)
    return 0 if summary["result"] == "passed" else 1


def main() -> int:
    """Parse the private RUN directory and run the check."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path,
                        help="private /opt/herdr-workspace/lab/run-* directory")
    args = parser.parse_args()
    try:
        return run_check(args.run)
    except SystemExit as error:  # devices.validate_run reports its contract this way
        print(f"failed: {error}", flush=True)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
