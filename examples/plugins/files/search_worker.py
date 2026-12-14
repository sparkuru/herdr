"""Read a bounded ripgrep result on the panel's single background worker."""

from __future__ import annotations

import base64
import json
import os
import selectors
import subprocess
import time
from dataclasses import dataclass, field
from pathlib import Path
from threading import Event

MAX_LINES = 500
MAX_OUTPUT = 2 * 1024 * 1024
TIMEOUT = 5.0


@dataclass(frozen=True)
class Hit:
    number: int
    before: str
    match: str
    after: str


@dataclass
class Results:
    groups: dict[str, list[Hit]] = field(default_factory=dict)
    count: int = 0
    notice: str = ""


def _raw(value: dict) -> bytes:
    # ripgrep base64-encodes paths and lines that aren't valid UTF-8.
    return value["text"].encode() if "text" in value else base64.b64decode(value["bytes"])


def _record(line: bytes, results: Results) -> None:
    event = json.loads(line)
    if event["type"] != "match":
        return
    data = event["data"]
    path = os.fsdecode(_raw(data["path"])).removeprefix("./")
    text = _raw(data["lines"]).rstrip(b"\r\n")
    span = data["submatches"][0]
    start, end = span["start"], span["end"]
    hit = Hit(data["line_number"], text[:start].decode(errors="replace").lstrip(),
              text[start:end].decode(errors="replace"), text[end:].decode(errors="replace"))
    results.groups.setdefault(path, []).append(hit)
    results.count += 1


def _collect(process: subprocess.Popen[bytes], cancelled: Event) -> Results:
    deadline = time.monotonic() + TIMEOUT
    results = Results()
    pending, errors = bytearray(), bytearray()
    total = 0
    with selectors.DefaultSelector() as selector:
        assert process.stdout is not None and process.stderr is not None
        for pipe in (process.stdout, process.stderr):
            selector.register(pipe, selectors.EVENT_READ)
        while selector.get_map() or process.poll() is None:
            if cancelled.is_set():
                return Results()
            if time.monotonic() >= deadline:
                results.notice = "Search timed out"
                return results
            for key, _ in selector.select(0.05):
                chunk = os.read(key.fd, 65536)
                if not chunk:
                    selector.unregister(key.fileobj)
                    continue
                total += len(chunk)
                if total > MAX_OUTPUT:
                    results.notice = "Output limit reached"
                    return results
                if key.fileobj is process.stderr:
                    errors.extend(chunk)
                    continue
                pending.extend(chunk)
                while (end := pending.find(b"\n")) >= 0:
                    _record(pending[:end], results)
                    del pending[:end + 1]
                    if results.count >= MAX_LINES:
                        results.notice = f"First {MAX_LINES} lines"
                        return results
    if process.returncode not in (0, 1):
        detail = errors.decode(errors="replace").strip().splitlines()
        results.notice = detail[-1] if detail else "Search failed"
    return results


def search(root: Path, query: str, case: bool, word: bool, regex: bool, cancelled: Event) -> Results:
    """Keep the child in the PTY's process group so closing the panel also stops it."""
    command = ["rg", "--no-config", "--json", "--threads", "2", "--max-filesize", "8M",
               "--hidden", "--glob", "!.git", "--case-sensitive" if case else "--ignore-case"]
    if word:
        command.append("--word-regexp")
    if not regex:
        command.append("--fixed-strings")
    command.extend(["--", query, "."])
    try:
        with subprocess.Popen(command, cwd=root, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE) as process:
            try:
                return _collect(process, cancelled)
            finally:
                if process.poll() is None:
                    process.kill()
    except FileNotFoundError as error:
        return Results(notice="Install ripgrep (rg)" if error.filename == "rg" else "Folder missing")
    except (OSError, ValueError, KeyError, IndexError) as error:
        return Results(notice=f"Search failed: {error}")
