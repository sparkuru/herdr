"""Linux amd64 CLI acceptance. Keep handoff_acceptance.py and lifecycle.py beside this file.

python3 organization_cli.py /opt/herdr-workspace/lab/o1 --binary /path/to/herdr

ROOT must be new, canonical and short (at most 28 bytes for Guest's Unix sockets).
Retain the private directory for diagnostics. Never use inherited Herdr settings.
"""

import argparse
import ctypes
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import subprocess
import time
import uuid

from handoff_acceptance import Guest, lines, wait
from lifecycle import HarnessError, command, require


def json_reply(output, context, field="result"):
    stream = "stdout" if field == "result" else "stderr"
    try:
        response = json.loads(output)
    except json.JSONDecodeError as exc:
        raise HarnessError(f"{context}: expected JSON on {stream} ({len(output)} bytes): {exc}") from exc
    require(isinstance(response, dict) and isinstance(response.get(field), dict)
            and not ("error" in response and "result" in response),
            f"{context}: expected a JSON {field} on {stream}")
    return response[field]


def interactive(g, dest, workspace, source, terminal, label):
    master, slave = pty.openpty()
    try:
        argv = g.argv(dest, "agent", "takeover", "--interactive", "--workspace", workspace)
        with subprocess.Popen(argv, env=g.env, stdin=slave, stderr=slave,
                              stdout=subprocess.PIPE) as proc:
            try:
                deadline = time.monotonic() + 20
                for title, target in (("Source session", source), ("Terminal", terminal)):
                    prompt = f"{title} number (Enter cancels): ".encode()
                    data = b""
                    while prompt not in data:
                        ready, _, _ = select.select([master], [], [], .2)
                        if ready:
                            data += os.read(master, 4096)
                        require(proc.poll() is None and time.monotonic() < deadline,
                                f"missing {title} prompt: {data!r}")
                    rows = re.findall(r"(?m)^ +([0-9]+)\. ([^\r\n]+)", data.decode())
                    selected, = [(n, row) for n, row in rows if row.split()[-1] == target]
                    number, row = selected
                    if title == "Terminal":
                        require(f'Background  "Alpha" · "{label}"' in row,
                                f"wrong interactive origin: {row}")
                    os.write(master, (number + "\n").encode())
                output, _ = proc.communicate(timeout=45)
                require(proc.returncode == 0, "interactive takeover failed")
                return json_reply(output, f"{dest} interactive takeover")["pane"]
            finally:
                if proc.poll() is None:
                    proc.kill()
    finally:
        os.close(slave)
        os.close(master)


def identity(pid):
    proc = Path(f"/proc/{pid}")
    start = (proc / "stat").read_text().rsplit(")", 1)[1].split()[19]
    env = (proc / "environ").read_bytes().split(b"\0")
    marker, = [v.decode() for v in env if v.startswith(b"ORG_MARK=")]
    return dict(pid=pid, start=start, tty=os.readlink(proc / "fd/0"),
                cwd=os.readlink(proc / "cwd"), marker=marker)


class Lab:
    def __init__(self, guest):
        self.g = guest
        self.sessions = ["default", "review"]
        self.jobs = {}
        self.step = 0

    def execute(self, name, *args):
        reply = command(*self.g.argv(name, *args), env=self.g.env, check=False, timeout=65)
        require(reply.returncode == 0, f"{name} {args}: {reply.stderr}")
        return reply.stdout

    def call(self, name, *args):
        return json_reply(self.execute(name, *args), f"{name} {args}")

    def run_pane(self, name, public, text):
        # pane run is quiet. Only the child's tick or receipt proves delivery.
        output = self.execute(name, "pane", "run", public, text)
        require(not output, f"{name} pane run {public}: unexpected stdout")

    def launch(self, name, label, *args):
        folder = self.g.root / label
        folder.mkdir()
        key = uuid.uuid4().hex[:10]
        marker = f"ORG_MARK={label}-{key}"
        result = self.call(name, *args, "--cwd", str(folder), "--env", marker, "--focus")
        pane = result["pane" if args[0] == "pane" else "root_pane"]
        public = pane["pane_id"]
        terminal = pane["terminal_id"]
        self.run_pane(name, public, f"python3 ../agent.py agent new {key}")
        wait(label, lambda: (folder / "tick").exists(), 12)
        start, = lines(folder / "starts")
        mode, token, pid, tty = start.split()
        ident = identity(int(pid))
        require((mode, token, ident["tty"], ident["cwd"], ident["marker"]) ==
                ("new", key, tty, str(folder), marker), f"{label}: wrong process")
        require(terminal not in self.jobs, "duplicate terminal")
        self.jobs[terminal] = dict(folder=folder, start=start, identity=ident, history=[key])
        print(label, terminal, ident, flush=True)
        return pane

    def check_job(self, terminal):
        job = self.jobs[terminal]
        folder = job["folder"]
        ident = job["identity"]
        require(identity(ident["pid"]) == ident and lines(folder / "starts") == [job["start"]],
                f"{folder}: process changed or restarted")
        require(lines(folder / "history") == job["history"], f"{folder}: input mismatch")

    def input(self, name, pane):
        # The child reports via its original HERDR_PANE_ID and socket, even after moving.
        terminal, public = pane["terminal_id"], pane["pane_id"]
        job = self.jobs[terminal]
        self.check_job(terminal)
        self.step += 1
        state = "working" if len(job["history"]) % 2 else "blocked"
        token = f"{state}_{self.step}" + job["history"][0]
        self.run_pane(name, public, token)
        job["history"].append(token)
        self.g.read(name, f"RECEIPT {token}", pane=public)
        self.g.read(name, f"CALLBACK {terminal} {self.step}", pane=public)
        observed = self.call(name, "pane", "get", public)["pane"]
        require(observed["terminal_id"] == terminal and observed["agent_status"] == state,
                f"{name} {public}: callback went to wrong pane")
        self.check_job(terminal)

    def inventory(self):
        owners = {}
        for name in self.sessions:
            panes = self.call(name, "pane", "list")["panes"]
            pool = self.call(name, "agent", "pool")["terminals"]
            for row in panes + pool:
                tid = row["terminal_id"]
                require(tid not in owners, f"{tid}: duplicate owner")
                owners[tid] = (name, row.get("workspace_id"), row.get("tab_id"), row.get("pane_id"))
        require(owners.keys() == self.jobs.keys(), f"missing or unexpected terminal: {owners}")
        return owners

    def reject(self, name, expected, *args, preflight=False):
        before = self.inventory()
        result = command(*self.g.argv(name, *args), env=self.g.env, check=False, timeout=60)
        require(before == self.inventory(), f"rejected {args} changed ownership")
        require(result.returncode == 1 and not result.stdout,
                f"{name} {args}: expected rejection, got exit {result.returncode}: {result.stderr}")
        # Cross-session destination checks fail in the CLI before an API request.
        actual = (result.stderr.strip() if preflight else
                  json_reply(result.stderr, f"{name} {args}", "error")["code"])
        require(actual == expected, f"{name} {args}: expected {expected}, got {result.stderr}")

    def background(self, pane, label):
        tid = pane["terminal_id"]
        self.input("default", pane)
        result = self.call("default", "agent", "background", pane["pane_id"])
        require(result["terminal_id"] == tid, "wrong background terminal")
        pool = self.call("default", "agent", "pool")["terminals"]
        member, = [p for p in pool if p["terminal_id"] == tid]
        folder = self.jobs[tid]["folder"]
        require((member["origin_workspace"], member["origin_tab"], member["cwd"],
                 member["agent_status"]) == ("Alpha", label, str(folder), "working"),
                f"{label}: incorrect background metadata")
        (folder / "pooled").touch()
        wait(label + " background output", lambda: bool(lines(folder / "observed")), 10)
        self.check_job(tid)
        return tid

    def move(self, source, dest, pair, workspace, *, whole=False, create=False):
        before = self.inventory()
        left, right = pair
        _, old_ws, old_tab, _ = before[right]
        family, target = ("workspace", old_ws) if whole else ("tab", old_tab)
        moved = {tid for tid, (name, ws, tab, _) in before.items()
                 if name == source and ws == old_ws and (whole or tab == old_tab)}
        args = [family, "move", target]
        if not whole:
            args.extend(["--workspace", workspace])
        if source != dest:
            args.extend(["--new-session" if create else "--to-session", dest])
        print(source, *args, flush=True)
        result = self.call(source, *args)
        if create:
            self.sessions.append(dest)
            require(self.g.running(dest), f"{dest}: new server not running")
        if source == dest:
            require(result["changed"], "move was a no-op")
            focus = result
        else:
            focus = result["pane"]
            require(focus["terminal_id"] == right, "wrong returned terminal")
        ws = focus["workspace_id"]
        if workspace == "new":
            require(all(owner[:2] != (dest, ws) for owner in before.values()), "reused workspace")
        else:
            require(ws == workspace, "wrong destination")
        after = self.inventory()
        for tid, owner in before.items():
            if tid not in moved:
                require(after[tid] == owner, f"{tid}: unrelated binding changed")
            else:
                require(after[tid][:2] == (dest, ws), f"{tid}: partial move")
                if source == dest:
                    alias = self.call(source, "pane", "get", owner[3])["pane"]
                    require(alias["terminal_id"] == tid and alias["pane_id"] == after[tid][3],
                            f"{tid}: broken local alias")
        spaces = self.call(source, "workspace", "list")["workspaces"]
        if not any(owner[:2] == (source, old_ws) for owner in after.values()):
            require(all(w["workspace_id"] != old_ws for w in spaces), "empty source survived")
        else:
            require(all(t["tab_id"] != old_tab for t in self.call(source, "tab", "list")["tabs"]),
                    "old tab survived")
        active, = [w for w in self.call(dest, "workspace", "list")["workspaces"] if w["focused"]]
        tabs = [t for t in self.call(dest, "tab", "list")["tabs"] if t["workspace_id"] == ws]
        tab = tabs[-1]
        require(active["workspace_id"] == ws and active["active_tab_id"] == tab["tab_id"]
                and tab["focused"] and tab["label"] == "Pair" and tab["pane_count"] == 2
                and tab["tab_id"] == focus["tab_id"] == after[left][2] == after[right][2],
                "lost tab, splits, append order or focus")
        if whole:
            require(active["label"] == "Alpha" and [t["label"] for t in tabs] == ["Base", "Pair"],
                    "workspace name or tab order changed")
        public = after[right][3]
        layout = self.call(dest, "pane", "layout", "--pane", public)["layout"]
        split, = layout["splits"]
        require(split["ratio"] == .375 and split["direction"] == "right"
                and [p["pane_id"] for p in layout["panes"]] == [after[left][3], public]
                and layout["focused_pane_id"] == public == focus["pane_id"], "split layout changed")
        for tid in sorted(moved):
            pane = self.call(dest, "pane", "get", after[tid][3])["pane"]
            require(pane["terminal_id"] == tid and (tid != right or pane["focused"]),
                    "wrong terminal or focus")
            self.input(dest, pane)
        return ws

    def run(self):
        a, b = self.sessions
        for name in self.sessions:
            self.g.start(name)
            require(not self.call(name, "workspace", "list")["workspaces"], "expected empty session")
        base = self.launch(a, "base", "workspace", "create", "--label", "Alpha")
        alpha = base["workspace_id"]
        renamed = self.call(a, "tab", "rename", base["tab_id"], "Base")["tab"]
        require(renamed["tab_id"] == base["tab_id"] and renamed["label"] == "Base",
                "base tab rename failed")
        self.input(a, base)
        anchor = self.launch(b, "anchor", "workspace", "create", "--label", "Bravo")
        bravo = anchor["workspace_id"]
        self.input(b, anchor)

        def tab(label):
            return self.launch(a, label, "tab", "create", "--workspace", alpha, "--label", label)

        job = self.background(tab("Build"), "Build")
        spare = self.background(tab("Extra"), "Extra")
        left = tab("Pair")
        right = self.launch(a, "right", "pane", "split", left["pane_id"],
                            "--direction", "right", "--ratio", "0.375")
        pair = left["terminal_id"], right["terminal_id"]
        self.input(a, left)
        self.input(a, right)
        short = job.removeprefix("term_")[:8]
        self.reject(b, "takeover_failed", "agent", "takeover", short,
                    "--from", a, "--workspace", "w99999")
        taken = self.call(b, "agent", "takeover", short, "--from", a, "--workspace", bravo)["pane"]
        require(taken["terminal_id"] == job and taken["workspace_id"] == bravo
                and taken["focused"], "short ID selected wrong job")
        self.input(b, taken)
        # Seed only the non-focused split in the isolated default client's
        # preferences. Resolve the expected new ID from terminal inventory.
        key = 0xcbf29ce484222325
        for byte in os.fsencode(self.g.home / "run/herdr-client.sock"):
            key = ((key ^ byte) * 0x100000001b3) & 0xffffffffffffffff
        prefs = self.g.home / f"state/client-shell/local-{key:016x}.json"
        prefs.parent.mkdir(parents=True, exist_ok=True)
        with prefs.open("x") as stream:
            json.dump({"sections": {"hidden": {"local": [[], [left["pane_id"]]]}}}, stream)
        initial = prefs.read_bytes()

        def check_hidden():
            expected = self.inventory()[pair[0]][3]
            saved = json.loads(prefs.read_text())["sections"]["hidden"]["local"]
            require(saved == [[], [expected]], "hidden split did not follow its terminal")

        tid = left["tab_id"]
        self.reject(a, "workspace_not_found", "tab", "move", tid, "--workspace", "w99999")
        self.reject(a, f"No current workspace w99999 in session {b}", "tab", "move", tid,
                    "--to-session", b, "--workspace", "w99999", preflight=True)
        require(prefs.read_bytes() == initial, "rejected move changed sidebar preferences")
        self.move(a, a, pair, "new")
        check_hidden()
        self.reject(a, "pane_not_found", "pane", "relocate", left["pane_id"], "--workspace", alpha)
        self.move(a, a, pair, alpha)
        check_hidden()
        self.move(a, "tabs", pair, "new", create=True)
        self.move("tabs", b, pair, bravo)
        self.move(b, a, pair, alpha)
        self.move(a, "whole", pair, "new", whole=True, create=True)
        self.move("whole", b, pair, "new", whole=True)
        require(self.inventory()[spare] == (a, None, None, None), "pool followed workspace")
        selected = interactive(self.g, b, bravo, a, spare, "Extra")
        require(selected["terminal_id"] == spare and selected["workspace_id"] == bravo
                and selected["focused"], "wrong interactive selection")
        self.input(b, selected)
        require(all(owner[0] == b and owner[3] for owner in self.inventory().values()),
                "expected all terminals attached to review")
        self.g.cli(a, "server", "stop")
        self.g.servers[a].wait(timeout=15)
        for pane in self.call(b, "pane", "list")["panes"]:
            self.input(b, pane)
        require(not self.g.running(a), "callback restarted source")
        for terminal in self.jobs:
            self.check_job(terminal)
        print("verified", len(self.jobs), "terminals and", self.step, "inputs", flush=True)


def reap():
    # As a Linux subreaper we inherit only descendants, including the CLI-created
    # daemons. Unreaped direct children cannot have their PID reused.
    deadline = time.monotonic() + 10
    forced = False
    while True:
        try:
            if os.waitpid(-1, os.WNOHANG)[0]:
                continue
        except ChildProcessError:
            require(not forced, "fixture required forced process cleanup")
            return
        remaining = deadline - time.monotonic()
        require(remaining > 0, "fixture descendants did not exit")
        if remaining < 4:
            forced = True
            for pid in Path("/proc/thread-self/children").read_text().split():
                os.kill(int(pid), signal.SIGKILL if remaining < 2 else signal.SIGTERM)
        time.sleep(.05)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    require(Path("/opt") in args.root.parents, "use a fresh directory under /opt")
    args.binary = args.binary.resolve(strict=True)
    require(args.binary.is_file(), "expected a compiled binary")
    args.phase = "organization"
    guest = Guest(args)
    os.chdir(guest.root)
    # PR_SET_CHILD_SUBREAPER covers supervisors and --new-session descendants.
    require(ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) == 0, "cannot supervise lab descendants")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        Lab(guest).run()
    finally:
        try:
            guest.cli(None, "server", "stop", "--all")
            for proc in guest.servers.values():
                require(proc.wait(timeout=15) == 0, "foreground server failed")
        finally:
            reap()
    print("organization CLI passed and cleaned up", flush=True)


if __name__ == "__main__":
    main()
