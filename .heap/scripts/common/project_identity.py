"""Trusted installed entry points for discovery, management and private writes."""

from __future__ import annotations

from contextlib import contextmanager
from dataclasses import asdict, dataclass
import hashlib
import json
import os
from pathlib import Path
from typing import Iterator
from uuid import uuid4

from . import identity_registry as registry
from .identity_files import (
    checked_directory, evidence, fingerprint, git_directory, inspect_path,
    marker_id, require,
)

ERRORS = (OSError, ValueError, RuntimeError, OverflowError)


@dataclass(frozen=True)
class Identity:
    status: str
    business_root: Path | None = None
    project_id: str | None = None
    copy_id: str | None = None
    knowledge_root: Path | None = None
    state_root: Path | None = None
    session_root: Path | None = None
    relocated: bool = False

    def public(self) -> dict:
        return {key: str(value) if isinstance(value, Path) else value
                for key, value in asdict(self).items() if value is not None and value is not False}


def private(root: Path, project: str, copy: str, relocated: bool,
            host: str, session: str) -> Identity:
    projects = registry.home() / "projects"
    base = projects / project
    knowledge = base / "knowledge"
    state = base / "state" / copy
    for path in (projects, base, knowledge, state.parent, state):
        inspect_path(path, private=True)
    pointer = None
    if host and session:
        key = hashlib.sha256(json.dumps([host, session]).encode()).hexdigest()
        pointer = state / "sessions" / key
        inspect_path(pointer.parent, private=True)
        inspect_path(pointer, private=True)
    return Identity("private", root, project, copy, knowledge, state, pointer, relocated)


def missing_on_same_device(old: Path, device: int) -> bool:
    try:
        old.lstat()
    except FileNotFoundError:
        for parent in old.parents:
            if inspect_path(parent):
                return checked_directory(parent).stat().st_dev == device
    return False


def reused_gitdir(root: Path, git: Path, projects: dict) -> bool:
    # Linked worktrees share objects (index 2), never the per-copy gitdir.
    key = fingerprint(git)
    for _, _, record in registry.entries(projects):
        identity = record["identity"]
        if len(identity) == 3 and identity[1] == key and identity[0] != fingerprint(root):
            return True
    return False


def resolve(cwd: Path, projects: dict, host: str = "", session: str = "") -> Identity:
    base = registry.home()
    if cwd.is_relative_to(base):
        return Identity("unmanaged")
    records = list(registry.entries(projects))
    for root in (cwd, *cwd.parents):
        local = root / ".heap"
        if local == base and not registry.home_checkout(base):
            break
        shared = inspect_path(local)
        git = git_directory(root)
        if git and reused_gitdir(root, git, projects):
            return Identity("conflict")
        marker = marker_id(git)
        info = root.stat()
        matches = [(p, c, r) for p, c, r in records
                   if Path(r["root"]) == root or r["identity"][0][:2] == [info.st_dev, info.st_ino]]
        if shared:
            if matches or marker is not None:
                return Identity("conflict")
            legacy = inspect_path(local / ".private", directory=False)
            return Identity("legacy-private" if legacy else "shared", root)
        if matches:
            if len(matches) != 1:
                return Identity("conflict")
            project, copy, record = matches[0]
            old = Path(record["root"])
            if (record["identity"] != evidence(root, git)
                    or marker != (project if record["marked"] else None)
                    or (old != root and not missing_on_same_device(old, info.st_dev))):
                return Identity("conflict")
            return private(root, project, copy, old != root, host, session)
        if marker is not None:
            return Identity("conflict")
        if git:
            return Identity("unmanaged", root if inspect_path(git / "HEAD", directory=False) else None)
    return Identity("unmanaged")


def current(cwd: Path | None) -> Path:
    return checked_directory(cwd if cwd is not None else Path.cwd())


def probe(cwd: Path | None = None, *, host: str = "", session: str = "") -> Identity:
    """Read-only. A negative result never contains registry data."""
    try:
        return resolve(current(cwd), registry.load(), host, session)
    except ERRORS:
        return Identity("unavailable")


@contextmanager
def checked_write(expected: Identity, cwd: Path | None = None, *,
                  host: str = "", session: str = "") -> Iterator[Identity]:
    """Hold through the write. Caller creates private directories one level at a time."""
    require(expected.status == "private")
    with registry.locked() as projects:
        actual = resolve(current(cwd), projects, host, session)
        require(actual == expected)
        yield actual


def target(cwd: Path, projects: dict) -> Path:
    """Select a Git or registered boundary, otherwise register the exact directory."""
    base = registry.home()
    require(not cwd.is_relative_to(base))
    paths = {Path(record["root"]) for _, _, record in registry.entries(projects)}
    for root in (cwd, *cwd.parents):
        if root == base.parent:
            break
        require(not inspect_path(root / ".heap"))
        git = git_directory(root)
        if git and not inspect_path(git / "HEAD", directory=False):
            require(root != cwd)
            break
        if root in paths or git:
            return root
    require(not base.is_relative_to(cwd))
    return cwd


def publish_marker(git: Path, project: str) -> None:
    import tempfile

    directory = git / "heap"
    directory.mkdir(mode=0o700, exist_ok=True)
    require(inspect_path(directory, private=True))
    with tempfile.NamedTemporaryFile(dir=directory, delete=False) as stream:
        tmp = Path(stream.name)
        try:
            stream.write((project + "\n").encode("ascii"))
            stream.close()
            os.link(tmp, directory / "project-id")
        finally:
            tmp.unlink()


def save_with_marker(projects: dict, git: Path | None, project: str, *, remove: bool = False) -> None:
    """Under the registry lock, compensate a failed save using the original inode."""
    require(git and os.access(registry.home(), os.W_OK | os.X_OK))
    marker = git / "heap/project-id"
    if remove:
        require(marker_id(git) == project)
        backup = marker.with_name(f".project-id-{uuid4()}")
        marker.rename(backup)
        try:
            registry.save(projects)
        except BaseException:
            backup.rename(marker)
            raise
        backup.unlink()
    else:
        publish_marker(git, project)
        try:
            registry.save(projects)
        except BaseException:
            require(marker_id(git) == project)
            marker.unlink()
            raise


def manage(action: str, project_id: str | None = None, *, git_marker: bool = False,
           cwd: Path | None = None,
           expected_binding: tuple[Path, str, str] | None = None) -> Identity:
    """Explicit management only. Attach shares knowledge with a fresh copy state."""
    require(action in ("register", "attach", "detach", "relocate"))
    here = current(cwd)
    with registry.locked() as projects:
        found = resolve(here, projects)
        if expected_binding is not None:
            require(action == "detach")
            if here != found.business_root or expected_binding != (
                found.business_root, found.project_id, found.copy_id
            ):
                raise ValueError("Project binding changed during uninstall. Check heap probe.")
        if found.status == "private":
            require(found.business_root and found.project_id and found.copy_id)
            root = found.business_root
            copies = projects[found.project_id]
            record = copies[found.copy_id]
            require(resolve(current(cwd), projects) == found)
            if action == "detach":
                del copies[found.copy_id]
                if record["marked"]:
                    save_with_marker(projects, git_directory(root), found.project_id, remove=True)
                else:
                    registry.save(projects)
                return Identity("detached")
            require(action in ("register", "relocate") or project_id == found.project_id)
            if found.relocated:
                record["root"] = str(root)
            if git_marker and not record["marked"]:
                record["marked"] = True
                save_with_marker(projects, git_directory(root), found.project_id)
            elif found.relocated:
                registry.save(projects)
            return resolve(here, projects)

        require(action in ("register", "attach"))
        root = target(here, projects)
        git = git_directory(root)
        require(not git or not reused_gitdir(root, git, projects))
        identity = evidence(root, git)
        marker = marker_id(git)
        if action == "attach":
            require(project_id in projects)
            project = project_id
            require(marker is None or marker == project)
        else:
            require(marker is None)
            project = str(uuid4())
            projects[project] = {}
        for owner, copy, record in list(registry.entries(projects)):
            if record["identity"][0] == identity[0] or Path(record["root"]) == root:
                require(action == "attach" and owner == project)
                del projects[owner][copy]
        copy = str(uuid4())
        private(root, project, copy, False, "", "")
        require(target(current(cwd), projects) == root)
        require(git_directory(root) == git and evidence(root, git) == identity)
        require(marker_id(git) == marker)
        projects[project][copy] = {
            "root": str(root), "identity": identity, "marked": git_marker or marker is not None,
        }
        if git_marker and marker is None:
            save_with_marker(projects, git, project)
        else:
            registry.save(projects)
        return resolve(here, projects)
