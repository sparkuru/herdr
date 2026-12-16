"""Run a named 0040 server on a pinned, disposable macOS guest."""

import argparse
import io
import json
from pathlib import Path
import re
import secrets
import shlex
import signal
import struct
import subprocess
import tempfile
import time

from devices import config, require, validate_run
from guest_identity import check_guest

HOST = "herdr-mac01"
PORT = 49273
PROFILE = "macos-aarch64"
SHA256 = "4dc042cb323e1bd23885b67baf6b00505b0644d2658fc783406be21a9a384881"
HELLO = Path(__file__).resolve().parents[2] / "tests/fixtures/endpoint-hello-v1.json"


def encode(value):
    # Bincode string lengths, as in tests/support/mod.rs. Requests fit in u16.
    data = value.encode()
    n = len(data)
    return (bytes([n]) if n <= 250 else b"\xfb" + struct.pack("<H", n)) + data


def decode(stream):
    marker = stream.read(1)
    require(marker, "Missing endpoint string length")
    n = marker[0]
    if n > 250:
        require(n in (251, 252), "Invalid string length")
        size = 2 if n == 251 else 4
        length = stream.read(size)
        require(len(length) == size, "Truncated endpoint string length")
        n = int.from_bytes(length, "little")
    data = stream.read(n)
    require(len(data) == n, "Truncated endpoint control")
    return data.decode()


def exchange(bridge, kind, value, expected):
    # Generation 1 uses EndpointControl tag 20 in both directions.
    if kind:
        data = b"\x14" + encode(kind) + encode(json.dumps(value))
        bridge.stdin.write(struct.pack("<I", len(data)) + data)
        bridge.stdin.flush()
    while True:
        header = bridge.stdout.read(4)
        require(len(header) == 4, "Endpoint disconnected")
        n, = struct.unpack("<I", header)
        require(0 < n <= 16 * 1024 * 1024, "Invalid frame length")
        payload = bridge.stdout.read(n)
        require(len(payload) == n, "Truncated endpoint frame")
        frame = io.BytesIO(payload)
        if frame.read(1) == b"\x14" and decode(frame) == expected:
            return json.loads(decode(frame))


def files(bridge, root, cli):
    welcome = exchange(bridge, "endpoint.hello.v1", json.loads(HELLO.read_text()),
                       "endpoint.welcome.v1")
    require(welcome["generation"] == 1 and not welcome.get("error"), "Handshake failed")
    boot = exchange(bridge, None, None, "shell.snapshot.v1")["boot_id"]

    def request(number, action):
        reply = exchange(bridge, "endpoint.files.request.v1",
                         dict(id=number, boot=boot, action=action), "endpoint.files.response.v1")
        require(reply["id"] == number and "Ok" in reply["result"], str(reply))
        return reply["result"]["Ok"]

    # A fresh server may open the first shell in HOME. Wait for its cwd
    # before requesting any file data, including on reconnect.
    cli("pane", "run", "w1:p1", "cd ~/repo")
    for number in range(10, 30):
        context = request(number, "Context")["Context"]
        if context["root"] == root:
            break
        time.sleep(.25)
    require(context["root"] == root, "Unexpected workspace root")

    def fetch(number, query):
        return request(number, {"Fetch": dict(token=context["token"], query=query)})["Data"]

    readme = "README.md"
    sample = "RemoteDemo Mac"
    items = fetch(2, {"List": dict(path="", offset=0)})["List"]["items"]
    require(any(x["path"] == readme and not x["dir"] for x in items), "README missing")
    lines = fetch(3, {"Read": dict(path=readme)})["Text"]["lines"]
    require(lines and sample in lines[0], "Preview mismatch")
    hits = fetch(4, {"SearchLiteral": dict(query="RemoteDemo")})["Search"]["matches"]
    require(any(p == readme and n == 1 and sample in s for p, n, s in hits), "Search mismatch")
    return dict(boot=boot, generation=1, root=root, preview=readme, literal_match=1)


def timeout(signum, frame):
    raise TimeoutError("Endpoint response timeout")


def probe(folder, report, result):
    alias = f"{HOST}-{PROFILE}"
    settings = report / "config"
    settings.write_text(config(folder, alias, PORT))
    ssh = ["ssh", "-F", settings, "-T", "-o", "GlobalKnownHostsFile=/dev/null", alias]
    session = "mac" + secrets.token_hex(5)
    prefix = f'cd "$HOME/repo" && exec ../herdr --session {session} '

    def remote(command):
        return subprocess.check_output([*ssh, command], text=True, timeout=30).strip()

    def cli(*args):
        return remote(prefix + shlex.join(args))

    def status(stage):
        text = cli("status", "--json")
        (report / f"{stage}.json").write_text(text + "\n")
        return json.loads(text)["server"]

    def connect(stage):
        with subprocess.Popen([*ssh, prefix + "remote-client-bridge"],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as bridge:
            signal.alarm(60)
            try:
                evidence = files(bridge, root, cli)
            finally:
                signal.alarm(0)
                bridge.terminate()
                try:
                    bridge.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    bridge.kill()
        state = status(stage)
        caps = (state.get("capabilities") or {}).get("workspace_files") or {}
        require(state["running"] and state.get("endpoint_compatible") and
                all(caps.get(k) for k in ("files", "preview", "literal_search")), "Missing capability")
        evidence["version"] = state["version"]
        evidence["capabilities"] = caps
        result[stage] = evidence
        return evidence["boot"]

    def terminal(stage):
        marker = stage + secrets.token_hex(3)
        cli("pane", "run", "w1:p1", f'echo {marker}-$$-$(tty)')
        for _ in range(12):
            text = cli("pane", "read", "w1:p1", "--source", "recent", "--lines", "40")
            found = re.search(marker + r"-(\d+)-(/dev/ttys\d+)", text)
            if found:
                result[stage]["shell_pid"], result[stage]["tty"] = found.groups()
                return found.groups()
            time.sleep(.5)
        raise RuntimeError("PTY input did not produce a terminal identity")

    root = remote('cd "$HOME/repo" && pwd -P')
    require(root == "/Users/tester/repo", "Unexpected sample directory")
    digest = 'shasum -a 256 "$HOME/herdr"'
    require(remote(digest).split()[0] == SHA256, "Unexpected 0040 binary")
    result.update(session=session, binary_sha256=SHA256)
    require(status("before")["status"] == "not_running", "Session already active")
    with (report / "server.log").open("w") as log, subprocess.Popen(
            [*ssh, prefix + "server"], stdin=subprocess.DEVNULL, stdout=log, stderr=log) as server:
        try:
            for _ in range(15):
                require(server.poll() is None, "Foreground server exited")
                if status("starting")["running"]:
                    break
                time.sleep(.5)
            else:
                raise RuntimeError("Server startup timeout")
            boot = connect("first")
            shell = terminal("first")
            require(boot and connect("reconnect") == boot, "Server restarted")
            require(terminal("reconnect") == shell, "Shell replaced")
            require(remote(digest).split()[0] == SHA256, "Binary changed")
        finally:
            try:
                cli("server", "stop")
                server.wait(timeout=20)
                require(not status("after")["running"], "Session still running")
                result["stopped"] = True
            finally:
                if server.poll() is None:
                    server.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    run = parser.parse_args().run
    folder = run / PROFILE
    validate_run(run)
    validate_run(folder)
    result = check_guest(run, PROFILE, HOST, PORT, (folder / "host.pub").read_text())
    report = Path(tempfile.mkdtemp(prefix="probe-", dir=folder))
    result["acceptance"] = "failed"
    signal.signal(signal.SIGALRM, timeout)
    try:
        probe(folder, report, result)
        result["acceptance"] = "passed"
    finally:
        data = json.dumps(result, indent=2)
        (report / "result.json").write_text(data + "\n")
        print(data, flush=True)


if __name__ == "__main__":
    main()
