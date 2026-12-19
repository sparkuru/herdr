#!/usr/bin/env python3
"""Assemble and verify an offline package from five ordinary release assets."""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import json
import re
import struct
import sys
import tarfile
import zipfile
import zlib
from pathlib import Path, PurePosixPath
from typing import Any

TARGETS = (
    "linux-x86_64",
    "linux-aarch64",
    "macos-x86_64",
    "macos-aarch64",
    "windows-x86_64",
)
MAX_MEMBER = 512 * 1024 * 1024
VERSION_RE = re.compile(
    r"^v(?P<upstream>\d+\.\d+\.\d+)-sparkuru-patch-v"
    r"(?P<major>[0-9])\.(?P<minor>[0-9]{1,2})\.(?P<patch>[0-9])"
    r"-(?P<suffix>[0-9]{4})$"
)


class FullReleaseError(Exception):
    """A full release input is invalid or inconsistent."""


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def canonical_version(version: str) -> str:
    match = VERSION_RE.fullmatch(version)
    if match is None:
        raise FullReleaseError(f"invalid canonical fork version: {version!r}")
    major = int(match["major"])
    minor = int(match["minor"])
    patch = int(match["patch"])
    if (match["major"] != str(major) or match["minor"] != str(minor)
            or match["patch"] != str(patch)):
        raise FullReleaseError("fork version components must not have leading zeroes")
    suffix = f"{major * 1000 + minor * 10 + patch:04d}"
    if match["suffix"] != suffix:
        raise FullReleaseError(
            f"version suffix {match['suffix']} does not equal calculated {suffix}"
        )
    return version


def safe_name(name: str) -> str:
    """Accept only relative POSIX archive names, including no drive names."""
    path = PurePosixPath(name)
    if (
        not name
        or "\\" in name
        or ":" in name
        or path.is_absolute()
        or any(part in ("", ".", "..") for part in path.parts)
    ):
        raise FullReleaseError(f"unsafe archive path: {name!r}")
    return path.as_posix()


def archive_name(version: str, target: str) -> str:
    canonical_version(version)
    if target not in TARGETS:
        raise FullReleaseError(f"unsupported target: {target}")
    suffix = ".zip" if target == "windows-x86_64" else ".tar.gz"
    return f"herdr-{version}-{target}{suffix}"


def _pe(data: bytes, machine: int, dll: bool = False) -> None:
    if len(data) < 64 or data[:2] != b"MZ":
        raise FullReleaseError("missing DOS header")
    offset = struct.unpack_from("<I", data, 60)[0]
    if offset < 64 or offset > len(data) - 26:
        raise FullReleaseError("invalid PE offset")
    magic, cpu, flags, kind = struct.unpack_from("<4sH16xHH", data, offset)
    if magic != b"PE\0\0" or cpu != machine or kind != 0x20B or not flags & 2:
        raise FullReleaseError("unexpected PE header")
    if bool(flags & 0x2000) != dll:
        raise FullReleaseError("unexpected PE image kind")


def _macho(data: bytes, cpu: int) -> None:
    if len(data) < 32 or struct.unpack_from("<I", data)[0] != 0xFEEDFACF:
        raise FullReleaseError("invalid 64-bit Mach-O header")
    if struct.unpack_from("<I", data, 4)[0] != cpu:
        raise FullReleaseError("Mach-O architecture mismatch")
    if struct.unpack_from("<I", data, 12)[0] != 2:
        raise FullReleaseError("Mach-O is not an executable")


def _elf(data: bytes, machine: int) -> None:
    if len(data) < 20 or data[:4] != b"\x7fELF" or data[4:6] != b"\x02\x01":
        raise FullReleaseError("invalid little-endian 64-bit ELF")
    if struct.unpack_from("<H", data, 18)[0] != machine:
        raise FullReleaseError("ELF architecture mismatch")


def _zip_members(data: bytes) -> dict[str, bytes]:
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            members: dict[str, bytes] = {}
            total = 0
            for info in archive.infolist():
                name = safe_name(info.filename)
                if info.is_dir():
                    continue
                if info.file_size > MAX_MEMBER:
                    raise FullReleaseError(f"oversize ZIP member: {name}")
                if info.external_attr >> 16 & 0o170000 == 0o120000:
                    raise FullReleaseError(f"symlink in ZIP: {name}")
                if name in members:
                    raise FullReleaseError(f"duplicate archive member: {name}")
                total += info.file_size
                if total > MAX_MEMBER * 16:
                    raise FullReleaseError("oversize ZIP package")
                members[name] = archive.read(info)
            return members
    except (OSError, EOFError, RuntimeError, zipfile.BadZipFile) as error:
        raise FullReleaseError(f"invalid ZIP package: {error}") from error


def _tar_members(data: bytes, reject_dirs: bool = False) -> dict[str, bytes]:
    try:
        compressed = io.BytesIO(data)
        with gzip.GzipFile(fileobj=compressed, mode="rb") as stream:
            with tarfile.open(fileobj=stream, mode="r:") as archive:
                members: dict[str, bytes] = {}
                total = 0
                for info in archive:
                    name = safe_name(info.name)
                    if info.isdir():
                        if reject_dirs:
                            raise FullReleaseError(f"directory in full archive: {name}")
                        continue
                    if not info.isfile() or info.size > MAX_MEMBER:
                        raise FullReleaseError(f"invalid or oversize tar member: {name}")
                    if name in members:
                        raise FullReleaseError(f"duplicate archive member: {name}")
                    source = archive.extractfile(info)
                    if source is None:
                        raise FullReleaseError(f"unreadable tar member: {name}")
                    value = source.read()
                    total += len(value)
                    if total > MAX_MEMBER * 16:
                        raise FullReleaseError("oversize tar package")
                    members[name] = value
            while stream.read(1024 * 1024):
                pass
            return members
    except (
        OSError,
        EOFError,
        gzip.BadGzipFile,
        zlib.error,
        tarfile.TarError,
    ) as error:
        raise FullReleaseError(f"invalid gzip/tar package: {error}") from error


def _conpty(members: dict[str, bytes]) -> None:
    manifest_name = "conpty/herdr-conpty.json"
    if manifest_name not in members:
        raise FullReleaseError("Windows package lacks the ConPTY manifest")
    try:
        manifest = json.loads(members[manifest_name])
        expected = {
            "conpty/conpty.dll": 0x8664,
            "conpty/x64/OpenConsole.exe": 0x8664,
            "conpty/arm64/OpenConsole.exe": 0xAA64,
        }
        if (
            not isinstance(manifest, dict)
            or manifest.get("schema_version") != 1
            or manifest.get("package") != "Microsoft.Windows.Console.ConPTY"
            or manifest.get("architecture") != "x86_64"
            or not isinstance(manifest.get("files"), dict)
            or set(manifest["files"]) != set(expected)
        ):
            raise ValueError("invalid ConPTY metadata")
        for name, machine in expected.items():
            digest = manifest["files"][name]
            if (
                not isinstance(digest, str)
                or name not in members
                or sha256(members[name]) != digest
            ):
                raise ValueError(f"ConPTY checksum mismatch: {name}")
            _pe(members[name], machine, name.endswith(".dll"))
    except (ValueError, KeyError, TypeError, json.JSONDecodeError) as error:
        raise FullReleaseError(str(error)) from error


def _inspect(
    data: bytes, version: str, target: str, name: str
) -> tuple[dict[str, Any], dict[str, bytes]]:
    expected_name = archive_name(version, target)
    if name != expected_name:
        raise FullReleaseError(f"wrong package name for {target}: {name}")
    members = _zip_members(data) if target == "windows-x86_64" else _tar_members(data)
    binary = "herdr.exe" if target == "windows-x86_64" else "herdr"
    if binary not in members:
        raise FullReleaseError(f"{target} package lacks {binary}")
    if target == "linux-x86_64":
        _elf(members[binary], 62)
        platform, architecture = "linux", "x86_64"
    elif target == "linux-aarch64":
        _elf(members[binary], 183)
        platform, architecture = "linux", "aarch64"
    elif target == "macos-x86_64":
        _macho(members[binary], 0x01000007)
        platform, architecture = "macos", "x86_64"
    elif target == "macos-aarch64":
        _macho(members[binary], 0x0100000C)
        platform, architecture = "macos", "aarch64"
    else:
        _pe(members[binary], 0x8664)
        _conpty(members)
        platform, architecture = "windows", "x86_64"
    licenses = [
        path for path in sorted(members)
        if PurePosixPath(path).name.upper().startswith(
            ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT")
        )
    ]
    if not licenses:
        raise FullReleaseError(f"{target} package has no license material")
    record = {
        "target": target,
        "platform": platform,
        "architecture": architecture,
        "archive": name,
        "size": len(data),
        "sha256": sha256(data),
        "files": [
            {"path": path, "size": len(members[path]), "sha256": sha256(members[path])}
            for path in sorted(members)
        ],
        "licenses": [
            {
                "path": path,
                "size": len(members[path]),
                "sha256": sha256(members[path]),
            }
            for path in licenses
        ],
    }
    return record, {path: members[path] for path in licenses}


def assemble(version: str, packages: dict[str, bytes | Path], output: Path) -> dict[str, Any]:
    """Verify package bytes and create the full archive using exclusive output."""
    canonical_version(version)
    if set(packages) != set(TARGETS) or len(packages) != len(TARGETS):
        raise FullReleaseError("exactly five unique target packages are required")
    expected_output = f"herdr-{version}-full.tar.gz"
    if output.name != expected_output:
        raise FullReleaseError(f"output must be named {expected_output}")
    source_bytes: dict[str, bytes] = {}
    for target, value in packages.items():
        expected_name = archive_name(version, target)
        if isinstance(value, Path):
            if value.name != expected_name:
                raise FullReleaseError(
                    f"wrong package filename for {target}: {value.name}"
                )
            source_bytes[target] = value.read_bytes()
        else:
            source_bytes[target] = value
    inspected = [
        _inspect(source_bytes[target], version, target, archive_name(version, target))
        for target in TARGETS
    ]
    records = [record for record, _ in inspected]
    manifest: dict[str, Any] = {
        "schema_version": 1,
        "version": version,
        "packages": records,
    }
    manifest_bytes = (
        json.dumps(manifest, indent=2, sort_keys=True) + "\n"
    ).encode()
    members: list[tuple[str, bytes]] = [("manifest.json", manifest_bytes)]
    for target, record, (_, license_payloads) in zip(TARGETS, records, inspected):
        members.append((f"packages/{record['archive']}", source_bytes[target]))
        for license_record in record["licenses"]:
            relative = license_record["path"]
            members.append(
                (f"licenses/{target}/{relative}", license_payloads[relative])
            )
    expected_members = {name for name, _ in members}
    if len(expected_members) != len(members):
        raise FullReleaseError("license member collision")
    try:
        with output.open("xb") as stream:
            with tarfile.open(fileobj=stream, mode="w:gz") as archive:
                for name, data in members:
                    info = tarfile.TarInfo(name)
                    info.size, info.mode = len(data), 0o644
                    archive.addfile(info, io.BytesIO(data))
    except (OSError, tarfile.TarError) as error:
        raise FullReleaseError(f"cannot create full archive: {error}") from error
    return manifest


def verify_full(data: bytes | Path) -> dict[str, Any]:
    """Verify the full archive entirely in memory."""
    raw = data.read_bytes() if isinstance(data, Path) else data
    entries = _tar_members(raw, reject_dirs=True)
    try:
        manifest = json.loads(entries["manifest.json"])
        if not isinstance(manifest, dict) or manifest.get("schema_version") != 1:
            raise ValueError("invalid full manifest")
        version = manifest["version"]
        canonical_version(version)
        records = manifest["packages"]
        if not isinstance(records, list) or len(records) != 5:
            raise ValueError("full manifest must contain five packages")
        targets = [record["target"] for record in records]
        if set(targets) != set(TARGETS) or len(targets) != 5:
            raise ValueError("full manifest targets are not unique")
        expected: set[str] = {"manifest.json"}
        for record in records:
            if not isinstance(record, dict):
                raise ValueError("invalid package record")
            target = record["target"]
            if (
                record["platform"] not in ("linux", "macos", "windows")
                or record["architecture"] not in ("x86_64", "aarch64")
                or (record["platform"], record["architecture"])
                != (target.split("-", 1)[0], target.split("-", 1)[1])
            ):
                raise ValueError("invalid package platform or architecture")
            archive = record["archive"]
            package_path = f"packages/{archive}"
            if package_path not in entries:
                raise ValueError(f"missing embedded package: {archive}")
            package = entries[package_path]
            if len(package) != record["size"] or sha256(package) != record["sha256"]:
                raise ValueError(f"embedded package digest mismatch: {target}")
            actual, license_payloads = _inspect(package, version, target, archive)
            if actual != record:
                raise ValueError(f"package record mismatch: {target}")
            expected.add(package_path)
            for license_record in record["licenses"]:
                relative = license_record["path"]
                license_path = f"licenses/{target}/{relative}"
                if (
                    license_path not in entries
                    or relative not in license_payloads
                    or entries[license_path] != license_payloads[relative]
                ):
                    raise ValueError(f"license copy mismatch: {license_path}")
                expected.add(license_path)
        if set(entries) != expected:
            raise ValueError("full archive has missing or extra members")
        return manifest
    except (KeyError, TypeError, ValueError, json.JSONDecodeError) as error:
        raise FullReleaseError(str(error)) from error


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("assemble", "verify"))
    parser.add_argument("version_or_archive")
    parser.add_argument("output", type=Path, nargs="?")
    parser.add_argument("packages", nargs="*", metavar="TARGET=ARCHIVE")
    args = parser.parse_args()
    try:
        if args.action == "verify":
            verify_full(Path(args.version_or_archive))
        else:
            if args.output is None or len(args.packages) != 5:
                raise FullReleaseError("assemble requires output and five TARGET=ARCHIVE values")
            values = dict(item.split("=", 1) for item in args.packages)
            assemble(
                args.version_or_archive,
                {target: Path(values[target]) for target in TARGETS},
                args.output,
            )
    except (FullReleaseError, KeyError, OSError, ValueError) as error:
        print(f"release full: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
