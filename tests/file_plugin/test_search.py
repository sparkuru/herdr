"""Verify search scoping, ripgrep semantics and the terminal interaction path."""

from __future__ import annotations

import io
import json
import os
import pty
import select
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import Future
from pathlib import Path
from threading import Event
from unittest.mock import Mock, patch

PLUGIN = Path(__file__).resolve().parents[2] / "examples/plugins/files"
sys.path.insert(0, str(PLUGIN))
from files import handle
from search import Search, draw, mouse
from search_worker import Hit, Results, search


class SearchTests(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.state = Path(tmp.name)
        self.root = self.state / "source"
        self.root.mkdir()
        self.ctx = dict(revision=1, workspace_key="a" * 64, cwd=str(self.root),
                        visible=True, cols=28, rows=10)

    @unittest.skipUnless(shutil.which("rg"), "ripgrep unavailable")
    def test_real_rg_case_word_regex_ignores_and_output_limit(self) -> None:
        filename = "test\nname"
        (self.root / filename).write_text("Quick quick\nquicker\nquick\n--quick\n")
        (self.root / ".ignore").write_text("skip\n")
        (self.root / "skip").write_text("quick")
        (self.root / ".git").mkdir()
        (self.root / ".git" / "HEAD").write_text("quick")
        (self.root / "link").symlink_to(self.root, target_is_directory=True)

        def run(query: str, case: bool = False, word: bool = False, regex: bool = False) -> Results:
            return search(self.root, query, case, word, regex, Event())

        result = run("QUICK")
        self.assertEqual(list(result.groups), [filename])
        self.assertEqual([hit.number for hit in result.groups[filename]], [1, 2, 3, 4])
        self.assertEqual(run("QUICK", case=True).count, 0)
        self.assertEqual(run("quick", word=True).count, 3)
        self.assertEqual(run("--quick").count, 1)
        self.assertEqual(run("^q.*k$", regex=True).count, 2)
        self.assertTrue(run("[", regex=True).notice)
        with patch("search_worker.MAX_LINES", 2):
            truncated = run("quick")
        self.assertEqual(truncated.count, 2)
        self.assertTrue(truncated.notice)

    def test_missing_rg_is_a_local_notice(self) -> None:
        with patch.dict(os.environ, PATH=str(self.state)):
            result = search(self.root, "query", False, False, False, Event())
        self.assertIn("ripgrep", result.notice)

    def test_tab_pin_and_hide_cancel_pending_results(self) -> None:
        pool = Mock()
        first, second = Future(), Future()
        pool.submit.side_effect = [first, second]
        panel = Search(self.state, pool)
        pin = self.state / "pinned"
        (self.state / ("pin-" + "a" * 64 + ".json")).write_text(json.dumps(str(pin)))
        panel.apply(self.ctx)
        handle(panel, "query", False, mouse)
        panel.tick(float("inf"))
        self.assertEqual(pool.submit.call_args.args[1], pin)
        cancel = pool.submit.call_args.args[-1]
        panel.apply(dict(self.ctx, revision=2, workspace_key="b" * 64))
        self.assertTrue(cancel.is_set())
        first.set_result(Results(notice="old"))
        panel.tick(float("inf"))
        self.assertEqual(pool.submit.call_args.args[1], self.root)
        self.assertNotIn("old", panel.summary())
        panel.apply(dict(self.ctx, revision=3, visible=False))
        self.assertTrue(pool.submit.call_args.args[-1].is_set())
        panel.tick(float("inf"))
        self.assertEqual(pool.submit.call_count, 2)

    def test_ctrl_c_clears_in_live_pty_and_accepts_another_query(self) -> None:
        context = self.state / "context"
        context.write_text(json.dumps(dict(self.ctx, version=1, endpoint="local")))
        env = dict(os.environ, HERDR_PLUGIN_CONTEXT_PATH=str(context),
                   HERDR_PLUGIN_STATE_DIR=str(self.state))
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        process = subprocess.Popen([sys.executable, "-B", str(PLUGIN / "search.py")],
                                   stdin=slave, stdout=slave, stderr=slave, env=env)
        os.close(slave)
        self.addCleanup(process.wait)
        self.addCleanup(process.kill)

        def expect(needle: bytes) -> None:
            output = bytearray()
            deadline = time.monotonic() + 5
            while needle not in output:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                    self.fail(f"Missing {needle!r} in {output[-1000:]!r}")
                output.extend(os.read(master, 8192))

        expect(b"herdr-context-ack-v1;1")
        os.write(master, b"old-query")
        expect(b"old-query")
        os.write(master, b"\x03")
        expect(b"Type to search")
        os.write(master, b"new-query")
        expect(b"new-query")

    def test_select_all_replaces_or_deletes_the_entire_query_and_click_cancels(self) -> None:
        panel = Search(self.state, Mock())
        panel.apply(self.ctx)
        handle(panel, "字" * 256 + "\x01replacement", False, mouse)
        self.assertEqual(panel.prompt, "replacement")
        handle(panel, "\x01\x1b[3~", False, mouse)
        self.assertEqual(panel.prompt, "")
        handle(panel, "abc\x01\x1b[<0;3;3MX", False, mouse)
        self.assertEqual(panel.prompt, "aXbc")
        handle(panel, "\x01\x7f", False, mouse)
        self.assertEqual(panel.prompt, "")

    def test_edit_toggle_resize_and_collapse_preserve_query_and_escape_output(self) -> None:
        panel = Search(self.state, Mock())
        panel.apply(self.ctx)
        handle(panel, "qery\x01\x1b[D\x1b[Cu\x05\x17\x12\x1b[<0;17;3M", False, mouse)
        self.assertEqual(panel.prompt, "query")
        self.assertEqual(panel.options, [True, True, True])
        panel.apply(dict(self.ctx, revision=2, cols=19))
        self.assertEqual(panel.prompt, "query")
        panel.results = Results({"a\x1b[2J": [Hit(24, "", "query", "\x1b]52;")]}, 1)
        panel.rebuild()
        with patch("sys.stdout", new_callable=io.StringIO) as stream:
            draw(panel, True)
        frame = stream.getvalue()
        self.assertIn("herdr-context-ack-v1;2", frame)
        self.assertNotIn("a\x1b[2J", frame)
        self.assertNotIn("\x1b]52;", frame)
        handle(panel, "\x1b[<0;2;6M", False, mouse)
        self.assertEqual(len(panel.rows), 1)
        handle(panel, "\x1b[<0;2;6M\x1b[B", False, mouse)
        self.assertEqual(panel.rows[panel.cursor][1].number, 24)
        handle(panel, "\x1b", True, mouse)
        self.assertEqual(panel.prompt, "")
        self.assertFalse(panel.rows)
