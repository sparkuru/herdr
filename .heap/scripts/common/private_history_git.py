"""Git boundary for the external knowledge tree. No project configuration imports."""

from __future__ import annotations

import os
from pathlib import Path
import re
import stat
import subprocess
from tempfile import TemporaryDirectory

from .context_files import CONTEXT_PATHS as CONTEXT_PATHS
from .identity_files import inspect_path, require

DIRECTORIES = ("spec", "tasks", "workspace", "todo")
LEGACY_ROOTS = ("workflow.md", *DIRECTORIES)
BASE_ROOTS = (*LEGACY_ROOTS, "mainline.md", "config.yaml", "workflows")
PACK_ROOT = "packs"
PACK_MANIFEST = "pack.yaml"
# Only exact file paths are selectable. Never recurse through context/ or
# extend legacy migration and implicit initial commits with project documents.
ROOTS = (*BASE_ROOTS, *CONTEXT_PATHS, PACK_ROOT)
KNOWLEDGE_DIRS = (*DIRECTORIES, "workflows", PACK_ROOT)
CONFIG = b"[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tfilemode = false\n"


def _safe_path_parts(name: str) -> list[str] | None:
    if not isinstance(name, str) or re.search(r'[\\:\x00-\x1f]', name):
        return None
    parts = name.split("/")
    if not all(part and not part.startswith(".") and not part.endswith((" ", "."))
               and not Path(part).is_reserved() for part in parts):
        return None
    return parts


def _managed_pack_file(parts: list[str]) -> bool:
    if len(parts) < 3 or parts[0] != PACK_ROOT:
        return False
    leaf = parts[-1]
    if leaf == PACK_MANIFEST:
        return len(parts) == 3
    return leaf.lower().endswith(".md")


def _pack_descendable(name: str) -> bool:
    # Allow walking safe intermediate directories under packs/ so nested pack
    # docs are discoverable. files() still inspects every entry and only
    # collects managed pack files.
    parts = _safe_path_parts(name)
    return parts is not None and len(parts) >= 2 and parts[0] == PACK_ROOT


def managed(name: str) -> bool:
    parts = _safe_path_parts(name)
    if parts is None:
        return False
    if name in CONTEXT_PATHS:
        return True
    if parts[0] == PACK_ROOT:
        if len(parts) == 1:
            return True
        if len(parts) == 2:
            # Pack id directory (selectable). files() refuses files at this level.
            return True
        return _managed_pack_file(parts)
    return parts[0] in BASE_ROOTS and (parts[0] in KNOWLEDGE_DIRS or len(parts) == 1)


def files(root: Path, paths: list[str]) -> dict[str, bytes]:
    result = {}

    def visit(path: Path) -> None:
        name = path.relative_to(root).as_posix()
        try:
            info = path.lstat()
        except FileNotFoundError:
            return
        is_dir = stat.S_ISDIR(info.st_mode)
        if not managed(name):
            if is_dir and _pack_descendable(name):
                require(inspect_path(path))
                for child in path.iterdir():
                    visit(child)
                return
            require(path.name.lower() != ".git")
            inspect_path(path, directory=is_dir)
            return
        if is_dir:
            require((name not in ROOTS or name in KNOWLEDGE_DIRS) and inspect_path(path))
            for child in path.iterdir():
                visit(child)
        else:
            require(name not in KNOWLEDGE_DIRS and inspect_path(path, directory=False))
            name_parts = name.split("/")
            if name_parts[0] == PACK_ROOT and not _managed_pack_file(name_parts):
                # Never track files at pack id level; only pack.yaml and markdown docs.
                return
            result[name] = path.read_bytes()

    for name in paths:
        parts = _safe_path_parts(name)
        selectable = managed(name)
        if parts is not None and len(parts) == 2 and parts[0] == PACK_ROOT:
            # Only pack id directories are selectable; files at this level are not pack docs.
            selectable = inspect_path(root / name) is not None
        require(selectable)
        path = root / name
        parent = root
        for part in name.split("/")[:-1]:
            parent /= part
            if inspect_path(parent) and name in CONTEXT_PATHS:
                require(not any(os.path.lexists(parent / marker) for marker in (".git", ".heap")))
        visit(path)
    return result


def execute(root: Path, args: list[str], data: bytes = b"", index: Path | None = None,
            business: bool = False) -> bytes:
    env = {key: os.environ[key] for key in ("SYSTEMROOT", "WINDIR") if key in os.environ}
    search = os.defpath if os.name == "posix" else os.environ["PATH"]
    env.update(PATH=search,
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_ATTR_NOSYSTEM="1", GIT_OPTIONAL_LOCKS="0", GIT_ALLOW_PROTOCOL="",
               GIT_NO_REPLACE_OBJECTS="1", GIT_LITERAL_PATHSPECS="1", LC_ALL="C")
    if index:
        env["GIT_INDEX_FILE"] = str(index)
    if not business:
        env.update(GIT_DIR=str(root / ".git"), GIT_WORK_TREE=str(root))
    command = ["git", "--no-pager", "-c", "core.hooksPath=" + os.devnull,
               "-c", "core.fsmonitor=false", "-c", "gc.auto=0",
               "-c", "user.name=Heap", "-c", "user.email=heap@localhost", *args]
    try:
        result = subprocess.run(command, cwd=root, env=env, input=data,
                                capture_output=True, timeout=60)
    except subprocess.TimeoutExpired as exc:
        raise ValueError("Git timed out") from exc
    if result.returncode:
        raise ValueError(result.stderr.decode(errors="replace").strip() or "Git failed")
    return result.stdout


def business_changes(root: Path) -> str:
    """Use only index and filesystem metadata. Avoid invoking clean filters."""
    if execute(root, ["diff-index", "--cached", "--no-ext-diff", "--raw",
                      "HEAD", "--"], business=True):
        return "dirty, staged"
    if execute(root, ["ls-files", "--others", "--exclude-standard", "-z"], business=True):
        return "dirty, untracked"
    entries = execute(root, ["ls-files", "--debug", "-z"], business=True)
    offset = 0
    while offset < len(entries):
        end = entries.index(b"\0", offset)
        name = Path(os.fsdecode(entries[offset:end]))
        require(not name.is_absolute() and ".." not in name.parts)
        info = re.compile(rb"  ctime: [^\n]*\n  mtime: (\d+):(\d+)\n"
                          rb"[^\n]*\n[^\n]*\n  size: (\d+)[^\n]*\n").match(entries, end + 1)
        if not info:
            return "working tree unchecked"
        seconds, nanos, size = map(int, info.groups())
        parent = root
        for part in name.parts[:-1]:
            parent /= part
            if not inspect_path(parent):
                return "dirty, missing"
        try:
            current = (root / name).lstat()
        except FileNotFoundError:
            return "dirty, missing"
        if current.st_size != size or current.st_mtime_ns != seconds * 10**9 + nanos:
            return "possibly dirty, metadata changed"
        offset = info.end()
    return "no changes detected by metadata"


def business_head(root: Path) -> str:
    if not (root / ".git").exists():
        return "no Git"
    try:
        head = execute(root, ["rev-parse", "--verify", "HEAD"], business=True).decode().strip()
        require(re.fullmatch("[0-9a-f]{40,64}", head))
        try:
            changes = business_changes(root)
        except (OSError, ValueError):
            changes = "working tree unchecked"
        return f"{head} ({changes})"
    except (OSError, ValueError):
        return "unborn or unavailable"


def check_metadata(directory: Path) -> None:
    for child in directory.iterdir():
        if stat.S_ISDIR(child.lstat().st_mode):
            require(inspect_path(child))
            check_metadata(child)
        else:
            require(inspect_path(child, directory=False))


def repository(root: Path, create: bool = False) -> None:
    git = root / ".git"
    if not inspect_path(git):
        if not create:
            raise ValueError("Private history is not initialized")
        # Publish a complete repository, even if Git initialization is interrupted.
        with TemporaryDirectory(dir=root) as temp:
            stage = Path(temp)
            execute(stage, ["init", "--template=", "--initial-branch=main"])
            (stage / ".git/config").write_bytes(CONFIG)
            (stage / ".git").rename(git)
    check_metadata(git)
    for redirect in ("commondir", "objects/info/alternates", "objects/info/http-alternates",
                     "config.worktree", "info/grafts", "info/attributes"):
        require(not (git / redirect).exists())
    require((git / "config").read_bytes() == CONFIG)
    require((git / "HEAD").read_bytes() == b"ref: refs/heads/main\n")
    main = git / "refs/heads/main"
    if inspect_path(main, directory=False):
        require(re.fullmatch(rb"[0-9a-f]{40}\n?", main.read_bytes()))
    inspect_path(root / ".gitattributes", directory=False)
    require(inspect_path(git / "objects") and inspect_path(git / "refs"))
