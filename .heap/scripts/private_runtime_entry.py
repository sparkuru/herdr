"""Installed-only private setup and session lookup."""

from __future__ import annotations

import argparse
import json
from pathlib import Path

from common import private_runtime as private
from common.identity_files import inspect_path, require
from common.project_identity import checked_write, manage, probe


def render_workflow(content: str) -> str:
    """Keep the native phase index and steps, using only installed launchers."""
    start = content.index("### Project commands")
    end = content.index("### Project ideas", start)
    content = content[:start] + """### Private project commands

Use the installed `heap` command from the business project. Run `heap probe`
to locate the knowledge and state directories. Logical `.heap/` references
in tasks and specs are relative to `knowledge_root`. Session pointers and
developer identity live under `state_root`. Journal and archive commits go
to private history. Use `heap history status` to review pending changes.
Fork, blueprint and unattended commands require a project-local installation.

""" + content[end:]
    content = content.replace("./.heap/bin/heap", "heap")
    content = content.replace(".heap/.runtime/", "<state_root>/")
    content = content.replace(".heap/.developer", "<state_root>/.developer")
    for script, command in (("init_developer", "developer"), ("task", "task"),
                            ("get_context", "context"), ("add_session", "session")):
        for prefix in ("python3 ./.heap/scripts/", "python3 .heap/scripts/"):
            content = content.replace(prefix + script + ".py", "heap " + command)
    return content


def assets(plan: dict, fresh: bool) -> dict[str, str]:
    from common.private_init_plan import BOOTSTRAP

    if not fresh:
        if not plan.get("append"):
            return {}
        return {"spec/" + path: body for path, body in plan.get("spec", {}).items()}

    templates = Path(__file__).resolve().parents[2]
    files = {}
    if "workflow" in plan:
        files["workflow.md"] = plan["workflow"]
    else:
        source = templates / "trellis/workflow.md"
        require(inspect_path(source, directory=False))
        files["workflow.md"] = render_workflow(source.read_text(encoding="utf-8"))
    if "spec" in plan:
        files.update({"spec/" + path: body for path, body in plan["spec"].items()})
    else:
        spec = templates / "markdown/spec"
        require(inspect_path(spec))
        for source in spec.rglob("*.md.txt"):
            require(inspect_path(source, directory=False))
            path = source.relative_to(spec).with_suffix("").as_posix()
            files["spec/" + path] = source.read_text(encoding="utf-8")
        require(len(files) > 1)
    if "mainline" in plan:
        files["mainline.md"] = plan["mainline"]
    if "bootstrap" in plan:
        task = plan["bootstrap"]
        files[f"tasks/{BOOTSTRAP}/task.json"] = json.dumps(task["task"], ensure_ascii=False, indent=2)
        files[f"tasks/{BOOTSTRAP}/prd.md"] = task["prd"]
    return files


def initialize(args: list[str]) -> int:
    from common.private_init_plan import parse
    from common.private_init_transaction import resume

    plan = parse(args)
    project = manage("register")
    with checked_write(project):
        private.bind(project)
        resume(project, plan, assets)
    return 0


def minimal(args: list[str]) -> int:
    from common.active_task import resolve_context_key

    parser = argparse.ArgumentParser(prog="heap context", allow_abbrev=False)
    parser.add_argument("--minimal", action="store_true", required=True)
    parser.add_argument("--json", action="store_true", required=True)
    parser.add_argument("--host", required=True)
    parser.add_argument("--session", required=True)
    options = parser.parse_args(args)
    project = probe()
    result = dict(status=project.status, bound=False, phase="no_task")
    if project.status == "private":
        private.bind(project)
        host = "claude" if options.host == "claude-code" else options.host
        key = resolve_context_key({"session_id": options.session}, host,
                                  allow_environment_context=False)
        try:
            require(host.strip() and key)
            phase = session_phase(project, key)
            if phase is not None:
                result.update(bound=True, phase=phase)
        except (ValueError, OSError, RecursionError):
            result.update(status="unavailable", phase="unknown")
    print(json.dumps(result))
    return 0


def session_phase(project, key: str) -> str | None:
    """Return None only for an absent pointer. Reject unverifiable bindings."""
    from common.startup_context import _record

    require(Path(key).name == key and "\\" not in key)
    sessions = project.state_root / "sessions"
    pointer = sessions / (key + ".json")
    if not inspect_path(sessions) or not inspect_path(pointer, directory=False):
        return None
    ref = _record(pointer).get("current_task")
    require(isinstance(ref, str) and ref.startswith(".heap/tasks/"))
    tasks = project.knowledge_root / "tasks"
    name = ref.removeprefix(".heap/tasks/")
    require(name and Path(name).name == name and name not in (".", "..", "archive")
            and name.isprintable() and "\\" not in name)
    folder = tasks / name
    require(inspect_path(tasks) and inspect_path(folder))
    phase = _record(folder / "task.json").get("status")
    require(phase in ("planning", "in_progress", "review", "completed"))
    return phase
