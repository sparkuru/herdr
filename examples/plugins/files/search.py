"""Read-only, acknowledged workspace search surface."""

from __future__ import annotations

import sys
import time
import unicodedata
from concurrent.futures import Future, ThreadPoolExecutor
from pathlib import Path
from threading import Event

from browser import Browser
from files import ellipsize, fit, main, present
from search_worker import Hit, Results, search

OPTIONS = (("Aa", "\x14"), ("ab", "\x17"), (".*", "\x12"))
BORDER = "\x1b[0;36m"
RESET = "\x1b[0m"


class Search:
    def __init__(self, state: Path, pool: ThreadPoolExecutor) -> None:
        # Share the Space identity and pin reader, without scheduling tree or Git scans.
        self.source = Browser(state, pool)
        self.context: dict = {}
        self.prompt = ""
        self.caret = 0
        self.selected = False
        self.options = [False, False, False]
        self.pending: tuple[Event, Future[Results]] | None = None
        self.due: float | None = None
        self.check_pin = 0.0
        self.results = Results()
        self.collapsed: set[str] = set()
        self.rows: list[tuple[str, Hit | None]] = []
        self.cursor = -1
        self.offset = 0

    def apply(self, context: dict) -> None:
        old = self.source.root
        self.source.apply(context)
        fields = ("workspace_key", "workspace_id", "tab_id", "first_pane_id", "visible")
        if old != self.source.root or any(self.context.get(k) != context.get(k) for k in fields):
            self.context = context
            self.restart()
        else:
            self.context = context

    def restart(self, delay: float = 0.15) -> None:
        if self.pending:
            self.pending[0].set()
        self.results = Results()
        self.rows.clear()
        self.collapsed.clear()
        self.cursor, self.offset = -1, 0
        active = self.prompt and self.context.get("visible") and self.source.root
        self.due = time.monotonic() + delay if active else None

    def tick(self, now: float) -> bool:
        if not self.context.get("visible"):
            return False
        dirty = False
        if now >= self.check_pin:
            self.check_pin = now + 1.5
            previous = self.source.root, self.source.pin
            self.source.sync_root()
            if previous != (self.source.root, self.source.pin):
                self.restart()
                dirty = True
        if self.pending and self.pending[1].done():
            cancelled, future = self.pending
            self.pending = None
            if not cancelled.is_set():
                self.results = future.result()
                self.rebuild()
                dirty = True
        if self.due is not None and now >= self.due and not self.pending and self.source.root:
            cancelled = Event()
            self.pending = cancelled, self.source.pool.submit(
                search, self.source.root, self.prompt, *self.options, cancelled)
            self.due = None
        return dirty

    def rebuild(self) -> None:
        self.rows = []
        for path, hits in self.results.groups.items():
            self.rows.append((path, None))
            if path not in self.collapsed:
                self.rows.extend((path, hit) for hit in hits)

    def key(self, key: str) -> None:
        for index, (_, shortcut) in enumerate(OPTIONS):
            if key == shortcut:
                self.options[index] = not self.options[index]
                self.restart()
                return
        if key in ("up", "down"):
            delta = 1 if key == "down" else -1
            self.cursor = min(len(self.rows) - 1, max(-1, self.cursor + delta))
            return
        if key == "\x01":
            self.selected = bool(self.prompt)
            self.caret = len(self.prompt)
            return
        if key in ("left", "right", "\x05"):
            if self.selected or key == "\x05":
                self.caret = 0 if key == "left" else len(self.prompt)
            elif key == "left":
                self.caret = max(0, self.caret - 1)
            else:
                self.caret = min(len(self.prompt), self.caret + 1)
            self.selected = False
            return
        if key == "enter":
            self.restart(0)
            return
        before, after = self.prompt[:self.caret], self.prompt[self.caret:]
        if self.selected:
            before = after = ""
        if key in ("escape", "\x03", "\x15"):
            before = after = ""
        elif key in ("\x7f", "\b"):
            before = before[:-1]
        elif key in ("delete", "\x04"):
            after = after[1:]
        elif len(key) == 1 and key.isprintable() and len(before) + len(after) < 256:
            before += key
        else:
            return
        self.prompt = before + after
        self.selected = False
        self.caret = len(before)
        self.restart()

    def summary(self) -> str:
        if not self.source.root:
            return "No first pane directory"
        if not self.prompt:
            return "Type to search"
        if self.pending or self.due is not None:
            return "Searching…"
        if self.results.notice:
            return self.results.notice
        lines, files = self.results.count, len(self.results.groups)
        if not lines:
            return "No matches"
        return f"{lines} line{'s' if lines != 1 else ''} in {files} file{'s' if files != 1 else ''}"


def cells(text: str) -> int:
    return sum(2 if unicodedata.east_asian_width(c) in "WF" else 1
               for c in text if not unicodedata.combining(c))


def layout(context: dict) -> tuple[int, int, int, int]:
    """Return the query row, first result row, viewport height and option start column."""
    width, rows = context["cols"], context["rows"]
    query = 3 if rows >= 7 else 1
    start = 6 if rows >= 7 else 3
    return query, start, max(0, rows - start + 1 - (rows >= 8)), width - 12 if width >= 18 else width


def mouse(panel: Search, button: int, x: int, y: int) -> None:
    field, start, height, options = layout(panel.context)
    if button in (64, 65):
        panel.key("up" if button == 64 else "down")
    elif button == 0 and y == field:
        if options <= x < options + 12 and options < panel.context["cols"]:
            panel.key(OPTIONS[(x - options) // 4][1])
        elif 2 <= x < options:
            visible = fit(panel.prompt[:panel.caret], options - 3, tail=True)
            index = panel.caret - len(visible)
            column = 2
            while index < len(panel.prompt) and column < x:
                column += cells(panel.prompt[index])
                index += 1
            panel.caret = index
            panel.selected = False
    elif button == 0 and start <= y < start + height:
        index = panel.offset + y - start
        if index < len(panel.rows):
            panel.cursor = index
            path, hit = panel.rows[index]
            if not hit:
                panel.collapsed.symmetric_difference_update([path])
                panel.rebuild()


def snippet(hit: Hit, width: int) -> str:
    number = fit(f" {hit.number}  ", width)
    width -= len(number)
    before = fit(hit.before, width // 3, tail=True)
    width -= cells(before)
    match = fit(hit.match, width)
    after = ellipsize(hit.after, width - cells(match))
    return f"\x1b[90m{number}\x1b[39m{before}\x1b[1;96m{match}\x1b[22;39m{after}"


def draw(panel: Search, acknowledge: bool) -> None:
    width, rows = panel.context["cols"], panel.context["rows"]
    field, start, height, options = layout(panel.context)
    output = ["\x1b[H\x1b[2J"]

    def put(row: int, column: int, content: str) -> None:
        if 1 <= row <= rows and 1 <= column <= width:
            output.append(f"\x1b[{row};{column}H{content}{RESET}")

    if field == 3:
        root = panel.source.root
        name = (root.name or str(root)) if root else ""
        label = "Pin " + name if panel.source.pin else name
        put(1, 1, "\x1b[1;36m" + fit("Search", width))
        put(1, 9, "\x1b[90m" + ellipsize(label, width - 8))
        for row, corners in ((2, "╭╮"), (4, "╰╯")):
            put(row, 1, BORDER + fit(corners[0] + "─" * (width - 2) + corners[1], width))

    put(field, 1, BORDER + "│")
    put(field, width, BORDER + "│")
    left = fit(panel.prompt[:panel.caret], options - 3, tail=True)
    right = fit(panel.prompt[panel.caret:], options - 3 - cells(left))
    if panel.selected:
        put(field, 2, "\x1b[48;5;24;97m" + left)
    else:
        put(field, 2, left + "\x1b[96m▏\x1b[39m" + right)
    if options < width:
        for index, (label, _) in enumerate(OPTIONS):
            style = "1;48;5;24;97" if panel.options[index] else "37"
            if index == 1:
                style += ";4"
            put(field, options + 4 * index, f"\x1b[{style}m {label} ")
    color = "33" if panel.results.notice or not panel.source.root else "90"
    put(start - 1, 1, f"\x1b[{color}m" + ellipsize(panel.summary(), width))
    panel.offset = max(0, min(panel.offset, panel.cursor, len(panel.rows) - height))
    panel.offset = max(panel.offset, panel.cursor - height + 1)
    for index, (path, hit) in enumerate(panel.rows[panel.offset:panel.offset + height]):
        active = panel.offset + index == panel.cursor
        bg = "\x1b[48;5;24m\x1b[K" if active else ""
        if hit:
            put(start + index, 1, bg + snippet(hit, width))
        else:
            arrow = "› " if path in panel.collapsed else "⌄ "
            count = str(len(panel.results.groups[path]))
            title = ellipsize(arrow + path, width - len(count) - 1)
            put(start + index, 1, bg + "\x1b[1;97m" + title)
            put(start + index, width - len(count) + 1, "\x1b[36m" + count)
    if rows >= 8:
        if panel.cursor >= 0:
            path, hit = panel.rows[panel.cursor]
            text = path + (f":{hit.number}" if hit else "")
            put(rows, 1, "\x1b[36m" + fit(text, width, tail=True))
        else:
            hints = "^A select all  ^C clear"
            if width >= len(hints):
                put(rows, 1, "\x1b[91m^A\x1b[37m select all  \x1b[91m^C\x1b[37m clear")
    present(output, panel.context, acknowledge)


if __name__ == "__main__":
    sys.exit(main(Search, draw, mouse, interrupt_as_input=True))
