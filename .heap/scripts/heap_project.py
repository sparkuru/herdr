"""Explicit local registration. Never initialize knowledge or business Git."""

from __future__ import annotations

import argparse
import json
import sys

from common import identity_registry
from common.project_identity import ERRORS, manage


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="heap project")
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ("register", "list", "attach", "detach", "relocate"):
        cmd = commands.add_parser(name, allow_abbrev=False)
        cmd.add_argument("--json", action="store_true", help="JSON is the default")
        if name == "attach":
            cmd.add_argument("project_id")
        if name in ("register", "attach"):
            cmd.add_argument("--git-marker", action="store_true",
                             help="Write only the UUID in local Git metadata")
    args = parser.parse_args(argv)
    try:
        if args.action == "list":
            print(json.dumps({"projects": [
                {"project_id": project, "roots": [r["root"] for r in copies.values()]}
                for project, copies in identity_registry.load().items()
            ]}))
        else:
            result = manage(args.action, getattr(args, "project_id", None),
                            git_marker=getattr(args, "git_marker", False))
            print(json.dumps(result.public()))
            return 0 if result.status in ("private", "detached") else 1
    except ERRORS:
        print("heap: cannot confirm project identity. Check permissions, registry and "
              "local markers. Use project attach only after verifying ownership.", file=sys.stderr)
        return 1
    return 0
