"""Physical context documents only. Pass the absolute business root.

discover_context(root, kind=None) -> list[ContextFile] (includes missing slots).
read_context(root, kind, source=None) -> str (exact UTF-8 text).
select_context(root, kind, source=None, *, create=False) -> ContextFile.
write_context(root, kind, text, source=None, *, expected=None) -> ContextFile.
Omit expected for create-only. For edits pass the previously selected record.
source accepts a source name or exact logical_path to disambiguate within it.
Private callers follow heap.py: bind inside checked_write and hold through write.
Failures raise ValueError or OSError. No history, prompts or automatic migration.
"""

from __future__ import annotations

from dataclasses import dataclass
import hashlib
import os
import re
import stat
from pathlib import Path
from typing import Callable, Iterator
from uuid import uuid4

from . import private_runtime as runtime
from .git import run_git
from .identity_files import inspect_path, require
from .integration_store import metadata, publish
from .project_identity import probe

CONTEXT_TYPES = (
    "PROJECT", "WORKSPACE", "AGENTS", "DESIGN", "ARCHITECTURE", "REQUIREMENTS",
    "SPEC", "PLAN", "TASKS", "SECURITY", "TESTING", "CONTRIBUTING", "DECISIONS",
    "MEMORY", "GLOSSARY", "ROADMAP",
)
PROJECT_PATHS = {kind: f"context/{kind}.md" for kind in CONTEXT_TYPES if kind != "WORKSPACE"}
CONTEXT_PATHS = ("AGENTS.md", *PROJECT_PATHS.values())
MAX_BYTES = 1024 * 1024


@dataclass(frozen=True)
class ContextFile:
    kind: str
    source: str  # repository, shared, private, workspace
    scope: str  # project, docs, workspace
    logical_path: str
    status: str  # available, missing, unreadable
    writable: bool
    digest: str | None = None
    error: str | None = None
    revision: str | None = None

    @property
    def available(self) -> bool:
        return self.status == "available"


@dataclass(frozen=True)
class _Slot:
    source: str
    scope: str
    logical: str
    path: Path
    base: Path


def _slots(root: Path, kind: str) -> Iterator[_Slot]:
    name = kind + ".md"
    base = runtime.knowledge(root)
    if kind == "WORKSPACE":
        state = runtime.runtime(root)
        yield _Slot("workspace", "workspace", ".heap/.runtime/context/" + name,
                    state / "context" / name, state if runtime.identity else base)
        return

    yield _Slot("repository", "project", name, root / name, root)
    yield _Slot("repository", "docs", "docs/" + name, root / "docs" / name, root)
    source = "private" if runtime.identity else "shared"
    yield _Slot(source, "project", ".heap/" + PROJECT_PATHS[kind], base / PROJECT_PATHS[kind], base)
    if runtime.identity and kind == "AGENTS":
        yield _Slot(source, "project", ".heap/" + name, base / name, base)


def _check_root(root: Path) -> None:
    actual = probe(root)
    bound = actual == runtime.identity if runtime.identity else actual.status == "shared"
    if actual.business_root != root or not bound:
        raise ValueError("Unverified context project or copy. Check heap probe.")


def _parent(slot: _Slot, *, create: bool = False) -> Path:
    """Validate every component, including nested repository boundaries."""
    parent = slot.base
    if not inspect_path(parent):
        raise ValueError("Missing context root. Check project initialization.")
    if slot.source in ("shared", "workspace") and os.path.lexists(parent / ".git"):
        raise ValueError("Nested project boundary")
    for part in slot.path.parent.relative_to(parent).parts:
        child = parent / part
        if not inspect_path(child):
            if not create:
                break
            child.mkdir(mode=0o700, exist_ok=True)
            require(inspect_path(child))
        if os.path.lexists(child / ".git") or os.path.lexists(child / ".heap"):
            raise ValueError("Nested project boundary")
        parent = child
    return parent


def can_write(path: Path) -> bool:
    info = path.lstat()
    directory = stat.S_ISDIR(info.st_mode)
    if os.name == "posix":
        if info.st_uid != os.geteuid() or not info.st_mode & 0o200:
            return False
        if not directory and info.st_mode & 0o7000:
            return False
    return os.access(path, os.W_OK | os.X_OK if directory else os.W_OK)


def _workspace_safe(root: Path, logical: str) -> bool:
    # check-ignore alone can miss an already tracked file below an ignored dir.
    code, top, _ = run_git(["rev-parse", "--show-toplevel"], cwd=root)
    if code or Path(top.strip()) != root:
        return False
    code, tracked, _ = run_git(["ls-files", "--stage", "--", logical], cwd=root)
    return (code == 0 and not tracked
            and run_git(["check-ignore", "-q", "--", logical], cwd=root)[0] == 0)


def display_text(text: str) -> str:
    """Escape terminal and bidi controls for human output. Keep tabs and CRLF."""
    return re.sub(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f\u061c\u200e\u200f"
                  r"\u2028-\u202e\u2066-\u2069\ud800-\udfff]|\r(?!\n)",
                  lambda match: ascii(match.group())[1:-1], text)


def decode_document(data: bytes) -> str:
    if len(data) > MAX_BYTES or b"\0" in data:
        raise ValueError("Expected a UTF-8 text file of at most 1 MiB")
    return data.decode("utf-8")


def _read(path: Path, info: os.stat_result) -> bytes:
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    with os.fdopen(os.open(path, flags | getattr(os, "O_BINARY", 0)), "rb") as stream:
        require(os.path.samestat(info, os.fstat(stream.fileno())))
        data = stream.read(MAX_BYTES + 1)
        after = os.fstat(stream.fileno())
        require(after.st_nlink == 1 and after.st_ctime_ns == info.st_ctime_ns
                and after.st_mtime_ns == info.st_mtime_ns and after.st_size == len(data))
        return data


def _inspect(root: Path, kind: str, slot: _Slot) -> tuple[ContextFile, str]:
    fields = (kind, slot.source, slot.scope, slot.logical)
    try:
        parent = _parent(slot)
        info = inspect_path(slot.path, directory=False) if parent == slot.path.parent else None
        writable = slot.source != "repository" and can_write(parent)
        error = None
        if slot.source == "workspace" and not runtime.identity and not _workspace_safe(root, slot.logical):
            writable = False
            error = "Ensure WORKSPACE.md is ignored and untracked in this Git checkout"
        if info is None:
            binding = hashlib.sha256(repr((root, runtime.identity)).encode()).hexdigest()
            return ContextFile(*fields, "missing", writable and slot.logical != ".heap/AGENTS.md",
                               error=error, revision=binding), ""
        if info.st_size > MAX_BYTES:
            raise ValueError("Context file exceeds 1 MiB")
        data = _read(slot.path, info)
        text = decode_document(data)
        writable = writable and can_write(slot.path)
        digest = hashlib.sha256(data).hexdigest()
        version = (runtime.identity, root, info.st_dev, info.st_ino, info.st_ctime_ns,
                   info.st_mtime_ns, info.st_mode, digest)
        revision = hashlib.sha256(repr(version).encode()).hexdigest()
        return ContextFile(*fields, "available", writable, digest, error, revision), text
    except (OSError, ValueError) as exc:
        reason = exc.strerror if isinstance(exc, OSError) else str(exc)
        return ContextFile(*fields, "unreadable", False, error=reason), ""


@dataclass(frozen=True)
class _Snapshot:
    slot: _Slot
    record: ContextFile
    text: str


def _scan(root: Path, kind: str) -> list[_Snapshot]:
    kind = kind.upper()
    if kind not in CONTEXT_TYPES:
        raise ValueError("Unknown context type")
    rows = [_Snapshot(slot, *_inspect(root, kind, slot)) for slot in _slots(root, kind)]
    if kind == "AGENTS" and runtime.identity:
        # Never create a legacy file or offer a parallel copy when it exists.
        if rows[-1].record.status == "missing":
            rows.pop()
        elif rows[-2].record.status == "missing":
            rows.pop(-2)
    return rows


def discover_context(root: Path, kind: str | None = None) -> list[ContextFile]:
    """Equal digests identify byte-identical available sources. Keep both labels."""
    _check_root(root)
    kinds = CONTEXT_TYPES if kind is None else (kind,)
    return [row.record for name in kinds for row in _scan(root, name)]


def _select(root: Path, kind: str, source: str | None, create: bool) -> _Snapshot:
    _check_root(root)
    rows = [row for row in _scan(root, kind)
            if source is None or source in (row.record.source, row.record.logical_path)]
    existing = [row for row in rows if row.record.status != "missing"]
    if create and existing:
        paths = ", ".join(row.record.logical_path for row in existing)
        raise ValueError(f"Context already exists. Reuse {paths} or select another source.")
    candidates = [row for row in rows if row.record.source != "repository"] if create else existing
    if not candidates:
        raise ValueError(f"No matching context source for {kind}")
    if len(candidates) > 1:
        paths = ", ".join(row.record.logical_path for row in candidates)
        raise ValueError(f"Ambiguous context. Select a source or logical path from {paths}")
    selected = candidates[0]
    record = selected.record
    if record.status == "unreadable" or (create and not record.writable):
        raise ValueError(f"{record.logical_path}: {record.error or 'read-only'}")
    if create and record.source == "shared" and os.path.lexists(root / ".git"):
        # A sparse or locally deleted tracked file is not a free destination.
        code, tracked, _ = run_git(["ls-files", "--stage", "--", record.logical_path], cwd=root)
        if code or tracked:
            raise ValueError(f"Check tracked or sparse context path: {record.logical_path}")
    return selected


def select_context(root: Path, kind: str, source: str | None = None, *,
                   create: bool = False) -> ContextFile:
    return _select(root, kind, source, create).record


def read_context(root: Path, kind: str, source: str | None = None) -> str:
    return _select(root, kind, source, False).text


def publish_document(path: Path, data: bytes | None, existing: bool,
                     validate: Callable[[], None]) -> None:
    """Keep access metadata when editing or restoring an existing document."""
    if os.name == "posix":
        import fcntl

        directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            fcntl.flock(directory, fcntl.LOCK_EX)

            def recheck() -> None:
                validate()
                require(os.path.samestat(os.fstat(directory), path.parent.lstat()))

            recheck()
            before = None
            if existing:
                fd = os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
                try:
                    before = metadata(fd)
                    require(before.uid == os.geteuid() and before.mode & 0o200)
                finally:
                    os.close(fd)
            publish(directory, path.name, data, before, recheck)
        finally:
            os.close(directory)
        return

    if data is None:
        validate()
        path.unlink()
        return
    temp = path.with_name(f".{path.name}.{uuid4().hex}.tmp")
    stream = temp.open("xb")
    try:
        with stream:
            stream.write(data)
            stream.flush()
            staged = os.fstat(stream.fileno())
        validate()
        check = temp.lstat()
        require(os.path.samestat(staged, check) and check.st_nlink == 1
                and check.st_size == len(data) and staged.st_mtime_ns == check.st_mtime_ns)
        if existing:
            os.replace(temp, path)
        else:
            os.link(temp, path)
    finally:
        temp.unlink(missing_ok=True)


def _publish(root: Path, selected: _Snapshot, source: str | None, data: bytes) -> None:
    slot, before = selected.slot, selected.record
    _parent(slot, create=True)

    def validate() -> None:
        current = _select(root, before.kind, source, not before.available)
        if current.record != before or current.slot != slot:
            raise ValueError("Context changed during write. Read it again.")

    publish_document(slot.path, data, before.available, validate)


def write_context(root: Path, kind: str, text: str, source: str | None = None, *,
                  expected: ContextFile | None = None) -> ContextFile:
    """Create exclusively or replace a reviewed snapshot. Never infer a path from it."""
    data = text.encode("utf-8")
    decode_document(data)
    selected = _select(root, kind, source, expected is None or not expected.available)
    before = selected.record
    if not before.writable:
        raise ValueError(f"{before.logical_path}: {before.error or 'read-only'}")
    if expected is not None and expected != before:
        raise ValueError("Context changed since selection. Read it again.")
    _publish(root, selected, source, data)
    return select_context(root, kind, before.logical_path)
