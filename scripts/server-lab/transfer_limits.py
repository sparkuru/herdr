"""Native SSH receive failures, one fresh full/client pair per case on hack4fun.

Use a private absolute RUN per README.md. RUN/herdr is the candidate receiver.
RUN/old-herdr is the matching Linux build of clean 953c60c5, always the sender.
Keep the source diff and both build logs. Run serially, stopping on failure.

    python3 scripts/server-lab/transfer_limits.py "$RUN" --revision "$REV" --direction upload --fault permission

Repeat for download and for --fault size (EFBIG, not ENOSPC). Keep the printed
directory private. After interruption inspect its full/device.json before
using devices.py destroy with that directory as RUN and full as the profile.
"""

import argparse
import hashlib
import json
import mmap
from pathlib import Path
import re
import shlex
import signal
import socket
import sys
import tempfile
import time

from continuity import A, LOCAL, RATE, SIZE, Probe, inventory, partials
import devices
import host_state
import lifecycle as lab
from single_ssh import create_client
from transfer_recovery import Recovery


LIMIT = SIZE // 2
NAME = "a.bin"
RESUME = b"files.transfer.resume.v1"

# These snippets run only through exec in the disposable guests. Inherit an
# ignored SIGXFSZ across exec so write(2) reports EFBIG to the actual worker.
LIMIT_EXEC = """
import os, resource, signal, sys
limit = int(sys.argv[1])
signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))
os.execvp(sys.argv[2], sys.argv[2:])
""".strip().replace("\n", "; ")

PEER = r"""
import json, os, resource, signal, sys
from pathlib import Path
peers = []
for proc in Path('/proc').glob('[0-9]*'):
    try:
        if proc.stat().st_uid != os.getuid() or not (proc/'exe').samefile('/usr/local/bin/herdr'):
            continue
        if (proc/'cmdline').read_bytes().split(b'\0')[1:-1] != [sys.argv[1].encode()]:
            continue
        status = dict(line.split(':', 1) for line in (proc/'status').read_text().splitlines())
        peers.append(dict(pid=int(proc.name), uid=os.getuid(),
            start=(proc/'stat').read_text().rsplit(')', 1)[1].split()[19],
            dac_override=bool(int(status['CapEff'], 16) & 2),
            ignores_xfsz=bool(int(status['SigIgn'], 16) & (1 << (signal.SIGXFSZ - 1))),
            limit=resource.prlimit(int(proc.name), resource.RLIMIT_FSIZE)))
    except (PermissionError, FileNotFoundError, ProcessLookupError):
        continue
peer, = peers
print(json.dumps(peer))
"""

# Observe every named create, delete and move, including a transient linkat.
# A second watch on our private control directory gives an ordered end marker.
WATCH = r"""
import ctypes, json, os, select, struct, sys
from pathlib import Path
control = Path('/tmp/limits-watch')
control.mkdir(mode=0o700)
lib = ctypes.CDLL(None, use_errno=True)
fd = lib.inotify_init1(0)
target = lib.inotify_add_watch(fd, os.fsencode(sys.argv[1]), 0xfc0)
stop = lib.inotify_add_watch(fd, os.fsencode(control), 0x100)
if min(fd, target, stop) < 0 or target == stop:
    raise RuntimeError('Cannot observe destination')
events = []
sizes = set()
fds = Path('/proc', sys.argv[2], 'fd')
(control/'ready').touch()
while True:
    for path in fds.iterdir():
        try:
            link = os.readlink(path)
            if link.startswith(sys.argv[1] + '/#') and link.endswith(' (deleted)'):
                info = path.stat()
                sizes.add((info.st_ino, info.st_size))
        except FileNotFoundError:
            continue
    if not select.select([fd], [], [], .025)[0]:
        continue
    data = os.read(fd, 65536)
    while data:
        wd, mask, cookie, length = struct.unpack_from('iIII', data)
        name = os.fsdecode(data[16:16+length].rstrip(b'\0'))
        data = data[16+length:]
        if wd == stop and name == 'stop':
            (control/'result').write_text(json.dumps(dict(events=events, writes=sorted(sizes))))
            (control/'result').rename(control/'done')
            sys.exit()
        if wd != stop or name != 'ready':
            events.append([wd, mask, name])
"""


def binaries(run, upload):
    # A pre-resume sender prevents negotiation in either direction. Reject
    # swapped inputs even when both programs print the same package version.
    candidate, baseline = run / "herdr", run / "old-herdr"
    for path, current in ((candidate, True), (baseline, False)):
        lab.require(path.is_file() and not path.is_symlink(), f"Missing regular file {path}")
        with path.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as binary:
            lab.require((binary.find(RESUME) >= 0) == current, f"Unexpected resume marker in {path}")
    return (candidate, baseline) if upload else (baseline, candidate)


def attach(p: Probe, client_binary, upload, limited):
    alias = p.device["alias"]
    lab.copy_client_material(p.client, p.report.parent / "full")
    lab.client_copy(p.client, client_binary, lab.CLIENT_BINARY)
    p.local("sh", "-ec", """
        chmod 755 /usr/local/bin/herdr
        for d in /root/.herdr/config /root/.herdr-dev/config; do
            mkdir -p "$d"
            cp /root/.config/herdr/config.toml "$d/config.toml"
        done
        mkdir /tmp/io
    """)
    lab.require(p.local("ssh", alias, "hostname") == alias, "SSH identity mismatch")
    client_hash = p.local("sha256sum", lab.CLIENT_BINARY).split()[0]
    p.log("build", client_sha256=client_hash, server_sha256=p.device["sha256"],
          client_version=p.local("herdr", "--version"), server_version=p.device["version"],
          client=p.client, server=p.device["id"], alias=alias)
    lab.require(client_hash == lab.sha256(client_binary), "Client binary mismatch")
    p.status("before", False)
    p.remote("mkdir", A)
    limit = ["python3", "-I", "-c", LIMIT_EXEC, str(LIMIT)] if limited else []
    server = limit if upload else []
    lab.command("docker", "exec", "-d", "-u", "tester", "-w", "/home/tester",
                "-e", "USER=tester", "-e", "LOGNAME=tester", "-e", "HOME=/home/tester",
                "-e", "SHELL=/bin/bash", "-e", "HERDR_STARTUP_CWD=/home/tester",
                p.device["id"], *server, "herdr", "server")
    p.remote("sh", "-ec", """
        for i in $(seq 100); do
            if herdr pane list >/dev/null 2>&1; then exit 0; fi
            sleep .1
        done
        exit 1
    """)
    # The disposable client runs as root. Remove its DAC bypass for 0555.
    client = [] if upload else limit or ["setpriv", "--bounding-set=-dac_override", "--"]
    command = shlex.join([*client, "herdr", "--remote", alias])
    lab.start_tmux(p.client, f"cd {LOCAL} && HERDR_TRANSFER_KIB_PER_SECOND={RATE} {command}")
    p.frame("attached", alias + ":")
    workspace = json.loads(p.remote("herdr", "workspace", "create", "--cwd", A,
                                    "--label", "LabA", "--no-focus"))["result"]
    p.panes["LabA"] = workspace["root_pane"]["pane_id"]
    p.focus("LabA", "focus", "LabA")
    p.send("echo ROOT=$PWD", "Enter")
    p.frame("root", "ROOT=" + A)
    p.status("connected", True)


def peers(p, stage):
    result = {role: json.loads(execute("python3", "-I", "-c", PEER, role))
              for role, execute in (("server", p.remote), ("client", p.local))}
    p.log(stage, **result)
    return result


def exercise(p, upload, limited):
    source, src, target, dst = ((p.local, LOCAL, p.remote, A) if upload else
                                (p.remote, A, p.local, LOCAL))
    original = peers(p, "original")
    receiver = original["server" if upload else "client"]
    if limited:
        lab.require(receiver["limit"] == [LIMIT, LIMIT] and receiver["ignores_xfsz"],
                    "Receiver did not inherit safe file-size limit")
    else:
        lab.require(not receiver["dac_override"], "Receiver can bypass directory permissions")
    source("sh", "-ec", 'cd "$1"; printf first > a.bin; truncate -s "$2" a.bin',
           "sh", src, str(SIZE))
    target("sh", "-ec", 'cd "$1"; printf preserved > keep.txt; chmod "$2" .',
           "sh", dst, "0755" if limited else "0555")
    expected = hashlib.sha256(b"first".ljust(SIZE, b"\0")).hexdigest()
    keep = hashlib.sha256(b"preserved").hexdigest()
    before = sorted(inventory(source, src))
    initial = sorted(inventory(target, dst))
    mode = target("stat", "-c", "%a", dst)
    p.log("fixtures", source=before, destination=initial, mode=mode, src=src, dst=dst)
    lab.require(before == sorted([f"f {SIZE} {NAME}", f"{expected}  ./{NAME}"])
                and initial == sorted(["f 9 keep.txt", f"{keep}  ./keep.txt"])
                and mode == ("755" if limited else "555"), "Unexpected fixtures")
    p.click(3, 12)
    p.frame("files", "Transfers", "keep.txt" if upload else NAME)
    p.click(31, 2)
    p.send("Home")
    if upload:
        p.send("U")
        p.frame("prompt", "Transfers · Upload", "Local path", "Upload  Cancel")
        p.send("-l", f"{LOCAL}/{NAME}")
        # The path fills the field. At End the cursor cell scrolls the leading
        # slash out of view. Home reveals the whole value without editing it.
        p.send("Home")
        p.frame("review", "Transfers · Upload", f"{LOCAL}/{NAME}")
    else:
        p.send("t")
        p.frame("actions", "Download")
        p.send("d")
        p.frame("review", "Save to", LOCAL, NAME, "1 item", "Download  Cancel")

    guest = ("-u", "tester", p.device["id"]) if upload else (p.client,)
    lab.command("docker", "exec", "-d", *guest, "python3", "-I", "-c", WATCH, dst,
                str(receiver["pid"]))
    wait = 'for i in $(seq 50); do test -f "/tmp/limits-watch/$1" && exit 0; sleep .1; done; exit 1'
    target("sh", "-ec", wait, "sh", "ready")
    p.send("Enter")
    try:
        reason = "File too large" if limited else ("Remote" if upload else "Local") + " permission denied"
        frame = p.frame("failed", NAME, "Failed", reason)
        lab.require(len(re.findall(r"×\s+a\.bin\s+Failed\b", frame)) == 1,
                    "Missing failed task for a.bin")
    finally:
        time.sleep(.5)
        final = sorted(inventory(target, dst))
        remaining = partials(target, dst)
        after = sorted(inventory(source, src))
        target("touch", "/tmp/limits-watch/stop")
        target("sh", "-ec", wait, "sh", "done")
        observed = json.loads(target("cat", "/tmp/limits-watch/done"))
        p.log("settled", source=after, destination=final, open_files=remaining, **observed)
        p.status("after", True)
        lab.require(peers(p, "survivors") == original, "Client or service replaced")
        lab.require(after == before and final == initial and not remaining and not observed["events"],
                    "Changed files, publication or remaining temporary file")
    peak = max((size for _, size in observed["writes"]), default=0)
    lab.require(peak == (LIMIT if limited else 0), "Unexpected anonymous receive file size")
    return dict(source_sha256=expected, preserved_sha256=keep, error_feedback=reason,
                limit=LIMIT if limited else None, peak=peak, publications=0, service=original["server"])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("run", type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--direction", choices=("upload", "download"), required=True)
    parser.add_argument("--fault", choices=("permission", "size"), required=True)
    args = parser.parse_args()
    lab.require(socket.gethostname() == "hack4fun", "Expected lab-aio builder")
    devices.validate_run(args.run)
    upload, limited = args.direction == "upload", args.fault == "size"
    server, client = binaries(args.run, upload)
    root = Path(tempfile.mkdtemp(prefix="limits-", dir=args.run))
    print(root, flush=True)
    report = root / "evidence"
    report.mkdir(mode=0o700)
    folder = root / "full"
    summary = dict(host=socket.gethostname(), direction=args.direction, fault=args.fault,
                   declared_receiver_revision=args.revision, expected_sender_revision="953c60c5",
                   receiver_sha256=lab.sha256(args.run / "herdr"),
                   sender_sha256=lab.sha256(args.run / "old-herdr"), passed=False)
    before = host_state.snapshot()
    device = p = None
    try:
        # devices.create resolves full's server relative to its private RUN.
        (root / "herdr").hardlink_to(server)
        device = devices.create(folder)
        devices.verify(folder, device)
        pair = Probe(create_client(device), device, report)
        Recovery.verify_pair(pair)
        p = pair
        attach(p, client, upload, limited)
        summary.update(exercise(p, upload, limited))
        summary["passed"] = True
    except (Exception, KeyboardInterrupt, SystemExit) as error:
        summary["error"] = str(error)
        print(error, file=sys.stderr)
        if p:
            try:
                p.frame("failure")
            except Exception as capture:
                summary["capture_error"] = str(capture)
    finally:
        try:
            if device:
                devices.destroy(folder, device)
                summary["cleanup"] = "destroyed"
            summary["host_comparison"] = host_state.compare(before, host_state.snapshot())
            lab.require(set(summary["host_comparison"].values()) == {"unchanged"}, "Host changed")
        except (Exception, KeyboardInterrupt, SystemExit) as error:
            summary.update(passed=False, cleanup_error=str(error))
        (root / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    return 0 if summary["passed"] else 1


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    sys.exit(main())
