"""Verify the 0040 VM fixtures in memory. This does not exercise a guest OS."""

import argparse
import hashlib
import json
from pathlib import Path
import stat
import struct
import tarfile
import zipfile

COMMIT = "446bbc278661e7e1a1be30c5151541bc3d995aac"
TARGETS = {
    "windows-x86_64": "x86_64-pc-windows-msvc",
    "macos-aarch64": "aarch64-apple-darwin",
    "macos-x86_64": "x86_64-apple-darwin",
}
CONPTY = {
    "conpty/conpty.dll": 0x8664,
    "conpty/x64/OpenConsole.exe": 0x8664,
    "conpty/arm64/OpenConsole.exe": 0xAA64,
}


def check(valid, message):
    if not valid:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def pe(data, machine, dll=False):
    check(data.startswith(b"MZ") and len(data) >= 64, "Missing DOS header")
    offset, = struct.unpack_from("<I", data, 60)
    check(64 <= offset <= len(data) - 26, "Invalid PE offset")
    magic, cpu, flags, kind = struct.unpack_from("<4sH16xHH", data, offset)
    check(magic == b"PE\0\0" and cpu == machine and kind == 0x20B
          and flags & 2 and bool(flags & 0x2000) == dll, "Unexpected PE header")


def windows(path):
    with zipfile.ZipFile(path) as package:
        def read(name):
            entry, = (info for info in package.infolist() if info.filename == name)
            check(not stat.S_ISLNK(entry.external_attr >> 16) and entry.file_size <= 128 << 20,
                  "Invalid Windows fixture member")
            return package.read(entry)

        manifest = json.loads(read("conpty/herdr-conpty.json"))
        check(manifest["architecture"] == "x86_64" and manifest["schema_version"] == 1
              and manifest["package"] == "Microsoft.Windows.Console.ConPTY"
              and set(manifest["files"]) == set(CONPTY), "Unexpected ConPTY manifest")
        for name, machine in CONPTY.items():
            payload = read(name)
            check(sha(payload) == manifest["files"][name], "ConPTY checksum mismatch")
            pe(payload, machine, name.endswith(".dll"))
        binary = read("herdr.exe")
        pe(binary, 0x8664)
        return read("BUILD.txt"), binary


def macos(path, target):
    with tarfile.open(path, "r:gz") as package:
        def read(name):
            entry, = (info for info in package.getmembers() if info.name == name)
            check(entry.isfile() and entry.size <= 128 << 20, "Invalid macOS fixture member")
            return package.extractfile(entry).read()

        binary = read("herdr")
        expected_cpu = 0x0100000C if target.startswith("aarch64") else 0x01000007
        check(len(binary) >= 32 and struct.unpack_from("<II4xI", binary)
              == (0xFEEDFACF, expected_cpu, 2), "Unexpected Mach-O header")
        return read("BUILD.txt"), binary


def verify(directory, profile, target):
    suffix = ".zip" if profile == "windows-x86_64" else ".tar.gz"
    path = directory / f"herdr-v0.9.5-sparkuru-patch-v0.4.0-0040-{profile}{suffix}"
    checksum = path.with_name(path.name + ".sha256").read_text().split()
    archive_hash = sha(path.read_bytes())
    check(checksum == [archive_hash, path.name], "Archive checksum mismatch")
    build, binary = windows(path) if suffix == ".zip" else macos(path, target)
    lines = build.decode().splitlines()
    for field, value in (("Commit", COMMIT), ("Target", target),
                         ("Version", "v0.9.5-sparkuru-patch-v0.4.0(0040)")):
        check([line for line in lines if line.startswith(field + ":")] == [f"{field}: {value}"],
              "Unexpected BUILD.txt metadata")
    return dict(commit=COMMIT, target=target, binary_sha256=sha(binary), archive_sha256=archive_hash)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    print(json.dumps({key: verify(args.directory, key, target)
                      for key, target in TARGETS.items()}, indent=2))
