"""User-level command hooks. Only the isolated distribution may install or run them."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import select
import time
import shlex
import subprocess
import sys

from heap_runtime import binding, runtime
from common import identity_registry, project_identity
from common.identity_files import inspect_path, require
from common.identity_registry import unique
from common.integration_config import Document, merge
from common.integration_store import commit, register, snapshot, store, target

ERRORS = (*project_identity.ERRORS, KeyError, TypeError, AttributeError, subprocess.SubprocessError)
PHASES = ("planning", "in_progress", "review", "completed")


def inspect_host(host: str, action: str) -> dict:
    selected = binding(action)
    args = ["integration", "hook", host]
    command = shlex.join([*runtime(selected.entry), *args])
    receipt = store(host, "owner")
    path, events = target(host)
    before = snapshot(path)
    record = snapshot(receipt)
    old = json.loads(record[0], object_pairs_hook=unique) if record[0] is not None else None
    if record[0] is not None:
        require(isinstance(old, dict) and old["path"] == str(path) and old["events"] == events)
    if host == "opencode":
        from common.integration_config import OPENCODE_DISABLE, manage_opencode

        installed, current, disabled = manage_opencode(
            path, before, receipt, record, old, selected, action,
        )
        return dict(host=host, config=str(path), installed=installed, current=current,
                    disabled=disabled, disabled_by=[key for key, value in OPENCODE_DISABLE.items()
                                                    if os.getenv(key) == value],
                    events=events, approval="unknown", triggered="unknown",
                    model_received="unknown", followed="unknown", fallback="heap probe && heap context")
    if old:
        require("--distribution integration hook " + host in old["command"])
    doc = Document("{}" if before[0] is None else before[0])
    disabled = (doc.data.get("disableAllHooks", False) is not False
                or os.getenv("HEAP_INTEGRATION_DISABLE") == "1")
    if old and action not in ("doctor", "hook"):
        previous = shlex.split(old["command"])
        require(shlex.join(previous) == old["command"])
        selected.check_previous(previous, args, action)
    desired = None if action == "uninstall" else command
    edited, created = merge(doc, events, old, desired)
    if action not in ("doctor", "hook"):
        owner = None
        text = edited.source
        if desired:
            owner = json.dumps(dict(path=str(path), command=command, events=events,
                                    created=created, new=old["new"] if old else before[0] is None))
        elif not old or (old["new"] and text == "{}"):
            text = None if old else before[0]
        commit([(path, before, text), (receipt, record, owner)], lambda: selected.recheck(action))
        installed = bool(desired)
        current = installed
    else:
        installed = bool(old)
        current = bool(old and command == old["command"])
    return dict(host=host, config=str(path), installed=installed, current=current,
                disabled=disabled, events=events, approval="unknown", triggered="unknown",
                model_received="unknown", followed="unknown", fallback="heap probe && heap context")


def hook(host: str) -> None:
    # A host may keep its pipe open while waiting for the response.
    raw = bytearray()
    deadline = time.monotonic() + 2
    while True:
        require(select.select([sys.stdin], [], [], max(0, deadline - time.monotonic()))[0])
        chunk = os.read(0, 65536)
        require(chunk and len(raw) + len(chunk) <= 1048576)
        raw.extend(chunk)
        try:
            payload = json.loads(raw, object_pairs_hook=unique)
            break
        except (json.JSONDecodeError, UnicodeDecodeError):
            require(time.monotonic() < deadline)
    event = payload["hook_event_name"]
    session = payload["session_id"]
    cwd = Path(payload["cwd"])
    require(cwd.is_absolute() and re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_.:-]{0,199}", session))
    if host == "opencode":
        require(re.fullmatch(r"ses_[A-Za-z0-9]{1,147}", session))
    identity = project_identity.probe(cwd, host=host, session=session)
    require(identity.status == "private")
    state = inspect_host(host, "hook")
    require(state["current"] and not state["disabled"] and event in state["events"])
    result = subprocess.run(
        [*runtime(), "context", "--minimal", "--json", "--host", host, "--session", session],
        cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        timeout=5, check=True,
    )
    status = json.loads(result.stdout, object_pairs_hook=unique)
    require(identity == project_identity.probe(cwd, host=host, session=session))
    message = _hook_message(host, event, status)
    print(json.dumps({"hookSpecificOutput": {"hookEventName": event, "additionalContext": message}}))


def _hook_message(host: str, event: str, status: dict) -> str:
    require(isinstance(status, dict) and status.keys() == {"status", "phase", "bound"})
    phase, bound = status["phase"], status["bound"]
    # Minimal deliberately withholds custom phases as well as unsafe records.
    if status["status"] == "unavailable" and phase == "unknown" and bound is False:
        return (
            "Heap Private: session binding unknown. Run `heap context --mode startup` "
            "via the verified CLI before answering. Report unresolved gaps and pause dependent work "
            "until verified. Subagents stay within delegated scope and never claim the parent task."
        )
    require(status["status"] == "private")
    require((bound is True and phase in PHASES) or (bound is False and phase == "no_task"))
    message = f"Heap Private: phase={phase}, bound={str(bound).lower()}. "
    message += (
        "This phase hint is insufficient. Before answering, run "
        "`heap context --mode startup` via the verified CLI unless a complete, current trusted result "
        "covers the same session and copy. Refresh after compaction, task, phase or copy changes, "
        "source conflicts or doubt. Follow applicable trusted instructions including Private AGENTS.md "
        "in native precedence. Use verified sources for missing or truncated rules. "
        "Report gaps or conflicts and pause dependent work. On older versions use `heap context` "
        "for diagnostics and check listed rules manually. "
    )
    if event != "SubagentStart":
        message += (
            "Answer Q&A and read-only queries without asking to create a task, claiming one or "
            "changing phase. Even within one turn, recheck rules, session binding, phase and "
            "authorization before planning, resume, implementation, writes or state changes. "
            "Read applicable task files and `heap context --mode phase` for the selected workflow. "
            "Use `heap workflow` for the project default and `heap context` for details as needed. "
        )
    if event == "SubagentStart":
        message += ("Parent session only. Stay within delegated scope. Do not claim its task. "
                    "Ignore task lists and main-session routing.")
    elif host == "opencode":
        message += (
            "If startup confirms no binding, stay read-only until explicit selection in this session. "
            "For unbound resume without a choice, list candidates with `heap task list`, "
            "ask in plain text even for one candidate and end the turn. Do not use the question tool. "
            "Never read other sessions' pointers or infer a choice from history or failed interaction. "
            "After selection check the handoff with `heap continue --task <dir>` using the exact directory. "
            "Selection alone grants no implementation approval. When delegating, tell children to "
            "run `heap context --mode startup` for scoped rules only and never claim the parent task."
        )
    elif not bound and host in ("codex", "claude"):
        message += (
            "For resume without an explicit task choice this session, run `heap task list` "
            "only after startup confirms no binding. "
            "If any candidates exist, briefly list them all, ask which to resume, "
            "and end the turn even for one candidate. Never infer a binding. "
            "If none, ask what to resume. "
            "Only after explicit selection, check for a handoff with "
            "`heap continue --task <dir>` before `heap task start <dir>`. "
            "Verify any existing handoff. A new task needs no prior handoff. "
            "Use Heap commands only for discovery. Do not read other directories, "
            "scan the project for .heap, browse private storage or inspect other sessions. "
            "Respect project rules and permissions."
        )
    elif event == "UserPromptSubmit":
        message += "Recheck heap context before changes. Do not infer a binding."
    else:
        message += ("Do not read other directories. Respect project rules "
                    "and permissions. If unbound, ask before selecting a task.")
    return message


def check_destination(directory: Path, projects: dict, root: Path) -> None:
    """Check existing ancestors too, including relocated and unregistered trees."""
    home = Path.home()
    require(directory.is_relative_to(home) and ".." not in directory.parts)
    if root != home:
        require(not directory.is_relative_to(root))
    for _, _, record in identity_registry.entries(projects):
        require(not directory.is_relative_to(Path(record["root"])))
    for parent in (*reversed(directory.parents), directory):
        if not parent.is_relative_to(home) or parent == home:
            continue
        if not inspect_path(parent):
            break
        require(not os.path.lexists(parent / ".git") and not os.path.lexists(parent / ".heap"))
        require(project_identity.resolve(parent, projects).status == "unmanaged")


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="heap integration", allow_abbrev=False)
    parser.add_argument("action", choices=("install", "update", "uninstall", "register", "doctor", "hook"))
    parser.add_argument("target", help="codex, claude, opencode, registered host or template JSON for register")
    parser.add_argument("--json", action="store_true", help="JSON is the default")
    args = parser.parse_args(argv)
    try:
        require(sys.flags.isolated and sys.flags.no_site and os.getenv("HEAP_DISTRIBUTION") == "1")
        require(os.name == "posix")
        if args.target == "opencode":
            require(Path(os.getenv("HOME", "")).is_absolute())
        if args.action == "hook":
            hook(args.target)
            return 0
        if args.action == "doctor":
            result = inspect_host(args.target, "doctor")
        else:
            binding(args.action)
            identity = project_identity.probe(host="integration")
            require(identity.status in ("private", "unmanaged", "shared", "legacy-private"))
            # locked() can create ~/.heap, so check HOME before acquiring it.
            base = identity_registry.home()
            for parent in base.parents:
                git = parent / ".git"
                if parent == Path.home():
                    require(not os.path.lexists(git))
                elif inspect_path(git):
                    require(not os.path.lexists(git / "HEAD"))
                if parent != Path.home():
                    require(not os.path.lexists(parent / ".heap"))
            with identity_registry.locked() as projects:
                cwd = project_identity.current(None)
                require(project_identity.resolve(cwd, projects, host="integration") == identity)
                paths = [base / "integrations"]
                if args.action != "register":
                    paths.append(target(args.target)[0].parent)
                for directory in paths:
                    check_destination(directory, projects, identity.business_root or cwd)
                if args.action == "register":
                    result = register(Path(args.target))
                else:
                    result = inspect_host(args.target, args.action)
        print(json.dumps(result))
        return 0
    except ERRORS:
        if args.action == "hook":
            return 0
        print("heap: cannot verify integration ownership or configuration. Check the template, "
              "paths, permissions and registry. Manual fallback: heap probe then heap context.",
              file=sys.stderr)
        return 1
