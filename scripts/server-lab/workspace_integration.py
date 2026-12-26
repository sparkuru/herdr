"""Linux native TUI probes on hack4fun. See server-lab/README.md for RUN/herdr.

    python3 scripts/server-lab/workspace_integration.py "$RUN" --revision "$REV" --endpoint ssh --scenario revoke
    python3 scripts/server-lab/workspace_integration.py "$RUN" --revision "$REV" --endpoint local --scenario copy-menu
    python3 scripts/server-lab/workspace_integration.py "$RUN" --revision "$REV" --endpoint local --scenario copy-drop

One fresh full device per scenario. Use the same candidate and synthetic repo/plain
layout for Local and SSH. Guest Python 3 and Linux POSIX ACL support are needed.
Keep the printed evidence directory private. Revision is operator supplied.
After forced interruption inspect RUN/full/device.json before devices.py destroy.
"""

import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import signal
import socket
import struct
import subprocess
import tempfile
import time
import zlib

import continuity
import devices
import lifecycle as lab
import local_workbench as local
import workbench as wb


PERMISSIONS = ("group", "acl", "hardlink", "hardlink-acl", "locked-parent", "deny", "revoke")
IMAGES = ("workspace-gif", "shell-png", "shell-png-same-root", "shell-gif")
COPIES = ("copy-menu", "copy-drop")
COPY_ACTIONS = r"Cancel  Copy\b"
DEST = devices.REPO + "/sub"
MENU_FILES = {devices.REPO + "/one.txt": "FirstCopy", devices.REPO + "/two.txt": "SecondCopy"}
# Leave room for the conflict reason in the default 28-cell dock.
DROP = "/tmp/中 a"
CONFLICT = "/tmp/other/中 a"
DROP_FILES = {DROP: "DropOriginal", CONFLICT: "MustNotReplace"}
# Files can independently show "Read only · Editing requires …".
READ_MODE = r"Read only +▾"
EDIT_MODE = r"Editing +▾"
FILE = devices.REPO + "/grant.txt"
LINK = devices.REPO + "/alias.txt"
ORIGINAL = b"UnixProbe\n"
DRAFT = b"UnixProbeDRAFT\n"


def digest(data):
    return hashlib.sha256(data).hexdigest()


# Run only in the verified target. Root owns synthetic fixtures, never the
# process doing the read/write comparison or the Herdr service.
SETUP = r"""
import os, pwd, struct, sys
path, link, case = sys.argv[1:]
tester = pwd.getpwnam("tester")
with open(path, "xb") as out:
    out.write(b"UnixProbe\n")
os.chown(path, 0, tester.pw_gid)
os.chmod(path, 0o644 if case == "deny" else 0o664)
os.chmod(os.path.dirname(path), 0o555 if case == "locked-parent" else 0o775)
if case.startswith("hardlink"):
    os.link(path, link)
if case.endswith("acl"):
    # Linux posix_acl_xattr version 2. Only the named user and owner can
    # write. Group mode bits reflect the mask, not the owning group's grant.
    acl = struct.pack("<I", 2)
    for tag, bits, uid in [(1,6,-1), (2,6,tester.pw_uid), (4,0,-1), (16,6,-1), (32,0,-1)]:
        acl += struct.pack("<HHi", tag, bits, uid)
    os.setxattr(path, "system.posix_acl_access", acl)
    if os.getxattr(path, "system.posix_acl_access") != acl:
        raise RuntimeError("ACL fixture mismatch")
"""

IDENTITY = r"""
import json, os, pwd
from pathlib import Path
me = pwd.getpwnam("tester")
if os.geteuid() != me.pw_uid or not me.pw_uid or os.getegid() != me.pw_gid:
    raise RuntimeError("expected ordinary tester")
servers = []
for proc in Path("/proc").glob("[0-9]*"):
    try:
        if (proc/"cmdline").read_bytes().split(b"\0")[1:-1] != [b"server"]:
            continue
        if not (proc/"exe").samefile("/usr/local/bin/herdr"):
            continue
        info = dict(line.split(":", 1) for line in (proc/"status").read_text().splitlines())
        groups = set(map(int, info["Groups"].split())) | {os.getegid()}
        if (set(map(int, info["Uid"].split())) != {os.geteuid()}
            or set(map(int, info["Gid"].split())) != {os.getegid()}
            or groups != set(os.getgroups()) | {os.getegid()} or int(info["CapEff"], 16)):
            raise RuntimeError("service credentials differ from control")
        servers.append(int(proc.name))
    except (FileNotFoundError, PermissionError, ProcessLookupError):
        continue
pid, = servers
print(json.dumps(dict(pid=pid, uid=os.geteuid(), gid=os.getegid(), groups=os.getgroups())))
"""

# Before opening the reader perform a real, same-byte write to the fixture.
# After revocation an unexpected open is evidence enough. Never write again.
OBSERVE = r"""
import errno, hashlib, json, os, stat, sys, tempfile
phase, *paths = sys.argv[1:]
root = os.path.dirname(paths[0])
result = dict(parent=oct(stat.S_IMODE(os.stat(root).st_mode)))
if phase == "control":
    try:
        with tempfile.NamedTemporaryFile(dir=root):
            result["create"] = True
    except PermissionError:
        result["create"] = False
if phase in ("control", "revoked"):
    try:
        with open(paths[-1], "r+b", buffering=0) as f:
            result["rdwr"] = True
            if phase == "control":
                data = f.read()
                if not data or os.pwrite(f.fileno(), data, 0) != len(data):
                    raise RuntimeError("short control write")
                os.fsync(f.fileno())
                result["written"] = len(data)
    except PermissionError as e:
        result.update(rdwr=False, errno=e.errno)
files = {}
for path in paths:
    s = os.lstat(path)
    if not stat.S_ISREG(s.st_mode):
        raise RuntimeError("unexpected replacement")
    try:
        acl = os.getxattr(path, "system.posix_acl_access").hex()
    except OSError as e:
        if e.errno not in (errno.ENODATA, errno.ENOTSUP):
            raise
        acl = None
    with open(path, "rb") as f:
        files[path] = dict(dev=s.st_dev, inode=s.st_ino, links=s.st_nlink, mode=oct(stat.S_IMODE(s.st_mode)),
                           uid=s.st_uid, gid=s.st_gid, acl=acl, sha256=hashlib.sha256(f.read()).hexdigest())
print(json.dumps(dict(result, files=files)))
"""


def root(p, *args):
    lab.command("docker", "exec", "-u", "0", p.device["id"], *args)


def observe(p, case, phase):
    paths = [FILE, LINK] if case.startswith("hardlink") else [FILE]
    state = json.loads(p.remote("python3", "-I", "-c", OBSERVE, phase, *paths))
    p.log(phase, **state)
    return state


def permissions(p, case, identity):
    root(p, "python3", "-I", "-c", SETUP, FILE, LINK, case)
    before = observe(p, case, "control")
    expected = before["files"][FILE]
    writable = case != "deny"
    has_acl = case.endswith("acl")
    mode = "0o660" if has_acl else ("0o664" if writable else "0o644")
    lab.require(before["rdwr"] == writable and before.get("written", 0) == len(ORIGINAL) * writable
                and before["parent"] == ("0o555" if case == "locked-parent" else "0o775")
                and before["create"] == (case != "locked-parent"), "System control mismatch")
    lab.require(expected["uid"] == 0 and expected["gid"] == identity["gid"]
                and expected["mode"] == mode and bool(expected["acl"]) == has_acl
                and expected["links"] == len(before["files"]) and expected["sha256"] == digest(ORIGINAL)
                and all(f == expected for f in before["files"].values()), "Unexpected fixture")
    name = Path(LINK if case.startswith("hardlink") else FILE).name
    text = p.expect("fixture", wb.TABS, re.escape(name))
    p.hit(text, re.escape(name))
    text = p.expect("preview", "1 │UnixProbe", READ_MODE, "Ln 1, Col 1 ")
    p.hit(text, READ_MODE)
    denied = r"Open file for reading and writing: Permission denied \(os error 13\)"
    stale = ("Requires complete versioned source", "Saved")
    if not writable:
        # The notice occupies the top body row. Verify the original text
        # again only after dismissing it, without submitting a save.
        p.expect("denied", READ_MODE, denied, absent=(*stale, EDIT_MODE, "1 │UnixProbe"))
        p.send("Escape")
        p.expect("still-readable", READ_MODE, "1 │UnixProbe", absent=(*stale, EDIT_MODE))
    else:
        p.expect("editing", EDIT_MODE, " Save ")
        p.send("End")
        p.send("-l", "DRAFT")
        p.expect("dirty", "1 │UnixProbeDRAFT", EDIT_MODE, "● .*" + re.escape(name))
        if case == "revoke":
            root(p, "chmod", "0444", FILE)
            revoked = observe(p, case, "revoked")
            expected = dict(expected, mode="0o444")
            lab.require(not revoked["rdwr"] and revoked["files"][FILE] == expected,
                        "Revocation control failed")
        p.send("C-s")
        if case == "revoke":
            # The automatic error covers row one. F1 enters modal Details
            # with the same text. Without it Esc would open Discard instead.
            failure_message = "Save failed: " + denied
            p.expect("blocked", failure_message, EDIT_MODE, "Details",
                     absent=(*stale, "1 │UnixProbeDRAFT"))
            p.send("F1")
            p.expect("save-details", failure_message, EDIT_MODE, "Details",
                     absent=(*stale, "1 │UnixProbeDRAFT"))
            p.send("Escape")
            p.expect("draft-after-details", EDIT_MODE, "1 │UnixProbeDRAFT",
                     absent=(*stale, "Save failed", "Discard", "Cancel"))
            p.send("Escape")
            text = p.expect("dirty-confirm", "Discard", "Cancel")
            p.hit(text, "Cancel")
            p.expect("retained", EDIT_MODE, "1 │UnixProbeDRAFT", absent=("Discard", "Saved"))
            p.send("-l", "X")
            p.expect("continued", "1 │UnixProbeDRAFTX", EDIT_MODE, absent=("Saved",))
        else:
            p.expect("receipt", "Saved", EDIT_MODE, "1 │UnixProbeDRAFT", absent=("● .*Save",))
            expected = dict(expected, sha256=digest(DRAFT))
    after = observe(p, case, "disk")
    lab.require(after["parent"] == before["parent"]
                and all(f == expected for f in after["files"].values()),
                "Content, identity, permissions, links or ACL changed unexpectedly")


def samples(decoy=False):
    # One opaque pixel fills the thumbnail. GIF LZW codes are clear, index,
    # end, each three bits. GIF89a alternates red and green every 300 ms.
    screen = bytes.fromhex("01000100800000" + ("ffff0000ffff" if decoy else "ff000000ff00"))
    frame = bytes.fromhex("2c0000000001000100000202")
    red, green = (frame + bytes([code, 1, 0]) for code in (0x44, 0x4c))
    loop = b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0"
    delay = bytes.fromhex("21f904001e000000")

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    scanline = b"\0\xff\xff\0" if decoy else b"\0\0\0\xff"
    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(scanline)) + chunk(b"IEND", b""))
    return {"still.gif": b"GIF87a" + screen + red + b";",
            "pulse.gif": b"GIF89a" + screen + loop + delay + red + delay + green + b";",
            "blue.png": png}


def thumbnail(p, path, markers):
    name = Path(path).name
    # tmux may preserve RGB, map to the 256-color cube or use SGR 4x/10x.
    palette = {
        "red": ([255, 0, 0], [196], [9], [1], [41], [101]),
        "green": ([0, 255, 0], [46], [10], [2], [42], [102]),
        "blue": ([0, 0, 255], [21], [12], [4], [44], [104]),
    }
    allowed = {"blue.png": ("blue",), "still.gif": ("red",), "pulse.gif": ("red", "green")}
    colors = []
    for i in range(16):
        stage = f"{name}-{i}"
        p.expect(stage, r"┌.*" + re.escape(path), "▀▀▀", *markers)
        raw = (p.report / f"{p.seq:02}-{stage}.ansi").read_text()
        color = local.background(raw, "▀▀▀")
        p.log("thumbnail", name=name, color=color)
        hue = next((key for key in allowed[name] if color in palette[key]), None)
        lab.require(hue is not None, f"Unexpected thumbnail color {color} for {name}")
        if not colors or hue != colors[-1]:
            colors.append(hue)
        if name == "pulse.gif":
            if len(colors) >= 3:
                lab.require(colors[0] == colors[2], "Unexpected animation sequence")
                return
        elif i >= 3:
            lab.require(len(colors) == 1, "Unexpected change in static thumbnail")
            return
        time.sleep(.11)
    raise lab.HarnessError("No complete GIF color cycle")


def image_folder(case):
    return local.OTHER if case in ("shell-png", "shell-gif") else devices.REPO


def seed_images(p, scenario):
    # A wrong-root lookup must not produce a convincing thumbnail even if
    # the title happens to show the requested absolute path.
    for folder in (devices.REPO, local.OTHER):
        files = samples(decoy=scenario.startswith("shell-") and folder != image_folder(scenario))
        for name, data in files.items():
            path = folder + "/" + name
            p.remote("sh", "-ec", 'set -C; printf %s "$1" | base64 -d > "$2"',
                     "sh", base64.b64encode(data).decode(), path)
            actual = p.remote("sha256sum", path).split()[0]
            p.log("sample", path=path, sha256=actual)
            lab.require(actual == digest(data), "Image fixture mismatch")
            if p.client:
                p.local("test", "!", "-e", path)


def images(p, case):
    files = samples()
    workspace = case == "workspace-gif"
    folder = image_folder(case)
    names = ("blue.png",) if case.startswith("shell-png") else ("still.gif", "pulse.gif")
    if not workspace:
        p.click(3, 12)
        p.expect("terminal", absent=(wb.TABS,))
        source = "." if folder == devices.REPO else "~/plain"
        p.send(f"clear && echo SHELL-$PWD && realpath {source}/*." + names[0].split(".")[1], "Enter")
        p.expect("paths", "SHELL-" + devices.REPO, *(re.escape(folder + "/" + n) for n in names))
        p.click(3, 12)
    transfer_bar = ("Transfers",) if p.client else ()
    text = p.expect("tree", wb.TABS, r"staged\.txt", *transfer_bar)
    p.hit(text, "◇(?= *↻)")
    pinned = "Files +Search +Git +◆ *↻"
    text = p.expect("pinned", pinned, r"□ +staged\.txt")
    p.hit(text, r"□(?= +staged\.txt)")
    markers = (pinned, wb.MARK, r"untracked\.txt", *transfer_bar)
    for name in names:
        path = folder + "/" + name
        target = re.escape(name if workspace else path)
        text = p.expect("ready", *markers, target)
        if workspace:
            p.hit(text, target)
        else:
            x, y = wb.point(text, target)
            x += len(folder) + 2
            p.log("ctrl-left", path=path, x=x, y=y)
            p.send("-l", f"\033[<16;{x};{y}M\033[<16;{x};{y}m")
        thumbnail(p, name if workspace else path, markers)
        p.send("Escape")
        p.expect("closed", *markers, target, absent=("▀▀▀",))
        lab.require(p.remote("sha256sum", path).split()[0] == digest(files[name]), "Image changed")


def seed_copy(p, case):
    if case == "copy-drop":
        p.remote("mkdir", "/tmp/other")
    for path, body in (MENU_FILES if case == "copy-menu" else DROP_FILES).items():
        p.remote("sh", "-ec", 'set -C; printf "%s\\n" "$1" > "$2"', "sh", body, path)


def copy_disk(p, stage, sources, published):
    # Compare the whole destination, including the pre-existing empty keep
    # and any unexpected extra entries. Never follow a substituted link.
    files = {DEST + "/keep": ""}
    files.update({DEST + "/" + Path(s).name: sources[s] + "\n" for s in published})
    actual = p.remote("find", DEST, "-mindepth", "1", "-printf", "%y %p\n").splitlines()
    p.log(stage, destination=actual)
    lab.require(sorted(actual) == sorted("f " + path for path in files), "Unexpected destination inventory")
    files.update({s: body + "\n" for s, body in sources.items()})
    identities = {}
    for path, body in files.items():
        p.remote("test", "!", "-L", path)
        value = p.remote("sha256sum", path).split()[0]
        identities[path] = p.remote("stat", "-c", "%d:%i", path)
        p.log("copy-file", checkpoint=stage, path=path, sha256=value, inode=identities[path])
        lab.require(value == digest(body.encode()), f"{stage}: changed bytes at {path}")
    for source in published:
        lab.require(identities[source] != identities[DEST + "/" + Path(source).name],
                    "Destination is a hard link to the source")
    for source in sources:
        if source.startswith("/tmp/"):
            p.remote("test", "!", "-e", devices.REPO + "/" + Path(source).name)


def review_copy(p, stage, sources, selected, published=()):
    size = sum(len(sources[path].encode()) + 1 for path in selected)
    text = p.expect(stage, f"Copy {len(selected)} · {size} B", "To " + DEST, "From",
                    *(re.escape(path) for path in selected), COPY_ACTIONS)
    copy_disk(p, stage, sources, published)
    return text


def finish_copy(p, stage, text, sources, published, conflict=False):
    # Buttons::cells leaves two spaces between Cancel and Copy. Exclude
    # the review heading ("Copy N") when locating the confirmation.
    p.hit(text, COPY_ACTIONS, len("Cancel  "))
    if conflict:
        result = ("0 copied", re.escape(Path(CONFLICT).name), "(?i)already exists|file exists")
    else:
        result = (f"{len(published)} copied", *("✓ " + re.escape(Path(s).name) for s in published))
    text = p.expect(stage, "Local copy", "Close", *result)
    copy_disk(p, stage, sources, published)
    p.hit(text, "Close")
    # A nested file starts two cells farther right than its root namesake.
    return p.expect(stage + "-refreshed", wb.TABS, "▾ sub", "keep",
                    *(r"□ {5}" + re.escape(Path(s).name) for s in published),
                    absent=("Local copy",))


def menu_action(p, text, target, label):
    x, y = wb.point(text, target)
    p.log("right-click", x=x, y=y, target=target)
    p.send("-l", f"\033[<2;{x};{y}M\033[<2;{x};{y}m")
    # Only the complete label inside the menu. Never hit Copy absolute/relative.
    button = rf"(?<=│){label}(?= +│)"
    p.hit(p.expect("menu-" + label, button), button)


def copy_menu(p):
    names = [re.escape(Path(path).name) for path in MENU_FILES]
    text = p.expect("menu-tree", wb.TABS, "▸ sub", *names)
    p.hit(text, "▸ sub", 2)
    text = p.expect("expanded", "▾ sub", "keep", *names)
    for i, name in enumerate(names):
        p.hit(text, rf"□(?= +{name})")
        text = p.expect(f"marked-{i}", *("■ +" + n for n in names[:i + 1]))
    menu_action(p, text, names[0], "Copy")
    text = p.expect("captured", "Copied · Paste", "▾ sub", *("■ +" + n for n in names))
    menu_action(p, text, r"(?<=▾ )sub", "Paste")
    text = review_copy(p, "menu-review", MENU_FILES, MENU_FILES)
    text = finish_copy(p, "menu-done", text, MENU_FILES, MENU_FILES)
    for path, body in MENU_FILES.items():
        name = re.escape(Path(path).name)
        p.hit(text, r"(?<=□     )" + name)
        p.expect("opened-" + Path(path).stem, "sub/" + name, "1 │" + body, READ_MODE)
        p.send("Escape")
        text = p.expect("back-to-tree", wb.TABS, "▾ sub", absent=(READ_MODE,))


def paste_path(p, path):
    # Bracketed terminal input only, without a pointer position or clipboard.
    p.send("-l", f"\033[200~{path}\033[201~")


def copy_drop(p):
    text = p.expect("drop-tree", wb.TABS, "READY-" + devices.REPO, "▸ sub")
    p.hit(text, "READY-" + devices.REPO)
    p.send("-l", r"printf 'PTY-%s\n' '")
    p.expect("terminal-focus", "PTY-%s")
    paste_path(p, DROP)
    p.expect("terminal-paste", "PTY-%s.*" + re.escape(DROP), wb.TABS, absent=(COPY_ACTIONS,))
    p.send("-l", "'")
    p.send("Enter")
    p.expect("terminal-received", "PTY-" + re.escape(DROP), wb.TABS, "▸ sub",
             absent=("Local copy", COPY_ACTIONS))
    copy_disk(p, "terminal-isolated", DROP_FILES, ())
    # The Files review must show the path itself, independently of shell echo.
    p.send("clear && echo READY-$PWD", "Enter")
    text = p.expect("terminal-cleared", wb.TABS, "READY-" + devices.REPO, "▸ sub",
                    absent=(re.escape(DROP),))
    p.hit(text, "▸ sub", 2)
    p.expect("drop-target", "▾ sub", "keep")
    paste_path(p, DROP)
    text = review_copy(p, "cancel-review", DROP_FILES, [DROP])
    p.hit(text, COPY_ACTIONS)
    p.expect("cancelled", wb.TABS, "▾ sub", "keep", absent=(COPY_ACTIONS, "Local copy"))
    copy_disk(p, "cancelled", DROP_FILES, ())
    paste_path(p, DROP)
    text = review_copy(p, "drop-review", DROP_FILES, [DROP])
    finish_copy(p, "drop-done", text, DROP_FILES, [DROP])
    paste_path(p, CONFLICT)
    text = review_copy(p, "conflict-review", DROP_FILES, [CONFLICT], [DROP])
    finish_copy(p, "conflict", text, DROP_FILES, [DROP], conflict=True)


def exercise(p, args, summary):
    if args.scenario in COPIES:
        seed_copy(p, args.scenario)
    seed_images(p, args.scenario)
    if p.client:
        p.prepare(args.run, args.revision, wb.document())
        p.resize(220, 48)
        status = json.loads((p.report / "connected.json").read_text())
    else:
        p.prepare_local("edit")
        p.tmux("resize-window", "-t", local.SESSION, "-x", "220", "-y", "48")
        status = p.snapshot("before")["status"]
    server = status["server"]
    summary.update(server_version=server["version"], running=server["running"],
                   capabilities=server["capabilities"]["workspace_files"])
    lab.require(server["version"] == status["client"]["version"], "Version mismatch")
    identity = json.loads(p.remote("python3", "-I", "-c", IDENTITY))
    summary["service"] = identity
    p.log("identity", **identity)
    if args.scenario in PERMISSIONS:
        permissions(p, args.scenario, identity)
    elif args.scenario == "copy-menu":
        copy_menu(p)
    elif args.scenario == "copy-drop":
        copy_drop(p)
    else:
        images(p, args.scenario)
    if p.client:
        p.status("after", True)
    else:
        p.snapshot("after")


def failure(error):
    if isinstance(error, subprocess.CalledProcessError):
        return f"exit {error.returncode}: {(error.stderr or '')[-600:]}"
    return f"{type(error).__name__}: {error}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--endpoint", choices=("local", "ssh"), required=True)
    parser.add_argument("--scenario", choices=PERMISSIONS + IMAGES + COPIES, required=True)
    args = parser.parse_args()
    if args.scenario in COPIES and args.endpoint != "local":
        parser.error("copy scenarios require --endpoint local")
    lab.require(socket.gethostname() == "hack4fun", "Expected lab-aio")
    lab.require(devices.call("docker", "info", "--format", "{{.Name}}") == socket.gethostname(),
                "Expected local lab Docker daemon")
    devices.validate_run(args.run)
    folder = args.run / "full"
    lab.require(not folder.exists() and not folder.is_symlink(), "Use a RUN without an active full device")
    report = Path(tempfile.mkdtemp(prefix=f"{args.endpoint}-{args.scenario}-", dir=args.run))
    print(report, flush=True)
    summary = dict(host=socket.gethostname(), endpoint=args.endpoint, scenario=args.scenario,
                   revision=args.revision, passed=False, cleanup="pending",
                   not_run=["macOS", "partial write/ENOSPC", "disconnect", "old endpoint",
                            "Kitty", "Agent CLI", "background transfer", "GIF timing/disposal",
                            "desktop file manager drag", "copy with watch disabled"])
    device = p = None
    try:
        device = devices.create(folder)
        devices.verify(folder, device)
        summary.update(alias=device["alias"], version=device["version"], sha256=device["sha256"])
        lab.require(device["sha256"] == lab.sha256(args.run / "herdr"), "Build mismatch")
        if args.endpoint == "ssh":
            p = wb.Workbench(continuity.create_client(device), device, report)
        else:
            p = local.Local(None, device, report)
        exercise(p, args, summary)
        summary["passed"] = True
    except (Exception, SystemExit, KeyboardInterrupt) as error:
        summary["error"] = failure(error)
        if p:
            try:
                p.expect("failure")
            except (Exception, SystemExit) as capture:
                summary["capture_error"] = failure(capture)
            if args.scenario in PERMISSIONS:
                try:
                    observe(p, args.scenario, "failure-disk")
                except (Exception, SystemExit) as inspect:
                    summary["disk_error"] = failure(inspect)
    finally:
        if device is not None:
            try:
                devices.destroy(folder, device)
                summary["cleanup"] = "destroyed"
            except (Exception, SystemExit, KeyboardInterrupt) as error:
                summary.update(passed=False, cleanup="failed", cleanup_error=failure(error))
        else:
            summary["cleanup"] = "inspect full" if folder.exists() else "no active profile"
        summary["frames"] = p.seq if p else 0
        (report / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
        print(json.dumps(summary), flush=True)
    return 0 if summary["passed"] else 1


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    raise SystemExit(main())
