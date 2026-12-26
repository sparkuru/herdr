# -*- coding: utf-8 -*-
"""0050.06 direct SSH transfer fault injection. Run serially on hack4fun only.

Prepare a private absolute RUN with RUN/herdr and herdr-lab:linux per README.md.
Builder needs Python 3.11+ for host_state. Guests need Python 3.9+ with pidfd
support. Keep build log and dirty diff separately.
    python3 scripts/server-lab/transfer_recovery.py "$RUN" --revision "$REV" --direction upload --scenario crash
    python3 scripts/server-lab/transfer_recovery.py "$RUN" --revision "$REV" --direction download --scenario handoff --window final

One fresh full device and client per invocation. Keep recovery-*/ private.
For client, crash and handoff, --window between holds the second Open before
the server sees it. --window final holds the last server Finish response.
Uploads are published before this response. Downloads publish locally only
after receipt and have no subsequent client-to-server completion handshake.
A receipt cut races the real transport. Only a durable remote finish with an
unadvanced client cursor counts. An unconfirmed window exits nonzero.
After forced interruption inspect full/device.json before devices.py destroy RUN full.
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import time

from continuity import A, B, FILES, LOCAL, RATE, SECOND, SIZE, Probe, inventory, partials
import devices
import host_state
import lifecycle as lab
from single_ssh import create_client


# Executed inside the respective private PID namespace, never on the builder.
# Bind signals to the previously observed instance, including across PID reuse.
PROCESS = r"""
import json, os, signal, sys, time
from pathlib import Path
if not __debug__:
    raise RuntimeError("Ownership checks require assertions")
role, alias, expected, action, rate, *tty = sys.argv[1:]
exe = Path('/usr/local/bin/herdr')
matches = []
for path in Path('/proc').glob('[0-9]*'):
    try:
        if not path.joinpath('exe').samefile(exe) or path.stat().st_uid != os.getuid():
            continue
        args = (path/'cmdline').read_bytes().split(b'\0')[1:-1]
        if args != [role.encode()]:
            if role != 'server' or args[:2] != [b'server', b'--handoff-import']:
                continue
        fd = os.pidfd_open(int(path.name))
        stat = (path/'stat').read_text().rsplit(')', 1)[1].split()
        env = dict(x.split(b'=',1) for x in (path/'environ').read_bytes().split(b'\0') if b'=' in x)
        if role == 'client':
            parent = Path('/proc')/stat[1]
            assert parent.joinpath('exe').samefile(exe)
            assert (parent/'cmdline').read_bytes().split(b'\0')[1:-1] == [b'--remote', alias.encode()]
            assert json.loads(env[b'HERDR_REMOTE_PREFERENCES_IDENTITY']) == [alias, 'default']
            assert env[b'HERDR_TRANSFER_KIB_PER_SECOND'] == rate.encode()
            if action == 'hold-upload':
                assert tty == [os.readlink(path/'fd/0')] and tty[0].startswith('/dev/pts/')
                bridge = parent
        else:
            assert env[b'HERDR_PTY_SUPERVISOR'] == b'1' and env[b'LAB_OWNER'] == alias.encode()
        matches.append((path.name + ':' + stat[19], fd))
    except (FileNotFoundError, ProcessLookupError, PermissionError):
        continue
if not matches and action == 'lookup':
    sys.exit()
assert len(matches) == 1
identity, fd = matches[0]
if action != 'lookup':
    assert identity == expected and role in ('server','client')
    if action == 'hold-upload':
        assert role == 'client'
        cursor, = Path.home().glob('.herdr*/state/transfer-client-v1/*/cursor')
        assert json.loads(cursor.with_name('plan').read_bytes())['upload']
        # The launcher forwards each base64 Write to OpenSSH on a dedicated
        # thread. Learn its TID from repeated chunk-sized pipe writes. Only
        # observe the launcher; it must keep draining the socket after STOP.
        until = time.monotonic() + 14
        previous, bursts = {}, {}
        while True:
            if time.monotonic() >= until or json.loads(cursor.read_bytes())['finishing']:
                raise TimeoutError('No unique upload writer before Finish')
            for io in (bridge/'task').glob('*/io'):
                try:
                    count = int(io.read_bytes().split(b'wchar:')[1].split()[0])
                except (FileNotFoundError, ProcessLookupError):
                    continue
                if count - previous.get(io, count) >= 8192:
                    bursts[io] = bursts.get(io, 0) + 1
                previous[io] = count
            writers = [io for io, n in bursts.items() if n >= 2]
            if writers:
                writer, = writers
                break
            time.sleep(.005)

        # The cursor rename precedes dispatch. Keep a short lookback in case
        # the bridge has already forwarded Finish by the first cursor read.
        last = previous[writer]
        sent = None
        with writer.open('rb', buffering=0) as counters:
            while time.monotonic() < until:
                state = json.loads(cursor.read_bytes())
                assert state['completed'] == 0 and state['opened']
                counters.seek(0)
                count = int(counters.read(512).split(b'wchar:')[1].split()[0])
                now = time.monotonic()
                if 180 <= count - last < 8192:
                    sent = (now, count - last)
                last = count
                if state['finishing'] and sent and now - sent[0] < .01:
                    signal.pidfd_send_signal(fd, signal.SIGSTOP)
                    print(json.dumps(dict(client=identity, tty=tty[0], writer=writer.parent.name,
                                          chunks=bursts[writer], outbound_bytes=sent[1])))
                    sys.exit()
                if not state['finishing']:
                    time.sleep(.0002)
        raise TimeoutError('No outbound Finish candidate')
    if action == 'receipt':
        assert role == 'client'
        cursor, = Path.home().glob('.herdr*/state/transfer-client-v1/*/cursor')
        until = time.monotonic() + 14
        while not json.loads(cursor.read_bytes())['finishing']:
            if time.monotonic() > until:
                raise TimeoutError('Finish never issued')
            time.sleep(.0001)
        # Allow the outbound Finish to reach the bridge. Check both journals later.
        time.sleep(.0006)
    else:
        assert action == 'kill'
    signal.pidfd_send_signal(fd, signal.SIGKILL)
print(identity)
"""

# The plan contains a private task key. Return only a digest linking it to
# the server directory. Never archive supervisor tickets, argv or environments.
JOURNAL = r"""
import base64, hashlib, json, os, stat, sys
from pathlib import Path
side = sys.argv[1]
records = []
for d in Path.home().glob('.herdr*/state/transfer-' + side + '-v1/*'):
    info = d.lstat()
    assert stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid() and not info.st_mode & 0o077
    row = dict(id=d.name, uid=info.st_uid, mode=oct(info.st_mode & 0o777), files={})
    for path in d.iterdir():
        info = path.lstat()
        assert stat.S_ISREG(info.st_mode) and not info.st_mode & 0o077
        assert info.st_uid == os.getuid() and info.st_nlink == 1
        row['files'][path.name] = [info.st_ino, info.st_size]
        if path.name == 'bytes':
            row['sha256'] = hashlib.sha256(path.read_bytes()).hexdigest()
        if path.name in ('stream','cursor','plan'):
            obj = json.loads(path.read_bytes())
            if path.name == 'plan' and side == 'client':
                key = json.dumps(obj.pop('key'), separators=(',',':')).encode()
                row['server_id'] = base64.urlsafe_b64encode(hashlib.sha256(key).digest()).decode().rstrip('=')
                obj['jobs'] = [j['operation'] for j in obj['jobs']]
            row[path.name] = obj
    if row['files']:
        records.append(row)
assert len(records) <= 1
print(json.dumps(records[0] if records else {}))
"""

# Observe directory publication independently of the two journals. Creation
# by linkat and rename both count. Deletion or replacement invalidates a pass.
WATCH = r"""
import ctypes, json, os, struct, sys
lib = ctypes.CDLL(None, use_errno=True)
fd = lib.inotify_init1(0)
assert fd >= 0 and lib.inotify_add_watch(fd, os.fsencode(sys.argv[1]), 0x3c0) >= 0
with open('/tmp/publications', 'x', buffering=1) as out:
    print('ready', file=out)
    while True:
        data = os.read(fd, 65536)
        while data:
            wd, mask, cookie, size = struct.unpack_from('iIII', data)
            name = os.fsdecode(data[16:16+size].rstrip(b'\0'))
            print(json.dumps([mask, name]), file=out)
            data = data[16+size:]
"""

# Inside the disposable server only. Gate a single direct SSH session at the
# existing endpoint socket. No SSH wrapper, fabricated replies or payload logs.
# Restore the listener before the first transfer, including for live handoff.
GATE = r"""
import os, select, socket, sys, time
from pathlib import Path
window, size = sys.argv[1:]
assert __debug__ and window in ('between', 'final') and int(size) > 0
os.umask(0o077)
root = Path.home()
assert root == Path('/home/tester') and os.getuid() != 0
address, = root.glob('.herdr*/run/herdr-client.sock')
assert address.is_socket() and not address.is_symlink() and address.stat().st_uid == os.getuid()
backend = address.with_name('recovery-backend.sock')
assert not os.path.lexists(backend)
state = root / '.recovery-gate'
state.mkdir(mode=0o700)
listener = socket.socket(socket.AF_UNIX)
listener.settimeout(30)
address.rename(backend)
try:
    listener.bind(str(address))
    listener.listen()
    (state / 'ready').touch()
    # Ignore connection-only liveness probes. The real client sends Hello.
    while True:
        bridge, _ = listener.accept()
        bridge.settimeout(15)
        if bridge.recv(1, socket.MSG_PEEK):
            break
        bridge.close()
finally:
    listener.close()
    backend.replace(address)
server = socket.socket(socket.AF_UNIX)
server.settimeout(15)
server.connect(str(address))
if window == 'between':
    source = bridge
    marker = b'"operation":2,"command":{"Open":'
else:
    source = server
    marker = b'"Resumed":{"Finished":{"size":' + size.encode() + b','
peers = {server: bridge, bridge: server}
tail = b''
held = False
deadline = time.monotonic() + 120
while time.monotonic() < deadline:
    for sock in select.select(list(peers), [], [], 1)[0]:
        data = sock.recv(65536)
        if not data:
            sys.exit(0)
        if sock is source:
            if held:
                continue
            # Match across arbitrarily split reads. A partially forwarded
            # frame cannot be decoded until the remaining bytes arrive.
            if marker in tail + data:
                held = True
                (state / window).touch()
                continue
            tail = (tail + data)[1-len(marker):]
        peers[sock].sendall(data)
raise TimeoutError('Recovery gate timed out')
"""


class Recovery(Probe):
    """Reuse the baseline SSH setup, A/B workspaces, selection and review."""

    window = "mid"

    def verify_pair(self) -> None:
        """Require both full IDs and isolated process namespaces before injection."""
        folder = self.report.parent / "full"
        devices.verify(folder, self.device)
        server = devices.inspect_device(folder, self.device)
        client = json.loads(devices.call("docker", "container", "inspect", self.client))[0]
        lab.require(client["Id"] == self.client and not client["Mounts"]
                    and client["Config"]["Labels"][devices.LABEL + ".client"] == self.device["id"]
                    and client["Config"]["Image"] == "herdr-lab:linux"
                    and client["Config"]["Cmd"] == ["sleep", "infinity"]
                    and all(c["HostConfig"]["PidMode"] in ("", "private")
                            and not c["HostConfig"]["Privileged"] for c in (client, server)),
                    "Unverified lab ownership or PID namespace")

    def process(self, role: str, expected: str = "", action: str = "lookup") -> str:
        """Inspect or signal just the validated direct client or supervised server."""
        execute = self.local if role == "client" else self.remote
        return execute("python3", "-I", "-c", PROCESS, role, self.device["alias"], expected, action, str(RATE))

    def launch(self) -> None:
        """Start the default guest server with explicit supervision on both boots."""
        lab.require(not self.process("server"), "Unexpected existing server")
        lab.command("docker", "exec", "-d", "-u", "tester", "-w", "/home/tester",
                    "-e", "USER=tester", "-e", "LOGNAME=tester",
                    "-e", "HOME=/home/tester", "-e", "SHELL=/bin/bash",
                    "-e", "HERDR_STARTUP_CWD=/home/tester", "-e", "HERDR_PTY_SUPERVISOR=1",
                    "-e", "LAB_OWNER=" + self.device["alias"], self.device["id"],
                    "sh", "-ec", "exec herdr server >>/tmp/server-start.log 2>&1")
        self.remote("sh", "-ec", """
            for i in $(seq 100); do
                if herdr pane list >/dev/null 2>&1; then exit 0; fi
                sleep .1
            done
            exit 1
        """)
        lab.require(bool(self.process("server")), "Supervised server did not start")

    def status(self, stage: str, running: bool) -> None:
        """Preserve baseline preflight before starting the supervised server."""
        super().status(stage, running)
        if stage == "before":
            self.launch()
            if self.window != "mid":
                self.verify_pair()
                lab.command("docker", "exec", "-d", "-u", "tester", "-e", "HOME=/home/tester",
                            self.device["id"], "python3", "-I", "-c", GATE, self.window,
                            str(len(SECOND.encode())))
                self.wait_for_gate("ready")

    def wait_for_gate(self, marker: str) -> None:
        """Require an observed transport boundary, never assume one by elapsed time."""
        self.remote("sh", "-ec", """
            for i in $(seq 160); do
                if test -f "$HOME/.recovery-gate/$1"; then exit 0; fi
                sleep .1
            done
            exit 1
        """, "sh", marker)
        self.log("gate", marker=marker)

    def frame(self, stage: str, *markers: str, timeout: float = 20) -> str:
        """Check tree roots independently of abbreviated headers and scrolling PTY output."""
        # Probe.select also passes the root as its first Files marker.
        if not markers or markers[0] not in (A, B):
            return super().frame(stage, *markers, timeout=timeout)
        root = markers[0]
        label, items = ("LabA", ("mark1", "mark2")) if root == A else ("LabB", ("onlyB",))
        visible = dict.fromkeys((*items, *markers[1:]))
        text = super().frame(stage, *visible, timeout=timeout)
        self.check_root(stage, label, root)
        return text

    def check_root(self, stage: str, label: str, root: str) -> int:
        """Verify the actual shell cwd even when A and B show identical entries."""
        pane = self.panes[label]
        response = self.remote("herdr", "pane", "process-info", "--pane", pane)
        info = json.loads(response)["result"]["process_info"]
        pid = info["shell_pid"]
        lab.require(info["pane_id"] == pane and isinstance(pid, int) and pid > 0,
                    f"{stage}: unexpected pane identity")
        cwd = self.remote("readlink", f"/proc/{pid}/cwd")
        self.log(stage + "-root", label=label, pane=pane, shell_pid=pid, cwd=cwd, expected=root)
        if label == "LabA":
            lab.require(str(pid) == self.original_shell_pid, f"{stage}: LabA shell changed")
        else:
            lab.require(str(pid) != self.original_shell_pid, f"{stage}: LabB shares LabA shell")
        lab.require(cwd == root, f"{stage}: pane {pane} cwd {cwd!r}, expected {root!r}")
        return pid

    def same_root(self, detached: tuple[dict, dict]) -> None:
        """A matching directory alone cannot authorize another workspace's task."""
        pid = self.check_root("before-shared", "LabB", B)
        for stage, root, names in (("shared", A, ("mark1", "mark2")),
                                   ("separate", B, ("onlyB",))):
            self.click(3, 12)
            self.send(f"cd {root} && echo {stage}-$$-$PWD", "Enter")
            self.frame(stage + "-shell", f"{stage}-{pid}-{root}")
            self.click(3, 12)
            text = self.frame(stage + "-files", "Transfers", *names)
            lab.require(self.check_root(stage, "LabB", root) == pid, "LabB shell changed")
            if root == A:
                lab.require(not any(self.marks(text).values()) and "■" not in text,
                            "LabB inherited selections from LabA")
            time.sleep(.5)
            lab.require(self.journals(stage + "-grant") == detached,
                        "Transfer changed under LabB's authorization")

    def peers(self, stage: str) -> tuple[str, str]:
        """Record verified process generations without command-line secrets."""
        client, server = self.process("client"), self.process("server")
        lab.require(bool(client and server), "Missing direct client or server")
        self.log(stage, client=client, server=server, supervisor=True,
                 preferences=[self.device["alias"], "default"])
        return client, server

    def journals(self, stage: str) -> tuple[dict, dict]:
        """Read both independent journals. A disappearing entry is a sampling race."""
        client = json.loads(self.local("python3", "-I", "-c", JOURNAL, "client"))
        server = json.loads(self.remote("python3", "-I", "-c", JOURNAL, "server"))
        self.log(stage, client=client, server=server)
        return client, server

    def heartbeat(self, stage: str) -> tuple[str, ...]:
        """Require fresh input to the original shell, backed by a real supervisor."""
        nonce = secrets.token_hex(4)
        if stage == "original":
            self.send("export KEEP=" + nonce, "Enter")
            self.send("(i=0; while sleep .3; do i=$((i+1)); echo tick-$i; done) | tee /tmp/ticks &", "Enter")
        self.send(f"echo {nonce}-$$-$(tty)-$KEEP | tee -a /tmp/answers", "Enter")
        text = self.frame(stage, nonce + "-", "tick-1" if stage == "original" else "tick-")
        self.remote("sh", "-ec", """
            for i in $(seq 30); do
                if grep -q "^$1-" /tmp/answers; then exit 0; fi
                sleep .1
            done
            exit 1
        """, "sh", nonce)
        answer = self.remote("tail", "-1", "/tmp/answers")
        match = re.fullmatch(nonce + r"-(\d+)-(/dev/pts/\d+)-([0-9a-f]{8})", answer)
        lab.require(bool(match), "No fresh shell response")
        self.frame(stage + "-answer", answer)
        pid, tty, value = match.groups()
        if stage == "original":
            self.original_shell_pid = pid
        parent = self.remote("sh", "-ec", """
            test "$(readlink /proc/$1/fd/0)" = "$2"
            p=$(awk '{print $4}' /proc/$1/stat)
            test /proc/$p/exe -ef /usr/local/bin/herdr
            tr '\\000' '\\n' </proc/$p/cmdline | sed -n '2p' | grep -qx -- --internal-pty-pane-v1
            awk '{print $1 ":" $22}' /proc/$1/stat /proc/$p/stat
        """, "sh", pid, tty)
        self.log(stage + "-shell", shell=answer, parent=parent, ticks=re.findall(r"tick-\d+", text))
        return pid, tty, value, parent

    def reconnect(self, previous: str, detached_tick: int) -> None:
        """Use a new clean tmux tty. Reopen Files only after selecting A."""
        lab.require(not self.process("client"), "Unexpected surviving client")
        lab.tmux_exec(self.client, "new-window", "-t", lab.TMUX_SESSION + ":")
        alias = self.device["alias"]
        self.send(f"cd {LOCAL} && HERDR_TRANSFER_KIB_PER_SECOND={RATE} herdr --remote {alias}", "Enter")
        text = self.frame("reconnected", alias + ":", "LabA", "LabB")
        lab.require("Transfers" not in text and self.process("client") != previous,
                    "Files opened before controlled reauthorization or old client survived")
        text = self.focus("LabA", "original-focus", f"tick-{detached_tick}")
        lab.require(detached_tick in map(int, re.findall(r"tick-(\d+)", text)),
                    "Detached output did not reach the new terminal")

    def logs(self) -> None:
        """Keep guest diagnostics even when a UI or journal assertion failed."""
        missing = []
        for side, execute in (("client", self.local), ("server", self.remote)):
            data = execute("sh", "-c", """
                for f in /tmp/server-start.log /tmp/publications /tmp/answers /tmp/ticks \
                         "$HOME"/.herdr*/logs/*.log; do
                    if test -f "$f"; then echo "$f"; tail -c 65536 "$f"; fi
                done
            """)
            (self.report / f"{side}.log").write_text(data + "\n")
            if f"herdr-{side}.log" not in data:
                missing.append(side)
        lab.require(not missing, f"Missing product logs for {missing}")


def prefix(pair: tuple[dict, dict], upload: bool, operation: int = 1) -> int:
    """Correlate the queue, operation, peer identities and independent SHA-256 prefixes."""
    client, server = pair
    source, sink = pair if upload else pair[::-1]
    name = FILES[operation - 1]
    data = b"first\n".ljust(SIZE, b"\0") if operation == 1 else SECOND.encode()
    lab.require(client["server_id"] == server["id"] and client["plan"]["upload"] == upload
                and client["plan"]["jobs"] == [1, 2] and client["cursor"]["completed"] == operation - 1
                and client["cursor"]["opened"] and server["plan"]["operation"] == operation
                and client["cursor"]["remote"] == server["stream"]["proof"]["object"]
                and server["plan"]["peer"] == client["stream"]["proof"]["object"],
                "Unrelated journals")
    for record, root in zip(pair, (LOCAL, A)):
        stream = record["stream"]
        point = stream["proof"]["point"]
        offset = point["offset"]
        lab.require(stream["path"] == root + "/" + name and stream["operation"] == operation
                    and 0 < offset <= len(data), "Invalid file checkpoint")
        lab.require(bytes(point["digest"]) == hashlib.sha256(data[:offset]).digest()
                    and bytes(stream["proof"]["content"]["digest"]) == hashlib.sha256(data).digest(),
                    "Invalid prefix or source digest")
    received = sink["stream"]["proof"]["point"]
    offset = received["offset"]
    lab.require(sink["files"]["bytes"] == [sink["stream"]["object"]["index"], offset]
                and sink["sha256"] == bytes(received["digest"]).hex()
                and source["stream"]["proof"]["point"]["offset"] - offset in (0, 8192),
                "Spool and offsets disagree")
    return offset


def boundary(p: Recovery, upload: bool, stage: str) -> tuple[dict, dict]:
    """Require real task state on both sides plus independently observed publications."""
    local, remote = p.journals(stage)
    cursor = local["cursor"]
    lab.require(local["server_id"] == remote["id"] and local["plan"]["jobs"] == [1, 2]
                and local["plan"]["upload"] == upload and cursor["completed"] == 1
                and cursor["opened"] and not cursor["skipped"]
                and remote["plan"]["finished"] and remote["stream"]["finished"]
                and not local["stream"]["finished"], "Unexpected boundary state")
    if p.window == "between":
        lab.require(not cursor["finishing"] and cursor["remote"] is None
                    and local["stream"]["operation"] == 2
                    and local["stream"]["proof"]["point"]["offset"] == 0
                    and remote["plan"]["operation"] == remote["stream"]["operation"] == 1
                    and remote["stream"]["proof"]["point"]["offset"] == SIZE,
                    "Second Open was not held between files")
    else:
        lab.require(cursor["finishing"] and prefix((local, remote), upload, 2) == len(SECOND.encode()),
                    "Final server commitment or unconsumed receipt missing")
    target = p.remote if upload else p.local
    expected = list(FILES) if upload and p.window == "final" else [FILES[0]]
    events = target("cat", "/tmp/publications").splitlines()
    published = [json.loads(line)[1] for line in events[1:]]
    p.log(stage + "-publications", published=published, window=p.window)
    lab.require(events[0] == "ready" and published == expected, "Wrong publication boundary")
    return local, remote


def checkpoint(p: Recovery, upload: bool, stage: str) -> tuple[tuple[dict, dict], int]:
    """Avoid sampling across a chunk boundary between the two docker exec calls."""
    for attempt in range(3):
        try:
            pair = p.journals(stage)
            if all("stream" in row for row in pair):
                sent, received = (row["stream"]["proof"]["point"]["offset"]
                                  for row in (pair if upload else pair[::-1]))
                if sent == received and not any(row["stream"].get("writing") for row in pair):
                    return pair, prefix(pair, upload)
        except subprocess.CalledProcessError as error:
            if "FileNotFoundError" not in error.stderr:
                raise
            p.log("journal-rename", attempt=attempt)
        time.sleep(.07)
    raise lab.HarnessError(f"No stable paired checkpoint at {stage}")


def progress(p: Recovery, stage: str, minimum: int) -> int:
    """Keep the first numeric progress frame, including a wrong zero on resume."""
    deadline = time.monotonic() + 6
    while time.monotonic() < deadline:
        text = p.frame(stage, "active", "Queued", *FILES, timeout=3)
        match = re.search(r"[↑↓]\s+a\.bin +(\d+)%", text)
        if match:
            percent = int(match[1])
            p.log(stage + "-percent", value=percent, minimum=minimum)
            if stage == "returned" or percent >= minimum:
                lab.require(minimum <= percent < 100, "Progress reset or fault window missed")
                return percent
        time.sleep(.15)
    raise lab.HarnessError("No first-file progress")


def interrupt_upload_receipt(p: Recovery, client: str) -> None:
    """Keep the verified client stopped until the server has published its receipt."""
    tty = lab.tmux_exec(p.client, "display-message", "-p", "-t", lab.TMUX_SESSION,
                        "#{pane_tty}").strip()
    held = p.local("python3", "-I", "-c", PROCESS, "client", p.device["alias"],
                   client, "hold-upload", str(RATE), tty)
    try:
        p.log("upload-receipt-stop", **json.loads(held))
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            local, remote = p.journals("upload-receipt-held")
            lab.require(local["cursor"]["finishing"] and not local["stream"]["finished"],
                        "Client already consumed the upload receipt")
            if remote["plan"]["finished"] and remote["stream"]["finished"]:
                lab.require(prefix((local, remote), True) == SIZE, "Incomplete upload receipt")
                return
            time.sleep(.1)
        raise lab.HarnessError("Server did not finish while client was stopped")
    finally:
        p.process("client", client, "kill")


def inject(p: Recovery, scenario: str, client: str, server: str, *, upload: bool = False):
    """Interrupt only the process observed in this attempt."""
    if scenario != "cancel":
        # Dock visibility persists per direct SSH identity. Keep Files closed
        # across launch so the first visible context can be deliberately B.
        p.click(3, 12)
        lab.require("Transfers" not in p.frame("hidden", "tick-"), "Files still visible")
    held = None
    if p.window != "mid":
        p.wait_for_gate(p.window)
        held = boundary(p, upload, "held")
    p.verify_pair()
    lab.require(p.peers("fault-target") == (client, server), "Process changed before fault")
    p.log("inject", scenario=scenario, window=p.window)
    if scenario == "crash":
        p.process("server", server, "kill")
        start = int(p.remote("wc", "-l", "/tmp/ticks").split()[0])
        time.sleep(.6)
        p.frame("server-down")
        p.status("crashed", False)
        end = int(p.remote("wc", "-l", "/tmp/ticks").split()[0])
        p.log("unsupervised-by-server", first=start, last=end)
        lab.require(end > start, "No PTY output during server outage")
        p.launch()
    elif scenario == "handoff":
        result = p.remote("sh", "-ec", "herdr server live-handoff 2>&1")
        p.log("handoff-acknowledged", result=result)
        lab.require("live handoff complete" in result, "Missing handoff acknowledgement")
    elif scenario == "receipt" and upload:
        interrupt_upload_receipt(p, client)
    else:
        if scenario == "cancel":
            p.frame("cancelling", "Cancel batch", "Queued", timeout=2)
            p.send("x")
            p.frame("cancelled", "Cancelled", timeout=5)
            rows = p.history("cancelled-history")
            lab.require(len(rows) == 1 and re.search(r"– +a\.bin +Cancelled", rows[0]),
                        "Unexpected cancellation history")
            lab.require(not any(p.journals("cancel-cleanup")), "Cancellation retained a task")
            p.click(3, 12)
            lab.require("Transfers" not in p.frame("cancel-hidden", "tick-"), "Files still visible")
        p.process("client", client, "receipt" if scenario == "receipt" else "kill")
    time.sleep(.6)
    p.frame("interrupted")
    # Some client versions keep a disconnect notice open until dismissed.
    if p.process("client") == client:
        p.log("close-disconnected-client", client=client)
        p.process("client", client, "kill")
        time.sleep(.4)
    lab.require(not p.process("client"), "Unexpected client after fault")
    return held


def check_history(p: Recovery, scenario: str, returned: bool = False) -> list[str]:
    """Distinguish a rejected or cancelled queue from a completed pair."""
    rows = p.history("after-switch" if returned else "settled")
    if scenario == "cancel":
        lab.require(not rows or (len(rows) == 1 and "Cancelled" in rows[0]), "Cancelled task revived")
    elif scenario in ("changed", "expired"):
        lab.require(len(rows) == 1 and re.search(r"× +a\.bin +Failed", rows[0]),
                    "Missing failed task")
    else:
        lab.require(len(rows) == 2 and all(any(re.search(r"✓ +" + re.escape(name)
                    + r" +(Complete|Done)\b(?! ×)", row) for row in rows) for name in FILES),
                    "Missing or repeated completion")
    return rows


def exercise(p: Recovery, direction: str, scenario: str) -> dict:
    """Run one real reviewed transfer through the selected failure boundary."""
    upload = direction == "upload"
    rejected = scenario in ("changed", "expired")
    success = not rejected and scenario != "cancel"
    source, src, target, dst = ((p.local, LOCAL, p.remote, A) if upload else
                                (p.remote, A, p.local, LOCAL))
    shell = p.heartbeat("original")
    client, server = p.peers("original-processes")
    source("sh", "-ec", """
        cd "$1"
        printf 'first\\n' > a.bin
        truncate -s "$2" a.bin
        printf '%s' "$3" > b.txt
    """, "sh", src, str(SIZE), SECOND)
    expected = {name: source("sha256sum", f"{src}/{name}").split()[0] for name in FILES}
    original, initial, other = inventory(source, src), inventory(target, dst), inventory(p.remote, B)
    p.log("fixtures", expected=expected, source=original, destination=initial, B=other)
    guest = ("-u", "tester", p.device["id"]) if upload else (p.client,)
    lab.command("docker", "exec", "-d", *guest, "python3", "-I", "-c", WATCH, dst)
    target("sh", "-ec", "for i in $(seq 30); do grep -qx ready /tmp/publications && exit; sleep .1; done; exit 1")
    selection = p.select(upload)
    lab.require(all(selection.values()), "A lost marked files")
    p.send("Enter")
    before = progress(p, "approved", 6)
    active, offset = checkpoint(p, upload, "in-flight")
    lab.require(offset < SIZE and sorted(inventory(target, dst)) == sorted(initial),
                "Already published before fault")
    held = inject(p, scenario, client, server, upload=upload)
    ticks = int(p.remote("wc", "-l", "/tmp/ticks").split()[0])
    p.status("before-reconnect", True)
    if held:
        detached = boundary(p, upload, "detached")
        lab.require(held == detached and all(a["id"] == b["id"] for a, b in zip(active, held)),
                    "Task changed across the held boundary")
    else:
        detached = p.journals("detached")
    if not held and scenario != "cancel":
        saved = prefix(detached, upload)
        lab.require(saved >= offset and all(a["id"] == b["id"] for a, b in zip(active, detached)),
                    "Checkpoint regressed or changed identity")
        if scenario == "receipt":
            lab.require(saved == SIZE and detached[0]["cursor"]["finishing"]
                        and detached[1]["plan"]["finished"] and detached[1]["stream"]["finished"]
                        and not detached[0]["stream"]["finished"], "Receipt window unconfirmed")
        else:
            lab.require(saved < SIZE and sorted(inventory(target, dst)) == sorted(initial),
                        "Fault missed partial window")
    if scenario == "changed":
        source("sh", "-ec", "printf X | dd of=\"$1\" conv=notrunc status=none", "sh", src + "/a.bin")
        original = inventory(source, src)
        lab.require(source("sha256sum", src + "/a.bin").split()[0] != expected["a.bin"],
                    "Source mutation failed")
        p.log("changed", source=original)
    if scenario == "expired":
        # Exercise lazy TTL cleanup without altering either machine's clock.
        key = detached[1]["id"]
        lab.require(bool(re.fullmatch(r"[A-Za-z0-9_-]{43}", key)), "Bad journal id")
        p.remote("sh", "-ec", """
            set -- "$HOME"/.herdr*/state/transfer-server-v1/"$1"
            test "$#" = 1
            test -d "$1"
            test ! -L "$1"
            touch -c -d '2 hours ago' "$1"
        """, "sh", key)
    time.sleep(.5)
    away = int(p.remote("wc", "-l", "/tmp/ticks").split()[0])
    lab.require(away > ticks, "No detached output")
    p.reconnect(client, away)
    lab.require(shell == p.heartbeat("restored"), "Shell, supervisor, TTY or variable changed")
    new_client, new_server = p.peers("new-processes")
    lab.require(new_client != client and (server != new_server) == (scenario in ("crash", "handoff")),
                "Unexpected client or server generation")
    # Enter B first. Its fresh authorization must not unlock A's suspended queue.
    p.focus("LabB", "before-grant", "LabB")
    p.click(3, 12)
    p.frame("other-root", B, "onlyB", "Transfers")
    time.sleep(.5)
    lab.require(p.journals("other-grant") == detached, "Transfer changed under B's authorization")
    if held:
        p.same_root(detached)
    p.focus("LabA", "renew-grant", A, "mark1")
    if not held and scenario in ("client", "crash", "handoff"):
        progress(p, "returned", max(before, saved * 100 // SIZE))
        resumed, advanced = checkpoint(p, upload, "resuming")
        sink = 1 if upload else 0
        lab.require(advanced > saved and all(
            a["id"] == b["id"] and a["stream"]["object"] == b["stream"]["object"]
            for a, b in zip(detached, resumed))
            and resumed[sink]["files"]["bytes"][0] == detached[sink]["files"]["bytes"][0],
            "Transfer did not advance on original spool")
    if success:
        p.frame("complete", "✓", "b.txt", "a.bin", "Clear", timeout=22)
        target("sh", "-ec", """
            for i in $(seq 120); do test ! -f "$1/b.txt" || exit 0; sleep .1; done
            exit 1
        """, "sh", dst)
    elif rejected:
        reason = "expired" if scenario == "expired" else ("source changed" if upload else "Transfer identity")
        p.frame("refused", "Failed", reason, timeout=8)
    else:
        time.sleep(SIZE / (RATE * 1024) + 1)
    time.sleep(.5)
    rows = check_history(p, scenario)
    p.focus("LabB", "history-B", B, "onlyB")
    p.focus("LabA", "history-A", A, "mark1")
    returned = check_history(p, scenario, True)
    p.status("after", True)
    final, pending = inventory(target, dst), partials(target, dst)
    events = target("cat", "/tmp/publications").splitlines()
    target("sh", "-ec", """
        for file in /proc/[0-9]*/fd/*; do
            test "$(readlink "$file" || :)" != /tmp/publications || exit 0
        done
        exit 1
    """)
    publications = [json.loads(line) for line in events[1:]]
    actual = {name: next((line.split()[0] for line in final if line.endswith(" ./" + name)), None)
              for name in FILES}
    left = p.journals("cleanup")
    p.log("result", publications=publications, actual=actual, destination=final, pending=pending)
    lab.require(events[0] == "ready" and all(mask in (128, 256) for mask, _ in publications)
                and [name for _, name in publications] == (list(FILES) if success else []),
                "Missing, repeated or unexpected publication")
    wanted = initial + ([f"f {SIZE} a.bin", f"f {len(SECOND.encode())} b.txt"]
                        + [f"{digest}  ./{name}" for name, digest in expected.items()] if success else [])
    lab.require(sorted(final) == sorted(wanted) and not pending and
                sorted(inventory(source, src)) == sorted(original) and sorted(inventory(p.remote, B)) == sorted(other),
                "Unexpected inventory, digest or temporary file")
    # A local upload rejection can occur before Open. No new server grant
    # exists to discard that private spool. Report it separately until expiry.
    retained = bool(left[1])
    lab.require(not left[0] and (not retained or (scenario == "changed" and upload and left[1] == detached[1])),
                "Unexpected retained journal")
    output = p.remote("cat", "/tmp/ticks").splitlines()
    lab.require(output == [f"tick-{i+1}" for i in range(len(output))] and len(output) > away
                and len(p.remote("cat", "/tmp/answers").splitlines()) == 2,
                "Missing or duplicate terminal output/input")
    return dict(shell=shell, client=[client, new_client], server=[server, new_server],
                ticks=[ticks, away, len(output)], expected=expected, actual=actual, selection=selection,
                history=rows, returned=returned, publications=publications, server_retained=retained)


class CLIStyle:
    """Keep terminal colors out of machine-readable reports."""

    @staticmethod
    def color(text: str, code: int = 36) -> str:
        """Format human-facing progress on a terminal."""
        return f"\033[{code}m{text}\033[0m" if sys.stderr.isatty() else text


class ColoredArgumentParser(argparse.ArgumentParser):
    """Highlight the example and switches in interactive help."""

    def format_help(self) -> str:
        """Keep the baseline invocation copyable."""
        return re.sub(r"(?m)^    python3 .*|--[a-z-]+", lambda m: CLIStyle.color(m[0]),
                      super().format_help())


def main() -> int:
    """Preserve partial evidence and fail closed on cleanup or host drift."""
    parser = ColoredArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("run", type=Path, help="Private absolute lab directory")
    parser.add_argument("--revision", required=True, help="Declared source revision and build label")
    parser.add_argument("--direction", choices=("upload", "download"), required=True)
    parser.add_argument("--scenario", choices=("client", "crash", "handoff", "changed", "cancel",
                                               "receipt", "expired"), required=True)
    parser.add_argument("--window", choices=("mid", "between", "final"), default="mid",
                        help="Fault boundary for client, crash or handoff")
    parser.add_argument("--log", action="store_true", help="Print failure diagnostics to stderr")
    args = parser.parse_args()
    if args.window != "mid" and args.scenario not in ("client", "crash", "handoff"):
        parser.error("--window between/final requires client, crash or handoff")
    lab.require(socket.gethostname() == "hack4fun", "Expected lab-aio builder")
    devices.validate_run(args.run)
    folder = args.run / "full"
    report = Path(tempfile.mkdtemp(prefix="recovery-", dir=args.run))
    print(CLIStyle.color(str(report)), file=sys.stderr, flush=True)
    summary = dict(direction=args.direction, scenario=args.scenario, revision=args.revision,
                   window=args.window,
                   host=socket.gethostname(), passed=False, cleanup="pending")
    before = host_state.snapshot()
    device = p = None
    try:
        device = devices.create(folder)
        devices.verify(folder, device)
        summary.update(alias=device["alias"], version=device["version"], sha256=device["sha256"])
        pair = Recovery(create_client(device), device, report)
        pair.verify_pair()
        p = pair
        p.window = args.window
        p.attach(args.run, args.revision)
        summary.update(exercise(p, args.direction, args.scenario))
        summary["passed"] = True
    except (Exception, KeyboardInterrupt, SystemExit) as error:
        summary["error"] = str(error)
        if args.log:
            print(CLIStyle.color(str(error), 31), file=sys.stderr)
        if p:
            try:
                p.frame("failure")
                p.journals("failure")
            except Exception as capture:
                summary["capture_error"] = str(capture)
    finally:
        if p:
            try:
                p.logs()
            except Exception as error:
                summary.update(passed=False, log_error=str(error))
        try:
            if device:
                devices.destroy(folder, device)
                summary["cleanup"] = "destroyed"
            else:
                summary["cleanup"] = "inspect full" if folder.exists() else "no active profile"
            summary["host_comparison"] = host_state.compare(before, host_state.snapshot())
            lab.require(set(summary["host_comparison"].values()) == {"unchanged"}, "Host changed")
        except (Exception, KeyboardInterrupt, SystemExit) as error:
            summary.update(passed=False, cleanup_error=str(error))
        summary["frames"] = p.seq if p else 0
        (report / "summary.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n")
    return 0 if summary["passed"] else 1


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    sys.exit(main())
