"""Offline approval and checkpoint ledger. No task or project code is run."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import socket
import stat
import sys
import tempfile
import time
import unicodedata
import uuid
from datetime import datetime

ACTIONS = ("plan", "implement", "verify", "commit", "archive")
INVALID = "Invalid input or unsafe state. Use short, non-secret single-line values."
SECRET = re.compile(
    r"""(?:password|passwd|token|secret|pwd|passphrase|api[_-]?key|authorization|cookie|credential|private[_ -]?key)\s*["']?\s*[:=]"""
    r"|(?:bearer|basic)\s|://[^/\s]*@|glpat-|xox[baprs]-|gh[pousr]_|github_pat_"
    r"|(?a:\bsk-[a-z0-9_-]{8,}|AKIA[A-Z0-9]{16}|-----BEGIN|eyJ[\w-]+\.)",
    re.I,
)


def check(ok, message=INVALID):
    if not ok:
        raise ValueError(message)


def now():
    return time.time_ns() // 1_000_000


def encode(data, pretty=False):
    return json.dumps(
        data,
        ensure_ascii=False,
        allow_nan=False,
        indent=2 if pretty else None,
        separators=None if pretty else (",", ":"),
    )


def digest(data):
    return hashlib.sha256(encode(data).encode()).hexdigest()


def string(value):
    check(isinstance(value, str))
    return value


def note(value):
    value = string(value).strip()
    check(value and len(value.encode("utf-16-le")) <= 1024 and not SECRET.search(value))
    check(all(unicodedata.category(c) not in ("Cc", "Cf") for c in value))
    return value


def dirname(value):
    name = note(value)
    check(
        name.lower() != "archive"
        and not name.startswith(".")
        and not name.endswith(".")
    )
    check(all(c.isalnum() or c in "_.-" for c in name))
    return name


def normalize(value):
    return dirname(re.sub(r"^(?:\./)?\.heap/tasks/", "", value).removesuffix("/"))


def timestamp(value):
    match = re.fullmatch(
        r"(\d{4}-\d\d-\d\dT\d\d:\d\d)(:\d\d)?(?:\.(\d+))?(Z|[+-]\d\d:[0-5]\d)",
        string(value),
        re.ASCII,
    )
    check(match)
    base, seconds, fraction, zone = match.groups()
    check(seconds or not fraction)
    try:
        dt = datetime.fromisoformat(
            base + (seconds or ":00") + ("+00:00" if zone == "Z" else zone)
        )
        return int(dt.timestamp()) * 1000 + int(((fraction or "") + "000")[:3])
    except (ValueError, OverflowError, OSError):
        raise ValueError(INVALID) from None


def number(value):
    check(type(value) in (int, float) and math.isfinite(value))
    return int(value) if int(value) == value else value


def count(value):
    check(type(value) is int and 0 <= value <= 2**53 - 1)
    return value


def boolean(value):
    check(type(value) is bool)
    return value


def choice(*options):
    def parse(value):
        check(value in options)
        return value

    return parse


def array(parse):
    def validate(values):
        check(isinstance(values, list))
        return [parse(value) for value in values]

    return validate


def fields(schema, *, strict=True):
    """Rebuild in the original schema order for JSON.stringify checksums."""

    def parse(value):
        check(isinstance(value, dict))
        result = {}
        for key, validate in schema.items():
            name = key.rstrip("?")
            if name in value:
                result[name] = validate(value[name])
            else:
                check(key.endswith("?"))
        check(not strict or len(result) == len(value))
        return result

    return parse


action = choice(*ACTIONS)
done = fields(dict(action=action, evidence=note, time=number, **{"testing?": string}))
claim = fields(dict(action=action, time=number, baseline=number))
item = fields(
    {
        "dir": dirname,
        "id": note,
        "identity": string,
        "dependencies": array(dirname),
        "done": array(done),
        "claim?": claim,
        "blocked?": note,
        "failures": count,
    }
)
event = fields({"operation": note, "time": number, "dir?": dirname, "evidence?": note})
batch = fields(
    {
        "version": count,
        "batch": string,
        "root": note,
        "host": note,
        "privateMode": boolean,
        "environment?": note,
        "scope": note,
        "source": note,
        "expires?": number,
        "retries": count,
        "allow": array(action),
        "tasks": array(item),
        "revoked?": note,
        "event": event,
    }
)


def validate(value):
    state = batch(value)
    check(
        state["version"] == 1
        and state["allow"]
        and state["tasks"]
        and state["retries"] <= 10
    )
    check(
        re.fullmatch(
            r"(?:[a-f0-9]{8}-[a-f0-9]{4}-[1-8][a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}|0{8}-0{4}-0{4}-0{4}-0{12}|f{8}-f{4}-f{4}-f{4}-f{12})",
            state["batch"],
            re.I,
        )
    )
    return state


def info(path):
    try:
        return path.lstat()
    except FileNotFoundError:
        return None


def directory(path):
    meta = info(path)
    check(
        meta and stat.S_ISDIR(meta.st_mode) and not getattr(meta, "st_reparse_tag", 0),
        "Missing or unsafe directory",
    )
    return f"{meta.st_dev}-{meta.st_ino}"


def read(path):
    meta = info(path)
    check(
        meta and stat.S_ISREG(meta.st_mode) and meta.st_nlink == 1,
        "Missing or unsafe file",
    )
    fd = os.open(
        path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    )
    with os.fdopen(fd, "rb") as stream:
        actual = os.fstat(fd)
        check(
            os.path.samestat(meta, actual) and actual.st_nlink == 1,
            "Missing or unsafe file",
        )
        return stream.read().decode("utf8")


def record(path):
    raw = read(path)
    try:
        return json.loads(raw, parse_constant=lambda _: check(False))
    except (ValueError, RecursionError):
        raise ValueError("Invalid JSON record") from None


class Store:
    def __init__(self, create):
        self.root = Path.cwd()
        self.legacy = self.root / ".trellis"
        check(
            not info(self.legacy),
            "Legacy or dual project. Explicit migration required.",
        )
        self.heap = self.root / ".heap"
        runtime = self.heap / ".runtime"
        self.folder = runtime / "unattended"
        self.parents = {}
        for path in (self.heap, runtime, self.folder):
            if create and path != self.heap and not info(path):
                try:
                    path.mkdir(mode=0o700)
                except FileExistsError:
                    pass
            self.parents[path] = directory(path)
        files = sorted(
            p.name for p in self.folder.iterdir() if p.name.endswith(".json")
        )
        check(
            all(name == f"{i:012}.json" for i, name in enumerate(files, 1)),
            "Missing or unexpected checkpoint",
        )
        self.target = self.folder / f"{len(files) + 1:012}.json"
        self.current = None
        if files:
            last = fields(dict(state=validate, checksum=string))(
                record(self.folder / files[-1])
            )
            check(digest(last["state"]) == last["checksum"], "Damaged checkpoint")
            self.current = last["state"]

    def unchanged(self):
        check(
            all(directory(p) == identity for p, identity in self.parents.items())
            and not info(self.legacy),
            "Project changed",
        )

    def save(self, value):
        state = validate(value)
        data = (encode(dict(state=state, checksum=digest(state))) + "\n").encode()
        self.unchanged()
        # A generation is the lock. A stale writer cannot replace a winner.
        with tempfile.TemporaryDirectory(dir=self.folder) as staging:
            temp = Path(staging) / "checkpoint"
            with temp.open("xb") as out:
                out.write(data)
            self.unchanged()
            try:
                os.link(temp, self.target)
            except FileExistsError:
                raise ValueError(
                    "Checkpoint already exists. Inspect next and reconcile claims."
                ) from None
            try:
                temp.unlink()
            except OSError:
                raise ValueError(
                    f"Checkpoint published. Check temporary link at {temp}"
                ) from None


def inspect(heap, name, archived=False):
    tasks = heap / "tasks"
    directory(tasks)
    folder = tasks / name
    if archived:
        check(not info(folder), "Task still active")
        archive = tasks / "archive"
        directory(archive)
        matches = []
        for month in archive.iterdir():
            if re.fullmatch(r"[0-9]{4}-[0-9]{2}", month.name):
                directory(month)
                if info(month / name):
                    matches.append(month / name)
        check(len(matches) == 1, "Expected one matching archive")
        folder = matches[0]
    identity = directory(folder)
    task_id = fields(dict(id=note), strict=False)(record(folder / "task.json"))["id"]
    check(
        task_id in (name, re.sub(r"^[0-9]{2}-[0-9]{2}-", "", name)),
        "Task identity mismatch",
    )
    return task_id, identity, folder


def locate(heap, task, archived=False):
    task_id, identity, folder = inspect(heap, task["dir"], archived)
    check(task_id == task["id"] and identity == task["identity"], "Task replaced")
    return folder


def nonempty(value):
    text = string(value).strip()
    check(text)
    return text


policy = choice("normal", "focused", "skip")
entry = fields(
    dict(
        task=dirname,
        time=string,
        policy=policy,
        reason=nonempty,
        revision=nonempty,
        source=choice("task", "project", "default"),
        result=choice("passed", "failed", "skipped"),
    ),
    strict=False,
)
testing = fields({"override?": policy, "history": array(entry)}, strict=False)


def tests(heap, folder):
    file = folder / "testing.json"
    data = testing(record(file)) if info(file) else {"history": []}
    for row in data["history"]:
        timestamp(row["time"])
    config = heap / "config.yaml"
    lines = (
        [
            line
            for line in read(config).split("\n")
            if re.match(r"^\s*testing_policy\s*:", line)
        ]
        if info(config)
        else []
    )
    check(len(lines) <= 1, "Conflicting testing policy")
    project = "normal"
    if lines:
        raw = lines[0].split(":")[1].split("#")[0].strip()
        project = policy(re.sub(r"""^(['"])(.*)\1$""", r"\2", raw))
    return (
        data["history"],
        data.get("override", project),
        "task" if "override" in data else "project" if lines else "default",
    )


def verified(heap, task, folder):
    history, mode, source = tests(heap, folder)
    last = history[-1] if history else None
    check(
        last
        and last["task"] == task["dir"]
        and last["policy"] == mode
        and last["source"] == source
        and last["result"] == ("skipped" if mode == "skip" else "passed")
        and timestamp(last["time"]) <= now(),
        "Need matching task.py testing evidence. Only explicit skip policy permits skipped.",
    )
    active = task.get("claim")
    if active and active["action"] == "verify":
        check(
            len(history) > active["baseline"]
            and timestamp(last["time"]) >= active["time"],
            "Record fresh testing results after begin",
        )
    return mode + ":" + last["result"] + ":" + digest(history)


def init(store, o):
    names = list(map(normalize, o.task))
    tasks = []
    for name in names:
        task_id, identity, _ = inspect(store.heap, name)
        tasks.append(
            dict(
                dir=name,
                id=task_id,
                identity=identity,
                dependencies=[],
                done=[],
                failures=0,
            )
        )
    check(len({t["identity"] for t in tasks}) == len(tasks), "Duplicate task")
    by_name = {t["dir"]: t for t in tasks}
    for edge in o.depends:
        parts = list(map(normalize, edge.split(":")))
        check(
            len(parts) == 2 and all(p in by_name for p in parts),
            "Expected --depends task:prerequisite within batch",
        )
        by_name[parts[0]]["dependencies"].append(parts[1])
    remaining = set(names)
    while remaining:
        ready = {
            n for n in remaining if remaining.isdisjoint(by_name[n]["dependencies"])
        }
        check(ready, "Dependency cycle")
        remaining -= ready
    requested = [a.strip() for a in o.allow.split(",")]
    allow = [a for a in ACTIONS if a in requested]
    check(len(allow) == len(requested), "Unknown or duplicate action")
    optional = {}
    if o.environment is not None:
        optional["environment"] = o.environment
    if o.expires is not None:
        optional["expires"] = timestamp(o.expires)
        check(optional["expires"] > now(), "Approval expired")
    check(re.fullmatch("[0-9]|10", o.retries), "Expected 0-10 retries")
    return dict(
        version=1,
        batch=str(uuid.uuid4()),
        host=socket.gethostname(),
        privateMode=bool(info(store.heap / ".private")),
        root=str(store.root),
        scope=note(o.scope),
        source=note(o.source),
        **optional,
        retries=int(o.retries),
        allow=allow,
        tasks=tasks,
        event=dict(operation="init", time=now()),
    )


def complete(b):
    return all(len(t["done"]) == len(b["allow"]) for t in b["tasks"])


def constraint(store, b):
    if b.get("revoked"):
        return "Revoked"
    if b["privateMode"] != bool(info(store.heap / ".private")):
        return "Private mode changed"
    if str(store.root) != b["root"] or socket.gethostname() != b["host"]:
        return "Host or project changed"
    if "expires" in b and now() >= b["expires"]:
        return "Approval expired"
    if complete(b):
        return "Complete"


def expected(b, t):
    index = len(t["done"])
    return b["allow"][index] if index < len(b["allow"]) else None


def proof(t):
    return next((d for d in t["done"] if d["action"] == "verify"), None)


def gate(heap, b, t):
    step = expected(b, t)
    if not step:
        return None
    if t["failures"] > b["retries"]:
        return "Retries exhausted. New approval required: " + t.get(
            "blocked", "undefined"
        )
    if t.get("blocked"):
        return t["blocked"]
    if any(
        not any(
            x["dir"] == dep and len(x["done"]) == len(b["allow"]) for x in b["tasks"]
        )
        for dep in t["dependencies"]
    ):
        return "Waiting for prerequisites"
    try:
        if t.get("claim", {}).get("action") == "archive":
            return "Check archive destination and finish confirmed move. Never repeat blindly"
        folder = locate(heap, t)
        if "claim" in t:
            return "Reconcile in-flight effects before finish or fail"
        if step == "verify":
            tests(heap, folder)
        if step in ("commit", "archive"):
            prior = proof(t)
            if not prior:
                return "Verify not authorized. Renew scope before commit/archive"
            if prior.get("testing") != verified(heap, t, folder):
                return "Testing changed. Reverify under fresh approval"
    except (ValueError, OSError, OverflowError):
        return "Missing, archived or changed task or testing evidence. Reconcile before continuing"


def busy(heap, t):
    if "claim" not in t or "blocked" in t:
        return False
    try:
        locate(heap, t)
        return True
    except (ValueError, OSError, OverflowError):
        return False


def report(store, b):
    stop = constraint(store, b)
    blocked = [
        dict(dir=t["dir"], reason=reason)
        for t in b["tasks"]
        if (reason := gate(store.heap, b, t))
    ]
    excluded = {x["dir"] for x in blocked}
    recommendation = None
    if not stop:
        if any(busy(store.heap, t) for t in b["tasks"]):
            stop = "Reconcile active claim"
        else:
            for t in b["tasks"]:
                if expected(b, t) and t["dir"] not in excluded:
                    recommendation = dict(dir=t["dir"], action=expected(b, t))
                    break
            else:
                stop = "No eligible tasks"
    result = dict(state=b, private=bool(info(store.heap / ".private")), blocked=blocked)
    if stop:
        result["stop"] = stop
    result["next"] = recommendation
    result["instructions"] = (
        "Context only. Check source, environment, scope, host permission, HANDOFF.md, ownership and actual effects. "
        "Check independence even without declared dependencies. Block conflicts and stop other work before isolating a claim. "
        "Always use --no-commit for archive and journal. Never stage private/runtime files. Skipped is not passed."
    )
    return result


def advance(store, b, o, change):
    stop = constraint(store, b)
    check(not stop, stop)
    name = normalize(o.dir)
    change["dir"] = name
    t = next((x for x in b["tasks"] if x["dir"] == name), None)
    check(t, "Outside approved tasks")
    step = expected(b, t)
    check(step, "Task complete")
    check(getattr(o, "action", step) == step, "Unauthorized or out of sequence")
    heap = store.heap
    if o.operation == "begin":
        candidate = report(store, b)["next"]
        check(
            candidate and candidate["dir"] == name,
            "Not eligible. Inspect next and reconcile claims.",
        )
        folder = locate(heap, t)
        baseline = len(tests(heap, folder)[0]) if step == "verify" else 0
        t["claim"] = dict(action=step, time=change["time"], baseline=baseline)
    elif o.operation == "block":
        check("blocked" not in t, "Already blocked")
        t["blocked"] = note(o.reason)
    elif o.operation == "resume":
        check(
            "claim" not in t
            or not any(
                x is not t and "claim" in x and "blocked" not in x for x in b["tasks"]
            ),
            "Another step active",
        )
        check(
            "blocked" in t and t["failures"] <= b["retries"],
            "Not blocked or retries exhausted",
        )
        note(o.evidence)
        del t["blocked"]
    elif o.operation == "fail":
        check("claim" in t, "No matching claim")
        note(o.evidence)
        locate(heap, t)
        t["failures"] += 1
        t["blocked"] = note(o.reason)
        del t["claim"]
    elif o.operation == "finish":
        check("claim" in t, "No matching claim")
        folder = locate(heap, t, step == "archive")
        extra = {}
        if step == "verify":
            extra["testing"] = verified(heap, t, folder)
        if step in ("commit", "archive"):
            check(
                verified(heap, t, folder) == (proof(t) or {}).get("testing"),
                "Testing evidence changed",
            )
        t["done"].append(
            dict(action=step, time=change["time"], evidence=note(o.evidence), **extra)
        )
        del t["claim"]
        t.pop("blocked", None)
        t["failures"] = 0


def run(o):
    store = Store(o.operation == "init")
    b = store.current
    if o.operation == "init":
        check(
            not b or complete(b) or b.get("revoked"),
            "Active batch exists. Reconcile or revoke first",
        )
        b = init(store, o)
        if store.current and any("claim" in t for t in store.current["tasks"]):
            check(o.evidence, "Reconcile revoked claims first. Provide --evidence")
    else:
        check(b, "No batch")
        if o.operation == "next":
            return report(store, b)
        check(not b.get("revoked") and not complete(b), "Batch closed")
        b["event"] = dict(operation=o.operation, time=now())
        if o.operation == "revoke":
            b["revoked"] = note(o.reason)
        else:
            advance(store, b, o, b["event"])
    if getattr(o, "evidence", None) is not None:
        b["event"]["evidence"] = o.evidence
    store.save(b)
    return report(store, b)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise ValueError("error: " + message)


def arguments(argv):
    parser = Parser(
        prog="heap unattended",
        allow_abbrev=False,
        description="Inspect and checkpoint an approved local batch. Never executes actions. Use only non-secret references.",
    )
    parser.add_argument(
        "--brief",
        action="store_true",
        help="Show JSON summary without the full task list",
    )
    commands = parser.add_subparsers(dest="operation", required=True)
    descriptions = {
        "init": "Start one approved batch in this project on this host",
        "next": "Read only. Check blockers and reconcile claims before acting",
        "begin": "Claim the recommended step exclusively",
        "finish": "Confirm checked effects. Verify requires a fresh task.py testing record. Archive requires the moved task.",
        "fail": "Charge one confirmed failure and pause. Never retry uncertain effects.",
        "block": "Isolate a stopped task without spending retries. Retain any claim for reconciliation.",
        "resume": "Clear resolved blocker without resetting retries or repeating claimed work",
        "revoke": "Close batch. Check outstanding effects before new approval.",
    }
    for op, description in descriptions.items():
        cmd = commands.add_parser(
            op, allow_abbrev=False, help=description, description=description
        )
        cmd.add_argument("--brief", action="store_true", default=argparse.SUPPRESS)
        if op == "init":
            cmd.add_argument(
                "--task",
                action="append",
                required=True,
                help="exact task directory, repeat in priority order",
            )
            cmd.add_argument(
                "--allow",
                required=True,
                help="comma-separated subset of plan,implement,verify,commit,archive. Commit/archive require verify",
            )
            cmd.add_argument(
                "--source", required=True, help="original approval reference"
            )
            cmd.add_argument(
                "--scope",
                required=True,
                help="boundaries, exclusions, stop conditions and specs",
            )
            cmd.add_argument(
                "--evidence",
                help="required after revoking outstanding claims. Confirm reconciled effects and exclude completed actions",
            )
            cmd.add_argument(
                "--environment", help="target alias and conventions for agent to check"
            )
            cmd.add_argument(
                "--depends", action="append", default=[], metavar="TASK:PREREQUISITE"
            )
            cmd.add_argument("--expires", help="ISO 8601 with timezone")
            cmd.add_argument("--retries", default="1", help="per step, 0-10")
        if op in ("begin", "finish", "fail", "block", "resume"):
            cmd.add_argument("dir")
        if op in ("begin", "finish", "fail"):
            cmd.add_argument("action")
        if op in ("fail", "block", "revoke"):
            cmd.add_argument("--reason", required=True)
        if op in ("finish", "fail", "resume"):
            cmd.add_argument("--evidence", required=True)
    if argv[:1] == ["help"]:
        argv = argv[1:] + ["--help"]
    if not argv:
        parser.print_help(sys.stderr)
        raise SystemExit(1)
    return parser.parse_args(argv)


def main(argv: list[str]) -> int:
    try:
        o = arguments(argv)
        result = run(o)
        if o.brief:
            state = result["state"]
            state["claims"] = [
                dict(dir=t["dir"], claim=t["claim"])
                for t in state.pop("tasks")
                if "claim" in t
            ]
        print(encode(result, pretty=not o.brief))
        return 0
    except SystemExit as exc:
        return int(exc.code or 0)
    except (UnicodeError, OverflowError, RecursionError):
        print(INVALID, file=sys.stderr)
    except OSError as exc:
        print(exc.strerror or "Checkpoint failed", file=sys.stderr)
    except ValueError as exc:
        print(exc, file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
