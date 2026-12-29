"""Read-only directory of physical context files and live Heap indexes."""

from __future__ import annotations

from pathlib import Path

from . import private_runtime as runtime
from .context_files import MAX_BYTES, ContextFile, discover_context, display_text, read_context
from .identity_files import inspect_path
from .paths import get_current_task_abs
from .tasks import load_task

_VIEWS = {"SPEC": ".heap/spec", "PLAN": ".heap/mainline.md", "TASKS": ".heap/tasks"}


def catalog(root: Path, kind: str | None = None) -> list[ContextFile]:
    """Keep physical diagnostics and source labels. Only expand indexes on show."""
    name = kind.upper() if kind is not None else None
    rows = [row for row in discover_context(root, name) if row.status != "missing"]
    for key, path in _VIEWS.items():
        if name is None or key == name:
            rows.append(ContextFile(key, "derived", "project", path, "available", False))
    return rows


def show(root: Path, kind: str, source: str | None = None) -> str:
    """Default to the live view where defined. Physical selectors stay explicit."""
    name = kind.upper()
    if name not in _VIEWS or source not in (None, "derived", _VIEWS[name]):
        return display_text(read_context(root, name, source))

    # Verify the business root and private binding before consulting knowledge.
    discover_context(root, name)
    base = runtime.knowledge(root)
    if name == "SPEC":
        return _spec(base / "spec")
    if name == "PLAN":
        return _plan(root, base)
    return _tasks(base / "tasks")


def _directory(path: Path) -> bool:
    if not inspect_path(path):
        return False
    if any((path / marker).is_symlink() or (path / marker).exists()
           for marker in (".git", ".heap")):
        raise ValueError("Nested project boundary")
    return True


def _render(lines: list[str]) -> str:
    # A path or a task title must not inject a second index entry.
    return "\n".join(display_text(line).replace("\r", r"\r").replace("\n", r"\n") for line in lines)


def _spec(spec: Path) -> str:
    """Index the root, layer, and package/layer entry points only."""
    lines = [".heap/spec/"]
    if not _directory(spec):
        return ".heap/spec/ (missing)"
    level = [spec]
    for depth in range(3):
        children = []
        for folder in level:
            index = folder / "index.md"
            if inspect_path(index, directory=False):
                lines.append(f"- .heap/spec/{index.relative_to(spec).as_posix()}")
            if depth < 2:
                for child in sorted(folder.iterdir()):
                    if not child.name.startswith(".") and not child.is_symlink() and child.is_dir():
                        if _directory(child):
                            children.append(child)
        level = children
    return _render(lines)


def _plan(root: Path, base: Path) -> str:
    mainline = ".heap/mainline.md"
    if not inspect_path(base / "mainline.md", directory=False):
        mainline += " (missing)"
    lines = [mainline]
    tasks = base / "tasks"
    current = get_current_task_abs(root)
    if (current is None or current.parent != tasks or current.name == "archive"
            or not _directory(tasks) or not _directory(current)
            or not inspect_path(current / "task.json", directory=False)):
        lines.append("No current task")
    else:
        lines.append(f"Current task: .heap/tasks/{current.name}/")
        for name in ("prd.md", "design.md", "implement.md"):
            if inspect_path(current / name, directory=False):
                lines.append(f"- .heap/tasks/{current.name}/{name}")
    return _render(lines)


def _tasks(tasks: Path) -> str:
    lines = [".heap/tasks/"]
    if _directory(tasks):
        for folder in sorted(tasks.iterdir()):
            if folder.name == "archive" or folder.is_symlink() or not folder.is_dir():
                continue
            label = f"- .heap/tasks/{folder.name}/task.json"
            try:
                if not _directory(folder):
                    continue
                info = inspect_path(folder / "task.json", directory=False)
                if not info:
                    continue
                task = load_task(folder) if info.st_size <= MAX_BYTES else None
            except (OSError, ValueError, TypeError, RecursionError):
                task = None
            if task is None:
                lines.append(f"{label} (unreadable)")
            else:
                lines.append(f"{label} [{task.status}] {task.title}")
    if len(lines) == 1:
        lines.append("No active tasks")
    return _render(lines)
