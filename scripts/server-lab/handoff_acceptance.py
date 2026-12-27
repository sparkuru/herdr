"""Linux x64 guest only. Stage this file beside lifecycle.py. Use a short,
persistent, fresh absolute directory per case under a trusted private parent.

    python3 handoff_acceptance.py hot /var/tmp/m1h /lab/a/herdr /lab/b/herdr
    python3 handoff_acceptance.py crash /var/tmp/m1c /lab/a/herdr
    python3 handoff_acceptance.py before-running /var/tmp/m1r /lab/a/herdr
    # Coordinator performs normal guest restart, then:
    python3 handoff_acceptance.py after /var/tmp/m1r

    python3 handoff_acceptance.py takeover /var/tmp/m5 /lab/a/herdr
    python3 handoff_acceptance.py before-takeover /var/tmp/m6 /lab/a/herdr
    # After a normal guest restart by the coordinator:
    python3 handoff_acceptance.py after /var/tmp/m6

Use --source default or --target default on a fresh takeover run for the
other two directions. Run as tester. No phase reboots the guest.

Repeat before-waiting + after with another directory and restart. Keep the
guest login alive through shutdown. Record source revisions alongside hashes.
Failure preserves evidence and processes. Use stop ROOT for explicit cleanup.
No real agent, SSH, fault injection beyond server crash, or UI notice assertions.
"""
import argparse
import fcntl
import json
import os
from pathlib import Path
import platform
import pty
import select
import shlex
import shutil
import struct
import subprocess
import sys
import termios
import threading
import time
import uuid


def append(path, line):
    with path.open("a") as stream:
        print(line, file=stream)


def agent(mode, conversation):
    # Only this program writes the transcript. A resume cannot create history.
    if Path.cwd().parent != Path(__file__).resolve().parent:
        raise ValueError("wrong restored directory")
    append(Path("starts"), f"{mode} {conversation} {os.getpid()} {os.ttyname(0)}")
    history = Path("history")
    if mode == "new":
        with history.open("x") as stream:
            print(conversation, file=stream)
    if history.read_text().splitlines()[0] != conversation:
        raise ValueError("wrong conversation")
    print("HISTORY", *history.read_text().splitlines(), flush=True)
    tick = 0
    while True:
        tick += 1
        if tick % 5 == 0:
            Path("next").write_text(str(tick))
            Path("next").replace("tick")
        if mode == "new" and Path("pooled").exists() and not Path("observed").exists():
            print("POOL", conversation, tick, flush=True)
            Path("observed").write_text(str(tick))
        if mode == "new" and Path("trigger").exists() and not Path("done").exists():
            if Path("trigger").read_text() == "flood":
                for i in range(32768):
                    print(f"{i:05d}", "0123456789abcdef" * 4)
            print("TAIL", conversation, tick, flush=True)
            Path("done").write_text(str(tick))
        if select.select([0], [], [], .05)[0]:
            data = os.read(0, 4096)
            if not data:
                return
            for line in data.decode().splitlines():
                append(history, line)
                if line.startswith(("blocked_", "working_")):
                    # Deliberately use the original child environment, even
                    # after the source server has stopped and restarted.
                    state = line.split("_")[0]
                    subprocess.run(["../bin/herdr", "pane", "report-agent", os.environ["HERDR_PANE_ID"],
                                    "--source", "lab", "--agent", "mock", "--state", state, "--",
                                    "python3", "../agent.py", "agent", "resume", conversation],
                                   stdout=subprocess.DEVNULL, check=True, timeout=30)
                    step = line.removesuffix(conversation).split("_")[1]
                    print("CALLBACK", os.environ["HERDR_TERMINAL_ID"], step, flush=True)
                print("RECEIPT", line, flush=True)


if __name__ == "__main__" and sys.argv[1:2] == ["agent"]:
    agent(*sys.argv[2:])
    sys.exit()

from lifecycle import HarnessError, command, require, sha256

ACTIVE = {"default": "working", "project-a": "blocked", "project-b": "idle"}


def wait(description, check, timeout=45):
    deadline = time.monotonic() + timeout
    while not check():
        require(time.monotonic() < deadline, f"timeout: {description}")
        time.sleep(.2)


def lines(path):
    return path.read_text().splitlines() if path.exists() else []


def living(pid):
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except (FileNotFoundError, ProcessLookupError):
        return False


def hosts(exe):
    result = []
    for path in Path("/proc").glob("[0-9]*/exe"):
        try:
            if os.readlink(path).removesuffix(" (deleted)") == str(exe):
                argv = (path.parent / "cmdline").read_bytes().split(b"\0", 2)
                if len(argv) > 1 and argv[1] in (b"--internal-pty-pane-v1", b"--internal-pty-supervisor-v1"):
                    result.append(int(path.parent.name))
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue
    return sorted(result)


def drain(master):
    try:
        while os.read(master, 65536):
            pass
    except OSError:
        pass
    finally:
        os.close(master)


class Guest:
    def __init__(self, args):
        self.root = root = args.root
        require(platform.system() == "Linux" and platform.machine() == "x86_64", "Linux amd64 only")
        require(root.is_absolute() and root.resolve() == root and len(bytes(root)) <= 28,
                "use a short canonical absolute root")
        os.umask(0o077)
        self.exe = root / "bin/herdr"
        self.home = root / "h"
        self.record = root / "probe.json"
        boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        self.env = dict(HOME=str(root), HERDR_HOME=str(self.home), SHELL="/bin/sh",
                        TERM="xterm-256color", PATH="/usr/local/bin:/usr/bin:/bin", LANG="C.UTF-8")
        self.servers = {}
        self.client = None
        if args.phase in ("after", "stop"):
            require(root.stat().st_uid == os.getuid() and not root.stat().st_mode & 0o077,
                    "not a private run")
            self.info = json.loads(self.record.read_text())
            require(self.info["root"] == str(root) and self.info["host"] == platform.node()
                    and self.info["hash"] == sha256(self.exe) and self.home.resolve() == self.home,
                    "run identity mismatch")
            if args.phase == "after":
                require(self.info.get("ready") and self.info["boot"] != boot, "need a prepared guest reboot")
        else:
            require(args.binary and (args.phase != "hot" or
                    (args.next and sha256(args.next) != sha256(args.binary))), "need distinct builds for hot")
            root.mkdir(mode=0o700)
            self.exe.parent.mkdir()
            shutil.copyfile(args.binary, self.exe)
            self.exe.chmod(0o700)
            (self.home / "config").mkdir(parents=True)
            (self.home / "config/config.toml").write_text(
                "onboarding = false\n[session]\nresume_agents_on_restore = true\n")
            shutil.copyfile(__file__, root / "agent.py")
            self.info = dict(host=platform.node(), root=str(root), boot=boot, phase=args.phase,
                             hash=sha256(self.exe), panes={})
            self.save()
        print(args.phase, platform.node(), boot, self.info["hash"], self.cli(None, "--version"), flush=True)

    def save(self):
        self.record.write_text(json.dumps(self.info, indent=2))

    def argv(self, name, *args):
        return [str(self.exe), *(["--session", name] if name else []), *args]

    def cli(self, name, *args):
        return command(*self.argv(name, *args), env=self.env, timeout=90).stdout.strip()

    def running(self, name):
        data = json.loads(self.cli(name, "status", "--json"))
        server = data["server"]
        require(data["target"]["session"] == name and isinstance(server["running"], bool),
                f"{name}: unexpected status response")
        if server["running"]:
            require(server["version"] == data["client"]["version"]
                    and server["capabilities"]["deferred_handoff_v1"], f"{name}: wrong runtime")
        return server["running"]

    def start(self, name):
        with (self.root / f"{name}.log").open("ab") as log:
            proc = subprocess.Popen(self.argv(name, "server"), cwd=self.root, env=self.env,
                                    start_new_session=True, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
        self.servers[name] = proc
        wait(name, lambda: self.running(name))
        require(proc.poll() is None, "foreground server exited")
        return proc

    def launch(self):
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 130, 0, 0))
        # Establish the controlling terminal before starting the drain thread.
        self.client = subprocess.Popen(self.argv(None), cwd=self.root, env=self.env,
                                       stdin=slave, stdout=slave, stderr=slave, start_new_session=True,
                                       preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
        os.close(slave)
        threading.Thread(target=drain, args=(master,), daemon=True).start()

    def prepare(self, name, state):
        folder = self.root / name
        folder.mkdir()
        proc = self.start(name)
        response = json.loads(self.cli(name, "workspace", "create", "--cwd", str(folder),
                                       "--label", name, "--focus"))
        pane = response.get("result", {}).get("root_pane", {}).get("pane_id")
        require(isinstance(pane, str) and pane.strip(), f"{name}: workspace create missing result.root_pane.pane_id")
        key = uuid.uuid4().hex[:16]
        argv = ["python3", "../agent.py", "agent"]
        self.cli(name, "pane", "run", pane, shlex.join([*argv, "new", key]))
        wait(name + " agent", lambda: (folder / "tick").exists())
        initial, = lines(folder / "starts")
        mode, identity, pid, tty = initial.split()
        require((mode, identity) == ("new", key), "bad launch")
        self.info["panes"][name] = dict(pane=pane, key=key, start=initial, pid=int(pid))
        print(name, proc.pid, pane, initial, flush=True)
        self.receipt(name, "first")
        self.cli(name, "pane", "report-agent", pane, "--source", "lab", "--agent", "mock",
                 "--state", state, "--", *argv, "resume", key)
        if name != "stopped":
            data = self.home / "data"
            snapshot = (data if name == "default" else data / "sessions" / name) / "session.json"

            def saved():
                if not snapshot.exists():
                    return False
                for ws in json.loads(snapshot.read_text())["workspaces"]:
                    for tab in ws["tabs"]:
                        for entry in tab["panes"].values():
                            if entry.get("agent_resume", {}).get("argv") == [*argv, "resume", key]:
                                last = entry.get("last_agent", {})
                                require(last.get("state") == state.title() and last.get("unix_seconds"),
                                        f"{name}: missing saved {state} observation")
                                print(name, state, last["unix_seconds"], entry.get("terminal_size"))
                                return True
                return False

            wait(name + " saved resume", saved)
        self.save()

    def read(self, name, marker, *, restoring=False, pane=None):
        pane = pane or self.info["panes"][name]["pane"]
        args = self.argv(name, "pane", "read", pane, "--source", "recent-unwrapped",
                         "--lines", "100", "--format", "text")
        deadline = time.monotonic() + 45
        attempts = 0
        last_error = "none"
        while (remaining := deadline - time.monotonic()) > 0:
            attempts += 1
            try:
                result = command(*args, env=self.env, check=False, timeout=remaining)
            except subprocess.TimeoutExpired:
                break
            if result.returncode == 0:
                if marker in result.stdout:
                    return
            else:
                last_error = f"exit {result.returncode}: {result.stderr.strip()[-512:]}"
                try:
                    code = json.loads(result.stderr)["error"]["code"]
                except (ValueError, KeyError, TypeError):
                    code = None
                # handle_pane_read also reports pane_not_found before PTY creation.
                if not (restoring and result.returncode == 1 and code in ("pane_not_found", "pane_not_ready")):
                    raise HarnessError(f"{name} {pane} read #{attempts}: {last_error}")
            time.sleep(.2)
        raise HarnessError(f"{name} {pane} timed out waiting for {marker} after {attempts} reads, "
                           f"last read error: {last_error}")

    def receipt(self, name, label):
        item = self.info["panes"][name]
        token = label + item["key"]
        self.cli(name, "pane", "run", item["pane"], token)
        self.read(name, "RECEIPT " + token)

    def check(self, name, cold=False, second=False):
        item = self.info["panes"][name]
        folder = self.root / name
        key = item["key"]
        expected = [key, "first" + key]
        if second:
            expected.append("second" + key)
        require(lines(folder / "history") == expected, name + " unexpected or repeated input")
        starts = lines(folder / "starts")
        require(len(starts) == 1 + cold and starts[0] == item["start"], name + " duplicate launch")
        if cold:
            require(starts[-1].startswith(f"resume {key} "), "wrong resume")
        pid, tty = starts[-1].split()[-2:]
        require(os.readlink(f"/proc/{int(pid)}/fd/0") == tty, "TTY changed")
        print(name, starts[-1], "inputs", len(expected) - 1, flush=True)

    def detach(self, names, crash=False, flood=False):
        self.owners = hosts(self.exe)
        require(len(self.owners) >= len(names), "missing supervisors")
        print("supervisors", self.owners, flush=True)
        if crash:
            self.servers[names[0]].kill()
        else:
            self.cli(None, "server", "handoff", "--all")
        for name in names:
            self.servers[name].wait(timeout=15)
            require(not self.running(name), name + " still running")
            signal = self.root / name / "signal"
            signal.write_text("flood" if flood else "finish")
            signal.rename(signal.with_name("trigger"))
        for name in names:
            folder = self.root / name
            wait(name + " detached output", lambda: (folder / "done").exists(), 90)
            wait(name + " progress", lambda: int((folder / "tick").read_text()) > int((folder / "done").read_text()))
            self.check(name)
            print(name, "detached tick", (folder / "done").read_text(), (folder / "tick").read_text())
        require(hosts(self.exe) == self.owners, "supervisor changed")

    def stop(self):
        owners = hosts(self.exe)
        self.cli(None, "server", "stop", "--all")
        for proc in self.servers.values():
            proc.wait(timeout=15)
        if self.client:
            self.client.wait(timeout=15)
        wait("supervisor cleanup", lambda: not hosts(self.exe) and not any(map(living, owners)))
        for name in self.info["panes"]:
            require(not self.running(name), name + " still running")
            if name != "stopped" and (self.client is not None or name in self.servers):
                pid = int(lines(self.root / name / "starts")[-1].split()[2])
                wait(name + " child exit", lambda: not living(pid))
        self.info["ready"] = False
        self.save()


def takeover(g, args):
    cold = args.phase == "after"
    if not cold:
        g.info.update(source=args.source, target=args.target)
        g.prepare(args.source, "working")
    a, b = g.info["source"], g.info["target"]
    item = g.info["panes"][a]
    folder = g.root / a
    key = item["key"]
    expected = [key, "first" + key]
    reports = ["blocked_mount", "working_taken", "blocked_stopped", "working_restarted",
               "blocked_hot", "working_final"]

    def result(name, *argv):
        return json.loads(g.cli(name, *argv))["result"]

    def reject(name, code, *argv):
        reply = command(*g.argv(name, *argv), env=g.env, check=False)
        require(reply.returncode == 1 and json.loads(reply.stderr)["error"]["code"] == code,
                f"{name} expected {code} for {argv}")

    def check_agent():
        starts = lines(folder / "starts")
        require(len(starts) == 1 + cold and starts[0] == item["start"], "duplicate or changed agent")
        if cold:
            require(starts[-1].startswith(f"resume {key} "), "wrong conversation")
        pid, tty = starts[-1].split()[-2:]
        require(os.readlink(f"/proc/{int(pid)}/fd/0") == tty, "lost agent TTY")
        require(lines(folder / "history") == expected, "unexpected or repeated input")
        print(starts[-1], "inputs", len(expected) - 1, flush=True)

    def progress():
        tick = int((folder / "tick").read_text())
        wait("job progress", lambda: int((folder / "tick").read_text()) > tick)
        print("progress", tick, (folder / "tick").read_text(), flush=True)
        check_agent()

    def pool(name):
        return result(name, "agent", "pool")["terminals"]

    def panes(name):
        return result(name, "pane", "list")["panes"]

    def source_empty():
        require(not pool(a) and not any(p["terminal_id"] == terminal or p.get("agent") == "mock"
                                          for p in panes(a)), "source retained terminal or callback")

    def locate(name, workspace):
        matches = [p for p in panes(name) if p["terminal_id"] == terminal]
        require(len(matches) == 1 and not pool(name), f"{name}: expected one mounted terminal")
        pane = matches[0]
        require(pane["workspace_id"] == workspace and pane["focused"], "wrong mount or focus")
        item["pane"] = pane["pane_id"]
        print("controller", name, workspace, item["pane"], terminal, flush=True)
        return pane

    def report(name, label):
        state, step = label.split("_")
        token = label + key
        g.cli(name, "pane", "run", item["pane"], token)
        g.read(name, "RECEIPT " + token, pane=item["pane"])
        g.read(name, f"CALLBACK {terminal} {step}", pane=item["pane"])
        expected.append(token)
        pane = result(name, "pane", "get", item["pane"])["pane"]
        require(pane["terminal_id"] == terminal and pane["agent_status"] == state,
                f"{name}: missing child callback {label}")
        print(name, "callback", label, flush=True)
        check_agent()

    def saved(name, owner):
        data = g.home / "data"
        path = (data if name == "default" else data / "sessions" / name) / "session.json"
        if not path.exists():
            return False
        snapshot = json.loads(path.read_text())
        entries = [p for ws in snapshot["workspaces"] for tab in ws["tabs"]
                   for p in tab["panes"].values()]
        refs = [p for p in entries if p.get("terminal_id") == terminal
                or key in p.get("agent_resume", {}).get("argv", [])]
        if terminal in snapshot.get("pool", {}):
            return False
        if not owner:
            return not refs
        return (len(refs) == 1 and refs[0].get("terminal_id") == terminal
                and refs[0].get("agent_resume", {}).get("argv")
                == ["python3", "../agent.py", "agent", "resume", key])

    if cold:
        terminal, target = item["terminal"], item["target"]
        expected.extend(label + key for label in reports)
        g.launch()
        for name in (a, b):
            wait(name + " automatic start", lambda: g.running(name), 90)
        g.read(b, f"HISTORY {key} first{key}", restoring=True, pane=item["pane"])
        progress()
        source_empty()
        locate(b, target)
        require(g.client.poll() is None, "ordinary client exited")
        report(b, "blocked_cold")
    else:
        initial = result(a, "pane", "get", item["pane"])["pane"]
        terminal, origin = initial["terminal_id"], initial["workspace_id"]
        g.cli(a, "tab", "create", "--workspace", origin, "--no-focus")
        dest = result(a, "workspace", "create", "--cwd", str(g.root))["workspace"]["workspace_id"]
        require(result(a, "agent", "background", item["pane"])["terminal_id"] == terminal,
                "background changed identity")
        g.cli(a, "workspace", "close", origin)
        require([w["workspace_id"] for w in result(a, "workspace", "list")["workspaces"]] == [dest],
                "origin not closed")
        reject(a, "workspace_not_found", "agent", "attach", terminal, "--workspace", origin)
        reject(a, "pane_not_found", "pane", "run", item["pane"], "stale")
        member, = pool(a)
        require(member["terminal_id"] == terminal and member["agent_status"] == "working",
                "missing background agent")
        (folder / "pooled").touch()
        wait("background output", lambda: bool(lines(folder / "observed")))
        progress()
        g.cli(a, "agent", "attach", terminal, "--workspace", dest)
        locate(a, dest)
        g.read(a, f"POOL {key} {(folder / 'observed').read_text().strip()}")
        old = item["pane"]
        report(a, reports[0])
        g.start(b)
        target = result(b, "workspace", "create", "--cwd", str(g.root))["workspace"]["workspace_id"]
        g.cli(b, "agent", "takeover", terminal, "--from", a, "--workspace", target)
        locate(b, target)
        item.update(terminal=terminal, target=target)
        g.save()
        source_empty()
        reject(a, "pane_not_found", "pane", "run", old, "stale")
        reject(a, "terminal_not_pooled", "agent", "terminate", terminal)
        wait("transferred recovery", lambda: saved(a, False) and saved(b, True))
        report(b, reports[1])
        g.cli(a, "server", "stop")
        g.servers[a].wait(timeout=15)
        require(not g.running(a), "source still online")
        report(b, reports[2])
        require(not g.running(a), "callback restarted source")
        g.start(a)
        source_empty()
        reject(a, "pane_not_found", "pane", "run", old, "stale")
        report(b, reports[3])
        g.cli(b, "server", "handoff")
        g.servers[b].wait(timeout=15)
        require(not g.running(b) and g.running(a), "wrong handoff scope")
        (folder / "trigger").write_text("finish")
        wait("detached output", lambda: bool(lines(folder / "done")))
        progress()
        g.start(b)
        g.read(b, f"TAIL {key} {(folder / 'done').read_text().strip()}", restoring=True, pane=item["pane"])
        locate(b, target)
        for label in reports[4:]:
            report(b, label)
        wait("final recovery", lambda: saved(a, False) and saved(b, True))
    source_empty()
    progress()
    if args.phase == "before-takeover":
        g.info["ready"] = True
        g.save()
        print("Prepared for coordinator shutdown", flush=True)
        return
    pid = int(lines(folder / "starts")[-1].split()[2])
    require(result(b, "agent", "background", item["pane"])["terminal_id"] == terminal,
            "target lost terminal")
    g.cli(b, "agent", "terminate", terminal)
    wait("explicit termination", lambda: not living(pid))
    require(not pool(b) and g.running(a), "termination affected wrong session")
    g.stop()
    require(not g.running(b), "target survived cleanup")
    print(args.phase, "takeover passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=["hot", "crash", "before-running", "before-waiting",
                                          "takeover", "before-takeover", "after", "stop"])
    parser.add_argument("--source", choices=["default", "project-a"], default="project-a")
    parser.add_argument("--target", choices=["default", "project-b"], default="project-b")
    parser.add_argument("root", type=Path)
    parser.add_argument("binary", nargs="?", type=Path)
    parser.add_argument("next", nargs="?", type=Path)
    args = parser.parse_args()
    require(args.source != args.target, "need different sessions")
    guest = Guest(args)
    phase = args.phase
    if phase == "stop":
        guest.stop()
        return
    if guest.info["phase"] in ("takeover", "before-takeover"):
        takeover(guest, args)
        return
    names = ["project-a"] if phase == "crash" else list(ACTIVE)
    if phase != "after":
        guest.prepare("stopped", "idle")
        guest.cli("stopped", "server", "handoff")
        guest.servers["stopped"].wait(timeout=15)
        guest.cli("stopped", "server", "stop")
        wait("waiting stop", lambda: not living(guest.info["panes"]["stopped"]["pid"]) and not hosts(guest.exe))
        for name in names:
            guest.prepare(name, ACTIVE[name])
        if phase != "before-running":
            guest.detach(names, phase == "crash", phase == "hot")
        if phase.startswith("before-"):
            guest.info["ready"] = True
            guest.save()
            print("Prepared for coordinator shutdown", flush=True)
            return
        if phase == "hot":
            shutil.copyfile(args.next, guest.root / "new")
            (guest.root / "new").chmod(0o700)
            (guest.root / "new").replace(guest.exe)
            guest.info["hash"] = sha256(guest.exe)
            guest.save()
            print("replacement", guest.info["hash"], guest.cli(None, "--version"))
    if phase == "crash":
        guest.start(names[0])
    else:
        guest.launch()
    cold = phase == "after"
    for name in names:
        wait(name + " automatic start", lambda: guest.running(name), 90)
        key = guest.info["panes"][name]["key"]
        tick = (guest.root / name / "done").read_text() if not cold else None
        guest.read(name, f"HISTORY {key} first{key}" if cold else f"TAIL {key} {tick}", restoring=True)
        guest.check(name, cold)
    time.sleep(2)
    require(guest.client is None or guest.client.poll() is None, "ordinary client exited")
    for name in names:
        guest.check(name, cold)
        guest.receipt(name, "second")
    time.sleep(1)
    for name in names:
        guest.check(name, cold, True)
    require(not guest.running("stopped") and len(lines(guest.root / "stopped/starts")) == 1, "revived stopped")
    if not cold:
        require(set(guest.owners) <= set(hosts(guest.exe)), "lost original host")
    guest.stop()
    print(phase, "passed")


if __name__ == "__main__":
    main()
