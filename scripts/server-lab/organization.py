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
HEADINGS = ("spaces", "agents", "background")
HINT = r"Release to (?:hide|background)"
WIDTH = 36
DIVIDER_ROW = 24  # Default split of the 45-row fixture, independent of +.
TAB_ROW = 2  # One-based tmux rows, below the desktop frame in the 145x45 fixture.


def title(name, count=None):
    if name == "background":
        return r"(?-i:(?<!Release to )\bbackground\b(?! pool))"
    if name == "hidden":
        count = count if count is not None else r"\d+"
    suffix = "" if count is None else rf" \({count}\)"
    return rf"(?-i:(?<!Release to )\b{name}\b{suffix})"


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
        self.right = WIDTH
        self.rows = []
        self.ansi = []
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
        self.expect("baseline", lambda: self.normal() and not self.has(r"▾|▸|⇩|⇅|↻", "side")
                    and self.has("Cargo", "tabs")
                    and self.has("JOB-READY", "body"), timeout=20)
        center, _ = self.point(r"\+", "spaces")
        rule_x, rule_y = self.point("─{8,}", "spaces")
        require(rule_y == DIVIDER_ROW, f"unexpected divider row {rule_y}")
        self.left = rule_x - 1
        self.right = self.left + len(re.match("─+", self.rows[rule_y - 1][self.left:])[0])
        require(self.add_after(2), "expected + immediately after both workspaces")
        for name in HEADINGS[:2]:
            x, y = self.point(title(name), "side")
            require(self.line(y) == name, f"unexpected resting {name} controls")
            midpoint = x + (len(name) - 1) / 2
            require(abs(midpoint - center) <= 1, f"{name} heading is off center")
            expected = 2 if name == "spaces" else rule_y + 1
            require(y == expected, f"{name} on row {y}, expected {expected}")
            require(not self.line(y + 1), f"missing blank row below {name}")
        require(not self.has(r"\bbackground\b", "side"), "empty pool has a resting heading")
        client = int(self.tmux("display-message", "-p", "-t", "ui", "#{pane_pid}"))
        require(os.path.samefile(f"/proc/{client}/exe", self.binary), "wrong client binary")
        self.log("client", pid=client, geometry=geometry.strip())
        before = self.snapshot("before")
        self.identities = self.inspect(before)
        require(not before["terminals"] and len(self.identities) == 4 and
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
                if area == "side" and x > self.right:
                    continue
                if area == "tabs" and (x <= self.right or y != TAB_ROW):
                    continue
                if area == "body" and (x <= self.right or y <= TAB_ROW):
                    continue
                if area in HEADINGS:
                    index = HEADINGS.index(area)
                    start = self.hits(title(area), "side")
                    end = self.hits(title(HEADINGS[index + 1]), "side") if index < 2 else []
                    if not end and index > 0:
                        end = [(0, len(self.rows) + 1)]
                    if x > self.right or not start or not end or not start[0][1] < y < end[0][1]:
                        continue
                matches.append((x, y))
        return matches

    def has(self, pattern, area="screen"):
        return bool(self.hits(pattern, area))

    def point(self, pattern, area="screen"):
        hits = self.hits(pattern, area)
        require(len(hits) == 1, f"{area} expected one {pattern!r}, found {hits}")
        return hits[0]

    def line(self, y):
        # The fixture's sidebar uses single-cell glyphs. Exclude the activity rail.
        return self.rows[y - 1][self.left:self.right].strip()

    def saved_drawers(self, spaces, agents):
        paths = list((self.home / "state/client-shell").glob("local-*.json"))
        if len(paths) != 1:
            return False
        sections = json.loads(paths[0].read_text()).get("sections", {})
        return sections.get("expanded_hidden") == [spaces, agents]

    def add_after(self, visible, *, compact=False):
        # The two plain directories in this fixture each occupy one row.
        # Ignore names repeated inside Hidden, drag cues and the Agent list.
        first = 3 if compact else 4
        buttons = self.hits(r"\+", "side" if compact else "spaces")
        if len(buttons) != 1:
            return False
        x, y = buttons[0]
        return (y == first + visible and abs(x - (self.left + self.right + 1) / 2) <= 1
                and all(re.search(r"\b(Alpha|Bravo)\b", self.line(i)) for i in range(first, y)))

    def divider_at(self, y):
        headings = self.hits(title("agents"), "side")
        return (len(headings) == 1 and headings[0][1] == y + 1
                and self.line(y) in ("─" * (self.right - self.left), "━" * (self.right - self.left)))

    def heading(self, name, count, folded=False, hovered=False):
        hits = self.hits(title(name), "side")
        if name == "background" and not count:
            return not hits and not self.has(r"Drag an agent here|↻", "side")
        if len(hits) != 1:
            return False
        row = self.rows[hits[0][1] - 1][:self.right]
        if name != "background":
            if re.search("[▸▾]", row):
                return False
            if not hovered and not re.search(r"\d", row):
                return True
            return (re.search(rf"\b{name} \({count}\)", row) is not None
                    and re.findall(r"\d+", row) == [str(count)])
        return ruled_pool(self, count, folded) is not None

    def normal(self):
        return (self.heading("spaces", 2) and self.heading("agents", 1)
                and self.heading("background", 0) and self.has("Alpha", "spaces")
                and self.has("Bravo", "spaces") and self.has(r"Alpha +· +Cargo", "agents")
                and self.has("mock", "agents") and not self.has(title("hidden"), "side")
                and not self.has(HINT, "side") and not self.has(r"\bEmpty\b", "side"))

    def expect(self, stage, condition=lambda: True, timeout=6, *, settle=False):
        stable = None
        deadline = time.monotonic() + timeout
        while True:
            raw = self.tmux("capture-pane", "-ep", "-t", "ui")
            text = CSI.sub("", raw)
            self.rows = text.splitlines()
            self.ansi = raw.splitlines()
            passed = condition()
            if settle:
                # Require the final condition and unchanged sidebar geometry across
                # the transition. Ignore unrelated PTY output and animated colors.
                view = self.hits(r"[╭╮╰╯│▸▾↻+]", "side")
                now = time.monotonic()
                if not passed:
                    stable = None
                elif stable is None or stable[0] != view:
                    stable = (view, now)
                passed = stable is not None and now - stable[1] >= .2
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
        self.expect("dragging", settle=True)
        self.send(f"\033[<{button};{u};{v}m")

    def motion(self, point, held=False):
        x, y = point
        self.send(f"\033[<{32 if held else 35};{x};{y}M")

    def release(self, point):
        x, y = point
        self.log("release", point=point)
        self.send(f"\033[<0;{x};{y}m")

    def target(self, section, action, *, existing=None):
        label = "Alpha" if section == "spaces" else "mock"
        start = self.point(label, section)
        dest = self.point("Bravo", "spaces") if existing is None else None
        outside = self.point("JOB-READY", "body")
        prompt = rf"(?-i:Release to {action}\b)"
        x, y = start
        self.log("press", point=start, action=action)
        self.send(f"\033[<0;{x};{y}M")
        self.expect("pressed", existing or self.normal, settle=True)
        self.motion(outside, held=True)

        def zones():
            if not self.add_after(1 if existing else 2):
                return False
            names = self.hits(rf"↓ +{label}\b", "side")
            actions = ["hide"] if section == "spaces" else ["hide", "background"]
            if len(self.hits(HINT, "side")) != len(actions):
                return False
            for verb in actions:
                cue = self.hits(rf"(?-i:Release to {verb}\b)", "side")
                if len(cue) != 1 or not drag_frame(self, cue[0][1], verb, names):
                    return False
            if dest is not None and self.hits("Bravo", "spaces") != [dest]:
                return False
            return start in self.hits(label, "side")

        self.expect("drag-outside", zones)
        point = self.point(prompt, "side")
        idle = self.cue_style(point)
        others = {pos: self.cue_style(pos) for pos in self.hits(HINT, "side") if pos != point}
        self.motion(point, held=True)
        self.expect("release-" + action, lambda: zones() and self.hits(prompt, "side") == [point]
                    and self.cue_style(point) != idle
                    and all(self.cue_style(pos) == style for pos, style in others.items()))
        return point, outside, idle

    def cue_style(self, point):
        # Only compare SGR runs through this sidebar cell. The outer frame may
        # use the same glyph and the pane to the right repaints independently.
        x, y = point
        row = self.ansi[y - 1]
        runs = []
        offset = 0
        for match in CSI.finditer(row):
            if match.start() - offset >= x:
                break
            runs.append(match[0])
            offset += len(match[0])
        return runs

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


def controls(p, narrow=False):
    resting = p.point(title("agents"), "side")
    _, y = resting
    order = r"(?:grouped|priority|grp|pri)" if narrow else r"(?:grouped|priority)"
    p.motion(resting)

    def visible():
        row = p.line(y)
        suffix = rf" +{order}"
        if narrow:
            suffix = rf"(?:{suffix})?"
        return (p.heading("agents", 1, hovered=True)
                and not re.search(r"[▸▾⇩⇅]", row)
                and re.search(rf"\bagents \(1\){suffix}$", row) is not None)

    p.expect("agent-controls", visible)
    if narrow and p.line(y).endswith("(1)"):
        return None, None
    return p.point(rf"\b{order}\b", "side"), p.line(y).split()[-1]


def sort_roundtrip(p, away, narrow=False):
    point, initial = controls(p, narrow)
    if point is None:
        p.motion(away)
        p.expect("leave-count", lambda: not p.has(r"agents \(1\)", "side"))
        return
    for changed in (True, False):
        p.click(point)
        p.motion(away)
        p.expect("order-dismiss", lambda: not p.has(r"\b(grouped|priority|grp|pri)\b|⇩|⇅", "side")
                 and p.has("mock", "side"))
        point, current = controls(p, narrow)
        require((current.startswith("p") != initial.startswith("p")) == changed,
                f"unexpected sort transition {initial} to {current}")
    p.motion(away)
    p.expect("leave-controls", lambda: not p.has(r"\b(grouped|priority|grp|pri)\b|⇩|⇅", "side"))


def open_pool(p, away):
    p.menu(p.point(title("agents"), "side"), r"(?-i:Background pool\.\.\.)")
    p.motion(away)


def fold(p):
    away = p.point("JOB-READY", "body")
    for name, count, marker in (("spaces", 2, "Alpha"), ("agents", 1, "mock")):
        resting = p.point(title(name), "side")
        entry = p.point(marker, name)
        p.motion(resting)
        p.expect("hover-" + name, lambda: p.point(title(name), "side")[1] == resting[1]
                 and p.heading(name, count, hovered=True))
        p.click(p.point(title(name), "side"))
        p.motion(away)
        p.expect("still-open-" + name, lambda: p.normal() and p.add_after(2)
                 and p.hits(marker, name) == [entry] and p.has("JOB-READY", "body")
                 and p.line(resting[1]) == name)
    sort_roundtrip(p, away)
    background(p, False, exercise="fold")


def divider(p, empty=False):
    def positions():
        # The lower handle shares its row with the title. Grab the trailing rule.
        top = p.hits("[━─]{8,}", "spaces")
        lower = p.hits(title("background"), "side")
        if len(top) != 1 or len(lower) != 1 or not p.add_after(2):
            return []
        _, y = lower[0]
        header = ruled_pool(p, 0 if empty else 1)
        if header is None:
            return []
        # Use the middle of the actual rule, clear of the count and refresh.
        start, end = header.span("handle")
        return [(top[0][0] + 5, top[0][1]), (p.left + 1 + (start + end) // 2, y)]

    initial = positions()
    require(len(initial) == 2 and p.divider_at(DIVIDER_ROW), f"unexpected separators {initial}")
    for index, (x, y) in enumerate(initial):
        if empty and index == 0:
            continue
        if index == 0:
            idle = p.cue_style((x, y))
            p.motion((x, y))
            p.expect("hover-divider", lambda: positions() == initial
                     and p.cue_style((x, y)) != idle)
        p.drag((x, y), (x, y - 3))
        p.motion(p.point("Alpha", "spaces"))
        p.expect(f"resize-{index}", lambda: len(positions()) == 2
                 and positions()[index][1] < y and positions()[1-index] == initial[1-index]
                 and (empty_pool(p) if empty else p.has("mock", "background")))
        time.sleep(.4)  # Keep the drag press out of the reset double-click.
        p.click(positions()[index], times=2)
        p.motion(p.point("Alpha", "spaces"))
        p.expect(f"reset-{index}", lambda: positions() == initial
                 and (empty_pool(p) if empty else p.has("mock", "background")))


def framed(p, top, bottom):
    # Compare the untrimmed rows. Both outer gutters must stay clear.
    width = p.right - p.left - 2
    if not 1 <= top <= bottom <= len(p.rows):
        return False
    rows = [row[p.left:p.right] for row in p.rows[top - 1:bottom]]
    if not re.fullmatch(rf" ╭.{{{width - 2}}}╮ ", rows[0]):
        return False
    return top == bottom or (
        bottom >= top + 2 and rows[-1] == " ╰" + "─" * (width - 2) + "╯ "
        and all(re.fullmatch(rf" │.{{{width - 2}}}│ ", row) for row in rows[1:-1]))


def drag_frame(p, y, action, names):
    top = next((i for i in range(y, 0, -1) if p.line(i).startswith("╭")), None)
    bottom = next((i for i in range(y + 1, len(p.rows) + 1) if p.line(i).startswith("╰")), None)
    label = "hidden" if action == "hide" else "background"
    return (top is not None and bottom is not None and top < y < bottom
            and (bottom == top + 2 or (y + 1 < bottom and any(row == y + 1 for _, row in names)))
            and re.fullmatch(rf"╭─ {label} ─+╮", p.line(top)) is not None
            and framed(p, top, bottom))


def drawer(p, section, count, height=0, *, split=DIVIDER_ROW):
    headers = p.hits(title("hidden", count), section)
    visible = 2 - count if section == "spaces" else 2
    if len(headers) != 1 or not p.add_after(visible) or not p.divider_at(split):
        return False
    _, y = headers[0]
    bottom = y + height + 1 if height else y
    boundary = split if section == "spaces" else len(p.rows)
    arrow = "▾" if height else "▸"
    gap = boundary - bottom - 1
    return (gap == 1 and not p.line(bottom + 1)
            and framed(p, y, bottom)
            and re.fullmatch(rf"╭─ {arrow} hidden \({count}\)(?: ●)?(?: \?)? ─+╮", p.line(y))
            is not None)


def hover_frame(p, point, bottom, label, visible, away):
    # Sample the leading edge on every row, including the lower corners.
    def styles():
        return [p.cue_style(point)] + [
            p.cue_style((p.left + 2, y))
            for y in range(point[1], bottom + 1)
        ]

    p.motion(away)
    p.expect("idle-" + label, visible, settle=True)
    idle = styles()
    p.motion(point)
    p.expect("hover-" + label, lambda: visible() and all(a != b for a, b in zip(idle, styles())))
    p.motion(away)
    p.expect("leave-" + label, lambda: visible() and styles() == idle)


def reveal(p, section, label):
    hidden = title("hidden", 1)
    folded_x, folded_y = p.point(hidden, section)
    p.click((folded_x, folded_y))

    def expanded():
        height = 1 if section == "spaces" else 2
        if not drawer(p, section, 1, height):
            return False
        y = p.point(hidden, section)[1]
        rows = p.hits(label, section)
        return (len(rows) == 1 and y < rows[0][1] <= y + height
                and (section == "spaces" or p.has(r"Alpha +· +Cargo", section))
                and not p.has(r"\bLocal\b", section))

    p.expect("reveal", lambda: expanded() and p.saved_drawers(section == "spaces", section == "agents"),
             settle=True)
    point = p.point(hidden, section)
    require(point[0] == folded_x and point[1] < folded_y, "hidden heading shifted")
    hover_frame(p, point, folded_y, "hidden", expanded, (60, 4))


def hide(p, section, drag=False, double=False):
    workspace = section == "spaces"
    hidden = title("hidden", 1)
    label = "Alpha" if workspace else "mock"
    if double and not workspace:
        p.click(p.point("Bravo", "spaces"))
        p.expect("other-space", lambda: p.has("DEST-READY", "body"))
    if drag:
        target, _, _ = p.target(section, "hide")
        p.release(target)
    else:
        p.menu(p.point(label, section), r"\bHide\b")
    away = workspace or double
    p.expect("hidden", lambda: drawer(p, section, 1) and "●" in p.line(p.point(hidden, section)[1])
             and not p.has(label, section) and not p.has("mock", "agents")
             and p.heading("agents", 1) and p.heading("spaces", 2)
             and p.has("DEST-READY" if away else "JOB-READY", "body")
             and p.has("JOB-READY", "body") != away and not p.has(HINT, "side"))
    p.check("while-hidden")
    heading = p.point(title(section), "side")
    p.motion(heading)
    p.expect("hover-with-hidden", lambda: p.hits(title(section), "side") == [heading]
             and drawer(p, section, 1)
             and p.heading(section, 2 if workspace else 1, hovered=True))
    reveal(p, section, label)
    if drag:
        p.drag(p.point(label, section), p.point(title(section), "side"))
    elif double:
        p.click(p.point(label, section))
        time.sleep(.45)  # Separate the single click from the intentional double-click.
        p.expect("single-click", lambda: p.has(hidden, section) and p.has("DEST-READY", "body"))
        p.click(p.point(label, section), times=2)
    else:
        p.menu(p.point(label, section), r"\bUnhide\b(?! all)")
    p.expect("restored", lambda: p.normal() and p.add_after(2)
             and (not double or p.has("JOB-READY", "body")))
    if double:
        state = p.snapshot("restored-focus")
        require([row["terminal_id"] for row in state["panes"] if row["focused"]] == [p.job],
                "double-click did not focus the original terminal")


def hide_second(p):
    hidden = title("hidden", 1)
    p.menu(p.point("Bravo", "spaces"), r"\bHide\b")

    def first_only():
        return (p.heading("spaces", 2) and drawer(p, "spaces", 1)
                and not p.has("Bravo", "spaces") and p.has("Alpha", "spaces")
                and p.has("mock", "agents") and p.has("JOB-READY", "body")
                and not p.has(HINT, "side"))

    p.expect("first-hidden", first_only)
    point, _, _ = p.target("spaces", "hide", existing=first_only)
    p.tmux("send-keys", "-t", "ui", "Escape")
    p.expect("cancel-second", first_only, settle=True)
    p.release(point)
    p.check("cancel-second")
    p.expect("first-retained", first_only, settle=True)
    reveal(p, "spaces", "Bravo")
    p.click(p.point(hidden, "spaces"))
    p.expect("refold-hidden", lambda: first_only() and p.saved_drawers(False, False), settle=True)
    reveal(p, "spaces", "Bravo")

    def positions(count, *labels):
        header = p.hits(title("hidden", count), "spaces")
        if len(header) != 1 or p.has(HINT, "side") or not p.heading("spaces", 2):
            return False
        hidden_rows = set()
        for name in ("Alpha", "Bravo"):
            rows = p.hits(name, "spaces")
            if len(rows) != 1 or (rows[0][1] > header[0][1]) != (name in labels):
                return False
            if name in labels:
                hidden_rows.add(rows[0][1])
        return (drawer(p, "spaces", count, count)
                and hidden_rows == set(range(header[0][1] + 1, header[0][1] + count + 1)))

    header_y = p.point(hidden, "spaces")[1]
    first_y = p.point("Bravo", "spaces")[1]
    point, _, _ = p.target("spaces", "hide", existing=lambda: positions(1, "Bravo"))
    require(header_y <= point[1] <= first_y + 1 and not p.has("Bravo", "spaces"),
            "drop cue did not cover the expanded hidden list")
    p.release(point)
    p.expect("both-hidden", lambda: positions(2, "Alpha", "Bravo")
             and p.heading("agents", 1) and not p.has("mock", "agents"))
    p.check("both-hidden")
    # The empty main list keeps + on row 4 even with only one restore row.
    x = p.left + 3
    p.drag((x, DIVIDER_ROW), (x, 9))

    def one_visible():
        entries = p.hits("Alpha|Bravo", "spaces")
        return (drawer(p, "spaces", 2, 1, split=9) and len(entries) == 1
                and entries[0][1] == p.point(title("hidden", 2), "spaces")[1] + 1)

    p.expect("scroll-window", one_visible, settle=True)
    row = p.point("Alpha|Bravo", "spaces")[1]
    first = p.line(row)
    for button, stage in ((65, "down"), (64, "up")):
        p.send(f"\033[<{button};{x + 4};{row}M")
        p.expect("scroll-" + stage, lambda: one_visible()
                 and p.point("Alpha|Bravo", "spaces")[1] == row
                 and (p.line(row) == first) == (button == 64))
    p.click((x, 9), times=2)
    p.expect("scroll-reset", lambda: positions(2, "Alpha", "Bravo"))
    p.drag(p.point("Alpha", "spaces"), p.point(title("spaces"), "side"))
    p.expect("second-restored", lambda: positions(1, "Bravo") and p.has("mock", "agents"))
    p.menu(p.point("Bravo", "spaces"), r"\bUnhide\b(?! all)")
    p.expect("both-restored", lambda: p.normal() and p.add_after(2) and p.has("JOB-READY", "body"))


def cancel(p):
    for section, action in (("spaces", "hide"), ("agents", "hide"), ("agents", "background")):
        point, outside, idle = p.target(section, action)
        if section == "agents" and action == "hide":
            p.motion(outside, held=True)
            p.expect("left-target", lambda: p.hits("(?-i:Release to hide)", "side") == [point]
                     and p.cue_style(point) == idle)
            p.release(outside)
        else:
            p.tmux("send-keys", "-t", "ui", "Escape")
            p.expect("escaped", p.normal)
            p.release(point)
        stage = f"cancel-{section}-{action}"
        p.expect(stage, lambda: p.normal() and p.add_after(2) and p.has("JOB-READY", "body"),
                 settle=True)
        p.check(stage)


def compact(p):
    # Shrink the sidebar itself. Resizing only the terminal keeps the saved width.
    x, y = p.right + 1, DIVIDER_ROW - 3
    p.drag((x, y), (19, y))
    p.right = 18
    p.tmux("resize-window", "-t", "ui", "-x", "80", "-y", "45")
    p.expect("narrow", lambda: p.divider_at(DIVIDER_ROW) and p.add_after(2)
             and p.rows[DIVIDER_ROW - 1][18:19] != "─" and p.has("mock", "agents"))
    sort_roundtrip(p, (60, 4), narrow=True)
    open_pool(p, (60, 4))
    p.expect("narrow-empty", lambda: empty_pool(p, narrow=True) and p.add_after(2), settle=True)
    p.click(p.point(title("bg"), "side"))
    p.motion((60, 4))
    p.expect("narrow-closed", lambda: p.heading("background", 0)
             and not p.has(title("bg"), "side") and not p.has("Drag an", "side"),
             settle=True)
    p.drag((19, y), (x, y))
    p.right = x - 1
    p.tmux("resize-window", "-t", "ui", "-x", "145", "-y", "45")
    p.expect("wide", lambda: p.normal() and p.add_after(2) and p.divider_at(DIVIDER_ROW))

    def visible():
        return (len(p.rows) == 9 and re.fullmatch(r"spaces +agents", p.line(2))
                and p.add_after(2, compact=True) and p.has("Alpha", "side") and p.has("Bravo", "side")
                and p.has("mock", "side") and not p.has(r"\bbackground\b", "side"))

    p.tmux("resize-window", "-t", "ui", "-x", "145", "-y", "9")
    p.expect("compact-both", visible)
    for name in ("agents", "spaces"):
        p.click(p.point(title(name), "side"))
        p.motion((60, 4))
        p.expect("compact-open-" + name, visible)
    sort_roundtrip(p, (60, 4), narrow=True)
    open_pool(p, (60, 4))
    p.expect("compact-empty", lambda: empty_pool(p) and p.has("mock", "side")
             and p.add_after(1, compact=True), settle=True)
    p.click(p.point(title("background"), "side"))
    p.motion((60, 4))
    p.expect("compact-closed", visible, settle=True)
    p.tmux("resize-window", "-t", "ui", "-x", "145", "-y", "45")
    p.expect("full-size", lambda: len(p.rows) == 45 and p.normal() and p.add_after(2)
             and p.divider_at(DIVIDER_ROW) and p.has("JOB-READY", "body"))


def menus(p):
    for name, position, labels in (
        ("agents-heading", p.point(title("agents"), "side"), (r"Background pool\.\.\.",)),
        ("workspace", p.point("Bravo", "spaces"),
         ("Rename", "Close", r"\bHide\b", r"Background pool\.\.\.")),
        ("tab", p.point("Cargo", "tabs"),
         ("New tab", "Rename", "Close", r"Move tab to workspace\.\.\.")),
        ("pane", p.point("JOB-READY", "body"),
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
    p.expect("same-space", lambda: p.normal() and p.has("JOB-READY", "body"), settle=True)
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


def ruled_pool(p, count, folded=False):
    headings = p.hits(title("background"), "side")
    if len(headings) != 1:
        return None
    _, y = headings[0]
    bottom = len(p.rows) - 1
    if folded != (y == bottom) or not framed(p, y, bottom):
        return None
    arrow = "▸" if folded else "▾"
    label = rf"background \({count}\)" if count else "background"
    return re.fullmatch(rf" ╭─ {arrow} {label} (?P<handle>─+)↻╮ ",
                        p.rows[y - 1][p.left:p.right])


def empty_pool(p, narrow=False):
    headings = p.hits(title("bg" if narrow else "background"), "side")
    if len(headings) != 1:
        return False
    _, y = headings[0]
    if narrow:
        # The 13-column sidebar leaves nine cells between the frame sides.
        bottom = len(p.rows) - 1
        return (bottom >= y + 4 and framed(p, y, bottom)
                and p.line(y) == "╭─ ▾ bg ─↻╮"
                and [p.line(i)[1:-1].strip() for i in range(y + 1, y + 4)]
                == ["Drag an", "agent", "here"])
    hint = "Drag an agent here"
    if len(p.rows) == 9 and y == len(p.rows) - 2:
        # A two-row fallback has no room for a separate bottom border.
        return (re.fullmatch(r"╭─ ▾ background ─+↻╮", p.line(y)) is not None
                and re.fullmatch(rf"│ *{hint} *│", p.line(y + 1)) is not None)
    return ruled_pool(p, 0) is not None and len(p.hits(hint, "background")) == 1


def exercise_empty(p):
    away = p.point("JOB-READY", "body")
    for stage in ("open", "reopen"):
        open_pool(p, away)
        p.expect(stage + "-empty", lambda: empty_pool(p) and p.add_after(2), settle=True)
        if stage == "open":
            divider(p, empty=True)
            point = p.point(title("background"), "side")
            idle = p.cue_style(point)
            p.motion(point)
            p.expect("hover-empty", lambda: empty_pool(p) and p.cue_style(point) != idle)
            p.click(p.point("↻", "side"))
            p.motion(away)
            p.expect("refreshed-open", lambda: empty_pool(p) and p.add_after(2), settle=True)
        p.click(p.point(title("background"), "side"))
        p.motion(away)
        p.expect(stage + "-fold-empty", lambda: p.normal() and not p.has(r"\bbackground\b", "side"),
                 settle=True)
    p.check("still-empty")


def background(p, drag, exercise=None):
    short = p.job.removeprefix("term_")[:8]
    away = p.point("Alpha", "spaces")
    if exercise == "first":
        exercise_empty(p)
        target, _, _ = p.target("agents", "background")
        p.release(target)
    else:
        p.menu(p.point("JOB-READY", "body"), "Move to background")

    def pooled():
        return (p.heading("background", 1) and p.has("mock · " + short, "background")
                and p.has("working · Alpha · Cargo", "background") and p.heading("agents", 0)
                and not p.has("JOB-READY", "body") and not p.has(HINT, "side"))

    p.motion(away)
    p.expect("pooled", lambda: pooled() and not p.has("Drag an agent", "side"), settle=True)
    require(p.point(title("background"), "side")[1] < len(p.rows) - 1, "pool did not grow")
    if exercise == "fold":
        agents = p.point(title("agents"), "side")
        p.motion(agents)
        p.expect("no-attached-agents", lambda: p.heading("agents", 0, hovered=True))
        p.click(agents)
        p.motion(away)
        p.expect("empty-agents-open", lambda: pooled() and p.line(agents[1]) == "agents")
        resting = p.point(title("background"), "side")
        hover_frame(p, resting, len(p.rows) - 1, "background", pooled, away)
        p.click(resting)
        p.motion(away)

        def folded():
            return (p.heading("background", 1, folded=True)
                    and p.point(title("background"), "side")[1] == len(p.rows) - 1
                    and len(p.hits("↻", "side")) == 1
                    and not p.has(short, "background"))

        p.expect("fold-background", folded, settle=True)
        require(p.point(title("background"), "side")[0] == resting[0], "pool heading shifted")
        point = p.point(title("background"), "side")
        idle = p.cue_style(point)
        p.motion(point)
        p.expect("hover-folded-background", lambda: folded() and p.cue_style(point) != idle)
        p.click(p.point("↻", "side"))
        p.motion(away)
        p.expect("refreshed-folded-background", folded, settle=True)
        p.click(p.point(title("background"), "side"))
        p.motion(away)
        p.expect("reopen-background", lambda: pooled() and p.point(title("background"), "side") == resting,
                 settle=True)
        p.click(resting)
        p.motion(away)
        p.expect("refold-background", folded, settle=True)
        open_pool(p, away)
        p.expect("menu-reopen-background", pooled, settle=True)
    elif exercise == "divider":
        divider(p)
    state = p.snapshot("pooled")
    require([t["terminal_id"] for t in state["terminals"]] == [p.job]
            and all(t["terminal_id"] != p.job for t in state["panes"]),
            "wrong pooled terminal or duplicate attachment")
    require(process(p.identities[p.job]["pid"]) == p.identities[p.job], "pooled job changed")
    if drag:
        p.drag(p.point(short, "background"), p.point("Bravo", "spaces"))
    else:
        p.click(p.point("Bravo", "spaces"))
        p.expect("select-target", lambda: p.has("DEST-READY", "body") and p.has(short, "background"))
        p.click(p.point(short, "background"), button=2)
        attach = rf"Attach here · {re.escape(p.dest)}\b"
        p.expect("pool-menu", lambda: p.has(attach) and p.has(r"Terminate\.\.\.")
                 and p.has(r"Attach to workspace\.\.\.") and p.has("Copy full terminal ID"))
        p.click(p.point(attach))
    p.expect("reattached", lambda: p.heading("background", 0) and p.has("mock", "agents")
             and p.has("Bravo", "agents") and p.has("JOB-READY", "body"))
    p.check("attached", (p.job,))


CASES = {
    "baseline": lambda p: None,
    "fold": fold,
    "divider": lambda p: background(p, False, exercise="divider"),
    "hide-space": lambda p: hide(p, "spaces"),
    "hide-agent": lambda p: hide(p, "agents"),
    "hide-space-drag": lambda p: hide(p, "spaces", True),
    "hide-agent-drag": lambda p: hide(p, "agents", True),
    "hide-space-double": lambda p: hide(p, "spaces", double=True),
    "hide-agent-double": lambda p: hide(p, "agents", double=True),
    "hide-second": hide_second,
    "background-first": lambda p: background(p, True, exercise="first"),
    "cancel": cancel,
    "compact": compact,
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
        if args.case not in ("tab", "agent", "pane", "fold", "divider", "background",
                             "background-drag", "background-first"):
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
