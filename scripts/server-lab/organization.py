"""Linux amd64 lab only. RUN is an existing private directory under /opt.

    python3 organization.py "$RUN" --binary "$BIN" --revision "$REV" --case baseline

Run one case per invocation. Keep the printed report directory private. The
revision is supplied by the operator. Retain build logs and dirty diff separately.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shlex
import signal
import socket
import struct
import subprocess
import tempfile
import time
import traceback
import unicodedata


CSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
HEADINGS = ("spaces", "agents", "Background")
WIDTH = 36
TAB_ROW = 2  # One-based tmux rows, below the desktop frame in the 145x45 fixture.


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def save(path, data):
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")


def cells(text):
    return sum(2 if unicodedata.east_asian_width(c) in "WF" else 1
               for c in text if not unicodedata.combining(c))


def process(pid):
    proc = Path(f"/proc/{pid}")
    # Field 22, after removing pid and the parenthesized process name.
    start = (proc / "stat").read_text().rsplit(")", 1)[1].split()[19]
    return dict(pid=pid, start=start, cwd=os.readlink(proc / "cwd"),
                tty=os.readlink(proc / "fd/0"))


class Probe:
    def __init__(self, root, binary):
        self.root = root
        self.binary = str(binary)
        self.api = root / "s.sock"
        self.mux = root / "tmux"
        self.server = None
        self.seq = 0
        self.rows = []
        self.identities = {}
        self.home = root / "h"
        self.env = dict(HOME=str(root), HERDR_HOME=str(self.home),
                        HERDR_SOCKET_PATH=str(self.api), SHELL="/bin/bash",
                        LANG="C.UTF-8", TERM="xterm-256color", COLORTERM="truecolor",
                        PATH="/usr/local/bin:/usr/bin:/bin", TMPDIR=str(root))

    def log(self, stage, **fields):
        record = json.dumps(dict(stage=stage, **fields), ensure_ascii=False)
        with (self.root / "events.jsonl").open("a") as stream:
            print(record, file=stream)
        print(record, flush=True)

    def tmux(self, *args):
        result = subprocess.run(["tmux", "-u", "-S", str(self.mux), "-f", "/dev/null", *args],
                                cwd=self.root, env=self.env, capture_output=True,
                                encoding="utf-8", timeout=8)
        require(result.returncode == 0, f"tmux {args[0]}: {result.stderr}")
        return result.stdout

    def request(self, method, **params):
        require(self.server.poll() is None, "fixture server exited")
        with socket.socket(socket.AF_UNIX) as conn:
            conn.settimeout(6)
            conn.connect(str(self.api))
            peer = conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12)
            pid, uid, _ = struct.unpack("3i", peer)
            require((pid, uid) == (self.server.pid, os.getuid()), "unexpected API peer")
            body = dict(id="organization", method=method, params=params)
            conn.sendall(json.dumps(body).encode() + b"\n")
            with conn.makefile("rb") as stream:
                reply = json.loads(stream.readline())
        require(reply.get("id") == body["id"] and "result" in reply,
                f"{method}: {reply.get('error', 'unexpected reply')}")
        return reply["result"]

    def start(self):
        (self.home / "config").mkdir(parents=True)
        (self.home / "config/config.toml").write_text(
            f"onboarding = false\n[ui]\nsidebar_width = {WIDTH}\n")
        with (self.root / "server.log").open("wb") as log:
            self.server = subprocess.Popen([self.binary, "server"], env=self.env, cwd=self.root,
                                           stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                                           start_new_session=True)
        deadline = time.monotonic() + 15
        while True:
            try:
                workspaces = self.request("workspace.list")["workspaces"]
                break
            except (FileNotFoundError, ConnectionRefusedError):
                require(time.monotonic() < deadline, "server startup timeout")
                time.sleep(.1)
        require(not workspaces, "expected empty private server")
        require(os.path.samefile(f"/proc/{self.server.pid}/exe", self.binary), "wrong server binary")
        self.log("started", pid=self.server.pid)

        for name in ("left", "right", "job", "peer"):
            (self.root / name).mkdir()
        dest = self.request("workspace.create", label="Bravo", focus=True,
                            cwd=str(self.root / "right"))
        self.dest = dest["workspace"]["workspace_id"]
        self.request("pane.send_input", pane_id=dest["root_pane"]["pane_id"],
                     keys=["Enter"], text="clear; echo DEST-READY")
        self.src = self.request("workspace.create", label="Alpha", focus=True,
                                cwd=str(self.root / "left"))["workspace"]["workspace_id"]
        tab = self.request("tab.create", workspace_id=self.src, label="Cargo",
                           cwd=str(self.root / "job"), focus=True)
        job = tab["root_pane"]
        self.job = job["terminal_id"]
        self.peer = self.request("pane.split", target_pane_id=job["pane_id"], direction="right",
                                 cwd=str(self.root / "peer"), focus=False)["pane"]["terminal_id"]
        self.request("pane.focus", pane_id=job["pane_id"])
        # A real foreground reader keeps the hook report alive. No command is
        # submitted to this PTY after fixture setup.
        self.request("pane.send_input", pane_id=job["pane_id"], keys=["Enter"],
                     text="clear; echo JOB-READY; sh -c 'echo $$ > reader; exec cat > received'")
        while not (self.root / "job/received").exists():
            require(time.monotonic() < deadline + 10, "job shell failed to start")
            time.sleep(.08)
        self.reader = process(int((self.root / "job/reader").read_text()))
        self.log("foreground", reader=self.reader)
        self.request("pane.report_agent", pane_id=job["pane_id"], source="lab",
                     agent="mock", state="working")
        self.tmux("new-session", "-d", "-s", "ui", "-x", "145", "-y", "45",
                  "exec " + shlex.quote(self.binary))
        self.tmux("set-option", "-t", "ui", "status", "off")
        self.tmux("resize-window", "-t", "ui", "-x", "145", "-y", "45")
        geometry = self.tmux("display-message", "-p", "-t", "ui", "#{pane_width}x#{pane_height}")
        require(geometry.strip() == "145x45", f"unexpected geometry {geometry}")
        self.expect("baseline", lambda: self.normal() and self.has("Empty", "Background")
                    and self.has("Cargo", "tabs")
                    and self.has("JOB-READY", "body"), timeout=20)
        client = int(self.tmux("display-message", "-p", "-t", "ui", "#{pane_pid}"))
        require(os.path.samefile(f"/proc/{client}/exe", self.binary), "wrong client binary")
        self.log("client", pid=client, geometry=geometry.strip())
        before = self.snapshot("before")
        self.identities = self.inspect(before)
        require(len(self.identities) == 4 and
                {p["cwd"] for p in self.identities.values()} ==
                {str(self.root / name) for name in ("left", "right", "job", "peer")},
                "unexpected fixture processes")
        require(self.identities[self.job]["cwd"] == str(self.root / "job"), "wrong job cwd")
        save(self.root / "processes.json", self.identities)

    def snapshot(self, stage):
        state = {key: self.request(method)[key] for key, method in (
            ("workspaces", "workspace.list"), ("tabs", "tab.list"),
            ("panes", "pane.list"), ("agents", "agent.list"), ("terminals", "agent.pool.v1"))}
        save(self.root / (stage + ".json"), state)
        return state

    def inspect(self, state):
        identities = {}
        for pane in state["panes"]:
            info = self.request("pane.process_info", pane_id=pane["pane_id"])["process_info"]
            terminal = pane["terminal_id"]
            require(terminal not in identities, "duplicate terminal binding")
            identities[terminal] = process(info["shell_pid"])
        return identities

    def check(self, stage, moved=()):
        state = self.snapshot(stage)
        current = self.inspect(state)
        save(self.root / (stage + "-processes.json"), current)
        require(current == self.identities and not state["terminals"], "PID/CWD/TTY or pool changed")
        require(process(self.reader["pid"]) == self.reader, "foreground process changed")
        require((self.root / "job/received").read_bytes() == b"", "unexpected job input")
        panes = {p["terminal_id"]: p for p in state["panes"]}
        before = json.loads((self.root / "before.json").read_text())
        for old in before["panes"]:
            tid = old["terminal_id"]
            pane = panes[tid]
            if tid in moved:
                require(pane["workspace_id"] == self.dest, "wrong destination")
            else:
                require(pane["tab_id"] == old["tab_id"] and pane["workspace_id"] == old["workspace_id"],
                        "unrelated terminal moved")
        if moved:
            tabs = [t for t in state["tabs"] if t["workspace_id"] == self.dest]
            require(len(tabs) == 2 and tabs[-1]["focused"] and
                    all(panes[t]["tab_id"] == tabs[-1]["tab_id"] for t in moved),
                    "expected one appended, focused tab")
            if stage != "attached":
                require(tabs[-1]["label"] == "Cargo", "lost custom tab label")
        require(len(state["agents"]) == 1 and state["agents"][0]["terminal_id"] == self.job and
                state["agents"][0]["pane_id"] == panes[self.job]["pane_id"], "agent binding lost")
        self.log(stage, processes=current)
        return state

    def hits(self, pattern, area="screen"):
        matches = []
        for y, row in enumerate(self.rows, 1):
            for match in re.finditer(pattern, row, re.I):
                x = 1 + cells(row[:match.start()])
                if area == "side" and x > WIDTH:
                    continue
                if area == "tabs" and (x <= WIDTH or y != TAB_ROW):
                    continue
                if area == "body" and (x <= WIDTH or y <= TAB_ROW):
                    continue
                if area in HEADINGS:
                    index = HEADINGS.index(area)
                    start = self.hits(HEADINGS[index], "side")
                    end = self.hits(HEADINGS[index + 1], "side") if index < 2 else [(0, 46)]
                    if x > WIDTH or not start or not end or not start[0][1] < y < end[0][1]:
                        continue
                matches.append((x, y))
        return matches

    def has(self, pattern, area="screen"):
        return bool(self.hits(pattern, area))

    def point(self, pattern, area="screen"):
        hits = self.hits(pattern, area)
        require(len(hits) == 1, f"{area} expected one {pattern!r}, found {hits}")
        return hits[0]

    def heading(self, title, count, arrow="▾"):
        return self.has(rf"{arrow} {count} +{title}\b", "side")

    def normal(self):
        return (self.heading("spaces", 2) and self.heading("agents", 1)
                and self.heading("Background", 0) and self.has("Alpha", "spaces")
                and self.has("Bravo", "spaces") and self.has(r"Alpha +· +Cargo", "agents")
                and self.has("mock", "agents"))

    def expect(self, stage, condition=lambda: True, timeout=6):
        deadline = time.monotonic() + timeout
        while True:
            raw = self.tmux("capture-pane", "-ep", "-t", "ui")
            text = CSI.sub("", raw)
            self.rows = text.splitlines()
            passed = condition()
            if passed or time.monotonic() >= deadline:
                self.seq += 1
                stem = f"{self.seq:02}-{stage}"
                (self.root / (stem + ".txt")).write_text(text)
                (self.root / (stem + ".ansi")).write_text(raw)
                self.log(stage, frame=stem + ".txt", matched=passed)
                require(passed, f"{stem}: UI condition timed out")
                return
            time.sleep(.1)

    def send(self, literal):
        self.tmux("send-keys", "-t", "ui", "-l", literal)

    def click(self, point, button=0, times=1):
        x, y = point
        self.log("click", point=point, button=button, times=times)
        self.send(f"\033[<{button};{x};{y}M\033[<{button};{x};{y}m" * times)

    def drag(self, start, end, *, alt=False):
        x, y = start
        u, v = end
        # SGR left button is 0, Alt adds 8 and motion adds 32.
        button = 8 if alt else 0
        self.log("drag", start=start, end=end, alt=alt)
        self.send(f"\033[<{button};{x};{y}M\033[<{button + 32};{u};{v}M")
        time.sleep(.15)
        self.expect("dragging")
        self.send(f"\033[<{button};{u};{v}m")

    def menu(self, point, action):
        self.click(point, button=2)
        self.expect("context", lambda: self.has(action))
        self.click(self.point(action))

    def close(self):
        try:
            if self.mux.is_socket():
                self.tmux("kill-server")
        finally:
            if self.server is not None:
                if self.server.poll() is None:
                    try:
                        if self.api.is_socket():
                            self.request("server.stop")
                        else:
                            self.server.terminate()
                    finally:
                        self.server.wait(timeout=12)
                require(self.server.returncode == 0, "fixture server failed")
                deadline = time.monotonic() + 5
                for ident in self.identities.values():
                    while Path(f"/proc/{ident['pid']}").exists():
                        require(time.monotonic() < deadline, "fixture process still present")
                        time.sleep(.1)


def fold(p):
    for title, count, marker in zip(HEADINGS, (2, 1, 0), ("Alpha", "mock", "Empty")):
        p.expect("open-" + title, lambda: p.has(marker, title))
        p.click(p.point(title, "side"))
        p.expect("fold-" + title, lambda: p.heading(title, count, "▸")
                 and not p.has(marker, title) and p.has("JOB-READY", "body"))
        p.click(p.point(title, "side"))
        p.expect("reopen-" + title, lambda: p.normal() and p.has(marker, title))


def divider(p):
    def positions():
        return [y for x, y in p.hits("━{8,}", "side")]

    initial = positions()
    require(len(initial) == 2, f"expected two separators, got {initial}")
    for index, y in enumerate(initial):
        p.drag((14, y), (14, y - 3))
        p.expect(f"resize-{index}", lambda: len(positions()) == 2
                 and positions()[index] < y and positions()[1-index] == initial[1-index])
        p.click((14, positions()[index]), times=2)
        p.expect(f"reset-{index}", lambda: positions() == initial and p.normal())


def hide(p, section, drag=False):
    workspace = section == "spaces"
    label = "Alpha" if workspace else "mock"
    if drag:
        p.drag(p.point(label, section), p.point("Hidden 0", section))
    else:
        p.menu(p.point(label, section), r"\bHide\b")
    p.expect("hidden", lambda: p.has("▸ Hidden 1 ●", section)
             and not p.has(label, section) and not p.has("mock", "agents")
             and p.heading("agents", 0) and p.heading("spaces", 1 if workspace else 2)
             and p.has("DEST-READY" if workspace else "JOB-READY", "body")
             and p.has("JOB-READY", "body") != workspace)
    p.check("while-hidden")
    p.click(p.point("Hidden 1", section))
    p.expect("reveal", lambda: p.has("▾ Hidden 1", section) and p.has(label, section))
    if drag:
        p.drag(p.point(label, section), p.point(section, "side"))
    else:
        p.menu(p.point(label, section), r"\bUnhide\b(?! all)")
    p.expect("restored", p.normal)


def menus(p):
    for name, position, labels in (
        ("workspace", p.point("Bravo", "spaces"),
         ("Rename", "Close", r"\bHide\b", r"Background pool\.\.\.")),
        ("tab", p.point("Cargo", "tabs"),
         ("New tab", "Rename", "Close", r"Move tab to workspace\.\.\.")),
        ("pane", (50, 10),
         ("Split right", "Split down", "Move to background", r"Move to workspace\.\.\.")),
        ("agent", p.point("mock", "agents"),
         (r"\bHide\b", "Move to background", r"Move to workspace\.\.\.")),
    ):
        p.click(position, button=2)
        p.expect(name + "-menu", lambda: all(p.has(label) for label in labels))
        p.tmux("send-keys", "-t", "ui", "Escape")
        p.expect(name + "-dismiss", lambda: not p.has(labels[0]) and p.normal()
                 and p.has("JOB-READY", "body"))


def move(p, tab):
    point = p.point("Cargo", "tabs") if tab else p.point("mock", "agents")
    p.drag(point, p.point("Alpha", "spaces"))
    time.sleep(.25)
    p.expect("same-space", lambda: p.normal() and p.has("JOB-READY", "body"))
    p.check("cancelled")
    p.drag(point, p.point("Bravo", "spaces"))
    p.expect("destination", lambda: p.has("Bravo +· +Cargo", "agents")
             and not p.has("Alpha +· +Cargo", "agents") and p.has("Cargo", "tabs")
             and p.has("JOB-READY", "body"))
    p.check("relocated", (p.job, p.peer) if tab else (p.job,))


def move_pane(p):
    before = json.loads((p.root / "before.json").read_text())
    panes = {row["terminal_id"]: row for row in before["panes"]}
    peer, job = panes[p.peer], panes[p.job]
    require(peer["workspace_id"] == p.src and peer["tab_id"] == job["tab_id"]
            and job["focused"] and not peer["focused"] and not peer.get("agent"),
            "expected an unfocused ordinary shell beside the focused agent")
    marker = f"PEER-{p.identities[p.peer]['pid']}"
    p.request("pane.send_input", pane_id=peer["pane_id"], keys=["Enter"],
              text="clear; echo PEER-$$")
    p.expect("split-ready", lambda: p.has(marker, "body") and p.has("JOB-READY", "body"))
    x, y = p.point(marker, "body")
    require(x > p.point("JOB-READY", "body")[0], "expected peer in right split")
    p.drag((x + 2, y), p.point("Bravo", "spaces"), alt=True)
    p.expect("pane-destination", lambda: p.normal() and p.has("Cargo", "tabs")
             and p.has(marker, "body") and not p.has("JOB-READY", "body")
             and not p.has("DEST-READY", "body"))
    after = p.check("pane-relocated", (p.peer,))
    focused = [row for row in after["panes"] if row["focused"]]
    require(len(focused) == 1 and focused[0]["terminal_id"] == p.peer
            and focused[0]["pane_id"] != peer["pane_id"] and not focused[0].get("agent"),
            "expected only the relocated shell to have focus under its new pane ID")
    require([w["workspace_id"] for w in after["workspaces"] if w["focused"]] == [p.dest],
            "Bravo did not receive workspace focus")


def background(p, drag):
    short = p.job.removeprefix("term_")[:8]
    p.menu((50, 10), "Move to background")
    p.expect("pooled", lambda: p.heading("Background", 1)
             and p.has(short + " +mock", "Background")
             and p.has("working · Alpha · Cargo", "Background") and p.heading("agents", 0)
             and not p.has("JOB-READY", "body"))
    state = p.snapshot("pooled")
    require([t["terminal_id"] for t in state["terminals"]] == [p.job]
            and all(t["terminal_id"] != p.job for t in state["panes"]),
            "wrong pooled terminal or duplicate attachment")
    require(process(p.identities[p.job]["pid"]) == p.identities[p.job], "pooled job changed")
    if drag:
        p.drag(p.point(short, "Background"), p.point("Bravo", "spaces"))
    else:
        p.click(p.point("Bravo", "spaces"))
        p.expect("select-target", lambda: p.has("DEST-READY", "body") and p.has(short, "Background"))
        p.click(p.point(short, "Background"), button=2)
        attach = rf"Attach here · {re.escape(p.dest)}\b"
        p.expect("pool-menu", lambda: p.has(attach) and p.has(r"Terminate\.\.\.")
                 and p.has(r"Attach to workspace\.\.\.") and p.has("Copy full terminal ID"))
        p.click(p.point(attach))
    p.expect("reattached", lambda: p.heading("Background", 0) and p.has("mock", "agents")
             and p.has("Bravo", "agents") and p.has("JOB-READY", "body"))
    p.check("attached", (p.job,))


CASES = {
    "baseline": lambda p: None,
    "fold": fold,
    "divider": divider,
    "hide-space": lambda p: hide(p, "spaces"),
    "hide-agent": lambda p: hide(p, "agents"),
    "hide-space-drag": lambda p: hide(p, "spaces", True),
    "hide-agent-drag": lambda p: hide(p, "agents", True),
    "menus": menus,
    "tab": lambda p: move(p, True),
    "agent": lambda p: move(p, False),
    "pane": move_pane,
    "background": lambda p: background(p, False),
    "background-drag": lambda p: background(p, True),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--case", choices=CASES, required=True)
    args = parser.parse_args()
    run = args.run
    require(platform.system() == "Linux" and platform.machine() == "x86_64", "Linux amd64 only")
    require(run.resolve() == run and Path("/opt") in run.parents and run.is_dir()
            and run.stat().st_uid == os.getuid() and not run.stat().st_mode & 0o077,
            "need own private canonical RUN under /opt")
    binary = (args.binary or run / "herdr").resolve(strict=True)
    require(binary.is_file() and os.access(binary, os.X_OK), "need executable binary")
    os.umask(0o077)
    root = Path(tempfile.mkdtemp(prefix="org-", dir=run))
    print(root, flush=True)
    p = Probe(root, binary)
    summary = dict(host=platform.node(), case=args.case, revision=args.revision,
                   binary=str(binary), passed=False, cleanup="pending")
    try:
        require(len(bytes(root / "s-client.sock")) < 108, "use a shorter RUN for Unix sockets")
        digest = hashlib.sha256()
        with binary.open("rb") as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(block)
        summary["sha256"] = digest.hexdigest()
        summary["version"] = subprocess.check_output(
            [str(binary), "--version"], env=p.env, cwd=root, text=True, timeout=8).strip()
        p.log("build", **summary)
        p.start()
        CASES[args.case](p)
        if args.case not in ("tab", "agent", "pane", "background", "background-drag"):
            p.check("after")
        summary["passed"] = True
    except (Exception, KeyboardInterrupt) as error:
        summary["error"] = str(error)
        (root / "failure.log").write_text(traceback.format_exc())
        for capture in (lambda: p.expect("failure"), lambda: p.snapshot("failure")):
            try:
                capture()
            except Exception as exc:
                p.log("capture-error", reason=str(exc))
    finally:
        try:
            p.close()
            summary["cleanup"] = "stopped"
        except (Exception, KeyboardInterrupt) as exc:
            summary.update(passed=False, cleanup="failed", cleanup_error=str(exc))
        summary["frames"] = p.seq
        save(root / "summary.json", summary)
        print(json.dumps(summary), flush=True)
    return 0 if summary["passed"] else 1


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    raise SystemExit(main())
