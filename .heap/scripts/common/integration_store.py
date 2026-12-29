"""User-owned hook destinations and reversible writes under the identity lock."""

from __future__ import annotations

import json
import os
from pathlib import Path
import re
import secrets
import stat
from typing import Callable, NamedTuple

from .identity_files import inspect_path, require
from .identity_registry import home, unique

EVENTS = ["SessionStart", "UserPromptSubmit", "SubagentStart"]
HOSTS = {"codex": ("CODEX_HOME", "hooks.json"), "claude": ("CLAUDE_CONFIG_DIR", "settings.json")}


def store(host: str, kind: str) -> Path:
    require(re.fullmatch(r"[a-z][a-z0-9-]{0,39}", host))
    return home() / "integrations" / f"{host}.{kind}.json"


class FileState(NamedTuple):
    # Reading may update atime, so exclude it from conflict detection.
    dev: int
    ino: int
    uid: int
    gid: int
    mode: int
    mtime_ns: int
    ctime_ns: int
    attrs: dict[str, bytes]

    def matches(self, info: os.stat_result) -> bool:
        return (self.dev, self.ino) == (info.st_dev, info.st_ino)

    def access(self) -> tuple:
        return self.uid, self.gid, self.mode, self.attrs


def metadata(fd: int) -> FileState:
    info = os.fstat(fd)
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o7000)
    attrs = {}
    if hasattr(os, "listxattr"):
        attrs = {key: os.getxattr(fd, key) for key in os.listxattr(fd)}
    return FileState(info.st_dev, info.st_ino, info.st_uid, info.st_gid, info.st_mode,
                     info.st_mtime_ns, info.st_ctime_ns, attrs)


def publish(directory: int, name: str, data: bytes | None, before: FileState | None,
            validate: Callable[[], None], restore: FileState | None = None) -> FileState | None:
    """Stage beside the actual destination and recheck the caller's path before publication."""
    if before:
        # Opening without truncation checks effective permissions, including ACLs.
        fd = os.open(name, os.O_WRONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
        try:
            require(before.matches(os.fstat(fd)))
        finally:
            os.close(fd)
    if data is None:
        validate()
        os.unlink(name, dir_fd=directory)
        return None

    temp = ".heap-integration-" + secrets.token_hex(16)
    fd = os.open(temp, os.O_RDWR | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=directory)
    try:
        with os.fdopen(fd, "w+b") as stream:
            stream.write(data)
            stream.flush()
            original = restore or before
            if original:
                os.fchown(fd, original.uid, original.gid)
                os.fchmod(fd, stat.S_IMODE(original.mode))
                for key, value in original.attrs.items():
                    os.setxattr(fd, key, value)
            os.fsync(fd)
            staged = metadata(fd)
            require(not original or staged.access() == original.access())
            validate()
            stream.seek(0)
            require(stream.read() == data and metadata(fd) == staged)
            require(staged.matches(os.stat(temp, dir_fd=directory, follow_symlinks=False)))
            if before:
                os.replace(temp, name, src_dir_fd=directory, dst_dir_fd=directory)
            else:
                os.link(temp, name, src_dir_fd=directory, dst_dir_fd=directory, follow_symlinks=False)
                os.unlink(temp, dir_fd=directory)
            return metadata(fd)
    finally:
        try:
            os.unlink(temp, dir_fd=directory)
        except FileNotFoundError:
            pass


class Destination(NamedTuple):
    path: Path
    link: tuple[int, int, int] | None = None


def destination(path: Path) -> Destination:
    """Only existing user config links may redirect a write, never into Heap state."""
    try:
        entry = path.lstat()
    except FileNotFoundError:
        return Destination(path)
    if not stat.S_ISLNK(entry.st_mode):
        return Destination(path)
    resolved = path.resolve(strict=True)
    require(not resolved.is_relative_to(home()))
    require(inspect_path(resolved, directory=False))
    return Destination(resolved, (entry.st_dev, entry.st_ino, entry.st_ctime_ns))


def snapshot(path: Path, *, source: bool = False) -> tuple[str | None, FileState | None, Destination]:
    require(path.is_absolute() and ".." not in path.parts)
    protected_root = Path.home() if source else home()
    protected = source or path.is_relative_to(protected_root)
    for parent in reversed(path.parents):
        info = inspect_path(parent)
        if info and protected and parent.is_relative_to(protected_root):
            require(info.st_uid == os.geteuid() and not info.st_mode & 0o022)
    dest = Destination(path) if protected else destination(path)
    info = inspect_path(dest.path, directory=False)
    if not info:
        require(dest.link is None)
        return None, None, dest
    if protected:
        require(info.st_uid == os.geteuid() and not info.st_mode & 0o022)
    fd = os.open(dest.path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        state = metadata(fd)
        require(state.matches(info) and info.st_size <= 4194304)
        data = stream.read(4194305)
        require(len(data) <= 4194304)
        if dest.link:
            require(destination(path) == dest and state.matches(path.stat()))
        return data.decode("utf-8"), state, dest


def replace(path: Path, before: tuple, text: str | None,
            restore: FileState | None = None, check: Callable[[], None] | None = None) -> FileState | None:
    data = text.encode() if text is not None else None
    require(data is None or len(data) <= 4194304)
    actual = before[2].path
    directory = os.open(actual.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        def validate() -> None:
            if check:
                check()
            require(snapshot(path) == before)
            require(os.path.samestat(os.fstat(directory), actual.parent.stat()))

        validate()
        return publish(directory, actual.name, data, before[1], validate, restore)
    finally:
        os.close(directory)


def commit(changes: list, validate: Callable[[], None] | None = None) -> None:
    """Caller holds identity_registry.locked. Undo only bytes still matching our own write."""
    done = []
    made = []
    try:
        for path, before, text in changes:
            # A previously created config may now be a linked dotfile.
            if text is None and before[2].link:
                text = "{}" if path.suffix == ".json" else ""
            if before[0] == text:
                continue
            require(snapshot(path) == before)
            for parent in reversed(path.parents):
                if not inspect_path(parent):
                    parent.mkdir(mode=0o700)
                    made.append(parent)
            written = replace(path, before, text, check=validate)
            done.append((path, (text, written, before[2]), before[0], before[1]))
        if validate:
            validate()
    except Exception:
        for change in reversed(done):
            replace(*change)
        for parent in reversed(made):
            if not any(parent.iterdir()):
                parent.rmdir()
        raise


def template(raw: str | None) -> dict:
    if raw is None:
        raise ValueError("Missing integration template")
    data = json.loads(raw, object_pairs_hook=unique)
    require(isinstance(data, dict) and set(data) == {"host", "config", "events", "merge"})
    host = data["host"]
    store(host, "template")
    require(host not in (*HOSTS, "opencode", "heap", "git", "ssh", "config"))
    require(data["config"] in (f".{host}/hooks.json", f".{host}/settings.json"))
    require(data["merge"] == "hooks" and isinstance(data["events"], list))
    events = data["events"]
    require(events and len(set(events)) == len(events) and set(events) <= set(EVENTS))
    return data


def register(path: Path) -> dict:
    data = template(snapshot(path.absolute(), source=True)[0])
    dest = store(data["host"], "template")
    before = snapshot(dest)
    require(before[0] is None or template(before[0]) == data)
    commit([(dest, before, json.dumps(data, sort_keys=True))])
    return data


def target(host: str) -> tuple[Path, list]:
    if host == "opencode":
        base = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
        root = base / "opencode"
        require(root.is_relative_to(Path.home()) and not root.is_relative_to(home()))
        return root / "plugins/heap-private.js", ["context", "execute.before"]
    if host in HOSTS:
        env, file = HOSTS[host]
        root = Path(os.environ.get(env) or Path.home() / ("." + host))
        require(root.is_relative_to(Path.home()) and root != Path.home())
        require(not root.is_relative_to(home()))
        return root / file, EVENTS
    data = template(snapshot(store(host, "template"))[0])
    require(data["host"] == host)
    return Path.home() / data["config"], data["events"]
