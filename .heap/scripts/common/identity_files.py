"""Local identity evidence. No Git commands, project imports or config evaluation."""

from __future__ import annotations

import os
from pathlib import Path
import stat
import sys


def require(condition: object) -> None:
    if not condition:
        raise ValueError("Invalid or unsafe project metadata")


def inspect_path(path: Path, *, directory: bool = True, private: bool = False) -> os.stat_result | None:
    try:
        info = path.lstat()
    except FileNotFoundError:
        return None
    require(not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)
    if directory:
        require(stat.S_ISDIR(info.st_mode))
    else:
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1)
    if private and os.name == "posix":
        require(info.st_uid == os.geteuid() and not info.st_mode & 0o077)
    return info


def checked_directory(path: Path) -> Path:
    require(path.is_absolute() and ".." not in path.parts)
    for part in (*reversed(path.parents), path):
        require(inspect_path(part))
    return path


def read_small(path: Path) -> str:
    info = inspect_path(path, directory=False)
    require(info and info.st_size <= 4096)
    return path.read_text(encoding="utf-8").rstrip("\r\n")


def referenced_directory(base: Path, value: str) -> Path:
    require(value and "\n" not in value)
    path = base / value
    # Git worktrees use ../.. in commondir. Check components before collapsing.
    for part in (*reversed(path.parents), path):
        require(inspect_path(part))
    return Path(os.path.abspath(path))


def git_directory(root: Path) -> Path | None:
    dot = root / ".git"
    try:
        info = dot.lstat()
    except FileNotFoundError:
        return None
    if stat.S_ISDIR(info.st_mode):
        git = checked_directory(dot)
    else:
        line = read_small(dot)
        require(line.startswith("gitdir: "))
        git = referenced_directory(root, line[8:])
    shared_directory(git)
    return git


def shared_directory(git: Path) -> Path:
    """Check both boundaries even when probing an unregistered worktree."""
    private = checked_directory(Path.home()) / ".heap"
    require(not git.is_relative_to(private))
    common = git / "commondir"
    shared = (referenced_directory(git, read_small(common))
              if inspect_path(common, directory=False) else git)
    require(not shared.is_relative_to(private))
    inspect_path(shared / "objects")
    return shared


def birth_ns(path: Path, info: os.stat_result) -> int:
    """A recycled inode must never authorize a replacement directory."""
    if hasattr(info, "st_birthtime"):
        return int(info.st_birthtime * 1_000_000_000)
    if os.name == "nt":
        return info.st_ctime_ns
    if sys.platform == "linux":
        # Linux statx ABI: mask at 0, inode at 32, btime at 80.
        import ctypes
        import struct

        statx = getattr(ctypes.CDLL(None), "statx", None)
        require(statx)
        buf = ctypes.create_string_buffer(256)
        mask = 0x800  # STATX_BTIME
        require(statx(-100, os.fsencode(path), 0x100, mask | 0x100, buf) == 0)
        require(struct.unpack_from("I", buf)[0] & mask)
        require(struct.unpack_from("Q", buf, 32)[0] == info.st_ino)
        seconds, nanos = struct.unpack_from("qI", buf, 80)
        return seconds * 1_000_000_000 + nanos
    raise ValueError("No stable creation time")


def fingerprint(path: Path) -> list[int]:
    info = path.lstat()
    require(stat.S_ISDIR(info.st_mode) and info.st_ino)
    born = birth_ns(path, info)
    require(born > 0)
    return [info.st_dev, info.st_ino, born]


def evidence(root: Path, git: Path | None) -> list[list[int]]:
    result = [fingerprint(root)]
    if git:
        require(inspect_path(git / "HEAD", directory=False))
        shared = shared_directory(git)
        result.extend([fingerprint(git), fingerprint(shared / "objects")])
    return result


def marker_id(git: Path | None) -> str | None:
    if git and inspect_path(git / "heap"):
        marker = git / "heap/project-id"
        if inspect_path(marker, directory=False):
            return read_small(marker)
    return None
