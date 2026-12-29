"""Bounded human-readable project and checkout context."""

from __future__ import annotations

from pathlib import Path
import re

from .context_files import discover_context, read_context

_LIMIT = 2048


def _paragraph(text: str) -> str:
    """Skip Markdown titles and flatten the first paragraph to a printable line."""
    parts: list[str] = []
    for raw in text.splitlines():
        line = "".join(c if c.isprintable() else " " for c in raw).strip()
        if not line or re.match(r"^#{1,6}(?:\s|$)", line):
            if parts:
                break
            continue
        parts.append(" ".join(line.split()))
    return " ".join(parts) or "(not set)"


def _clip(text: str, budget: int) -> str:
    data = text.encode("utf-8")
    if len(data) <= budget:
        return text
    if budget < 3:
        return ""
    return data[:budget - 3].decode("utf-8", errors="ignore") + "…"


def render_context_summary(root: Path) -> str:
    """Keep source-specific commands intact even when several summaries are long."""
    lines = ["## PROJECT CONTEXT"]
    excerpts: dict[int, str] = {}
    for kind in ("PROJECT", "WORKSPACE", "AGENTS"):
        try:
            files = [f for f in discover_context(root, kind) if f.status != "missing"]
        except (OSError, ValueError):
            lines.append(f"{kind}: unavailable (check heap probe)")
            continue
        if not files:
            lines.append(f"{kind}: (not set)")
            continue

        digests = [f.digest for f in files if f.available]
        if len(digests) > 1:
            if len(set(digests)) == 1:
                lines.append(f"{kind} sources are identical.")
            else:
                lines.append(f"{kind} sources differ. Review conflicts with the user.")
        if kind == "AGENTS":
            lines.append("Read applicable trusted instructions before implementation. Keep native precedence.")

        for file in files:
            label = f"{kind} [{file.source}, {file.scope}]"
            path = file.logical_path
            command = f"heap context show {kind.lower()} --source {path}"
            if not file.available:
                lines.append(f"{label} unreadable: {command}")
                continue
            try:
                if kind != "AGENTS":
                    excerpt = _paragraph(read_context(root, kind, path))
                    excerpts[len(lines)] = excerpt
                    lines.append(f"{label} ")
                    lines.append(f"  {command}")
                    continue
                if path == "AGENTS.md":
                    # Markers describe structure only, never ownership or trust.
                    body = read_context(root, kind, path)
                    if "<!-- HEAP:START -->" in body and "<!-- HEAP:END -->" in body:
                        label += " (includes Heap block)"
            except (OSError, ValueError):
                label += " unreadable"
            lines.append(f"{label}: {command}")

    # Reserve all labels and commands first. Short excerpts release their
    # unused share to longer ones, independent of discovery order.
    remaining = _LIMIT - len("\n".join(lines).encode("utf-8"))
    count = len(excerpts)
    for index in sorted(excerpts, key=lambda i: len(excerpts[i].encode("utf-8"))):
        excerpt = _clip(excerpts[index], remaining // count)
        lines[index] += excerpt
        remaining -= len(excerpt.encode("utf-8"))
        count -= 1
    return _clip("\n".join(lines), _LIMIT)
