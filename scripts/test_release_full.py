#!/usr/bin/env python3
"""Synthetic, offline tests for the full release assembler."""

from __future__ import annotations

import io
import json
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

from scripts import release_full


VERSION = "v0.9.5-sparkuru-patch-v0.4.1-0041"


def elf(machine: int) -> bytes:
    data = bytearray(64)
    data[:4], data[4:6], data[6:7] = b"\x7fELF", b"\x02\x01", b"\x01"
    data[18:20] = machine.to_bytes(2, "little")
    return bytes(data)


def macho(cpu: int) -> bytes:
    data = bytearray(32)
    data[:4] = (0xFEEDFACF).to_bytes(4, "little")
    data[4:8] = cpu.to_bytes(4, "little")
    data[12:16] = (2).to_bytes(4, "little")
    return bytes(data)


def pe(machine: int, dll: bool = False) -> bytes:
    data = bytearray(128)
    data[:2], data[60:64] = b"MZ", (64).to_bytes(4, "little")
    data[64:68] = b"PE\0\0"
    data[68:70] = machine.to_bytes(2, "little")
    data[86:88] = (0x2002 if dll else 2).to_bytes(2, "little")
    data[88:90] = (0x20B).to_bytes(2, "little")
    return bytes(data)


def package(target: str) -> bytes:
    binary = (
        pe(0x8664)
        if target == "windows-x86_64"
        else elf(62 if target == "linux-x86_64" else 183)
        if target.startswith("linux")
        else macho(0x01000007 if target == "macos-x86_64" else 0x0100000C)
    )
    members = {"herdr.exe" if target == "windows-x86_64" else "herdr": binary}
    members["vendor/LICENSE.txt"] = b"license"
    if target == "windows-x86_64":
        conpty = {
            "conpty/conpty.dll": pe(0x8664, True),
            "conpty/x64/OpenConsole.exe": pe(0x8664),
            "conpty/arm64/OpenConsole.exe": pe(0xAA64),
        }
        members.update(conpty)
        members["conpty/herdr-conpty.json"] = json.dumps(
            {
                "schema_version": 1,
                "package": "Microsoft.Windows.Console.ConPTY",
                "architecture": "x86_64",
                "files": {
                    name: release_full.sha256(value)
                    for name, value in conpty.items()
                },
            }
        ).encode()
        stream = io.BytesIO()
        with zipfile.ZipFile(stream, "w") as archive:
            for name, value in members.items():
                archive.writestr(name, value)
        return stream.getvalue()
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as archive:
        for name, value in members.items():
            info = tarfile.TarInfo(name)
            info.size = len(value)
            archive.addfile(info, io.BytesIO(value))
    return stream.getvalue()


def packages() -> dict[str, bytes]:
    return {target: package(target) for target in release_full.TARGETS}


class FullReleaseTests(unittest.TestCase):
    def test_bytes_and_isolated_unpack_preserve_native_entry(self) -> None:
        sources = packages()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / f"herdr-{VERSION}-full.tar.gz"
            release_full.assemble(VERSION, sources, output)
            self.assertEqual(
                release_full.verify_full(output.read_bytes())["version"], VERSION
            )
            native = root / "native"
            native.mkdir()
            (native / "herdr").write_bytes(b"native")
            for name, data in sources.items():
                child = native / name
                child.mkdir()
                if name == "windows-x86_64":
                    with zipfile.ZipFile(io.BytesIO(data)) as archive:
                        archive.extractall(child)
                else:
                    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
                        archive.extractall(child, filter="data")
            full_child = native / "full"
            full_child.mkdir()
            with tarfile.open(output, "r:gz") as archive:
                archive.extractall(full_child, filter="data")
            for target, source in sources.items():
                package_path = (
                    full_child
                    / "packages"
                    / release_full.archive_name(VERSION, target)
                )
                self.assertTrue(package_path.is_file())
                self.assertEqual(package_path.read_bytes(), source)
            self.assertEqual((native / "herdr").read_bytes(), b"native")

    def test_rejects_corruption_missing_wrong_cpu_and_bad_version(self) -> None:
        sources = packages()
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / f"herdr-{VERSION}-full.tar.gz"
            with self.assertRaises(release_full.FullReleaseError):
                release_full.assemble(
                    VERSION,
                    {**sources, "linux-x86_64": sources["linux-x86_64"][:-1]},
                    output,
                )
            with self.assertRaises(release_full.FullReleaseError):
                release_full.assemble(
                    VERSION,
                    {
                        target: value
                        for target, value in sources.items()
                        if target != "macos-aarch64"
                    },
                    output,
                )
            bad = dict(sources)
            bad["linux-x86_64"] = package("linux-aarch64")
            with self.assertRaises(release_full.FullReleaseError):
                release_full.assemble(VERSION, bad, output)
            wrong_package = Path(directory) / "wrong-package.tar.gz"
            wrong_package.write_bytes(sources["linux-x86_64"])
            bad_paths = dict(sources)
            bad_paths["linux-x86_64"] = wrong_package
            with self.assertRaises(release_full.FullReleaseError):
                release_full.assemble(VERSION, bad_paths, output)
            with self.assertRaises(release_full.FullReleaseError):
                release_full.assemble(
                    VERSION,
                    sources,
                    Path(directory) / "wrong-name.tar.gz",
                )
            with self.assertRaises(release_full.FullReleaseError):
                release_full.canonical_version(
                    "v0.9.5-sparkuru-patch-v0.4.1-0040"
                )

    def test_rejects_invalid_manifest_extra_member_and_license_collision(self) -> None:
        sources = packages()
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / f"herdr-{VERSION}-full.tar.gz"
            release_full.assemble(VERSION, sources, output)
            stream = io.BytesIO()
            with tarfile.open(output, "r:gz") as source, tarfile.open(
                fileobj=stream, mode="w:gz"
            ) as target:
                for member in source:
                    data = source.extractfile(member).read()
                    target.addfile(member, io.BytesIO(data))
                info = tarfile.TarInfo("extra")
                info.size = 1
                target.addfile(info, io.BytesIO(b"x"))
            with self.assertRaises(release_full.FullReleaseError):
                release_full.verify_full(stream.getvalue())

            empty_manifest = json.dumps(
                {"schema_version": 1, "version": VERSION, "packages": []}
            ).encode()
            with self.assertRaises(release_full.FullReleaseError):
                release_full.verify_full(
                    _full_with_manifest(empty_manifest)
                )
            with self.assertRaises(release_full.FullReleaseError):
                release_full.safe_name("C:/outside")
            duplicate = io.BytesIO()
            with tarfile.open(fileobj=duplicate, mode="w:gz") as archive:
                for name, value in (
                    ("herdr", elf(62)),
                    ("vendor/LICENSE.txt", b"one"),
                    ("vendor/LICENSE.txt", b"two"),
                ):
                    info = tarfile.TarInfo(name)
                    info.size = len(value)
                    archive.addfile(info, io.BytesIO(value))
            bad_sources = {**sources, "linux-x86_64": duplicate.getvalue()}
            collision_output = Path(directory) / "collision"
            collision_output.mkdir()
            with self.assertRaises(release_full.FullReleaseError):
                release_full.assemble(
                    VERSION,
                    bad_sources,
                    collision_output / f"herdr-{VERSION}-full.tar.gz",
                )

    def test_cli_paths_missing_conpty_and_corrupt_full(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source_paths = {}
            for target, data in packages().items():
                path = root / release_full.archive_name(VERSION, target)
                path.write_bytes(data)
                source_paths[target] = path
            output = root / f"herdr-{VERSION}-full.tar.gz"
            command = [
                sys.executable,
                "-m",
                "scripts.release_full",
                "assemble",
                VERSION,
                str(output),
                *(f"{target}={source_paths[target]}" for target in release_full.TARGETS),
            ]
            result = subprocess.run(
                command,
                cwd=Path(__file__).parents[1],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            result = subprocess.run(
                [
                    sys.executable,
                    "-m",
                    "scripts.release_full",
                    "verify",
                    str(output),
                ],
                cwd=Path(__file__).parents[1],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            with self.assertRaises(release_full.FullReleaseError):
                release_full.verify_full(output.read_bytes()[:-1])
            windows = source_paths["windows-x86_64"]
            with zipfile.ZipFile(io.BytesIO(windows.read_bytes())) as source:
                missing = io.BytesIO()
                with zipfile.ZipFile(missing, "w") as archive:
                    for info in source.infolist():
                        if info.filename != "conpty/herdr-conpty.json":
                            archive.writestr(info, source.read(info))
            broken = dict(packages())
            broken["windows-x86_64"] = missing.getvalue()
            missing_output = root / "missing-conpty"
            missing_output.mkdir()
            with self.assertRaisesRegex(
                release_full.FullReleaseError, "ConPTY manifest"
            ):
                release_full.assemble(
                    VERSION, broken, missing_output / output.name
                )


def _full_with_manifest(manifest: bytes) -> bytes:
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as archive:
        info = tarfile.TarInfo("manifest.json")
        info.size = len(manifest)
        archive.addfile(info, io.BytesIO(manifest))
    return stream.getvalue()


if __name__ == "__main__":
    unittest.main()
