"""Interrupt one disposable probe after key copy and verify scoped reclamation."""

import argparse
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from devices import LABEL, call, create, destroy, require, validate_run, verify


def interrupt(run):
    validate_run(run)
    work = Path(tempfile.mkdtemp(prefix="interruption-", dir=run))
    (work / "herdr").hardlink_to(run / "herdr")
    sentinel = create(work / "empty")
    try:
        folder = work / "full"
        record = create(folder)
        try:
            with subprocess.Popen([sys.executable, Path(__file__).with_name("probe.py"),
                                   work, "full"]) as probe:
                try:
                    deadline = time.monotonic() + 45
                    while not list(folder.glob("probe-*/before.json")):
                        require(probe.poll() is None and time.monotonic() < deadline,
                                "Probe did not reach status")
                        time.sleep(.05)
                    probe.kill()
                    probe.wait()
                finally:
                    if probe.poll() is None:
                        probe.terminate()
            label = f"label={LABEL}.client={record['id']}"
            require(call("docker", "ps", "-aq", "--filter", label), "Expected orphan client")
        finally:
            destroy(folder, record)
        require(not call("docker", "ps", "-aq", "--filter", label), "Client survived cleanup")
        verify(work / "empty", sentinel)
    finally:
        destroy(work / "empty", sentinel)
    require(not list(work.glob("*/key")), "Device key survived cleanup")
    for name in ("empty", "full"):
        require(not call("docker", "ps", "-aq", "--filter", f"label={LABEL}={work / name}"),
                "Device survived cleanup")
    print("Interrupted probe reclaimed, sibling identity preserved", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    interrupt(parser.parse_args().run)
