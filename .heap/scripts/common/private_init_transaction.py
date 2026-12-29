"""Resume a per-project private initialization under checked_write."""

from __future__ import annotations

from datetime import datetime
import json
import os
from pathlib import Path

from . import private_history as history, private_history_git as git
from .developer import initial_index, initial_journal
from .identity_files import inspect_path, require
from .identity_registry import unique
from .private_init_plan import BOOTSTRAP, text, validate_spec
from .private_runtime import developer_name
from .project_identity import Identity


def owner(state: Path) -> str | None:
    marker = state / ".developer"
    if not inspect_path(marker, directory=False):
        return None
    names = [line[5:] for line in marker.read_text(encoding="utf-8").splitlines()
             if line.startswith("name=")]
    require(len(names) == 1)
    return developer_name(names[0])


def established(root: Path) -> bool:
    if not any(root.iterdir()):
        return False
    if not inspect_path(root / "workflow.md", directory=False) or not inspect_path(root / ".git"):
        raise ValueError("Incomplete private knowledge without a pending plan. Inspect workflow.md and private history.")
    git.repository(root)
    if "workflow.md" not in history.tree(root, "HEAD"):
        raise ValueError("Incomplete private history: workflow.md is not tracked")
    return True


def prepare(project: Identity, user: str, files: dict[str, str], fresh: bool) -> dict:
    root, state = project.knowledge_root, project.state_root
    if not owner(state):
        files[".developer"] = f"name={user}\ninitialized_at={datetime.now().isoformat()}\n"
        files[f"workspace/{user}/journal-1.md"] = initial_journal(user)
        files[f"workspace/{user}/index.md"] = initial_index(user)
    missing = {}
    for name, body in files.items():
        target = (state if name == ".developer" else root) / name
        if not inspect_path(target, directory=False):
            missing[name] = body
    return dict(copy=project.copy_id, user=user, fresh=fresh, files=missing)


def load(pending: Path, project: Identity) -> dict:
    record = json.loads(pending.read_bytes(), object_pairs_hook=unique)
    require(isinstance(record, dict) and isinstance(record.get("fresh"), bool))
    if record.get("copy") != project.copy_id:
        raise ValueError("Resume pending private initialization from its original copy")
    user = developer_name(text(record.get("user")))
    files = record.get("files")
    require(isinstance(files, dict))
    allowed = {".developer", f"workspace/{user}/journal-1.md", f"workspace/{user}/index.md"}
    if record["fresh"]:
        require("workflow.md" in files)
        allowed.update(("workflow.md", "mainline.md", f"tasks/{BOOTSTRAP}/task.json",
                        f"tasks/{BOOTSTRAP}/prd.md"))
    for name, body in files.items():
        require(name in allowed or name.startswith("spec/"))
        text(body)
    validate_spec({name[5:]: body for name, body in files.items() if name.startswith("spec/")})
    return record


def finish(project: Identity, record: dict, pending: Path) -> None:
    root, state = project.knowledge_root, project.state_root
    files = record["files"]
    if not record["fresh"]:
        require(established(root))
    for folder in git.DIRECTORIES:
        (root / folder).mkdir(exist_ok=True)
    missing = {}
    for name, body in files.items():
        target = (state if name == ".developer" else root) / name
        if inspect_path(target, directory=False):
            if target.read_bytes() != body.encode():
                raise ValueError(f"Pending private initialization conflict: {name}. Review edits before retrying")
        else:
            missing[target] = body

    # A fixed, private staging path makes a kill between link and unlink recoverable.
    stage = pending.with_suffix(".stage")
    for target, body in missing.items():
        target.parent.mkdir(parents=True, exist_ok=True)
        with stage.open("xb") as stream:
            stream.write(body.encode())
        os.link(stage, target)
        stage.unlink()
    require(owner(state) is not None)
    paths = [name for name in files if name != ".developer"]
    if paths:
        message = "Initialize private knowledge" if record["fresh"] else "Extend private knowledge"
        history.queue(project, paths, message, record["fresh"])
        committed = history.tree(root, "HEAD")
        require(all(committed.get(name) == history.digest(files[name].encode()) for name in paths))
    pending.unlink()


def resume(project: Identity, plan: dict, assets) -> None:
    from .private_runtime import check_tree

    root, state = history.roots(project)
    pending = root.parent / "init-pending.json"
    record = None
    if inspect_path(pending, directory=False, private=True):
        record = load(pending, project)
        # Unlink only the reserved temporary name, never its destination.
        pending.with_suffix(".stage").unlink(missing_ok=True)
    check_tree(root)
    check_tree(state)
    if inspect_path(state / "history-pending.json", directory=False, private=True):
        history.initialize(project)  # Retry the existing snapshot before any new writes.
    if record is None:
        fresh = not established(root)
        record = prepare(project, plan.get("user", "local"), assets(plan, fresh), fresh)
        if record["files"]:
            history.atomic(pending, json.dumps(record, ensure_ascii=False).encode())
        else:
            record = None
    if record:
        finish(project, record, pending)
    actual = owner(state)
    if "user" in plan and actual != plan["user"]:
        print(f"Private copy belongs to {actual}. Developer not switched to {plan['user']}.")
    print(f"Private knowledge: {root}")
