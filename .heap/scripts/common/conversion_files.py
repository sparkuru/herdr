"""Data and template boundaries for installed Shared/Private conversion."""

from __future__ import annotations

import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import stat
import sys

from . import private_history_git as git
from .context_files import PROJECT_PATHS, decode_document
from .identity_files import inspect_path, require
from .identity_registry import unique
from .private_convert import snapshot, digest
from .private_init_transaction import owner

RECEIPT = ".template-hashes.json"


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def fingerprint(path: Path) -> str | None:
    """Include empty directories, file modes and contents, never follow links."""
    try:
        info = path.lstat()
    except FileNotFoundError:
        return None
    if stat.S_ISDIR(info.st_mode):
        return digest(snapshot(path))
    require(inspect_path(path, directory=False) and info.st_uid == os.geteuid())
    return digest({"mode": stat.S_IMODE(info.st_mode), "hash": sha(path.read_bytes())})


def create(path: Path, data: bytes, executable: bool = False) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as stream:
        stream.write(data)
    if executable:
        path.chmod(0o700)


def developer(state: Path) -> bytes | None:
    name = owner(state)
    if not name:
        return None
    # Never export arbitrary fields from the private state directory.
    data = (state / ".developer").read_bytes()
    if any(line != f"name={name}" and not re.fullmatch(r"initialized_at=[0-9T:.+ -]+", line)
           for line in data.decode().splitlines()):
        raise ValueError("Unexpected .developer metadata")
    return data


def confirm_context(paths: list[str], confirmed: list[str]) -> None:
    if sorted(confirmed) != sorted(paths):
        flags = " ".join(f"--export-context {name}" for name in sorted(paths))
        raise ValueError("Review private context before sharing. Confirm exactly these paths: "
                         + (flags or "(none)"))


def knowledge(source: Path, target: Path, private_source: bool, templates: dict,
              confirmed: list[str] | None = None) -> list[str]:
    from private_runtime_entry import render_workflow

    shared_default = templates["core"]["workflow.md"]
    private_default = render_workflow(shared_default)
    old, new = (private_default, shared_default) if private_source else (shared_default, private_default)
    entries = snapshot(source, knowledge=private_source)
    require(entries.get("workflow.md", [None, None])[1])
    if ".git" in entries:
        raise ValueError("Refusing to move a nested .heap Git repository")
    documents = sorted(entries.keys() & set(git.CONTEXT_PATHS))
    if private_source:
        if "AGENTS.md" in documents and PROJECT_PATHS["AGENTS"] in documents:
            raise ValueError("AGENTS.md and context/AGENTS.md conflict. Preserve both and resolve before export.")
        confirm_context(documents, confirmed or [])
    for name, (_, content) in sorted(entries.items()):
        parts = name.split("/")
        if name == "context" and content is None:
            continue
        if name in documents:
            require(content is not None and (private_source or name != "AGENTS.md"))
            data = (source / name).read_bytes()
            require(sha(data) == content)
            decode_document(data)
            create(target / (PROJECT_PATHS["AGENTS"] if name == "AGENTS.md" else name), data)
            continue
        if parts[0] == "context":
            raise ValueError(f"Review unsupported context before conversion: {name}")
        if parts[0] not in git.BASE_ROOTS:
            if private_source and (not parts[0].startswith(".") or parts[0] == ".gitignore"):
                raise ValueError(f"Review unsupported private knowledge before export: {name}")
            continue
        if not git.managed(name):
            if ".git" in parts:
                raise ValueError(f"Nested repository in {name}")
            if any(part.startswith(".") for part in parts):
                if not private_source and not any(part in (".agents", ".agent-log", ".session-id",
                                                          ".plan-log", ".runtime") for part in parts):
                    raise ValueError(f"Review hidden Shared knowledge before conversion: {name}")
                continue  # Local logs, session pointers and other hidden state.
            raise ValueError(f"Unsupported knowledge path: {name}")
        if any(part.lower() in ("credentials", "credentials.json", "auth.json", "id_rsa",
                                "id_ed25519", "secrets", "secrets.json", "__pycache__")
               or part.lower().endswith((".pem", ".key", ".p12", ".pfx", ".pyc"))
               for part in parts):
            raise ValueError(f"Review sensitive or local file before conversion: {name}")
        if content is None:
            require(len(parts) > 1 or name in git.KNOWLEDGE_DIRS)
            (target / name).mkdir()
        else:
            require(name not in git.KNOWLEDGE_DIRS)
            data = (source / name).read_bytes()
            require(sha(data) == content)
            if name == "workflow.md" and data == old.encode():
                data = new.encode()
            create(target / name, data)
    for folder in git.DIRECTORIES:
        (target / folder).mkdir(exist_ok=True)
    return documents


def template_hash(body: str) -> str:
    return sha(body.replace("\r\n", "\n").encode())


def attributes(root: Path) -> bytes | None:
    """Only a normal stage-zero entry identical to the HEAD blob is eligible."""
    def run(*args: str) -> bytes:
        return git.execute(root, list(args), business=True)

    name = ".gitattributes"
    index = run("ls-files", "-t", "--stage", "-z", "--", name)
    head = (run("ls-tree", "-z", "HEAD", "--", name)
            if run("rev-parse", "--revs-only", "HEAD").strip() else b"")
    if not index and not head:
        return None
    match = re.fullmatch(rb"(100644|100755) blob ([0-9a-f]+)\t\.gitattributes\x00", head)
    if not match or index != b"H " + match[1] + b" " + match[2] + b" 0\t.gitattributes\0":
        raise ValueError("Staged or skip-worktree .gitattributes conflicts with conversion")
    return run("cat-file", "blob", match[2].decode())


def check_extras(local: Path, core: dict, hashes: dict) -> None:
    """Do not silently discard project data when regenerating the runtime."""
    for name, (_, content) in snapshot(local).items():
        top = name.split("/")[0]
        if top in (*git.BASE_ROOTS, "context", ".runtime", ".current-task", ".developer", ".version", RECEIPT):
            continue
        if name == "." or "__pycache__" in name.split("/"):
            continue
        if content is None and any(key.startswith(name + "/") for key in core):
            continue
        if name.startswith(("scripts/", "bin/")) and (name in core or ".heap/" + name in hashes):
            if content != hashes.get(".heap/" + name):
                print(f"Modified runtime retained only in transaction backup: .heap/{name}", file=sys.stderr)
            continue
        if (name == ".gitignore" and content) or (name in core and content == template_hash(core[name])):
            continue
        raise ValueError(f"Preserve or relocate unsupported user file before conversion: .heap/{name}")


def scrub(root: Path, templates: dict, stage: Path) -> dict[str, str | None]:
    """Require both an installation receipt and matching installed template bytes."""
    local = root / ".heap"
    record = json.loads((local / RECEIPT).read_bytes(), object_pairs_hook=unique)
    require(isinstance(record, dict) and record.get("__version") == 2)
    hashes = record.get("hashes")
    require(isinstance(hashes, dict) and ".heap/scripts/heap.py" in hashes)
    check_extras(local, templates["core"], hashes)
    # The prior release may differ. Verify its receipt, never execute or
    # publish the old launcher when rendering Shared again.
    if hashes.get(".heap/bin/heap") != sha((local / "bin/heap").read_bytes()):
        raise ValueError("Cannot verify Shared launcher ownership. Review .heap/bin/heap and receipt.")
    allowed = templates["integrations"]
    names = [key for key in hashes if not key.startswith(".heap/")]
    if any(key not in allowed for key in names):
        raise ValueError("Unsupported integration in template receipt. Review before converting.")
    changes = {}
    for name, body in allowed.items():
        path = root / name
        for parent in reversed(path.relative_to(root).parents):
            inspect_path(root / parent)
        if not inspect_path(path, directory=False):
            if name in names:
                raise ValueError(f"Missing or sparse managed path: {name}. Review the installation.")
            continue
        initial = fingerprint(path)
        data = path.read_bytes()
        block = body.encode()
        if name == ".gitattributes":
            if block not in data:
                continue
            base = attributes(root)
            if base is not None:
                separator = b"\n" if base.endswith(b"\n") else b"\n\n"
                if data != base + separator + block:
                    raise ValueError("Expected only the init append after HEAD in .gitattributes")
                create(stage / name, base)
                shutil.copystat(path, stage / name)
                changes[name] = initial
                continue
            if hashes.get(name) != template_hash(body) or data != block:
                continue  # Older init did not record ownership. Leave untracked bytes alone.
        elif name not in names:
            if (name == "AGENTS.md" and b"<!-- HEAP:" in data) or (
                    name.startswith((".codex/hooks", ".codex/agents/heap-", ".agents/skills/heap-"))
                    and (data == block or b".heap/" in data)):
                raise ValueError(f"Missing installation receipt for {name}")
            continue
        elif hashes[name] != template_hash(body):
            raise ValueError(f"Unverified template receipt for {name}")
        if name in ("AGENTS.md", ".gitattributes"):
            if data.count(block) != 1:
                raise ValueError(f"Modified managed block in {name}")
            remaining = data.replace(block, b"", 1)
            if name == "AGENTS.md" and b"<!-- HEAP:" in remaining:
                raise ValueError("Ambiguous AGENTS.md markers")
            if remaining:
                create(stage / name, remaining)
                shutil.copystat(path, stage / name)
        elif data != block:
            raise ValueError(f"Modified integration: {name}. Preserve edits before converting.")
        changes[name] = initial
    return changes


def shared(stage: Path, source: Path, state: Path, templates: dict,
           previous: Path | None, names: list[str], confirmed: list[str]) -> None:
    local = stage / ".heap"
    local.mkdir()
    knowledge(source, local, True, templates, confirmed)
    identity = developer(state)
    if identity:
        create(local / ".developer", identity)
    hashes = {}
    if previous and inspect_path(previous / ".heap/.gitignore", directory=False):
        create(local / ".gitignore", (previous / ".heap/.gitignore").read_bytes())
    for name, body in templates["core"].items():
        if not (local / name).exists():
            create(local / name, body.encode(), name.endswith(".py") or name == "bin/heap")
        hashes[".heap/" + name] = template_hash(body)
    for name in names:
        body = templates["integrations"][name]
        if previous:
            original = previous / name
            require(inspect_path(original, directory=False))
            data = original.read_bytes()
            if body.encode() not in data:
                raise ValueError(f"Installed template changed for {name}")
            create(stage / name, data)
            shutil.copystat(original, stage / name)
        else:
            data = body.encode()
            create(stage / name, data)
        if name != ".gitattributes" or data == body.encode():
            hashes[name] = template_hash(body)
    create(local / ".version", templates["version"].encode())
    create(local / RECEIPT, (json.dumps({"__version": 2, "hashes": hashes}, indent=2) + "\n").encode())
