"""Exercise reporting failures against private copies of a completed full run."""

import argparse
import json
from pathlib import Path
import shutil
import tempfile

from devices import require, validate_run
from matrix import publish, summarize


def check(run):
    validate_run(run)
    row = summarize(run, "full")
    require(row["status"] == "passed", "Requires a successful full reset pair")
    with tempfile.TemporaryDirectory(dir=run, prefix="report-test-") as tmp:
        scratch = Path(tmp)
        matrix = scratch / "matrix"
        matrix.mkdir()
        entry = matrix / "full.json"
        shutil.copyfile(run / "matrix" / "full.json", entry)
        for archive in row["archives"]:
            shutil.copytree(run / archive, scratch / archive, symlinks=True)
        first, second = row["archives"]
        probe, = (scratch / second).glob("probe-*")
        bad = probe / "roundtrip.sha256"
        require(not bad.is_symlink(), "Expected private digest file")
        bad.write_text("0" * 64)
        require(summarize(scratch, "full")["status"] == "unknown", "Bad digest accepted")
        data = json.loads(entry.read_text())
        data.update(status="failed", reason="PRIVATE_DIAGNOSTIC")
        entry.write_text(json.dumps(data))
        (matrix / "host.json").write_text("{")
        require(not publish(scratch), "Incomplete matrix passed")
        raw = (matrix / "report.json").read_text()
        require("PRIVATE_DIAGNOSTIC" not in raw + (matrix / "report.md").read_text(),
                "Raw diagnostics leaked to a public report")
        report = json.loads(raw)
        full, = (item for item in report["results"] if item["profile"] == "full")
        require(full["status"] == "failed" and
                [a["archive"] for a in full["attempts"]] == [first],
                "Failed second attempt obscured first result")
        require(set(report["host"].values()) == {"unknown"}, "Bad host evidence accepted")
    print("Report checks passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    check(parser.parse_args().run)
