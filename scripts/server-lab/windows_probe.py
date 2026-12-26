"""Exercise a pinned Windows 0040 differencing disk with its tester server already running.

    python3 scripts/server-lab/windows_probe.py RUN --client /absolute/path/to/herdr

Keep RUN private. The SFTP control creates one random roundtrip file in the guest.
"""

import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import secrets
import socket
import subprocess
import tempfile
import time

from devices import call, config, require, validate_run
from guest_identity import check_guest
from lifecycle import sha256
from workbench import point

PROFILE = "windows-x86_64"
HOST = "herdr-win01"
PORT = 49272
ALIAS = f"{HOST}-{PROFILE}"
SAMPLE = "中文 空格.txt"
EXPECTED = hashlib.sha256(b"path sample").hexdigest()
TABS = r"Files +Search +Git\b"


def probe(folder, report, client, candidate, expected_client):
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
        data = json.loads(result.stdout)
        target = data["target"]
        require(target["host"] == ALIAS and target["compatible"],
                "Unexpected or incompatible SSH target")
        server = data["server"]
        caps = (server.get("capabilities") or {}).get("workspace_files")
        print(stage, server.get("version"), caps, flush=True)
        if not server["running"]:
            require(stage == "before" and caps is None, str(server))
            raise SystemExit("Capabilities unknown. Start the dedicated tester foreground server first")
        require(server["endpoint_compatible"] and caps and caps["files"] and caps["preview"],
                str(server))
        require("0040" in (target["version"] or "") and server["version"] == target["version"],
                "Expected matching Windows 0040 installation and foreground service")
        return server["version"]

    def tmux(*args):
        return run("env", "LANG=C.UTF-8", "tmux", *args)

    def send(*keys):
        tmux("send-keys", "-t", "lab", *keys)

    def screen(stage, pattern, *markers, timeout=100):
        deadline = time.monotonic() + timeout
        while True:
            frame = tmux("capture-pane", "-p", "-t", "lab")
            if stage in ("first", "reconnect") and "restart the remote server now? [y/N]" in frame:
                notice = report / f"{stage}-restart.txt"
                if not notice.exists():
                    notice.write_text(frame + "\n")
                    send("n", "Enter")
                time.sleep(.3)
                if time.monotonic() < deadline:
                    continue
                raise SystemExit("Remote restart prompt did not close")
            if stage in ("first", "reconnect") and re.search(r"\[[yn]/[yn]\]", frame, re.I):
                (report / f"{stage}-unexpected-prompt.txt").write_text(frame + "\n")
                raise SystemExit("Unexpected confirmation requested. No approval sent")
            match = re.search(pattern, frame, re.I)
            missing = [m for m in markers if not re.search(m, frame)]
            if (match and not missing) or time.monotonic() >= deadline:
                (report / f"{stage}.txt").write_text(frame + "\n")
                require(match and not missing, f"Missing {missing or pattern} in {stage}")
                return frame, match
            time.sleep(.3)

    def click(x, y):
        send("-l", f"\033[<0;{x};{y}M\033[<0;{x};{y}m")
        time.sleep(.4)

    def attach(stage):
        tmux("-u", "new-session", "-d", "-s", "lab", "-x", "130", "-y", "40",
             "-c", "/tmp", f"exec herdr --remote {ALIAS}")
        _, prompt = screen(stage, r"(?:PS )?[A-Z]:\\[^>\n]*>")
        if not prompt.group().upper().startswith("PS "):
            send("powershell.exe -NoLogo -NoProfile", "Enter")
            screen(stage + "-shell", r"PS [A-Z]:\\[^>\n]*>")
        if re.search(TABS, tmux("capture-pane", "-p", "-t", "lab")):
            click(3, 12)
        click(85, 9)
        nonce = secrets.token_hex(4)
        send("cd ~/repo; [Environment]::CurrentDirectory=$pwd.Path; "
             f"'LAB-{nonce}-'+$env:COMPUTERNAME+'-'+$env:USERNAME+'-'+$pwd.Path", "Enter")
        screen(stage + "-terminal", rf"LAB-{nonce}-{HOST}-tester-[A-Z]:\\Users\\tester\\repo")
        require(status(stage) == version, "Server version changed")

    def width(stage):
        send(f"'{stage}='+[Console]::WindowWidth", "Enter")
        _, match = screen(stage, rf"{stage}=(\d+)")
        return int(match[1])

    run("mkdir", "-p", "/root/.ssh", folder)
    (report / "config").write_text(config(folder, ALIAS, PORT))
    for source, target in [(candidate, "/usr/local/bin/herdr"),
                           (report / "config", "/root/.ssh/config"),
                           (folder / "key", folder / "key"),
                           (folder / "known_hosts", folder / "known_hosts")]:
        call("docker", "cp", source, f"{client}:{target}")
    run("chown", "0:0", "/root/.ssh/config", folder / "key", folder / "known_hosts")
    run("chmod", "600", "/root/.ssh/config", folder / "key")
    run("sh", "-ec", """
        set -C
        chmod 755 /usr/local/bin/herdr
        for d in /root/.herdr/config /root/.herdr-dev/config; do
            mkdir -p "$d"
            echo 'onboarding = false' > "$d/config.toml"
        done
    """)
    require(run("ssh", ALIAS, "hostname").lower() == HOST, "Client SSH target changed")
    actual = run("sha256sum", "/usr/local/bin/herdr").split()[0]
    require(actual == expected_client, "Client SHA-256 mismatch")
    (report / "client.sha256").write_text(f"{actual}  {candidate}\n")
    client_version = run("herdr", "--version")
    binary = "(Get-FileHash -LiteralPath (Get-Command herdr.exe).Source).Hash"
    original = powershell(binary)
    (report / "server.sha256").write_text(original + "\n")
    version = status("before")
    server = ("$exe=(Get-Command herdr.exe).Source;"
              "Get-Process herdr | Where-Object {$_.Path -eq $exe} | "
              "Sort-Object StartTime | Select-Object -First 1 -ExpandProperty Id")
    pid = powershell(server)
    require(pid.isdecimal(), "Cannot identify foreground server")
    sample_hash = f"(Get-FileHash -LiteralPath (Join-Path $HOME 'repo\\{SAMPLE}')).Hash"
    require(powershell(sample_hash).lower() == EXPECTED, "Unexpected source bytes")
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
    frame, _ = screen("files", re.escape(SAMPLE), TABS, "Transfers")
    click(*point(frame, re.escape(SAMPLE)))
    screen("preview", "path sample", re.escape(SAMPLE), TABS)
    local = "/tmp/" + SAMPLE
    run("test", "!", "-e", local)
    send("d")
    frame, _ = screen("download", "Transfers · Download", "Download +Cancel",
                      r"Save to +›|Local path +›", re.escape(SAMPLE))
    if "Save to" in frame:
        # A manifest review defaults to the client cwd, set on the isolated tmux.
        screen("download-directory", r"Save to +› /tmp(?= |│|$)", "1 item", re.escape(SAMPLE))
        destination = "directory"
    else:
        # Peers without files.download.manifest.v1 still use a full filename.
        send("-l", local)
        destination = "legacy file"
    send("Enter")
    frame, result = screen("download-result", r"[×✓] +[^\n]*?\b(Failed|Complete|Done)\b",
                           TABS, timeout=45)
    native_hash = None
    if result[1].lower() == "failed":
        # The read-only document may also have a Details button.
        footer = r"Details(?= +(?:Retry|Download|Upload)\b)"
        frame, _ = screen("download-failed", "Failed", footer)
        click(*point(frame, footer))
        details, _ = screen("download-details", r"─+ Error ", r"\bBack\b")
        run("test", "!", "-e", local)
        download = ("failed: Outside workspace" if "Outside workspace" in details
                    else "failed: see download-details.txt")
        click(*point(details, r"\bBack\b"))
        frame, _ = screen("download-history", "Failed", footer, TABS)
    else:
        run("test", "-f", local)
        run("test", "!", "-L", local)
        native_hash = run("sha256sum", local).split()[0]
        require(native_hash == EXPECTED, "Native download mismatch")
        download = "passed"
    summary = dict(client_version=client_version, client_sha256=actual, server_version=version,
                   server_pid=pid, server_sha256=original, columns=[before, after],
                   native_download=download, destination_mode=destination, local_path=local,
                   native_sha256=native_hash, native_upload="not_run", reconnect="not_run")

    def record():
        (report / "transfers.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n")

    record()
    click(*point(frame, r"Files(?= +Search +Git\b)"))
    send("U")
    time.sleep(2)
    frame, _ = screen("upload", TABS, re.escape(SAMPLE))
    require(not re.search(r"\bUpload\b", frame),
            "Unexpected upload support on Windows 0040, review capabilities")
    summary["native_upload"] = "unavailable"
    record()
    tmux("kill-session", "-t", "lab")
    attach("reconnect")
    summary.update(reconnected_pid=powershell(server), reconnected_sha256=powershell(binary))
    record()
    require(pid == summary["reconnected_pid"], "Server process changed")
    require(summary["reconnected_sha256"] == original, "Guest installation changed")
    require(powershell(sample_hash).lower() == EXPECTED, "Guest sample changed")
    summary["reconnect"] = "passed"
    record()

    # Separate transport control. Never credit SFTP as a native transfer.
    filename = f"roundtrip-{secrets.token_hex(10)}.txt"
    control = f"/tmp/{filename}.sftp"
    require(powershell(f"Test-Path -LiteralPath (Join-Path $HOME 'repo\\{filename}')") == "False",
            "SFTP control destination exists")
    batch = f'get "repo/{SAMPLE}" {control}\nput {control} repo/{filename}\n'
    subprocess.run(["docker", "exec", "-i", client, "sftp", "-b", "-", ALIAS],
                   input=batch, text=True, check=True, timeout=60)
    digest = run("sha256sum", control).split()[0]
    require(digest == EXPECTED, "SFTP download mismatch")
    uploaded = powershell(f"(Get-FileHash -LiteralPath (Join-Path $HOME 'repo\\{filename}')).Hash")
    require(uploaded.lower() == digest, "SFTP upload mismatch")
    summary.update(sftp_roundtrip_sha256=digest, sftp_guest_file=filename)
    record()
    print(summary, flush=True)
    require(download in ("passed", "failed: Outside workspace"),
            "Unexpected native download error, see download-details.txt")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--client", type=Path, help="Linux x86_64 candidate (default RUN/herdr)")
    args = parser.parse_args()
    require(socket.gethostname() == "hack4fun", "Expected lab-aio")
    require(call("docker", "info", "--format", "{{.Name}}") == "hack4fun", "Expected local Docker")
    candidate = args.client or args.run / "herdr"
    validate_run(candidate.parent)
    expected_client = sha256(candidate)
    with candidate.open("rb") as stream:
        header = stream.read(20)
    require(header[:6] == b"\x7fELF\x02\x01" and header[18:20] == b"\x3e\x00",
            "Expected Linux x86_64 candidate")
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
        probe(folder, report, client, candidate, expected_client)
        print("Windows probe complete, see transfers.json for limitations", flush=True)
    finally:
        call("docker", "rm", "-f", client)


if __name__ == "__main__":
    main()
