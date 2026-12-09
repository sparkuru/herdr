import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from scripts import windows_cross


class WindowsCrossTests(unittest.TestCase):
    @staticmethod
    def create_sdk(root: Path) -> None:
        for relative in (
            "sdk/include/ucrt/stdlib.h",
            "crt/include/vcruntime.h",
            "sdk/lib/ucrt/x86_64/ucrt.lib",
            "sdk/lib/ucrt/x86_64/libucrt.lib",
            "crt/lib/x86_64/vcruntime.lib",
            "crt/lib/x86_64/libvcruntime.lib",
            "crt/lib/x86_64/libcmt.lib",
            "sdk/lib/um/x86_64/kernel32.lib",
        ):
            path = root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch()

    def test_libc_configuration_matches_xwin_layout(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for relative in (
                "sdk/include/ucrt/stdlib.h", "crt/include/vcruntime.h",
                "sdk/lib/ucrt/x86_64/ucrt.lib", "crt/lib/x86_64/vcruntime.lib",
                "sdk/lib/um/x86_64/kernel32.lib",
            ):
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
            contents = windows_cross.libc_contents(root)
            self.assertIn(f"include_dir={root / 'sdk/include/ucrt'}\n", contents)
            self.assertIn(f"msvc_lib_dir={root / 'crt/lib/x86_64'}\n", contents)
            self.assertTrue(contents.endswith("gcc_dir=\n"))
            (root / "crt/include/vcruntime.h").unlink()
            with self.assertRaisesRegex(ValueError, "missing .*vcruntime.h"):
                windows_cross.libc_contents(root)

    def test_persistent_configuration_and_explicit_override(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            default = root / "libc.txt"
            override = root / "custom.txt"
            default.touch()
            override.touch()
            with patch.object(windows_cross, "SDK_ROOT", root), patch.dict(os.environ, {}, clear=True):
                self.assertEqual(windows_cross.libc_path(), default.resolve())
                with patch.dict(os.environ, {windows_cross.LIBC_ENV: str(override)}):
                    self.assertEqual(windows_cross.libc_path(), override.resolve())
                    override.unlink()
                    with self.assertRaisesRegex(ValueError, "just setup-windows-cross"):
                        windows_cross.libc_path()

    def test_missing_setup_does_not_run_build_or_download(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.object(windows_cross, "SDK_ROOT", Path(directory)), \
                    patch.dict(os.environ, {}, clear=True), \
                    patch.object(windows_cross.subprocess, "run") as run:
                with self.assertRaisesRegex(ValueError, "just setup-windows-cross"):
                    windows_cross.lint()
                run.assert_not_called()

    def test_lint_passes_sdk_to_cargo_without_changing_parent_environment(self):
        with patch.object(windows_cross, "libc_path", return_value=Path("/sdk/libc.txt")), \
                patch.dict(os.environ, {"KEEP_ME": "yes"}, clear=True), \
                patch.object(windows_cross.subprocess, "run") as run:
            windows_cross.lint()
            self.assertEqual(run.call_count, 2)
            cargo = run.call_args
            self.assertEqual(cargo.args[0][:2], ["cargo", "clippy"])
            self.assertEqual(cargo.kwargs["env"][windows_cross.LIBC_ENV], str(Path("/sdk/libc.txt")))
            self.assertEqual(cargo.kwargs["env"]["KEEP_ME"], "yes")
            self.assertNotIn(windows_cross.LIBC_ENV, os.environ)

    def test_license_acceptance_is_only_forwarded_when_explicit(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.object(windows_cross, "SDK_ROOT", Path(directory)), \
                    patch.object(windows_cross.shutil, "which", return_value="tool"), \
                    patch.object(windows_cross.sys, "platform", "test"), \
                    patch.object(windows_cross, "libc_contents", return_value="configuration"), \
                    patch.object(windows_cross.subprocess, "run") as run:
                for accepted in (False, True):
                    run.reset_mock()
                    windows_cross.setup(accepted)
                    command = run.call_args_list[0].args[0]
                    self.assertEqual("--accept-license" in command, accepted)
                    self.assertEqual(command[0], "xwin")
                    self.assertIn("--copy", command)

    def test_release_build_uses_read_only_sdk_and_preserves_spaces(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "Windows SDK"
            self.create_sdk(root)
            original_files = sorted(path.relative_to(root) for path in root.rglob("*"))
            seen: dict[str, object] = {}

            def run(command: list[str], *, env: dict[str, str], check: bool) -> None:
                seen["command"] = command
                seen["env"] = env
                seen["config"] = Path(env[windows_cross.LIBC_ENV]).read_text()
                self.assertTrue(check)

            command = ["cargo", "build", "--release", "--target", windows_cross.TARGET]
            with (
                patch.dict(os.environ, {windows_cross.SDK_ROOT_ENV: str(root)}, clear=True),
                patch.object(windows_cross, "release_linker", return_value=Path("/rust/lld-link")),
                patch.object(windows_cross.subprocess, "run", side_effect=run),
            ):
                windows_cross.release_build(command)
            self.assertEqual(seen["command"], command)
            env = seen["env"]
            self.assertIsInstance(env, dict)
            self.assertEqual(env["CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER"], str(Path("/rust/lld-link")))
            self.assertEqual(env["LIB"], "")
            flags = env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
            self.assertIn("target-feature=+crt-static", flags)
            self.assertIn("linker-flavor=msvc", flags)
            for relative in ("crt/lib/x86_64", "sdk/lib/ucrt/x86_64", "sdk/lib/um/x86_64"):
                self.assertIn(f"native={root / relative}", flags)
            self.assertIn(f"include_dir={root / 'sdk/include/ucrt'}\n", seen["config"])
            self.assertFalse(Path(env[windows_cross.LIBC_ENV]).exists())
            self.assertEqual(sorted(path.relative_to(root) for path in root.rglob("*")), original_files)

    def test_release_build_accepts_existing_libc_configuration(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.create_sdk(root)
            config = root / "existing-libc.txt"
            config.write_text(windows_cross.libc_contents(root), encoding="utf-8")
            with patch.dict(os.environ, {windows_cross.LIBC_ENV: str(config)}, clear=True):
                contents, paths = windows_cross.release_sdk_configuration()
            self.assertEqual(contents, config.read_text(encoding="utf-8"))
            self.assertEqual(paths["msvc_lib_dir"], root / "crt/lib/x86_64")

    def test_release_rejects_missing_static_crt_before_running_cargo(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.create_sdk(root)
            (root / "crt/lib/x86_64/libcmt.lib").unlink()
            with (
                patch.dict(os.environ, {windows_cross.SDK_ROOT_ENV: str(root)}, clear=True),
                patch.object(windows_cross.subprocess, "run") as run,
            ):
                with self.assertRaisesRegex(ValueError, "missing .*libcmt.lib"):
                    windows_cross.release_build(["cargo", "build", "--target", windows_cross.TARGET])
            run.assert_not_called()

    def test_release_rejects_conflicting_configuration_and_rustflags(self) -> None:
        with patch.dict(os.environ, {windows_cross.SDK_ROOT_ENV: "/sdk", windows_cross.LIBC_ENV: "/libc"}, clear=True):
            with self.assertRaisesRegex(ValueError, "Set only one"):
                windows_cross.release_sdk_configuration()
        with patch.dict(os.environ, {"RUSTFLAGS": "-C target-feature=-crt-static"}, clear=True):
            with self.assertRaisesRegex(ValueError, "Unset RUSTFLAGS"):
                windows_cross.release_configuration()
        with patch.dict(os.environ, {"CARGO_ENCODED_RUSTFLAGS": "-C\x1ftarget-feature=-crt-static"}, clear=True):
            with self.assertRaisesRegex(ValueError, "Unset CARGO_ENCODED_RUSTFLAGS"):
                windows_cross.release_configuration()
        with self.assertRaisesRegex(ValueError, "exactly one"):
            windows_cross.release_build(["cargo", "build", "--target", "x86_64-unknown-linux-musl"])

    def test_release_linker_uses_the_selected_rustc_sysroot(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            host = "x86_64-unknown-linux-gnu"
            linker = root / "lib/rustlib" / host / "bin/gcc-ld/lld-link"
            linker.parent.mkdir(parents=True)
            linker.touch(mode=0o755)
            outputs = [
                subprocess.CompletedProcess([], 0, stdout=f"host: {host}\n"),
                subprocess.CompletedProcess([], 0, stdout=f"{root}\n"),
            ]
            with (
                patch.dict(os.environ, {"RUSTC": "/custom/rustc"}, clear=True),
                patch.object(windows_cross.subprocess, "run", side_effect=outputs) as run,
            ):
                self.assertEqual(windows_cross.release_linker(), linker)
            self.assertEqual(run.call_args_list[0].args[0], ["/custom/rustc", "-vV"])
            self.assertEqual(run.call_args_list[1].args[0], ["/custom/rustc", "--print", "sysroot"])


if __name__ == "__main__":
    unittest.main()
