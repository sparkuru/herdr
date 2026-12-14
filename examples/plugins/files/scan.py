"""Read one bounded file tree and Git snapshot on the plugin worker."""

from __future__ import annotations

import os
import selectors
import signal
import subprocess
import time
from dataclasses import dataclass, field
from pathlib import Path

MAX_ENTRIES = 4096
MAX_DIRECTORIES = 128
MAX_DEPTH = 64
MAX_GIT_BYTES = 2 * 1024 * 1024
MAX_CHANGES = 10_000
GIT_TIMEOUT = 3.0


@dataclass(frozen=True)
class Row:
    path: Path
    depth: int
    directory: bool
    error: str | None = None
    symlink: bool = False


@dataclass(frozen=True)
class Snapshot:
    rows: list[Row]
    changes: dict[Path, str]
    git_error: str | None = None
    repo: Path | None = None
    alias: tuple[Path, Path] | None = None
    folder_changes: dict[Path, str] = field(default_factory=dict)

    def status(self, path: Path) -> str:
        """Map tree paths to the physical paths reported by Git without further I/O."""
        if self.alias:
            lexical, physical = self.alias
            path = physical / path.relative_to(lexical)
        return self.changes.get(path, self.folder_changes.get(path, "  "))


def _folder_changes(root: Path, rows: list[Row], changes: dict[Path, str]) -> dict[Path, str]:
    """Mark only visible ancestors, including collapsed folders, without filesystem probes."""
    visible = {root.joinpath(*row.path.parts[-row.depth - 1:]) for row in rows if row.directory}
    folders: dict[Path, str] = {}
    for path, status in changes.items():
        if not path.is_relative_to(root):
            continue
        parent = root
        for part in path.relative_to(root).parts[:-1]:
            parent /= part
            if parent not in visible:
                break
            previous = folders.setdefault(parent, status)
            if previous != status:
                folders[parent] = " M"
    return folders


def _read_directory(path: Path, depth: int, limit: int) -> tuple[list[Row], bool]:
    """Read at most the remaining tree budget, treating links as leaves."""
    children = []
    with os.scandir(path) as entries:
        for entry in entries:
            if len(children) >= limit:
                return children, True
            child = path / entry.name
            try:
                directory = entry.is_dir(follow_symlinks=False)
                children.append(Row(child, depth, directory, symlink=entry.is_symlink()))
            except OSError as error:
                children.append(Row(child, depth, False, f"{entry.name}: {error.strerror}"))
    return children, False


def _tree(root: Path, expanded: frozenset[Path]) -> list[Row]:
    """Only descend into expanded children of currently visible directories."""
    rows: list[Row] = []
    remaining = MAX_ENTRIES
    directories = MAX_DIRECTORIES
    truncated = False

    def visit(path: Path, depth: int) -> None:
        nonlocal remaining, directories, truncated
        if not remaining or not directories or depth >= MAX_DEPTH:
            truncated = True
            return
        directories -= 1
        try:
            children, overflow = _read_directory(path, depth, remaining)
        except OSError as error:
            rows.append(Row(path, depth, False, error.strerror or "Unreadable directory"))
            return
        remaining -= len(children)
        truncated |= overflow
        if not children:
            rows.append(Row(path, depth, False, "(empty)"))
        children.sort(key=lambda row: (not row.directory, row.path.name.casefold(), row.path.name))
        for child in children:
            rows.append(child)
            if child.directory and child.path in expanded:
                visit(child.path, depth + 1)

    visit(root, 0)
    if truncated:
        rows.append(Row(root, 0, False, "Tree limit reached. Collapse folders or pin a subfolder."))
    return rows


class _GitError(Exception):
    """Git failed without invalidating the directory listing."""


def _read_output(process: subprocess.Popen[bytes], deadline: float) -> bytes:
    """Enforce both time and byte limits while the child is producing output."""
    output = bytearray()
    with selectors.DefaultSelector() as selector:
        assert process.stdout is not None
        selector.register(process.stdout, selectors.EVENT_READ)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not selector.select(remaining):
                raise _GitError("Git timed out")
            chunk = os.read(process.stdout.fileno(), 65_536)
            if not chunk:
                return bytes(output)
            output.extend(chunk)
            if len(output) > MAX_GIT_BYTES:
                raise _GitError("Git status exceeds output limit")


def _git(root: Path, *args: str) -> bytes:
    """Use the selected worktree even when Herdr inherited another Git environment."""
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    env.update(GIT_OPTIONAL_LOCKS="0", GIT_TERMINAL_PROMPT="0", GIT_NO_LAZY_FETCH="1")
    command = ["git", "-c", "core.fsmonitor=false", *args]
    deadline = time.monotonic() + GIT_TIMEOUT
    with subprocess.Popen(
        command, cwd=root, env=env, start_new_session=True,
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    ) as process:
        try:
            output = _read_output(process, deadline)
            if process.wait(timeout=max(0, deadline - time.monotonic())):
                raise _GitError("No Git worktree" if args[0] == "rev-parse" else "Git status failed")
            return output
        finally:
            if process.returncode is None:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass


def _changes(repo: Path, data: bytes) -> dict[Path, str]:
    """Parse porcelain v1 -z. Rename and copy destinations precede the old name."""
    changes = {}
    records = iter(data.split(b"\0"))
    for record in records:
        if not record:
            break
        if len(changes) >= MAX_CHANGES:
            raise _GitError("Git change count exceeds limit")
        status = record[:2].decode("ascii")
        changes[repo / os.fsdecode(record[3:])] = status
        if "R" in status or "C" in status:
            next(records, None)
    return changes


def scan(root: Path, expanded: frozenset[Path]) -> Snapshot:
    """Keep the tree anchored to the selected directory and report repository-wide XY."""
    rows = _tree(root, expanded)
    repo = None
    try:
        top = _git(root, "rev-parse", "--show-toplevel")
        repo = Path(os.fsdecode(top.removesuffix(b"\n")))
        data = _git(root, "status", "--porcelain=v1", "-z", "--untracked-files=all")
        physical = root.resolve(strict=True)
        alias = (root, physical) if root != physical else None
        changes = _changes(repo, data)
        return Snapshot(rows, changes, repo=repo, alias=alias,
                        folder_changes=_folder_changes(physical, rows, changes))
    except _GitError as error:
        return Snapshot(rows, {}, str(error), repo)
    except subprocess.TimeoutExpired:
        return Snapshot(rows, {}, "Git timed out", repo)
    except OSError:
        return Snapshot(rows, {}, "Git or directory unavailable", repo)
