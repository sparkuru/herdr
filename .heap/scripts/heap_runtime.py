"""Select a stable user command without redirecting in-flight subprocesses."""

from __future__ import annotations

import __main__
import json
import os
from pathlib import Path
import re
import sys
from typing import NamedTuple

from common.identity_files import checked_directory, git_directory, inspect_path, read_small, require
from common.identity_registry import unique

ENTRY = Path("dist/templates/trellis/scripts/heap.py")
SCRIPT = Path(__file__).with_name("heap.py")
VERSION = re.compile(r"heap-[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}")


def runtime(entry: Path = SCRIPT) -> list[str]:
    return [str(Path(sys.executable).resolve(strict=True)), "-IS", str(entry), "--distribution"]


def metadata(path: Path) -> dict:
    info = inspect_path(path, directory=False)
    require(info and info.st_size <= 1048576)
    value = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)
    require(isinstance(value, dict))
    return value


def link(path: Path, target: str) -> None:
    require(path.lstat().st_uid == os.geteuid() and os.readlink(path) == target)


def package(root: Path) -> str:
    require(root.lstat().st_uid == os.geteuid() and not root.lstat().st_mode & 0o002)
    checked_directory((root / ENTRY).parent)
    require(inspect_path(root / ENTRY, directory=False))
    manifest = metadata(root / "package.json")
    require(manifest.get("name") == "@sparkuru/heap" and isinstance(manifest.get("version"), str)
            and manifest["version"].strip())
    launcher = checked_directory(root / "bin") / "heap.js"
    require(inspect_path(launcher, directory=False) and os.access(launcher, os.X_OK))
    link(root / "bin/heap", "heap.js")
    build = read_small(root / "BUILD_ID")
    require(build.strip() and build.isprintable())
    return build


def development(root: Path) -> None:
    build = package(root)
    require(re.fullmatch(r"[0-9a-f]{12,64}", build))
    require(root.name == "heap-p11" or re.fullmatch(build + r"-[A-Za-z0-9]{6}", root.name))
    require(inspect_path(checked_directory(root / "dist/cli") / "index.js", directory=False))


def installed(prefix: Path, root: Path, build: str) -> None:
    receipt = prefix / ".heap-installer.json"
    info = inspect_path(receipt, directory=False)
    require(info and info.st_uid == os.geteuid() and not info.st_mode & 0o022)
    state = metadata(receipt)
    versions = state.get("versions")
    require(state.get("format") == 1 and state.get("prefix") == str(prefix)
            and state.get("home") == str(Path.home()) and isinstance(versions, list)
            and versions and isinstance(versions[0], dict))
    require(versions[0].get("id") == root.name and versions[0].get("buildId", build) == build)
    link(prefix / "current", "versions/" + root.name)


class Binding(NamedTuple):
    entry: Path
    checkout_dist: Path | None = None
    installer: bool = False

    def recheck(self, action: str) -> None:
        require(binding(action) == self)

    def check_previous(self, previous: list[str], args: list[str], action: str) -> None:
        """Only explicit update can move a pinned development command to current."""
        if self.installer or previous == [*runtime(self.entry), *args]:
            return
        require(self.checkout_dist and action == "update" and len(previous) == 4 + len(args))
        entry = Path(previous[2])
        root = entry.parents[4] if len(entry.parents) > 4 else None
        require(root and root.parent == self.checkout_dist and entry == root / ENTRY)
        require(previous == [*runtime(entry), *args])
        development(root)


def binding(action: str) -> Binding:
    selected = select_binding(action)
    # dispatch() rewrites argv[0]. Keep the original, unresolved script path
    # so an escaped current link cannot masquerade as a standalone package.
    # Read-only CLI probes run via python -c without a main script.
    invoked = getattr(__main__, "__file__", None)
    if invoked is not None:
        require(Path(invoked).absolute() in (SCRIPT, selected.entry))
    else:
        require(action == "doctor")
    return selected


def select_binding(action: str) -> Binding:
    checked_directory(SCRIPT.parent)
    require(inspect_path(SCRIPT, directory=False) and str(SCRIPT).isprintable())
    managed = os.environ.get("HEAP_MANAGED_PREFIX") if action != "hook" else None
    if SCRIPT.parts[-len(ENTRY.parts):] != ENTRY.parts:
        require(managed is None)
        return Binding(SCRIPT)
    root = SCRIPT.parents[4]
    parent = root.parent
    if managed is not None or (parent.name == "versions" and (
            root.name.startswith("heap-") or os.path.lexists(parent.parent / ".heap-installer.json"))):
        prefix = parent.parent
        require(parent.name == "versions" and VERSION.fullmatch(root.name))
        build = package(root)
        if managed is None:
            installed(prefix, root, build)
        else:
            # The installer holds the lock and verifies the old receipt. During
            # staging or undo the selected package need not be current yet.
            require(managed == str(prefix) and prefix != Path("/"))
        return Binding(prefix / "current" / ENTRY, installer=managed is not None)
    if parent.name == "dist" and parent.parent.name == "debug":
        checkout = parent.parent.parent
        git = git_directory(checkout)
        require(git and inspect_path(git / "HEAD", directory=False))
        require(inspect_path(checkout / "debug/pack.mjs", directory=False))
        manifest = checked_directory(checkout / "packages/cli") / "package.json"
        require(metadata(manifest).get("name") == "@sparkuru/heap")
        development(root)
        current = parent / "current"
        link(current, root.name)
        user_bin = checked_directory(Path.home() / ".local/bin")
        link(user_bin / "heap", str(current / "bin/heap"))
        return Binding(current / ENTRY, parent)
    return Binding(SCRIPT)
