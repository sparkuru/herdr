"""Run available Linux profiles and save a credential-free acceptance report."""

import argparse
import json
import re
from pathlib import Path
import subprocess
import sys

from devices import BASELINE, LABEL, PROFILES, call, require, validate_run
from host_state import compare, snapshot
from report import evidence, markdown

PENDING = ("windows-x86_64", "macos-aarch64", "macos-x86_64")


def available(run, profile):
    if profile in PENDING:
        return "No registered isolated VM"
    if profile == "arm64":
        handler = Path("/proc/sys/fs/binfmt_misc/qemu-aarch64")
        if not handler.is_file() or not handler.read_text().startswith("enabled\n"):
            return "QEMU aarch64 unavailable"
    if profile in ("arm64", "alpine"):
        binary, arch = ("herdr-aarch64", "arm64") if profile == "arm64" else ("herdr-x86_64", "amd64")
        if not (run / binary).is_file():
            return "Missing musl artifact"
        if not call("docker", "images", "-q", "herdr-lab:" + arch):
            return "Missing Alpine image"
    return ""


def execute(run, profile):
    reason = available(run, profile)
    if reason:
        return dict(status="not_run", reason=reason, archives=[], cleanup="not_run")
    folder = run / profile
    require(not folder.exists() and not folder.is_symlink(), "Device already exists")
    previous = set(run.glob(profile + "-????????????"))
    log = run / "matrix" / (profile + ".log")
    with log.open("x") as out:
        result = subprocess.run([sys.executable, Path(__file__).with_name("baseline.py"),
                                 run, "--profile", profile], stdout=out, stderr=subprocess.STDOUT)
    archives = sorted(set(run.glob(profile + "-????????????")) - previous,
                      key=lambda path: path.stat().st_mtime_ns)
    residual = bool(folder.exists() or call("docker", "ps", "-aq", "--filter",
                                          f"label={LABEL}={folder}"))
    for path in archives:
        cid = json.loads((path / "device.json").read_text())["id"]
        if (path / "key").exists() or call("docker", "ps", "-aq", "--filter",
                                           f"label={LABEL}.client={cid}"):
            residual = True
    if residual:
        reason = "Residual resources"
    elif result.returncode:
        reason = f"Baseline exit {result.returncode}"
    return dict(status="failed" if reason else "passed", reason=reason,
                archives=[path.name for path in archives],
                cleanup="residual" if residual else "clean")


def collect(run):
    folder = run / "matrix"
    folder.mkdir(mode=0o700)
    for profile in (*PROFILES, *PENDING):
        print(profile, flush=True)
        row = execute(run, profile)
        (folder / (profile + ".json")).write_text(json.dumps(row))
        print(row, flush=True)
        if row["cleanup"] == "residual":
            break


def summarize(run, profile):
    entry = run / "matrix" / (profile + ".json")
    row = dict(profile=profile, status="unknown", reason="No complete run record",
               attempts=[], archives=[], cleanup="unknown", reproduce="")
    if profile in PROFILES:
        row["reproduce"] = f'python3 scripts/server-lab/baseline.py "$RUN" --profile {profile}'
    if not entry.exists():
        return row
    try:
        data = json.loads(entry.read_text())
        if data["status"] == "not_run":
            if data["reason"] not in ("No registered isolated VM", "QEMU aarch64 unavailable",
                                      "Missing musl artifact", "Missing Alpine image"):
                raise ValueError
            row.update(status="not_run", reason=data["reason"], cleanup="not_run")
            return row
        if data["cleanup"] not in ("clean", "residual"):
            raise ValueError
        row["cleanup"] = data["cleanup"]
        failed = data["status"] == "failed" or row["cleanup"] == "residual"
        if data["status"] not in ("passed", "failed") or profile not in PROFILES:
            raise ValueError
        names = data["archives"]
        if not isinstance(names, list) or len(set(names)) != len(names):
            raise ValueError
        for name in names:
            if not re.fullmatch(profile + "-[0-9a-f]{12}", name) or (run / name).is_symlink():
                raise ValueError
            row["archives"].append(name)
            try:
                row["attempts"].append(evidence(run / name))
            except ValueError:
                if not failed:
                    raise
        if failed:
            row.update(status="failed", reason="Residual resources" if row["cleanup"] == "residual"
                       else f"Baseline failed (matrix/{profile}.log)")
            return row
        if len(names) != (2 if profile == "full" else 1):
            raise ValueError
        if profile == "full":
            first, second = row["attempts"]
            if any(first[k] != second[k] for k in first if k != "archive"):
                row.update(status="failed", reason="State drift after reset")
                return row
        row.update(status="passed", reason="")
    except (ValueError, KeyError, TypeError, OSError):
        row.update(status="unknown", reason="Incomplete or invalid evidence")
    return row


def publish(run):
    rows = [summarize(run, name) for name in (*PROFILES, *PENDING)]
    audit = run / "matrix" / "host.json"
    host = dict.fromkeys(("installation", "configuration", "data", "samples", "processes"),
                         "unknown")
    try:
        values = json.loads(audit.read_text()) if not audit.is_symlink() else None
    except (OSError, ValueError):
        values = None
    if isinstance(values, dict):
        for group in host:
            state = values.get(group)
            if state in ("changed", "unchanged"):
                host[group] = state
    report = dict(schema=1, results=rows, host=host)
    for name, content in (("report.json", json.dumps(report, indent=2) + "\n"),
                          ("report.md", markdown(report))):
        temp = run / "matrix" / (name + ".tmp")
        temp.write_text(content)
        temp.replace(run / "matrix" / name)
    print((run / "matrix" / "report.md").read_text().split("## ")[0])
    return bool(host) and set(host.values()) == {"unchanged"} and all(row["status"] == "passed" or
               (row["profile"] not in BASELINE and row["status"] == "not_run") for row in rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--report-only", action="store_true")
    args = parser.parse_args()
    validate_run(args.run)
    folder = args.run / "matrix"
    if args.report_only:
        require(folder.is_dir() and not folder.is_symlink(), "Missing matrix directory")
    else:
        require(not folder.exists() and not folder.is_symlink(), "Use a fresh run directory")
        before = snapshot()
        try:
            collect(args.run)
        finally:
            if folder.is_dir():
                (folder / "host.json").write_text(json.dumps(compare(before, snapshot())))
                passed = publish(args.run)
        return 0 if passed else 1
    return 0 if publish(args.run) else 1


if __name__ == "__main__":
    sys.exit(main())
