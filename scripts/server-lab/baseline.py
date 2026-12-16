"""Run fresh Linux devices, retaining diagnostics and recycling each device."""

import argparse
import json
from pathlib import Path
import subprocess
import sys

from devices import BASELINE, PROFILES, call, require


def execute(run, profile):
    def device(action):
        output = call(sys.executable, Path(__file__).with_name("devices.py"),
                      action, run, profile)
        return json.loads(output)

    previous = None
    for _ in range(2 if profile == "full" else 1):
        record = device("create")
        try:
            if previous:
                require(previous["samples"] == record["samples"], "Sample drift after reset")
                require(previous["id"] != record["id"], "Expected a fresh device")
            subprocess.run([sys.executable, Path(__file__).with_name("probe.py"),
                            run, profile], check=True)
            previous = record
        finally:
            device("destroy")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--profile", choices=PROFILES)
    args = parser.parse_args()
    for profile in ([args.profile] if args.profile else BASELINE):
        execute(args.run, profile)
        print(f"{profile} passed", flush=True)


if __name__ == "__main__":
    main()
