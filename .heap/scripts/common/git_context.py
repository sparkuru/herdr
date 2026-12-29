#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
Git and Session Context utilities.

Entry shim — delegates to session_context and packages_context.

Provides:
    output_json - Output context in JSON format
    output_text - Output context in text format
"""

from __future__ import annotations

import json

from .git import run_git
from .session_context import (
    get_context_json,
    get_context_text,
    get_context_record_json,
    get_context_text_record,
    output_json,
    output_text,
)
from .packages_context import (
    get_context_packages_text,
    get_context_packages_json,
)
from .config import _load_config
from .task_workflow import TaskWorkflowError
from .workflow_phase import (
    filter_platform,
    get_phase_index,
    get_step,
    resolve_effective_platform,
)

# Backward-compatible alias — external modules import this name
_run_git_command = run_git


# =============================================================================
# Main Entry
# =============================================================================

def main() -> None:
    """CLI entry point."""
    import argparse
    import sys

    if len(sys.argv) > 1 and not sys.argv[1].startswith("-"):
        from .context_cli import run

        # get_context.py also calls main() directly without sys.exit().
        raise SystemExit(run(sys.argv[1:]))

    parser = argparse.ArgumentParser(
        description="Get Session Context for AI Agent",
        epilog="Documents: heap context list, show, add, edit, doctor, remember. "
               "Use heap context COMMAND --help for details. "
               "Use heap context --mode phase --task DIR for a task workflow or "
               "heap context --mode packages for specs. See heap session --help to record work.",
    )
    parser.add_argument(
        "--json",
        "-j",
        action="store_true",
        help="Output in JSON format (works with any --mode)",
    )
    parser.add_argument(
        "--mode",
        "-m",
        choices=["default", "startup", "record", "packages", "phase"],
        default="default",
        help="Output mode: default (full context), startup (brief text, --json keeps "
             "the default schema), record (for record-session), packages (package "
             "info only), phase (workflow step extraction)",
    )
    parser.add_argument(
        "--step",
        help="Step id for --mode phase, e.g. 1.1, 2.2. Omit to get the Phase Index.",
    )
    parser.add_argument(
        "--platform",
        help="Platform name for --mode phase, e.g. codex, claude-code. Filters platform-tagged blocks.",
    )
    parser.add_argument(
        "--task",
        help="Explicit task reference for --mode phase when session identity is unavailable.",
    )

    args = parser.parse_args()

    if args.task is not None and args.mode != "phase":
        parser.error("--task requires --mode phase")

    if args.mode == "startup" and not args.json:
        from .startup_context import render_startup

        sys.stdout.buffer.write((render_startup() + "\n").encode("utf-8"))
    elif args.mode == "record":
        if args.json:
            print(json.dumps(get_context_record_json(), indent=2, ensure_ascii=False))
        else:
            print(get_context_text_record())
    elif args.mode == "packages":
        if args.json:
            print(json.dumps(get_context_packages_json(), indent=2, ensure_ascii=False))
        else:
            print(get_context_packages_text())
    elif args.mode == "phase":
        try:
            content = get_step(args.step, args.task) if args.step else get_phase_index(args.task)
        except (TaskWorkflowError, OSError, UnicodeError) as exc:
            parser.exit(2, f"Cannot load task workflow: {exc}\n")
        if not content.strip():
            if args.step:
                parser.exit(2, f"Step not found: {args.step}\n")
            else:
                parser.exit(2, "Phase Index section not found in workflow.md\n")
        if args.platform:
            effective = resolve_effective_platform(
                args.platform, _load_config()
            )
            content = filter_platform(content, effective)
        print(content, end="")
    else:
        if args.json:
            output_json()
        else:
            output_text()


if __name__ == "__main__":
    main()
