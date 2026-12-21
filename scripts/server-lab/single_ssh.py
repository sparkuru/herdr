"""Check password and optional two-factor direct attach on a fresh, pinned Linux lab device."""

import argparse
import json
import re
from pathlib import Path
import secrets
import subprocess
import time

from devices import LABEL, call, create, destroy, require, validate_run, verify


def feed(container: str, data: str, *args: str) -> None:
    """Keep ephemeral input out of process arguments and terminal recordings."""
    subprocess.run(["docker", "exec", "-i", container, *args], input=data,
                   text=True, timeout=10, check=True, stdout=subprocess.DEVNULL)


def attach(folder: Path, device: dict, client: str, baseline: bool,
           mfa_reconnect: bool = False) -> dict:
    """Check the real SSH prompt and prove that the remote shell accepts input."""
    alias = device["alias"]
    server = device["id"]

    def run(*args: str) -> str:
        return subprocess.check_output(["docker", "exec", client, *args],
                                       text=True, timeout=10).strip()

    run("mkdir", "-p", "/root/.ssh", "/root/.herdr/config", "/root/.herdr-dev/config")
    call("docker", "cp", folder.parent / "herdr", f"{client}:/usr/local/bin/herdr")
    methods = "publickey,password" if mfa_reconnect else "password"
    feed(client, f"""Host {alias}
    HostName 127.0.0.1
    Port {device['port']}
    User tester
    HostKeyAlias {alias}
    StrictHostKeyChecking ask
    HostKeyAlgorithms ssh-ed25519
    IdentityAgent none
    PubkeyAuthentication {"yes" if mfa_reconnect else "no"}
    PreferredAuthentications {methods}
    ControlMaster no
    ControlPath none
    ConnectTimeout 5
""", "sh", "-ec", "umask 077; cat > /root/.ssh/config")
    for root in (".herdr", ".herdr-dev"):
        feed(client, "onboarding = false\n[remote]\nmanage_ssh_config = false\n",
             "sh", "-ec", f"cat > /root/{root}/config/config.toml")

    # Replace the listener only inside the newly verified disposable device.
    verify(folder, device)
    key = "/root/.ssh/mfa"
    if mfa_reconnect:
        run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key)
        feed(server, run("cat", key + ".pub") + "\n", "sh", "-ec",
             "cat > /etc/ssh/lab-mfa.pub; chmod 644 /etc/ssh/lab-mfa.pub")
    secret = secrets.token_hex(24)
    feed(server, f"tester:{secret}\n", "chpasswd")
    call("docker", "exec", server, "sh", "-ec", """
        pid=$(cat /run/sshd.pid)
        test "$(cat /proc/$pid/comm)" = sshd
        kill "$pid"
        for i in $(seq 1 50); do test -f /run/sshd.pid || break; sleep 0.05; done
        test ! -f /run/sshd.pid
        methods=$1
        shift
        /usr/sbin/sshd -E /run/herdr-lab.log -o LogLevel=VERBOSE -o AllowUsers=tester \
            -o PasswordAuthentication=yes -o "AuthenticationMethods=$methods" "$@"
    """, "listener", methods, *(["-o", "AuthorizedKeysFile=/etc/ssh/lab-mfa.pub"]
                               if mfa_reconnect else []))
    def check_status(expected: str) -> None:
        before = run("sha256sum", "/root/.ssh/known_hosts")
        status = subprocess.run(["docker", "exec", client, "herdr", "--remote", alias,
                                 "status", "--json"], capture_output=True, text=True, timeout=20)
        require(status.returncode != 0 and expected in json.loads(status.stdout)["error"].lower(),
                f"Expected {expected} from status")
        require(run("sha256sum", "/root/.ssh/known_hosts") == before,
                "Status modified known_hosts")

    run("touch", "/root/.ssh/known_hosts")
    check_status("host key failure")
    # Use a different public key already generated for this disposable lab run.
    wrong = f"{alias} {(folder / 'key.pub').read_text().strip()}\n"
    feed(client, wrong, "sh", "-ec", "cat > /root/.ssh/known_hosts")
    check_status("host key failure")
    run("truncate", "-s", "0", "/root/.ssh/known_hosts")
    fingerprint = call("ssh-keygen", "-lf", folder / "known_hosts").split()[1]

    command = f"herdr --remote {alias}"
    if mfa_reconnect:
        command += f" -i {key}"
    if baseline:
        command = "HERDR_REMOTE_POSIX_SINGLE_SSH=0 " + command
    if folder.name == "empty":
        command = "HERDR_REMOTE_BINARY=/usr/local/bin/herdr " + command
    def start(keep_error: bool = False) -> None:
        suffix = "; echo LAB-EXIT-$?; sleep 130" if keep_error else ""
        run("tmux", "new-session", "-d", "-s", "lab", "-x", "150", "-y", "45", command + suffix)

    def reconnect() -> dict:
        # Keep state only in the live shell, never in a file or its startup script.
        token = secrets.token_hex(8)
        run("tmux", "send-keys", "-t", "lab", f"lab_state={token}; echo BEFORE-$$", "Enter")
        for _ in range(50):
            frame = run("tmux", "capture-pane", "-p", "-t", "lab")
            before = re.search(r"BEFORE-([0-9]+)", frame)
            if before:
                break
            time.sleep(0.1)
        else:
            raise SystemExit("Missing initial remote shell PID")

        # Only the dedicated client has this process namespace. Cut the active
        # transport without stopping the server or its remote pane.
        run("sh", "-ec", """
            for f in /proc/[0-9]*/comm; do
                if [ "$(cat "$f" 2>/dev/null)" = ssh ]; then
                    pid=${f#/proc/}
                    set -- "$@" "${pid%/comm}"
                fi
            done
            test "$#" = 1
            kill -KILL "$1"
        """)
        for _ in range(100):
            frame = run("tmux", "capture-pane", "-p", "-t", "lab")
            notices = ("after disconnect", "lost connection to remote Herdr",
                       "remote bridge failed", "connection lost")
            notice = next((text for text in notices if text in frame), None)
            if notice:
                break
            time.sleep(0.1)
        else:
            raise SystemExit("No transport loss notice before fresh attach")
        run("tmux", "kill-session", "-t", "lab")
        start(keep_error=True)
        entered = sent = False
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            frame = run("tmux", "capture-pane", "-p", "-t", "lab")
            require("LAB-EXIT-" not in frame, "Fresh attach exited")
            if frame.lower().endswith("password:") and not entered:
                feed(client, secret, "tmux", "load-buffer", "-")
                run("tmux", "paste-buffer", "-d", "-t", "lab")
                run("tmux", "send-keys", "-t", "lab", "Enter")
                entered = True
            elif entered and not sent and before.group() in frame:
                run("tmux", "send-keys", "-t", "lab", 'echo AFTER-$$-$lab_state', "Enter")
                sent = True
            elif sent and f"AFTER-{before[1]}-{token}" in frame:
                log = call("docker", "exec", server, "cat", "/run/herdr-lab.log")
                # A cancelled automatic retry can complete only the first factor.
                # Pair the two factors by SSH source port on this loopback device.
                ports = re.findall(r"Accepted password for tester from \S+ port (\d+)", log)
                partial = re.findall(r"Partial publickey for tester from \S+ port (\d+)", log)
                require(len(ports) == len(set(ports)) == 2,
                        "Expected one successful authentication per attach")
                require(all(partial.count(port) == 1 for port in ports),
                        "Expected one successful public-key factor per attach")
                return dict(outcome="mfa_reattached", authenticated=2,
                            publickey_factors=2, incomplete_factors=len(partial) - 2,
                            disconnect_notice=notice, password_entries=2, shell_pid=int(before[1]))
            time.sleep(0.15)
        raise SystemExit("Fresh login did not restore the original live shell")

    start()
    for _ in range(50):
        frame = run("tmux", "capture-pane", "-p", "-t", "lab")
        if "yes/no" in frame:
            require(fingerprint in frame and alias in frame, "Unexpected host key prompt")
            run("tmux", "send-keys", "-t", "lab", "no", "Enter")
            break
        time.sleep(0.1)
    else:
        raise SystemExit("Missing first-use host key prompt")
    for _ in range(50):
        if run("sh", "-c", "tmux has-session -t lab 2>/dev/null || echo closed") == "closed":
            break
        time.sleep(0.1)
    else:
        raise SystemExit("Refusing host key did not end attach")
    require(not run("cat", "/root/.ssh/known_hosts"), "Refused key was trusted")
    start(keep_error=True)
    for _ in range(50):
        frame = run("tmux", "capture-pane", "-p", "-t", "lab")
        if "yes/no" in frame:
            require(fingerprint in frame and alias in frame, "Unexpected host key prompt")
            run("tmux", "send-keys", "-t", "lab", "yes", "Enter")
            break
        time.sleep(0.1)
    else:
        raise SystemExit("Missing host key confirmation")
    prompts = 0
    confirmed = False
    sent = False
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        frame = run("tmux", "capture-pane", "-p", "-t", "lab")
        if "LAB-EXIT-" in frame:
            errors = [line[:200] for line in frame.splitlines() if line.startswith("error:")]
            raise SystemExit(f"Attach exited (confirmed={confirmed}): {str(errors).replace(secret, '[hidden]')}")
        if frame.lower().endswith("password:"):
            if prompts and frame == previous_prompt:
                time.sleep(0.15)
                continue
            previous_prompt = frame
            prompts += 1
            if prompts > 1:
                require(baseline, "Repeated SSH password prompt")
                count = call("docker", "exec", server, "grep", "-c",
                             "Accepted password for tester ", "/run/herdr-lab.log")
                require(count == "1", "First authentication did not succeed")
                return dict(outcome="repeated_prompt", prompts=prompts, authenticated=1)
            require(fingerprint in run("ssh-keygen", "-lf", "/root/.ssh/known_hosts"),
                    "Stored key differs from the verified device")
            check_status("authentication failure")
            feed(client, secret, "tmux", "load-buffer", "-")
            run("tmux", "paste-buffer", "-d", "-t", "lab")
            run("tmux", "send-keys", "-t", "lab", "Enter")
            time.sleep(0.5)
        elif folder.name == "empty" and not confirmed and "[Y/n]" in frame:
            run("tmux", "send-keys", "-t", "lab", "y", "Enter")
            confirmed = True
        elif not sent and alias + ":" in frame and "password:" not in frame.lower():
            run("tmux", "send-keys", "-t", "lab", "echo HERDR-LAB-$(hostname)", "Enter")
            sent = True
        elif sent and "HERDR-LAB-" + alias in frame:
            count = call("docker", "exec", server, "grep", "-c",
                         "Accepted password for tester ", "/run/herdr-lab.log")
            require(prompts == 1 and count == "1", "Unexpected authentication count")
            require(folder.name != "empty" or confirmed, "Missing installation confirmation")
            if mfa_reconnect:
                return reconnect()
            return dict(outcome="remote_terminal", prompts=prompts, authenticated=int(count),
                        install_confirmed=confirmed)
        time.sleep(0.15)
    raise SystemExit(f"Attach timed out (prompts={prompts}, confirmed={confirmed}, sent={sent})")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--profile", choices=("full", "empty"), default="full")
    parser.add_argument("--baseline", action="store_true")
    parser.add_argument("--mfa-reconnect", action="store_true")
    args = parser.parse_args()
    if args.mfa_reconnect and (args.baseline or args.profile != "full"):
        parser.error("--mfa-reconnect requires the full profile without --baseline")
    validate_run(args.run)
    folder = args.run / args.profile
    device = create(folder)
    try:
        client = call("docker", "run", "-d", "--init", "--network=host",
                      "--label", f"{LABEL}.client={device['id']}",
                      "herdr-lab:linux", "sleep", "infinity")
        result = attach(folder, device, client, args.baseline, args.mfa_reconnect)
    finally:
        destroy(folder, device)
    print(json.dumps(dict(profile=args.profile, baseline=args.baseline, **result)))


if __name__ == "__main__":
    main()
