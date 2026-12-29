"""Private history writers. Callers hold project_identity.checked_write throughout."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
from tempfile import NamedTemporaryFile, TemporaryDirectory

from .context_files import CONTEXT_PATHS
from .identity_files import inspect_path, require
from .private_history_git import BASE_ROOTS, business_head, execute, files, managed, repository
from .project_identity import Identity


def roots(identity: Identity) -> tuple[Path, Path]:
    root, state = identity.knowledge_root, identity.state_root
    if identity.status != "private" or not root or not state:
        raise ValueError("Expected a registered private project")
    for path in (root.parent.parent, root.parent, root, state.parent, state):
        path.mkdir(mode=0o700, exist_ok=True)
        require(inspect_path(path, private=True))
    return root, state


def atomic(path: Path, data: bytes) -> None:
    with NamedTemporaryFile(dir=path.parent, delete=False) as stream:
        temp = Path(stream.name)
        try:
            stream.write(data)
            stream.close()
            inspect_path(path, directory=False)
            temp.replace(path)
        finally:
            temp.unlink(missing_ok=True)


def tree(root: Path, rev: str) -> dict[str, str]:
    entries = {}
    for item in execute(root, ["ls-tree", "-rz", rev]).split(b"\0"):
        if item:
            meta, name = item.decode().split("\t", 1)
            mode, kind, oid = meta.split()
            require(mode == "100644" and kind == "blob" and managed(name))
            entries[name] = oid
    return entries


def digest(data: bytes) -> str:
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def selected(name: str, paths: list[str]) -> bool:
    return any(name == path or name.startswith(path + "/") for path in paths)


def publish(root: Path, state: Path, record: dict, pending: Path) -> None:
    paths = record["paths"]
    require(isinstance(paths, list) and paths and all(isinstance(p, str) and managed(p) for p in paths))
    repository(root, record["initial"] is True)
    refs = execute(root, ["for-each-ref", "--format=%(objectname)", "refs/heads/main"]).splitlines()
    require(len(refs) <= 1)
    head = refs[0].decode() if refs else ""
    previous = tree(root, head) if head else {}
    if record["initial"] and head and not record.get("target"):
        pending.unlink()
        return
    content = files(root, paths)
    wanted = {name: digest(data) for name, data in content.items()}
    if wanted != record["snapshot"]:
        raise ValueError("Pending paths changed. Review edits before retrying")
    changes = {name for name in previous if selected(name, paths)} | set(content)
    changes = {name for name in changes if previous.get(name) != wanted.get(name)}
    if record.get("target") == head:
        require(not changes)
        # Ref publication succeeded before interruption. Finish index synchronization.
        changes = set(record["changed"])
        require(all(managed(name) and selected(name, paths) for name in changes))
        previous = record["before"]
        require(isinstance(previous, dict))
    elif "base" in record and head != record["base"]:
        raise ValueError("Private HEAD changed during retry")
    elif not changes and head:
        pending.unlink()
        return

    parents = {parent.as_posix() for name in changes for parent in Path(name).parents}
    staged = {}
    for item in execute(root, ["ls-files", "--stage", "-z"]).split(b"\0"):
        if item:
            meta, name = item.decode().split("\t", 1)
            if name in changes:
                mode, oid, stage = meta.split()
                require(mode == "100644" and stage == "0")
                staged[name] = oid
            elif name in parents or any(parent.as_posix() in changes for parent in Path(name).parents):
                raise ValueError("Overlapping private index entry")
    if any(staged.get(n) != previous.get(n) and staged.get(n) != wanted.get(n)
           for n in changes):
        raise ValueError("Conflicting staged private changes")
    if (root / ".git/index.lock").exists():
        raise ValueError("Private Git index is locked")

    lines = []
    for name in sorted(changes):
        if name in content:
            oid = execute(root, ["hash-object", "-w", "--stdin", "--no-filters"],
                          content[name]).strip().decode()
            require(oid == wanted[name])
            lines.append(f"100644 {oid}\t{name}\0")
        else:
            lines.append(f"0 {'0' * 40}\t{name}\0")
    update = "".join(lines).encode()
    if record.get("target") != head:
        with TemporaryDirectory(dir=state) as temp:
            index = Path(temp) / "index"
            if head:
                execute(root, ["read-tree", head], index=index)
            execute(root, ["update-index", "-z", "--index-info"], update, index)
            new_tree = execute(root, ["write-tree"], index=index).strip().decode()
            args = ["commit-tree", new_tree] + (["-p", head] if head else [])
            target = execute(root, args, record["message"].encode()).strip().decode()
        record.update(base=head, target=target, changed=sorted(changes),
                      before={name: previous.get(name) for name in changes})
        atomic(pending, json.dumps(record).encode())
        execute(root, ["update-ref", "refs/heads/main", target, head or "0" * 40])
    execute(root, ["update-index", "-z", "--index-info"], update)
    pending.unlink()


def queue(identity: Identity, paths: list[str], message: str, initial: bool) -> None:
    try:
        root, state = roots(identity)
        require(paths and message.strip())
        pending = state / "history-pending.json"
        if inspect_path(pending, directory=False, private=True):
            if initial:
                retry(identity)
                return
            raise ValueError("Run heap history retry before committing more changes")
        snapshot = {name: digest(data) for name, data in files(root, paths).items()}
        if identity.business_root is None:
            raise ValueError("Missing business root")
        record = dict(paths=paths, snapshot=snapshot, initial=initial,
                      message=f"{message.strip()}\n\nBusiness-HEAD: {business_head(identity.business_root)}\n")
        if not initial and any(name in CONTEXT_PATHS for name in paths):
            # Pin HEAD even if an index lock interrupts us before commit-tree.
            repository(root)
            record["base"] = execute(root, ["rev-parse", "--verify", "HEAD"]).decode().strip()
        atomic(pending, json.dumps(record).encode())
        publish(root, state, record, pending)
    except (OSError, ValueError, RuntimeError, TypeError, KeyError, AttributeError) as exc:
        raise ValueError(f"Private history failed: {exc}. Check heap history status and retry") from exc


def initialize(identity: Identity) -> None:
    queue(identity, list(BASE_ROOTS), "Initialize private knowledge", True)


def commit_managed(identity: Identity, paths: list[str], message: str) -> None:
    queue(identity, paths, message, False)


def retry(identity: Identity) -> None:
    root, state = roots(identity)
    pending = state / "history-pending.json"
    if inspect_path(pending, directory=False, private=True):
        record = json.loads(pending.read_text(encoding="utf-8"))
        require(isinstance(record, dict))
        publish(root, state, record, pending)
