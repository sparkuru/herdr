"""Exercise the Windows lab's KVM storage path without installing a guest OS."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import uuid

from devices import call, require, validate_run
from host_state import compare, snapshot
from vm_disk import overlay

OVMF = Path("/usr/share/OVMF")


def firmware_check(disk, variables):
    identity = str(uuid.uuid4())
    commands = ("qmp_capabilities", "query-uuid", "query-kvm", "query-status", "query-block", "quit")
    request = "".join(json.dumps(dict(execute=name, id=name)) + "\n" for name in commands)
    result = subprocess.run([
        "qemu-system-x86_64", "-machine", "q35,accel=kvm", "-cpu", "host",
        "-uuid", identity, "-m", "512M", "-smp", "1", "-nodefaults",
        "-no-user-config", "-display", "none", "-nic", "none", "-qmp", "stdio",
        "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={OVMF}/OVMF_CODE_4M.fd",
        "-drive", f"if=pflash,unit=1,format=raw,file={variables}",
        "-drive", f"if=none,id=system,format=qcow2,file={disk}",
        "-device", "ide-hd,drive=system,bus=ide.0",
    ], text=True, input=request, stdout=subprocess.PIPE, timeout=30, check=True)
    replies = {}
    for line in result.stdout.splitlines():
        message = json.loads(line)
        if "id" in message:
            require("return" in message, f"QMP failed: {message['id']}")
            replies[message["id"]] = message["return"]
    require(set(replies) == set(commands), "Incomplete QMP replies")
    require(replies["query-uuid"]["UUID"].lower() == identity, "VM identity mismatch")
    require(replies["query-kvm"]["enabled"] and replies["query-status"]["running"],
            "Expected a running KVM guest")
    disks = [block["inserted"] for block in replies["query-block"] if block["device"] == "system"]
    require(len(disks) == 1 and disks[0]["file"] == str(disk) and not disks[0]["ro"],
            "Unexpected writable guest disk")
    return identity


def check_storage(work):
    base = work / "fixture.qcow2"
    variables = work / "fixture.fd"
    shutil.copyfile(OVMF / "OVMF_VARS_4M.fd", variables)
    call("qemu-img", "create", "-q", "-f", "qcow2", base, "32M")
    call("qemu-io", "-f", "qcow2", "-c", "write -P 0x42 8M 4k", base)
    base.chmod(0o400)
    variables.chmod(0o400)
    with overlay(work, base, variables) as (disk, nvram):
        identity = firmware_check(disk, nvram)
        call("qemu-io", "-f", "qcow2", "-c", "write -P 0x55 8M 4k",
             "-c", "read -P 0x55 8M 4k", disk)
        with nvram.open("r+b") as stream:
            stream.write(b"changed")
    require(not disk.exists() and not nvram.exists(), "First instance survived cleanup")
    with overlay(work, base, variables) as (disk, nvram):
        call("qemu-io", "-f", "qcow2", "-c", "read -P 0x42 8M 4k", disk)
        require(nvram.read_bytes() == variables.read_bytes(), "NVRAM reset failed")
    require(not disk.exists() and not nvram.exists(), "Reset instance survived cleanup")
    return identity


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    run = parser.parse_args().run
    validate_run(run)
    before = snapshot()
    with tempfile.TemporaryDirectory(dir=run, prefix="kvm-") as tmp:
        identity = check_storage(Path(tmp))
    host = compare(before, snapshot())
    require(set(host.values()) == {"unchanged"}, "Host changed during KVM check")
    print(json.dumps(dict(uuid=identity, backend="kvm", machine="q35",
                          qemu=call("qemu-system-x86_64", "--version").splitlines()[0],
                          disk_reset=True, nvram_reset=True, host=host, windows="not_run"),
                     indent=2))


if __name__ == "__main__":
    main()
