"""Exercise the file panel's context handoff and real PTY protocol."""

from __future__ import annotations

import base64
import io
import json
import os
import pty
import re
import select
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import Future, ThreadPoolExecutor
from pathlib import Path
from unittest.mock import Mock, patch

PLUGIN = Path(__file__).resolve().parents[2] / "examples/plugins/files"
sys.path.insert(0, str(PLUGIN))
from browser import Browser, Selection, git_items
from files import draw, handle, item_line, mouse
from scan import Row, Snapshot


class BrowserTests(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.state = Path(tmp.name)
        self.a, self.b = self.state / "a", self.state / "b"
        self.a.mkdir()
        self.b.mkdir()
        self.ctx = dict(version=1, endpoint="local", revision=1, visible=True,
                        workspace_id="w1", workspace_key="a" * 64, tab_id="t1",
                        first_pane_id="p1", cwd=str(self.a), cols=40, rows=12)

    def test_pin_follows_space_across_tabs_and_restart_only_with_identity(self) -> None:
        with ThreadPoolExecutor(1) as pool:
            first = Browser(self.state, pool)
            first.apply(self.ctx)
            first.set_pin(self.b)
            second = Browser(self.state, pool)
            second.apply(dict(self.ctx, tab_id="t2"))
            self.assertEqual(second.root, self.b)
            second.apply(dict(self.ctx, revision=2, workspace_key="b" * 64))
            self.assertEqual(second.root, self.a)
            second.apply(dict(self.ctx, revision=3, workspace_key=None))
            second.set_pin(self.b)
            self.assertIsNone(second.pin)
            second.apply(dict(self.ctx, revision=4))
            second.set_pin(None)
            first.tick(10)
            self.assertEqual(first.root, self.a)

    def test_slow_scan_cannot_replace_new_tab_or_hidden_selection(self) -> None:
        pool = Mock()
        late, current = Future(), Future()
        pool.submit.side_effect = [late, current]
        panel = Browser(self.state, pool)
        panel.apply(self.ctx)
        panel.tick(1)
        panel.apply(dict(self.ctx, revision=2, tab_id="t2", cwd=str(self.b)))
        late.set_result(Snapshot([Row(self.a / "old", 0, False)], {}))
        panel.tick(2)
        self.assertIsNone(panel.selection)
        current.set_result(Snapshot([Row(self.b / "new", 0, False)], {}))
        panel.tick(3)
        self.assertEqual(panel.selection, Selection(2, self.b, self.b / "new"))
        panel.apply(dict(self.ctx, revision=3, visible=False))
        panel.tick(20)
        self.assertIsNone(panel.selection)
        self.assertEqual(pool.submit.call_count, 2)

    def test_pin_after_tab_switch_uses_displayed_root_even_when_first_row_is_old_cwd(self) -> None:
        panel = Browser(self.state, Mock())
        panel.apply(self.ctx)
        panel.apply(dict(self.ctx, revision=2, tab_id="t2", first_pane_id="p2",
                         cwd=str(self.state), cols=28))
        panel.snapshot = Snapshot([Row(self.a, 0, True)], {})
        panel.rebuild()
        self.assertEqual(panel.items[0].path, self.a)
        mouse(panel, 0, 24, 1)
        self.assertEqual(panel.pin, self.state)
        panel.apply(dict(self.ctx, revision=3))
        self.assertEqual(panel.root, self.state)
        mouse(panel, 0, 36, 1)
        self.assertEqual(panel.root, self.a)

    def test_pin_switches_git_worktree_and_unpin_returns_to_pane(self) -> None:
        for root, name in ((self.a, "first"), (self.b, "second")):
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            (root / name).touch()
        with ThreadPoolExecutor(1) as pool:
            panel = Browser(self.state, pool)
            panel.apply(self.ctx)
            panel.set_git(True)
            for pin, expected in [(self.b, "second"), (None, "first")]:
                panel.set_pin(pin)
                panel.tick(1)
                pool.submit(lambda: None).result(timeout=10)
                panel.tick(1.1)
                self.assertEqual([i.path.name for i in panel.items if i.path], [expected])

    def test_git_groups_keep_both_sides_of_same_path(self) -> None:
        changes = {self.a: "MM", self.b: "??"}
        items = git_items(Snapshot([], changes, repo=self.state))
        self.assertEqual([(i.path, i.group) for i in items if i.path],
                         [(self.a, "Staged"), (self.a, "Changes"), (self.b, "Changes")])

    def test_tree_keeps_right_aligned_badges_under_unicode_and_resize(self) -> None:
        panel = Browser(self.state, Mock())
        panel.apply(self.ctx)
        folder = self.a / "nested"
        leaf = folder / "a\x1b中文-long-name.py"
        panel.snapshot = Snapshot([Row(folder, 0, True), Row(leaf, 1, False)], {leaf: "MM"},
                                  folder_changes={folder: "MM"})
        panel.expanded.add(folder)
        panel.rebuild()
        parent, file = panel.items
        self.assertIn("\x1b[3;16H●", item_line(parent, 3, 16, True, False))
        narrow = item_line(file, 4, 16, False, True)
        self.assertIn("│", narrow)
        self.assertIn("a?中文…", narrow)
        self.assertIn("\x1b[4;15HMM", narrow)
        self.assertNotIn("a\x1b", narrow)
        wide = item_line(file, 4, 40, False, True)
        self.assertIn("a?中文-long-name.py", wide)
        self.assertIn("\x1b[4;39HMM", wide)

    def test_collapse_all_drops_deep_expansions_and_invalidates_inflight_work(self) -> None:
        panel = Browser(self.state, Mock())
        panel.apply(self.ctx)
        panel.expanded.update([self.a / "src", self.a / "src/api", self.a / "docs"])
        panel.cursor = panel.offset = 20
        generation = panel.generation
        panel.key("c")
        self.assertFalse(panel.expanded)
        self.assertEqual(panel.cursor, 0)
        self.assertEqual(panel.offset, 0)
        self.assertGreater(panel.generation, generation)

    def test_toolbar_clicks_follow_rendered_buttons_after_pin_resize_and_git_switch(self) -> None:
        panel = Browser(self.state, Mock())
        panel.apply(self.ctx)

        def click(label: str) -> None:
            with patch("sys.stdout", new_callable=io.StringIO) as stream:
                draw(panel, False)
            raw = stream.getvalue().split("\x1b[1;1H", 1)[1]
            text = re.sub(r"\x1b\[[0-9;]*m", "", raw).split("\x1b", 1)[0]
            self.assertLessEqual(len(text), panel.context["cols"])
            x = text.index(label) + len(label)
            handle(panel, f"\x1b[<0;{x};1M", False)

        # A stale click must not overwrite a pin saved by another client.
        other = Browser(self.state, Mock())
        other.apply(self.ctx)
        other.set_pin(self.b)
        click("◇")
        self.assertEqual(panel.pin, self.b)
        click("◆")
        click("◇")
        self.assertEqual(panel.pin, self.a)
        click("[Git]")
        click("Git")
        click("  ")
        self.assertTrue(panel.git)
        self.assertEqual(panel.pin, self.a)
        click("◆")
        self.assertIsNone(panel.pin)
        click("Files")
        self.assertFalse(panel.git)
        panel.context.update(cols=10, rows=4)
        generation = panel.generation
        for key in "fgpur":
            panel.key(key)
        self.assertEqual(panel.generation, generation)
        self.assertFalse(panel.git)
        self.assertIsNone(panel.pin)
        click("↻")
        self.assertGreater(panel.generation, generation)
        mouse(panel, 0, 2, 2)
        self.assertEqual(panel.prompt, "")
        mouse(panel, 0, 2, 4)
        self.assertIsNone(panel.pin)

    def test_live_pty_mouse_refresh_auto_refresh_and_context_ack(self) -> None:
        child = self.a / ".hidden"
        child.mkdir()
        (child / "nested").touch()
        context = self.state / "context"
        context.write_text(json.dumps(self.ctx))
        env = dict(os.environ, HERDR_PLUGIN_CONTEXT_PATH=str(context),
                   HERDR_PLUGIN_STATE_DIR=str(self.state))
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        process = subprocess.Popen([sys.executable, "-B", str(PLUGIN / "files.py")],
                                   stdin=slave, stdout=slave, stderr=slave, env=env)
        os.close(slave)
        self.addCleanup(process.wait)
        self.addCleanup(process.kill)

        output = bytearray()

        def expect(needle: bytes) -> None:
            deadline = time.monotonic() + 5
            while needle not in output:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                    self.fail(f"Missing {needle!r} in {output[-1000:]!r}")
                output.extend(os.read(master, 8192))
            offset = output.index(needle)
            del output[offset:offset + len(needle)]

        expect(b"herdr-context-ack-v1;1")
        expect(b".hidden")
        output.clear()
        os.write(master, b"\x1b[<0;6;3M")
        expect(b"nested")
        os.write(master, b"\x1b[<0;6;4M")
        marker = b"herdr-preview-v1;1;" + base64.b64encode(os.fsencode(child / "nested")) + b"\x07"
        expect(marker)
        os.write(master, b"\r")
        expect(marker)
        os.write(master, b"P")
        expect(b"herdr-preview-v1;1;\x07")
        os.write(master, b"\x1b\r")
        expect(marker)
        (self.a / "automatic").touch()
        expect(b"automatic")
        (self.a / "manual").touch()
        os.write(master, b"\x1b[<0;39;1M")
        expect(b"manual")
        os.write(master, b"\x1b[<0;10;1M")
        expect(b"No Git worktree")
        (self.b / "switched").touch()
        context.write_text(json.dumps(dict(self.ctx, revision=2, cols=22, cwd=str(self.b))))
        expect(b"herdr-preview-v1;2;\x07")
        expect(b"herdr-context-ack-v1;2")
        output.clear()
        os.write(master, b"\x1b[<0;2;1M")
        expect(b"switched")
        os.write(master, b"P../a")
        expect(b"../a")
        output.clear()
        context.write_text(json.dumps(dict(self.ctx, revision=3, rows=2, cols=10, cwd=str(self.b))))
        expect(b"herdr-context-ack-v1;3")
        os.write(master, b"\r")
        expect(b".hidd")
        output.clear()
        context.write_text(json.dumps(dict(self.ctx, revision=4, workspace_key="b" * 64,
                                           cwd=str(self.b))))
        os.write(master, b"\x1b[<0;36;1M")
        expect(b"herdr-context-ack-v1;4")
        expect("◆".encode())
        self.assertEqual(json.loads((self.state / ("pin-" + "b" * 64 + ".json")).read_text()),
                         str(self.b))
        self.assertTrue((self.state / ("pin-" + "a" * 64 + ".json")).exists())
        os.write(master, b"q")
        self.assertEqual(process.wait(timeout=5), 0)
