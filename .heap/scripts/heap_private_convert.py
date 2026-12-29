"""Explicit legacy conversion, invoked by the installed distribution only."""

from __future__ import annotations

import argparse
import json
import sys

from common.private_convert import convert
from common.project_identity import ERRORS


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="heap private-convert", allow_abbrev=False,
        description="At the legacy Git root, move .heap into a private state backup "
        "and import workflow.md, spec, tasks, workspace and todo. Stop other writers first.",
        epilog="Requires a local POSIX Git directory on the same filesystem as HOME. "
        "Agent files and Git excludes stay in place. Rollback retains external history.",
    )
    parser.add_argument("action", nargs="?", choices=("resume", "rollback"))
    recovery = parser.add_mutually_exclusive_group()
    recovery.add_argument("--resume", dest="flag", action="store_const", const="resume")
    recovery.add_argument("--rollback", dest="flag", action="store_const", const="rollback")
    args = parser.parse_args(argv)
    if args.action and args.flag:
        parser.error("choose one recovery action")
    try:
        print(json.dumps(convert(args.action or args.flag or "start")))
        return 0
    except ERRORS as exc:
        print(f"heap: conversion stopped: {exc}. Inspect .git/heap-convert and private "
              "state before heap private-convert resume or heap private-convert rollback.",
              file=sys.stderr)
        return 1
