#!/usr/bin/env python3
"""Run directly in an isolated terminal. Never run in a shell sharing user input."""

import argparse
import base64
import fcntl
import json
import os
import re
import secrets
import select
import signal
import struct
import termios
import time
import tty
from pathlib import Path


def send(data):
    while data:
        data = data[os.write(1, data):]


def graphics(params, payload=b""):
    send(b"\x1b_G" + params.encode("ascii") + b";" + base64.b64encode(payload) + b"\x1b\\")


def listen(seconds):
    end = time.monotonic() + seconds
    data = bytearray()
    while (remaining := end - time.monotonic()) > 0:
        if not select.select([0], [], [], remaining)[0]:
            break
        chunk = os.read(0, 4096)
        if not chunk or b"\x03" in chunk:
            raise KeyboardInterrupt
        if len(data) < 16384:
            data.extend(chunk)
    # Never save unrelated input (including pasted text).
    return {
        "cell_height_width": [
            [int(h), int(w)] for h, w in re.findall(rb"\x1b\[6;(\d{1,6});(\d{1,6})t", data)
        ],
        "graphics_replies": [
            item.decode("ascii", "replace")
            for item in re.findall(rb"\x1b_G([ -~]{1,512})\x1b\\", data)
        ],
    }


def stop(signum, frame):
    raise KeyboardInterrupt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="create a new JSON report file")
    parser.add_argument("--hold", type=float, default=2, help="seconds per visible step (0.2–20)")
    args = parser.parse_args()
    if not 0.2 <= args.hold <= 20:
        parser.error("--hold must be between 0.2 and 20 seconds")
    if not (os.isatty(0) and os.isatty(1) and os.ttyname(0) == os.ttyname(1)):
        parser.error("stdin and stdout must be the same terminal")
    if "TMUX" in os.environ or "STY" in os.environ:
        parser.error("launch directly without tmux or screen")
    report = {
        "environment": {k: os.getenv(k) for k in (
            "TERM", "TERM_PROGRAM", "TERM_PROGRAM_VERSION", "KONSOLE_VERSION",
        )},
        "ssh_environment": any(k in os.environ for k in ("SSH_TTY", "SSH_CONNECTION", "SSH_CLIENT")),
        "kitty_window": "KITTY_WINDOW_ID" in os.environ,
        "transport": "inline RGB only",
        "visual_confirmation": "requires observation of both placements and deletion",
    }
    base = secrets.randbelow(2**30) + 1
    report["query_id"] = base
    report["image_ids"] = [base + 1, base + 2]
    saved = termios.tcgetattr(0)
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, stop)
    try:
        tty.setraw(0)
        send(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[HHerdr graphics probe - querying terminal")
        report["rows_cols_width_height"] = struct.unpack(
            "HHHH", fcntl.ioctl(0, termios.TIOCGWINSZ, bytes(8))
        )
        send(b"\x1b[16t")
        graphics(f"a=q,t=d,i={base},s=1,v=1,f=24", bytes((255, 0, 0)))
        report["query"] = listen(0.7)
        for i, (label, col, width, height, rgb) in enumerate((
            ("left", 3, 12, 6, (20, 175, 240)),
            ("right", 20, 18, 8, (255, 140, 30)),
        ), 1):
            image = base + i
            pixels = b"".join(
                bytes(rgb if (x // 4 + y // 4) % 2 else (40, 40, 60))
                for y in range(16) for x in range(16)
            )
            send(f"\x1b[H\x1b[2KExpect {label} checkerboard".encode())
            graphics(f"a=t,t=d,f=24,i={image},s=16,v=16", pixels)
            report[f"transmit_{label}"] = listen(0.3)
            send(f"\x1b[3;{col}H".encode())
            graphics(f"a=p,i={image},p=1,c={width},r={height},C=1")
            report[f"place_{label}"] = listen(args.hold)
            graphics(f"a=d,d=I,i={image}")
            send(b"\x1b[H\x1b[2KExpect blank area below after deletion")
            report[f"delete_{label}"] = listen(args.hold)
    finally:
        try:
            for image in report["image_ids"]:
                graphics(f"a=d,d=I,i={image},q=2")
            send(b"\x1b[?25h\x1b[?1049l")
        finally:
            termios.tcsetattr(0, termios.TCSAFLUSH, saved)
    text = json.dumps(report, indent=2)
    if args.output:
        with args.output.open("x", encoding="utf-8") as output:
            print(text, file=output)
    print(text)


if __name__ == "__main__":
    main()
