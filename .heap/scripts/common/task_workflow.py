#!/usr/bin/env python3
"""Resolve a task's workflow and prepare reusable workflow snapshots."""

from __future__ import annotations

from . import private_runtime as private

import hashlib
import os
import re
import stat
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .active_task import resolve_active_task, resolve_task_ref
from .io import read_json_checked
from .paths import DIR_WORKFLOW

WORKFLOW_META_KEY = "trellis_workflow"
WORKFLOW_SNAPSHOT_NAME = "workflow.md"
_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$")
_DIGEST_RE = re.compile(r"^[a-f0-9]{64}$")


class TaskWorkflowError(ValueError):
    """A requested task workflow cannot be selected or read."""


@dataclass(frozen=True)
class WorkflowDefinition:
    """A validated reusable workflow ready to copy into a task."""

    name: str
    content: bytes
    digest: str

    def metadata(self) -> dict[str, object]:
        """Describe the original selection without restricting later edits."""
        return {"version": 1, "name": self.name, "sha256": self.digest}


def read_workflow_definition(repo_root: Path, name: str) -> WorkflowDefinition:
    """Load one named local definition without following source symlinks."""
    if not _NAME_RE.fullmatch(name):
        raise TaskWorkflowError("Workflow name must use letters, digits, underscores, or hyphens (1-64 characters).")

    directory = private.knowledge(repo_root) / "workflows"
    source = directory / f"{name}.md"
    try:
        directory_stat = directory.lstat()
        source_stat = source.lstat()
        if not stat.S_ISDIR(directory_stat.st_mode) or not stat.S_ISREG(source_stat.st_mode):
            raise TaskWorkflowError(f"Workflow definition must be a regular file in a real directory: {source}")
        flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
        fd = os.open(source, flags)
        with os.fdopen(fd, "rb") as stream:
            opened = os.fstat(stream.fileno())
            if not stat.S_ISREG(opened.st_mode) or (opened.st_dev, opened.st_ino) != (source_stat.st_dev, source_stat.st_ino):
                raise TaskWorkflowError(f"Workflow definition changed while opening: {source}")
            content = stream.read()
        text = content.decode("utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        raise TaskWorkflowError(f"Cannot read workflow definition {source}: {exc}") from exc
    if not text.strip():
        raise TaskWorkflowError(f"Workflow definition is empty: {source}")
    return WorkflowDefinition(name, content, hashlib.sha256(content).hexdigest())


def write_workflow_snapshot(task_dir: Path, definition: WorkflowDefinition) -> Path:
    """Create a snapshot exclusively, never replacing existing task data."""
    snapshot = task_dir / WORKFLOW_SNAPSHOT_NAME
    try:
        stream = snapshot.open("xb")
    except OSError as exc:
        raise TaskWorkflowError(f"Cannot create task workflow {snapshot}: {exc}") from exc
    try:
        with stream:
            stream.write(definition.content)
    except OSError as exc:
        try:
            snapshot.unlink()
        except OSError:
            pass
        raise TaskWorkflowError(f"Cannot write task workflow {snapshot}: {exc}") from exc
    return snapshot


def resolve_workflow_path(
    repo_root: Path,
    task_ref: str | None = None,
    platform_input: dict[str, Any] | None = None,
    platform: str | None = None,
) -> Path:
    """Return the selected task snapshot, or the project default for legacy tasks."""
    if task_ref is None:
        active = resolve_active_task(repo_root, platform_input, platform)
        if active.stale:
            raise TaskWorkflowError(f"Active task is missing: {active.task_path}")
        task_ref = active.task_path
    elif not task_ref.strip():
        raise TaskWorkflowError("The explicit task reference is empty.")
    if not task_ref:
        return private.knowledge(repo_root) / "workflow.md"

    task_dir = resolve_task_ref(task_ref, repo_root)
    if task_dir is None or not task_dir.is_dir():
        raise TaskWorkflowError(f"Task cannot be resolved: {task_ref}")
    record, reason = read_json_checked(task_dir / "task.json")
    if record is None:
        raise TaskWorkflowError(f"Cannot read task record for {task_ref}: {reason}")
    meta = record.get("meta")
    if not isinstance(meta, dict) or WORKFLOW_META_KEY not in meta:
        return private.knowledge(repo_root) / "workflow.md"

    binding = meta[WORKFLOW_META_KEY]
    if (
        not isinstance(binding, dict)
        or type(binding.get("version")) is not int
        or binding["version"] != 1
        or not isinstance(binding.get("name"), str)
        or not _NAME_RE.fullmatch(binding["name"])
        or not isinstance(binding.get("sha256"), str)
        or not _DIGEST_RE.fullmatch(binding["sha256"])
    ):
        raise TaskWorkflowError(f"Invalid task workflow binding in {task_dir / 'task.json'}")

    snapshot = task_dir / WORKFLOW_SNAPSHOT_NAME
    try:
        snapshot_stat = snapshot.lstat()
    except OSError as exc:
        raise TaskWorkflowError(f"Cannot read bound task workflow {snapshot}: {exc}") from exc
    if not stat.S_ISREG(snapshot_stat.st_mode):
        raise TaskWorkflowError(f"Bound task workflow is not a regular file: {snapshot}")
    try:
        content = snapshot.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as exc:
        raise TaskWorkflowError(f"Cannot read bound task workflow {snapshot}: {exc}") from exc
    if not content.strip():
        raise TaskWorkflowError(f"Bound task workflow is empty: {snapshot}")
    return snapshot
