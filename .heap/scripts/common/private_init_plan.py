"""Validate the installed init-private stdin contract before registration."""

from __future__ import annotations

import json
from pathlib import PureWindowsPath
import sys
import unicodedata

from .identity_files import require
from .identity_registry import unique
from .private_history_git import managed
from .private_runtime import developer_name
from .types import TaskData

LIMIT = 16 * 1024 * 1024
BOOTSTRAP = "00-bootstrap-guidelines"


def text(value: object) -> str:
    require(isinstance(value, str) and "\0" not in value)
    value.encode("utf-8")  # Reject unpaired surrogates from JSON escapes.
    return value


def component(value: str) -> None:
    require(len(value.encode("utf-8")) <= 255 and not PureWindowsPath(value).is_reserved()
            and not any(c in '<>"|?*' for c in value))


def validate_spec(spec: dict) -> None:
    require(isinstance(spec, dict))
    names = set()
    parents = set()
    for path, content in spec.items():
        require(managed("spec/" + path) and path.lower().endswith(".md"))
        parts = path.split("/")
        require(len(parts) <= 128 and len(path.encode("utf-8")) <= 3072)
        for part in parts:
            component(part)
        key = unicodedata.normalize("NFC", path).casefold()
        require(key not in names)
        names.add(key)
        parents.update(key[:i] for i, char in enumerate(key) if char == "/")
        text(content)
    require(names.isdisjoint(parents))


def validate_bootstrap(value: dict) -> None:
    require(isinstance(value, dict) and set(value) == {"task", "prd"})
    text(value["prd"])
    task = value["task"]
    require(isinstance(task, dict) and set(task) == set(TaskData.__annotations__))
    require(task["id"] == task["name"] == BOOTSTRAP and task["status"] == "planning")
    require(task["meta"] == {} and task["subtasks"] == task["children"] == [])
    require(isinstance(task["relatedFiles"], list))
    for path in task["relatedFiles"]:
        require(managed("spec/" + text(path)))
    for field in ("title", "description", "priority", "creator", "assignee", "createdAt", "notes"):
        text(task[field])
    for field in ("dev_type", "scope", "package"):
        if task[field] is not None:
            text(task[field])
    for field in ("branch", "base_branch", "worktree_path", "commit", "pr_url", "parent", "completedAt"):
        require(task[field] is None)


def parse(args: list[str]) -> dict:
    if args != ["--plan"]:
        require(len(args) <= 1 and "--plan" not in args)
        return {"user": developer_name(args[0])} if args else {}

    raw = sys.stdin.buffer.read(LIMIT + 1)
    if len(raw) > LIMIT:
        raise ValueError("Private init plan exceeds 16 MiB")
    plan = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
    require(isinstance(plan, dict) and type(plan.get("version")) is int and plan["version"] == 1)
    require(set(plan) <= {"version", "user", "spec", "workflow", "mainline", "bootstrap", "append"})
    require(isinstance(plan.get("append", False), bool))
    component(developer_name(text(plan.get("user", "local"))))
    validate_spec(plan.get("spec", {}))
    for key in ("workflow", "mainline"):
        if key in plan:
            text(plan[key])
    if "bootstrap" in plan:
        validate_bootstrap(plan["bootstrap"])
    return plan
