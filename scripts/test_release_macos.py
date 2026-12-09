"""Tests for macOS cross-build prerequisites and Mach-O release inspection."""

import os
import shutil
import struct
import subprocess
import tempfile
import unittest
from pathlib import Path

from scripts import release_macos


def fixture_sdk(root: Path) -> None:
    """Create placeholder SDK paths; they do not contain Apple SDK material."""
    (root / "usr/include").mkdir(parents=True)
    (root / "usr/lib").mkdir(parents=True)
    (root / "usr/lib/libSystem.tbd").touch()
    for name in ("Carbon", "CoreFoundation", "IOKit"):
        framework = root / "System/Library/Frameworks" / f"{name}.framework"
        framework.mkdir(parents=True)
        (framework / f"{name}.tbd").touch()


def dylib_command(name: str, command: int = 0xC) -> bytes:
    """Create a bounded Mach-O dynamic library load command."""
    name_bytes = name.encode() + b"\0"
    size = (24 + len(name_bytes) + 7) & ~7
    return struct.pack("<IIIIII", command, size, 24, 0, 0, 0) + name_bytes.ljust(
        size - 24, b"\0"
    )


def dylinker_command(name: str) -> bytes:
    """Create a Mach-O dynamic linker command."""
    name_bytes = name.encode() + b"\0"
    size = (12 + len(name_bytes) + 7) & ~7
    return struct.pack("<III", 0xE, size, 12) + name_bytes.ljust(size - 12, b"\0")


def macho(commands: list[bytes], cpu: int = 0x01000007, filetype: int = 2) -> bytes:
    """Create a small 64-bit Mach-O for load-command tests."""
    body = b"".join(commands)
    return (
        struct.pack(
            "<IIIIIIII", 0xFEEDFACF, cpu, 0, filetype, len(commands), len(body), 0, 0
        )
        + body
    )


MACOS_BUILD = struct.pack("<IIIIII", 0x32, 24, 1, 0, 0, 0)
TARGET = "x86_64-apple-darwin"


class ReleaseMacosTests(unittest.TestCase):
    """Exercise failure and success paths without an Apple SDK or Mac."""

    def test_sdk_requires_supplied_complete_directory(self) -> None:
        """Missing and partial SDKs fail with a useful prerequisite."""
        with self.assertRaisesRegex(release_macos.ReleaseError, "HERDR_MACOS_SDK"):
            release_macos.sdk_root({})
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture_sdk(root)
            self.assertEqual(
                release_macos.sdk_root({"HERDR_MACOS_SDK": str(root)}), root.resolve()
            )
            (root / "System/Library/Frameworks/IOKit.framework/IOKit.tbd").unlink()
            with self.assertRaisesRegex(release_macos.ReleaseError, "IOKit"):
                release_macos.sdk_root({"HERDR_MACOS_SDK": str(root)})

    def test_environment_sets_cross_tools_and_rejects_linker_flag_overrides(
        self,
    ) -> None:
        """Target settings are specific and global Rust flags cannot override them."""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture_sdk(root)
            env = {"HERDR_MACOS_SDK": str(root), "KEEP": "value"}
            result = release_macos.build_environment(TARGET, env)
            self.assertEqual(result["SDKROOT"], str(root.resolve()))
            self.assertEqual(result["HERDR_MACOS_ZIG_TARGET"], "x86_64-macos")
            self.assertTrue(
                result["CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER"].endswith(
                    "release-macos-cc.sh"
                )
            )
            self.assertEqual(result["KEEP"], "value")
            for variable in (
                "RUSTFLAGS",
                "CARGO_ENCODED_RUSTFLAGS",
                "CARGO_TARGET_X86_64_APPLE_DARWIN_RUSTFLAGS",
            ):
                with self.subTest(variable=variable):
                    with self.assertRaisesRegex(release_macos.ReleaseError, variable):
                        release_macos.build_environment(
                            TARGET, {**env, variable: "unexpected"}
                        )
            self.assertNotIn("SDKROOT", env)

    @unittest.skipUnless(
        os.name == "posix" and shutil.which("sh"), "requires POSIX shell"
    )
    def test_compiler_wrappers_include_sdk_library_and_framework_paths(self) -> None:
        """SDK dylib dependencies must resolve through the supplied sysroot."""
        with tempfile.TemporaryDirectory(prefix="herdr sdk ") as directory:
            root = Path(directory)
            zig = root / "fake zig"
            capture = root / "arguments"
            zig.write_text(
                '#!/bin/sh\nprintf "%s\\n" "$@" > "$CAPTURE"\n', encoding="utf-8"
            )
            zig.chmod(0o700)
            environment = {
                **os.environ,
                "HERDR_MACOS_SDK": str(root),
                "HERDR_MACOS_ZIG_TARGET": "x86_64-macos",
                "ZIG": str(zig),
                "CAPTURE": str(capture),
            }
            for wrapper, driver in (
                ("release-macos-cc.sh", "cc"),
                ("release-macos-cxx.sh", "c++"),
            ):
                with self.subTest(wrapper=wrapper):
                    subprocess.run(
                        ["sh", str(release_macos.SCRIPT_DIR / wrapper), "source.c"],
                        env=environment,
                        check=True,
                    )
                    self.assertEqual(
                        capture.read_text(encoding="utf-8").splitlines(),
                        [
                            driver,
                            "-target",
                            "x86_64-macos",
                            "-isysroot",
                            str(root),
                            "-F",
                            str(root / "System/Library/Frameworks"),
                            "-L",
                            str(root / "usr/lib"),
                            "source.c",
                        ],
                    )

    def test_build_command_cannot_silently_use_the_wrong_target(self) -> None:
        """The build command must agree with the selected target."""
        release_macos.check_build_command(
            ["cargo", "build", "--target", TARGET], TARGET
        )
        release_macos.check_build_command(
            ["cargo", "build", f"--target={TARGET}"], TARGET
        )
        for command in (
            ["cargo", "build"],
            ["cargo", "build", "--target", "aarch64-apple-darwin"],
            ["true"],
        ):
            with self.subTest(command=command):
                with self.assertRaises(release_macos.ReleaseError):
                    release_macos.check_build_command(command, TARGET)

    def check_binary(self, binary: bytes, target: str = TARGET) -> list[str]:
        """Inspect one temporary Mach-O fixture."""
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "herdr"
            path.write_bytes(binary)
            return release_macos.verify_binary(path, target)

    def test_system_libraries_and_matching_architecture_are_accepted(self) -> None:
        """All normal and weak system dylib load commands are recognized."""
        names = [
            "/usr/lib/libSystem.B.dylib",
            "/System/Library/Frameworks/Carbon.framework/Versions/A/Carbon",
        ]
        binary = macho(
            [
                MACOS_BUILD,
                dylinker_command("/usr/lib/dyld"),
                dylib_command(names[0]),
                dylib_command(names[1], 0x80000018),
            ]
        )
        self.assertEqual(self.check_binary(binary), names)
        with self.assertRaisesRegex(release_macos.ReleaseError, "architecture"):
            self.check_binary(binary, "aarch64-apple-darwin")
        arm = macho([MACOS_BUILD], cpu=0x0100000C)
        self.assertEqual(self.check_binary(arm, "aarch64-apple-darwin"), [])

    def test_nonsystem_libraries_and_linkers_are_rejected(self) -> None:
        """Reject each type of external dynamic-library load command."""
        for command in release_macos.DYLIB_COMMANDS:
            for name in (
                "@rpath/libfoo.dylib",
                "/usr/local/lib/libfoo.dylib",
                "/usr/lib/../local/libfoo.dylib",
            ):
                with self.subTest(command=command, name=name):
                    with self.assertRaisesRegex(
                        release_macos.ReleaseError, "non-system"
                    ):
                        self.check_binary(
                            macho([MACOS_BUILD, dylib_command(name, command)])
                        )
        with self.assertRaisesRegex(release_macos.ReleaseError, "dynamic linker"):
            self.check_binary(macho([MACOS_BUILD, dylinker_command("/tmp/dyld")]))

    def test_malformed_or_non_macos_artifacts_are_rejected(self) -> None:
        """Reject malformed load commands, wrong file types, and other platforms."""
        cases = (
            b"short",
            macho([MACOS_BUILD], filetype=6),
            macho([MACOS_BUILD])[:-1],
            macho([struct.pack("<IIIIII", 0x32, 24, 2, 0, 0, 0)]),
            macho([]),
            macho([MACOS_BUILD, struct.pack("<II", 0xC, 8)]),
        )
        for binary in cases:
            with self.subTest(binary=binary):
                with self.assertRaises(release_macos.ReleaseError):
                    self.check_binary(binary)


if __name__ == "__main__":
    unittest.main()
