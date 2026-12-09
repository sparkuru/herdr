"""Regression tests for release dependency notice provenance and paths."""

from __future__ import annotations

import hashlib
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

from scripts import release_licenses as licenses


class LicenseInventoryTests(unittest.TestCase):
    """Exercise the package inventory without building or fetching crates."""

    def setUp(self) -> None:
        """Create an isolated Cargo source and cache layout."""
        self.temp = tempfile.TemporaryDirectory(prefix="herdr-license-test-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.registry = self.root / "registry"
        self.stage = self.root / "stage"
        self.stage.mkdir()
        self.source = "registry+https://example.invalid/index"

    def package(self, version: str, files: dict[str, bytes]) -> tuple[dict, dict]:
        """Write a synthetic locked crate and its matching unpacked source."""
        name = "fixture"
        source = self.registry / "src" / "index" / f"{name}-{version}"
        source.mkdir(parents=True)
        (source / "Cargo.toml").write_text(
            "[package]\nname = 'fixture'\n", encoding="utf-8"
        )
        cache = self.registry / "cache" / "index"
        cache.mkdir(parents=True, exist_ok=True)
        archive = cache / f"{name}-{version}.crate"
        with tarfile.open(archive, "w:gz") as tar:
            for filename, data in files.items():
                local = source / filename
                local.parent.mkdir(parents=True, exist_ok=True)
                local.write_bytes(data)
                info = tarfile.TarInfo(f"{name}-{version}/{filename}")
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        package = {
            "name": name,
            "version": version,
            "id": f"{self.source}#{name}@{version}",
            "source": self.source,
            "license": "MIT",
            "license_file": None,
            "manifest_path": str(source / "Cargo.toml"),
            "repository": None,
        }
        return package, {
            "name": name,
            "version": version,
            "source": self.source,
            "checksum": checksum,
        }

    def test_multiple_versions_copy_their_own_locked_texts(self) -> None:
        """Two versions of a crate must not overwrite one another's licenses."""
        first, first_lock = self.package(
            "1.0.0",
            {
                "LICENSE": b"first license\n",
                "NOTICE": b"first notice\n",
                "src/data/LICENSE-UNICODE": b"unicode terms\n",
            },
        )
        second, second_lock = self.package(
            "2.0.0", {"LICENSE-MIT": b"second license\n"}
        )
        locked = {
            (p["name"], p["version"], p["source"]): p for p in (first_lock, second_lock)
        }
        entries = licenses.cargo_inventory(
            self.root, self.stage, [first, second], locked, self.root
        )
        self.assertEqual([entry["version"] for entry in entries], ["1.0.0", "2.0.0"])
        files = [
            self.stage / notice["path"]
            for entry in entries
            for notice in entry["notices"]
        ]
        self.assertEqual(
            {file.read_bytes() for file in files},
            {
                b"first license\n",
                b"first notice\n",
                b"unicode terms\n",
                b"second license\n",
            },
        )
        self.assertEqual(len({file.parent for file in files}), 2)

    def test_declared_nested_license_is_copied(self) -> None:
        """A declared license-file need not use a standard filename."""
        package, lock = self.package("1.0.0", {"legal/terms.txt": b"declared terms\n"})
        package["license_file"] = str(
            Path(package["manifest_path"]).parent / "legal/terms.txt"
        )
        locked = {(package["name"], package["version"], package["source"]): lock}
        entries = licenses.cargo_inventory(
            self.root, self.stage, [package], locked, self.root
        )
        notice = entries[0]["notices"][0]
        self.assertEqual(
            (self.stage / notice["path"]).read_bytes(), b"declared terms\n"
        )

    def test_missing_notice_fails_with_package_identity(self) -> None:
        """A dependency with no verified notice must not disappear silently."""
        package, lock = self.package("1.0.0", {"README.md": b"fixture"})
        locked = {(package["name"], package["version"], package["source"]): lock}
        with self.assertRaisesRegex(
            licenses.InventoryError, "missing license material for fixture 1.0.0"
        ):
            licenses.cargo_inventory(
                self.root, self.stage, [package], locked, self.root
            )

    def test_lock_checksum_mismatch_fails(self) -> None:
        """An archive whose checksum differs from Cargo.lock is rejected."""
        package, _ = self.package("1.0.0", {"LICENSE": b"license"})
        with self.assertRaisesRegex(
            licenses.InventoryError, "Cargo.lock checksum mismatch"
        ):
            licenses.registry_archive(package, "0" * 64)

    def test_unpacked_license_must_match_locked_archive(self) -> None:
        """A modified source notice cannot be substituted for locked material."""
        package, lock = self.package("1.0.0", {"LICENSE": b"original"})
        (Path(package["manifest_path"]).parent / "LICENSE").write_bytes(b"changed")
        archive = licenses.registry_archive(package, lock["checksum"])
        with self.assertRaisesRegex(
            licenses.InventoryError, "differs from locked archive"
        ):
            licenses.tar_notices(package, archive)

    def test_license_file_cannot_escape_package_root(self) -> None:
        """Cargo license paths cannot use parent traversal to read other files."""
        package, lock = self.package("1.0.0", {"LICENSE": b"license"})
        package["license_file"] = str(
            Path(package["manifest_path"]).parent / "../outside"
        )
        archive = licenses.registry_archive(package, lock["checksum"])
        with self.assertRaisesRegex(licenses.InventoryError, "unsafe notice path"):
            licenses.tar_notices(package, archive)

    def test_symlink_cannot_escape_package_root(self) -> None:
        """A license symlink to an unrelated file is rejected."""
        package, lock = self.package("1.0.0", {"LICENSE": b"license"})
        path = Path(package["manifest_path"]).parent / "LICENSE"
        path.unlink()
        outside = self.root / "outside"
        outside.write_bytes(b"license")
        path.symlink_to(outside)
        archive = licenses.registry_archive(package, lock["checksum"])
        with self.assertRaisesRegex(
            licenses.InventoryError, "cannot safely read notice"
        ):
            licenses.tar_notices(package, archive)

    def test_notice_paths_reject_traversal_and_absolute_paths(self) -> None:
        """Both POSIX and Windows-style escape attempts are rejected."""
        for path in (
            "../license",
            "/etc/license",
            "nested/../../license",
            "nested\\license",
            "C:/license",
        ):
            with self.subTest(path=path):
                with self.assertRaises(licenses.InventoryError):
                    licenses.safe_relative(path)

    def test_tree_ambiguity_selects_all_matching_sources(self) -> None:
        """Source-ambiguous name/version pairs remain a conservative superset."""
        metadata = {
            "workspace_root": str(self.root),
            "resolve": {"root": "root-id"},
            "packages": [
                {"id": "root-id", "name": "herdr", "version": "1.0.0"},
                {"id": "registry-a", "name": "fixture", "version": "2.0.0"},
                {"id": "registry-b", "name": "fixture", "version": "2.0.0"},
            ],
        }
        selected = licenses.selected_packages(
            metadata, "herdr v1.0.0\nfixture v2.0.0\n", self.root
        )
        self.assertEqual(
            {item["id"] for item in selected}, {"root-id", "registry-a", "registry-b"}
        )

    def test_fallback_requires_exact_recorded_commit(self) -> None:
        """Pinned upstream text may not be reused for a different source commit."""
        package = {"name": "ratatui", "version": "0.30.0", "license": "MIT"}
        self.assertEqual(
            licenses.fallback_notices(
                licenses.PROJECT_ROOT, package, "different", self.root
            ),
            [],
        )
        notices = licenses.fallback_notices(
            licenses.PROJECT_ROOT, package, licenses.RATATUI_COMMIT, self.root
        )
        self.assertIn(b"The Ratatui Developers", notices[0][1])
        self.assertIn(licenses.RATATUI_COMMIT, notices[0][2])


if __name__ == "__main__":
    unittest.main()
