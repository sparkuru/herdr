"""Physical roots for one installed command. Never select a project from env."""

from __future__ import annotations

import os
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from .project_identity import Identity

identity: Identity | None = None


def knowledge(root: Path) -> Path:
    return identity.knowledge_root if identity else root / ".heap"


def runtime(root: Path) -> Path:
    return identity.state_root if identity else knowledge(root) / ".runtime"


def developer_file(root: Path) -> Path:
    return (runtime(root) if identity else knowledge(root)) / ".developer"


def developer_name(name: str) -> str:
    if (not name or name.strip() != name or name.startswith(".") or name.endswith(".") or Path(name).is_reserved()
            or any(ord(c) < 32 or c in "/\\:" for c in name)):
        raise ValueError("Expected a single developer directory name")
    return name


def logical(path: Path, root: Path) -> Path:
    if identity:
        return Path(".heap") / path.relative_to(knowledge(root))
    return path.relative_to(root)


def reference(root: Path, ref: str) -> Path:
    """Map persisted .heap references while keeping source paths business-relative."""
    path = Path(ref)
    if identity and path.parts[:1] == (".heap",):
        if ".." in path.parts:
            raise ValueError("Unsafe knowledge reference")
        return knowledge(root).joinpath(*path.parts[1:])
    return root / path


def task_path(root: Path, normalized: str) -> Path | None:
    tasks = knowledge(root) / "tasks"
    path = Path(normalized)
    if ".." in path.parts:
        return None
    candidate = (reference(root, normalized) if path.parts[:1] == (".heap",)
                 else tasks / path)
    if tasks in candidate.parents and candidate.resolve() == candidate:
        return candidate
    return None


def check_tree(directory: Path) -> None:
    """Reject links, special files and junctions before legacy code can follow them."""
    from .identity_files import inspect_path

    if inspect_path(directory):
        for child in directory.iterdir():
            if child.name == ".git" and directory == identity.knowledge_root:
                inspect_path(child)
            elif child.is_dir() and not child.is_symlink():
                check_tree(child)
            else:
                inspect_path(child, directory=False)


def bind(project: Identity) -> None:
    global identity
    identity = project
    os.umask(0o077)


def commit(paths: list[str], message: str) -> None:
    from .private_history import commit_managed

    try:
        commit_managed(identity, paths, message)
    except ValueError as exc:
        raise ValueError(f"Files saved. Retry with heap history retry: {exc}") from exc
