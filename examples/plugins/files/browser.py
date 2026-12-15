"""Local file browser state for one acknowledged terminal instance."""

from __future__ import annotations

import json
import os
import re
import tempfile
from concurrent.futures import Future, ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

from scan import Snapshot, scan


@dataclass(frozen=True)
class Selection:
    revision: int
    root: Path
    path: Path


@dataclass(frozen=True)
class Item:
    label: str
    path: Path | None = None
    directory: bool = False
    group: str = ""
    depth: int = 0
    status: str = ""
    symlink: bool = False


def git_items(snapshot: Snapshot) -> list[Item]:
    if snapshot.git_error or not snapshot.repo:
        return [Item(snapshot.git_error or "No repository")]
    items = []
    for column, title in enumerate(("Staged", "Changes")):
        group = []
        for path, status in snapshot.changes.items():
            mark = status[column]
            if mark == " " or (column == 0 and status == "??"):
                continue
            group.append(Item(str(path.relative_to(snapshot.repo)), path, group=title, status=mark))
        items.append(Item(f"{title} ({len(group)})"))
        items.extend(group)
    return items


class Browser:
    def __init__(self, state: Path, pool: ThreadPoolExecutor) -> None:
        self.state = state
        self.pool = pool
        self.context: dict = {}
        self.pin_file: Path | None = None
        self.pin: Path | None = None
        self.root: Path | None = None
        self.expanded: set[Path] = set()
        self.snapshot: Snapshot | None = None
        self.items: list[Item] = []
        self.cursor = self.offset = 0
        self.git = False
        self.message = ""
        self.prompt: str | None = None
        self.generation = 0
        self.pending: tuple[int, Future] | None = None
        self.due = 0.0
        # One-shot activation. Moving the cursor or redrawing cannot reopen a
        # preview dismissed by the client. An empty payload closes the viewer.
        self.preview: bytes | None = None

    @property
    def selection(self) -> Selection | None:
        """The current file and owning context for explicit preview activation."""
        if self.root and self.items and self.context.get("visible"):
            item = self.items[self.cursor]
            if item.path and not item.directory:
                return Selection(self.context["revision"], self.root, item.path)
        return None

    def apply(self, context: dict) -> None:
        if context["revision"] <= self.context.get("revision", 0):
            return
        fields = ("workspace_key", "workspace_id", "tab_id", "first_pane_id", "cwd")
        changed = any(context.get(k) != self.context.get(k) for k in fields)
        self.context = context
        key = context.get("workspace_key")
        self.pin_file = None
        if isinstance(key, str) and re.fullmatch("[0-9a-f]{64}", key):
            self.pin_file = self.state / f"pin-{key}.json"
        if changed or not context["visible"]:
            self.prompt = None
            self.message = ""
        self.sync_root(changed)
        self.refresh()

    def sync_root(self, reset: bool = False) -> None:
        pin = None
        if self.pin_file:
            try:
                with self.pin_file.open(encoding="ascii") as stream:
                    value = json.loads(stream.read(65536))
                if not isinstance(value, str) or not value.startswith("/") or "\0" in value:
                    raise ValueError("Invalid pin")
                pin = Path(value)
            except FileNotFoundError:
                pass
            except (OSError, ValueError) as error:
                self.message = f"Pin unavailable: {error}"
        cwd = self.context.get("cwd")
        root = pin or (Path(cwd) if cwd and os.path.isabs(cwd) else None)
        if reset or root != self.root or pin != self.pin:
            if self.root is not None:
                self.preview = b""
            self.pin, self.root = pin, root
            self.expanded.clear()
            self.snapshot = None
            self.items.clear()
            self.cursor = self.offset = 0
            self.refresh()

    def set_pin(self, path: Path | None) -> None:
        if not self.pin_file:
            self.message = "Space identity unavailable"
            return
        try:
            if path is None:
                self.pin_file.unlink(missing_ok=True)
            else:
                with tempfile.NamedTemporaryFile(mode="w", dir=self.state, delete=False) as tmp:
                    json.dump(str(path), tmp)
                try:
                    os.replace(tmp.name, self.pin_file)
                finally:
                    Path(tmp.name).unlink(missing_ok=True)
            self.sync_root()
        except OSError as error:
            self.message = f"Pin failed: {error}"

    def refresh(self) -> None:
        self.generation += 1
        self.due = 0.0

    def tick(self, now: float) -> bool:
        """Coalesce invalidations behind a single worker, including across Tab changes."""
        if not self.context.get("visible"):
            return False
        dirty = False
        if now >= self.due:
            before = self.generation, self.message
            self.sync_root()
            dirty = before != (self.generation, self.message)
            self.due = now + 1.5
            if self.root and not self.pending:
                self.pending = self.generation, self.pool.submit(scan, self.root, frozenset(self.expanded))
        if self.pending and self.pending[1].done():
            generation, future = self.pending
            self.pending = None
            if generation != self.generation:
                self.due = 0.0
            else:
                try:
                    result = future.result()
                except (OSError, ValueError) as error:
                    self.message = str(error)
                    return True
                if result != self.snapshot:
                    self.snapshot = result
                    self.rebuild()
                    return True
        return dirty

    def rebuild(self) -> None:
        previous = self.items[self.cursor] if self.items else None
        if not self.snapshot:
            return
        if self.git:
            self.items = git_items(self.snapshot)
        else:
            self.items = []
            for row in self.snapshot.rows:
                if row.error:
                    self.items.append(Item(row.error, depth=row.depth))
                    continue
                self.items.append(Item(row.path.name, row.path, row.directory, depth=row.depth,
                                       status=self.snapshot.status(row.path), symlink=row.symlink))
        self.cursor = min(self.cursor, max(0, len(self.items) - 1))
        if previous and previous.path:
            for index, item in enumerate(self.items):
                if (item.path, item.group) == (previous.path, previous.group):
                    self.cursor = index
                    break

    def set_git(self, git: bool) -> None:
        if self.git == git:
            return
        self.git = git
        self.message = ""
        self.cursor = self.offset = 0
        self.items.clear()
        self.rebuild()

    def toggle_pin(self) -> None:
        # A different client may have changed the Space pin since our last frame.
        displayed = self.pin
        self.message = ""
        self.sync_root()
        if self.pin == displayed and self.root and not self.message:
            self.set_pin(None if self.pin else self.root)

    def key(self, key: str) -> None:
        if self.prompt is None and key in ("g", "p", "u", "r"):
            return
        self.message = ""
        if self.prompt is not None:
            if key == "escape":
                self.prompt = None
            elif key == "enter":
                value, self.prompt = self.prompt, None
                if value:
                    path = Path(os.path.expanduser(value))
                    if path.is_absolute() or self.root:
                        self.set_pin(path if path.is_absolute() else self.root / path)
                    else:
                        self.message = "Enter an absolute path"
            elif key in ("\x7f", "\b"):
                self.prompt = self.prompt[:-1]
            elif len(key) == 1 and key.isprintable() and len(self.prompt) < 4096:
                self.prompt += key
            return
        item = self.items[self.cursor] if self.items else None
        if key == "c" and not self.git and self.expanded:
            self.expanded.clear()
            self.cursor = self.offset = 0
            self.refresh()
        elif key == "P":
            # Esc must reach the pin prompt instead of closing the preview
            # and leaving this panel waiting for input without focus.
            self.preview = b""
            self.prompt = ""
        elif key in ("up", "k", "down", "j"):
            delta = -1 if key in ("up", "k") else 1
            self.cursor = max(0, min(len(self.items) - 1, self.cursor + delta))
        elif item and item.path and key in ("enter", "right", "left", " "):
            if item.directory:
                if key == "left" or (key != "right" and item.path in self.expanded):
                    self.expanded = {path for path in self.expanded
                                     if not path.is_relative_to(item.path)}
                elif len(self.expanded) < 256:
                    self.expanded.add(item.path)
                else:
                    self.message = "Collapse a directory first"
                self.refresh()
            elif key in ("enter", " ") and (selection := self.selection):
                self.message = str(selection.path)
                try:
                    self.preview = self.message.encode("utf-8")
                except UnicodeEncodeError:
                    self.message = "Preview needs a UTF-8 path"
                    self.preview = b""
                # Keep the base64 marker within the 4096-byte OSC body limit.
                if len(self.preview) > 3000:
                    self.message = "Path too long for preview"
                    self.preview = b""
