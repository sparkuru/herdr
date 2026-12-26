"""Native SSH Workspace acceptance. Run serially on the isolated Linux lab host.

Prepare herdr-lab:linux and a private absolute RUN with RUN/herdr per README.md.
    python3 scripts/server-lab/workbench.py "$RUN" --revision "$REV" --scenario navigation
One fresh full device and client per invocation. Keep workbench-*/ private.
Revision is operator supplied. Preserve the build log and dirty diff separately.
Exit zero requires all conditions for this scenario AND successful reclamation.
After forced interruption inspect full/device.json before devices.py destroy RUN full.
"""

import argparse
import hashlib
import json
from pathlib import Path
import re
import signal
import tempfile
import time
import unicodedata

import continuity
import devices
import lifecycle as lab
import probe


NAME = "sample.rs"
PATH = f"{devices.REPO}/{NAME}"
CSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
TABS = r"Files +Search +Git +[◇◆] *↻"
MARK = r"■ +staged\.txt"


def document():
    rows = [f"// row{i:03d}" for i in range(1, 161)]
    rows[0] = "fn main() {}"
    rows[1] = "// 中文\t🙂 e\u0301"
    rows[2] = ""
    rows[8] = "// wrap" + "x" * 210 + "tail"
    rows[60] = "// RailNeedle"
    rows[80] = "// FirstBeacon"
    rows[130] = "// LastBeacon"
    return "\n".join(rows) + "\n"


def point(text, pattern):
    """Return one-based SGR coordinates for a unique visible target."""
    hits = []
    for y, row in enumerate(text.splitlines(), 1):
        for match in re.finditer(pattern, row):
            prefix = row[:match.start()]
            x = 1 + sum(2 if unicodedata.east_asian_width(c) in "WF" else 1
                        for c in prefix if not unicodedata.combining(c))
            hits.append((x, y))
    lab.require(len(hits) == 1, f"Expected one {pattern!r}, found {hits}")
    return hits[0]


class Workbench(continuity.Probe):
    def expect(self, stage, *patterns, absent=(), timeout=12):
        """Check positive and negative conditions on the same actual styled frame."""
        deadline = time.monotonic() + timeout
        start = time.monotonic()
        while True:
            raw = lab.tmux_exec(self.client, "capture-pane", "-ep", "-t", lab.TMUX_SESSION)
            text = CSI.sub("", raw)
            missing = [s for s in patterns if not re.search(s, text)]
            unexpected = [s for s in absent if re.search(s, text)]
            if not (missing or unexpected) or time.monotonic() >= deadline:
                self.seq += 1
                stem = f"{self.seq:02}-{stage}"
                (self.report / (stem + ".ansi")).write_text(raw)
                (self.report / (stem + ".txt")).write_text(text)
                self.log(stage, frame=stem + ".txt", missing=missing, unexpected=unexpected,
                         elapsed=round(time.monotonic() - start, 3))
                lab.require(not (missing or unexpected),
                            f"{stem}: missing {missing}, unexpected {unexpected}")
                return text
            time.sleep(.15)

    def hit(self, text, pattern, offset=0):
        x, y = point(text, pattern)
        self.log("click", target=pattern, x=x + offset, y=y)
        self.click(x + offset, y)

    def resize(self, width, height):
        lab.tmux_exec(self.client, "resize-window", "-t", lab.TMUX_SESSION,
                      "-x", str(width), "-y", str(height))
        self.log("resize", width=width, height=height)
        self.expect("resized", rf"\A.{{{width}}}\n")

    def digest(self, stage, expected):
        actual = self.remote("sha256sum", PATH).split()[0]
        data = expected.encode("utf-8") if isinstance(expected, str) else expected
        wanted = hashlib.sha256(data).hexdigest()
        self.log(stage, expected=wanted, actual=actual)
        lab.require(actual == wanted, f"{stage}: remote bytes differ, see events.jsonl")

    def prepare(self, run, revision, source):
        self.attach(run, revision)
        server = json.loads((self.report / "connected.json").read_text())["server"]
        caps = server["capabilities"]["workspace_files"]
        probe.require(all(caps.get(k) is True for k in ("files", "preview", "git", "search")),
                      f"Missing full-device Workspace capabilities: {caps}")
        self.remote("sh", "-ec", 'set -C; printf %s "$1" > "$2"; mkdir repo/sub; touch repo/sub/keep',
                    "sh", source, PATH)
        self.digest("initial", source)
        self.send("cd ~/repo && clear && echo READY-$PWD", "Enter")
        self.frame("repo-terminal", "READY-" + devices.REPO)
        self.click(3, 12)
        text = self.expect("files", TABS, "LabA", "LabB", NAME, "staged.txt", "Transfers")
        rail = "".join(row[2:3].strip() for row in text.splitlines())
        self.log("activity", rail=rail)
        lab.require("HERDRWORKSPACE" in rail and "SEARCH" not in rail,
                    f"Unexpected vertical activity rail: {rail}")
        return text

    def open_reader(self):
        self.resize(164, 44)
        text = self.expect("wide-files", TABS, NAME, "Transfers")
        self.hit(text, r"sample\.rs")
        return self.expect("reader", r"1 │fn main", "Read only", "Ln 1, Col 1 ",
                           "UTF-8", "Rust", "Find", "中文", "🙂", "tail", r"10 │// row010")


def navigation(p, text):
    p.hit(text, r"□(?= +staged\.txt)")
    text = p.expect("checked", MARK)
    p.hit(text, "Search")
    p.expect("search", r"Search\.\.\.", r"Aa +ab +\.\*", absent=("Transfers",))
    p.send("-l", "RemoteDemo")
    text = p.expect("results", "4 lines in 3 files", "RemoteDemo edited")
    p.hit(text, r"Git(?= +[◇◆])")
    text = p.expect("git", r"Staged \(1\)", r"Changes \(", "staged.txt", "README.md",
                    absent=("Transfers",))
    p.hit(text, "Files")
    p.expect("files-restored", MARK, "Transfers")
    p.click(3, 12)
    p.expect("hidden", "READY-" + devices.REPO, absent=(TABS, "RemoteDemo"))
    p.send("C-b", "/")
    text = p.expect("shortcut", TABS, "4 lines in 3 files", "RemoteDemo edited")
    p.hit(text, "Clear")
    p.expect("cleared", r"Search\.\.\.", absent=("RemoteDemo edited",))


def search(p, text):
    p.hit(text, "Search")
    p.expect("search", r"Search\.\.\.")
    p.send("-l", "railneedle")
    text = p.expect("case-insensitive", r"61 +// RailNeedle")
    p.hit(text, "Aa(?= +ab)")
    text = p.expect("case-sensitive", "No matches", absent=("RailNeedle",))
    p.hit(text, "Clear")
    p.expect("cleared", r"Search\.\.\.")
    p.send("-l", "RailNeedle")
    text = p.expect("single-result", "1 lines in 1 files", r"61 +// RailNeedle")
    p.hit(text, r"// RailNeedle")
    p.expect("match-reader", "Find", "Read only", r"61 │// RailNeedle", "Ln 61, Col 4 ")


def narrow(p, text):
    x, _ = point(text, "Search")
    p.focus("LabB", "plain", "onlyB")
    plain = p.expect("plain-toolbar", "Files +Search +◇", absent=(r"Search +Git",))
    lab.require(point(plain, "Search")[0] == x, "Search moved outside Git root")
    p.hit(plain, "Search")
    p.expect("plain-search", r"Search\.\.\.")
    p.send("-l", "AbsentToken")
    text = p.expect("plain-empty", "No matches")
    p.hit(text, "Files")
    p.expect("plain-files", "onlyB", "Transfers")
    p.focus("LabA", "return", NAME)
    p.expect("git-restored", TABS, absent=("onlyB",))
    p.resize(86, 24)
    text = p.expect("narrow", r"Files +Search +Git| F +S +G ", NAME)
    p.hit(text, r"Search(?= +Git)|S(?= +G )")
    text = p.expect("narrow-search", r"Search\.\.\.")
    p.hit(text, r"Files(?= +Search)|F(?= +S )")
    text = p.expect("narrow-files", NAME)
    p.hit(text, r"sample\.rs")
    p.expect("narrow-reader", "Find", "Read", r"1 │fn main")
    p.resize(164, 44)
    p.expect("wide-reader", TABS, "Read only", r"1 │fn main", "Ln 1, Col 1 ", "[⣿⠶]")


def reader(p, _):
    text = p.open_reader()
    x, y = point(text, "row005")
    p.click(x, y)
    p.expect("body-click", "Ln 5, Col 4 ", "Read only")
    p.send("-l", f"\033[<65;{x};{y}M")
    text = p.expect("wheel", r"10 │// row010", absent=(r"1 │fn main",))
    p.hit(text, "Find")
    p.expect("find-open", "Find…", "0/0")
    p.send("-l", "Beacon")
    p.expect("find-first", "1/2", "Ln 81, Col 9 ", "FirstBeacon")
    p.send("Enter")
    p.expect("find-next", "2/2", "Ln 131, Col 8 ", "LastBeacon")
    p.send("Escape")
    p.expect("find-closed", "LastBeacon", absent=("2/2",))
    p.send("C-g")
    p.expect("goto", "Line:Column")
    p.send("5:4", "Enter")
    text = p.expect("jumped", "Ln 5, Col 4 ", "row005", "[⣿⠶]")
    x, y = point(text, "row005")
    # Hold before release to distinguish the selected length from copy feedback.
    p.send("-l", f"\033[<0;{x};{y}M\033[<0;{x};{y}m\033[<0;{x};{y}M")
    p.expect("double-click", r"\b6 selected")
    p.send("-l", f"\033[<0;{x};{y}m")
    text = p.expect("word-copy", "Copied")
    gx, gy = point(text, r"\b5 │// row005")
    p.send("-l", f"\033[<0;{gx};{gy}M")
    p.expect("line", r"\b10 selected")
    p.send("-l", f"\033[<32;{x};{gy+2}M")
    p.expect("lines", r"\b30 selected")
    p.send("-l", f"\033[<0;{x};{gy+2}m")
    p.expect("lines-copy", "Copied", "Ln 8, Col 1 ")
    p.send("-l", f"\033[<0;{x+5};{y}M\033[<32;{x};{y}M")
    p.expect("reverse-selection", r"\b5 selected")
    p.send("-l", f"\033[<0;{x};{y}m")
    text = p.expect("reverse-copy", "Copied")
    p.hit(text, "×(?= *┐)")
    p.expect("closed", "READY-" + devices.REPO, absent=("Read only",))
    p.send("echo RESTORED-$PWD", "Enter")
    p.expect("pty-input", "RESTORED-" + devices.REPO)


def scroll(p, _):
    text = p.open_reader()
    # The scrollbar occupies the last interior column. The minimap borders it.
    close_x, top = point(text, "×(?= *┐)")
    _, bottom = point(text, "Read only")
    p.click(close_x - 3, bottom - 1)
    p.expect("map-bottom", "160 │// row160", absent=("fn main",))
    bar = close_x + 1
    p.send("-l", f"\033[<0;{bar};{bottom-2}M\033[<32;{bar};{top+1}M"
                 f"\033[<0;{bar};{top+1}m")
    p.expect("bar-top", "1 │fn main", absent=("row160",))


def menus(p, _):
    text = p.open_reader()
    p.hit(text, "Rust")
    p.expect("languages", "Select Language", "Auto Detect", "Plain Text")
    p.send("-l", "pyth")
    text = p.expect("filtered", "Python", absent=("Plain Text",))
    p.hit(text, "Python")
    text = p.expect("changed", "Python ▾", "Ln 1, Col 1 ", absent=("Rust ▾",))
    p.hit(text, "Python")
    text = p.expect("reopened", "Auto Detect", "✓ Python")
    p.hit(text, "Auto Detect")
    text = p.expect("automatic", "Rust ▾", absent=("Auto Detect",))
    p.hit(text, "UTF-8")
    p.expect("encodings", "Encoding…", "Decode UTF-8", "Save as UTF-16LE BOM")
    p.send("Escape")
    p.expect("dismissed", "UTF-8 ▾", "Read only", absent=("Decode UTF-8",))
    p.digest("menu-invariant", document())


def encoding(p, _):
    text = p.open_reader()
    p.hit(text, "Read only")
    p.expect("bom", "Editing", "UTF-8 BOM ▾")
    p.send("End")
    p.send("-l", "!")
    text = p.expect("modified", r"\{\}!", "● .*sample")
    p.hit(text, " Save ")
    text = p.expect("saved", "Saved", "UTF-8 BOM ▾")
    value = document().replace("{}", "{}!", 1).replace("\n", "\r\n")
    p.digest("bom-crlf", "\ufeff" + value)
    p.hit(text, "UTF-8 BOM")
    text = p.expect("conversion", "Save as UTF-16LE BOM")
    p.hit(text, "Save as UTF-16LE BOM")
    p.expect("pending", "UTF-16LE BOM ▾", "● .*sample", absent=("Decode UTF",))
    p.digest("before-conversion", "\ufeff" + value)
    p.send("C-s")
    p.expect("converted", "Saved", "UTF-16LE BOM ▾")
    p.digest("utf16-crlf", ("\ufeff" + value).encode("utf-16-le"))


def replace(p, _):
    text = p.open_reader()
    p.hit(text, "Read only")
    p.expect("editing", "Editing")
    p.send("C-f")
    text = p.expect("find", "Find…", "0/0")
    p.hit(text, r"\.\*(?= +0/0)")
    p.send("-l", "row00[45]")
    text = p.expect("regex", "[12]/2", "row004", "row005")
    p.hit(text, "▸(?= +row00)")
    text = p.expect("replace", "Replace…", " All ")
    p.hit(text, "Replace…")
    p.send("-l", "Updated")
    text = p.expect("replacement", "Updated", " All ")
    p.hit(text, " All ")
    p.expect("all", "0/0", "● .*sample")
    p.send("Escape")
    p.expect("find-closed", absent=("Replace ",))
    p.send("C-g")
    p.expect("goto", "Line:Column")
    p.send("4:1", "Enter")
    p.expect("changed", "4 │// Updated", "5 │// Updated")
    p.send("C-z")
    p.expect("undo-all", "4 │// row004", "5 │// row005", absent=("Updated",))
    p.digest("undo-invariant", document())


def edit(p, _):
    text = p.open_reader()
    p.hit(text, "Read only")
    p.expect("editing", "Editing", "Save")
    p.send("End")
    p.send("-l", "!")
    p.expect("dirty", r"main\(\) \{\}!", "● .*sample")
    p.send("C-z")
    p.expect("undo", "fn main", absent=(r"\{\}!",))
    p.send("C-y")
    p.expect("redo", r"\{\}!")
    p.send("C-s")
    p.expect("saved", "Saved", "Editing", absent=("● .*sample",))
    saved = document().replace("{}", "{}!", 1)
    p.digest("saved-bytes", saved)
    p.send("-l", "DRAFT")
    p.expect("second-edit", "DRAFT", "● .*sample")
    external = saved + "// external\n"
    p.remote("sh", "-ec", 'printf "%s\\n" "// external" >> "$1"', "sh", PATH)
    p.digest("external-change", external)
    p.send("C-s")
    p.expect("conflict", "(?i)conflict", "DRAFT", "Editing")
    p.digest("conflict-preserved", external)
    p.send("Escape")
    text = p.expect("confirm", "Discard", "Cancel", "Save")
    p.hit(text, "Cancel")
    p.expect("cancel", "DRAFT", "Editing", absent=("Discard",))
    p.send("Escape")
    text = p.expect("confirm-again", "Discard", "Cancel")
    p.hit(text, "Discard")
    p.expect("discarded", "READY-" + devices.REPO, absent=("Editing", "DRAFT"))
    p.digest("discard-preserved", external)


def refresh(p, text):
    p.hit(text, r"□(?= +staged\.txt)")
    text = p.expect("marked", MARK)
    p.hit(text, "▸ sub", 2)
    p.expect("expanded", "▾ sub", "keep", MARK)
    # Only the independent guest writer mutates files. No UI refresh input.
    def change(stage, command, *visible, absent=()):
        p.log("writer", command=command)
        p.remote("sh", "-ec", "cd repo; " + command)
        return p.expect(stage, MARK, "▾ sub", "keep", NAME, *visible, absent=absent)

    change("created", "touch first.tmp sub/child.tmp", "first.tmp", "child.tmp")
    change("renamed", "mv first.tmp next.tmp; mv sub/child.tmp sub/leaf.tmp",
           "next.tmp", "leaf.tmp", absent=("first.tmp", "child.tmp"))
    change("deleted", "unlink next.tmp; unlink sub/leaf.tmp",
           absent=("next.tmp", "leaf.tmp"))
    change("burst", "for i in $(seq 1 80); do echo $i > burst.tmp; done; mv burst.tmp done.tmp",
           "done.tmp", absent=("burst.tmp",))
    p.focus("LabB", "away", "onlyB")
    p.remote("touch", devices.REPO + "/away.tmp")
    p.expect("isolated", "onlyB", absent=("away.tmp", "done.tmp"))
    p.focus("LabA", "returned", "away.tmp", "done.tmp")


SCENARIOS = {f.__name__: f for f in (
    navigation, search, narrow, reader, scroll, menus, encoding, replace, edit, refresh
)}


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("run", type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--scenario", choices=SCENARIOS, required=True)
    args = parser.parse_args()
    devices.validate_run(args.run)
    folder = args.run / "full"
    report = Path(tempfile.mkdtemp(prefix="workbench-", dir=args.run))
    print(report, flush=True)
    summary = dict(scenario=args.scenario, revision=args.revision, passed=False, cleanup="pending")
    device = p = None
    try:
        device = devices.create(folder)
        devices.verify(folder, device)
        summary.update(alias=device["alias"], sha256=device["sha256"], version=device["version"])
        p = Workbench(continuity.create_client(device), device, report)
        source = document()
        if args.scenario == "encoding":
            source = "\ufeff" + source.replace("\n", "\r\n")
        text = p.prepare(args.run, args.revision, source)
        SCENARIOS[args.scenario](p, text)
        p.status("after", True)
        summary["passed"] = True
    except (Exception, SystemExit, KeyboardInterrupt) as error:
        summary["error"] = f"{type(error).__name__}: {error}"
        if p:
            try:
                p.expect("failure")
            except Exception as capture:
                summary["capture_error"] = str(capture)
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
