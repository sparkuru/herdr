"""Explicit document commands, separate from the session and hook protocols."""

from __future__ import annotations

import argparse
from contextlib import nullcontext
import os
from pathlib import Path
import shlex
import subprocess
import sys
from tempfile import TemporaryDirectory

from . import context_memory
from . import private_runtime as runtime
from .context_catalog import catalog, show
from .context_files import (
    CONTEXT_TYPES, MAX_BYTES, ContextFile, discover_context, read_context,
    select_context, write_context,
)
from .project_identity import checked_write
from .identity_files import inspect_path
from .paths import get_repo_root


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="heap context", allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    for name, description in (
        ("list", "List context sources and their access modes"),
        ("show", "Read a document or derived index"),
        ("add", "Create a new document with --text or an editor"),
        ("edit", "Edit a temporary copy in VISUAL or EDITOR and confirm saving"),
        ("doctor", "Check missing, duplicate and unreadable sources"),
    ):
        child = commands.add_parser(name, help=description, description=description,
                                    allow_abbrev=False)
        child.add_argument("kind", type=str.upper, choices=CONTEXT_TYPES, metavar="KIND",
                           nargs="?" if name in ("list", "doctor") else None,
                           help=", ".join(CONTEXT_TYPES))
        if name in ("show", "add", "edit"):
            child.add_argument("--source", help="Source name or exact logical path from list")
        if name == "add":
            child.add_argument("--text", help="Create non-interactively with this text")
    context_memory.configure(commands)
    return parser


def _report(root: Path, kind: str | None, doctor: bool) -> None:
    entries = catalog(root, kind)
    for name in (kind,) if kind else CONTEXT_TYPES:
        rows = [row for row in entries if row.kind == name]
        if not rows:
            # The catalog omits empty slots. Show the managed destination only.
            for slot in discover_context(root, name):
                if slot.source == "repository":
                    continue
                access = "writable" if slot.writable else "read-only"
                print(f"{name} {slot.status} [{slot.source}, {slot.scope}] {slot.logical_path} {access}")
                if doctor and slot.writable:
                    print(f"  Create with heap context add {name}")
                elif doctor:
                    print(f"  {slot.error or 'Check directory permissions.'}")
        for row in rows:
            access = "writable" if row.writable else "read-only"
            print(f"{name} [{row.source}, {row.scope}] {row.logical_path} {row.status} {access}")
            if doctor and (row.error or row.status == "unreadable"):
                print(f"  {row.error or 'Cannot read file'}. Check permissions, links and UTF-8.")
        physical = [row for row in rows if row.available and row.source != "derived"]
        if len(physical) > 1:
            identical = len({row.digest for row in physical}) == 1
            print(f"  Duplicate sources ({'identical' if identical else 'different'}). "
                  f"Compare with heap context show {name} --source PATH")


def _edit(record: ContextFile, original: str) -> str:
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        raise ValueError("Editing requires a terminal. For creation use add KIND --text TEXT.")
    editor = os.environ.get("VISUAL") or os.environ.get("EDITOR")
    command = shlex.split(editor) if editor else []
    if not command:
        raise ValueError("Set VISUAL or EDITOR to a trusted editor that waits for exit.")
    with TemporaryDirectory(prefix="heap-context-") as folder:
        draft = Path(folder).absolute() / (record.kind + ".md")
        draft.write_bytes(original.encode("utf-8"))
        result = subprocess.run([*command, str(draft)], cwd=folder)
        if result.returncode:
            raise ValueError(f"Editor failed (exit {result.returncode}).")
        info = inspect_path(draft, directory=False)
        if not info or info.st_size > MAX_BYTES:
            raise ValueError("Editor removed the draft or exceeded the size limit.")
        with draft.open("rb") as stream:
            text = stream.read(MAX_BYTES + 1).decode("utf-8")
    if text == original or not text.strip():
        raise ValueError("No changes to save.")
    answer = input(f"Save [{record.source}] {record.logical_path}? [y/N] ")
    if answer.strip().lower() not in ("y", "yes"):
        raise ValueError("Cancelled.")
    return text


def _write(root: Path, args: argparse.Namespace) -> None:
    create = args.command == "add"
    kind, source = args.kind, args.source
    if source is None and any(row.source == "derived" for row in catalog(root, kind)):
        raise ValueError("Derived index is read-only. Select a physical document with --source.")
    record = select_context(root, kind, source, create=create)
    if not record.writable:
        raise ValueError(f"{record.logical_path}: {record.error or 'read-only'}")
    if record.source == "private":
        print("Older Heap versions may reject context history. Keep a backup before committing.",
              file=sys.stderr)
    if create and args.text is not None:
        text = args.text
        if not text.strip():
            raise ValueError("Expected non-empty text.")
    else:
        original = "" if create else read_context(root, kind, record.logical_path)
        text = _edit(record, original)
    with checked_write(runtime.identity) if runtime.identity else nullcontext():
        saved = write_context(root, kind, text, source, expected=record)
    print(f"Saved [{saved.source}] {saved.logical_path}")
    if saved.source == "private":
        print("Review uncommitted changes with heap history status.")


def run(argv: list[str]) -> int:
    args = _parser().parse_args(argv)
    try:
        root = get_repo_root()
        if args.command == "remember":
            return context_memory.run(root, args)
        if args.command in ("list", "doctor"):
            _report(root, args.kind, args.command == "doctor")
        elif args.command == "show":
            text = show(root, args.kind, args.source)
            if sys.stdout.isatty():
                text = "".join(c for c in text if c.isprintable() or c in "\n\t")
                print(text, end="" if text.endswith("\n") else "\n")
            else:
                sys.stdout.buffer.write(text.encode("utf-8"))
        elif args.command in ("add", "edit"):
            _write(root, args)
    except (EOFError, KeyboardInterrupt):
        print("Cancelled.", file=sys.stderr)
        return 130
    except (ValueError, OSError) as exc:
        print(f"heap context: {exc}", file=sys.stderr)
        return 1
    return 0
