"""Acknowledged local file and Git panel for Herdr."""

from __future__ import annotations

import base64
import codecs
import json
import os
import re
import select
import sys
import termios
import time
import tty
import unicodedata
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Protocol, TypeVar

from browser import Browser, Item

MOUSE = re.compile(r"\x1b\[<(\d{1,5});(\d{1,5});(\d{1,5})([Mm])")
ARROWS = dict(A="up", B="down", C="right", D="left")


class Panel(Protocol):
    context: dict
    prompt: str | None

    def apply(self, context: dict) -> None: ...
    def tick(self, now: float) -> bool: ...
    def key(self, key: str) -> None: ...


P = TypeVar("P", bound=Panel)

# Text glyphs with single-cell widths in ordinary terminal fonts.
FILE_ICONS = {
    ".rs": ("◆", 33), ".py": ("λ", 36), ".sh": ("$", 32), ".bash": ("$", 32),
    ".md": ("≡", 36), ".txt": ("≡", 37), ".toml": ("#", 35), ".json": ("#", 33),
    ".yaml": ("#", 35), ".yml": ("#", 35), ".js": ("λ", 33), ".ts": ("λ", 34),
    ".png": ("▧", 35), ".jpg": ("▧", 35), ".jpeg": ("▧", 35), ".svg": ("▧", 35),
}


def read_context(path: Path) -> dict | None:
    try:
        with path.open(encoding="utf-8") as stream:
            data = json.loads(stream.read(65537))
    except (OSError, ValueError):
        return None
    if not isinstance(data, dict) or data.get("version") != 1 or data.get("endpoint") != "local":
        return None
    if type(data.get("revision")) is not int or not 0 < data["revision"] < 2**64:
        return None
    if type(data.get("visible")) is not bool:
        return None
    if any(type(data.get(k)) is not int or not 0 < data[k] <= 4096 for k in ("cols", "rows")):
        return None
    if data.get("cwd") is not None and not isinstance(data["cwd"], str):
        return None
    return data


def fit(text: str, width: int, *, tail: bool = False) -> str:
    """Clip to terminal cells and never emit controls supplied by filenames."""
    result = []
    for char in reversed(text) if tail else text:
        if not char.isprintable():
            char = "?"
        if not unicodedata.combining(char):
            width -= 2 if unicodedata.east_asian_width(char) in "WF" else 1
        if width < 0:
            break
        result.append(char)
    return "".join(reversed(result) if tail else result)


def ellipsize(text: str, width: int) -> str:
    """Keep controls out of the terminal and reserve one cell for a truncation cue."""
    if width < 1:
        return ""
    clipped = fit(text, width)
    if len(clipped) == len(text):
        return clipped
    return fit(clipped, width - 1) + "…"


def icon(item: Item, expanded: bool) -> tuple[str, int]:
    if item.symlink:
        return "@", 36
    if item.directory:
        return ("▱" if expanded else "▰"), (33 if item.label.startswith(".") else 36)
    if item.path and item.path.name.startswith(".git"):
        return "◆", 31
    return FILE_ICONS.get(item.path.suffix.lower(), ("□", 37)) if item.path else (" ", 37)


def item_line(item: Item, row: int, width: int, expanded: bool, selected: bool) -> str:
    """Lay out visible rows only. Anchor Git badges independently of the filename."""
    style = "48;5;24;97" if selected else "0"
    start = f"\x1b[{row};1H\x1b[{style}m\x1b[K"
    if not item.path:
        indent = "│ " * min(item.depth, max(0, width - 6) // 2)
        return start + "\x1b[96m" + ellipsize(indent + item.label, width) + "\x1b[0m"
    status = item.status if item.status.strip() else ""
    badge = "●" if status and item.directory else status
    room = width - len(badge) - bool(badge)
    arrow = ("⌄" if expanded else "›") if item.directory else " "
    symbol, color = icon(item, expanded)
    # Keep the chevron and name visible even in a deep, narrow subtree.
    indent = "│ " * min(item.depth, max(0, room - 9) // 2)
    prefix = ""
    if room >= 7:
        prefix = f"\x1b[90m{indent}\x1b[37m{arrow} \x1b[{color}m{symbol} "
        room -= len(indent) + 4
    elif room >= 3 and item.directory:
        prefix = arrow + " "
        room -= 2
    mark = ""
    text_color = 97 if selected else 39
    if badge:
        if "D" in status or "U" in status:
            text_color = 91
        elif "?" in status or "A" in status:
            text_color = 92
        else:
            text_color = 93
        mark = f"\x1b[{row};{width - len(badge) + 1}H{badge}"
    return start + prefix + f"\x1b[{text_color}m" + ellipsize(item.label, room) + mark + "\x1b[0m"


def body_bounds(rows: int) -> tuple[int, int]:
    start = 3 if rows >= 4 else 2
    footer = 3 if rows >= 7 else int(rows >= 4)
    return start, rows - start + 1 - footer


def footer_cells(width: int) -> list[str]:
    """Each centered label starts with its case-sensitive shortcut."""
    labels = ["pin", "unpin", "refresh"]
    room = width - len(labels) - 1
    if room < len(labels):
        return []
    for index in sorted(range(len(labels)), key=lambda i: -len(labels[i])):
        if sum(map(len, labels)) <= room:
            break
        labels[index] = labels[index][0]
    # Keep padding symmetric. If one column is left, only the middle
    # button needs a half-cell compromise.
    padding, remainder = divmod(room - sum(map(len, labels)), 6)
    pairs, extra = divmod(remainder, 2)
    widths = [len(label) + 2 * (padding + (i < pairs)) for i, label in enumerate(labels)]
    widths[1] += extra
    return [label.center(size) for label, size in zip(labels, widths)]


def footer_lines(cells: list[str], framed: bool, pinned: bool) -> list[str]:
    border = "\x1b[0;36m"
    buttons = []
    for cell in cells:
        key = cell.strip()[0]
        if key == "u" and not pinned:
            buttons.append("\x1b[0;90m" + cell)
        else:
            buttons.append(cell.replace(key, f"\x1b[1;91m{key}\x1b[0;97m", 1))
    middle = border + "│" + (border + "│").join(buttons) + border + "│"
    if not framed:
        return [middle]
    bars = ["─" * len(cell) for cell in cells]
    return [border + "╭" + "┬".join(bars) + "╮", middle,
            border + "╰" + "┴".join(bars) + "╯"]


def draw(browser: Browser, acknowledge: bool) -> None:
    ctx = browser.context
    width, rows = ctx["cols"], ctx["rows"]
    start, height = body_bounds(rows)
    browser.offset = max(0, min(browser.offset, browser.cursor, len(browser.items) - height))
    browser.offset = max(browser.offset, browser.cursor - height + 1)
    output = ["\x1b[H\x1b[2J"]

    def line(row: int, text: str, style: str = "0") -> None:
        output.append(f"\x1b[{row};1H\x1b[{style}m{fit(text, width)}\x1b[0m")

    title = "Git  · Files [g]" if browser.git else "Files  · Git [g]"
    controls = " ⊟  ↻ " if width >= 12 and not browser.git else " ↻ "
    available = width - len(controls)
    if available < len(title):
        title = "Git · Files" if browser.git else "Files · Git"
    line(1, title[:available].ljust(available) + controls, "1;36")
    if start == 3 and browser.message:
        line(2, fit(browser.message, width, tail=browser.message.startswith("/")), "33")
    elif start == 3:
        root = browser.root
        path = (root.name or str(root)) if root else "No first pane directory"
        prefix = "Pin " if browser.pin else ""
        line(2, prefix + ellipsize(path, width - len(prefix)), "33" if browser.pin else "1")
    if not browser.items:
        line(start, "Reading…" if browser.root else "No directory")
    for index, item in enumerate(browser.items[browser.offset:browser.offset + height]):
        selected = browser.offset + index == browser.cursor
        output.append(item_line(item, start + index, width, item.path in browser.expanded, selected))
    if browser.prompt is not None:
        prefix = "Pin: " if width > 8 else ">"
        line(rows, prefix + fit(browser.prompt + "▏", width - len(prefix), tail=True), "36")
    elif rows >= 4 and (cells := footer_cells(width)):
        framed = start + height < rows
        for row, content in enumerate(footer_lines(cells, framed, bool(browser.pin)), start + height):
            output.append(f"\x1b[{row};1H{content}\x1b[0m")
    elif browser.message and start == 2:
        line(rows, browser.message, "33")
    if browser.preview is not None:
        payload = base64.b64encode(browser.preview).decode("ascii")
        output.append(f"\x1b]5150;herdr-preview-v1;{ctx['revision']};{payload}\x07")
        browser.preview = None
    present(output, ctx, acknowledge)


def present(output: list[str], ctx: dict, acknowledge: bool) -> None:
    """Acknowledge the revision only after writing its first frame."""
    sys.stdout.write("".join(output))
    sys.stdout.flush()
    if acknowledge:
        sys.stdout.write(f"\x1b]5150;herdr-context-ack-v1;{ctx['revision']}\x07")
        sys.stdout.flush()


def mouse(browser: Browser, button: int, x: int, y: int) -> None:
    if browser.prompt is not None:
        return
    rows = browser.context["rows"]
    start, height = body_bounds(rows)
    if button in (64, 65):
        browser.key("up" if button == 64 else "down")
    elif button == 0:
        if y == 1:
            width = browser.context["cols"]
            if x > width - 3:
                browser.key("r")
            elif width >= 12 and not browser.git and x > width - 6:
                browser.key("c")
            else:
                browser.key("g")
        elif y == 2 and start == 3:
            if browser.message:
                browser.message = ""
            else:
                browser.key("u" if browser.pin else "P")
        elif rows >= 4 and y == (start + height + rows) // 2:
            left = 2
            for cell in footer_cells(browser.context["cols"]):
                if left <= x < left + len(cell):
                    browser.key(cell.strip()[0])
                    return
                left += len(cell) + 1
        elif start <= y < start + height:
            index = browser.offset + y - start
            if index < len(browser.items):
                browser.cursor = index
                browser.key("enter")


def handle(browser: P, data: str, timeout: bool,
           click: Callable[[P, int, int, int], None] = mouse) -> str | None:
    """Keep incomplete CSI events until the next read."""
    while data:
        event = MOUSE.match(data)
        if event:
            if event[4] == "M":
                click(browser, int(event[1]), int(event[2]), int(event[3]))
            data = data[event.end():]
            continue
        if data.startswith(("\x1b[", "\x1bO")):
            sequence = re.match(r"\x1b[\[O][0-?]*[ -/]*([@-~])", data)
            if not sequence:
                return "" if timeout or len(data) > 64 else data
            if sequence[1] in ARROWS:
                browser.key(ARROWS[sequence[1]])
            elif sequence[0] == "\x1b[3~":
                browser.key("delete")
            data = data[sequence.end():]
            continue
        if data == "\x1b" and not timeout:
            return data
        key, data = data[0], data[1:]
        if key == "q" and browser.prompt is None:
            return None
        browser.key({"\r": "enter", "\n": "enter", "\x1b": "escape"}.get(key, key))
    return ""


def run(browser: P, path: Path, fd: int, render: Callable[[P, bool], None],
        click: Callable[[P, int, int, int], None]) -> None:
    decoder = codecs.getincrementaldecoder("utf-8")("replace")
    pending = ""
    timeout = 0.0
    while True:
        ready, _, _ = select.select([fd], [], [], timeout)
        chunk = os.read(fd, 4096) if ready else b""
        if ready and not chunk:
            return
        # The host can publish another Space while select is waiting. Resolve
        # its context before interpreting any pin or unpin from this read.
        ctx = read_context(path)
        ack = bool(ctx and ctx["revision"] > browser.context.get("revision", 0))
        if ack:
            browser.apply(ctx)
            pending = ""
            decoder.reset()
        visible = browser.context.get("visible", False)
        timeout = 0.08 if visible else 0.4
        dirty = browser.tick(time.monotonic()) or ack
        if visible and dirty:
            render(browser, ack)
        if visible and chunk:
            pending += decoder.decode(chunk)
        if visible and pending:
            pending = handle(browser, pending, not ready, click)
            if pending is None:
                return
            render(browser, False)


def main(factory: Callable[[Path, ThreadPoolExecutor], P], render: Callable[[P, bool], None],
         click: Callable[[P, int, int, int], None], *, interrupt_as_input: bool = False) -> int:
    fd = sys.stdin.fileno()
    original = termios.tcgetattr(fd)
    try:
        tty.setcbreak(fd)
        if interrupt_as_input:
            # In cbreak mode the PTY still consumes Ctrl+C and signals the
            # foreground group. Let the search field handle it as a key.
            mode = termios.tcgetattr(fd)
            mode[6][termios.VINTR] = os.fpathconf(fd, "PC_VDISABLE")
            termios.tcsetattr(fd, termios.TCSANOW, mode)
        sys.stdout.write("\x1b[?25l\x1b[?1000h\x1b[?1006h")
        sys.stdout.flush()
        with ThreadPoolExecutor(max_workers=1) as pool:
            browser = factory(Path(os.environ["HERDR_PLUGIN_STATE_DIR"]), pool)
            run(browser, Path(os.environ["HERDR_PLUGIN_CONTEXT_PATH"]), fd, render, click)
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, original)
        sys.stdout.write("\x1b[?1006l\x1b[?1000l\x1b[?25h")
        sys.stdout.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main(Browser, draw, mouse))
