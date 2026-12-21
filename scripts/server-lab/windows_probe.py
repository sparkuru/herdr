"""Exercise a pinned, disposable Windows guest through the native Linux client."""

import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import time

from devices import call, config, require, validate_run
from guest_identity import check_guest

PROFILE = "windows-x86_64"
HOST = "herdr-win01"
PORT = 49272
ALIAS = f"{HOST}-{PROFILE}"
SAMPLE = "中文 空格.txt"


def probe(folder, report, client):
    def run(*args):
        return call("docker", "exec", client, *args)

    def powershell(script):
        prefix = "$ErrorActionPreference='Stop';$ProgressPreference='SilentlyContinue';"
        encoded = base64.b64encode((prefix + script).encode("utf-16le"))
        return run("timeout", "60", "ssh", ALIAS, "powershell.exe -NoProfile "
                   "-NonInteractive -EncodedCommand " + encoded.decode())

    def status(stage):
        result = subprocess.run(
            ["docker", "exec", client, "herdr", "--remote", ALIAS, "status", "--json"],
            capture_output=True, text=True, timeout=90)
        (report / f"{stage}.json").write_text(result.stdout)
        (report / f"{stage}.log").write_text(result.stderr)
        result.check_returncode()
        server = json.loads(result.stdout)["server"]
        caps = (server.get("capabilities") or {}).get("workspace_files")
        print(stage, server.get("version"), caps, flush=True)
        if not server["running"]:
            require(stage == "before" and caps is None, str(server))
        else:
            require(caps and caps["files"] and caps["preview"], str(server))

    def tmux(*args):
        return run("tmux", *args)

    def send(*keys):
        tmux("send-keys", "-t", "lab", *keys)

    def screen(stage, pattern):
        deadline = time.monotonic() + 100
        while True:
            frame = tmux("capture-pane", "-p", "-t", "lab")
            if stage in ("first", "reconnect") and "restart the remote server now? [y/N]" in frame:
                notice = report / f"{stage}-restart.txt"
                if not notice.exists():
                    notice.write_text(frame + "\n")
                    send("n", "Enter")
            match = re.search(pattern, frame, re.I)
            if match or time.monotonic() >= deadline:
                (report / f"{stage}.txt").write_text(frame + "\n")
                require(match, f"Missing {pattern} in {stage}\n{frame[:1000]}")
                return frame, match
            time.sleep(.3)

    def click(x, y):
        send("-l", f"\033[<0;{x};{y}M\033[<0;{x};{y}m")
        time.sleep(.4)

    def attach(stage):
        tmux("new-session", "-d", "-s", "lab", "-x", "130", "-y", "40")
        send(f"herdr --remote {ALIAS}", "Enter")
        _, prompt = screen(stage, r"(?:PS )?[A-Z]:\\[^>\n]*>")
        if not prompt.group().upper().startswith("PS "):
            send("powershell.exe -NoLogo -NoProfile", "Enter")
            screen(stage + "-shell", r"PS [A-Z]:\\[^>\n]*>")
        if re.search(r"Files\s+Git", tmux("capture-pane", "-p", "-t", "lab")):
            click(3, 12)
        click(85, 9)
        send(f"cd ~/repo; [Environment]::CurrentDirectory=$pwd.Path; "
             f"'LAB-{stage}-'+$env:COMPUTERNAME", "Enter")
        screen(stage + "-terminal", f"LAB-{stage}-{HOST}")
        status(stage)

    def width(stage):
        send(f"'{stage}='+[Console]::WindowWidth", "Enter")
        _, match = screen(stage, rf"{stage}=(\d+)")
        return int(match[1])

    run("mkdir", "-p", "/root/.ssh", folder, "/root/.herdr/config")
    (report / "config").write_text(config(folder, ALIAS, PORT))
    for source, target in [(folder.parent / "herdr", "/usr/local/bin/herdr"),
                           (report / "config", "/root/.ssh/config"),
                           (folder / "key", folder / "key"),
                           (folder / "known_hosts", folder / "known_hosts")]:
        call("docker", "cp", source, f"{client}:{target}")
    run("chown", "0:0", "/root/.ssh/config", folder / "key", folder / "known_hosts")
    run("chmod", "600", "/root/.ssh/config", folder / "key")
    run("sh", "-ec", "echo 'onboarding = false' > /root/.herdr/config/config.toml")
    require(run("ssh", ALIAS, "hostname").lower() == HOST, "Client SSH target changed")
    (report / "client.sha256").write_text(run("sha256sum", "/usr/local/bin/herdr") + "\n")
    binary = "(Get-FileHash -LiteralPath (Get-Command herdr.exe).Source).Hash"
    original = powershell(binary)
    (report / "server.sha256").write_text(original + "\n")
    status("before")
    server = "(Get-Process herdr | Sort-Object StartTime | Select-Object -First 1).Id"
    pid = powershell(server)
    attach("first")
    before = width("NARROW")
    tmux("resize-window", "-t", "lab", "-x", "160", "-y", "40")
    time.sleep(1)
    after = width("WIDE")
    require(after > before > 0, f"ConPTY width did not increase: {before} -> {after}")
    tmux("resize-window", "-t", "lab", "-x", "130", "-y", "40")
    time.sleep(1)
    send(f"'PATH='+(Get-Content -Raw -LiteralPath '.\\{SAMPLE}')", "Enter")
    screen("path", "PATH=path sample")
    send("Clear-Host; 'FILES-'+$env:COMPUTERNAME", "Enter")
    screen("ready", f"FILES-{HOST}")
    click(3, 12)
    frame, match = screen("files", re.escape(SAMPLE))
    click(33, frame[:match.start()].count("\n") + 1)
    screen("preview", "path sample")
    send("d")
    screen("download", "Transfers · Download")
    filename = f"roundtrip-{secrets.token_hex(5)}.txt"
    local = f"/tmp/{filename}"
    send(local, "Enter")
    for _ in range(60):
        time.sleep(.5)
        frame = tmux("capture-pane", "-p", "-t", "lab")
        if "Outside workspace" in frame:
            run("test", "!", "-e", local)
            download = "failed: Outside workspace"
            break
        if run("sh", "-c", f"test -f {local} && echo yes || echo no") == "yes":
            digest = run("sha256sum", local).split()[0]
            require(digest == hashlib.sha256(b"path sample").hexdigest(), "Download mismatch")
            download = "passed"
            break
    else:
        raise SystemExit("Download timed out")
    (report / "download-result.txt").write_text(frame + "\n")
    click(31, 2)
    send("U")
    time.sleep(2)
    frame = tmux("capture-pane", "-p", "-t", "lab")
    (report / "upload.txt").write_text(frame + "\n")
    require(re.search(r"Files\s+Git", frame) and "Transfers · Upload" not in frame,
            "Unexpected upload support on Windows 0040, review capabilities")
    # Separate transport control. Never credit SFTP as a native transfer.
    batch = f'get "repo/{SAMPLE}" {local}.sftp\nput {local}.sftp repo/{filename}\n'
    subprocess.run(["docker", "exec", "-i", client, "sftp", "-b", "-", ALIAS],
                   input=batch, text=True, check=True, timeout=60)
    digest = run("sha256sum", local + ".sftp").split()[0]
    require(digest == hashlib.sha256(b"path sample").hexdigest(), "SFTP download mismatch")
    uploaded = powershell(f"(Get-FileHash -LiteralPath (Join-Path $HOME 'repo\\{filename}')).Hash")
    require(uploaded.lower() == digest, "SFTP upload mismatch")
    summary = dict(native_download=download, native_upload="unavailable",
                   sftp_roundtrip_sha256=digest, columns=[before, after])
    (report / "transfers.json").write_text(json.dumps(summary) + "\n")
    print(summary, flush=True)
    tmux("kill-session", "-t", "lab")
    attach("reconnect")
    require(pid and pid == powershell(server), "Server process changed")
    require(powershell(binary) == original, "Guest installation changed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    args = parser.parse_args()
    folder = args.run / PROFILE
    validate_run(folder)
    facts = check_guest(args.run, PROFILE, HOST, PORT, (folder / "host.pub").read_text())
    report = Path(tempfile.mkdtemp(prefix="probe-", dir=folder))
    print(report, flush=True)
    (report / "identity.json").write_text(json.dumps(facts) + "\n")
    client = call("docker", "run", "-d", "--init", "--network=host",
                  "--label", f"dev.herdr.lab.client={ALIAS}",
                  "herdr-lab:linux", "sleep", "infinity")
    try:
        probe(folder, report, client)
        print("Windows probe complete, see transfers.json for limitations", flush=True)
    finally:
        call("docker", "rm", "-f", client)


if __name__ == "__main__":
    main()
