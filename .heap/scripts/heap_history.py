"""Inspect, record or restore registered private knowledge."""

from __future__ import annotations

import argparse
import difflib
from pathlib import Path
import re
import sys

if __name__ == "__main__":
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(Path(__file__).resolve().parent))

from common import private_history as history
from common.context_files import can_write, display_text, publish_document
from common.identity_files import inspect_path, require
from common.private_history_git import (
    CONTEXT_PATHS,
    PACK_ROOT,
    ROOTS,
    execute,
    files,
    managed,
    repository,
)
from common.project_identity import ERRORS, Identity, checked_write, probe


def revision(root: Path, value: str) -> str:
    if not re.fullmatch(r"(HEAD|[0-9a-f]{4,40})([~^][0-9]*)*", value):
        raise ValueError("Expected a private commit ID or HEAD ancestor")
    return execute(root, ["rev-parse", "--verify", value + "^{commit}"]).decode().strip()


def restore(identity: Identity, root: Path, args: argparse.Namespace) -> None:
    paths = args.paths or list(ROOTS)
    content = files(root, paths)
    target = revision(root, args.revision)
    current, source = history.tree(root, "HEAD"), history.tree(root, target)
    changes = sorted(name for name in current.keys() | source.keys()
                     if history.selected(name, paths) and current.get(name) != source.get(name))
    for name in changes:
        print(("restore " if name in source else "delete ") + display_text(name), flush=True)
    if not changes:
        return
    for name in changes:
        info = inspect_path(root / name, directory=False)
        if name in CONTEXT_PATHS:
            path = root / name
            require(can_write(path.parent if path.parent.exists() else root))
            require(not info or can_write(path))
        actual = history.digest(content[name]) if name in content else None
        if actual != current.get(name) or execute(root, ["diff-index", "--cached", "--raw",
                                                          "HEAD", "--", name]):
            raise ValueError(f"Uncommitted changes in {name}")
    if not args.apply:
        print("Review this scope and pass --apply to restore")
        return
    blobs = {name: execute(root, ["cat-file", "blob", source[name]])
             for name in changes if name in source}
    for name in changes:
        path = root / name
        def validate(name: str = name) -> None:
            if files(root, [name]).get(name) != content.get(name):
                raise ValueError(f"Concurrent change in {name}")

        validate()
        if name in CONTEXT_PATHS:
            path.parent.mkdir(mode=0o700, exist_ok=True)
            publish_document(path, blobs.get(name), name in content, validate)
        elif name in blobs:
            path.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
            history.atomic(path, blobs[name])
        else:
            path.unlink()
    history.commit_managed(identity, changes, f"Restore private knowledge from {target}")


def run(identity: Identity, args: argparse.Namespace) -> None:
    if args.action == "retry":
        history.retry(identity)
        return
    root, state = history.roots(identity)
    pending = state / "history-pending.json"
    if inspect_path(pending, directory=False, private=True):
        if args.action == "status":
            print("Pending private commit: heap history retry")
        elif args.action in ("commit", "restore"):
            raise ValueError("Pending private commit: heap history retry")
    repository(root)
    if args.action == "commit":
        if any(name in CONTEXT_PATHS for name in args.paths):
            print("Older Heap versions may reject context history. Keep a backup and "
                  "use this version or newer to read it.", file=sys.stderr)
        history.commit_managed(identity, args.paths, args.message)
    elif args.action == "restore":
        restore(identity, root, args)
    elif args.action == "log":
        print(display_text(execute(root, ["log", "--format=%H %s%n%b"]).decode(errors="replace")), end="")
    else:
        content = files(root, list(ROOTS))
        tracked = history.tree(root, "HEAD")
        if args.action == "status":
            staged = execute(root, ["diff-index", "--cached", "--name-only", "-z", "HEAD"])
            for item in staged.split(b"\0"):
                if item and managed(item.decode()):
                    print("staged", display_text(item.decode()))
            for name in sorted(content.keys() | tracked.keys()):
                if name not in tracked:
                    print("??", display_text(name))
                elif name not in content:
                    print(" D", display_text(name))
                elif history.digest(content[name]) != tracked[name]:
                    print(" M", display_text(name))
            return
        refs = [revision(root, value) for value in args.revisions] or ["HEAD"]
        require(len(refs) <= 2)
        names = set(tracked)
        for rev in refs:
            names.update(history.tree(root, rev))
        if names:
            output = execute(root, ["diff", "--no-ext-diff", "--no-textconv", *refs,
                                    "--", *sorted(names)])
            print(display_text(output.decode(errors="replace")), end="")
        # Git diff omits untracked documents. Show only registered files from
        # the validated snapshot, without staging anything in either index.
        if len(refs) == 1:
            extra = (content.keys() - names) & (
                set(CONTEXT_PATHS) | {name for name in content if name == PACK_ROOT or name.startswith(PACK_ROOT + "/")}
            )
            for name in sorted(extra):
                lines = content[name].decode(errors="replace").splitlines(keepends=True)
                print(f"diff --git a/{name} b/{name}\nnew file mode 100644")
                for line in difflib.unified_diff([], lines, "/dev/null", "b/" + name):
                    print(display_text(line.rstrip("\n")))


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="heap history")
    commands = parser.add_subparsers(dest="action", required=True)
    for action in ("log", "status", "retry"):
        commands.add_parser(action)
    commands.add_parser("diff").add_argument("revisions", nargs="*")
    commit = commands.add_parser("commit")
    commit.add_argument("-m", "--message", required=True)
    commit.add_argument("paths", nargs="+")
    restore_cmd = commands.add_parser("restore", allow_abbrev=False)
    restore_cmd.add_argument("revision")
    restore_cmd.add_argument("paths", nargs="*")
    restore_cmd.add_argument("--apply", action="store_true")
    args = parser.parse_args(argv)
    try:
        expected = probe()
        if expected.status != "private":
            raise ValueError("A registered private project is required")
        with checked_write(expected) as identity:
            run(identity, args)
        return 0
    except (*ERRORS, KeyError, TypeError, AttributeError) as exc:
        print(display_text(f"heap history: {exc}"), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
