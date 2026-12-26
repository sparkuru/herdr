"""Exercise native Linux SSH authentication against one disposable lab device.

Use a private server-lab RUN with a candidate named herdr. Each invocation
owns a fresh device and client. Only sanitized evidence leaves the containers.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import subprocess
import time

import devices


CLIENT_IMAGE = "herdr-lab:linux"
CLIENT_BINARY = "/usr/local/bin/herdr"
SWITCH = "HERDR_REMOTE_POSIX_SINGLE_SSH"
KEY = "./\u6d4b\u8bd5 key"
SOCKET = "/root/lab-agent.sock"
KNOWN = "/root/.ssh/known_hosts"
LOG = "/run/herdr-lab.log"

SSH_CONFIG = """\
Host {alias}
    HostName 127.0.0.1
    Port {port}
    User tester
    HostKeyAlias {alias}
    UserKnownHostsFile /root/.ssh/known_hosts
    GlobalKnownHostsFile /dev/null
    StrictHostKeyChecking ask
    HostKeyAlgorithms ssh-ed25519
    UpdateHostKeys no
    PubkeyAuthentication {publickey}
    PreferredAuthentications {methods}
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
    """Report only code locations and numeric exit status, never exception text."""
    locations = []
    trace = error.__traceback__
    while trace is not None:
        code = trace.tb_frame.f_code
        if trace.tb_frame.f_globals is globals() or trace.tb_frame.f_globals is vars(devices):
            locations.append(f"{Path(code.co_filename).name}:{trace.tb_lineno} {code.co_name}")
        trace = trace.tb_next
    kind = type(error).__name__
    if isinstance(error, subprocess.CalledProcessError):
        kind += f" (exit {error.returncode})"
    return " > ".join([*locations, kind])


def cmd(*args: object, input_text: str | None = None, timeout: int = 60,
        check: bool = True) -> subprocess.CompletedProcess[str]:
    """Run one local command with a timeout and without a shell."""
    result = subprocess.run([str(arg) for arg in args], input=input_text,
                            capture_output=True, text=True, timeout=timeout)
    if check and result.returncode:
        raise subprocess.CalledProcessError(result.returncode, "<redacted>")
    return result


def digest(path: Path) -> str:
    """Return the SHA-256 digest of a local file."""
    value = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            value.update(block)
    return value.hexdigest()


def client_exec(client: str, *args: str, timeout: int = 60,
                check: bool = True) -> subprocess.CompletedProcess[str]:
    """Run a command inside the disposable client container."""
    return cmd("docker", "exec", client, *args, timeout=timeout, check=check)


def create_client(device: dict) -> str:
    """Start the temporary client container owned by this device."""
    client = cmd("docker", "run", "-d", "--init", "--network=host",
                 "--label", f"{devices.LABEL}.client={device['id']}",
                 CLIENT_IMAGE, "sleep", "infinity", timeout=120).stdout.strip()
    require(re.fullmatch(r"[a-f0-9]{64}", client) is not None,
            "Unexpected client container ID")
    return client


def feed(container: str, data: str, *args: str) -> None:
    """Keep credentials out of argv and diagnostic output."""
    cmd("docker", "exec", "-i", container, *args, input_text=data, timeout=30)


def prepare(client: str, folder: Path, device: dict, methods: str, secret: str,
            timeout_check: bool = False) -> dict:
    """Pin the client to the verified loopback device and restrict its listener."""
    server = device["id"]
    binary = folder.parent / "herdr"
    client_exec(client, "mkdir", "-p", "/root/.ssh")
    cmd("docker", "cp", binary, f"{client}:{CLIENT_BINARY}", timeout=600)
    client_exec(client, "chmod", "755", CLIENT_BINARY)
    actual = client_exec(client, "sha256sum", CLIENT_BINARY).stdout.split()[0]
    require(actual == digest(binary) and device["sha256"] in (None, actual),
            "Candidate digest mismatch")
    client_exec(client, "sh", "-ec", NATIVE_SSH)
    config = SSH_CONFIG.format(alias=device["alias"], port=device["port"],
                               methods=methods, publickey="yes" if "publickey" in methods else "no")
    feed(client, config, "sh", "-ec", "umask 077; cat > /root/.ssh/config")
    client_exec(client, "sh", "-ec", """
        for dir in /root/.herdr/config /root/.herdr-dev/config /root/.config/herdr; do
            mkdir -p "$dir"
            printf '%s\\n' 'onboarding = false' '[remote]' 'manage_ssh_config = false' > "$dir/config.toml"
        done
    """)
    if "publickey" in methods:
        # No controlling terminal on docker exec -i. Only the public half leaves the client.
        phrase = secret if methods == "publickey" else ""
        feed(client, f"{phrase}\n{phrase}\n", "ssh-keygen", "-q", "-t", "ed25519", "-f", KEY)
        public = client_exec(client, "cat", KEY + ".pub").stdout
        feed(server, public, "sh", "-ec", "cat > /etc/ssh/test.pub; chmod 644 /etc/ssh/test.pub")
    feed(server, f"tester:{secrets.token_hex(24) if methods == 'publickey' else secret}\n", "chpasswd")
    devices.inspect_device(folder, device)
    client_exec(server, "sh", "-ec", """
        pid=$(cat /run/sshd.pid)
        test "$(cat /proc/$pid/comm)" = sshd
        kill "$pid"
        for i in $(seq 1 50); do test -f /run/sshd.pid || break; sleep 0.05; done
        test ! -f /run/sshd.pid
        methods=$1
        log=$2
        shift 2
        exec /usr/sbin/sshd -E "$log" "$@" -o LogLevel=VERBOSE -o AllowUsers=tester \
            -o PasswordAuthentication=yes -o KbdInteractiveAuthentication=no \
            -o AuthorizedKeysFile=/etc/ssh/test.pub -o "AuthenticationMethods=$methods"
    """, "listener", methods, LOG, *(("-o", "LoginGraceTime=180") if timeout_check else ()))
    version = client_exec(client, CLIENT_BINARY, "--version")
    return dict(binary_sha256=actual, herdr_version=(version.stdout or version.stderr).strip(),
                open_ssh=client_exec(client, "ssh", "-V").stderr.strip())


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


def process_commands(container: str) -> list[list[str]]:
    """Docker needs the PID column to select processes belonging to the container."""
    listing = cmd("docker", "top", container, "-ww", "-eo", "pid,args", timeout=15).stdout
    rows = listing.splitlines()
    require(bool(rows) and rows[0].split()[:1] == ["PID"], "Missing process header")
    commands = []
    for row in rows[1:]:
        fields = row.split()
        require(len(fields) >= 2 and fields[0].isdigit(), "Malformed process row")
        commands.append(fields[1:])
    # Both lab containers always have an init and a long-lived sleep process.
    require(bool(commands), "Empty process inventory")
    return commands


def inspect_ssh(client: str) -> dict:
    """Record live SSH client processes and any multiplexing options."""
    lines = [argv for argv in process_commands(client) if Path(argv[0]).name == "ssh"]
    multiplexing = any(
        token.startswith(("ControlMaster=", "ControlPersist=", "ControlPath="))
        and token not in ("ControlMaster=no", "ControlPersist=no", "ControlPath=none")
        for argv in lines for token in argv[1:])
    return {"ssh_processes": len(lines), "multiplexing_options": multiplexing}


def completed_logins(log: str) -> list[tuple[str, str]]:
    """Return the final method and source port, excluding key probes and partial MFA."""
    # VERBOSE also logs "Accepted key ... found at ..." before signature verification.
    return re.findall(r"^Accepted (\S+) for tester from \S+ port ([0-9]+)\b", log, re.M)


class Probe:
    """Drive the isolated client's real terminal without retaining screen contents."""

    def __init__(self, client: str, device: dict, folder: Path, summary: dict) -> None:
        self.client = client
        self.server = device["id"]
        self.alias = device["alias"]
        self.pin = (folder / "known_hosts").read_text()
        self.fingerprint = cmd("ssh-keygen", "-lf", folder / "known_hosts").stdout.split()[1]
        self.summary = summary
        self.remote = ["--remote", self.alias]
        self.cwd = self.run("pwd")

    def run(self, *args: str) -> str:
        return client_exec(self.client, *args, timeout=15).stdout.strip()

    def log(self) -> str:
        return client_exec(self.server, "cat", LOG).stdout

    def set_trust(self, text: str) -> None:
        feed(self.client, text, "sh", "-ec", "umask 077; cat > /root/.ssh/known_hosts")

    def trust(self) -> str:
        return self.run("sha256sum", KNOWN).split()[0]

    def status(self, args: list[str], error: str = "", agent: bool = False) -> None:
        """Require a single JSON response and unchanged host trust."""
        before = self.trust()
        env = ["env", f"SSH_AUTH_SOCK={SOCKET}"] if agent else []
        result = client_exec(self.client, *env, CLIENT_BINARY, *args, "status", "--json",
                             check=False, timeout=30)
        require(before == self.trust(), "Status changed host trust")
        require(not re.search(r"(password|passphrase for key .*):\s*$", result.stderr, re.I | re.M),
                "Interactive authentication during status")
        data = json.loads(result.stdout)
        require(data["target"]["host"] == self.alias, "Wrong status destination")
        if error:
            require(result.returncode == 1 and error in data["error"].lower(),
                    f"Expected status error: {error}")
        else:
            require(result.returncode == 0 and data["target"]["compatible"]
                    and data["target"]["version"] and data["server"]["running"],
                    "Agent status did not reach running server")
        self.summary.setdefault("status", []).append(error or data["target"]["version"])

    def start(self, *args: str) -> None:
        command = "tmux set-option -w remain-on-exit on; exec " + shlex.join(args)
        self.run("tmux", "new-session", "-d", "-c", self.cwd, "-s", "lab",
                 "-x", "180", "-y", "45", command)

    def close(self) -> None:
        self.run("tmux", "kill-session", "-t", "lab")

    def frame(self) -> str:
        return self.run("tmux", "capture-pane", "-p", "-t", "lab")

    def wait(self, pattern: str, stage: str, timeout: int = 20) -> re.Match[str]:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            match = re.search(pattern, self.frame(), re.I)
            if match:
                return match
            time.sleep(0.12)
        raise HarnessError(f"Timed out waiting for {stage}")

    def exited(self, success: bool = False) -> None:
        for _ in range(60):
            state = self.run("tmux", "display-message", "-p", "-t", "lab",
                             "#{pane_dead}:#{pane_dead_status}:#{pane_dead_signal}")
            if state.startswith("1:"):
                require((state.split(":")[1] == "0") == success, "Unexpected pane result")
                self.close()
                return
            time.sleep(0.15)
        raise HarnessError("Terminal command did not exit")

    def send_secret(self, secret: str) -> None:
        feed(self.client, secret, "tmux", "load-buffer", "-")
        self.run("tmux", "paste-buffer", "-d", "-t", "lab")
        self.run("tmux", "send-keys", "-t", "lab", "Enter")

    def trust_checks(self, folder: Path, extra: bool) -> None:
        """Use a mismatched disposable public key, never change the host's key."""
        self.set_trust("")
        self.status(self.remote, "host key failure")
        self.set_trust(f"{self.alias} {(folder / 'key.pub').read_text()}")
        self.status(self.remote, "host key failure")
        if extra:
            before = self.trust()
            self.start(CLIENT_BINARY, *self.remote)
            self.wait("REMOTE HOST IDENTIFICATION HAS CHANGED", "changed key rejection")
            self.exited()
            require(before == self.trust(), "Changed key was accepted")
            self.summary["changed_key_blocked"] = True
        self.set_trust("")
        self.start(CLIENT_BINARY, *self.remote)
        self.answer_trust("no")
        self.exited()
        require(not self.run("cat", KNOWN), "Refused host key was stored")
        self.summary["first_refusal"] = True

    def answer_trust(self, answer: str) -> None:
        self.wait("yes/no", "host key prompt")
        frame = self.frame()
        require(self.alias in frame and self.fingerprint in frame, "Host identity mismatch")
        self.run("tmux", "send-keys", "-t", "lab", answer, "Enter")

    def negatives(self) -> None:
        """Perform exactly one known-bad attempt and a separate cancellation."""
        config = self.run("cat", "/root/.ssh/config") + "\n"
        feed(self.client, config + "    NumberOfPasswordPrompts 1\n",
             "sh", "-ec", "cat > /root/.ssh/config")
        for cancel in (False, True):
            self.summary["stage"] = "cancel" if cancel else "wrong_password"
            self.start(CLIENT_BINARY, *self.remote)
            self.wait("password:$", "password prompt")
            if cancel:
                self.run("tmux", "send-keys", "-t", "lab", "C-c")
            else:
                self.send_secret(secrets.token_hex(12))
                self.wait("Permission denied", "wrong password rejection")
            self.exited()
            require(self.log().count("Failed password for tester ") == 1,
                    "Unexpected number of failed password attempts")
            self.summary["cancelled" if cancel else "wrong_password_rejected"] = True
        require(not completed_logins(self.log()), "Negative test authenticated")
        feed(self.client, config, "sh", "-ec", "cat > /root/.ssh/config")

    def agent_checks(self, secret: str) -> None:
        """Load the encrypted identity in a fresh client-only agent."""
        self.close()
        self.run("ssh-agent", "-a", SOCKET, "-s")
        self.start("env", f"SSH_AUTH_SOCK={SOCKET}", "ssh-add", KEY)
        self.wait("passphrase.*:$", "ssh-add passphrase")
        self.send_secret(secret)
        self.exited(True)
        for args in (self.remote, ["-i", KEY, *self.remote], [*self.remote, "-i", KEY]):
            before = completed_logins(self.log())
            self.status(args, agent=True)
            after = completed_logins(self.log())
            require(after[:len(before)] == before and len(after) > len(before)
                    and all(method == "publickey" for method, _ in after),
                    "No public-key authentication for agent status")
            self.summary["total_publickey_logins"] = len(after)
        self.summary["agent_status_checks"] = 3

    def attach(self, args: argparse.Namespace, secret: str, first: bool) -> bool:
        """Approve only a verified host and the empty device's exact install prompt."""
        launch = ["env"]
        if args.saved_check:
            launch.append("HERDR_HOME=/root/.herdr")
        if args.baseline:
            launch.append(f"{SWITCH}=0")
        if args.profile == "empty":
            launch.append(f"HERDR_REMOTE_BINARY={CLIENT_BINARY}")
        launch.extend([CLIENT_BINARY, *self.remote])
        if args.key_agent or args.mfa_reconnect:
            launch.extend(["-i", KEY])
        self.summary["stage"] = "saved_attach" if args.saved_check else (
            "first_attach" if first else "manual_reattach")
        self.start(*launch)
        if first:
            self.answer_trust("yes")
        prompt = r"passphrase for key .*:$" if args.key_agent else r"password:$"
        self.wait(prompt, "interactive authentication")
        self.summary["stage"] = "verify_trust"
        require(self.fingerprint in self.run("ssh-keygen", "-lf", KNOWN),
                "Stored host key mismatch")
        if args.saved_check:
            info = inspect_ssh(self.client)
            require(info["ssh_processes"] == 1 and not info["multiplexing_options"],
                    "Expected one interactive SSH transport before metadata negotiation")
            self.summary["initial_ssh_verified"] = True
            self.run("test", "-f", "/root/bootstrap-observed")
        self.send_secret(secret)
        field = "passphrase_prompts" if args.key_agent else "password_prompts"
        self.summary[field] = self.summary.get(field, 0) + 1
        self.summary["stage"] = "wait_for_shell"
        confirmed = False
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            frame = self.frame()
            if args.saved_check and self.run("tmux", "display-message", "-p", "-t", "lab",
                                             "#{pane_dead}") == "1":
                self.summary["saved_client_exited"] = True
                self.summary["authentication_rejected"] = bool(re.search(
                    r"authentication failure|Permission denied \(password\)", self.frame(), re.I))
                raise HarnessError("Saved endpoint attach exited before the remote shell")
            if re.search(prompt, frame, re.I):
                # OpenSSH may still be displaying the first prompt while authenticating.
                if len(re.findall(prompt, frame, re.I | re.M)) > 1:
                    self.summary[field] += 1
                    require(args.baseline, "Repeated authentication prompt")
                    return False
            elif "[Y/n]" in frame and not confirmed:
                self.summary["stage"] = "install"
                require(args.profile == "empty" and "Install " in frame
                        and f"host={self.alias} user=tester" in frame, "Unexpected install prompt")
                self.run("tmux", "send-keys", "-t", "lab", "y", "Enter")
                confirmed = True
            elif self.alias + ":" in frame and self.run(
                    "tmux", "display-message", "-p", "-t", "lab", "#{alternate_on}") == "1":
                break
            time.sleep(0.15)
        else:
            raise HarnessError("No remote shell after authentication")
        require(confirmed == (args.profile == "empty"), "Missing installation confirmation")
        self.summary["install_confirmed"] = confirmed
        self.summary["stage"] = "remote_hostname"
        self.run("tmux", "send-keys", "-t", "lab", "echo HERDR-LAB-$(hostname)", "Enter")
        self.wait("HERDR-LAB-" + self.alias, "remote hostname")
        self.summary.update(tui_seen=True, remote_hostname=self.alias, stage="inspect_ssh")
        time.sleep(2)
        require(not re.search(prompt, self.frame(), re.I), "Authentication resumed after TUI")
        info = inspect_ssh(self.client)
        self.summary.update(info)
        require(info["ssh_processes"] == 1 and not info["multiplexing_options"],
                "Expected one live non-multiplexed SSH process")
        return True

    def reconnect(self, args: argparse.Namespace, secret: str) -> None:
        """Cut only the dedicated client's sole SSH process and prove live continuity."""
        token = secrets.token_hex(8)
        self.run("tmux", "send-keys", "-t", "lab", f"lab_state={token}; echo BEFORE-$$", "Enter")
        pid = self.wait(r"BEFORE-(\d+)", "original shell PID")[1]
        self.run("sh", "-ec", """
            for f in /proc/[0-9]*/comm; do
                if [ "$(cat "$f" 2>/dev/null)" = ssh ]; then
                    pid=$(basename "$(dirname "$f")")
                    set -- "$@" "$pid"
                fi
            done
            test "$#" = 1
            test "$(readlink /proc/$1/exe)" = /usr/bin/ssh
            kill -KILL "$1"
        """)
        notice = self.wait("after disconnect|lost connection to remote Herdr|remote bridge failed|connection lost",
                           "disconnect notice")[0]
        self.close()
        self.attach(args, secret, False)
        self.summary["stage"] = "shell_continuity"
        self.run("tmux", "send-keys", "-t", "lab", "echo AFTER-$$-$lab_state", "Enter")
        self.wait(f"AFTER-{pid}-{token}", "live shell variable")
        self.summary.update(shell_pid=int(pid), disconnect_notice=notice)

    def timeout_check(self) -> None:
        """Leave the password unanswered and distinguish the client watchdog from sshd."""
        self.summary.update(stage="timeout_prompt", login_grace_seconds=180)
        trust = self.trust()
        started = time.monotonic()
        self.start(CLIENT_BINARY, *self.remote)
        self.wait("password:$", "unanswered password")
        self.summary.update(stage="timeout_watchdog", password_prompts=1, password_entries=0)
        require(inspect_ssh(self.client)["ssh_processes"] == 1, "Missing waiting SSH client")
        # The unanswered tty prompt has no newline. A dead pane can redraw over
        # the error on that same row. Match the PTY stream before emulation and
        # retain only a boolean marker, never terminal contents.
        diagnostic = "error: SSH operation timed out"
        marker = "/root/watchdog-observed"
        self.run("tmux", "pipe-pane", "-O", "-t", "lab",
                 f"grep -aFq -- {shlex.quote(diagnostic)} && touch {marker}")
        require(self.run("tmux", "display-message", "-p", "-t", "lab", "#{pane_pipe}") == "1",
                "Missing watchdog observer")
        time.sleep(max(0, started + 115 - time.monotonic()))
        require(inspect_ssh(self.client)["ssh_processes"] == 1 and self.frame().lower().endswith("password:"),
                "Authentication did not remain pending")
        self.summary["pending_at_115"] = True
        while True:
            dead, status, signal = self.run(
                "tmux", "display-message", "-p", "-t", "lab",
                "#{pane_dead}:#{pane_dead_status}:#{pane_dead_signal}").split(":")
            if dead == "1" or time.monotonic() >= started + 145:
                break
            time.sleep(0.15)
        elapsed = time.monotonic() - started
        frame = self.frame()
        raw = client_exec(self.client, "sh", "-c",
                          'for i in $(seq 10); do test -f "$1" && exit 0; sleep .1; done; exit 1',
                          "observer", marker, check=False).returncode == 0
        self.summary.update(watchdog_seconds=round(elapsed, 2), pane_dead=dead == "1",
                            exit_status=int(status) if status.isdigit() else None,
                            exit_signal=int(signal) if signal.isdigit() else None,
                            watchdog_stream=raw, watchdog_screen=diagnostic in frame,
                            password_still_visible="password:" in frame.lower(),
                            herdr_timeout=raw or diagnostic in frame)
        self.summary["stage"] = "timeout_cleanup"
        for _ in range(20):
            clients = sum(Path(row[0]).name in ("ssh", "herdr") for row in process_commands(self.client))
            # The verified listener stays up until device reclamation. No login child may remain.
            daemons = sum(Path(row[0]).name.rstrip(":") in ("sshd", "sshd-session", "sshd-auth")
                          for row in process_commands(self.server))
            if clients == 0 and daemons == 1:
                break
            time.sleep(0.25)
        self.summary.update(authenticated=len(completed_logins(self.log())),
                            trust_unchanged=trust == self.trust(),
                            residual_clients=clients, sshd_processes=daemons,
                            remote_server_processes=remote_servers(self.server))
        self.summary["stage"] = "timeout_watchdog"
        require(dead == "1" and status == "1" and self.summary["herdr_timeout"]
                and 119 <= elapsed < 145, "Missing Herdr timeout or unexpected exit")
        self.close()
        self.summary["stage"] = "timeout_cleanup"
        require(clients == 0 and daemons == 1 and not self.summary["authenticated"]
                and not self.summary["remote_server_processes"] and self.summary["trust_unchanged"],
                "Timeout left processes, authenticated, or changed trust")
        self.summary["outcome"] = "herdr_setup_timeout"

    def saved_check(self, args: argparse.Namespace, secret: str) -> None:
        """Require live saved-machine negotiation on the original password transport."""
        self.summary["stage"] = "saved_catalog"
        profile = dict(id=secrets.token_hex(16), label="Lab", target=self.alias,
                       session="default", enabled=True)
        feed(self.client, json.dumps(dict(version=1, ssh=[profile])), "sh", "-ec", """
            umask 077
            mkdir -p /root/.herdr/state/client
            set -C
            cat > /root/.herdr/state/client/endpoints.json
        """)
        rows = json.loads(self.run("env", "HERDR_HOME=/root/.herdr", CLIENT_BINARY,
                                   "machine", "list", "--json"))
        require(rows == [dict(profile, selected=False)], "Saved machine mismatch")
        self.summary.update(saved_catalog_verified=True, saved_session="default",
                            stage="saved_running_server")
        user = ("-u", "tester", "-w", "/home/tester", "-e", "HOME=/home/tester",
                "-e", "USER=tester", "-e", "LOGNAME=tester", "-e", "SHELL=/bin/bash", self.server)
        probe = ("docker", "exec", *user, CLIENT_BINARY, "remote-client-bridge", "--probe-endpoint-v1")
        self.summary["stage"] = "saved_probe_without_server"
        absent = cmd(*probe, check=False, timeout=10)
        require(absent.returncode != 0 and not absent.stdout and remote_servers(self.server) == 0,
                "Metadata probe started a server or returned a false success")
        self.summary.update(saved_absent_rejected=True, stage="saved_running_server")
        cmd("docker", "exec", "-d", *user, "setsid", "-f", CLIENT_BINARY, "server")
        for _ in range(40):
            report = json.loads(cmd("docker", "exec", *user, CLIENT_BINARY,
                                    "status", "--json", timeout=10).stdout)
            if report["server"]["running"]:
                break
            time.sleep(0.25)
        caps = report["server"].get("capabilities") or {}
        binary = report["client"]
        self.summary["saved_probe_advertised"] = binary.get("remote_endpoint_probe_v1") is True
        require(report["target"]["session"] == profile["session"]
                and report["server"]["running"] and caps.get("detached_server_daemon")
                and caps.get("endpoint_protocol_generation") == binary["endpoint_protocol_generation"] == 1
                and caps.get("surface_interest") and caps.get("health_check")
                and {"surface_interest", "presentation_effects_fence", "health_check"}
                <= set(binary["endpoint_capabilities"]), "Saved endpoint probe gates not satisfied")
        self.summary.update(saved_server_gates_verified=True, server_version=report["server"]["version"],
                            stage="saved_bridge_observer")
        # Record only the bootstrap PID and boolean markers in the disposable client.
        cmd("docker", "exec", "-d", self.client, "bash", "-c", """
            touch /root/observer-ready
            while (( SECONDS < 150 )); do
                for file in /proc/[0-9]*/comm; do
                    read -r name < "$file" || continue
                    [[ $name == ssh ]] || continue
                    read -r pid comm state parent rest < "${file%comm}stat" || continue
                    if [[ -n $bootstrap && $pid != "$bootstrap" ]]; then
                        touch /root/extra-ssh
                    fi
                    mapfile -d '' -t argv < "${file%comm}cmdline" || continue
                    (( ${#argv[@]} >= 2 )) || continue
                    [[ ${argv[-2]} == "$1" ]] || continue
                    if [[ -z $owner && " ${argv[*]} " != *" BatchMode=yes "* ]]; then
                        owner=$parent
                        bootstrap=$pid
                        echo "$pid" > /root/bootstrap-observed
                    fi
                    [[ $parent == "$owner" && $pid != "$bootstrap" ]] || continue
                    [[ ${argv[-1]} == *remote-client-bridge* ]] || continue
                    [[ " ${argv[*]} " == *" BatchMode=yes "* ]] || continue
                    touch /root/batch-bridge
                    exit 0
                done
                sleep 0.01
            done
        """, "observer", self.alias)
        self.run("sh", "-ec", "for i in $(seq 50); do test -f /root/observer-ready && exit 0; sleep .1; done; exit 1")
        before = self.log()
        live = False
        try:
            live = self.attach(args, secret, first=False)
        finally:
            observed = client_exec(self.client, "test", "-f", "/root/batch-bridge", check=False).returncode == 0
            extra = client_exec(self.client, "test", "-f", "/root/extra-ssh", check=False).returncode == 0
            log = self.log()
            require(log.startswith(before), "Listener log changed")
            delta = log[len(before):]
            logins = completed_logins(delta)
            attempts = len(re.findall(r"^Connection from \S+ port \d+", delta, re.M))
            preauth = set(re.findall(r"port (\d+).*\[preauth\]", delta))
            self.summary.update(batch_bridge_observed=observed, extra_ssh_observed=extra,
                                connection_attempts=attempts,
                                authenticated=len(logins), preauth_ports=len(preauth),
                                saved_shell_verified=live)
            if not live:
                self.summary["outcome"] = "saved_bridge_failed" if observed else "saved_probe_unconfirmed"
        self.summary["stage"] = "saved_probe_evidence"
        require(not extra and not observed and attempts == 1, "Additional SSH transport")
        require(self.summary["saved_probe_advertised"], "Missing endpoint probe advertisement")
        self.run("sh", "-ec", 'read pid < /root/bootstrap-observed; grep -qx ssh "/proc/$pid/comm"')
        self.summary["bootstrap_reused"] = True
        require(live and self.summary["password_prompts"] == 1
                and len(logins) == 1 and logins[0][0] == "password",
                "Expected one password login and a working shell")
        # The server logs completed endpoint handshakes. The probe uses an inactive
        # 80x24 surface, distinct from the 180x45 tmux client. Only export counts.
        self.summary["stage"] = "saved_handshakes"
        counts = cmd("docker", "exec", *user, "sh", "-ec", """
            awk '
                /client connected/ && /surface_active=/ {
                    if (/cols=80 / && /rows=24 / && /surface_active=false/) probes++
                    else if (probes) clients++
                }
                END {print probes+0, clients+0}
            ' "$HOME"/.herdr*/logs/herdr-server.log
        """).stdout.split()
        probes, clients = map(int, counts)
        self.summary.update(saved_probe_handshakes=probes, saved_followup_clients=clients)
        require(probes >= 1 and clients >= 1, "Missing live probe before interactive handshake")
        # Independently check the helper on the device outside the SSH measurement.
        self.summary["stage"] = "saved_live_metadata"
        metadata = json.loads(cmd(*probe, timeout=10).stdout)
        require(metadata["session"] == profile["session"] and metadata["generation"] == 1
                and "client_shell.surface.set" in metadata["methods"]
                and {"surface_interest", "presentation_effects_fence", "health_check"}
                <= set(metadata["capabilities"]), "Incomplete live endpoint negotiation")
        self.summary.update(saved_live_metadata_verified=True, outcome="saved_bridge_connected")

    def check(self, args: argparse.Namespace, folder: Path, secret: str) -> None:
        """Separate preparatory checks from the measured successful logins."""
        self.run("tmux", "new-session", "-d", "-s", "keeper", "sleep infinity")
        self.trust_checks(folder, args.auth_checks)
        self.summary["stage"] = "batch_status"
        self.set_trust(self.pin)
        require(self.trust() == digest(folder / "known_hosts"), "Pinned key transfer failed")
        if not args.mfa_reconnect and not args.key_agent:
            self.summary["advertised_methods"] = assert_password_only(self.client, self.alias)
        identity = ["-i", KEY] if args.key_agent else []
        self.status([*self.remote, *identity], "authentication failure")
        if args.auth_checks:
            self.negatives()
        self.summary["stage"] = "pre_attach_inventory"
        self.summary["pre_attach_logins"] = len(completed_logins(self.log()))
        require(self.summary["pre_attach_logins"] == 0, "Unexpected login before attach")
        require(remote_servers(self.server) == 0, "Status started a server")
        if args.timeout_check:
            return self.timeout_check()
        if args.saved_check:
            return self.saved_check(args, secret)
        installed = "/home/tester/.herdr/packages/installed"
        if args.profile == "empty":
            client_exec(self.server, "test", "!", "-e", installed)
        self.set_trust("")
        live = self.attach(args, secret, True)
        if args.mfa_reconnect:
            self.summary["stage"] = "disconnect"
            self.reconnect(args, secret)
        self.summary["stage"] = "sshd_logins"
        log = self.log()
        method = "publickey" if args.key_agent else "password"
        logins = completed_logins(log)
        ports = [port for actual, port in logins if actual == method]
        expected = 2 if args.mfa_reconnect else 1
        self.summary.update(authenticated=len(logins), authentication_method=method)
        require(len(logins) == len(set(ports)) == expected, "Unexpected successful login count or method")
        if not live:
            self.summary.update(outcome="repeated_prompt", prompts=self.summary["password_prompts"])
            return
        self.summary["prompts"] = self.summary.get("password_prompts", 0) + self.summary.get("passphrase_prompts", 0)
        self.summary["stage"] = "post_attach_inventory"
        servers = remote_servers(self.server)
        require(servers >= 1, "Missing remote server")
        if args.profile == "empty":
            hashes = client_exec(self.server, "find", installed, "-type", "f", "-name",
                                 "herdr", "-exec", "sha256sum", "{}", "+").stdout.splitlines()
            require(len(hashes) == 1 and hashes[0].split()[0] == self.summary["binary_sha256"],
                    "Installed binary digest mismatch")
            self.summary["installed_sha256"] = hashes[0].split()[0]
        self.summary.update(remote_server_processes=servers, outcome="remote_terminal")
        if args.mfa_reconnect:
            self.summary["stage"] = "mfa_pairing"
            partial = re.findall(r"^Partial publickey for tester from \S+ port ([0-9]+)\b", log, re.M)
            require(all(partial.count(port) == 1 for port in ports), "Missing paired first factor")
            self.summary.update(outcome="mfa_reattached", publickey_factors=2,
                                incomplete_factors=len(partial) - 2)
        if args.key_agent:
            self.summary["stage"] = "agent_status"
            self.agent_checks(secret)


def remote_servers(container: str) -> int:
    """Count Herdr server processes on the disposable device."""
    return sum(1 for argv in process_commands(container)
               if Path(argv[0]).name == "herdr" and argv[1:2] == ["server"])


def run_check(args: argparse.Namespace) -> int:
    """Run the acceptance check and return its process status."""
    run = args.run
    devices.validate_run(run)
    folder = run / args.profile
    require(not folder.exists() and not folder.is_symlink(),
            f"Already present: {folder}")
    binary = run / "herdr"
    require(binary.is_file() and not binary.is_symlink(),
            f"Missing regular file: {binary}")

    report = run / f"single-ssh-{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}"
    report.mkdir(mode=0o700)
    summary: dict = {
        "schema": 1,
        "profile": args.profile,
        "platform": "Linux x86_64 Docker guest",
        "client_image": CLIENT_IMAGE,
        "switch": {"name": SWITCH, "value": "0" if args.baseline else None},
        "evidence": str(report),
        "result": "failed",
        "stage": "device_setup",
    }
    methods = "publickey,password" if args.mfa_reconnect else "publickey" if args.key_agent else "password"
    summary.update(baseline=args.baseline, methods=methods, auth_checks=args.auth_checks)
    device = None
    started = time.monotonic()
    try:
        device = devices.create(folder)
        devices.verify(folder, device)
        summary.update(device_image=device["image"], device_cpu=device["cpu"],
                       address=device["address"], port=device["port"], device_version=device["version"])
        summary["stage"] = "client_setup"
        client = create_client(device)
        secret = secrets.token_hex(24)
        summary.update(prepare(client, folder, device, methods, secret, args.timeout_check))
        summary["stage"] = "host_trust"
        Probe(client, device, folder, summary).check(args, folder, secret)
        summary.update(result="passed", stage="complete")
    except (Exception, SystemExit) as error:
        summary["error"] = describe(error)
    finally:
        # devices.destroy checks the device ID, label, image, mounts and client
        # command before reclaiming either container and the generated key.
        cleanup: dict = {}
        if device is not None:
            try:
                devices.destroy(folder, device)
                cleanup.update(client="removed", device="destroyed")
            except (Exception, SystemExit) as error:
                cleanup["device"] = describe(error)
        summary["cleanup"] = cleanup
        summary["duration_seconds"] = round(time.monotonic() - started, 1)
        if any(value not in ("removed", "destroyed")
               for value in cleanup.values()):
            summary["result"] = "failed"
            if "error" not in summary:
                summary.update(stage="cleanup", error=cleanup["device"])
        (report / "summary.json").write_text(
            json.dumps(summary, indent=2, sort_keys=True) + "\n")
        print(json.dumps(summary, sort_keys=True), flush=True)
    return 0 if summary["result"] == "passed" else 1


def main() -> int:
    """Parse the private RUN directory and run the check."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path,
                        help="private /opt/herdr-workspace/lab/run-* directory")
    parser.add_argument("--profile", choices=("full", "empty"), default="full")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--baseline", action="store_true", help="measure the legacy attach path")
    mode.add_argument("--mfa-reconnect", action="store_true", help="require two factors on both logins")
    mode.add_argument("--auth-checks", action="store_true", help="also reject changed trust, a wrong password and cancellation")
    mode.add_argument("--key-agent", action="store_true", help="check encrypted relative identity and agent status")
    mode.add_argument("--timeout-check", action="store_true", help="wait for the 120-second setup deadline")
    mode.add_argument("--saved-check", action="store_true", help="probe a running saved password-only endpoint")
    args = parser.parse_args()
    if args.profile != "full" and (args.mfa_reconnect or args.key_agent or args.auth_checks
                                   or args.timeout_check or args.saved_check):
        parser.error("additional checks require --profile full")
    try:
        return run_check(args)
    except (SystemExit, HarnessError, OSError) as error:  # devices.validate_run reports its contract this way
        print(f"failed: {describe(error)}", flush=True)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
