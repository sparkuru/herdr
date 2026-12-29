"""Convert a legacy Git checkout without importing its scripts or session state."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
from tempfile import mkdtemp

from . import private_history as history
from . import private_history_git as git
from .identity_files import checked_directory, evidence, inspect_path, require
from .identity_registry import home, unique
from .io import write_json
from .private_runtime import developer_name
from .project_identity import Identity, checked_write, manage, probe


def snapshot(root: Path, knowledge: bool = False) -> dict:
    """Include empty directories and modes. Never traverse a link or special file."""
    checked_directory(root)
    result = {}
    device = root.stat().st_dev

    def visit(path: Path) -> None:
        info = path.lstat()
        require(info.st_dev == device and info.st_uid == os.geteuid())
        name = path.relative_to(root).as_posix()
        if stat.S_ISDIR(info.st_mode):
            require(inspect_path(path))
            result[name] = [stat.S_IMODE(info.st_mode), None]
            for child in path.iterdir():
                if knowledge and child == root / ".git":
                    require(inspect_path(child))
                    continue
                visit(child)
        else:
            require(inspect_path(path, directory=False))
            result[name] = [stat.S_IMODE(info.st_mode), hashlib.sha256(path.read_bytes()).hexdigest()]

    visit(root)
    return result


def digest(data: dict) -> str:
    return hashlib.sha256(json.dumps(data, sort_keys=True).encode()).hexdigest()


def validate(source: Path) -> dict:
    entries = snapshot(source)
    require(".private" in entries and "workflow.md" in entries)
    outputs = json.loads((source / ".private").read_bytes())
    require(isinstance(outputs, list))
    for name in outputs:
        require(isinstance(name, str) and name and not name.startswith("/")
                and not any(c in name for c in "\\:\0\r\n")
                and all(p not in ("", ".", "..") for p in name.split("/")))
    require(entries["workflow.md"][1])
    if ".developer" in entries:
        names = [line[5:] for line in (source / ".developer").read_text(encoding="utf-8").splitlines()
                 if line.startswith("name=")]
        require(len(names) == 1 and developer_name(names[0]))
    for name, (_, content) in entries.items():
        if name in git.DIRECTORIES:
            require(content is None)
        if name.split("/")[0] in git.LEGACY_ROOTS:
            require(git.managed(name) or any(p.startswith(".") for p in name.split("/")))
    return entries


def expected(entries: dict) -> dict:
    # Keep receipts and rollback snapshots compatible with older conversions.
    return {name: [0o700 if value[1] is None else 0o600, value[1]]
            for name, value in entries.items()
            if name == "." or (name.split("/")[0] in git.LEGACY_ROOTS and git.managed(name))}


def publish(source: Path, root: Path, state: Path, entries: dict) -> None:
    wanted = expected(entries)
    if not inspect_path(root, private=True):
        stage = Path(mkdtemp(dir=state))
        for name, (_, content) in sorted(wanted.items()):
            if name == ".":
                continue
            path = stage / name
            if content is None:
                path.mkdir(mode=0o700)
            else:
                with path.open("xb") as stream:
                    stream.write((source / name).read_bytes())
                path.chmod(0o600)
        require(snapshot(stage) == wanted and not inspect_path(root))
        stage.rename(root)
    require(snapshot(root, knowledge=True) == wanted)


def verify(root: Path, entries: dict) -> str:
    git.repository(root)
    require(snapshot(root, knowledge=True) == expected(entries))
    revision = git.execute(root, ["rev-parse", "--verify", "HEAD"]).decode().strip()
    require(history.tree(root, revision) == {
        name: history.digest((root / name).read_bytes())
        for name, (_, content) in expected(entries).items() if content
    })
    git.execute(root, ["diff-index", "--cached", "--quiet", "HEAD", "--"])
    return revision


def save(path: Path, data: dict) -> None:
    inspect_path(path, directory=False, private=True)
    require(write_json(path, data))


def read(path: Path) -> dict:
    require(inspect_path(path, directory=False, private=True))
    data = json.loads(path.read_bytes(), object_pairs_hook=unique)
    require(isinstance(data, dict))
    return data


def protect(root: Path) -> None:
    require(not git.execute(root, ["ls-files", "-z", "--", ".heap"], business=True))
    git.execute(root, ["--no-literal-pathspecs", "check-ignore", "-q", "--", ".heap/.private"], business=True)


def migrate(identity: Identity, tx: Path, plan: dict, rollback: bool) -> dict:
    """Only called inside checked_write. The original is itself the full backup."""
    root, state = identity.knowledge_root, identity.state_root
    assert root and state and identity.project_id and identity.copy_id
    key = [identity.project_id, identity.copy_id]
    original = tx / "original"
    if "owner" not in plan:
        require(inspect_path(original) and not inspect_path(root.parent))
        plan["owner"] = key
        save(tx / "plan", plan)
    require(plan.get("owner") == key)
    for directory in (root.parent.parent, root.parent, state.parent, state):
        directory.mkdir(mode=0o700, exist_ok=True)
        require(inspect_path(directory, private=True))
    backup = state / "legacy-backup"
    receipt = state / "conversion.json"
    if inspect_path(original):
        require(not inspect_path(backup) and digest(validate(original)) == plan.get("hash"))
        if not inspect_path(receipt, directory=False):
            save(receipt, plan)
        require(read(receipt) == plan)
        original.rename(backup)
    require(read(receipt) == plan)
    entries = validate(backup)
    require(digest(entries) == plan.get("hash"))
    result = dict(backup=str(backup), project_id=identity.project_id)
    completed = state / "converted.json"
    done = inspect_path(completed, directory=False, private=True)
    if done:
        require(read(completed) == {"revision": verify(root, entries)})
    if rollback:
        if inspect_path(root):
            require(snapshot(root, knowledge=True) == expected(entries))
        staged = Path(mkdtemp(dir=tx)) / "restore"
        shutil.copytree(backup, staged, symlinks=True)
        require(snapshot(staged) == entries)
        staged.rename(tx / "restore")
        staged.parent.rmdir()
        return result
    if not done:
        if ".developer" in entries:
            developer = state / ".developer"
            if not inspect_path(developer, directory=False, private=True):
                require(not inspect_path(root))
                history.atomic(developer, (backup / ".developer").read_bytes())
            require(developer.read_bytes() == (backup / ".developer").read_bytes())
        publish(backup, root, state, entries)
        if inspect_path(state / "history-pending.json", directory=False, private=True):
            history.retry(identity)
        else:
            history.initialize(identity)
        revision = verify(root, entries)
        require(snapshot(backup) == entries)
        save(completed, {"revision": revision})
    return dict(result, **read(completed))


def run(root: Path, gitdir: Path, action: str) -> dict:
    tx = gitdir / "heap-convert"
    local = root / ".heap"
    plan_path = tx / "plan"
    original = tx / "original"
    restore = tx / "restore"
    identity = probe(root)
    boundary = evidence(root, gitdir)
    if action == "start":
        require(identity == Identity("legacy-private", root))
        require(root.stat().st_dev == gitdir.stat().st_dev == home().parent.stat().st_dev)
        protect(root)
        plan = dict(boundary=boundary, hash=digest(validate(local)))
        tx.mkdir(mode=0o700)
        save(plan_path, plan)
    require(inspect_path(tx, private=True))
    plan = read(plan_path)
    require(plan.get("boundary") == boundary)
    rollback = action == "rollback"
    if inspect_path(local):
        require(identity == Identity("legacy-private", root) and "owner" not in plan)
        require(not inspect_path(original) and not inspect_path(restore))
        require(digest(validate(local)) == plan.get("hash"))
        if rollback:
            plan_path.unlink()
            tx.rmdir()
            return {"status": "legacy-private"}
        protect(root)
        local.rename(original)
        identity = probe(root)
    if inspect_path(restore):
        require(rollback and not inspect_path(original))
    elif identity.status == "unmanaged":
        require(inspect_path(original) and "owner" not in plan)
        require(digest(validate(original)) == plan.get("hash"))
        if rollback:
            original.rename(restore)
        else:
            identity = manage("register", cwd=root)
    result = {}
    if identity.status == "private":
        require(identity.business_root == root and not identity.relocated)
        with checked_write(identity, cwd=root) as actual:
            if not inspect_path(restore):
                result = migrate(actual, tx, plan, rollback)
            else:
                require(plan.get("owner") == [actual.project_id, actual.copy_id])
                assert actual.state_root
                require(read(actual.state_root / "conversion.json") == plan)
        if not rollback:
            return dict(result, status="private")
    require(rollback and digest(validate(restore)) == plan.get("hash"))
    protect(root)
    if identity.status == "private":
        require(probe(root) == identity)
        manage("detach", cwd=root)
    require(probe(root).status == "unmanaged" and not inspect_path(local))
    restore.rename(local)
    plan_path.unlink()
    tx.rmdir()
    return dict(result, status="legacy-private")


def convert(action: str) -> dict:
    require(os.name == "posix" and action in ("start", "resume", "rollback"))
    import fcntl

    root = checked_directory(Path.cwd())
    gitdir = checked_directory(root / ".git")
    require(not inspect_path(gitdir / "commondir", directory=False))
    fd = os.open(gitdir, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return run(root, gitdir, action)
    finally:
        os.close(fd)
