"""Build and read back a private, non-bootable tools CD for a Windows guest."""

import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import tempfile

from devices import call, require, validate_run
from vm_artifacts import TARGETS, sha, verify

PROFILE = "windows-x86_64"
# GitHub release asset SHA-256 values, independent of files in the staging directory.
TOOLS = {
    "OpenSSH-Win64.zip": "b67ff8becd203502190ec42ac7787c24c2cd3325ed7700485fe7a1c83d2a7957",
    "MinGit-2.56.1.2-64-bit.zip": "e9a9cad9be796c049d2bf709aadb728d85615011675b8e0c67548bda66f30d28",
    "ripgrep-16.0.0-x86_64-pc-windows-msvc.zip":
        "f418ae83e63046a94a7b5f3a44bf3a169f66e689164856ecee02547131c73931",
}
HERDR = "herdr-v0.9.5-sparkuru-patch-v0.4.0-0040-windows-x86_64.zip"


def build(run, dist):
    validate_run(run)
    output = run / "tools.iso"
    require(not output.exists() and not output.is_symlink(), "Tools CD already exists")
    public_key = run / PROFILE / "key.pub"
    require(public_key.resolve(strict=True) == public_key and public_key.is_file(),
            "Expected the lab guest public key")
    fields = public_key.read_text().split()
    require(len(fields) == 3 and fields[0] == "ssh-ed25519" and fields[2] == PROFILE,
            "Unexpected public key")
    blob = base64.b64decode(fields[1], validate=True)
    require(len(blob) == 51 and blob[:19] == b"\0\0\0\x0bssh-ed25519\0\0\0\x20",
            "Invalid Ed25519 public key")
    key = public_key.with_name("key")
    require(key.is_file() and not key.is_symlink() and key.stat().st_nlink == 1
            and key.stat().st_uid == os.getuid() and not key.stat().st_mode & 0o077,
            "Expected a private device key")
    require(call("ssh-keygen", "-y", "-P", "", "-f", key).split()[:2] == fields[:2],
            "Key pair mismatch")
    artifact = verify(dist, PROFILE, TARGETS[PROFILE])
    sources = {name: run / "media" / name for name in TOOLS}
    sources[HERDR] = dist / HERDR
    expected = {**TOOLS, HERDR: artifact["archive_sha256"]}
    with tempfile.TemporaryDirectory(dir=run, prefix="cd-") as tmp:
        staging = Path(tmp) / "files"
        staging.mkdir()
        for name, source in sources.items():
            data = source.read_bytes()
            require(sha(data) == expected[name], f"Checksum mismatch for {name}")
            (staging / name).write_bytes(data)
        public = (" ".join(fields) + "\n").encode("ascii")
        (staging / "tester.pub").write_bytes(public)
        expected["tester.pub"] = sha(public)
        checksums = "".join(f"{value}  {name}\n" for name, value in expected.items()).encode()
        (staging / "SHA256SUMS").write_bytes(checksums)
        expected["SHA256SUMS"] = sha(checksums)
        image = Path(tmp) / "tools.iso"
        call("genisoimage", "-quiet", "-J", "-V", "HERDR_TOOLS", "-o", image, staging)
        paths = call("isoinfo", "-J", "-i", image, "-f").splitlines()
        require(sorted(paths) == sorted("/" + name for name in expected),
                "Unexpected tools CD contents")
        for name, digest in expected.items():
            contents = subprocess.check_output(["isoinfo", "-J", "-i", image, "-x", "/" + name])
            require(sha(contents) == digest, f"CD readback failed for {name}")
        image.chmod(0o400)
        os.link(image, output)
    return dict(sha256=sha(output.read_bytes()), files=expected)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("dist", type=Path)
    args = parser.parse_args()
    print(json.dumps(build(args.run, args.dist), indent=2))
