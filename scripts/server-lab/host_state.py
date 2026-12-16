"""Compare daily Herdr files and process identities without exporting their contents."""

import hashlib
import json
from pathlib import Path
import stat

from devices import LAB


def fingerprint(root):
    digest = hashlib.sha256()

    def visit(path):
        try:
            info = path.lstat()
        except FileNotFoundError:
            if root != path:
                raise
            digest.update(b"missing")
            return
        metadata = [str(path.relative_to(root)), info.st_mode, info.st_uid, info.st_gid]
        if stat.S_ISLNK(info.st_mode):
            metadata.append(str(path.readlink()))
        elif stat.S_ISREG(info.st_mode):
            with path.open("rb") as stream:
                metadata.append(hashlib.file_digest(stream, "sha256").hexdigest())
        digest.update(json.dumps(metadata).encode())
        if stat.S_ISDIR(info.st_mode):
            for child in sorted(path.iterdir()):
                visit(child)

    visit(root)
    return digest.hexdigest()


def processes():
    identities = []
    for proc in Path("/proc").glob("[0-9]*"):
        try:
            if proc.stat().st_uid != Path.home().stat().st_uid:
                continue
            if (proc / "comm").read_text().strip() not in ("herdr", "herdr-dev"):
                continue
            # PID plus kernel start time detects replacement even after PID reuse.
            identities.append((proc.name, (proc / "stat").read_text().split()[21]))
        except (FileNotFoundError, ProcessLookupError):
            continue
    return sorted(identities)


def snapshot():
    workspace = LAB.parent
    home = Path.home()
    groups = {
        "installation": [workspace / "bin", home / ".local/bin/herdr"],
        "configuration": [workspace / "config", home / ".config/herdr",
                          home / ".config/herdr-dev", home / ".ssh/config"],
        "data": [workspace / "state", home / ".local/state/herdr", home / ".herdr",
                 home / ".local/state/herdr-dev", home / ".local/share/herdr"],
        "samples": [workspace / "herdr-preview-files"],
    }
    return {name: [fingerprint(root) for root in paths] for name, paths in groups.items()} | {
        "processes": processes()
    }


def compare(before, after):
    return {name: "unchanged" if value == after[name] else "changed"
            for name, value in before.items()}
