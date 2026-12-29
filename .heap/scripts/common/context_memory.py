"""Append a user-selected conclusion from a completed archive.

The dispatcher binds Private. Revalidate under the registry lock after confirmation.
"""

from __future__ import annotations

import argparse
from contextlib import nullcontext
import hashlib
import json
import os
from pathlib import Path
import re
import sys

from . import context_files as files
from . import private_runtime as runtime
from .project_identity import checked_write
from .identity_files import inspect_path, require


def configure(subparsers: argparse._SubParsersAction) -> None:
    parser = subparsers.add_parser(
        "remember", help="Preview and confirm a conclusion from an archived task"
    )
    parser.add_argument("--task", required=True, help="Archived directory name or YYYY-MM/name")
    parser.add_argument("--target", type=str.upper, choices=("MEMORY", "DECISIONS"), required=True)
    parser.add_argument("--text", required=True, help="Your selected conclusion, without private details")
    parser.add_argument("--source", choices=("shared", "private"), help="Select the managed document explicitly")


def _archive(root: Path, task: str) -> tuple[str, bytes]:
    """Resolve an exact archive reference and snapshot only its completion evidence."""
    ref = task.removeprefix(".heap/tasks/archive/")
    month, _, name = ref.rpartition("/")
    pattern = r"[0-9]{4}-(?:0[1-9]|1[0-2])"
    if (not re.fullmatch(r"[\w-][\w.-]*", name) or name.endswith(".")
            or ("/" in ref and not re.fullmatch(pattern, month))):
        raise ValueError("Expected an archived task name or YYYY-MM/name")
    tasks = runtime.knowledge(root) / "tasks"
    archive = tasks / "archive"
    require(inspect_path(tasks) and inspect_path(archive))
    months = [archive / month] if month else archive.iterdir()
    matches = []
    for directory in months:
        if re.fullmatch(pattern, directory.name) and inspect_path(directory):
            if inspect_path(directory / name):
                matches.append(directory / name)
    if len(matches) != 1:
        raise ValueError("Expected one archived task. Specify --task YYYY-MM/name.")
    folder = matches[0]
    path = folder / "task.json"
    info = inspect_path(path, directory=False)
    if not info or info.st_size > files.MAX_BYTES:
        raise ValueError("Missing or oversized archived task.json")
    with path.open("rb") as stream:
        require(os.path.samestat(info, os.fstat(stream.fileno())))
        data = stream.read(files.MAX_BYTES + 1)
    require(len(data) == info.st_size)
    metadata = json.loads(data.decode("utf-8"))
    if not isinstance(metadata, dict) or metadata.get("status") != "completed":
        raise ValueError("Expected a completed archived task")
    return runtime.logical(folder, root).as_posix(), data


def _remember(root: Path, args: argparse.Namespace) -> int:
    kind, source = args.target, args.source
    text = args.text.strip().replace("\r\n", "\n")
    if not text or any(not c.isprintable() and c not in "\n\t" for c in text):
        raise ValueError("Provide non-empty plain text")
    records = files.discover_context(root, kind)
    create = not any(r.status != "missing" and source in (None, r.source) for r in records)
    target = files.select_context(root, kind, source, create=create)
    if not target.writable:
        raise ValueError(f"{target.logical_path} is read-only. Select a managed --source.")
    origin = _archive(root, args.task)
    previous = "" if create else files.read_context(root, kind, source)
    key = hashlib.sha256(f"{origin[0]}\0{kind}\0{text}".encode()).hexdigest()
    marker = f"<!-- heap:remember {key} -->"
    if marker in previous.splitlines():
        print(f"Already recorded in {target.logical_path}")
        return 0

    entry = f"## From `{origin[0]}`\n\n{text}\n\n{marker}\n"
    print(f"Append to {target.source} {target.logical_path}\n\n{entry}")
    if runtime.identity:
        print("Older Heap versions may reject context history. Keep a backup before committing.")
    try:
        answer = input("Append this entry? [y/N] ")
    except EOFError:
        answer = ""
    if answer.strip().lower() not in ("y", "yes"):
        print("Cancelled")
        return 0

    updated = previous + ("\n\n" if previous else "") + entry
    with checked_write(runtime.identity) if runtime.identity else nullcontext():
        if _archive(root, args.task) != origin:
            raise ValueError("Archived task changed. Review it again.")
        saved = files.write_context(root, kind, updated, source, expected=target)
    print(f"Saved {saved.logical_path}")
    if runtime.identity:
        print("Review uncommitted changes with heap history status.")
    return 0


def run(root: Path, args: argparse.Namespace) -> int:
    """Run independently of archive and leave cancellation side-effect free."""
    try:
        return _remember(root, args)
    except (OSError, ValueError, RecursionError) as exc:
        reason = exc.strerror if isinstance(exc, OSError) else str(exc)
        print(f"remember: {reason}", file=sys.stderr)
        return 1
