#!/usr/bin/env python3
"""Show a docked plugin's current context and the keys it receives."""

from __future__ import annotations

import json
import os
import select
import sys
import termios
import tty
from pathlib import Path
from typing import Any


def read_context(path: Path) -> dict[str, Any] | None:
    """Read one complete versioned snapshot, if available."""
    try:
        with path.open(encoding="utf-8") as context_file:
            content = context_file.read(65_537)
        if len(content) > 65_536:
            return None
        value = json.loads(content)
    except (OSError, UnicodeError, json.JSONDecodeError):
        return None
    if not isinstance(value, dict) or type(value.get("version")) is not int:
        return None
    if value["version"] != 1 or type(value.get("revision")) is not int:
        return None
    if not 0 < value["revision"] <= 18_446_744_073_709_551_615:
        return None
    if not isinstance(value.get("endpoint"), str) or type(value.get("visible")) is not bool:
        return None
    for name in ("workspace_id", "tab_id", "first_pane_id", "cwd"):
        if name not in value or (value[name] is not None and not isinstance(value[name], str)):
            return None
    for name in ("cols", "rows"):
        if type(value.get(name)) is not int or not 0 < value[name] <= 65_535:
            return None
    if not value["endpoint"]:
        return None
    return value


def display_value(value: Any) -> str:
    """Keep context data from emitting terminal control sequences."""
    if value is None:
        return "-"
    return "".join(char if char.isprintable() else "?" for char in str(value))


def render(context: dict[str, Any] | None, last_key: str) -> None:
    """Render the latest context and keyboard observation."""
    lines = ["Terminal Surface Demo", ""]
    if context is None:
        lines.append("Waiting for client context...")
    else:
        for label, field in (
            ("Endpoint", "endpoint"),
            ("Space", "workspace_id"),
            ("Tab", "tab_id"),
            ("First pane", "first_pane_id"),
            ("Directory", "cwd"),
            ("Revision", "revision"),
        ):
            lines.append(f"{label}: {display_value(context.get(field))}")
        lines.append(
            f"Size: {display_value(context.get('cols'))} x "
            f"{display_value(context.get('rows'))}"
        )
    lines.extend(("", f"Last input: {display_value(last_key)}", "Press q to exit."))
    cols = context.get("cols", 80) if context is not None else 80
    width = max(1, min(cols - 1, 1_000)) if isinstance(cols, int) else 79
    lines = [line[:width] for line in lines]
    sys.stdout.write("\x1b[H\x1b[2J" + "\r\n".join(lines) + "\r\n")
    sys.stdout.flush()
    if context is not None and context["visible"]:
        sys.stdout.write(f"\x1b]5150;herdr-context-ack-v1;{context['revision']}\x07")
        sys.stdout.flush()


def main() -> int:
    """Run the interactive demo until its terminal closes or q is pressed."""
    context_path = os.environ.get("HERDR_PLUGIN_CONTEXT_PATH")
    if not context_path:
        sys.stderr.write("HERDR_PLUGIN_CONTEXT_PATH is required.\n")
        return 1
    if not sys.stdin.isatty():
        sys.stderr.write("A terminal is required.\n")
        return 1

    path = Path(context_path)
    terminal_fd = sys.stdin.fileno()
    original = termios.tcgetattr(terminal_fd)
    context: dict[str, Any] | None = None
    revision = -1
    last_key = "-"
    shown = False
    try:
        tty.setcbreak(terminal_fd)
        sys.stdout.write("\x1b[?25l")
        while True:
            latest = read_context(path)
            changed = latest is not None and latest["revision"] > revision
            if changed and latest is not None:
                context = latest
                revision = latest["revision"]
            visible = context is None or context.get("visible", True)
            if not shown or (changed and visible):
                render(context, last_key)
                shown = True
            ready, _, _ = select.select([terminal_fd], [], [], 0.4 if visible else 1.0)
            if not ready:
                continue
            keys = os.read(terminal_fd, 256)
            if not keys or b"q" in keys or b"\x03" in keys:
                break
            last_key = keys.decode("utf-8", errors="replace")
            if visible:
                render(context, last_key)
    finally:
        termios.tcsetattr(terminal_fd, termios.TCSADRAIN, original)
        sys.stdout.write("\x1b[?25h")
        sys.stdout.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main())
