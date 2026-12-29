"""heap blueprint draft|export|import|status|done. Read local data only."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys
import unicodedata
from uuid import uuid4

LIMIT = 1024 * 1024
INVALID = "Invalid input or unsafe state. Use short, non-secret single-line values."
REVIEW = "Sequential dependencies are suggestions. Review dependsOn before export."
IO_ERROR = "Blueprint file operation failed. Check paths and permissions."


class Invalid(Exception):
    pass


def check(ok: object, message: str = INVALID) -> None:
    if not ok:
        raise Invalid(message)


def info(path: Path) -> os.stat_result | None:
    try:
        return path.lstat()
    except FileNotFoundError:
        return None


def directory(path: Path) -> str:
    entry = info(path)
    if (
        not entry
        or not stat.S_ISDIR(entry.st_mode)
        or getattr(entry, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
    ):
        raise Invalid("Missing or unsafe directory")
    return f"{entry.st_dev}-{entry.st_ino}"


def home() -> Path:
    root = Path.cwd()
    check(
        not info(root / ".trellis"),
        "Legacy or dual project. Explicit migration required",
    )
    directory(root / ".heap")
    return root / ".heap"


def controls(text: str) -> bool:
    return any(unicodedata.category(c) in ("Cc", "Cf") for c in text)


def local(name: str, output: bool = False) -> Path:
    check(
        ".." not in re.split(r"[\\/]", name) and not controls(name), "Unsafe file path"
    )
    path = Path(os.path.abspath(name))
    for parent in reversed(path.parents):
        directory(parent)
    if output:
        check(
            all(
                not p.startswith(".") and not p.endswith((" ", ".")) for p in path.parts
            )
            and ":" not in path.name
            and not re.fullmatch(
                r"(package|tsconfig|composer|deno|jsconfig|manifest|package-lock)\.json",
                path.name,
                re.I,
            )
            and re.search(r"\.(json|draft|blueprint|heap)$", path.name, re.I),
            "Use a new local JSON data file outside hidden directories",
        )
    return path


def load(path: Path) -> str:
    entry = info(path)
    check(not entry or entry.st_size <= LIMIT, "Blueprint input too large")
    check(
        entry and stat.S_ISREG(entry.st_mode) and entry.st_nlink == 1,
        "Missing or unsafe file",
    )
    with path.open("rb") as stream:
        current = os.fstat(stream.fileno())
        check(
            os.path.samestat(entry, current) and current.st_nlink == 1,
            "Missing or unsafe file",
        )
        data = stream.read(LIMIT + 1)
    check(len(data) <= LIMIT, "Blueprint input too large")
    return data.decode("utf8", "replace")


def reject_constant(_: str) -> None:
    raise Invalid("Invalid blueprint JSON")


def decode(raw: str) -> object:
    try:
        return json.loads(raw, parse_constant=reject_constant)
    except (ValueError, RecursionError):
        raise Invalid("Invalid blueprint JSON") from None


def document(path: Path) -> dict:
    data = decode(load(path))
    check(
        isinstance(data, dict)
        and data.get("version") == 1
        and data["version"] is not True,
        "Unsupported blueprint version. Expected 1",
    )
    return data


def encode(value: object, pretty: bool = False) -> str:
    # Match JSON.stringify, including lone UTF-16 surrogates in JSON strings.
    raw = (
        json.dumps(value, ensure_ascii=False, indent=2)
        if pretty
        else json.dumps(value, ensure_ascii=False, separators=(",", ":"))
    )
    return raw.encode("utf8", "backslashreplace").decode("utf8")


def digest(value: object) -> str:
    return hashlib.sha256(encode(value).encode()).hexdigest()


def publish(path: Path, value: dict) -> None:
    data = (encode(value, True) + "\n").encode()
    check(len(data) <= LIMIT, "Blueprint output too large")
    check(not info(path), "Output already exists")
    temp = path.with_name("." + str(uuid4()))
    fd = os.open(
        temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0), 0o600
    )
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
        os.link(temp, path)
    finally:
        temp.unlink()


SECRET = re.compile(
    r"""(?:password|passwd|token|secret|pwd|passphrase|api[_-]?key|authorization|cookie|credential|private[_ -]?key)\s*["']?\s*[:=]|(?:bearer|basic)\s|://[^/\s]*@|glpat-|xox[baprs]-|gh[pousr]_|github_pat_|\bsk-[a-z0-9_-]{8,}|AKIA[A-Z0-9]{16}|-----BEGIN|eyJ[\w-]+\.""",
    re.I | re.ASCII,
)
UNSAFE = re.compile(
    r"[\\/@$\x60<>{}|;&=~]|\.\.(?:\s|$)|\b(?:password|passwd|token|secret|credential|authorization|cookie|bearer|api[ _-]?key|private[ _-]?key|ssh-rsa|sudo|bash|powershell|eval|javascript|file:|https?:)\b"
    r"|\b[A-Za-z0-9_-]{32,}\b|\.(?:heap|trellis|env|ssh|git)\b|\b(?:gh[pousr]_|github_pat_|sk-|glpat-|xox[baprs]-|AKIA|ASIA|npm_|pypi-)[\w-]+|\b(?:curl|wget|chmod|cmd\.exe|sh -c|node -e|python -c)\b",
    re.I | re.ASCII,
)
SPACE = "\t\n\v\f\r \xa0\u1680\u2028\u2029\u202f\u205f\u3000\ufeff" + "".join(
    map(chr, range(8192, 8203))
)


def note(value: str) -> str:
    check(isinstance(value, str))
    text = value.strip(SPACE)
    check(
        text
        and len(text.encode("utf-16-le", "surrogatepass")) <= 1024
        and not controls(text)
        and not SECRET.search(
            re.sub("[" + SPACE + "]", " ", text).replace("ſ", "s").replace("K", "K")
        )
    )
    return text


def prose(value: str) -> str:
    text = note(value)
    check(not UNSAFE.search(unicodedata.normalize("NFKC", text)))
    return text


def proof(value: str) -> str:
    text = note(value)
    check(
        len(text.encode("utf-16-le", "surrogatepass")) >= 6
        and not re.fullmatch(
            r"unknown|pending|todo|none|n/a|skipped|failed|rejected|cancelled|canceled|unverified|not delivered|not verified|未验证|未知|未交付|已取消",
            text,
            re.I,
        )
    )
    return text


def identifier(value: str) -> str:
    check(
        isinstance(value, str)
        and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}", value)
    )
    return prose(value)


def task_name(value: str) -> str:
    text = note(value)
    check(
        text.lower() != "archive"
        and not text.startswith(".")
        and not text.endswith(".")
        and all(c.isalnum() or c in "_-." for c in text)
    )
    return text


def fields(data: dict, required: str, optional: str = "") -> None:
    keys = set(required.split())
    check(
        isinstance(data, dict) and keys <= data.keys() <= keys.union(optional.split())
    )


def array(value: list, minimum: int = 1, maximum: int = 100) -> list:
    check(isinstance(value, list) and minimum <= len(value) <= maximum)
    return value


def content(data: dict) -> dict:
    # Schema order is part of the v1 generation hash, even after manual edits.
    fields(data, "workflow architecture milestones")
    workflow = [prose(s) for s in array(data["workflow"])]
    architecture = []
    for item in array(data["architecture"], 1, 64):
        fields(item, "choice rationale", "alternative")
        architecture.append(
            {
                k: prose(item[k])
                for k in ("choice", "rationale", "alternative")
                if k in item
            }
        )
    milestones = []
    for item in array(data["milestones"]):
        fields(item, "id goal dependsOn acceptance")
        milestones.append(
            dict(
                id=identifier(item["id"]),
                goal=prose(item["goal"]),
                dependsOn=[identifier(k) for k in array(item["dependsOn"], 0)],
                acceptance=[prose(s) for s in array(item["acceptance"])],
            )
        )
    return dict(workflow=workflow, architecture=architecture, milestones=milestones)


def validate(plan: dict) -> None:
    items = {m["id"]: m["dependsOn"] for m in plan["milestones"]}
    check(len(items) == len(plan["milestones"]), "Duplicate milestone")
    visiting = set()
    visited = set()

    def visit(key: str) -> None:
        if key in visited:
            return
        check(key in items, "Missing dependency")
        check(key not in visiting, "Dependency cycle")
        deps = items[key]
        check(len(deps) == len(set(deps)), "Duplicate dependency")
        visiting.add(key)
        for dep in deps:
            visit(dep)
        visiting.remove(key)
        visited.add(key)

    for key in items:
        visit(key)


def metadata(raw: str) -> dict:
    data = decode(raw)
    check(
        isinstance(data, dict)
        and data.get("status") == "completed"
        and isinstance(data.get("title", ""), str)
        and isinstance(data.get("meta", {}), dict)
    )
    for group in (data, data.get("meta", {})):
        for key, value in group.items():
            key = key.lower()
            if re.fullmatch(
                "rejected|cancelled|canceled|failed|deferred|unverified", key
            ):
                check(
                    not value and not isinstance(value, (list, dict)), "Excluded task"
                )
            if re.fullmatch(
                "outcome|result|delivery|verification|resolution|disposition|verified|delivered|accepted|category|(?:delivery|verification|review)_?status",
                key,
            ):
                check(
                    value is True
                    or (key == "outcome" and value == "implemented")
                    or (
                        isinstance(value, str)
                        and re.fullmatch(
                            "verified|passed|delivered|accepted|completed|success|long-term|temporary|unknown",
                            value,
                            re.I,
                        )
                    ),
                    "Unverified or excluded outcome",
                )
    return data


def skip_reason(raw: str, task: str) -> str:
    data = decode(raw)
    check(
        isinstance(data, dict)
        and data.get("override", "skip") in ("normal", "focused", "skip")
    )
    history = data.get("history")
    check(isinstance(history, list) and history)
    for entry in history:
        check(
            isinstance(entry, dict)
            and entry.get("task") == task
            and entry.get("result") in ("passed", "failed", "skipped")
            and all(
                isinstance(entry.get(k, ""), str)
                for k in ("policy", "source", "reason")
            )
        )
    last = history[-1]
    if last["result"] == "skipped":
        check(
            last.get("policy") == "skip"
            and data.get("override", "skip") == "skip"
            and last.get("source", "task") in ("task", "project")
            and not any(e["result"] == "failed" for e in history),
            "Need explicit skip policy without unresolved failures",
        )
        return proof(last.get("reason", ""))
    check(last["result"] == "passed", "No matching passing test result")
    return ""


def source(root: Path, name: str) -> tuple[dict, str, list[str], bool, str]:
    check(
        not re.search(r"[\\/]", name),
        "Use the archived task short name, e.g. --task 12-24-last-time, without a path",
    )
    check(task_name(name) == name, "Expected exact task directory")
    archive = root / "tasks" / "archive"
    directory(archive.parent)
    directory(archive)
    matches = []
    for month in sorted(archive.iterdir()):
        if re.fullmatch(r"[0-9]{4}-[0-9]{2}", month.name):
            directory(month)
            if name in os.listdir(month):
                matches.append(month / name)
    check(len(matches) == 1, "Expected exactly one archived task")
    folder = matches[0]
    directory(folder)
    raw = load(folder / "task.json")
    data = metadata(raw)
    testing = reason = ""
    if info(folder / "testing.json"):
        testing = load(folder / "testing.json")
        reason = skip_reason(testing, name)
    docs = [
        load(folder / f) if info(folder / f) else ""
        for f in ("prd.md", "design.md", "implement.md")
    ]
    private = bool(info(root / ".private"))
    fingerprint = digest([str(folder), private, raw, testing, docs])
    return data, fingerprint, docs, private, reason


def candidate(value: str) -> str:
    try:
        return prose(value)
    except Invalid:
        return ""


def seed(plan: dict, root: Path, name: str) -> dict:
    data, fingerprint, docs, private, _ = source(root, name)
    goal_keys = ("milestones", "里程碑", "goal", "目标")
    count = 0
    sections = {}
    for doc in docs:
        section = ""
        fenced = False
        for line in re.split(r"\r?\n", doc):
            if re.match(r"^\s*(?:\x60{3}|~~~)", line):
                fenced = not fenced
                continue
            if fenced:
                continue
            if line.startswith("#"):
                heading = line.lstrip("#").strip(SPACE).lower()
                section = (
                    ""
                    if private and not heading.startswith(("blueprint ", "蓝图"))
                    else re.sub(r"^(blueprint |蓝图\s*)", "", heading)
                )
                continue
            match = re.fullmatch(
                r"\s*(?:[-*]|[0-9]+\.)\s+(?:\[[xX]\]\s+)?([^\r\n\u2028\u2029]+)", line
            )
            if (
                not section
                or not match
                or re.search(
                    r"^\[ \]|rejected|cancelled|deferred|未通过|取消|拒绝",
                    match[1],
                    re.I,
                )
            ):
                continue
            if section in goal_keys:
                count += 1
            text = candidate(match[1])
            if text and len(sections.setdefault(section, [])) < 12:
                sections[section].append(text)

    def values(*keys: str) -> list[str]:
        return [s for k in keys for s in sections.get(k, [])][:12]

    goals = values(*goal_keys) or ["" if private else candidate(data.get("title", ""))]
    plan["workflow"].extend(values("workflow", "steps", "工作流", "实施步骤") or goals)
    choices = values("architecture", "architecture decisions", "架构", "架构选择")
    reasons = values("rationale", "tradeoffs", "理由", "设计理由")
    for i in range(max(1, len(choices), len(reasons))):
        plan["architecture"].append(
            dict(
                choice=choices[i] if i < len(choices) else "",
                rationale=reasons[i] if i < len(reasons) else "",
            )
        )
    assigned = [[] for _ in goals]
    pending = {}
    for criterion in values("acceptance", "acceptance criteria", "验收", "验收条件"):
        tag = re.fullmatch(r"\[([^\]]+)\]\s+(.+)", criterion)
        if tag and goals.count(tag[1]) == 1:
            assigned[goals.index(tag[1])].append(tag[2])
        elif not criterion.startswith("[") and count <= 1:
            assigned[0].append(criterion)
        else:
            pending[criterion] = None
    items = plan["milestones"]
    for goal, criteria in zip(goals, assigned):
        items.append(
            dict(
                id=f"m{len(items) + 1}",
                goal=goal,
                dependsOn=[items[-1]["id"]] if items else [],
                acceptance=criteria,
            )
        )
    return dict(
        task=name,
        fingerprint=fingerprint,
        evidence="",
        unassignedAcceptance=list(pending),
    )


def draft(names: list[str], out: str) -> None:
    root = home()
    check(
        0 < len(names) <= 100 and len(set(names)) == len(names), "Select distinct tasks"
    )
    plan = dict(workflow=[], architecture=[], milestones=[])
    sources = [seed(plan, root, n) for n in names]
    check(
        len(plan["workflow"]) <= 100
        and len(plan["architecture"]) <= 64
        and len(plan["milestones"]) <= 100,
        "Too many candidates. Select fewer tasks",
    )
    publish(
        local(out, True),
        dict(
            kind="heap-draft",
            version=1,
            sources=sources,
            dependencyReview=REVIEW,
            plan=plan,
        ),
    )


def export_plan(path: str, out: str) -> None:
    root = home()
    data = document(local(path))
    if isinstance(data.get("sources"), list):
        check(
            all(
                not isinstance(s, dict) or s.get("unassignedAcceptance", []) == []
                for s in data["sources"]
            ),
            "Review sources[].unassignedAcceptance. Move each criterion to its milestone acceptance and clear the list before export.",
        )
    try:
        fields(data, "kind version sources plan", "dependencyReview")
        check(
            data["kind"] == "heap-draft"
            and data.get("dependencyReview", REVIEW) == REVIEW
        )
        sources = array(data["sources"])
        for s in sources:
            fields(s, "task fingerprint evidence", "unassignedAcceptance")
            s["task"] = task_name(s["task"])
            check(isinstance(s["fingerprint"], str))
            s["evidence"] = proof(s["evidence"])
        plan = content(data["plan"])
    except Invalid:
        raise Invalid(
            "Fill each source evidence with reviewed delivery proof and complete safe plan fields including acceptance for every milestone"
        ) from None
    check(len({s["task"] for s in sources}) == len(sources), "Duplicate source")
    for s in sources:
        _, fingerprint, _, _, reason = source(root, s["task"])
        check(fingerprint == s["fingerprint"], "Source changed. Draft again")
        if reason:
            check(
                unicodedata.normalize("NFKC", reason).lower()
                != unicodedata.normalize("NFKC", s["evidence"]).lower(),
                "Provide independent delivery evidence, not the skip reason",
            )
    validate(plan)
    publish(local(out, True), dict(kind="heap-blueprint", version=1, plan=plan))


def destination(name: str, create: bool = False) -> Path:
    base = home() / "blueprints"
    check(identifier(name) == name, "Expected exact plan name")
    check(not re.fullmatch(r"con|prn|aux|nul|com\d|lpt\d", name, re.I), "Reserved name")
    if create and not info(base):
        base.mkdir(0o700)
    directory(base)
    return base / name


def read_plan(path: Path, kind: str) -> dict:
    data = document(path)
    fields(data, "kind version plan")
    check(data["kind"] == kind)
    plan = content(data["plan"])
    validate(plan)
    return plan


def import_plan(path: str, name: str) -> None:
    plan = read_plan(local(path), "heap-blueprint")
    target = destination(name, True)
    check(not info(target), "Plan already exists")
    target.mkdir(0o700)
    try:
        publish(target / "plan.json", dict(kind="heap-plan", version=1, plan=plan))
    except BaseException:
        target.rmdir()
        raise


def status(name: str, key: str | None = None, evidence: str = "") -> dict:
    folder = destination(name)
    identity = directory(folder)
    plan = read_plan(folder / "plan.json", "heap-plan")
    generation = digest([identity, plan])
    done = {}
    items = plan["milestones"]

    def ready() -> list:
        return [
            m
            for m in items
            if m["id"] not in done and all(d in done for d in m["dependsOn"])
        ]

    count = sum(
        bool(re.fullmatch(r"progress-[0-9]+\.json", f)) for f in os.listdir(folder)
    )
    for i in range(1, count + 1):
        event = document(folder / f"progress-{i}.json")
        fields(event, "version hash id evidence")
        check(isinstance(event["hash"], str))
        identifier(event["id"])
        proof(event["evidence"])
        if event["hash"] != generation:
            done.clear()
            continue
        check(any(m["id"] == event["id"] for m in ready()), "Invalid completion order")
        done[event["id"]] = None
    if key is not None:
        check(
            any(m["id"] == key for m in ready()),
            "Unknown, completed or blocked milestone",
        )
        event = dict(version=1, hash=generation, id=key, evidence=proof(evidence))
        check(directory(folder) == identity, "Project changed")
        publish(folder / f"progress-{count + 1}.json", event)
        done[key] = None
    return dict(completed=len(done), total=len(items), done=list(done), next=ready())


HELP = {
    "group": """Usage: heap blueprint [options] [command]

Reuse reviewed local plans as data only

Options:
  -h, --help                  display help for command

Commands:
  draft [options]             Create a private draft. Review ordering, fill
                              blanks and add delivery evidence for every source
  export [options] <draft>    Export only reviewed workflow, architecture and
                              milestones
  import [options] <bundle>   Edit .heap/blueprints/<name>/plan.json for your
                              business before starting. Changes reset progress
  status <name>               Show local progress and available milestones
  done [options] <name> <id>  Record local completion after checking acceptance
                              criteria
  help [command]              display help for command

Draft reads short lists under Workflow, Milestones, Acceptance, Architecture and Rationale in prd.md, design.md and implement.md.
Private projects require the Blueprint prefix on headings, e.g. ## Blueprint Workflow.
Check proposed sequential dependencies, fill sources[].evidence and edit plan before export. Share only the exported bundle.
Import creates .heap/blueprints/<name>/plan.json. Edit workflow, architecture, milestones, dependsOn and acceptance there. Changes reset progress.
""",
    "draft": """Usage: heap blueprint draft [options]

Create a private draft. Review ordering, fill blanks and add delivery evidence
for every source

Options:
  --task <name>  Archived task short name only, e.g. --task 12-24-last-time.
                 Repeat in proposed order
  --out <file>   New local draft JSON
  -h, --help     display help for command

Under Acceptance, use '- [Exact milestone text] Criterion' for a unique milestone in this task. Move sources[].unassignedAcceptance entries to the matching milestones and clear the list. Sequential dependencies are suggestions.
""",
    "export": """Usage: heap blueprint export [options] <draft>

Export only reviewed workflow, architecture and milestones

Options:
  --out <file>  New bundle JSON
  --reviewed    Confirm delivery and review all plan fields for private
                information
  -h, --help    display help for command
""",
    "import": """Usage: heap blueprint import [options] <bundle>

Edit .heap/blueprints/<name>/plan.json for your business before starting.
Changes reset progress

Options:
  --name <name>  New local plan name
  -h, --help     display help for command
""",
    "status": """Usage: heap blueprint status [options] <name>

Show local progress and available milestones

Options:
  -h, --help  display help for command
""",
    "done": """Usage: heap blueprint done [options] <name> <id>

Record local completion after checking acceptance criteria

Options:
  --evidence <text>  Short non-secret verification evidence
  -h, --help         display help for command
""",
}

# Required options are checked before positional arguments, as in Commander.
COMMANDS = {
    "draft": ((), {"--task": " <name>", "--out": " <file>"}),
    "export": (("draft",), {"--out": " <file>", "--reviewed": ""}),
    "import": (("bundle",), {"--name": " <name>"}),
    "status": (("name",), {}),
    "done": (("name", "id"), {"--evidence": " <text>"}),
}


def distance(a: str, b: str) -> int:
    """Bounded option spelling comparison, including adjacent transpositions."""
    if abs(len(a) - len(b)) > 3:
        return 4
    rows = [list(range(len(b) + 1))]
    for i, x in enumerate(a, 1):
        row = [i]
        for j, y in enumerate(b, 1):
            cost = min(row[-1] + 1, rows[-1][j] + 1, rows[-1][j - 1] + (x != y))
            if i > 1 and j > 1 and x == b[j - 2] and y == a[i - 2]:
                cost = min(cost, rows[-2][j - 2] + 1)
            row.append(cost)
        rows.append(row)
    return rows[-1][-1]


def unknown_error(token: str, options: dict) -> Invalid:
    option = token.startswith("-")
    kind = "option" if option else "command"
    message = f"error: unknown {kind} '{token}'"
    if option and not token.startswith("--"):
        return Invalid(message)
    candidates = [*options, "--help"] if option else [*COMMANDS, "help"]
    matches = []
    best = 3
    for candidate in candidates:
        a, b = token.removeprefix("--"), candidate.removeprefix("--")
        cost = distance(a, b)
        if cost <= best and cost < 0.6 * max(len(a), len(b)):
            if cost < best:
                matches.clear()
                best = cost
            matches.append(candidate)
    if matches:
        prefix = "one of " if len(matches) > 1 else ""
        message += "\n(Did you mean " + prefix + ", ".join(sorted(matches)) + "?)"
    return Invalid(message)


def dispatch(argv: list[str]) -> None:
    command = argv[0]
    if command in ("help", "--help", "-h"):
        key = argv[1] if command == "help" and len(argv) > 1 else "group"
        print(HELP.get(key, HELP["group"]), end="")
        return
    if command not in COMMANDS:
        raise unknown_error(command, {})
    required, options = COMMANDS[command]
    values = {}
    names = []
    args = []
    unknown = None
    tokens = iter(argv[1:])
    for token in tokens:
        if token == "--":
            args.extend(tokens)
            break
        if token in ("-h", "--help"):
            print(HELP[command], end="")
            return
        if not token.startswith("-") or token == "-":
            args.append(token)
            continue
        key, sep, value = token.partition("=")
        if key not in options or (sep and not options[key]):
            unknown = unknown or token
            continue
        if options[key] and not sep:
            value = next(tokens, None)
            check(
                value is not None,
                f"error: option '{key}{options[key]}' argument missing",
            )
        values[key] = value
        if key == "--task":
            names.append(value)
    for key, label in options.items():
        check(key in values, f"error: required option '{key}{label}' not specified")
    if unknown:
        raise unknown_error(unknown, options)
    for i, name in enumerate(required):
        check(i < len(args), f"error: missing required argument '{name}'")
    if command == "draft":
        draft(names, values["--out"])
    elif command == "export":
        export_plan(args[0], values["--out"])
    elif command == "import":
        import_plan(args[0], values["--name"])
    else:
        result = (
            status(args[0])
            if command == "status"
            else status(args[0], args[1], values["--evidence"])
        )
        print(encode(result, True))


def main(argv: list[str]) -> int:
    if not argv or (argv[0] == "help" and len(argv) > 1 and argv[1] not in COMMANDS):
        print(HELP["group"], end="", file=sys.stderr)
        return 1
    try:
        dispatch(argv)
        return 0
    except Invalid as error:
        print(error, file=sys.stderr)
    except (OSError, UnicodeError):
        print(IO_ERROR, file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
