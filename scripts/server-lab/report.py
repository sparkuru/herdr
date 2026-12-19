"""Validate a completed device archive and export only the public result fields."""

import json
from pathlib import Path
import re

from devices import PROFILES

FEATURES = ("files", "preview", "git", "search", "literal_search")
SAMPLES = {"repo/README.md", "repo/staged.txt", "repo/untracked.txt", "plain/README.md"}


def check(condition):
    if not condition:
        raise ValueError("Inconsistent device evidence")


def digest(value):
    check(re.fullmatch(r"[0-9a-f]{64}", value))
    return value


def version(value):
    check(re.fullmatch(r"v?[0-9]+\.[0-9]+\.[0-9]+(?:-sparkuru-patch-v[0-9.]+(?:-[0-9]{4}|\([0-9]{4}\)))?", value))
    return value


def evidence(archive: Path) -> dict:
    """Never propagate untrusted log lines or malformed JSON values to a report."""
    try:
        return _read(archive)
    except (OSError, ValueError, TypeError, KeyError, AttributeError) as exc:
        raise ValueError("Incomplete or invalid device evidence") from exc


def _read(archive):
    device = json.loads((archive / "device.json").read_text())
    profile = device["profile"]
    alias = device["alias"]
    check(profile in PROFILES and archive.name == profile + "-" + digest(device["id"])[:12])
    check(re.fullmatch(f"herdr-{profile}-[0-9a-f]{{16}}", alias))
    check(not (archive / "key").exists())
    arm = profile == "arm64"
    cpu = "aarch64" if arm else "x86_64"
    backend = "docker-qemu" if arm else "docker"
    platform = "linux/arm64" if arm else "linux/amd64"
    check(device["os"] == "Linux" and device["cpu"] == cpu and device["backend"] == backend)
    check(device["platform"] == platform and device["host_cpu"] == "x86_64")
    check(device["binary_cpu"] == (None if profile == "empty" else cpu))
    check(re.fullmatch(r"sha256:[0-9a-f]{64}", device["image"]))
    samples = device["samples"]
    check(set(samples) == SAMPLES and all(digest(v) for v in samples.values()))
    probe, = archive.glob("probe-*")
    check(probe.is_dir() and not probe.is_symlink())

    def read(name):
        path = probe / name
        check(path.is_file() and not path.is_symlink())
        return path.read_text().strip()

    def screen(name, marker):
        check(marker in read(name + ".txt"))

    def transfer_prompt(name, legacy, label):
        frame = read(name + ".txt")
        # Older captures used a single heading instead of a labelled path editor.
        markers = (label, "Local path", name.title() + "  Cancel")
        check(legacy in frame or all(marker in frame for marker in markers))

    def status(name):
        data = json.loads(read(name + ".json"))
        target = data["target"]
        check(target["host"] == alias and target["session"] == "default")
        if name == "before" and profile == "empty":
            check("Herdr not found" in data["error"])
        else:
            check(target["os"] == "linux" and target["arch"] == cpu)
            check(data["server"]["running"] is (name != "before"))
        return data

    client_hash = digest(read("client.sha256"))
    server_hash = client_hash if profile == "empty" else digest(device["sha256"])
    before = status("before")
    if profile == "empty":
        check(device["sha256"] is None and device["version"] is None)
        screen("install", "[Y/n]")
    else:
        check(before["server"]["capabilities"] is None)
        check(device["version"] == "herdr " + version(before["target"]["version"]))

    negotiated = None
    for name in ("first", "reconnect"):
        data = status(name)
        server = data["server"]
        check(read(name + ".sha256") == server_hash)
        screen(name + "-terminal", f"LAB-{name}-{alias}")
        if arm:
            screen(name + "-emulator", "qemu")
            screen(name + "-emulator", "/usr/local/bin/herdr server")
        caps = server["capabilities"] or {}
        files = caps.get("workspace_files")
        if profile == "old":
            check(files is None)
        else:
            check(files["files"] is True and files["preview"] is True)
            check(files["git"] is (profile != "no-git") and files["search"] is (profile != "no-rg"))
        features = {}
        for key in FEATURES:
            value = (files or {}).get(key)
            check(value is None or type(value) is bool)
            features[key] = "unknown" if value is None else "available" if value else "unsupported"
        generation = caps.get("endpoint_protocol_generation")
        compatible = server["endpoint_compatible"]
        check(generation is None or type(generation) is int)
        check(compatible is None or compatible is True)
        current = dict(client_version=version(data["client"]["version"]),
                       server_version=version(server["version"]),
                       target_version=version(data["target"]["version"]),
                       endpoint_generation=generation, endpoint_compatible=compatible,
                       capabilities=features)
        check(current["server_version"] == current["target_version"])
        check(current["target_version"] == (current["client_version"] if profile == "empty"
                                            else before["target"]["version"]))
        check(negotiated is None or current == negotiated)
        negotiated = current

    roundtrip = None
    if profile in ("full", "alpine", "arm64", "readonly", "quota"):
        screen("files", "README.md")
        transfer_prompt("upload", "Upload to", "Destination")
        if profile in ("readonly", "quota"):
            failure = read("upload-error.txt")
            legacy = "Permission denied" if profile == "readonly" else "No space left on device"
            reason = "Remote permission denied" if profile == "readonly" else "No space left"
            check(legacy in failure or all(marker in failure for marker in ("constrained.bin", "Failed", reason)))
            inventory = read("before-upload.txt")
            check(inventory == read("after-upload.txt"))
            check(all(value in inventory for key, value in samples.items() if key.startswith("repo/")))
        else:
            screen("preview", "RemoteDemo edited")
            transfer_prompt("download", "Download from", "Source")
            screen("git", "Staged (1)")
            screen("search", "4 lines in 3 files")
            roundtrip = digest(read("roundtrip.sha256"))
            check(roundtrip == samples["repo/README.md"])
    return dict(profile=profile, archive=archive.name, os="Linux", cpu=cpu, host_cpu="x86_64",
                platform=platform, backend=backend, image=device["image"], samples=samples,
                client_sha256=client_hash, server_sha256=server_hash, roundtrip_sha256=roundtrip,
                before="absent" if profile == "empty" else "stopped", reconnect="passed",
                **negotiated)


def markdown(report: dict) -> str:
    lines = ["# Herdr Server lab", "",
             "| Profile | Status | Backend | Client | Server | Endpoint | Cleanup | Reason |",
             "|---|---|---|---|---|---|---|---|"]
    details = []
    for row in report["results"]:
        attempts = row["attempts"]
        last = attempts[-1] if attempts else {}
        values = [row["profile"], row["status"], last.get("backend"), last.get("client_version"),
                  last.get("server_version"), last.get("endpoint_generation"), row["cleanup"], row["reason"]]
        lines.append("| " + " | ".join(str(v or "—").replace("|", "\\|").replace("\n", " ")
                                       for v in values) + " |")
        details.extend(["", "## " + row["profile"], ""])
        for attempt in attempts:
            features = ", ".join(f"{k}={v}" for k, v in attempt["capabilities"].items())
            details.append(f"- `{attempt['archive']}` · {attempt['platform']} · {features}")
        if row["reproduce"]:
            details.extend(["", "```sh", row["reproduce"], "```"])
    host = report.get("host") or {}
    summary = ", ".join(f"{name}={state}" for name, state in host.items())
    lines.extend(["", "Host comparison — " + (summary or "unknown")])
    return "\n".join(lines + details) + "\n"
