from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[1]
INSTALLER = REPO_ROOT / "distribution" / "install.sh"


@unittest.skipUnless(os.name == "posix", "Unix installer requires a POSIX host")
class UnixInstallerTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory(prefix="herdr-installer-test-")
        self.root = Path(self.temp_dir.name)
        self.home = self.root / "home"
        self.bin_dir = self.root / "bin"
        self.home.mkdir()
        self.bin_dir.mkdir()
        for command in ("curl", "wget"):
            fake_command = self.bin_dir / command
            fake_command.write_text(
                '#!/bin/sh\n: > "$FAKE_NETWORK_MARKER"\nexit 1\n',
                encoding="utf-8",
            )
            fake_command.chmod(0o755)

    def tearDown(self) -> None:
        self.temp_dir.cleanup()

    def _run_installer(
        self, install_dir: Path | None, *, piped: bool = False
    ) -> subprocess.CompletedProcess[str]:
        env = {
            **os.environ,
            "HOME": str(self.home),
            "PATH": str(self.bin_dir),
            "FAKE_NETWORK_MARKER": str(self.root / "network-called"),
            "HERDR_MANIFEST_URL": "https://example.invalid/latest.json",
        }
        env.pop("HERDR_INSTALL_DIR", None)
        if install_dir is not None:
            env["HERDR_INSTALL_DIR"] = str(install_dir)
        return subprocess.run(
            ["/bin/sh", "-s"] if piped else ["/bin/sh", str(INSTALLER)],
            input=INSTALLER.read_text(encoding="utf-8") if piped else None,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )

    def test_rejection_preserves_existing_install_without_network(self) -> None:
        for explicit_dir in (False, True):
            with self.subTest(explicit_dir=explicit_dir):
                install_dir = (
                    self.root / "custom" if explicit_dir else self.home / ".local/bin"
                )
                install_dir.mkdir(parents=True, exist_ok=True)
                installed = install_dir / "herdr"
                installed.write_bytes(b"existing-fork-binary\n")

                result = self._run_installer(install_dir if explicit_dir else None)

                self.assertNotEqual(result.returncode, 0)
                self.assertIn("does not install upstream", result.stderr)
                self.assertIn("Build the fork from source", result.stderr)
                self.assertIn("github.com/sparkuru/herdr/releases", result.stderr)
                self.assertIn("docs/fork-release.md", result.stderr)
                self.assertEqual(installed.read_bytes(), b"existing-fork-binary\n")
                self.assertFalse((self.root / "network-called").exists())

    def test_piped_installer_does_not_create_install_dir(self) -> None:
        install_dir = self.root / "new-install"

        result = self._run_installer(install_dir, piped=True)

        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(install_dir.exists())
        self.assertFalse((self.root / "network-called").exists())


if __name__ == "__main__":
    unittest.main()
