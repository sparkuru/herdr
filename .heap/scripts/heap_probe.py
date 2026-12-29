"""Read-only installed project probe."""

from __future__ import annotations

import argparse
import json

from common.project_identity import probe


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="heap probe", allow_abbrev=False)
    parser.add_argument("--json", action="store_true", help="JSON is the default")
    parser.add_argument("--host", default="")
    parser.add_argument("--session", default="")
    args = parser.parse_args(argv)
    print(json.dumps(probe(host=args.host, session=args.session).public()))
    return 0
