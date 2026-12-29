"""Review the selected task's manual handoff."""

from __future__ import annotations

from heap_handoff import dispatch


def main(argv: list[str]) -> int:
    return dispatch(argv, write=False)
