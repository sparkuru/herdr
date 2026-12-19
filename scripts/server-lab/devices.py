"""Manage isolated Linux SSH devices from the lab-aio Docker host."""

import argparse
import json
import os
from pathlib import Path
import re
import secrets
import subprocess

LAB = Path("/opt/herdr-workspace/lab")
BASELINE = ("full", "empty", "no-git", "no-rg", "old")
VARIANTS = ("alpine", "arm64", "readonly", "quota")
PROFILES = BASELINE + VARIANTS
REPO = "/home/tester/repo"
QUOTA_OPTIONS = "size=1m,uid=1000,gid=1000"
LABEL = "dev.herdr.lab"

SAMPLES = """
cd /home/tester
mkdir -p repo plain
echo 'RemoteDemo plain' > plain/README.md
git init -q repo
cd repo
echo '# RemoteDemo' > README.md
git add README.md
git -c user.name=Tester -c user.email=tester@example.invalid commit -qm baseline
echo 'RemoteDemo edited' >> README.md
echo 'RemoteDemo staged' > staged.txt
git add staged.txt
echo 'RemoteDemo new' > untracked.txt
test "$(git status --porcelain)" = " M README.md
A  staged.txt
?? untracked.txt"
cd ..
if git -C plain rev-parse --is-inside-work-tree 2>/dev/null; then exit 1; fi
rg -q RemoteDemo repo
rg -q RemoteDemo plain
sha256sum repo/README.md repo/staged.txt repo/untracked.txt plain/README.md
"""


def call(*args):
    return subprocess.check_output(args, text=True).strip()


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def config(folder, alias, port):
    return f"""Host {alias}
    HostName 127.0.0.1
    Port {port}
    User tester
    HostKeyAlias {alias}
    UserKnownHostsFile {folder}/known_hosts
    StrictHostKeyChecking yes
    IdentityFile {folder}/key
    IdentitiesOnly yes
    IdentityAgent none
    ForwardAgent no
    BatchMode yes
    ConnectTimeout 5
"""


def inspect_device(folder, record):
    cid = record["id"]
    require(re.fullmatch("[a-f0-9]{64}", cid), "Invalid container ID")
    info = json.loads(call("docker", "container", "inspect", cid))[0]
    alias = record["alias"]
    expected = {REPO: QUOTA_OPTIONS} if folder.name == "quota" else {}
    require(not info["Mounts"] and (info["HostConfig"].get("Tmpfs") or {}) == expected,
            "Unexpected device mounts")
    require(re.fullmatch(f"herdr-{folder.name}-[a-f0-9]{{16}}", alias)
            and record["profile"] == folder.name and record["owner"] == folder.owner()
            and record["os"] == "Linux" and record["cpu"] == ("aarch64" if folder.name == "arm64" else "x86_64")
            and record["backend"] == ("docker-qemu" if folder.name == "arm64" else "docker")
            and info["Id"] == cid and info["Name"] == "/" + alias
            and info["Config"]["Hostname"] == alias
            and info["Config"]["Labels"].get(LABEL) == str(folder), "Device ownership mismatch")
    return info


def verify(folder, record):
    info = inspect_device(folder, record)
    alias = record["alias"]
    port = record["port"]
    expected = [{"HostIp": "127.0.0.1", "HostPort": str(port)}]
    require(record["address"] == "127.0.0.1" and record["image"] == info["Image"]
            and info["NetworkSettings"]["Ports"]["22/tcp"] == expected
            and (folder / "config").read_text() == config(folder, alias, port),
            "Unexpected SSH target")
    public = call("docker", "exec", record["id"], "cat", "/etc/ssh/ssh_host_ed25519_key.pub")
    require((folder / "known_hosts").read_text() == f"{alias} {public}\n",
            "Unexpected SSH host key")
    identity = call("ssh", "-F", folder / "config", alias, "hostname; id -un; uname -sm")
    require(identity == f"{alias}\ntester\nLinux {record['cpu']}", "Unexpected device identity")


def provision(folder, record, binary, two_users=False):
    cid = record["id"]
    alias = record["alias"]
    info = inspect_device(folder, record)
    port = int(info["NetworkSettings"]["Ports"]["22/tcp"][0]["HostPort"])
    call("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", folder / "key")
    call("docker", "cp", folder / "key.pub", f"{cid}:/etc/ssh/lab.pub")
    users = " -o AllowUsers=tester -o AllowUsers=tester2" if two_users else " -o AllowUsers=tester"
    setup_user = "useradd -m -s /bin/bash tester2\n" if two_users else ""
    call("docker", "exec", cid, "sh", "-ec", f"""
        {setup_user}
        chown root:root /etc/ssh/lab.pub
        chmod 644 /etc/ssh/lab.pub
        ssh-keygen -A
        /usr/sbin/sshd -o AuthorizedKeysFile=/etc/ssh/lab.pub \
            -o AuthenticationMethods=publickey{users}
    """)
    public = call("docker", "exec", cid, "cat", "/etc/ssh/ssh_host_ed25519_key.pub")
    (folder / "known_hosts").write_text(f"{alias} {public}\n")
    (folder / "config").write_text(config(folder, alias, port))
    record.update(port=port, address="127.0.0.1", image=info["Image"])
    verify(folder, record)
    user = ("docker", "exec", "-u", "tester", "-e", "HOME=/home/tester", cid)
    hashes = call(*user, "sh", "-ec", SAMPLES)
    record["samples"] = {name: digest for digest, name in
                         (line.split() for line in hashes.splitlines())}
    if folder.name == "readonly":
        call(*user, "chmod", "0555", REPO)
    if folder.name in ("no-git", "no-rg"):
        tool = folder.name[3:]
        call("docker", "exec", cid, "rm", f"/usr/bin/{tool}")
        call(*user, "sh", "-ec", f"if command -v {tool}; then exit 1; fi")
    if folder.name == "empty":
        call(*user, "sh", "-ec", "if command -v herdr; then exit 1; fi")
        record.update(version=None, sha256=None)
    else:
        target = "/usr/local/bin/herdr"
        call("docker", "cp", binary, f"{cid}:{target}")
        call("docker", "exec", cid, "chmod", "755", target)
        digest = call(*user, "sha256sum", target).split()[0]
        require(digest == call("sha256sum", binary).split()[0], "Binary mismatch")
        record.update(version=call(*user, target, "--version"), sha256=digest,
                      source=str(binary))


def destroy(folder, record):
    require(re.fullmatch("[a-f0-9]{64}", record["id"]), "Invalid container ID")
    archive = folder.with_name(f"{folder.name}-{record['id'][:12]}")
    require(not archive.exists() and not archive.is_symlink(), "Archive already exists")
    marker = folder / "reclaiming"
    if marker.exists():
        require(not marker.is_symlink() and marker.read_text() == record["id"],
                "Invalid cleanup marker")
        # A successful empty listing distinguishes an interrupted removal from
        # an unreachable Docker daemon. Never delete another container by name.
        if not call("docker", "ps", "-aq", "--no-trunc", "--filter", "id=" + record["id"]):
            require(not (folder / "key").exists(), "Unexpected credential after removal")
            folder.rename(archive)
            return
    inspect_device(folder, record)
    # A killed probe may leave its client alive with a copy of the device key.
    label = LABEL + ".client"
    clients = call("docker", "ps", "-aq", "--no-trunc", "--filter",
                   f"label={label}={record['id']}")
    for client in clients.splitlines():
        info = json.loads(call("docker", "container", "inspect", client))[0]
        require(info["Id"] == client and not info["Mounts"]
                and info["Config"]["Labels"].get(label) == record["id"]
                and info["Config"]["Image"] == "herdr-lab:linux"
                and info["Config"]["Cmd"] == ["sleep", "infinity"],
                "Unexpected client ownership")
        call("docker", "rm", "-f", client)
    (folder / "key").unlink(missing_ok=True)
    if not marker.exists():
        with marker.open("x") as output:
            output.write(record["id"])
    call("docker", "rm", "-f", record["id"])
    folder.rename(archive)


def create(folder, two_users=False):
    arm = folder.name == "arm64"
    arch = "arm64" if arm else "amd64"
    cpu = "aarch64" if arm else "x86_64"
    image = "herdr-lab:" + (arch if folder.name in ("alpine", "arm64") else "linux")
    host = call("uname", "-m")
    require(host == "x86_64", "Expected x86_64 lab host")
    if arm:
        handler = Path("/proc/sys/fs/binfmt_misc/qemu-aarch64")
        require(handler.is_file() and handler.read_text().startswith("enabled\n"),
                "ARM64 unverified: QEMU binfmt unavailable")
    platform = call("docker", "image", "inspect", "--format", "{{.Os}}/{{.Architecture}}", image)
    require(platform == "linux/" + arch, "Image platform mismatch")
    binary = folder.parent / {"old": "old-herdr", "arm64": "herdr-aarch64",
                              "alpine": "herdr-x86_64"}.get(folder.name, "herdr")
    if folder.name != "empty":
        require(binary.is_file() and not binary.is_symlink(), f"Missing regular file {binary}")
        with binary.open("rb") as stream:
            header = stream.read(20)
        require(header[:6] == b"\x7fELF\x02\x01" and
                int.from_bytes(header[18:20], "little") == (183 if arm else 62),
                "Unexpected ELF architecture")
    options = ["--tmpfs", REPO + ":" + QUOTA_OPTIONS] if folder.name == "quota" else []
    folder.mkdir(mode=0o700)
    alias = f"herdr-{folder.name}-{secrets.token_hex(8)}"
    cid = call("docker", "run", "-d", "--init", "--platform", platform, *options,
               "--name", alias, "--hostname", alias, "--label", f"{LABEL}={folder}",
               "-p", "127.0.0.1::22", "--entrypoint", "sleep", image, "infinity")
    record = dict(alias=alias, id=cid, profile=folder.name, owner=folder.owner(),
                  os="Linux", cpu=cpu, host_cpu=host, platform=platform,
                  binary_cpu=None if folder.name == "empty" else cpu,
                  backend="docker-qemu" if arm else "docker")
    manifest = folder / "device.json"
    manifest.write_text(json.dumps(record))
    try:
        provision(folder, record, binary, two_users)
        temp = folder / "device.tmp"
        temp.write_text(json.dumps(record, indent=2) + "\n")
        temp.replace(manifest)
    except (Exception, SystemExit, KeyboardInterrupt):
        destroy(folder, record)
        raise
    return record


def validate_run(run):
    require(run.resolve(strict=True) == run and LAB in run.parents
            and re.fullmatch(r"[/A-Za-z0-9_.-]+", str(run))
            and run.is_dir() and run.stat().st_uid == os.getuid()
            and not run.stat().st_mode & 0o077, "Expected private lab run directory")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("create", "verify", "destroy"))
    parser.add_argument("run", type=Path)
    parser.add_argument("profile", choices=PROFILES)
    parser.add_argument("--two-users", action="store_true",
                        help="create tester2 on an empty device before sshd starts")
    args = parser.parse_args()
    require(not args.two_users or (args.action == "create" and args.profile == "empty"),
            "--two-users is allowed only with create empty")
    run = args.run
    validate_run(run)
    folder = run / args.profile
    require(not folder.is_symlink(), "Unexpected profile symlink")
    if args.action == "create":
        record = create(folder, args.two_users)
    else:
        if args.action == "destroy" and not folder.exists():
            return
        record = json.loads((folder / "device.json").read_text())
        if args.action == "verify":
            verify(folder, record)
        else:
            destroy(folder, record)
    print(json.dumps(record))


if __name__ == "__main__":
    main()
