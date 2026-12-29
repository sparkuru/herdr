"""Offline review of fork history. Never integrate changes or execute project hooks."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import secrets
from typing import Any

Record = dict[str, Any]
ROOT = Path(".heap")
STORE = ROOT / "fork"
INVALID = "Invalid fork input or storage. Check options and ledger."
GIT_ERROR = "Local Git read failed. Check refs, available objects and Git version."
UNSAFE = re.compile(
    r"[\x00-\x1f\x7f-\x9f]|://|\S+@\S+:|(?:token|password|secret|api[_-]?key|authorization)\s*[:=]"
    r"|bearer\s+|gh[pousr]_|github_pat_|glpat-|sk-[a-z0-9_-]{16}|BEGIN .*PRIVATE KEY",
    re.I,
)


def safe(value: str) -> str:
    if not value.strip(" \t\n\r\v\f\ufeff").strip() or UNSAFE.search(value):
        raise ValueError("Unsafe text, URL or possible credential")
    return value


def digest(value: object) -> str:
    raw = json.dumps(value, ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(raw.encode("utf-8")).hexdigest()


# Schema order is part of the existing JSON.stringify checksum protocol.
PAIR = {"local": "oid", "upstream": "oid"}
CHANGE = {"commit": "oid", "status": "text", "path": "text", "from?": "text"}
INTENT = {
    "task?": "text",
    "reason?": "text",
    "category?": ("long-term", "temporary", "rejected"),
    "exitCondition?": "text",
}
DECISION = {
    **INTENT,
    "action": ("merge", "keep", "adapt", "replace", "rewrite", "drop", "defer"),
    "scope?": "text",
    "result?": ("verified", "failed", "deferred", "stopped"),
    "evidence?": "text",
    "commit?": "oid",
    "alternative?": "text",
}
# Required reason retains its position in the inherited intent schema.
DECISION = {("reason" if k == "reason?" else k): v for k, v in DECISION.items()}
ITEM = {
    "id": "oid",
    "change": CHANGE,
    "kind": "text",
    "shared": [CHANGE],
    "candidates": [{"local": CHANGE, "common": ["text"], "assessment": "text"}],
}
FIELDS: Record = {
    "init": {"base": "oid", "baseRef": "text", "ref": "text", "version?": "text"},
    "capture": {"changes": [CHANGE], "annotation?": INTENT},
    "review": {
        "start": PAIR,
        "items": [ITEM],
        "localOnly": [CHANGE],
        "dirty": ["text"],
    },
    "decide": {
        "id": "oid",
        "phase": ("proposed", "approved", "outcome"),
        "decision": DECISION,
    },
    "sync-point": {},
}


def parse(schema: Any, value: Any) -> Any:
    if isinstance(schema, dict) and isinstance(value, dict):
        result = {}
        for field, rule in schema.items():
            name = field.rstrip("?")
            if name in value or name == field:
                result[name] = parse(rule, value.get(name))
        return result
    if isinstance(schema, list) and isinstance(value, list):
        return [parse(schema[0], item) for item in value]
    if isinstance(value, str):
        if schema == "text":
            return safe(value)
        if schema == "oid" and re.fullmatch(r"[a-f0-9]{40}(?:[a-f0-9]{24})?", value):
            return value
        if isinstance(schema, tuple) and value in schema:
            return value
    raise ValueError(INVALID)


def normalize(event: Record) -> Record:
    kind = event["type"]
    return parse({**PAIR, "type": (kind,), **FIELDS[kind]}, event)


def directory(path: Path) -> bool:
    try:
        info = path.lstat()
    except FileNotFoundError:
        return False
    if not stat.S_ISDIR(info.st_mode) or getattr(info, "st_file_attributes", 0) & 0x400:
        raise ValueError("Unsafe directory")
    return True


def intent(options: Record) -> Record:
    data = parse(INTENT, options)
    if "task" in data:
        parts = data["task"].split("/")
        if parts[:2] == [".heap", "tasks"]:
            parts = parts[2:]
        path = ROOT / "tasks"
        if not directory(path) or not parts:
            raise ValueError("Expected a Heap task directory")
        for part in parts:
            if not re.fullmatch(r"[\w-][\w.-]*", part) or part.endswith("."):
                raise ValueError("Unsafe task path")
            path /= part
            if not directory(path):
                raise ValueError("Missing task directory")
    if "category" in data and "reason" not in data:
        raise ValueError("Category requires --reason")
    if data.get("category") == "temporary" and "exitCondition" not in data:
        raise ValueError("Temporary changes require --exit-condition")
    return data


class Ledger:
    def __init__(self) -> None:
        if not directory(ROOT) or os.path.lexists(".trellis"):
            raise ValueError("Expected only a .heap project")
        self.history: list[Record] = []
        self.previous = "origin"
        self.identity = STORE.lstat() if directory(STORE) else None
        if not self.identity:
            return
        for path in sorted(STORE.iterdir(), key=lambda p: p.name):
            if not re.fullmatch(r"[0-9]{8}\.json", path.name):
                continue
            info = path.lstat()
            if (
                path.name != self.filename()
                or not stat.S_ISREG(info.st_mode)
                or info.st_nlink != 1
            ):
                raise ValueError("Unsafe or incomplete fork history")
            with path.open("rb") as stream:
                if not os.path.samestat(info, os.fstat(stream.fileno())):
                    raise ValueError("Unsafe or incomplete fork history")
                raw = stream.read()
            try:
                record = json.loads(raw.decode("utf-8"))
                event = normalize(record["event"])
                checksum = digest([self.previous, event])
                if (
                    record["previous"] != self.previous
                    or record["checksum"] != checksum
                ):
                    raise ValueError()
            except (ValueError, KeyError, TypeError, RecursionError):
                raise ValueError(
                    "Invalid fork record. Restore history and keep manual notes separately."
                ) from None
            self.history.append(event)
            self.previous = checksum

    def filename(self) -> str:
        return f"{len(self.history) + 1:08d}.json"

    def append(self, data: Record) -> Record:
        event = normalize(data)
        checksum = digest([self.previous, event])
        record = {"previous": self.previous, "event": event, "checksum": checksum}
        raw = (json.dumps(record, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
        if not directory(ROOT) or os.path.lexists(".trellis"):
            raise ValueError("Expected only a .heap project")
        if self.identity is None:
            STORE.mkdir(mode=0o700)
            self.identity = STORE.lstat()
        if not directory(STORE) or not os.path.samestat(self.identity, STORE.lstat()):
            raise ValueError("Missing fork history")
        # A hard link publishes a complete record only if the sequence slot is free.
        parent = None
        if os.name == "posix":
            parent = os.open(STORE, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            if parent is not None and not os.path.samestat(
                self.identity, os.fstat(parent)
            ):
                raise ValueError("Missing fork history")
            self.publish(raw, parent)
        finally:
            if parent is not None:
                os.close(parent)
        return event

    def publish(self, raw: bytes, parent: int | None) -> None:
        base = STORE if parent is None else Path(".")
        name = base / (".fork-" + secrets.token_hex(16))
        fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=parent)
        published = False
        info = os.fstat(fd)
        try:
            with os.fdopen(fd, "wb") as stream:
                stream.write(raw)
            staged = os.stat(name, dir_fd=parent, follow_symlinks=False)
            if (
                not directory(ROOT)
                or self.identity is None
                or not os.path.samestat(self.identity, STORE.lstat())
                or not os.path.samestat(info, staged)
                or staged.st_nlink != 1
            ):
                raise ValueError("Unsafe or incomplete fork history")
            os.link(name, base / self.filename(), src_dir_fd=parent, dst_dir_fd=parent)
            published = True
        finally:
            try:
                if os.path.samestat(
                    info, os.stat(name, dir_fd=parent, follow_symlinks=False)
                ):
                    os.unlink(name, dir_fd=parent)
            except OSError:
                if published:
                    raise ValueError(
                        f"Fork record published. Check temporary link {STORE / name.name}"
                    ) from None


def git(*args: str) -> str:
    try:
        result = subprocess.run(
            [
                "git",
                "--no-lazy-fetch",
                "--no-replace-objects",
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=" + os.devnull,
                *args,
            ],
            env={**os.environ, "GIT_ALLOW_PROTOCOL": "", "GIT_TERMINAL_PROMPT": "0"},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            check=True,
        )
    except (OSError, subprocess.CalledProcessError):
        raise ValueError(GIT_ERROR) from None
    output = result.stdout.decode("utf-8", "replace")
    if len(result.stdout) > 32 * 1024**2 or (
        args[0] != "cat-file" and "\ufffd" in output
    ):
        raise ValueError(GIT_ERROR)
    return output


def check_root() -> None:
    if (
        any(
            os.getenv(k)
            for k in ("GIT_COMMON_DIR", "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE")
        )
        or Path(git("rev-parse", "--show-toplevel").rstrip()).resolve() != Path.cwd()
        or git("rev-parse", "--is-shallow-repository").strip() != "false"
    ):
        raise ValueError("Run from a complete local Git worktree root")


def resolve(ref: str) -> str:
    if not re.fullmatch(r"\w[\w./-]*", safe(ref), re.ASCII) or ".." in ref:
        raise ValueError("Expected a local ref or commit")
    return git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}").strip()


def ancestor(base: str, tip: str) -> None:
    if git("merge-base", base, tip).strip() != base:
        raise ValueError("History diverged from recorded position")


def changes(base: str, tip: str) -> list[Record]:
    rows = []
    commits = git(
        "rev-list", "--reverse", "--topo-order", "--parents", base + ".." + tip
    )
    for line in commits.splitlines():
        commit, *parents = line.split()
        raw = git(
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--no-ext-diff",
            "--no-textconv",
            "-r",
            "-M",
            "--name-status",
            "-z",
            *parents[:1],
            commit,
            "--",
        )
        fields = iter(raw.split("\0")[:-1])
        for status in fields:
            old = safe(next(fields)) if status.startswith("R") else None
            path = safe(next(fields))
            if not path.startswith(".heap/fork/"):
                row = {"commit": commit, "status": status, "path": path}
                if old:
                    row["from"] = old
                rows.append(row)
    return rows


def dirty_paths() -> list[str]:
    # Status may run clean filters even when Git is only inspecting the index.
    filters = []
    for key in git("config", "--name-only", "--list", "-z").split("\0"):
        if re.fullmatch(r"filter\..+\.(clean|process|required)", key, re.S):
            filters.extend(
                ["-c", key + ("=false" if key.endswith(".required") else "=")]
            )
    raw = git(
        *filters,
        "status",
        "--porcelain=v1",
        "--no-renames",
        "--ignore-submodules=all",
        "-uall",
        "-z",
        "--",
        ".",
        ":(exclude).heap/fork",
    )
    return [safe(p) for p in raw.split("\0") if p]


WORD = re.compile(
    r"(?:\b(?:function|class|interface|def|type|func|export const)\s+|\b(?=[a-zA-Z_]\w*\s*\())"
    r"([A-Za-z_]\w{3,47})\b",
    re.ASCII,
)
IGNORE = re.compile(
    r"token|secret|password|key|gh[pousr]_|github_pat_|"
    r"^(?:function|return|while|catch|switch|require|import|describe|expect|test)$",
    re.I,
)


def identifiers(change: Record) -> list[str]:
    commit, path = change["commit"], change["path"]
    if change["status"] in ("D", "T") or git(
        "ls-tree", commit, "--", ":(literal)" + path
    ).startswith("160000"):
        return []
    obj = commit + ":" + path
    if (
        int(git("cat-file", "-s", obj)) > 512000
        or git("cat-file", "-t", obj).strip() != "blob"
    ):
        return []
    content = git("cat-file", "blob", obj)
    if "\0" in content or "\ufffd" in content:
        return []
    return list(dict.fromkeys(w for w in WORD.findall(content) if not IGNORE.search(w)))


def tree(commit: str) -> set[str]:
    return set(git("ls-tree", "-r", "--name-only", "-z", commit).split("\0"))


def item_id(change: Record) -> str:
    return digest([change["commit"], change["path"]])


def context(
    history: list[Record], upstream: list[Record]
) -> tuple[set[str], dict[str, set[str]]]:
    missing = tree(history[0]["base"])
    links: dict[str, set[str]] = {}
    seen: set[str] = set()

    def remember(change: Record) -> None:
        if change["status"] == "D":
            missing.add(change["path"])
        if "from" in change:
            missing.add(change["from"])

    def link(change: Record, key: str) -> None:
        if key in seen:
            return
        seen.add(key)
        path = change["path"]
        ids = links.setdefault(path, set())
        if "from" in change:
            old = change["from"]
            ids.update(links.get(old, set()))
            if old in missing:
                missing.add(path)
        ids.add(key)

    for event in history:
        if event["type"] != "review":
            continue
        for change in event["localOnly"]:
            remember(change)
        for item in event["items"]:
            for change in item["shared"]:
                remember(change)
            if item["kind"] == "local-deletion":
                missing.add(item["change"]["path"])
            link(item["change"], item["id"])
    for change in upstream:
        link(change, item_id(change))
    return missing, links


def paths(change: Record) -> list[str]:
    return [change["path"], change["from"]] if "from" in change else [change["path"]]


def compare(
    local: list[Record], upstream: list[Record], head: str, missing: set[str]
) -> Record:
    live = tree(head)
    touched = {p for c in upstream for p in paths(c)}
    latest = {p: c for c in local for p in paths(c)}
    last = {c["path"]: c for c in upstream}
    index: dict[str, list[Record]] = {}
    for path, change in latest.items():
        if (
            not upstream
            or path != change["path"]
            or path not in live
            or last.keys() == {path}
        ):
            continue
        for word in identifiers(change):
            index.setdefault(word, []).append(change)

    items = []
    for change in upstream:
        path = change["path"]
        shared = []
        for p in paths(change):
            if p in latest and latest[p] not in shared:
                shared.append(latest[p])
        deleted = path not in live and any(
            p not in live
            and (
                p in missing
                or any(
                    c.get("from") == p or (c["path"] == p and c["status"] == "D")
                    for c in shared
                )
            )
            for p in paths(change)
        )
        hits: dict[str, list[str]] = {}
        if index and last[path] is change:
            for word in identifiers(change):
                for candidate in index.get(word, []):
                    if candidate in shared:
                        continue
                    common = hits.setdefault(candidate["path"], [])
                    if len(common) < 6:
                        common.append(word)
                    if len(hits) >= 12:
                        break
                if len(hits) >= 12:
                    break
        items.append(
            {
                "id": item_id(change),
                "change": change,
                "kind": "local-deletion"
                if deleted
                else "shared"
                if shared
                else "upstream-only",
                "shared": shared,
                "candidates": [
                    {
                        "local": latest[p],
                        "common": words,
                        "assessment": "Possible prior implementation or interface conflict; verify behavior, callers and tests",
                    }
                    for p, words in hits.items()
                ],
            }
        )
    return {
        "items": items,
        "localOnly": [c for c in local if touched.isdisjoint(paths(c))],
    }


def decide(
    store: Ledger,
    tips: Record,
    key: str,
    options: Record,
    prior: Record | None,
    pending: list[str],
) -> Record:
    intent(options)
    if options.get("commit"):
        options["commit"] = resolve(options["commit"])
    else:
        options.pop("commit", None)
    data = parse(DECISION, options)
    if "commit" in data:
        ancestor(data["commit"], tips["local"])
    confirm = options.get("confirm")
    phase = "outcome" if "result" in data else "approved" if confirm else "proposed"
    event = {"type": "decide", "id": key, **tips, "phase": phase, "decision": data}
    if prior is not None and prior == event:
        return prior
    if key not in pending:
        raise ValueError("Already resolved")
    if phase == "approved" and "scope" not in data:
        raise ValueError("Approval requires --scope")
    if phase == "proposed" and "scope" in data:
        raise ValueError("Scope requires --confirm")
    if phase == "outcome":
        if (
            confirm
            or not prior
            or prior["phase"] != "approved"
            or prior["upstream"] != tips["upstream"]
            or prior["decision"]["action"] != data["action"]
            or prior["decision"].get("scope") != data.get("scope")
            or "evidence" not in data
        ):
            raise ValueError(
                "Outcome requires separate prior approval, matching scope and action, and --evidence"
            )
        if data["action"] == "defer" and data["result"] != "deferred":
            raise ValueError("Deferred items must remain open")
        if (
            data["result"] == "verified"
            and data["action"] not in ("keep", "drop")
            and "commit" not in data
        ):
            raise ValueError("Verified integration requires --commit")
    return store.append(event)


def run(command: str, options: Record, key: str) -> Record:
    check_root()
    store = Ledger()
    history = store.history
    origin = history[0] if history else {}
    local = resolve("HEAD")
    if command == "init":
        base, upstream = resolve(options["base"]), resolve(options["upstream"])
        ancestor(base, local)
        ancestor(base, upstream)
        if origin:
            if (
                origin["type"] == "init"
                and origin["base"] == base
                and origin["ref"] == options["upstream"]
                and origin.get("version") == options.get("version")
            ):
                return origin
            raise ValueError("Fork origin already recorded")
        return store.append(
            {
                **options,
                "type": "init",
                "base": base,
                "baseRef": options["base"],
                "ref": options["upstream"],
                "local": local,
                "upstream": upstream,
            }
        )
    if origin.get("type") != "init":
        raise ValueError("Run heap fork init first")
    upstream = resolve(origin["ref"])
    tips = {"local": local, "upstream": upstream}
    ancestor(history[-1]["local"], local)
    ancestor(history[-1]["upstream"], upstream)
    captures = [e for e in history if e["type"] == "capture"]
    if command == "capture":
        annotation = intent(options)
        last = captures[-1]["local"] if captures else origin["base"]
        dirty = dirty_paths()
        if last == local and (
            not annotation
            or any(
                e["local"] == local and e.get("annotation") == annotation
                for e in captures
            )
        ):
            return {"local": local, "changes": [], "dirty": dirty}
        capture = {"type": "capture", **tips, "changes": changes(last, local)}
        if annotation:
            capture["annotation"] = annotation
        return {**store.append(capture), "dirty": dirty}

    sync = next((e for e in reversed(history) if e["type"] == "sync-point"), None)
    start = {k: sync[k] if sync else origin["base"] for k in tips}
    decisions = [e for e in history if e["type"] == "decide"]
    current = {e["id"]: e for e in decisions}
    report = next((e for e in reversed(history) if e["type"] == "review"), None)

    def pending(items: list[Record]) -> list[str]:
        return [
            i["id"]
            for i in items
            if i["id"] not in current
            or current[i["id"]]["decision"].get("result") not in ("verified", "stopped")
        ]

    if command == "review":
        delta = changes(start["upstream"], upstream)
        missing, links = context(history, delta)
        event = {
            "type": "review",
            **tips,
            "start": start,
            **compare(changes(start["local"], local), delta, local, missing),
            "dirty": dirty_paths(),
        }
        if event != report:
            store.append(event)
        for item in event["items"]:
            ids = links[item["change"]["path"]]
            item["priorDecisions"] = [
                d for d in decisions if d["id"] != item["id"] and d["id"] in ids
            ]
        return {
            **event,
            "origin": origin,
            "sync": sync,
            "pending": pending(event["items"]),
            "decisions": decisions,
            "annotations": [
                {"commit": e["local"], **e["annotation"]}
                for e in captures
                if "annotation" in e
            ],
            "guidance": (
                "Manually reassess prior decisions before restoring deleted features. No automatic approval. "
                "Candidates sample up to 12 latest local paths per latest upstream path. Missing intent is unknown. "
                "Check prior decisions, interfaces, callers and tests even without overlap. Records never grant permission."
            ),
        }
    if (
        command == "sync-point"
        and options.get("confirm")
        and sync
        and parse(PAIR, sync) == tips
    ):
        return sync
    if (
        not report
        or parse(PAIR, report) != tips
        or report["start"] != start
        or report["dirty"] != dirty_paths()
    ):
        raise ValueError("Missing or stale report. Run heap fork review")
    remaining = pending(report["items"])
    if command == "sync-point":
        if not options.get("confirm") or remaining:
            raise ValueError(
                "Explicit --confirm and resolution of every pending item required"
            )
        return store.append({"type": "sync-point", **tips})
    if not any(item["id"] == key for item in report["items"]):
        raise ValueError("Unknown review item")
    return decide(store, tips, key, options, current.get(key), remaining)


ANNOTATE = {"task": "dir", "category": "kind", "exit-condition": "text"}
OPTIONS = {
    "init": {"base": "ref", "upstream": "local-ref", "version": "label"},
    "capture": {"reason": "text", **ANNOTATE},
    "review": {},
    "decide": {
        "action": "choice",
        "reason": "text",
        **ANNOTATE,
        "confirm": "",
        "scope": "text",
        "result": "status",
        "commit": "ref",
        "evidence": "text",
        "alternative": "text",
    },
    "sync-point": {"confirm": ""},
}
REQUIRED = {"init": ("base", "upstream"), "decide": ("action", "reason")}


def flag(command: str, name: str) -> str:
    label = OPTIONS[command][name]
    return "--" + name + (f" <{label}>" if label else "")


def help_text(command: str) -> str:
    if not command:
        return (
            "Usage: heap fork [options] [command]\n\n"
            "Review local fork history without integrating changes\n\n"
            "Options:\n  -h, --help             display help for command\n\nCommands:\n"
            "  init [options]\n  capture [options]      Capture history and annotate HEAD only\n"
            "  review\n  decide [options] <id>\n  sync-point [options]\n"
            "  help [command]         display help for command"
        )
    descriptions = {
        "version": "Original fork version",
        "task": "Task under .heap/tasks",
        "category": "long-term, temporary or rejected",
        "exit-condition": "When a temporary change can be removed",
        "action": "merge, keep, adapt, replace, rewrite, drop or defer",
        "confirm": "Confirm reviewed tips"
        if command == "sync-point"
        else "Record explicit approval for this item",
        "scope": "Approved scope, repeat for outcome",
        "result": "verified, failed, deferred or stopped",
    }
    usage = f"Usage: heap fork {command} [options]"
    if command == "decide":
        usage += " <id>"
    if command == "capture":
        usage += "\n\nCapture history and annotate HEAD only"
    rows = [(flag(command, n), descriptions.get(n, "")) for n in OPTIONS[command]]
    rows.append(("-h, --help", "display help for command"))
    width = max(len(f) for f, _ in rows)
    return (
        usage
        + "\n\nOptions:\n"
        + "\n".join(f"  {f:<{width}}  {desc}".rstrip() for f, desc in rows)
    )


def main(argv: list[str]) -> int:
    command = argv[0] if argv else ""
    if not argv or command in ("-h", "--help", "help"):
        topic = argv[1] if command == "help" and len(argv) > 1 else ""
        print(
            help_text(topic if topic in OPTIONS else ""),
            file=sys.stdout if argv else sys.stderr,
        )
        return 0 if argv else 1
    try:
        if command not in OPTIONS:
            kind = "option" if command.startswith("-") else "command"
            raise ValueError(f"error: unknown {kind} '{command}'")
        options: Record = {}
        args = iter(argv[1:])
        positional = []
        for arg in args:
            if arg in ("-h", "--help"):
                print(help_text(command))
                return 0
            if arg == "--":
                positional.extend(args)
                break
            if not arg.startswith("-") or arg == "-":
                positional.append(arg)
                continue
            name, sep, value = arg.removeprefix("--").partition("=")
            if (
                not arg.startswith("--")
                or name not in OPTIONS[command]
                or (sep and name == "confirm")
            ):
                raise ValueError(f"error: unknown option '{arg}'")
            if name == "confirm":
                options[name] = True
                continue
            if not sep:
                try:
                    value = next(args)
                except StopIteration:
                    raise ValueError(
                        f"error: option '{flag(command, name)}' argument missing"
                    ) from None
            options["exitCondition" if name == "exit-condition" else name] = value
        for name in REQUIRED.get(command, ()):
            if name not in options:
                raise ValueError(
                    f"error: required option '{flag(command, name)}' not specified"
                )
        count = int(command == "decide")
        if len(positional) < count:
            raise ValueError("error: missing required argument 'id'")
        if len(positional) > count:
            raise ValueError(
                f"error: too many arguments for '{command}'. Expected {count} arguments but got {len(positional)}."
            )
        result = run(command, options, positional[0] if positional else "")
        print(json.dumps(result, ensure_ascii=False, indent=2))
        return 0
    except ValueError as error:
        print(str(error) if type(error) is ValueError else INVALID, file=sys.stderr)
    except (OSError, KeyError, StopIteration, RecursionError):
        print(INVALID, file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
