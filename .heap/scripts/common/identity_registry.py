"""Versioned private registry. Preserve empty projects after the last detach."""

from __future__ import annotations

from contextlib import contextmanager
import json
import os
from pathlib import Path
from typing import Iterator
from uuid import UUID

from .identity_files import checked_directory, inspect_path, require
from .io import write_json


def home() -> Path:
    return checked_directory(Path.home()) / ".heap"


def valid_id(value: str) -> bool:
    if not isinstance(value, str):
        return False
    parsed = UUID(value)
    return parsed.version == 4 and str(parsed) == value


def unique(pairs: list) -> dict:
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def entries(projects: dict) -> Iterator[tuple[str, str, dict]]:
    for project, copies in projects.items():
        for copy, record in copies.items():
            yield project, copy, record


def home_checkout(base: Path) -> bool:
    """A pre-existing Shared checkout may itself be HOME, without private storage."""
    if (not inspect_path(base)
            or inspect_path(base / "registry.json", directory=False)
            or inspect_path(base / "projects")):
        return False
    # Offline Shared checkouts can predate installation of the project runtime.
    return bool(
        (inspect_path(base / "scripts")
         and inspect_path(base / "scripts/heap.py", directory=False))
        or (inspect_path(base / "workflow.md", directory=False)
            and inspect_path(base / "spec"))
    )


def load() -> dict:
    base = home()
    if home_checkout(base) or not inspect_path(base, private=True):
        return {}
    path = base / "registry.json"
    if not inspect_path(path, directory=False, private=True):
        return {}
    data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)
    require(isinstance(data, dict) and set(data) == {"schema", "projects"})
    require(type(data["schema"]) is int and data["schema"] == 1)
    projects = data["projects"]
    require(isinstance(projects, dict))
    for project, copies in projects.items():
        require(valid_id(project) and isinstance(copies, dict))
    seen = set()
    for _, copy, record in entries(projects):
        require(valid_id(copy) and isinstance(record, dict))
        require(set(record) == {"root", "identity", "marked"})
        root = record["root"]
        require(isinstance(root, str) and "\0" not in root and Path(root).is_absolute())
        require(str(Path(root)) == root and ".." not in Path(root).parts)
        require(type(record["marked"]) is bool)
        identity = record["identity"]
        require(isinstance(identity, list) and len(identity) in (1, 3))
        require(not record["marked"] or len(identity) == 3)
        for item in identity:
            require(isinstance(item, list) and len(item) == 3)
            require(all(type(n) is int and n >= 0 for n in item) and all(item[1:]))
        # Reject ambiguous older registrations before any marker mutation.
        keys = [copy, Path(root), tuple(identity[0])]
        if len(identity) == 3:
            keys.append(("gitdir", *identity[1]))
        for key in keys:
            require(key not in seen)
            seen.add(key)
    return projects


@contextmanager
def locked() -> Iterator[dict]:
    """Serialize registration and checked private writes across processes."""
    base = home()
    require(not home_checkout(base))
    base.mkdir(mode=0o700, exist_ok=True)
    require(inspect_path(base, private=True))
    if os.name == "posix":
        import fcntl

        fd = os.open(base, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            yield load()
        finally:
            os.close(fd)
    else:
        import msvcrt

        lock = base / "registry.lock"
        inspect_path(lock, directory=False)
        with lock.open("a+b") as stream:
            msvcrt.locking(stream.fileno(), msvcrt.LK_LOCK, 1)
            yield load()


def save(projects: dict) -> None:
    path = home() / "registry.json"
    inspect_path(path, directory=False, private=True)
    require(write_json(path, {"schema": 1, "projects": projects}))
