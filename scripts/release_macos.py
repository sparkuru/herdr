#!/usr/bin/env python3
"""Cross-build and inspect macOS release binaries on a Linux host."""

from __future__ import annotations

import argparse
import os
import posixpath
import struct
import subprocess
import sys
from pathlib import Path


SCRIPT_DIR = Path(__file__).resolve().parent
TARGETS = {
    "x86_64-apple-darwin": ("x86_64-macos", 0x01000007),
    "aarch64-apple-darwin": ("aarch64-macos", 0x0100000C),
}
DYLIB_COMMANDS = {
    0xC,  # LC_LOAD_DYLIB
    0x80000018,  # LC_LOAD_WEAK_DYLIB
    0x8000001F,  # LC_REEXPORT_DYLIB
    0x20,  # LC_LAZY_LOAD_DYLIB
    0x80000023,  # LC_LOAD_UPWARD_DYLIB
}


class ReleaseError(Exception):
    """A release prerequisite or artifact check failed."""


class ColoredHelpFormatter(argparse.RawDescriptionHelpFormatter):
    """Use terminal colors for help when they can be rendered."""

    def start_section(self, heading: str | None) -> None:
        """Highlight a section heading on a terminal."""
        if heading and sys.stdout.isatty() and "NO_COLOR" not in os.environ:
            heading = f"\033[1;36m{heading}\033[0m"
        super().start_section(heading)


def sdk_root(environ: dict[str, str]) -> Path:
    """Validate the supplied SDK files needed for cross-linking Herdr."""
    supplied = environ.get("HERDR_MACOS_SDK", "")
    if not supplied:
        raise ReleaseError(
            "HERDR_MACOS_SDK must point to a licensed macOS SDK directory"
        )
    root = Path(supplied)
    if not root.is_absolute() or not root.is_dir():
        raise ReleaseError("HERDR_MACOS_SDK must be an absolute SDK directory")
    if not (root / "usr/include").is_dir():
        raise ReleaseError(f"macOS SDK is missing usr/include: {root}")
    if not any(
        (root / "usr/lib" / name).is_file()
        for name in ("libSystem.tbd", "libSystem.dylib")
    ):
        raise ReleaseError(f"macOS SDK is missing usr/lib/libSystem.tbd: {root}")
    for framework in ("Carbon", "CoreFoundation", "IOKit"):
        directory = root / "System/Library/Frameworks" / f"{framework}.framework"
        if not any(
            (directory / name).is_file() for name in (f"{framework}.tbd", framework)
        ):
            raise ReleaseError(
                f"macOS SDK is missing the {framework} framework: {root}"
            )
    return root.resolve()


def build_environment(target: str, environ: dict[str, str]) -> dict[str, str]:
    """Set target-specific compiler and linker paths without changing host builds."""
    sdk = sdk_root(environ)
    target_key = target.replace("-", "_")
    rustflags_key = f"CARGO_TARGET_{target_key.upper()}_RUSTFLAGS"
    for name in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", rustflags_key):
        if environ.get(name):
            raise ReleaseError(
                f"unset {name}; it can override required linker settings"
            )
    result = environ.copy()
    result.update(
        {
            "HERDR_MACOS_SDK": str(sdk),
            "SDKROOT": str(sdk),
            "HERDR_MACOS_ZIG_TARGET": TARGETS[target][0],
            f"CARGO_TARGET_{target_key.upper()}_LINKER": str(
                SCRIPT_DIR / "release-macos-cc.sh"
            ),
            f"CC_{target_key}": str(SCRIPT_DIR / "release-macos-cc.sh"),
            f"CXX_{target_key}": str(SCRIPT_DIR / "release-macos-cxx.sh"),
            f"AR_{target_key}": str(SCRIPT_DIR / "release-zig-ar.sh"),
        }
    )
    for name in ("release-macos-cc.sh", "release-macos-cxx.sh", "release-zig-ar.sh"):
        if not os.access(SCRIPT_DIR / name, os.X_OK):
            raise ReleaseError(
                f"required compiler helper is missing or not executable: {name}"
            )
    return result


def check_build_command(command: list[str], target: str) -> None:
    """Ensure the requested Cargo build uses the selected cross target."""
    if not command or Path(command[0]).name not in ("cargo", "cargo.exe"):
        raise ReleaseError("build expects `-- cargo build ... --target <target>`")
    if len(command) < 2 or command[1] != "build":
        raise ReleaseError("cross-build command must be `cargo build`")
    targets = []
    for index, value in enumerate(command):
        if value == "--target":
            targets.append(command[index + 1] if index + 1 < len(command) else "")
        elif value.startswith("--target="):
            targets.append(value.removeprefix("--target="))
    if targets != [target]:
        raise ReleaseError(f"cross-build requires exactly one `--target {target}`")


def verify_binary(path: Path, target: str) -> list[str]:
    """Check the Mach-O executable architecture and every dylib load command."""
    try:
        data = path.read_bytes()
    except OSError as error:
        raise ReleaseError(f"cannot read Mach-O executable {path}: {error}") from error
    if len(data) < 32:
        raise ReleaseError("Mach-O header is truncated")
    magic, cpu, _subtype, filetype, count, command_bytes, _flags, _reserved = (
        struct.unpack_from("<IIIIIIII", data)
    )
    if magic != 0xFEEDFACF:
        raise ReleaseError("expected a single-architecture 64-bit little-endian Mach-O")
    if cpu != TARGETS[target][1]:
        raise ReleaseError("Mach-O architecture does not match the requested target")
    if filetype != 2:
        raise ReleaseError("Mach-O file is not an executable")
    end = 32 + command_bytes
    if end > len(data) or count > command_bytes // 8:
        raise ReleaseError("Mach-O load commands are truncated")
    offset = 32
    libraries = []
    macos_platform = False
    for _ in range(count):
        if offset + 8 > end:
            raise ReleaseError("Mach-O load command header is truncated")
        command, size = struct.unpack_from("<II", data, offset)
        if size < 8 or size % 8 or offset + size > end:
            raise ReleaseError("Mach-O load command size is invalid")
        if command in DYLIB_COMMANDS:
            if size < 24:
                raise ReleaseError("Mach-O dylib command is truncated")
            name_offset = struct.unpack_from("<I", data, offset + 8)[0]
            if name_offset < 24 or name_offset >= size:
                raise ReleaseError("Mach-O dylib name offset is invalid")
            name_bytes = data[offset + name_offset : offset + size]
            terminator = name_bytes.find(b"\0")
            if terminator < 0:
                raise ReleaseError("Mach-O dylib name is not terminated")
            try:
                name = name_bytes[:terminator].decode("utf-8")
            except UnicodeDecodeError as error:
                raise ReleaseError("Mach-O dylib name is not UTF-8") from error
            normalized = posixpath.normpath(name)
            if normalized != name or not (
                name.startswith("/usr/lib/") or name.startswith("/System/Library/")
            ):
                raise ReleaseError(
                    f"macOS binary links a non-system dynamic library: {name}"
                )
            libraries.append(name)
        if command == 0xE:  # LC_LOAD_DYLINKER
            if size < 16:
                raise ReleaseError("Mach-O dynamic linker command is truncated")
            name_offset = struct.unpack_from("<I", data, offset + 8)[0]
            if name_offset < 12 or name_offset >= size:
                raise ReleaseError("Mach-O dynamic linker name offset is invalid")
            name_bytes = data[offset + name_offset : offset + size]
            terminator = name_bytes.find(b"\0")
            if terminator < 0 or name_bytes[:terminator] != b"/usr/lib/dyld":
                raise ReleaseError("Mach-O uses an unexpected dynamic linker")
        if command == 0x32:  # LC_BUILD_VERSION
            if size < 24 or struct.unpack_from("<I", data, offset + 8)[0] != 1:
                raise ReleaseError("Mach-O binary is not built for macOS")
            macos_platform = True
        if command == 0x24:  # LC_VERSION_MIN_MACOSX
            if size < 16:
                raise ReleaseError("Mach-O minimum version command is truncated")
            macos_platform = True
        if command in (0x25, 0x2F, 0x30):  # iOS, tvOS, watchOS
            raise ReleaseError("Mach-O binary is not built for macOS")
        offset += size
    if offset != end:
        raise ReleaseError("Mach-O load command count does not match its size")
    if not macos_platform:
        raise ReleaseError("Mach-O binary has no macOS platform version")
    return libraries


def create_parser() -> argparse.ArgumentParser:
    """Create the cross-build helper command parser."""
    parser = argparse.ArgumentParser(
        description="Cross-build and verify macOS release artifacts using a supplied SDK.",
        formatter_class=ColoredHelpFormatter,
    )
    subparsers = parser.add_subparsers(dest="action", required=True)
    subparsers.add_parser("check", help="check HERDR_MACOS_SDK prerequisites")
    build = subparsers.add_parser("build", help="run a command with macOS cross tools")
    build.add_argument("--target", required=True, choices=TARGETS)
    build.add_argument("command", nargs=argparse.REMAINDER)
    verify = subparsers.add_parser("verify", help="inspect a macOS executable")
    verify.add_argument("--target", required=True, choices=TARGETS)
    verify.add_argument("binary", type=Path)
    return parser


def main() -> int:
    """Run the requested SDK, build, or artifact check."""
    args = create_parser().parse_args()
    try:
        if args.action == "check":
            sdk_root(dict(os.environ))
        elif args.action == "verify":
            verify_binary(args.binary, args.target)
        else:
            command = args.command
            if command and command[0] == "--":
                command = command[1:]
            check_build_command(command, args.target)
            return subprocess.call(
                command, env=build_environment(args.target, dict(os.environ))
            )
    except (ReleaseError, OSError) as error:
        print(f"Error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
