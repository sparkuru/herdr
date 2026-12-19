"""Exercise a registered lab device using a disposable native CLI client."""

import argparse
import json
from pathlib import Path
import subprocess
import time

from devices import PROFILES, call, require


def probe(folder, device, client):
    alias = device["alias"]
    profile = folder.name
    report = folder / time.strftime("probe-%Y%m%d-%H%M%S")
    report.mkdir()
    print(report, flush=True)

    def run(*args):
        return call("docker", "exec", client, *args)

    def copy(source, target):
        call("docker", "cp", source, f"{client}:{target}")

    run("mkdir", "-p", "/root/.ssh", str(folder), "/root/.herdr/config")
    copy(folder.parent / "herdr", "/usr/local/bin/herdr")
    for name in ("key", "known_hosts"):
        copy(folder / name, folder / name)
    copy(folder / "config", "/root/.ssh/config")
    run("chown", "root:root", "/root/.ssh/config", str(folder / "key"))
    run("chmod", "600", "/root/.ssh/config", str(folder / "key"))
    run("sh", "-ec", "echo 'onboarding = false' > /root/.herdr/config/config.toml")
    require(run("ssh", alias, "hostname") == alias, "Client identity mismatch")

    def status(name):
        result = subprocess.run(
            ["docker", "exec", client, "herdr", "--remote", alias, "status", "--json"],
            capture_output=True, text=True, timeout=30)
        (report / (name + ".json")).write_text(result.stdout)
        (report / (name + ".log")).write_text(result.stderr)
        data = json.loads(result.stdout)
        if name == "before" and profile == "empty":
            require(result.returncode == 1 and "Herdr not found" in data.get("error", ""), "Expected missing binary")
            return
        require(result.returncode == 0, str(data))
        server = data["server"]
        require(server["running"] == (name != "before"), str(server))
        caps = (server.get("capabilities") or {}).get("workspace_files")
        print(name, caps, flush=True)
        if name == "before" or profile == "old":
            require(caps is None, "Unexpected file capabilities")
        else:
            require(caps and caps["files"] and caps["preview"]
                    and caps["git"] == (profile != "no-git")
                    and caps["search"] == (profile != "no-rg"), str(caps))
        return data

    def screen(name, *expected):
        deadline = time.monotonic() + 20
        while True:
            frame = run("tmux", "capture-pane", "-p", "-t", "lab")
            missing = [marker for marker in expected if marker not in frame]
            if not missing or time.monotonic() >= deadline:
                (report / (name + ".txt")).write_text(frame + "\n")
                require(not missing, f"Missing {missing} in {name}\n{frame[:900]}")
                return frame
            time.sleep(.25)

    def send(*keys):
        run("tmux", "send-keys", "-t", "lab", *keys)

    def click(x, y, button=0):
        send("-l", f"\033[<{button};{x};{y}M\033[<{button};{x};{y}m")
        time.sleep(.35)

    def attach(name):
        command = f"herdr --remote {alias}"
        if name == "first" and profile == "empty":
            command = "HERDR_REMOTE_BINARY=/usr/local/bin/herdr " + command
        run("tmux", "new-session", "-d", "-s", "lab", "-x", "130", "-y", "40")
        send(command, "Enter")
        if name == "first" and profile == "empty":
            screen("install", "[Y/n]")
            send("y", "Enter")
        screen(name, alias + ":")
        send("cd ~/repo && echo LAB-" + name + "-$(hostname)", "Enter")
        screen(name + "-terminal", "LAB-" + name + "-" + alias)
        status_data = status(name)
        if profile == "arm64":
            processes = call("docker", "top", device["id"], "-eo", "pid,comm,args")
            servers = [line for line in processes.splitlines()
                       if "/usr/local/bin/herdr server" in line and "qemu" in line]
            require(servers, "ARM64 unverified: no QEMU server process")
            (report / (name + "-emulator.txt")).write_text("\n".join(servers) + "\n")
        if profile == "empty":
            version = status_data["server"]["version"]
            path = ".herdr/packages/installed/" + version + "/herdr"
        else:
            path = "/usr/local/bin/herdr"
        digest = run("ssh", alias, "sha256sum " + path).split()[0]
        require(digest == (device["sha256"] or client_hash), "Installed binary changed")
        (report / (name + ".sha256")).write_text(digest + "\n")

    client_hash = run("sha256sum", "/usr/local/bin/herdr").split()[0]
    (report / "client.sha256").write_text(client_hash + "\n")
    status("before")
    attach("first")
    if profile in ("readonly", "quota"):
        def inventory(stage):
            listing = run("ssh", alias, "cd repo && LC_ALL=C ls -1A && "
                          "sha256sum README.md staged.txt untracked.txt")
            (report / (stage + ".txt")).write_text(listing + "\n")
            return listing

        before = inventory("before-upload")
        run("truncate", "-s", "2M", "/tmp/constrained.bin")
        click(3, 12)
        screen("files", "README.md")
        click(31, 2)
        send("U")
        screen("upload", "Destination", "Local path", "Upload  Cancel")
        send("/tmp/constrained.bin", "Enter")
        reason = "Remote permission denied" if profile == "readonly" else "No space left"
        try:
            screen("upload-error", "constrained.bin", "Failed", reason)
        finally:
            require(inventory("after-upload") == before, "Upload left changed or partial files")
    elif profile in ("full", "alpine", "arm64"):
        click(3, 12)
        screen("files", "README.md")
        click(33, 5)
        screen("preview", "RemoteDemo edited")
        send("d")
        screen("download", "Source", "Local path", "Download  Cancel")
        send("/tmp/download.md", "Enter")
        run("timeout", "8", "sh", "-c", "until test -f /tmp/download.md; do sleep .1; done")
        digest = run("sha256sum", "/tmp/download.md").split()[0]
        require(digest == device["samples"]["repo/README.md"], "Download mismatch")
        click(39, 2)
        screen("git", "Staged (1)", "Changes (2)", "staged.txt", "README.md", "untracked.txt")
        click(3, 24)
        screen("search-input", "Search...")
        send("RemoteDemo")
        screen("search", "4 lines in 3 files")
        click(3, 12)
        click(31, 2)
        send("U")
        screen("upload", "Destination", "Local path", "Upload  Cancel")
        send("/tmp/download.md", "Enter")
        uploaded = run("ssh", alias, "timeout 8 sh -c 'until test -f repo/download.md; "
                       "do sleep .1; done' && sha256sum repo/download.md").split()[0]
        require(uploaded == digest, "Upload mismatch")
        (report / "roundtrip.sha256").write_text(uploaded + "\n")
    run("tmux", "kill-session", "-t", "lab")
    attach("reconnect")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("profile", choices=PROFILES)
    args = parser.parse_args()
    device = json.loads(call("python3", Path(__file__).with_name("devices.py"),
                             "verify", args.run, args.profile))
    client = call("docker", "run", "-d", "--init", "--network=host",
                  "--label", f"dev.herdr.lab.client={device['id']}",
                  "herdr-lab:linux", "sleep", "infinity")
    try:
        probe(args.run / args.profile, device, client)
    finally:
        call("docker", "rm", "-f", client)


if __name__ == "__main__":
    main()
