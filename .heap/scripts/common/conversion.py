"""Installed-only conversion. The registry lock covers planning and publication."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import sys
from uuid import uuid4

from . import conversion_files as files
from . import identity_registry as registry
from . import private_history as history
from . import private_history_git as git
from .identity_files import (checked_directory, evidence, fingerprint, git_directory,
                             inspect_path, marker_id, require)
from .private_convert import digest, read, save, snapshot
from .private_init_transaction import established
from .project_identity import Identity, private, resolve


def protect(root: Path, names: list[str], attributes_hash: str | None) -> None:
    """Reject tracked, staged, sparse and file/directory collisions without refreshing Git."""
    def run(*args: str) -> bytes:
        return git.execute(root, list(args), business=True)

    require(run("rev-parse", "--show-toplevel") == os.fsencode(root) + b"\n")
    if attributes_hash is not None:
        base = files.attributes(root)
        if base is None or files.sha(base) != attributes_hash:
            raise ValueError("Changed .gitattributes HEAD or index. Restore the recorded Git baseline.")
        names = [name for name in names if name != ".gitattributes"]
    paths = sorted({name.split("/")[0] for name in names})
    indexed = run("ls-files", "-z", "--", *paths)
    head = run("rev-parse", "--revs-only", "HEAD").strip()
    committed = run("ls-tree", "-rz", "--name-only", "HEAD", "--", *paths) if head else b""
    for entry in (indexed + committed).split(b"\0"):
        if not entry:
            continue
        path = Path(os.fsdecode(entry))
        if any(path == Path(name) or path in Path(name).parents or Path(name) in path.parents
               for name in names):
            raise ValueError(f"Tracked or sparse Git path conflicts with conversion: {path}")


def guard(project: Identity) -> str:
    root, state = project.knowledge_root, project.state_root
    assert root and state
    for pending in (root.parent / "init-pending.json", state / "history-pending.json"):
        if inspect_path(pending, directory=False):
            raise ValueError("Finish private init or heap history retry before converting")
    require(established(root))
    git.execute(root, ["diff-index", "--cached", "--quiet", "HEAD", "--"])
    return digest(dict(knowledge=snapshot(root, knowledge=True), state=snapshot(state),
                       head=git.execute(root, ["rev-parse", "HEAD"]).decode()))


def checked(base: Path, name: str) -> Path:
    path = base / name
    for parent in reversed(path.relative_to(base).parents):
        inspect_path(base / parent)
    return path


def prepare(root: Path, project: Identity, tx: Path, templates: dict,
            previous: Path | None, old: dict, confirmed: list[str]) -> dict:
    before, after = tx / "before", tx / "after"
    before.mkdir()
    after.mkdir()
    local = root / ".heap"
    original = files.fingerprint(local)
    inputs = {}
    attributes_hash = None
    if project.status == "shared":
        require(original)
        inputs = files.scrub(root, templates, after)
        names = list(inputs)
        if inspect_path(after / ".gitattributes", directory=False):
            attributes_hash = files.sha((after / ".gitattributes").read_bytes())
        protect(root, [".heap", *names], attributes_hash)
        project = private(root, str(uuid4()), str(uuid4()), False, "", "")
        assert project.knowledge_root
        require(not inspect_path(project.knowledge_root.parent))
        knowledge, state = history.roots(project)
        documents = files.knowledge(local, knowledge, False, templates)
        developer = files.developer(local)
        if developer:
            files.create(state / ".developer", developer)
        if documents:
            print("Older Heap versions may reject context history. Keep the Shared backup.", file=sys.stderr)
        history.queue(project, [*git.BASE_ROOTS, *documents], "Initialize private knowledge", True)
        target = "private"
    else:
        require(original is None and not project.relocated)
        assert project.state_root and project.knowledge_root
        initial = guard(project)
        restore = None
        names = []
        if previous and old["target"] == "private" and old["owner"] == [project.project_id, project.copy_id]:
            restore = previous / "before"
            attributes_hash = old.get("attributes_hash")
            if files.fingerprint(restore / ".heap") != old["changes"][".heap"][0]:
                raise ValueError("Changed Shared backup. Restore the recorded .heap files first.")
            for name, (source, result) in old["changes"].items():
                if name == ".heap":
                    continue
                if (files.fingerprint(checked(root, name)) != result
                        or files.fingerprint(checked(restore, name)) != source):
                    raise ValueError(f"Integration conflict: {name}")
                inputs[name] = result
                names.append(name)
        elif not inspect_path(root / "AGENTS.md", directory=False):
            inputs["AGENTS.md"] = None
            names.append("AGENTS.md")
        protect(root, [".heap", *names], attributes_hash)
        files.shared(after, project.knowledge_root, project.state_root, templates, restore, names, confirmed)
        require(initial == guard(project))
        target = "shared"
    changes = {name: [files.fingerprint(checked(root, name)),
                      files.fingerprint(checked(after, name))] for name in [*names, ".heap"]}
    inputs[".heap"] = original
    require(all(changes[name][0] == value for name, value in inputs.items()))
    assert project.knowledge_root and project.state_root
    return dict(owner=[project.project_id, project.copy_id], changes=changes,
                knowledge_id=fingerprint(project.knowledge_root),
                target=target, exported_context=confirmed, private_hash=guard(project), attributes_hash=attributes_hash,
                state_hash=files.fingerprint(project.state_root))


def slot(root: Path, tx: Path, name: str, expected: list) -> tuple[Path, Path, Path, list]:
    paths = (checked(tx / "before", name), checked(root, name), checked(tx / "after", name))
    actual = [files.fingerprint(path) for path in paths]
    source, target = expected
    if actual not in ([None, source, target], [source, None, target], [source, target, None]):
        raise ValueError(f"Conversion conflict: {name}. Preserve edits and restore recorded bytes.")
    return paths[0], paths[1], paths[2], actual


def apply(root: Path, projects: dict, tx: Path, plan: dict, rollback: bool,
          current: dict, pointer: Path) -> None:
    completed = current["phase"] == "applied"
    project_id, copy = plan["owner"]
    project = private(root, project_id, copy, False, "", "")
    require(evidence(root, git_directory(root)) == plan["boundary"])
    # Reattaching a copy never writes the common knowledge tree. A sibling may
    # have advanced its history while this checkout was detached.
    if rollback and plan["target"] == "shared":
        require(project.knowledge_root and fingerprint(project.knowledge_root) == plan["knowledge_id"])
        require(established(project.knowledge_root))
        require(project.state_root and files.fingerprint(project.state_root) == plan["state_hash"])
    elif guard(project) != plan["private_hash"]:
        raise ValueError("Private knowledge, history or state changed. Preserve changes before recovery.")
    matches = [(p, c, record) for p, c, record in registry.entries(projects)
               if record["root"] == str(root) or record["identity"][0] == plan["boundary"][0]
               or record["identity"][1:2] == plan["boundary"][1:2] or c == copy]
    record = dict(root=str(root), identity=plan["boundary"], marked=False)
    require(not matches or matches == [(project_id, copy, record)])
    want_private = (plan["target"] == "private") != rollback
    if completed:
        require(bool(matches) != want_private)
    changes = plan["changes"]
    protect(root, list(changes), plan.get("attributes_hash"))
    for name, expected in changes.items():
        _, _, _, actual = slot(root, tx, name, expected)
        if completed:
            require(actual == [*expected, None])
    if rollback and current["phase"] != "reverting":
        current["phase"] = "reverting"
        save(pointer, current)
    # Each rename leaves one of three verifiable states, even on interruption.
    for name, expected in changes.items():
        before, local, after, actual = slot(root, tx, name, expected)
        archive, incoming = (after, before) if rollback else (before, after)
        wanted = expected[0 if rollback else 1]
        if actual[1] == wanted:
            continue
        if actual[1] is not None:
            archive.parent.mkdir(parents=True, exist_ok=True)
            local.rename(archive)
        if wanted is not None:
            local.parent.mkdir(parents=True, exist_ok=True)
            require(files.fingerprint(local) is None)
            incoming.rename(local)
    for name, expected in changes.items():
        require(slot(root, tx, name, expected)[3][1] == expected[0 if rollback else 1])
    require(evidence(root, git_directory(root)) == plan["boundary"])
    if want_private and not matches:
        projects.setdefault(project_id, {})[copy] = record
        registry.save(projects)
    elif not want_private and matches:
        del projects[project_id][copy]
        registry.save(projects)
    require(resolve(root, projects) == (project if want_private else Identity("shared", root)))


def transaction(root: Path, projects: dict, templates: dict, options: argparse.Namespace) -> dict:
    gitdir = git_directory(root)
    if not gitdir or marker_id(gitdir):
        raise ValueError("Expected an unmarked Git checkout root. Check heap probe.")
    boundary = evidence(root, gitdir)
    base = registry.home() / "conversions"
    if registry.home().stat().st_dev != root.stat().st_dev:
        raise ValueError("Conversion requires project and private storage on the same filesystem")
    base.mkdir(exist_ok=True)
    require(inspect_path(base, private=True))
    pointer = base / digest({"root": str(root)})
    previous = None
    old = {}
    current = {}
    if inspect_path(pointer, directory=False, private=True):
        current = read(pointer)
        require(registry.valid_id(current.get("id")))
        previous = base / current["id"]
        require(inspect_path(previous, private=True))
        for area in ("before", "after"):
            require(inspect_path(previous / area, private=True))
        old = read(previous / "plan")
        require(digest(old) == current["hash"] and old["boundary"] == boundary)
        require(old["target"] in ("private", "shared") and ".heap" in old["changes"])
        require(all(registry.valid_id(key) for key in old["owner"]))
        require(set(old["changes"]) <= {".heap", *templates["integrations"]})
    if options.resume or options.rollback:
        if not previous:
            raise ValueError("No conversion transaction for this checkout")
        tx, plan = previous, old
        require(not options.to or options.to == plan["target"])
        if options.resume:
            require(current["phase"] in ("applying", "reverting"))
    else:
        if current and current["phase"] not in ("applied", "reverted"):
            raise ValueError("Interrupted conversion. Run heap convert --resume or --rollback")
        project = resolve(root, projects)
        if project.status == "legacy-private":
            raise ValueError("Use heap private-convert for legacy private projects")
        if project.business_root != root or project.status not in ("shared", "private") or project.status == options.to:
            raise ValueError("Expected the opposite mode at this project root. Check heap probe.")
        tx = base / str(uuid4())
        tx.mkdir()
        plan = prepare(root, project, tx, templates,
                       previous if current.get("phase") == "applied" else None, old, options.export_context)
        plan["boundary"] = boundary
        plan["previous"] = current if current.get("phase") == "applied" else None
        save(tx / "plan", plan)
        current = dict(id=tx.name, hash=digest(plan), phase="applying")
        save(pointer, current)
    rollback = options.rollback or current["phase"] == "reverting"
    if rollback:
        require(current["phase"] in ("applying", "applied", "reverting"))
    if plan["target"] == "shared" and not rollback:
        files.confirm_context(plan.get("exported_context", []), options.export_context)
    if (plan["target"] == "shared") != rollback and not options.yes:
        raise ValueError("Shared writes private knowledge, config, tasks, journals and developer identity "
                         "into this checkout. Review for secrets before sharing. Confirm with --yes.")
    if (plan["target"] == "shared") != rollback:
        print("Writing Shared files. Review knowledge, config, tasks, journals and developer identity "
              "for secrets before sharing.", file=sys.stderr)
    try:
        apply(root, projects, tx, plan, rollback, current, pointer)
        current["phase"] = "reverted" if rollback else "applied"
        save(pointer, (plan.get("previous") if rollback else None) or current)
    except (OSError, ValueError) as exc:
        raise ValueError(f"{exc}. Transaction {tx}. Check files then run heap convert --resume "
                         "or heap convert --rollback") from exc
    return dict(status=resolve(root, projects).status, transaction=str(tx), backup=str(tx / "before"),
                project_id=plan["owner"][0], copy_id=plan["owner"][1])


def main(args: list[str]) -> int:
    from heap import VERSION

    templates = json.load(sys.stdin, object_pairs_hook=registry.unique)
    require(isinstance(templates, dict) and set(templates) == {"core", "integrations"})
    for group in templates.values():
        require(isinstance(group, dict))
        for name, body in group.items():
            require(isinstance(body, str) and not any(c in name for c in "\\:\0\r\n")
                    and all(part not in ("", ".", "..", ".git", ".heap") for part in name.split("/")))
    templates["version"] = VERSION
    parser = argparse.ArgumentParser(prog="heap convert", allow_abbrev=False,
        description="Convert at a Git project root. No business files are staged or committed.",
        epilog="Examples: heap convert --to private | heap convert --to shared --yes | "
               "heap convert --resume | heap convert --rollback --yes")
    parser.add_argument("--to", choices=("private", "shared"))
    parser.add_argument("-y", "--yes", action="store_true",
                        help="confirm writing private knowledge and identity into the checkout")
    parser.add_argument("--export-context", action="append", default=[], metavar="PATH",
                        help="approve one private knowledge path for Shared .heap/context/ "
                             "(repeat for each document, including legacy AGENTS.md)")
    recovery = parser.add_mutually_exclusive_group()
    recovery.add_argument("--resume", action="store_true", help="finish an interrupted conversion or rollback")
    recovery.add_argument("--rollback", action="store_true", help="undo the latest conversion if unchanged")
    options = parser.parse_args(args)
    if options.export_context and (options.rollback or options.to == "private"
                                   or not (options.resume or options.to == "shared")):
        parser.error("--export-context requires conversion to shared")
    if not (options.to or options.resume or options.rollback):
        parser.error("specify --to private|shared, --resume or --rollback")
    if options.to == "shared" and not options.rollback and not options.yes:
        parser.error("Shared writes private knowledge, config, tasks, journals and developer identity "
                     "into this checkout. Review for secrets before sharing. Confirm with --yes.")
    require(os.name == "posix")
    os.umask(0o077)
    root = checked_directory(Path.cwd())
    require(not registry.home().is_relative_to(root) and not root.is_relative_to(registry.home()))
    with registry.locked() as projects:
        result = transaction(root, projects, templates, options)
    print(json.dumps(result))
    return 0
