#!/usr/bin/env python3
"""Offline Heap entry point. Project scripts require explicit prior review."""

from __future__ import annotations

import hashlib
import importlib
import json
import os
import re
from pathlib import Path
import sys

SCRIPTS = Path(__file__).resolve().parent
VERSION = "0.6.17"
LEGACY = {
    "task": "task",
    "context": "get_context",
    "session": "add_session",
    "journal": "add_session",
    "developer": "init_developer",
}
MODULES = ("todo", "handoff", "continue", "fork", "blueprint", "unattended")
HELP = """Usage: heap <command> [arguments]

  task                 Manage project tasks
  context              Read session context (--json, --mode) or manage project documents
  session, journal     Record a session with --title
  developer NAME       Initialize local developer identity
  workflow             Print .heap/workflow.md
  {groups}

Use heap <command> --help for details, or heap --version.
Review project scripts and hooks before running the project entry.
""".format(groups=", ".join(MODULES))
HELP_FLAGS = ("-h", "--help")


def project_root() -> Path:
    cwd = Path.cwd()
    for root in (cwd, *cwd.parents):
        if os.path.lexists(root / ".heap"):
            if (root / ".heap").is_dir():
                return root
            raise ValueError(f"Invalid project directory: {root / '.heap'}")
    raise ValueError("No .heap project found. Run inside an initialized Heap project.")


def read_receipt(manifest: Path) -> dict:
    if manifest.is_symlink() or not manifest.is_file():
        raise ValueError("Missing or invalid runtime.json")
    receipt = json.loads(manifest.read_text(encoding="utf-8"))
    if (not isinstance(receipt, dict) or type(receipt.get("schema")) is not int
            or receipt["schema"] != 1 or not isinstance(receipt.get("files"), dict)):
        raise ValueError("Invalid runtime.json schema or files")
    return receipt


def check_distribution_version(root: Path) -> None:
    """Read metadata only. Legacy projects can predate the script receipt."""
    heap = root / ".heap"
    marker = heap / ".version"
    manifest = heap / "scripts" / "runtime.json"
    recovery = (
        "Preserve local changes and use a trusted matching Heap release "
        "or restore the project metadata and scripts from a reviewed backup."
    )
    versions = {}
    try:
        for path in (manifest, marker):
            try:
                path.lstat()
            except FileNotFoundError:
                continue
            if path.is_symlink() or not path.is_file():
                raise ValueError(f"Invalid {path.name}")
            version = (read_receipt(path).get("version") if path == manifest
                       else path.read_text(encoding="utf-8").strip())
            if not isinstance(version, str) or not re.fullmatch(r"[0-9]+(?:[.][0-9]+){2}", version):
                raise ValueError(f"Unsupported {path.name} version")
            if tuple(map(int, version.split("."))) > tuple(map(int, VERSION.split("."))):
                raise ValueError(f"Newer {path.name} version {version} exceeds installed Heap {VERSION}")
            if version != VERSION:
                versions[path.name] = version
    except (OSError, ValueError, RecursionError) as exc:
        raise ValueError(f"{exc}. {recovery}") from exc
    if versions:
        detail = ", ".join(f"{name} {value}" for name, value in versions.items())
        print(f"heap: version mismatch ({detail}, installed {VERSION}). {recovery}", file=sys.stderr)


def verify_project(root: Path) -> None:
    """Detect incomplete copies and drift. A local receipt cannot establish trust."""
    heap = root / ".heap"
    if (heap / "scripts").resolve() != SCRIPTS:
        raise ValueError("Use the reviewed .heap/scripts/heap.py of the nearest project")
    receipt = read_receipt(SCRIPTS / "runtime.json")
    version = receipt.get("version")
    marker = heap / ".version"
    if marker.is_symlink() or (marker.exists() and not marker.is_file()):
        raise ValueError("Invalid .version")
    if version != VERSION or (marker.exists() and marker.read_text(encoding="utf-8").strip() != VERSION):
        raise ValueError(f"Runtime version mismatch (.version, runtime.json, entry {VERSION})")
    files = receipt["files"]
    actual = {}
    for path in SCRIPTS.rglob("*"):
        if path.is_symlink():
            raise ValueError(f"Linked runtime path: {path}")
        if path.suffix == ".py":
            if not path.is_file():
                raise ValueError(f"Invalid runtime file: {path}")
            actual[path.relative_to(SCRIPTS).as_posix()] = hashlib.sha256(path.read_bytes()).hexdigest()
    for name in sorted(files.keys() | actual.keys()):
        if name not in actual or actual[name] != files.get(name):
            raise ValueError(f"Missing, modified or unlisted runtime file: {name}")


def isolate_distribution(root: Path) -> None:
    """Constrain the installed process before importing any command modules."""
    if not (sys.flags.isolated and sys.flags.no_site):
        raise ValueError("Installed Heap requires python -IS")
    os.environ["HEAP_DISTRIBUTION"] = "1"
    os.environ["NoDefaultCurrentDirectoryInExePath"] = "1"
    os.environ["PATH"] = os.pathsep.join(
        part for part in os.get_exec_path()
        if Path(part).is_absolute() and not Path(part).resolve().is_relative_to(root)
    )
    from common import git

    # common.git rejects inherited Git config overrides. Supply mandatory
    # options directly instead, before command modules bind run_git.
    run = git.run_git

    def guarded_git(args: list[str], cwd: Path | None = None, timeout: float | None = None):
        options = [
            "-c", f"core.hooksPath={os.devnull}",
            "-c", "commit.gpgSign=false",
            "-c", "log.showSignature=false",
            "-c", "maintenance.auto=false",
            "-c", "gc.auto=0",
            "-c", "diff.ignoreSubmodules=all",
        ]
        if args[0] in ("status", "add", "rm", "commit", "diff"):
            rc, keys, err = run([*options, "config", "--null", "--name-only", "--list"], cwd, timeout)
            if rc:
                return rc, "", err
            for key in keys.split("\0"):
                if key.startswith("filter.") and key.endswith((".process", ".clean", ".smudge")):
                    return 128, "", "Configured Git filters require a reviewed project entry."
        return run([*options, *args], cwd, timeout)

    git.run_git = guarded_git


def dispatch(group: str, args: list[str]) -> int:
    if group == "workflow":
        if args and args[0] in HELP_FLAGS:
            print("Usage: heap workflow  (print .heap/workflow.md)")
        elif args:
            print("Usage: heap workflow", file=sys.stderr)
            return 2
        else:
            sys.stdout.buffer.write(Path(".heap/workflow.md").read_bytes())
        return 0
    if group == "developer":
        if args and args[0] in HELP_FLAGS:
            print("Usage: heap developer NAME\n"
                  "Initialize .heap/.developer and .heap/workspace/NAME/ with your own identity.\n"
                  "See heap context --help for context and heap session --help for journal entries.")
            return 0
        if (len(args) != 1 or args[0] in ("", ".", "..") or args[0].startswith("-")
                or any(c in args[0] for c in "/\\:\r\n\0")):
            print("Usage: heap developer NAME (one directory name)", file=sys.stderr)
            return 2
    module = LEGACY.get(group, "heap_" + group.replace("-", "_"))
    if not (SCRIPTS / f"{module}.py").is_file():
        raise ValueError(f"Missing {module}.py. Restore the matching Heap runtime.")
    sys.argv = [f"heap {group}", *args]
    command = importlib.import_module(module)
    if group in LEGACY:
        return command.main() or 0
    return command.main(args)


def main(argv: list[str]) -> int:
    if sys.version_info < (3, 9):
        raise ValueError("Heap requires Python 3.9+")
    distribution = argv[:1] == ["--distribution"]
    if distribution:
        argv = argv[1:]
    if argv[:1] == ["help"]:
        argv = [*argv[1:], "--help"]
    if not argv or argv[0] in HELP_FLAGS:
        print(HELP, end="")
        return 0
    if argv[0] in ("-V", "--version"):
        print(VERSION)
        return 0
    group, *args = argv
    if distribution and group in ("probe", "project", "integration",
                                   "history", "convert", "private-convert", "init-private", "init-check",
                                   "uninstall-detach"):
        sys.dont_write_bytecode = True
        sys.path.insert(0, str(SCRIPTS))
        isolate_distribution(Path.cwd())
        if group == "convert":
            from common.conversion import main as convert
            return convert(args)
        if group == "init-private":
            from private_runtime_entry import initialize
            return initialize(args)
        if group == "uninstall-detach":
            from common.project_identity import manage
            root, project, copy = args
            manage("detach", expected_binding=(Path(root), project, copy))
            return 0
        if group == "init-check":
            from common.project_identity import probe
            status = probe().status
            if status not in ("shared", "legacy-private", "unmanaged"):
                raise ValueError(f"Cannot initialize Shared here ({status}). Check heap probe.")
            return 0
        return dispatch(group, args)
    if group not in (*LEGACY, *MODULES, "workflow"):
        print(f"Unknown Heap command: {group}. See heap --help.", file=sys.stderr)
        return 2
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(SCRIPTS))
    if distribution:
        from common.project_identity import checked_write, probe
        from common import private_runtime as private

        project = probe()
        root = project.business_root or Path.cwd()
        isolate_distribution(root)
        if group == "context" and "--minimal" in args:
            from private_runtime_entry import minimal
            return minimal(args)
        if args in (["--help"], ["-h"]) or (
            group == "context" and len(args) == 2 and args[1] in HELP_FLAGS
            and not args[0].startswith("-")
        ):
            return dispatch(group, args)
        if project.status == "private":
            if group == "workflow" and not args:
                from common.identity_files import inspect_path, require

                workflow = project.knowledge_root / "workflow.md"
                require(inspect_path(workflow, directory=False))
                content = workflow.read_bytes()
                require(probe() == project)
                sys.stdout.buffer.write(content)
                return 0
            if group not in (*LEGACY, "todo", "handoff", "continue"):
                raise ValueError(f"{group} requires a project-local Heap workspace")
            with checked_write(project):
                private.bind(project)
                private.check_tree(project.knowledge_root)
                private.check_tree(project.state_root)
                if not project.knowledge_root.is_dir() or not project.state_root.is_dir():
                    raise ValueError("Run heap init --private to initialize this copy")
                os.chdir(root)
                if group != "context" or args[:1] not in (["add"], ["edit"], ["remember"]):
                    return dispatch(group, args)
            # Never hold the registry across an editor or confirmation prompt.
            # These commands reacquire checked_write before publishing.
            return dispatch(group, args)
        if project.status not in ("shared", "legacy-private"):
            raise ValueError(f"No .heap project found ({project.status}). Check heap probe.")
        check_distribution_version(root)
    else:
        root = project_root()
        try:
            verify_project(root)
        except (ValueError, OSError, RecursionError, RuntimeError) as exc:
            raise ValueError(
                f"{exc}. Preserve local changes and restore runtime.json and scripts "
                "from the same reviewed release or use a trusted heap update."
            ) from exc
    os.chdir(root)
    return dispatch(group, args)


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except KeyboardInterrupt:
        sys.exit(130)
    except (ImportError, OSError, ValueError, SyntaxError, RuntimeError) as error:
        print(f"heap: {error}", file=sys.stderr)
        sys.exit(1)
