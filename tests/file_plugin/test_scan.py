"""Integration coverage for the files plugin's worker against disposable worktrees."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "examples/plugins/files"))
import scan


class ScanTests(unittest.TestCase):
    def setUp(self) -> None:
        """Keep all file and Git writes in a fresh temporary directory."""
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.repo = self.root / "repo"
        self.repo.mkdir()

    def git(self, *args: str) -> None:
        """Run a fixture command independently of the user's Git configuration."""
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        subprocess.run(
            ["git", "-c", "user.name=Test", "-c", "user.email=test@example.org", *args],
            env=env, cwd=self.repo, capture_output=True, check=True,
        )

    def test_lazy_folders_empty_error_and_symlink_loop(self) -> None:
        """Collapsed folders are never opened and links never recurse."""
        folder = self.root / ".hidden"
        folder.mkdir()
        link = self.root / "loop"
        link.symlink_to(self.root, target_is_directory=True)
        with patch("scan.os.scandir", wraps=os.scandir) as listing:
            result = scan.scan(self.root, frozenset({link}))
            listing.assert_called_once_with(self.root)
        self.assertIsNotNone(result.git_error)
        self.assertEqual([row.path for row in result.rows], [folder, self.repo, link])
        self.assertTrue(result.rows[-1].symlink)
        self.assertFalse(result.rows[-1].directory)
        rows = scan.scan(self.root, frozenset({folder})).rows
        self.assertEqual(rows[1].depth, 1)
        self.assertIn("empty", rows[1].error)
        with patch("scan.os.scandir", side_effect=PermissionError(13, "Permission denied")):
            self.assertIn("Permission denied", scan.scan(folder, frozenset()).rows[0].error)
        folder.rmdir()
        self.assertTrue(scan.scan(folder, frozenset()).rows[0].error)

    def test_missing_git_and_large_directory(self) -> None:
        """Unavailability and limits don't turn the file tree into an empty result."""
        for name in ("one", "two", "three"):
            (self.repo / name).touch()
        with patch.dict(os.environ, PATH=""), patch("scan.MAX_ENTRIES", 2):
            result = scan.scan(self.repo, frozenset())
        self.assertIn("unavailable", result.git_error)
        self.assertEqual(len(result.rows), 3)
        self.assertIn("limit", result.rows[-1].error)

    def test_porcelain_worktree_and_subdirectory(self) -> None:
        """Both columns, absolute paths and the selected worktree survive refresh."""
        self.git("init", "-q")
        sub = self.repo / "source"
        sub.mkdir()
        mixed = sub / "a\nfile"
        mixed.write_text("original")
        deleted = self.repo / "gone"
        deleted.touch()
        old = self.repo / "before"
        old.write_text("rename")
        (sub / ".gitignore").write_text("build/\n")
        self.git("add", ".")
        self.git("commit", "-qm", "initial")
        linked = self.root / "linked worktree"
        self.git("worktree", "add", "--detach", str(linked))
        self.git("mv", "before", "after")
        mixed.write_text("staged")
        self.git("add", ".")
        mixed.write_text("modified again")
        deleted.unlink()
        new = sub / "new file"
        new.touch()
        ignored = sub / "build"
        ignored.mkdir()
        (ignored / "output").touch()
        index = self.repo / ".git/index"
        stamp = index.stat().st_mtime_ns
        result = scan.scan(sub, frozenset())
        self.assertIsNone(result.git_error)
        self.assertEqual(result.repo, self.repo)
        self.assertEqual(result.changes, {
            mixed: "MM", deleted: " D", new: "??", self.repo / "after": "R ",
        })
        self.assertEqual(index.stat().st_mtime_ns, stamp)
        self.assertEqual({row.path for row in result.rows}, {mixed, new, ignored, sub / ".gitignore"})
        alias = self.root / "alias"
        alias.symlink_to(sub, target_is_directory=True)
        aliased = scan.scan(alias, frozenset())
        self.assertEqual(aliased.status(alias / mixed.name), "MM")
        self.assertEqual(aliased.status(alias / ".gitignore"), "  ")
        # A collapsed folder advertises changes in its descendants without
        # opening the folder. A sibling with a matching prefix stays clean.
        sibling = self.repo / "source-extra"
        sibling.mkdir()
        collapsed = scan.scan(self.repo, frozenset())
        self.assertNotEqual(collapsed.status(sub), "  ")
        self.assertEqual(collapsed.status(sibling), "  ")
        self.assertNotIn(mixed, [row.path for row in collapsed.rows])
        self.git("restore", "--staged", "--worktree", "source")
        new.unlink()
        self.assertEqual(scan.scan(self.repo, frozenset()).status(sub), "  ")
        other = linked / "other"
        other.touch()
        with patch.dict(os.environ, GIT_DIR=str(self.repo / ".git"), GIT_WORK_TREE=str(self.repo)):
            result = scan.scan(linked, frozenset())
        self.assertEqual(result.repo, linked)
        self.assertEqual(result.changes, {other: "??"})
        other.unlink()
        self.assertEqual(scan.scan(linked, frozenset()).changes, {})

    def test_oversized_and_slow_git(self) -> None:
        """A child cannot keep a worker blocked or stream unlimited output."""
        fake = self.root / "git"
        fake.write_text("#!/bin/sh\nprintf '123456789'\nexec /bin/sleep 30\n")
        fake.chmod(0o700)
        with patch.dict(os.environ, PATH=str(self.root)), patch("scan.GIT_TIMEOUT", 0.5):
            with patch("scan.MAX_GIT_BYTES", 8):
                self.assertIn("limit", scan.scan(self.repo, frozenset()).git_error)
            self.assertIn("timed out", scan.scan(self.repo, frozenset()).git_error)
