"""Run on the isolated Linux amd64 lab host, serially, with README.md's RUN/herdr.

    python3 scripts/server-lab/local_workbench.py "$RUN" --revision "$REV" --scenario forward

Each invocation owns a new full device. Keep local-workbench-*/ private.
The operator supplies revision and retains the build diff. After forced termination
inspect full/device.json before using devices.py destroy RUN full.
"""

import argparse
import json
from pathlib import Path
import re
import signal
import tempfile
import time

import continuity
import devices
import lifecycle as lab
import workbench as wb


NAMES = ("a one", "b'two", "c$HOME")
OTHER = "/home/tester/plain"
SESSION = lab.TMUX_SESSION
SCENARIOS = ("light", "transparent", "forward", "reverse", "single", "edit", "refresh", "switch")


def background(raw, marker):
    """Read tmux SGR background at an ASCII token, including inherited colors."""
    bg = None
    for part in re.split(r"(\x1b\[[0-9;]*m)", raw):
        if marker in part:
            return bg
        if not part.startswith("\x1b[") or not part.endswith("m"):
            continue
        codes = iter(int(n or 0) for n in part[2:-1].split(";"))
        for code in codes:
            if code in (0, 49):
                bg = None
            elif code in (38, 48, 58):
                mode = next(codes)
                color = [next(codes) for _ in range(3 if mode == 2 else 1)]
                if code == 48:
                    bg = color
            elif 40 <= code <= 47 or 100 <= code <= 107:
                bg = [code]
    raise lab.HarnessError(f"No styled token {marker}")


class Local(wb.Workbench):
    # Both tmux and Herdr run as tester in the verified guest. The inherited
    # remote() is docker exec there. Never use the root client tmux socket.
    def tmux(self, *args):
        return self.remote("tmux", *args)

    def send(self, *keys):
        self.tmux("send-keys", "-t", SESSION, *keys)

    def expect(self, stage, *patterns, absent=(), timeout=15):
        start = time.monotonic()
        while True:
            raw = self.tmux("capture-pane", "-ep", "-t", SESSION)
            text = wb.CSI.sub("", raw)
            missing = [s for s in patterns if not re.search(s, text)]
            unexpected = [s for s in absent if re.search(s, text)]
            elapsed = time.monotonic() - start
            if not (missing or unexpected) or elapsed >= timeout:
                self.seq += 1
                stem = f"{self.seq:02}-{stage}"
                (self.report / (stem + ".ansi")).write_text(raw + "\n")
                (self.report / (stem + ".txt")).write_text(text + "\n")
                self.log(stage, frame=stem + ".txt", elapsed=elapsed,
                         missing=missing, unexpected=unexpected)
                lab.require(not (missing or unexpected),
                            f"{stem}: missing {missing}, unexpected {unexpected}")
                return text
            time.sleep(.15)

    def frame(self, stage, *markers, timeout=20):
        return self.expect(stage, *map(re.escape, markers), timeout=timeout)

    def open_reader(self):
        text = self.expect("files-ready", wb.TABS, wb.NAME)
        self.hit(text, r"sample\.rs")
        return self.expect("reader", "Read only", "Ln 1, Col 1 ", "Rust", "UTF-8",
                           "1 │fn main", "row010", "中文", "🙂", "Find")

    def snapshot(self, stage):
        status = json.loads(self.remote("herdr", "status", "--json"))
        state = dict(status=status, workspaces=json.loads(self.remote("herdr", "workspace", "list")),
                     panes=json.loads(self.remote("herdr", "pane", "list")),
                     repo=continuity.inventory(self.remote, devices.REPO),
                     plain=continuity.inventory(self.remote, OTHER))
        (self.report / (stage + ".json")).write_text(json.dumps(state, indent=2) + "\n")
        lab.require(status["target"]["host"] == "local", "Unexpected non-local target")
        lab.require(status["server"]["running"] is True, "Local service unavailable")
        lab.require(status["server"]["version"] == status["client"]["version"],
                    "Local server and client versions differ")
        return state

    def prepare_local(self, scenario):
        theme = "catppuccin-latte" if scenario == "light" else "catppuccin"
        config = f'onboarding = false\n[theme]\nname = "{theme}"\nauto_switch = false\n'
        if scenario == "transparent":
            config += '[theme.custom]\nsidebar_bg = "reset"\npanel_bg = "reset"\n'
        (self.report / "config.toml").write_text(config)
        self.remote("sh", "-ec", """
            set -C
            for d in .herdr/config .herdr-dev/config; do
                mkdir -p "$d"
                printf %s "$1" > "$d/config.toml"
            done
            printf %s "$2" > repo/sample.rs
            printf 'untouched' > plain/sample.rs
            mkdir repo/sub
            touch repo/sub/keep plain/onlyB
            shift 2
            cd repo
            touch -- "$@"
        """, "sh", config, wb.document(), *NAMES)
        self.digest("initial", wb.document())
        self.remote("env", "USER=tester", "LOGNAME=tester", "SHELL=/bin/bash",
                    "LANG=C.UTF-8", "tmux", "-u", "new-session", "-d", "-s", SESSION,
                    "-x", "180", "-y", "44", "-c", devices.REPO,
                    "exec env COLORTERM=truecolor herdr")
        self.expect("native", re.escape(self.device["alias"]) + ":", timeout=30)
        for label, root in (("LabA", devices.REPO), ("LabB", OTHER)):
            result = json.loads(self.remote("herdr", "workspace", "create", "--cwd", root,
                                            "--label", label, "--no-focus"))["result"]
            self.log(label, workspace=result["workspace"]["workspace_id"],
                     pane=result["root_pane"]["pane_id"], root=root)
        for label, root in (("LabB", OTHER), ("LabA", devices.REPO)):
            self.focus(label, label + "-focus", label)
            self.send("clear && echo READY-$PWD PID=$$ SHELL=$BASH_VERSION", "Enter")
            self.expect(label + "-shell", rf"READY-{root} PID=\d+ SHELL=\d")
        if scenario in ("forward", "reverse", "single"):
            # A normal interactive Bash command. No key binding or PTY interception.
            self.send("-l", r"""record() { printf '%s\0' "$@" >> /tmp/argv; echo ARGC-$#; }; PS1='LAB> '; clear""")
            self.send("Enter")
            self.expect("shell", "LAB> ")
            self.send("-l", "record ")
            self.expect("pending", "LAB> record")
        self.click(3, 12)
        return self.expect("baseline", wb.TABS, "LabA", "LabB", wb.NAME, "staged.txt",
                           *(r"□ +" + re.escape(n) for n in NAMES))


def drag(p, text, scenario):
    def mark(text, index, modifier, selected, stage):
        x, y = wb.point(text, re.escape(NAMES[index]))
        p.send("-l", f"\033[<{modifier};{x};{y}M\033[<{modifier};{x};{y}m")
        return p.expect(stage, *(("■" if i in selected else "□") + " +" + re.escape(n)
                                 for i, n in enumerate(NAMES)), absent=("Read only",))

    names = NAMES
    if scenario == "single":
        names = NAMES[1:2]
    else:
        a, b = (0, 2) if scenario == "forward" else (2, 0)
        text = mark(text, a, 16, {a}, "ctrl")
        text = mark(text, b, 16, {a, b}, "ctrl-add")
        text = mark(text, b, 16, {a}, "ctrl-remove")
        text = mark(text, a, 16, set(), "ctrl-clear")
        text = mark(text, a, 16, {a}, "ctrl-anchor")
        text = mark(text, b, 4, {0, 1, 2}, "shift-range")
    x, y = wb.point(text, re.escape(NAMES[1]))
    target, row = wb.point(text, "LAB> record")
    p.send("-l", f"\033[<0;{x};{y}M\033[<32;{target};{row}M")
    p.expect("dragging", "LAB> record", absent=("ARGC-", "LAB> record .*/home/"))
    p.send("-l", f"\033[<0;{target};{row}m")
    p.expect("dropped", "LAB> record .*" + devices.REPO + "/", absent=("ARGC-", "Read only"))
    # A suffix on the same input line is an ordering barrier before explicit Enter.
    p.click(target, row + 2)
    p.send("-l", " ENDARG")
    p.expect("before-enter", "LAB> record .*ENDARG", absent=("ARGC-",))
    p.remote("test", "!", "-e", "/tmp/argv")
    paths = [devices.REPO + "/" + n for n in names] + ["ENDARG"]
    p.send("Enter")
    p.expect("executed", f"ARGC-{len(paths)}")
    actual = bytes.fromhex(p.remote("od", "-An", "-v", "-tx1", "/tmp/argv"))
    p.log("argv", expected=paths, actual_hex=actual.hex())
    lab.require(actual == b"".join(s.encode() + b"\0" for s in paths),
                "Bash argument boundaries or tree order differ")


def switch(p):
    # Only the header Save is followed by Find and the close button.
    header_save = r"\bSave(?= +(?:⌕ +)?Find +×)"
    text = p.open_reader()
    p.hit(text, "Read only")
    p.expect("editing", "Editing")
    p.send("End", "LOCALDRAFT")
    p.expect("dirty", r"\{\}LOCALDRAFT", "● .*sample")
    p.focus("LabB", "another-root", "onlyB")
    text = p.expect("protected", "onlyB", "LOCALDRAFT", "Editing", absent=("staged.txt",))
    p.hit(text, header_save)
    p.expect("wrong-root-blocked", "Save failed", "LOCALDRAFT", "Editing")
    lab.require(p.remote("cat", OTHER + "/sample.rs") == "untouched",
                "Draft overwrote the other workspace")
    p.digest("unsaved", wb.document())
    p.focus("LabA", "original-root", "staged.txt")
    text = p.expect("retained", "LOCALDRAFT", "● .*Save", absent=("onlyB",))
    p.hit(text, header_save)
    p.expect("saved-original", "Saved", "LOCALDRAFT")
    p.digest("original-only", wb.document().replace("{}", "{}LOCALDRAFT", 1))


def theme(p, scenario):
    text = p.open_reader()
    raw = (p.report / f"{p.seq:02}-reader.ansi").read_text()
    bg = background(raw, "row010")
    p.log("theme", scenario=scenario, row010_background=bg)
    expected = [239, 241, 245] if scenario == "light" else None
    lab.require(bg == expected, f"Expected {expected} reader background, got {bg}")
    p.hit(text, "Find")
    p.expect("find", "Find…")
    p.send("RailNeedle")
    p.expect("hit", "1/1", "Ln 61, Col 4 ")
    p.send("Escape")
    text = p.expect("dismissed", "Ln 61, Col 4 ", absent=("1/1",))
    p.hit(text, "Rust")
    p.expect("menu", "Select Language", "Auto Detect", "Plain Text")


def exercise(p, scenario):
    text = p.prepare_local(scenario)
    before = p.snapshot("before")
    if scenario in ("light", "transparent"):
        theme(p, scenario)
    elif scenario in ("forward", "reverse", "single"):
        drag(p, text, scenario)
    elif scenario == "switch":
        switch(p)
    elif scenario == "edit":
        wb.edit(p, text)
    else:
        wb.refresh(p, text)
    after = p.snapshot("after")
    lab.require(before["plain"] == after["plain"], "Other workspace changed")
    if scenario not in ("edit", "refresh", "switch"):
        # Git can refresh its own index while the tree is open. Keep the full
        # inventories on disk, comparing only the user-visible working tree.
        def tree(state):
            return sorted(line for line in state["repo"]
                          if not re.search(r" (?:\./)?\.git(?:/|$)", line))

        lab.require(tree(before) == tree(after), "Unexpected repository mutation")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--scenario", required=True, choices=SCENARIOS)
    args = parser.parse_args()
    devices.validate_run(args.run)
    report = Path(tempfile.mkdtemp(prefix="local-workbench-", dir=args.run))
    print(report, flush=True)
    summary = dict(scenario=args.scenario, revision=args.revision, passed=False, cleanup="pending")
    folder = args.run / "full"
    device = p = None
    try:
        device = devices.create(folder)
        devices.verify(folder, device)
        summary.update(alias=device["alias"], version=device["version"], sha256=device["sha256"])
        lab.require(lab.sha256(args.run / "herdr") == device["sha256"], "Build mismatch")
        p = Local(None, device, report)
        exercise(p, args.scenario)
        summary["passed"] = True
    except (Exception, SystemExit, KeyboardInterrupt) as error:
        summary["error"] = f"{type(error).__name__}: {error}"
        if p:
            for capture in (lambda: p.expect("failure"), lambda: p.snapshot("failure")):
                try:
                    capture()
                except (Exception, SystemExit) as exc:
                    p.log("capture-error", reason=str(exc))
    finally:
        if device is not None:
            try:
                devices.destroy(folder, device)
                summary["cleanup"] = "destroyed"
            except (Exception, SystemExit, KeyboardInterrupt) as error:
                summary.update(passed=False, cleanup="failed", cleanup_error=str(error))
        else:
            summary["cleanup"] = "inspect full" if folder.exists() else "no active profile"
        summary["frames"] = p.seq if p else 0
        (report / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
        print(json.dumps(summary), flush=True)
    return 0 if summary["passed"] else 1


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    raise SystemExit(main())
