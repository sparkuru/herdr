"""Check a pinned VM SSH identity without starting or installing Herdr."""

import argparse
import base64
import json
from pathlib import Path
import re
import subprocess

from devices import call, require, validate_run
from vm_artifacts import TARGETS


def command(profile):
    if profile.startswith("macos-"):
        return """set -e
test "$(uname -s)" = Darwin
test "$(id -un)" = tester
test "$(id -u)" -gt 0
groups=$(id -Gn)
test -n "$groups"
case " $groups " in *" admin "*) exit 1;; esac
arch=$(uname -m)
case "$arch" in
    arm64) test "$(sysctl -n hw.optional.arm64)" = 1; arch=aarch64;;
    x86_64)
        brand=$(sysctl -n machdep.cpu.brand_string)
        case "$brand" in *Intel*) ;; *) exit 1;; esac
        translated=$(sysctl -in sysctl.proc_translated)
        test "$translated" != 1;;
    *) exit 1;;
esac
printf 'macos %s %s %s\\n' "$arch" "$(hostname -s)" "$(sw_vers -productVersion)"
"""
    script = r"""
$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$machine = [Environment]::MachineName
if ($identity.Name -ne ($machine + '\tester')) { exit 1 }
if (-not $identity.Groups -or $identity.Groups.Value -contains 'S-1-5-32-544') { exit 1 }
if ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString() -ne 'X64') { exit 1 }
if (-not [Environment]::Is64BitProcess) { exit 1 }
Write-Output ('windows x86_64 ' + $machine + ' ' + [Environment]::OSVersion.Version)
"""
    encoded = base64.b64encode(script.encode("utf-16le")).decode("ascii")
    return "powershell.exe -NoProfile -NonInteractive -EncodedCommand " + encoded


def check_guest(run, profile, hostname, port, public_key):
    validate_run(run)
    require(profile in TARGETS, "Unregistered guest platform")
    require(re.fullmatch(r"herdr-[a-z0-9]{4,9}", hostname), "Expected a lab hostname")
    require(1024 <= port <= 65535, "Expected a forwarded loopback port")
    fields = public_key.split()
    require(len(fields) >= 2 and fields[0] == "ssh-ed25519"
            and re.fullmatch(r"[A-Za-z0-9+/]{68}", fields[1]), "Expected Ed25519 host key")
    folder = run / profile
    validate_run(folder)
    key = folder / "key"
    require(key.is_file() and not key.is_symlink() and key.stat().st_nlink == 1
            and key.stat().st_uid == run.stat().st_uid and not key.stat().st_mode & 0o077,
            "Expected a private device key")
    alias = f"{hostname}-{profile}"
    pin = folder / "known_hosts"
    expected = f"{alias} ssh-ed25519 {fields[1]}\n"
    if not pin.is_symlink() and not pin.exists():
        with pin.open("x") as stream:
            stream.write(expected)
    require(not pin.is_symlink() and pin.is_file() and pin.read_text() == expected,
            "Host key changed, check the VM console")
    result = subprocess.run([
        "ssh", "-F", "/dev/null", "-T", "-p", str(port), "-i", key,
        "-o", "BatchMode=yes", "-o", "IdentityAgent=none", "-o", "IdentitiesOnly=yes",
        "-o", "StrictHostKeyChecking=yes", "-o", "GlobalKnownHostsFile=/dev/null",
        "-o", f"HostKeyAlias={alias}", "-o", f"UserKnownHostsFile={pin}",
        "-o", "ConnectTimeout=5", "tester@127.0.0.1", command(profile),
    ], capture_output=True, text=True, timeout=60 if profile.startswith("windows-") else 20)
    require(result.returncode == 0, "SSH or guest platform/account check failed")
    facts = result.stdout.split()
    require(len(facts) == 4 and "-".join(facts[:2]) == profile
            and facts[2].lower() == hostname and re.fullmatch(r"[0-9]+(?:\.[0-9]+){1,3}", facts[3]),
            "Guest identity mismatch")
    return dict(profile=profile, hostname=hostname, os_version=facts[3],
                identity="verified", acceptance="not_run")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("profile", choices=TARGETS)
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("init")
    check = actions.add_parser("check")
    check.add_argument("hostname")
    check.add_argument("port", type=int)
    check.add_argument("host_public_key", type=Path)
    args = parser.parse_args()
    validate_run(args.run)
    if args.action == "init":
        folder = args.run / args.profile
        folder.mkdir(mode=0o700)
        call("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", args.profile,
             "-f", folder / "key")
        print((folder / "key.pub").read_text().strip())
    else:
        print(json.dumps(check_guest(args.run, args.profile, args.hostname, args.port,
                                     args.host_public_key.read_text())))


if __name__ == "__main__":
    main()
