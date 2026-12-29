"""Project ideas stored as immutable Markdown and revision-bound markers."""

from __future__ import annotations

import hashlib
import os
import re
import secrets
import stat
import sys
import tempfile
from contextlib import suppress
from datetime import datetime, timezone
from pathlib import Path
from typing import NamedTuple

_ID = re.compile(r"[a-f0-9]{24}")
_CONTROLS = re.compile(
    r"[\x00-\x1f\x7f-\x9f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069\ud800-\udfff]"
)
_HEADER = re.compile(r"# (\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z)\n\n", re.ASCII)


class Todo(NamedTuple):
    created: str
    id: str
    text: str
    done: bool


def _exists(path: Path) -> bool:
    try:
        path.lstat()
    except FileNotFoundError:
        return False
    return True


def _inbox(create: bool = False) -> Path | None:
    # Todo also runs standalone without the installed package.
    external = None
    if os.environ.get("HEAP_DISTRIBUTION") == "1":
        from common.private_runtime import identity
        if identity:
            external = identity.knowledge_root
    cwd = Path.cwd()
    for root in (cwd, *cwd.parents):
        heap = external or root / ".heap"
        if not external and _exists(root / ".trellis"):
            raise ValueError(
                "Legacy or ambiguous project root. Resolve .trellis before using todo."
            )
        if not _exists(heap):
            continue
        if not stat.S_ISDIR(heap.lstat().st_mode):
            raise ValueError("Expected a real .heap directory.")
        directory = heap / "todo"
        if create:
            with suppress(FileExistsError):
                directory.mkdir()
        elif not _exists(directory):
            return None
        if not stat.S_ISDIR(directory.lstat().st_mode):
            raise ValueError("Expected a real todo directory.")
        return directory
    raise ValueError("No .heap project found.")


def _read(path: Path) -> str:
    try:
        before = path.lstat()
    except FileNotFoundError:
        raise ValueError(f"ENOENT: no such file or directory, lstat '{path}'") from None
    if not stat.S_ISREG(before.st_mode):
        raise ValueError("Expected a regular todo file.")
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    with os.fdopen(os.open(path, flags | getattr(os, "O_BINARY", 0)), "rb") as stream:
        opened = os.fstat(stream.fileno())
        if (
            not stat.S_ISREG(opened.st_mode)
            or opened.st_nlink != 1
            or not os.path.samestat(before, opened)
        ):
            raise ValueError("Linked or changed todo file.")
        try:
            return stream.read().decode("utf-8").replace("\r\n", "\n")
        except UnicodeDecodeError:
            raise ValueError(
                "The encoded data was not valid for encoding utf-8"
            ) from None


def _publish(path: Path, content: str) -> None:
    """Link a fully written file exclusively. Never replace a competing entry."""
    if _exists(path):
        raise FileExistsError(f"Cannot safely create an existing file: {path}")
    parent = path.parent.lstat()
    private = Path(tempfile.mkdtemp(dir=path.parent))
    fd = None
    opened = None
    staged = private / "file"
    try:
        before = private.lstat()
        if not stat.S_ISDIR(before.st_mode) or (
            os.name == "posix"
            and (before.st_uid != os.geteuid() or stat.S_IMODE(before.st_mode) != 0o700)
        ):
            raise ValueError(f"Unsafe temporary directory: {private}")
        if os.name == "posix":
            fd = os.open(private, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            if not os.path.samestat(before, os.fstat(fd)):
                raise ValueError("Temporary directory changed while opening.")
            bound = Path(f"/proc/self/fd/{fd}")
            if bound.is_dir():
                staged = bound / "file"
        with staged.open("xb") as stream:
            opened = os.fstat(stream.fileno())
            if (
                not os.path.samestat(before, private.lstat())
                or not os.path.samestat(opened, staged.lstat())
                or opened.st_nlink != 1
            ):
                raise ValueError("Temporary todo file changed before writing.")
            stream.write(content.encode("utf-8"))
        if (
            _inbox() != path.parent
            or not os.path.samestat(parent, path.parent.lstat())
            or not os.path.samestat(opened, staged.lstat())
        ):
            raise ValueError("Todo directory or file changed during publication.")
        os.link(staged, path)
        try:
            staged.unlink()
        except OSError as error:
            raise ValueError(
                f"Atomic write to {path} succeeded, but its temporary hard link "
                f"{private / 'file'} could not be removed ({error}). "
                "Remove that link before updating the file again."
            ) from error
    finally:
        with suppress(OSError):
            if opened is not None and os.path.samestat(opened, staged.lstat()):
                staged.unlink()
        if fd is not None:
            os.close(fd)
        with suppress(OSError):
            private.rmdir()


def _validate(text: str) -> None:
    if not re.search(r"[^\s\ufeff]", text) or _CONTROLS.search(text.replace("\n", "")):
        raise ValueError("Expected nonempty todo text without terminal controls.")


def _completion(key: str, content: str) -> str:
    return f"{key} {hashlib.sha256(content.encode('utf-8')).hexdigest()}\n"


def _item(directory: Path, key: str) -> Todo:
    content = _read(directory / f"{key}.md")
    match = _HEADER.match(content)
    if not match:
        raise ValueError(f"Malformed todo {key}.")
    created = match[1]
    # ISO year zero is a leap year outside datetime's supported range.
    try:
        datetime.fromisoformat(
            ("2000" if created.startswith("0000") else created[:4]) + created[4:-1]
        )
    except ValueError:
        raise ValueError(f"Malformed todo {key}.") from None
    text = content[match.end() :].removesuffix("\n")
    _validate(text)
    marker = directory / f"{key}.done"
    done = _exists(marker)
    if done and _read(marker) != _completion(key, content):
        raise ValueError(
            f"Todo {key} changed or its completion is invalid. Review both files."
        )
    return Todo(created, key, text, done)


def _add(text: str) -> Todo:
    _validate(text)
    directory = _inbox(create=True)
    if directory is None:
        raise ValueError("Missing todo directory.")
    key = secrets.token_hex(12)
    created = (
        datetime.now(timezone.utc)
        .isoformat(timespec="milliseconds")
        .removesuffix("+00:00")
    )
    if _exists(directory / f"{key}.done"):
        raise ValueError("Todo ID already handled.")
    _publish(directory / f"{key}.md", f"# {created}Z\n\n{text}\n")
    saved = _item(directory, key)
    if saved.text != text:
        raise ValueError(f"Todo {key} changed during creation.")
    return saved


def _list() -> list[Todo]:
    directory = _inbox()
    if directory is None:
        return []
    keys = set()
    for name in os.listdir(directory):
        key, _, ext = name.rpartition(".")
        if "." not in name or ext.lower() not in ("md", "done"):
            continue
        if not _ID.fullmatch(key) or ext not in ("md", "done"):
            raise ValueError("Invalid todo filename.")
        keys.add(key)
    return sorted(_item(directory, key) for key in sorted(keys))


def _finish(key: str) -> None:
    if not _ID.fullmatch(key):
        raise ValueError("Use the full todo ID.")
    directory = _inbox()
    if directory is None:
        raise ValueError("Unknown todo ID.")
    file = directory / f"{key}.md"
    marker = directory / f"{key}.done"
    expected = _completion(key, _read(file))
    if _item(directory, key).done:
        return
    if _inbox() != directory or _completion(key, _read(file)) != expected:
        raise ValueError("Todo changed during completion.")
    try:
        _publish(marker, expected)
    except FileExistsError:
        if not _exists(marker) or _read(marker) != expected:
            raise
    if not _item(directory, key).done:
        raise ValueError("Todo completion disappeared.")


_COMMANDS = {
    "list": ("", "List pending ideas"),
    "add": ("text", "Record a project idea"),
    "done": ("id", "Mark an idea handled by full ID"),
}


def _help(command: str, error: bool = False) -> None:
    if command not in _COMMANDS:
        print(
            """Usage: heap todo [options] [command]

Review project ideas

Options:
  -h, --help      display help for command

Commands:
  list [options]  List pending ideas
  add <text>      Record a project idea
  done <id>       Mark an idea handled by full ID
  help [command]  display help for command""",
            file=sys.stderr if error else sys.stdout,
        )
        return
    arg, description = _COMMANDS[command]
    suffix = f" <{arg}>" if arg else ""
    print(f"Usage: heap todo {command} [options]{suffix}\n\n{description}\n\nOptions:")
    if command == "list":
        print("  --all       Include handled ideas")
    print("  -h, --help  display help for command")


def _hint(command: str, option: str) -> str:
    """Commander suggests the nearest long options within three edits."""
    if not option.startswith("--") or len(option) > 9:
        return ""
    word = option[2:]
    scores = {}
    for candidate in ["all", "help"] if command == "list" else ["help"]:
        rows = [list(range(len(candidate) + 1))]
        for i, char in enumerate(word, 1):
            row = [i]
            for j, other in enumerate(candidate, 1):
                cost = min(
                    row[-1] + 1, rows[-1][j] + 1, rows[-1][j - 1] + (char != other)
                )
                if i > 1 and j > 1 and word[i - 2 : i] == candidate[j - 2 : j][::-1]:
                    cost = min(cost, rows[-2][j - 2] + 1)
                row.append(cost)
            rows.append(row)
        distance = rows[-1][-1]
        if distance <= 3 and distance < 0.6 * max(len(word), len(candidate)):
            scores["--" + candidate] = distance
    if not scores:
        return ""
    best = [name for name, score in scores.items() if score == min(scores.values())]
    guess = best[0] if len(best) == 1 else "one of " + ", ".join(best)
    return f"\n(Did you mean {guess}?)"


def _run(args: list[str]) -> None:
    literal = args[:1] == ["--"]
    if literal:
        args.pop(0)
    if args[:1] == ["help"]:
        if len(args) > 1 and args[1] not in _COMMANDS:
            _help("", error=True)
            raise _UsageError
        _help(args[1] if len(args) > 1 else "")
        return
    explicit = bool(args and args[0] in _COMMANDS)
    command = args.pop(0) if explicit else "list"
    if literal and not explicit:
        args.insert(0, "--")
    end = args.index("--") if "--" in args else len(args)
    if any(arg in ("-h", "--help") for arg in args[:end]):
        _help(command if explicit else "")
        return
    values = []
    show_all = False
    for option in args[:end]:
        if command == "list" and option == "--all":
            show_all = True
        elif option.startswith("-") and option != "-":
            hint = _hint(command, option)
            print(
                f"error: unknown option '{_CONTROLS.sub('?', option)}'{hint}",
                file=sys.stderr,
            )
            raise _UsageError
        else:
            values.append(option)
    values.extend(args[end + 1 :])
    arg = _COMMANDS[command][0]
    if arg and not values:
        raise ValueError(f"error: missing required argument '{arg}'")
    if len(values) > int(bool(arg)):
        expected = "1 argument" if arg else "0 arguments"
        raise ValueError(
            f"error: too many arguments for '{command}'. Expected {expected} but got {len(values)}."
        )
    if command == "add":
        saved = _add(values[0])
        print(f"{saved.id} {saved.text}")
    elif command == "done":
        _finish(values[0])
        print(f"Handled {values[0]}")
    else:
        entries = [entry for entry in _list() if show_all or not entry.done]
        if not entries:
            print("No ideas." if show_all else "No pending ideas.")
        for entry in entries:
            print(f"[{'done' if entry.done else 'pending'}] {entry.id} {entry.text}")


class _UsageError(Exception):
    pass


def main(argv: list[str]) -> int:
    try:
        _run(argv.copy())
    except _UsageError:
        return 1
    except (ValueError, OSError) as error:
        print(_CONTROLS.sub("?", str(error)), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
