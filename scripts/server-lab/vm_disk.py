"""Disposable writable layers for a standalone qcow2 disk and OVMF variables."""

from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

from devices import validate_run


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def standalone(base):
    # Reject external references before letting qemu-img open the image.
    with base.open("rb") as stream:
        header = stream.read(80)
    if len(header) < 80:
        raise ValueError("Truncated disk header")
    magic, version, offset, size, features = struct.unpack(">4sIQI52xQ", header)
    if (magic != b"QFI\xfb" or version not in (2, 3) or offset or size
            or (version == 3 and features & (1 << 2))):
        raise ValueError("Expected standalone qcow2 without backing or external data")
    info = json.loads(subprocess.check_output(
        ["qemu-img", "info", "-f", "qcow2", "--output=json", base]))
    if "backing-filename" in info or "data-file" in info["format-specific"]["data"]:
        raise ValueError("Unexpected external disk reference")


@contextmanager
def overlay(run: Path, base: Path, variables: Path):
    validate_run(run)
    for path in (base, variables):
        if (run not in path.parents or path.resolve(strict=True) != path
                or not path.is_file() or path.stat().st_nlink != 1):
            raise ValueError(f"Expected regular private fixture under {run}")
    if base == variables or not variables.stat().st_size:
        raise ValueError("Expected separate nonempty OVMF variables")
    standalone(base)
    original = digest(base), digest(variables)
    folder = Path(tempfile.mkdtemp(prefix="vm-", dir=run))
    disk = folder / "disk.qcow2"
    nvram = folder / "vars.fd"
    try:
        shutil.copyfile(variables, nvram)
        nvram.chmod(0o600)
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2",
                        "-b", base, disk], check=True)
        yield disk, nvram
    finally:
        try:
            disk.unlink(missing_ok=True)
            nvram.unlink(missing_ok=True)
            folder.rmdir()
        finally:
            if original != (digest(base), digest(variables)):
                raise RuntimeError("VM baseline disk or firmware variables changed")
