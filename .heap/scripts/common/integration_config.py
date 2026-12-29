"""Manage standalone plugins and edit JSON/JSONC without reserializing user settings."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re

from heap_runtime import Binding, runtime
from .identity_files import require
from .identity_registry import unique
from .integration_store import commit

TOKEN = re.compile(r'"(?:\\.|[^"\\])*"|//[^\r\n]*|/\*.*?\*/', re.S)
DECODER = json.JSONDecoder(object_pairs_hook=unique)


def mask(match: re.Match) -> str:
    value = match.group()
    return value if value.startswith('"') else " " * len(value)


class Document:
    """Keep offsets into the original text, including comments and newlines."""

    def __init__(self, source: str):
        self.source = source
        self.clean = TOKEN.sub(mask, source)
        self.clean = re.sub(r",(?=\s*[}\]])", " ", self.clean)
        self.data = DECODER.decode(self.clean)
        require(isinstance(self.data, dict))

    def skip(self, offset: int) -> int:
        return len(self.clean) - len(self.clean[offset:].lstrip())

    def locate(self, keys: tuple) -> tuple[int, int, int, int]:
        """Member start, value start, end, preceding separator."""
        start = self.skip(0)
        member = previous = start
        end = len(self.clean.rstrip())
        for key in keys:
            obj = self.clean[start] == "{"
            cursor = start + 1
            index = 0
            while True:
                previous = cursor - 1
                member = start = self.skip(cursor)
                name = index
                if obj:
                    name, colon = DECODER.raw_decode(self.clean, member)
                    start = self.skip(self.skip(colon) + 1)
                _, end = DECODER.raw_decode(self.clean, start)
                if name == key:
                    break
                cursor = self.skip(end) + 1
                index += 1
        return member, start, end, previous

    def add(self, parent: tuple, key: str | None, value: object) -> Document:
        _, start, end, _ = self.locate(parent)
        item = json.dumps(value)
        if key is not None:
            item = json.dumps(key) + ":" + item
        if self.skip(start + 1) != end - 1:
            item += ","
        return Document(self.source[:start + 1] + item + self.source[start + 1:])

    def remove(self, keys: tuple) -> Document:
        member, _, end, previous = self.locate(keys)
        # Never silently discard comments inserted inside an owned group.
        require(self.source[member:end] == self.clean[member:end])
        after = self.skip(end)
        tail = self.source[end:]
        if self.clean[after] == "," or self.source[after] == ",":
            tail = self.source[end:after] + self.source[after + 1:]
        elif self.clean[previous] == ",":
            return Document(self.source[:previous] + self.source[previous + 1:member] + tail)
        return Document(self.source[:member] + tail)


def merge(doc: Document, events: list, old: dict | None, command: str | None) -> tuple[Document, list]:
    """Require a complete exact match to the receipt before changing any group."""
    hooks = doc.data.get("hooks", {})
    require(isinstance(hooks, dict))
    positions = {}
    for event, groups in hooks.items():
        require(isinstance(groups, list))
        for i, group in enumerate(groups):
            require(isinstance(group, dict))
            handlers = group.get("hooks", [])
            require(isinstance(handlers, list))
            for handler in handlers:
                require(isinstance(handler, dict))
                if "--distribution integration hook" in str(handler.get("command", "")):
                    require(old and event in events and event not in positions)
                    require(group == block(old["command"]))
                    positions[event] = i
    if old:
        require(set(positions) == set(events))
        created = old["created"]
        if command == old["command"]:
            return doc, created
        for event, index in positions.items():
            keys = ("hooks", event, index)
            if command:
                # The exact group shape was verified above. Preserve even
                # comments and whitespace inside it when changing owners.
                _, start, end, _ = doc.locate((*keys, "hooks", 0, "command"))
                doc = Document(doc.source[:start] + json.dumps(command) + doc.source[end:])
            else:
                doc = doc.remove(keys)
                if event in created and not doc.data["hooks"][event]:
                    doc = doc.remove(("hooks", event))
        if not command and "hooks" in created and not doc.data["hooks"]:
            doc = doc.remove(("hooks",))
        return doc, created

    created = []
    if command:
        if "hooks" not in doc.data:
            doc = doc.add((), "hooks", {})
            created.append("hooks")
        for event in events:
            if event not in hooks:
                doc = doc.add(("hooks",), event, [])
                created.append(event)
            doc = doc.add(("hooks", event), None, block(command))
    return doc, created


def block(command: str) -> dict:
    return {"hooks": [{"type": "command", "command": command}]}


OPENCODE_DISABLE = {
    "HEAP_INTEGRATION_DISABLE": "1",
    "HEAP_DISABLE_HOOKS": "1",
    "HEAP_HOOKS": "0",
    "TRELLIS_DISABLE_HOOKS": "1",
    "TRELLIS_HOOKS": "0",
    "OPENCODE_NON_INTERACTIVE": "1",
}


# OpenCode v2 mutates request slots and tool inputs. Never change process.env
# or the original user message, which may also be held by the transcript.
PLUGIN = r"""
import { execFile } from "node:child_process"
import { isAbsolute, resolve } from "node:path"

const disable = __DISABLE__
function hooksDisabled() {
  return Object.entries(disable).some(([key, value]) => process.env[key] === value)
}

// Match templates/opencode/lib/trellis-context.js without loading project code.
function isTrellisSubagent(event) {
  const agent = typeof event?.agent === "string" ? event.agent.trim() : ""
  return /^(?:[A-Za-z0-9_.-]+[/:])?(?:heap|trellis)-(implement|check|research)$/.test(agent)
}

export default {
  id: "heap-private",
  async setup(ctx) {
    const root = ctx?.location?.directory
    if (!root || !isAbsolute(root) || !ctx.session?.hook || !ctx.tool?.hook) return
    async function read(session, name, cwd) {
      // Keep opencode_ + native ID unchanged by the 160-character Python sanitizer.
      if (typeof session !== "string" || !/^ses_[A-Za-z0-9]{1,147}$/.test(session)) return
      try {
        const [python, ...args] = __COMMAND__
        const env = {PATH: "/usr/bin:/bin"}
        for (const key of ["HOME", "XDG_CONFIG_HOME", ...Object.keys(disable)]) {
          if (process.env[key] !== undefined) env[key] = process.env[key]
        }
        if (!env.HOME || !isAbsolute(env.HOME)) return
        const raw = await new Promise((done, reject) => {
          const child = execFile(python, args, {
            env,
            cwd, timeout: 8000, maxBuffer: 8192, encoding: "utf8",
          }, (err, stdout) => err ? reject(err) : done(stdout))
          child.stdin.on("error", reject)
          child.stdin.end(JSON.stringify({cwd, session_id: session, hook_event_name: name}))
        })
        return JSON.parse(raw).hookSpecificOutput.additionalContext
      } catch { return }
    }
    await ctx.session.hook("context", async event => {
      if (hooksDisabled() || isTrellisSubagent(event)) return
      const messages = event?.messages
      if (!Array.isArray(messages)) return
      const i = messages.findLastIndex(m => m?.role === "user")
      if (i < 0) return
      const user = messages[i]
      const parts = typeof user.content === "string"
        ? [{ type: "text", text: user.content }] : user.content
      if (!Array.isArray(parts)) return
      const content = parts.filter(p => !p?.metadata?.heap?.heapPrivate && !p?.metadata?.trellis?.heapPrivate)
      const text = await read(event.sessionID, "context", root)
      if (text) content.unshift({type: "text", text, metadata: {heap: {heapPrivate: true}}})
      if (text || content.length !== parts.length) messages[i] = {...user, content}
    })
    await ctx.tool.hook("execute.before", async event => {
      if (hooksDisabled() || event?.tool !== "shell" || !event.input) return
      const args = event.input
      const key = typeof args.command === "string" ? "command" : "cmd"
      if (typeof args[key] !== "string") return
      const session = event.sessionID
      const dir = args.workdir ?? args.cwd ?? "."
      if (typeof dir !== "string" || !await read(session, "execute.before", resolve(root, dir))) return
      args[key] = "export HEAP_CONTEXT_ID='opencode_" +
        session + "'; " + args[key]
    })
  },
}
"""


def manage_opencode(path: Path, before: tuple, receipt: Path, record: tuple, old: dict | None,
           selected: Binding, action: str) -> tuple[bool, bool, bool]:
    args = ["integration", "hook", "opencode"]
    command = [*runtime(selected.entry), *args]
    source = PLUGIN.replace("__DISABLE__", json.dumps(OPENCODE_DISABLE))
    source = source.replace("__COMMAND__", json.dumps(command))
    disabled = any(os.getenv(key) == value for key, value in OPENCODE_DISABLE.items())
    if old is None:
        require(before[0] is None)
    else:
        require(before[0] is not None and old["sha256"] ==
                hashlib.sha256(before[0].encode()).hexdigest())
    if action in ("doctor", "hook"):
        return bool(old), before[0] == source, disabled
    if old and not selected.installer:
        marker = "const [python, ...args] = "
        previous, _ = DECODER.raw_decode(before[0].partition(marker)[2])
        require(isinstance(previous, list))
        selected.check_previous(previous, args, action)
    if action == "uninstall":
        commit([(path, before, None), (receipt, record, None)], lambda: selected.recheck(action))
        return False, False, disabled
    owner = json.dumps(dict(path=str(path), events=["context", "execute.before"],
                            sha256=hashlib.sha256(source.encode()).hexdigest()))
    commit([(path, before, source), (receipt, record, owner)], lambda: selected.recheck(action))
    return True, True, disabled
