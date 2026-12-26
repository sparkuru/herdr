"""Native SSH editor recovery and bidirectional endpoint compatibility on hack4fun.

Run serially with the private lab RUN and herdr-lab:linux from README.md.
RUN/herdr is the candidate. For mixed pairs RUN/old-herdr must be a pre-editor
build WITH Files and preview (953c60c5, not the pre-Files matrix fixture).
As in transfer_recovery, guests need Python 3.9+ and Linux pidfd support.
    python3 scripts/server-lab/workbench_reconnect.py "$RUN" --revision "$REV" --scenario rescue

Keep evidence private. Source revisions are operator declarations. After forced
interruption inspect the indicated full or old manifest before devices.py destroy.
"""

import argparse
import hashlib
import json
from pathlib import Path
import re
import secrets
import signal
import socket
import tempfile

import continuity
import devices
import lifecycle as lab
import transfer_recovery as recovery
import workbench as wb


SCENARIOS = ("reconnect", "conflict", "rescue", "draft-conflict", "old-server", "old-client")
BASE = wb.document()
DRAFT = BASE.replace("{}", "{}SSH_DRAFT", 1)
CHANGED = BASE + "// outside writer\n"


# Runs as tester inside the verified private guest PID namespace. Reopen a
# pidfd BEFORE reading identity, then signal only the exact previously seen
# default-session bridge. Never signal the server, SSH listener or shell.
BRIDGE = r"""
import json, os, signal, socket, sys
from pathlib import Path
alias, expected = sys.argv[1:]
if socket.gethostname() != alias or os.getuid() == 0:
    raise RuntimeError("wrong guest or account")
found = {}
for proc in Path("/proc").glob("[0-9]*"):
    try:
        fd = os.pidfd_open(int(proc.name))
        if proc.stat().st_uid != os.getuid() or not (proc/"exe").samefile("/usr/local/bin/herdr"):
            continue
        args = (proc/"cmdline").read_bytes().split(b"\0")[1:-1]
        if args == [b"remote-client-bridge"]:
            role = "bridge"
        elif args == [b"server"]:
            role = "server"
        else:
            continue
        stamp = (proc/"stat").read_text().rsplit(")", 1)[1].split()[19]
        if role in found:
            raise RuntimeError("ambiguous " + role)
        found[role] = proc.name + ":" + stamp
        if role == "bridge":
            bridge_fd = fd
    except (FileNotFoundError, PermissionError, ProcessLookupError):
        continue
if expected:
    if set(found) != {"bridge","server"} or found != json.loads(expected):
        raise RuntimeError("bridge or server generation changed")
    signal.pidfd_send_signal(bridge_fd, signal.SIGKILL)
print(json.dumps(found))
"""

# Observe inside the client, avoiding a Docker round trip in the short interval
# between the first unavailable frame and the real automatic reconnect.
WATCH = r"""
import subprocess, sys, time
from pathlib import Path
session, rescue = sys.argv[1:]
root = Path("/tmp")
(root/"watch-ready").touch(exist_ok=False)
deadline = time.monotonic() + 12
while True:
    raw = subprocess.check_output(["tmux","capture-pane","-p","-t",session])
    if b"reconnecting with unsaved edits" in raw and b"Ctrl+Q" in raw:
        if rescue == "yes":
            subprocess.run(["tmux","send-keys","-t",session,"C-q"], check=True)
        (root/"offline.txt").write_bytes(raw)
        break
    if time.monotonic() >= deadline:
        (root/"missed.txt").write_bytes(raw)
        break
    time.sleep(.015)
(root/"watch-done").touch()
"""

PRIVATE = r"""
import hashlib, json, os, stat
from pathlib import Path
content, = Path.home().glob(".herdr*/state/document-drafts-v1/*/content.txt")
receipt = content.with_name("receipt")
for path in (content.parent.parent, content.parent, content, receipt):
    info = path.lstat()
    kind = stat.S_ISREG if path in (content, receipt) else stat.S_ISDIR
    if not kind(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise RuntimeError("nonprivate draft")
if receipt.stat().st_size != 65:
    raise RuntimeError("incomplete receipt")
print(json.dumps(dict(sha256=hashlib.sha256(content.read_bytes()).hexdigest(),
                      mode=oct(content.stat().st_mode & 0o777))))
"""


class Probe(wb.Workbench):
    def builds(self, stage, expected):
        actual = dict(client=self.local("sha256sum", lab.CLIENT_BINARY).split()[0],
                      server=self.remote("sha256sum", lab.CLIENT_BINARY).split()[0])
        self.log(stage, expected=expected, actual=actual,
                 client_version=self.local("herdr", "--version"),
                 server_version=self.remote("herdr", "--version"))
        lab.require(actual == expected and actual["server"] == self.device["sha256"],
                    "Installed binaries differ from supplied pair")

    def peers(self, stage):
        guest = json.loads(self.remote("python3", "-I", "-c", BRIDGE, self.device["alias"], ""))
        client = recovery.Recovery.process(self, "client")
        self.log(stage, client=client, **guest)
        lab.require(client and set(guest) == {"bridge", "server"}, "Incomplete process identity")
        # Both lookups require /proc/PID/exe to be the verified binary inode.
        return dict(client=client, **guest)

    def launch(self):
        return f"HERDR_TRANSFER_KIB_PER_SECOND={continuity.RATE} herdr --remote {self.device['alias']}"

    def terminal(self, stage):
        nonce = secrets.token_hex(5)
        self.send(f"cd ~/repo && clear && echo {nonce}-$$-$PWD", "Enter")
        pattern = nonce + r"-(\d+)-" + devices.REPO
        text = self.expect(stage, pattern)
        return re.search(pattern, text).group(1)

    def files(self, stage):
        text = self.expect(stage + "-terminal")
        if "Transfers" not in text:
            self.click(3, 12)
        return self.expect(stage, "Files", "Transfers", r"sample\.rs", "staged.txt")

    def attach_pair(self, folder, client_binary, expected):
        lab.copy_client_material(self.client, folder)
        lab.client_copy(self.client, client_binary, lab.CLIENT_BINARY)
        self.local("sh", "-ec", """
            chmod 755 /usr/local/bin/herdr
            for d in /root/.herdr/config /root/.herdr-dev/config; do
                mkdir -p "$d"
                cp /root/.config/herdr/config.toml "$d/config.toml"
            done
        """)
        alias = self.device["alias"]
        lab.require(self.local("ssh", alias, "hostname") == alias, "Unexpected SSH guest")
        self.builds("installed", expected)
        self.status("before", False)
        self.remote("sh", "-ec", 'set -C; printf %s "$1" > repo/sample.rs; touch plain/sample.rs',
                    "sh", BASE)
        self.digest("baseline", BASE)
        lab.start_tmux(self.client, self.launch())
        self.frame("attached", alias + ":", timeout=30)
        shell = self.terminal("shell")
        self.status("connected", True)
        self.resize(180, 46)
        return shell, self.files("files")

    def cut(self, peers, rescue):
        recovery.Recovery.verify_pair(self)
        lab.require(self.peers("pre-cut") == peers, "Connection changed before fault")
        lab.command("docker", "exec", "-d", self.client, "python3", "-I", "-c", WATCH,
                    lab.TMUX_SESSION, "yes" if rescue else "no")
        self.local("timeout", "5", "sh", "-ec", "until test -f /tmp/watch-ready; do sleep .02; done")
        target = {role: peers[role] for role in ("bridge", "server")}
        observed = self.remote("python3", "-I", "-c", BRIDGE, self.device["alias"], json.dumps(target))
        self.log("bridge-cut", **json.loads(observed))
        self.local("timeout", "16", "sh", "-ec", "until test -f /tmp/watch-done; do sleep .05; done")
        raw = self.local("sh", "-ec", "cat /tmp/offline.txt || cat /tmp/missed.txt")
        (self.report / "offline.txt").write_text(raw + "\n")
        self.log("offline", frame="offline.txt", requested_ctrl_q=rescue)
        lab.require("reconnecting with unsaved edits" in raw and "Ctrl+Q" in raw,
                    "Missed dirty reconnect notice")

    def private_draft(self):
        info = json.loads(self.local("python3", "-I", "-c", PRIVATE))
        self.log("private-draft", **info)
        lab.require(info["sha256"] == hashlib.sha256(DRAFT.encode()).hexdigest(),
                    "Private draft bytes differ")

    def change(self):
        self.remote("sh", "-ec", 'printf "%s\\n" "// outside writer" >> "$1"', "sh", wb.PATH)
        self.digest("external", CHANGED)


def compatibility(p, text, scenario):
    p.hit(text, r"sample\.rs")
    if scenario == "old-client":
        p.expect("legacy-preview", r"fn main\(\)", "row005", " Esc ")
    else:
        mode = "Read only ▾"
        unexpected = ("Editing ▾", "Saved", "Requires complete versioned source")
        text = p.expect("fallback", mode, "1 │fn main", "row005")
        p.hit(text, mode)
        p.expect("read-only", mode, "Details", "Server does not support editing",
                 absent=(*unexpected, "1 │fn main"))
        p.send("Escape")
        p.expect("details-closed", mode, "1 │fn main", "Ln 1, Col 1 ", absent=unexpected)
        # Wait for navigation after Ctrl+S so a pre-save frame cannot pass.
        p.send("C-s", "Down")
        p.expect("no-write", mode, "1 │fn main", "Ln 2, Col 1 ", absent=unexpected)
    p.digest("unchanged", BASE)


def recover(p, peers, shell, scenario):
    rescue = scenario in ("rescue", "draft-conflict")
    conflict = scenario in ("conflict", "draft-conflict")
    text = p.open_reader()
    p.hit(text, "Read only")
    p.expect("editable", "Editing", "Save")
    p.send("End", "SSH_DRAFT")
    p.expect("dirty", "● .*sample", r"\{\}SSH_DRAFT")
    # Leave room for the full private path when the client restores the tty.
    p.resize(220, 46)
    p.expect("before-cut", "SSH_DRAFT", "Editing", "staged.txt")
    p.digest("not-yet-saved", BASE)
    p.cut(peers, rescue)
    if rescue:
        p.expect("rescued", "unsaved UTF-8 draft", "content.txt")
        # The message is printed just before client shutdown. Wait for the
        # outer shell to consume a fresh command instead of racing its exit.
        p.send("echo RETURNED-$$", "Enter")
        p.expect("returned", r"RETURNED-\d+")
        lab.require(not recovery.Recovery.process(p, "client"), "Ctrl+Q did not exit")
        p.private_draft()
        p.digest("after-exit", BASE)
        if conflict:
            p.change()
        lab.tmux_exec(p.client, "new-window", "-t", lab.TMUX_SESSION + ":")
        p.send(p.launch(), "Enter")
        p.frame("reattached", p.device["alias"] + ":", timeout=30)
        lab.require(p.terminal("same-shell") == shell, "Original shell changed")
        p.files("renewed")
        text = p.open_reader()
        p.hit(text, "row005")
        p.expect("fresh-open", "Ln 5, Col 4 ", "Read only", absent=("SSH_DRAFT",))
        p.send("C-r")
        if conflict:
            p.expect("draft-refused", "Draft conflict", "Read only", absent=("SSH_DRAFT",))
            p.private_draft()
        else:
            p.expect("restored", "Draft restored", "SSH_DRAFT", "Editing")
    else:
        # A new bridge alone is insufficient: require live input in the old editor.
        p.expect("reconnected", "SSH_DRAFT", "Editing", "row005",
                 absent=("Endpoint unavailable", "reconnecting"), timeout=30)
        # Retiring the host can collapse the dock. Renew the folder grant
        # without reopening the file or replacing the in-memory buffer.
        p.files("reconnected-files")
        text = p.expect("buffer", "SSH_DRAFT", "row005", "staged.txt")
        p.hit(text, "row005")
        p.expect("live-editor", "Ln 5, Col 4 ", "SSH_DRAFT")
        if conflict:
            p.change()
    current = p.peers("renewed-peers")
    lab.require(current["server"] == peers["server"] and current["bridge"] != peers["bridge"]
                and (current["client"] != peers["client"]) == rescue,
                "Unexpected server, bridge or client generation")
    p.digest("before-explicit-save", CHANGED if conflict else BASE)
    if scenario != "draft-conflict":
        p.send("C-s")
        if conflict:
            # The automatic error covers the first line. Enter Details so
            # Escape dismisses the notice instead of opening Discard.
            reason = re.escape("Save failed: Edit conflict: file changed. Reopen and compare")
            p.expect("save-refused", reason, "Editing ▾", "Details", absent=("Saved",))
            p.send("F1")
            p.expect("conflict-details", reason, "Editing ▾", absent=("Saved",))
            p.send("Escape")
            p.expect("conflict-draft", r"\{\}SSH_DRAFT", "Editing ▾", "● .*sample",
                     absent=("Save failed", "Saved", "Discard", "Cancel"))
        else:
            p.expect("saved", "Saved", "SSH_DRAFT", absent=("● .*sample",))
    p.digest("final", CHANGED if conflict else DRAFT)
    return current


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--old-revision", default="953c60c5")
    parser.add_argument("--scenario", choices=SCENARIOS, required=True)
    args = parser.parse_args()
    lab.require(socket.gethostname() == "hack4fun", "Expected lab-aio")
    devices.validate_run(args.run)
    profile = "old" if args.scenario == "old-server" else "full"
    folder = args.run / profile
    report = Path(tempfile.mkdtemp(prefix="workbench-reconnect-", dir=args.run))
    print(report, flush=True)
    summary = dict(scenario=args.scenario, revision=args.revision, profile=profile,
                   passed=False, cleanup="pending")
    device = p = None
    try:
        client = args.run / ("old-herdr" if args.scenario == "old-client" else "herdr")
        server = args.run / ("old-herdr" if profile == "old" else "herdr")
        expected = dict(client=lab.sha256(client), server=lab.sha256(server))
        summary.update(inputs=[client.name, server.name], sha256=expected)
        if args.scenario.startswith("old-"):
            summary.update(old_revision=args.old_revision)
            lab.require(expected["client"] != expected["server"], "Identical mixed builds")
        device = devices.create(folder)
        devices.verify(folder, device)
        summary.update(alias=device["alias"], device=device["id"])
        p = Probe(recovery.create_client(device), device, report)
        if profile == "full":
            recovery.Recovery.verify_pair(p)
        shell, text = p.attach_pair(folder, client, expected)
        summary["before"] = p.peers("attached-peers")
        if args.scenario.startswith("old-"):
            compatibility(p, text, args.scenario)
            summary["after"] = p.peers("compatible-peers")
            lab.require(summary["after"] == summary["before"], "Compatibility session changed")
        else:
            summary["after"] = recover(p, summary["before"], shell, args.scenario)
        p.remote("sh", "-ec", "test -f plain/sample.rs && test ! -s plain/sample.rs")
        p.status("after", True)
        p.builds("final-binaries", expected)
        summary["passed"] = True
    except (Exception, KeyboardInterrupt, SystemExit) as error:
        summary["error"] = f"{type(error).__name__}: {error}"
        if p:
            try:
                p.expect("failure")
            except Exception as capture:
                summary["capture_error"] = str(capture)
    finally:
        if device:
            try:
                devices.destroy(folder, device)
                summary["cleanup"] = "destroyed"
            except (Exception, KeyboardInterrupt, SystemExit) as error:
                summary.update(passed=False, cleanup="failed", cleanup_error=str(error))
        else:
            summary["cleanup"] = "inspect " + profile if folder.exists() else "no active profile"
        summary["frames"] = (p.seq if p else 0) + int((report / "offline.txt").exists())
        (report / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
        print(json.dumps(summary), flush=True)
    return 0 if summary["passed"] else 1


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    raise SystemExit(main())
