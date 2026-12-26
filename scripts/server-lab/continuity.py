"""0050.01 native SSH baseline. Run only on the isolated Linux amd64 builder.

Prepare herdr-lab:linux and a private absolute RUN containing RUN/herdr as in
README.md. Use the 953c60c5 release-mode build for the original baseline.
Keep the build log and source diff separately. The revision is operator supplied.

    python3 scripts/server-lab/continuity.py "$RUN" --revision 953c60c5
    python3 scripts/server-lab/continuity.py "$RUN" --revision 953c60c5 --direction upload
    python3 scripts/server-lab/continuity.py "$RUN" --revision "$REV" --large
    python3 scripts/server-lab/continuity.py "$RUN" --revision "$REV" --large --direction upload

--large requires two successful completions and matching hashes and sizes.
It uses an 8 MiB binary, a 1024 KiB/s ceiling and a 150 s transfer window.
By default both files must land while B is visible. With --scenario early
the first file must make further progress after returning to A.

Repeat with --scenario early to return during the expected first-file window.
Use --scenario hide or root for controls (hide only, or cd in the original PTY).
Use --scenario cancel with either direction to cancel the active batch in A.
Check cancel_verified for cleanup and cancel_history_retained for the later A→B→A.
Run serially. Each invocation creates a fresh full device and disposable client.
After interruption inspect RUN/full/device.json before devices.py destroy RUN full.

Read continuity-*/events.jsonl in order alongside the numbered 130x40 frames.
Without --large, exit 0 means observations were collected, including possible product failures.
Compare summary.json with the frames, especially the two marked rows before
approval, active/queued rows, B's directory, and history after returning to A.
Missing files at the sampling deadline do not prove permanent cancellation.
Keep raw evidence private. No handoff, reconnect or internal token tracing here.
"""

import argparse
import json
from pathlib import Path
import re
import tempfile
import time

import devices
import lifecycle as lab
from single_ssh import create_client


A = "/home/tester/aa"
B = "/home/tester/bb"
LOCAL = "/tmp/io"
FILES = ("a.bin", "b.txt")
RATE = 16
SIZE = 128 * 1024
LARGE_SIZE = 8 * 1024 * 1024
SECOND = "second\n"


class Probe:
    large = False

    def __init__(self, client, device, report):
        self.client = client
        self.device = device
        self.report = report
        self.start = time.monotonic()
        self.seq = 0
        self.panes = {}

    def log(self, stage, **data):
        event = dict(stage=stage, seconds=round(time.monotonic() - self.start, 3), **data)
        with (self.report / "events.jsonl").open("a") as stream:
            print(json.dumps(event, ensure_ascii=False), file=stream)

    def local(self, *args):
        return lab.client_exec(self.client, *args).stdout.strip()

    def remote(self, *args):
        # Independent observer inside the verified guest. No transfer via exec.
        return lab.command("docker", "exec", "-u", "tester", "-e", "HOME=/home/tester",
                           "-w", "/home/tester", self.device["id"], *args).stdout.strip()

    def send(self, *keys):
        lab.send_keys(self.client, *keys)

    def click(self, x, y):
        self.send("-l", f"\033[<0;{x};{y}M\033[<0;{x};{y}m")
        time.sleep(.25)

    def frame(self, stage, *markers, timeout=20):
        deadline = time.monotonic() + timeout
        while True:
            text = lab.tmux_exec(self.client, "capture-pane", "-p", "-t", lab.TMUX_SESSION)
            missing = [s for s in markers if s not in text]
            if not missing or time.monotonic() >= deadline:
                self.seq += 1
                name = f"{self.seq:02}-{stage}.txt"
                (self.report / name).write_text(text)
                self.log(stage, frame=name, missing=missing)
                lab.require(not missing, f"{name} missing {missing}")
                return text
            time.sleep(.15)

    def focus(self, label, stage, *markers):
        text = self.frame(stage + "-from", label)
        hits = [(line.index(label) + 1, i) for i, line in enumerate(text.splitlines(), 1)
                if label in line[:27]]
        lab.require(len(hits) == 1, f"Ambiguous sidebar target {label}")
        self.click(*hits[0])
        return self.frame(stage, *markers)

    def status(self, stage, running):
        result = lab.remote_status(self.client, self.device["alias"], self.report, stage)
        lab.require(result["returncode"] == 0, f"See {stage}.json")
        server = result["data"]["server"]
        lab.require(server["running"] is running, f"Unexpected service state at {stage}")
        if running:
            lab.require(server["capabilities"]["workspace_files"]["files"], "Missing Files")
            self.log(stage, version=server["version"],
                     panes=json.loads(self.remote("herdr", "pane", "list")),
                     workspaces=json.loads(self.remote("herdr", "workspace", "list")),
                     processes={label: json.loads(self.remote(
                         "herdr", "pane", "process-info", "--pane", pane))
                         for label, pane in self.panes.items()})

    def attach(self, run, revision):
        alias = self.device["alias"]
        rate = 1024 if self.large else RATE
        lab.copy_client_material(self.client, run / "full")
        lab.client_copy(self.client, run / "herdr", lab.CLIENT_BINARY)
        self.local("sh", "-ec", """
            chmod 755 /usr/local/bin/herdr
            for d in /root/.herdr/config /root/.herdr-dev/config; do
                mkdir -p "$d"
                cp /root/.config/herdr/config.toml "$d/config.toml"
            done
            mkdir /tmp/io
        """)
        lab.require(self.local("ssh", alias, "hostname") == alias, "Wrong SSH guest")
        digest = self.local("sha256sum", lab.CLIENT_BINARY).split()[0]
        remote = self.remote("sha256sum", lab.CLIENT_BINARY).split()[0]
        self.log("build", declared_revision=revision, client_sha256=digest, server_sha256=remote,
                 client_version=self.local("herdr", "--version"), server_version=self.device["version"],
                 alias=alias, device=self.device["id"], client=self.client, rate_kib_s=rate)
        lab.require(digest == remote == self.device["sha256"], "Binary mismatch")
        self.status("before", False)
        # Start in the empty destination so Download's default Save to is exact.
        lab.start_tmux(self.client, f"cd {LOCAL} && HERDR_TRANSFER_KIB_PER_SECOND={rate} "
                                    f"herdr --remote {alias}")
        self.frame("attached", alias + ":")
        self.remote("mkdir", A, B)
        self.remote("sh", "-ec", f"cd {A}; touch mark1 mark2; touch {B}/onlyB")
        for label, root in (("LabA", A), ("LabB", B)):
            result = json.loads(self.remote("herdr", "workspace", "create", "--cwd", root,
                                            "--label", label, "--no-focus"))["result"]
            self.panes[label] = result["root_pane"]["pane_id"]
            self.log(label, workspace=result["workspace"]["workspace_id"],
                     pane=self.panes[label], root=root)
        for label, root in (("LabB", B), ("LabA", A)):
            self.focus(label, label + "-focus", label)
            self.send('echo PID=$$ TTY=$(tty) ROOT=$PWD', "Enter")
            self.frame(label + "-pty", "TTY=/dev/pts/", "ROOT=" + root)
        self.status("connected", True)

    def marks(self, text):
        result = {}
        for name in ("mark1", "mark2"):
            hits = re.findall(r"([■□])\s+" + name + r"\b", text)
            lab.require(len(hits) == 1, f"Missing or ambiguous checkbox for {name}")
            result[name] = hits[0] == "■"
        return result

    def select(self, upload):
        self.click(3, 12)
        self.frame("files", A, "mark1", "mark2", "Transfers")
        self.click(31, 2)
        self.send("Home")
        if not upload:
            self.send("Down", "Down")
        self.send("m", "Down", "m")
        time.sleep(.35)
        before = self.marks(self.frame("marked"))
        lab.require(all(before.values()), "Could not mark both files")
        self.focus("LabB", "selection-B", B, "onlyB")
        after = self.marks(self.focus("LabA", "selection-A", A, "mark1", "mark2"))
        self.log("selection", before=before, after=after)
        self.click(31, 2)
        if not upload:
            # Clear only the observed marks, then create a fresh download batch.
            self.send("Home", "Down", "Down")
            for name in ("mark1", "mark2"):
                if after[name]:
                    self.send("m")
                self.send("Down")
            self.send("Home", "m", "Down", "m")
        self.send("t")
        self.frame("list", "Drag from Files", "Drop local files")
        if upload:
            self.send("-l", "\033[200~/tmp/io/a.bin /tmp/io/b.txt\033[201~")
            review = self.frame("review", "Transfers · Upload", "Workspace root",
                                "256 MiB max", "Back", *(f"{LOCAL}/{name}" for name in FILES))
            actions = re.findall(r"\b(Scan|Confirm all) +Back\b", review)
            lab.require(len(actions) == 1, "Unrecognized upload review footer")
            self.log("upload-review", action=actions[0])
            if actions[0] == "Scan":
                self.send("Enter")
                # Scanning may finish between frames. Only a freshly displayed
                # manifest permits the separate approval Enter in exercise().
                small = len(SECOND.encode())
                size = LARGE_SIZE if self.large else SIZE
                # The summary's quota suffix can be clipped in the split dock.
                self.frame("scanned", "Transfers · Upload", "Workspace root", "Confirm all",
                           f"2 items · {size + small} B", f"a.bin · {size} B", f"b.txt · {small} B")
        else:
            self.send("d")
            self.frame("review", "Save to", LOCAL, "2 items", *FILES)
        return after

    def history(self, stage):
        text = self.frame(stage + "-view")
        # Active batches replace Upload/Download with Cancel.
        if "Refresh" not in text or "Back" not in text:
            self.click(31, 2)
            self.send("t")
        text = self.frame(stage, "Refresh", "Back")
        rows = [line for line in text.splitlines()
                if re.search(r"[✓×–?○↑↓]\s+(a\.bin|b\.txt)\b", line)]
        self.log(stage + "-rows", rows=rows)
        return rows


class LargeProbe(Probe):
    large = True

    def frame(self, stage, *markers, timeout=20):
        # Root headers can be abbreviated. Match the unique Files entries
        # and corroborate the corresponding shell's cwd in the guest.
        if not markers or markers[0] not in (A, B):
            return super().frame(stage, *markers, timeout=timeout)
        root = markers[0]
        label, entry = ("LabA", "mark1") if root == A else ("LabB", "onlyB")
        text = super().frame(stage, entry, *markers[1:], timeout=timeout)
        pane = self.panes[label]
        info = json.loads(self.remote("herdr", "pane", "process-info", "--pane", pane))
        process = info["result"]["process_info"]
        cwd = self.remote("readlink", f"/proc/{process['shell_pid']}/cwd")
        self.log(stage + "-root", pane=pane, cwd=cwd)
        lab.require(process["pane_id"] == pane and cwd == root, "Unexpected pane root")
        return text

    def progress(self, stage, previous, deadline):
        # Resumable transfers may not expose an anonymous destination fd.
        # Match the first task's percentage, never the rate or summary line.
        while time.monotonic() < deadline:
            text = self.frame(stage, "Queued", *FILES, timeout=3)
            match = re.search(r"[↑↓] +a\.bin +(\d+)%", text)
            if match and previous < int(match[1]) < 100:
                self.log(stage + "-percent", percent=int(match[1]))
                return int(match[1])
            time.sleep(.35)
        raise lab.HarnessError("No advancing first-file progress")


def inventory(execute, directory):
    # Include dotfiles and unexpected entries. Sources and targets use fixed ASCII names.
    listing = execute("sh", "-ec", """
        cd "$1"
        find . -mindepth 1 -printf '%y %s %P\n' | sort
        find . -type f -exec sha256sum {} +
    """, "sh", directory)
    return listing.splitlines()


def partials(execute, directory):
    # Linux PendingFile uses O_TMPFILE. A directory listing alone misses live writes.
    return execute("sh", "-ec", """
        for fd in /proc/[0-9]*/fd/*; do
            case "$(readlink "$fd" || :)" in
                "$1"/'#'*' (deleted)') stat -Lc '%s %i %n' "$fd" || : ;;
            esac
        done
    """, "sh", directory).splitlines()


def exercise(p, direction, scenario):
    upload = direction == "upload"
    source, src, target, dst = ((p.local, LOCAL, p.remote, A) if upload else
                                (p.remote, A, p.local, LOCAL))
    large = getattr(p, "large", False)
    if large:
        source("sh", "-ec", """
            cd "$1"
            head -c "$2" /dev/urandom > a.bin
            printf '%s' "$3" > b.txt
        """, "sh", src, str(LARGE_SIZE), SECOND)
    else:
        source("sh", "-ec", """
            cd "$1"
            printf 'first\n' > a.bin
            truncate -s "$2" a.bin
            printf '%s' "$3" > b.txt
        """, "sh", src, str(SIZE), SECOND)
    expected = {name: source("sha256sum", f"{src}/{name}").split()[0] for name in FILES}
    original = inventory(source, src)
    other = inventory(p.remote, B)
    initial = inventory(target, dst)
    p.log("fixtures", direction=direction, scenario=scenario, expected=expected,
          source=original, destination=initial, B=other)
    selected = p.select(upload)
    p.send("Enter")
    started = time.monotonic()
    deadline = started + (150 if large else SIZE / (RATE * 1024) + 7)
    if large:
        first = p.progress("approved", 0, deadline)
        opened = partials(target, dst)
    else:
        p.frame("approved", "active", "Queued", *FILES)
        while True:
            opened = partials(target, dst)
            if any(0 < int(row.split()[0]) < SIZE for row in opened):
                break
            lab.require(time.monotonic() - started < SIZE / (RATE * 1024),
                        "No partial first file observed. Check /proc visibility and O_TMPFILE")
            time.sleep(.15)
    p.log("in-flight", open_files=opened, destination=inventory(target, dst))
    p.frame("progress", "Queued" if large else "active")
    hidden = scenario in ("hide", "root")
    if scenario == "cancel":
        p.frame("cancel-ready", "Cancel batch", "Queued", "a.bin", "b.txt", timeout=2)
        p.send("x")
        p.log("cancel-request", key="x")
    elif not hidden:
        p.focus("LabB", "transfer-B", B, "onlyB")
    else:
        p.click(3, 12)
        if scenario == "root":
            p.send(f"cd {B} && echo CHANGED-$PWD", "Enter")
            p.frame("changed", "CHANGED-" + B)
        else:
            p.frame("hidden", "ROOT=" + A)
    away = inventory(target, dst)
    p.log("after-cancel" if scenario == "cancel" else "away",
          elapsed=time.monotonic() - started, destination=away,
          open_files=partials(target, dst))
    if scenario == "early":
        p.focus("LabA", "early-return", A, "mark1")
        p.history("early-history")
        if large:
            resumed = p.progress("returned-progress", first, deadline)
            p.progress("advancing", resumed, deadline)
    last = away
    changed = sorted(away) != sorted(initial)
    while time.monotonic() < deadline:
        current = inventory(target, dst)
        if sorted(current) != sorted(last):
            changed = True
            p.log("destination-change", destination=current)
            last = current
            p.frame("destination-change")
        if all(any(line.endswith(" ./" + name) for line in current) for name in FILES):
            break
        time.sleep(.5)
    time.sleep(.5)
    p.frame("settled")
    settled = inventory(target, dst)
    pending = partials(target, dst)
    p.log("deadline-or-completion", destination=settled, open_files=pending)
    if scenario == "late":
        p.focus("LabA", "late-return", A, "mark1")
    elif hidden:
        p.click(3, 12)
        p.frame("reopened", B if scenario == "root" else A,
                "onlyB" if scenario == "root" else "mark1")
    rows = p.history("history")
    if scenario == "root":
        p.click(3, 12)
        p.send(f"cd {A} && echo BACK-$PWD", "Enter")
        p.frame("back", "BACK-" + A)
        p.click(3, 12)
        p.frame("original", A, "mark1")
    else:
        p.focus("LabB", "history-B", B, "onlyB")
        p.focus("LabA", "history-A", A, "mark1")
    returned = p.history("history-return")
    p.status("after", True)
    final = inventory(target, dst)
    actual = {name: next((line.split()[0] for line in final if line.endswith(" ./" + name)), None)
              for name in FILES}
    result = dict(direction=direction, scenario=scenario, selection_after_return=selected,
                expected=expected, actual=actual, matches={k: actual[k] == v for k, v in expected.items()},
                away=away, settled=settled, destination=final,
                remaining_open=partials(target, dst), history=rows,
                history_after_return=returned, source_unchanged=inventory(source, src) == original,
                B_unchanged=inventory(p.remote, B) == other)
    if large:
        def complete(entries):
            return len(entries) == 2 and all(
                any(re.search(r"✓ +" + re.escape(name) + r" +(Complete|Done)\b(?! ×)", row)
                    for row in entries) for name in FILES)

        sizes = {"a.bin": LARGE_SIZE, "b.txt": len(SECOND.encode())}
        additions = [f"f {size} {name}" for name, size in sizes.items()]
        additions.extend(f"{digest}  ./{name}" for name, digest in expected.items())
        wanted = sorted(initial + additions)
        checks = dict(source=all(line in original for line in additions) and result["source_unchanged"],
                      in_flight_at_B=sorted(away) == sorted(initial),
                      settled=sorted(settled) == wanted, destination=sorted(final) == wanted,
                      history=complete(rows), returned_history=complete(returned),
                      B_unchanged=result["B_unchanged"], cleaned=not pending and not result["remaining_open"])
        result.update(large=True, expected_sizes=sizes, source=original, checks=checks,
                      large_verified=all(checks.values()))
    if scenario == "cancel":
        def cancelled(entries):
            return len(entries) == 1 and bool(re.search(r"– +a\.bin +Cancelled\b", entries[0]))

        result["cancel_history_retained"] = cancelled(returned)
        result["cancel_verified"] = (
            cancelled(rows) and (not returned or cancelled(returned))
            and not changed and sorted(initial) == sorted(settled) == sorted(final)
            and not pending and not result["remaining_open"]
            and result["source_unchanged"] and result["B_unchanged"]
        )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("run", type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--large", action="store_true", help="Verify an 8 MiB SSH batch across A→B→A")
    parser.add_argument("--direction", choices=("download", "upload"), default="download")
    parser.add_argument("--scenario", choices=("early", "late", "hide", "root", "cancel"),
                        default="late")
    args = parser.parse_args()
    if args.large and args.scenario not in ("early", "late"):
        parser.error("--large supports --scenario early or late")
    devices.validate_run(args.run)
    report = Path(tempfile.mkdtemp(prefix="continuity-", dir=args.run))
    print(report, flush=True)
    folder = args.run / "full"
    device = devices.create(folder)
    try:
        devices.verify(folder, device)
        probe = LargeProbe if args.large else Probe
        p = probe(create_client(device), device, report)
        try:
            p.attach(args.run, args.revision)
            summary = exercise(p, args.direction, args.scenario)
            (report / "summary.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n")
            if args.large:
                lab.require(summary["large_verified"], f"Large batch failed: {summary['checks']}")
        except Exception as error:
            p.log("error", reason=str(error))
            p.frame("failure")
            raise
    finally:
        # devices.destroy validates the full ID, label and mounts of linked probe clients.
        devices.destroy(folder, device)


if __name__ == "__main__":
    main()
