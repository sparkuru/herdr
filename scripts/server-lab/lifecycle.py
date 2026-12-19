"""Verify the Linux lifecycle contract on disposable local and SSH guests.

The script is intentionally an acceptance harness, not a provisioning helper.
It only accepts a private RUN directory and always reclaims the device it
created.  The normal run is intended for lab-aio; ``--self-test`` exercises
only filesystem helpers and does not start Docker, SSH, tmux, or Herdr.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


DEVICE_SCRIPT = Path(__file__).with_name("devices.py")
PROFILE = "empty"
CLIENT_IMAGE = "herdr-lab:linux"
CLIENT_BINARY = "/usr/local/bin/herdr"
TMUX_SESSION = "lifecycle"
UPLOAD_PROMPT = "[Y/n]"
MIGRATION_PROMPTS = (
    "Copy existing data? [y/yes or n/no]",
    "copy the listed migration data before starting the remote server? [y/N]",
)
MISSING_MARKER = "Herdr not found"


class HarnessError(RuntimeError):
    """Raised when an acceptance assertion fails."""


def require(condition: bool, message: str) -> None:
    """Raise a concise acceptance error when a contract is not met."""
    if not condition:
        raise HarnessError(message)


def sha256(path: Path) -> str:
    """Return the SHA-256 digest of a regular file."""
    require(path.is_file() and not path.is_symlink(), f"Missing regular file: {path}")
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def command(*args: str, check: bool = True, timeout: int = 30,
            env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    """Run a local command without a shell and return captured text."""
    return subprocess.run(
        list(args),
        check=check,
        capture_output=True,
        text=True,
        timeout=timeout,
        env=env,
    )


def device_action(action: str, run: Path, two_users: bool = False) -> dict[str, object]:
    """Use the existing device API and decode its manifest."""
    args = ["python3", str(DEVICE_SCRIPT), action, str(run), PROFILE]
    if action == "create" and two_users:
        args.append("--two-users")
    result = command(*args)
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise HarnessError(f"devices.py returned invalid JSON: {result.stdout!r}") from error


def assert_private_run(run: Path) -> None:
    """Validate the same private-run boundary used by devices.py."""
    resolved = run.resolve(strict=True)
    require(resolved == run and run.is_dir(), "RUN must be an existing directory")
    require(run.stat().st_uid == os.getuid(), "RUN is not owned by the invoking user")
    require((run.stat().st_mode & 0o077) == 0, "RUN must have mode 0700")


def copy_client_material(client: str, device_dir: Path) -> None:
    """Install only generated test material into the disposable client."""
    for source in (device_dir / "key", device_dir / "known_hosts", device_dir / "config"):
        require(source.is_file(), f"Missing generated SSH material: {source.name}")
    command("docker", "exec", client, "mkdir", "-p", "/root/.ssh",
            "/root/.config/herdr", str(device_dir))
    # devices.py writes absolute IdentityFile and UserKnownHostsFile entries.
    # Mirror those paths, as probe.py does, rather than rewriting the config.
    command("docker", "cp", str(device_dir / "key"), f"{client}:{device_dir}/key")
    command("docker", "cp", str(device_dir / "known_hosts"),
            f"{client}:{device_dir}/known_hosts")
    command("docker", "cp", str(device_dir / "config"), f"{client}:/root/.ssh/config")
    command(
        "docker", "exec", client, "sh", "-ec",
        f"chown root:root /root/.ssh/config {device_dir}/key "
        f"{device_dir}/known_hosts && chmod 600 /root/.ssh/config "
        f"{device_dir}/key {device_dir}/known_hosts && "
        "printf '%s\\n' 'onboarding = false' > /root/.config/herdr/config.toml",
    )


def client_exec(client: str, *args: str, check: bool = True,
                timeout: int = 30) -> subprocess.CompletedProcess[str]:
    """Execute a command in the disposable client container."""
    return command("docker", "exec", client, *args, check=check, timeout=timeout)


def client_copy(client: str, source: Path, target: str) -> None:
    """Copy a generated local file into the disposable client."""
    command("docker", "cp", str(source), f"{client}:{target}")


def client_run(client: str, *args: str, home: str = "/root",
               herdr_home: str | None = None, check: bool = True,
               timeout: int = 30) -> subprocess.CompletedProcess[str]:
    """Run the new executable in an isolated client home."""
    env = ["HOME=" + home, "PATH=/usr/local/bin:/usr/bin:/bin"]
    if herdr_home is not None:
        env.append("HERDR_HOME=" + herdr_home)
    return client_exec(client, "env", *env, CLIENT_BINARY, *args,
                       check=check, timeout=timeout)


def tmux_exec(client: str, *args: str, check: bool = True) -> str:
    """Run a tmux command in the disposable client."""
    return client_exec(client, "tmux", *args, check=check).stdout


def wait_for_screen(client: str, marker: str, name: str, report: Path,
                    timeout: float = 20.0) -> str:
    """Capture a tmux screen until a marker appears."""
    deadline = time.monotonic() + timeout
    frame = ""
    while time.monotonic() < deadline:
        frame = tmux_exec(client, "capture-pane", "-p", "-t", TMUX_SESSION)
        if marker in frame:
            (report / f"{name}.txt").write_text(frame + "\n")
            return frame
        time.sleep(0.25)
    (report / f"{name}.txt").write_text(frame + "\n")
    raise HarnessError(f"Missing {marker!r} in {name} screen")


def wait_for_any_screen(client: str, markers: tuple[str, ...], name: str,
                        report: Path, timeout: float = 20.0) -> str:
    """Capture a tty until any one of the supplied markers appears."""
    deadline = time.monotonic() + timeout
    frame = ""
    while time.monotonic() < deadline:
        frame = tmux_exec(client, "capture-pane", "-p", "-t", TMUX_SESSION)
        if any(marker in frame for marker in markers):
            (report / f"{name}.txt").write_text(frame + "\n")
            return frame
        time.sleep(0.25)
    (report / f"{name}.txt").write_text(frame + "\n")
    raise HarnessError(f"Missing one of {markers!r} in {name} screen")


def migration_prompt_present(frame: str) -> bool:
    """Recognize the migration question, not an incidental screen fragment."""
    return any(prompt in frame for prompt in MIGRATION_PROMPTS)


def wait_for_migration_prompt(client: str, name: str, report: Path,
                              timeout: float = 20.0) -> str:
    """Wait for the exact migration question and its response control."""
    deadline = time.monotonic() + timeout
    frame = ""
    while time.monotonic() < deadline:
        frame = tmux_exec(client, "capture-pane", "-p", "-t", TMUX_SESSION)
        if migration_prompt_present(frame):
            (report / f"{name}.txt").write_text(frame + "\n")
            return frame
        time.sleep(0.25)
    (report / f"{name}.txt").write_text(frame + "\n")
    raise HarnessError(f"Missing exact migration prompt in {name} screen")


def start_tmux(client: str, command_line: str) -> None:
    """Start a 130x40 real tty and submit one command."""
    tmux_exec(client, "new-session", "-d", "-s", TMUX_SESSION, "-x", "130", "-y", "40")
    tmux_exec(client, "send-keys", "-t", TMUX_SESSION, command_line, "Enter")


def stop_tmux(client: str) -> None:
    """Best-effort cleanup for the client tmux session."""
    tmux_exec(client, "kill-session", "-t", TMUX_SESSION, check=False)


def send_keys(client: str, *keys: str) -> None:
    """Send literal acceptance input to the current tty."""
    tmux_exec(client, "send-keys", "-t", TMUX_SESSION, *keys)


def prepare_second_user(client: str, device: dict[str, object],
                        device_dir: Path) -> str:
    """Prepare a client config for the pre-provisioned disposable SSH user."""
    alias = str(device["alias"])
    second_alias = alias + "-second"
    config = (device_dir / "config").read_text()
    second_config = (
        config.replace(f"Host {alias}", f"Host {second_alias}", 1)
        .replace("User tester", "User tester2", 1)
    )
    require(f"HostKeyAlias {alias}" in second_config,
            "Second SSH config lost the original HostKeyAlias")
    second_config_path = device_dir / "two-user-config"
    second_config_path.write_text(second_config)
    combined_config_path = device_dir / "two-user-combined-config"
    combined_config_path.write_text(config + "\n" + second_config)
    command("docker", "exec", client, "mkdir", "-p", str(device_dir))
    command("docker", "cp", str(device_dir / "key"), f"{client}:{device_dir}/key")
    command("docker", "cp", str(second_config_path),
            f"{client}:/root/.ssh/two-user-config")
    command("docker", "cp", str(combined_config_path),
            f"{client}:/root/.ssh/config")
    command(
        "docker", "exec", client, "sh", "-ec",
        f"chown root:root /root/.ssh/config {device_dir}/key "
        f"/root/.ssh/two-user-config && chmod 600 /root/.ssh/config "
        f"{device_dir}/key /root/.ssh/two-user-config",
    )
    identity = client_exec(
        client, "ssh", "-F", "/root/.ssh/two-user-config", second_alias,
        "id", "-un",
    ).stdout.strip()
    require(identity == "tester2", f"Unexpected second guest username: {identity!r}")
    uid = client_exec(
        client, "ssh", "-F", "/root/.ssh/two-user-config", second_alias,
        "id", "-u",
    ).stdout.strip()
    require(uid != "0", "Second guest identity unexpectedly has root UID")
    return second_alias


def remote_status(client: str, alias: str, report: Path, name: str) -> dict[str, object]:
    """Read remote status without starting or installing a server."""
    result = client_exec(client, "herdr", "--remote", alias, "status", "--json",
                         check=False)
    (report / f"{name}.json").write_text(result.stdout)
    (report / f"{name}.log").write_text(result.stderr)
    try:
        data = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise HarnessError(f"Invalid {name} status JSON") from error
    require(isinstance(data, dict), f"{name} status JSON was not an object")
    return {"returncode": result.returncode, "data": data}


def remote_cli(client: str, alias: str, *args: str,
               check: bool = True) -> subprocess.CompletedProcess[str]:
    """Run a native remote command without adding a second Herdr executable."""
    return client_exec(client, "herdr", "--remote", alias, *args, check=check)


def remote_json(client: str, alias: str, name: str, *args: str) -> dict[str, object]:
    """Run a remote command that promises one JSON object."""
    result = remote_cli(client, alias, *args, "--json")
    try:
        data = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise HarnessError(f"Invalid {name} JSON: {result.stdout!r}") from error
    require(isinstance(data, dict), f"{name} JSON was not an object")
    return data


def assert_missing_status(status: dict[str, object]) -> None:
    """Require the empty target to be observed before any upload."""
    data = status["data"]
    require(isinstance(data, dict), "Initial status JSON was not an object")
    require(status["returncode"] == 1, "Initial remote status unexpectedly succeeded")
    error = data.get("error")
    require(isinstance(error, str) and error.startswith(MISSING_MARKER),
            f"Initial status error was not {MISSING_MARKER!r}: {data!r}")


def remote_path_digest(client: str, alias: str, path: str) -> str:
    """Read one target digest over the registered SSH alias."""
    result = client_exec(client, "ssh", alias, "sha256sum", path)
    return result.stdout.split()[0]


def managed_remote_path(status: dict[str, object]) -> str:
    """Derive the new managed install path from the reported server version."""
    data = status["data"]
    server = data.get("server")
    require(isinstance(server, dict), "Status omitted the server object")
    version = server.get("version")
    require(isinstance(version, str) and version, "Status omitted server version")
    return f"/home/tester/.herdr/packages/installed/{version}/herdr"


def ssh_command(client: str, alias: str, command_line: str,
                config: str | None = None) -> subprocess.CompletedProcess[str]:
    """Run one complete remote command through a selected generated config."""
    args = ["ssh"]
    if config is not None:
        args.extend(["-F", config])
    args.extend([alias, command_line])
    return client_exec(client, *args)


def ssh_json(client: str, alias: str, command_line: str,
             config: str | None = None) -> dict[str, object]:
    """Decode JSON emitted by one native SSH command."""
    result = ssh_command(client, alias, command_line, config)
    try:
        data = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise HarnessError(f"Invalid SSH JSON: {result.stdout!r}") from error
    require(isinstance(data, dict), "SSH JSON was not an object")
    return data


def migration_ssh_json(client: str, alias: str, binary: str,
                       home: str | None = None,
                       config: str | None = None) -> dict[str, object]:
    """Inspect migration state using the native binary on one guest."""
    prefix = f"HERDR_HOME={home} " if home is not None else ""
    return ssh_json(client, alias, f"{prefix}{binary} migration inspect", config)


def migration_ssh_decide(client: str, alias: str, binary: str, decision: str,
                         home: str, config: str | None = None) -> None:
    """Record an explicit native migration decision on one guest."""
    ssh_command(client, alias, f"HERDR_HOME={home} {binary} migration {decision}",
                config)


def exercise_two_users(client: str, tester_alias: str, tester_binary: str,
                       second_alias: str, report: Path) -> None:
    """Exercise independent default and explicit migration homes for both users."""
    tester_default = migration_ssh_json(client, tester_alias, tester_binary)
    require(tester_default.get("pending") is False,
            "Tester default migration remained pending")
    tester_default_records = json.loads(client_exec(
        client, "ssh", tester_alias,
        "cat /home/tester/.herdr/state/migration-check.json",
    ).stdout)
    require(
        isinstance(tester_default_records, list)
        and tester_default_records[-1]["decision"] == "decline"
        and tester_default_records[-1]["completed"] is True,
        f"Tester default migration record was unexpected: {tester_default_records!r}",
    )
    tester_explicit = "/home/tester/independent-herdr"
    tester_explicit_state = migration_ssh_json(
        client, tester_alias, tester_binary, tester_explicit
    )
    require(tester_explicit_state.get("pending") is True,
            "Tester explicit migration was not pending")
    migration_ssh_decide(
        client, tester_alias, tester_binary, "accept", tester_explicit
    )
    tester_records = json.loads(client_exec(
        client, "ssh", tester_alias,
        f"cat {tester_explicit}/state/migration-check.json",
    ).stdout)
    require(
        isinstance(tester_records, list)
        and tester_records[-1]["decision"] == "accept"
        and tester_records[-1]["completed"] is True,
        f"Tester explicit migration record was unexpected: {tester_records!r}",
    )

    second_config = "/root/.ssh/two-user-config"
    second_source = (
        "mkdir -p /home/tester2/.config/herdr && "
        "printf '%s\\n' 'onboarding = false' '# second lifecycle source' "
        "> /home/tester2/.config/herdr/config.toml"
    )
    ssh_command(client, second_alias, second_source, second_config)
    start_tmux(client, f"herdr --remote {second_alias}")
    wait_for_screen(client, UPLOAD_PROMPT, "second-install-prompt", report)
    send_keys(client, "y", "Enter")
    wait_for_migration_prompt(client, "second-migration-prompt", report)
    send_keys(client, "y", "Enter")
    wait_for_screen(client, "tester2@" + tester_alias + ":", "second-first", report)
    stop_tmux(client)

    second_binary = client_exec(
        client, "ssh", "-F", second_config, second_alias,
        "find .herdr/packages/installed -mindepth 2 -maxdepth 2 "
        "-type f -name herdr -print",
    ).stdout.strip()
    require(second_binary.startswith(".herdr/packages/installed/"),
            f"Second managed binary path was unexpected: {second_binary!r}")
    default_state = migration_ssh_json(
        client, second_alias, second_binary, config=second_config
    )
    require(default_state.get("pending") is False,
            "Second user's default migration remained pending")
    default_records = json.loads(client_exec(
        client, "ssh", "-F", second_config, second_alias,
        "cat /home/tester2/.herdr/state/migration-check.json",
    ).stdout)
    require(
        isinstance(default_records, list)
        and default_records[-1]["decision"] == "accept"
        and default_records[-1]["completed"] is True,
        f"Second default migration record was unexpected: {default_records!r}",
    )
    explicit = "/home/tester2/independent-herdr"
    explicit_state = migration_ssh_json(
        client, second_alias, second_binary, explicit, second_config
    )
    require(explicit_state.get("pending") is True,
            "Second user's explicit migration was not pending")
    migration_ssh_decide(
        client, second_alias, second_binary, "decline", explicit, second_config
    )
    records = json.loads(
        client_exec(
            client, "ssh", "-F", second_config, second_alias,
            f"cat {explicit}/state/migration-check.json",
        ).stdout
    )
    require(
        isinstance(records, list) and records[-1]["decision"] == "decline"
        and records[-1]["completed"] is True,
        f"Second explicit migration record was unexpected: {records!r}",
    )
    (report / "two-users.json").write_text(json.dumps({
        "tester_user": "tester",
        "second_user": "tester2",
        "tester_default_pending": tester_default["pending"],
        "tester_default_decision": tester_default_records[-1]["decision"],
        "tester_explicit_decision": tester_records[-1]["decision"],
        "default_pending": default_state["pending"],
        "default_decision": default_records[-1]["decision"],
        "explicit_decision": records[-1]["decision"],
    }, indent=2) + "\n")
def exercise_remote(client: str, device: dict[str, object], report: Path,
                    expected_digest: str, second_alias: str | None = None) -> None:
    """Exercise read-only status, first tty consent, reconnect, and stop."""
    alias = str(device["alias"])
    before = remote_status(client, alias, report, "remote-before")
    assert_missing_status(before)
    print("remote: initial missing status", flush=True)
    username = client_exec(client, "ssh", alias, "id", "-un").stdout.strip()
    require(username == "tester", f"Unexpected disposable guest username: {username!r}")
    client_exec(
        client, "ssh", alias,
        "mkdir -p /home/tester/.config/herdr && "
        "printf '%s\\n' 'onboarding = false' '# lifecycle migration source' "
        "> /home/tester/.config/herdr/config.toml",
    )
    source_digest = client_exec(
        client, "ssh", alias, "sha256sum", "/home/tester/.config/herdr/config.toml",
    ).stdout.split()[0]

    start_tmux(client, f"herdr --remote {alias}")
    frame = wait_for_screen(client, UPLOAD_PROMPT, "remote-install-prompt", report)
    require(UPLOAD_PROMPT in frame, "Remote install did not present its consent prompt")
    send_keys(client, "n", "Enter")
    wait_for_any_screen(client, ("cancel", "Cancel"), "remote-install-cancelled", report)
    stop_tmux(client)
    assert_missing_status(remote_status(client, alias, report, "remote-refused"))

    start_tmux(client, f"herdr --remote {alias}")
    wait_for_screen(client, UPLOAD_PROMPT, "remote-install-accepted-prompt", report)
    send_keys(client, "y", "Enter")
    wait_for_migration_prompt(client, "remote-migration-prompt", report)
    send_keys(client, "n", "Enter")
    wait_for_screen(client, alias + ":", "remote-first", report)
    remote_record = json.loads(client_exec(
        client, "ssh", alias, "cat",
        "/home/tester/.herdr/state/migration-check.json",
    ).stdout)
    require(isinstance(remote_record, list)
            and remote_record[-1]["decision"] == "decline"
            and remote_record[-1]["completed"] is True,
            f"Remote migration refusal was not recorded: {remote_record!r}")
    running = remote_status(client, alias, report, "remote-running")
    managed_path = managed_remote_path(running)
    installed = remote_path_digest(client, alias, managed_path)
    require(installed == expected_digest,
            "Remote installed digest differs from RUN/herdr")
    require(running["returncode"] == 0, "Remote status failed after first connection")
    server = running["data"]["server"]
    require(isinstance(server, dict) and server.get("running") is True,
            "Remote status did not report a running server")
    print("remote: accepted empty-device upload", flush=True)
    stop_tmux(client)
    if second_alias is not None:
        exercise_two_users(client, alias, managed_path, second_alias, report)

    for attempt in ("first", "second"):
        result = remote_cli(client, alias, "server", "stop", "--all", check=False)
        (report / f"remote-stop-{attempt}.log").write_text(
            result.stdout + result.stderr
        )
        require(result.returncode == 0,
                f"Native remote stop --all failed on {attempt} invocation")
    print("remote: native stop --all is idempotent", flush=True)

    stopped = remote_status(client, alias, report, "remote-stopped")
    stopped_server = stopped["data"].get("server")
    require(stopped["returncode"] == 0 and isinstance(stopped_server, dict)
            and stopped_server.get("running") is False,
            f"Remote stop did not leave a stopped server: {stopped!r}")

    start_tmux(client, f"herdr --remote {alias}")
    wait_for_screen(client, alias + ":", "remote-reconnect", report)
    reconnected = remote_path_digest(client, alias, managed_path)
    require(reconnected == installed, "Reconnect replaced the installed executable")
    reconnected_status = remote_status(client, alias, report, "remote-reconnected")
    reconnected_server = reconnected_status["data"].get("server")
    require(reconnected_status["returncode"] == 0
            and isinstance(reconnected_server, dict)
            and reconnected_server.get("running") is True,
            f"Reconnect did not restore a running server: {reconnected_status!r}")
    print("remote: live stop then reconnect preserved installed digest", flush=True)
    stop_tmux(client)

    inventory = client_exec(
        client, "ssh", alias,
        "sha256sum repo/README.md repo/staged.txt repo/untracked.txt",
    ).stdout
    first_uninstall = remote_json(client, alias, "uninstall-inspect",
                                  "uninstall", "--inspect")
    require(first_uninstall.get("installed") is True,
            "SSH uninstall inspection did not find the managed install")
    plan_digest = first_uninstall.get("plan_digest")
    require(isinstance(plan_digest, str) and len(plan_digest) == 64,
            "SSH uninstall inspection omitted PLAN_DIGEST")
    require(isinstance(plan_digest, str), "PLAN_DIGEST was not text")
    removed = remote_json(client, alias, "uninstall",
                          "uninstall", "--confirm", plan_digest)
    require(removed.get("removed") is True and removed.get("purge_data") is False,
            f"SSH uninstall did not remove only the program: {removed!r}")
    assert_missing_status(remote_status(client, alias, report, "remote-uninstalled"))

    start_tmux(client, f"herdr --remote {alias}")
    wait_for_screen(client, UPLOAD_PROMPT, "remote-reinstall-prompt", report)
    send_keys(client, "y", "Enter")
    wait_for_screen(client, alias + ":", "remote-reinstall", report)
    remote_reinstall_record = json.loads(client_exec(
        client, "ssh", alias, "cat",
        "/home/tester/.herdr/state/migration-check.json",
    ).stdout)
    require(isinstance(remote_reinstall_record, list)
            and remote_reinstall_record[-1]["decision"] == "decline"
            and remote_reinstall_record[-1]["completed"] is True,
            "Remote reinstall did not retain the declined migration decision")
    reinstall_status = remote_status(client, alias, report, "remote-reinstalled")
    require(reinstall_status["returncode"] == 0,
            "Remote reinstall did not restore status")
    stop_tmux(client)
    stopped_before_purge = remote_cli(client, alias, "server", "stop", "--all",
                                      check=False)
    require(stopped_before_purge.returncode == 0,
            "Could not stop the remote server before purge inspection")

    purge_inspect = remote_json(client, alias, "uninstall-purge-inspect",
                                "uninstall", "--inspect", "--purge-data")
    purge_digest = purge_inspect.get("plan_digest")
    data_plan_digest = purge_inspect.get("data_plan_digest")
    require(isinstance(purge_digest, str) and len(purge_digest) == 64
            and isinstance(data_plan_digest, str) and len(data_plan_digest) == 64,
            "Purge inspection omitted PLAN_DIGEST or DATA_PLAN_DIGEST")
    require(isinstance(purge_digest, str) and isinstance(data_plan_digest, str),
            "Purge digests were not text")
    purged = remote_json(
        client, alias, "uninstall-purge", "uninstall", "--purge-data",
        "--confirm", purge_digest, "--confirm-data", data_plan_digest,
    )
    require(purged.get("removed") is True and purged.get("purge_data") is True,
            f"SSH purge uninstall did not complete: {purged!r}")
    assert_missing_status(remote_status(client, alias, report, "remote-purged"))
    remaining = client_exec(
        client, "ssh", alias,
        "sha256sum repo/README.md repo/staged.txt repo/untracked.txt",
    ).stdout
    require(remaining == inventory, "Uninstall changed unrelated project files")
    remaining_source = client_exec(
        client, "ssh", alias, "sha256sum", "/home/tester/.config/herdr/config.toml",
    ).stdout.split()[0]
    require(remaining_source == source_digest,
            "Purge uninstall changed the migration source")
    print("remote: inspect, confirm, reinstall, and purge preserved project files",
          flush=True)


def write_fixture(client: str, path: str, payload: bytes) -> str:
    """Create a migration fixture inside the disposable client."""
    with tempfile.NamedTemporaryFile(prefix="lifecycle-", delete=False) as stream:
        stream.write(payload)
        source = Path(stream.name)
    try:
        client_exec(client, "mkdir", "-p", str(Path(path).parent))
        client_copy(client, source, path)
    finally:
        source.unlink(missing_ok=True)
    return hashlib.sha256(payload).hexdigest()


def migration_record(client: str, path: str, decision: str) -> dict[str, object]:
    """Read and validate one migration record against migration.rs."""
    records = json.loads(client_exec(client, "cat", path).stdout)
    require(isinstance(records, list) and records, "Migration record list was empty")
    record = records[-1]
    allowed = ("declined",) if decision == "decline" else ("copied", "already_present")
    require(
        isinstance(record, dict)
        and record.get("decision") == decision
        and record.get("completed") is True
        and isinstance(record.get("items"), list)
        and all(
            isinstance(item, dict) and item.get("status") in allowed
            for item in record["items"]
        ),
        f"Unexpected {decision} migration record: {records!r}",
    )
    return record


def local_status(client: str, report: Path, name: str, *,
                 home: str = "/root", herdr_home: str | None = None) -> str:
    """Run local read-only status and preserve its evidence."""
    result = client_run(client, "status", "--json", home=home,
                        herdr_home=herdr_home, check=False)
    (report / f"{name}.json").write_text(result.stdout)
    (report / f"{name}.log").write_text(result.stderr)
    require(result.returncode == 0, f"Local {name} status failed")
    return result.stdout


def migration_inspect(client: str, home: str = "/root",
                      herdr_home: str | None = None) -> dict[str, object]:
    """Read the migration inspection JSON without deciding or copying."""
    result = client_run(client, "migration", "inspect", home=home,
                        herdr_home=herdr_home)
    try:
        data = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise HarnessError(f"Invalid migration inspection JSON: {result.stdout!r}") from error
    require(isinstance(data, dict), "Migration inspection JSON was not an object")
    return data


def local_tty(client: str, command_line: str, report: Path, name: str,
              record_path: str, answer: str | None) -> str:
    """Run a local first-start migration decision in a real tty."""
    start_tmux(client, command_line)
    frame = wait_for_migration_prompt(client, name + "-prompt", report)
    if answer is not None:
        send_keys(client, answer, "Enter")
        deadline = time.monotonic() + 20.0
        while time.monotonic() < deadline:
            result = client_exec(client, "test", "-s", record_path, check=False)
            if result.returncode == 0:
                frame = tmux_exec(client, "capture-pane", "-p", "-t", TMUX_SESSION)
                (report / f"{name}-result.txt").write_text(frame + "\n")
                break
            time.sleep(0.25)
        else:
            raise HarnessError(f"Migration decision was not recorded: {record_path}")
    stop_tmux(client)
    return frame


def local_tty_without_prompt(client: str, command_line: str, report: Path,
                             name: str) -> None:
    """Confirm a remembered migration decision does not prompt again."""
    start_tmux(client, command_line)
    deadline = time.monotonic() + 2.0
    frame = ""
    while time.monotonic() < deadline:
        frame = tmux_exec(client, "capture-pane", "-p", "-t", TMUX_SESSION)
        require(not migration_prompt_present(frame),
                f"Local {name} unexpectedly prompted for migration")
        time.sleep(0.25)
    (report / f"{name}.txt").write_text(frame + "\n")
    stop_tmux(client)


def exercise_local(client: str, report: Path) -> None:
    """Verify default release home and explicit-home migration decisions."""
    release = client_exec(client, "sha256sum", "/tmp/lifecycle-herdr").stdout.split()[0]
    client_exec(client, "chmod", "755", CLIENT_BINARY)
    local_status(client, report, "local-default-status")
    version = client_run(client, "--version").stdout
    require(version.startswith("herdr "), "Local guest did not run RUN/herdr")

    write_fixture(
        client,
        "/root/.config/herdr/config.toml",
        b"onboarding = false\n# lifecycle migration source\n",
    )
    pending = migration_inspect(client)
    require(pending.get("pending") is True, "Migration inspection did not report pending data")
    local_tty(
        client, "herdr", report, "local-decline",
        "/root/.herdr/state/migration-check.json", "n",
    )
    client_exec(client, "test", "-d", "/root/.herdr")
    migration_record(client, "/root/.herdr/state/migration-check.json", "decline")
    require(migration_inspect(client).get("pending") is False,
            "Migration inspection remained pending after decline")
    local_tty_without_prompt(client, "herdr", report, "local-decline-repeat")
    client_exec(client, "test", "!", "-e", "/root/.herdr/config/config.toml")
    require(bool(release), "Local release digest was empty")
    print(f"local: default ~/.herdr present ({release[:12]})", flush=True)
    print("local: declined migration is remembered without copying", flush=True)

    explicit = "/root/independent-herdr"
    source_digest = write_fixture(
        client,
        "/root/.config/herdr/config.toml",
        b"onboarding = false\n# lifecycle migration source\n",
    )
    explicit_pending = migration_inspect(client, herdr_home=explicit)
    require(explicit_pending.get("pending") is True,
            "Explicit-home migration inspection did not report pending data")
    local_tty(
        client, "env HERDR_HOME=" + explicit + " herdr", report,
        "local-accept", explicit + "/state/migration-check.json", "y",
    )
    local_tty_without_prompt(client, "env HERDR_HOME=" + explicit + " herdr",
                             report, "local-accept-repeat")
    copied = client_exec(client, "sha256sum", explicit + "/config/config.toml")
    require(copied.stdout.split()[0] == source_digest,
            "Accepted migration changed source bytes")
    original = client_exec(client, "sha256sum",
                           "/root/.config/herdr/config.toml")
    require(original.stdout.split()[0] == source_digest,
            "Migration altered the source file")
    migration_record(client, explicit + "/state/migration-check.json", "accept")
    require(migration_inspect(client, herdr_home=explicit).get("pending") is False,
            "Explicit-home migration inspection remained pending")
    print("local: accepted explicit-home migration copied bytes and stayed silent",
          flush=True)


def create_client(device: dict[str, object]) -> str:
    """Create an unmounted, host-networked disposable Docker client."""
    return command(
        "docker", "run", "-d", "--init", "--network=host",
        "--label", f"dev.herdr.lab.client={device['id']}",
        "--entrypoint", "sleep", CLIENT_IMAGE, "infinity",
    ).stdout.strip()


def run_harness(run: Path, two_users: bool = False) -> int:
    """Run the complete disposable lifecycle acceptance and emit evidence."""
    assert_private_run(run)
    binary = run / "herdr"
    require(binary.is_file() and not binary.is_symlink(), "RUN/herdr is missing")
    device: dict[str, object] | None = None
    client: str | None = None
    report = run / "lifecycle-report"
    report.mkdir(mode=0o700)
    try:
        device = device_action("create", run, two_users)
        device_action("verify", run)
        client = create_client(device)
        copy_client_material(client, run / PROFILE)
        client_copy(client, binary, CLIENT_BINARY)
        client_exec(client, "chmod", "755", CLIENT_BINARY)
        expected_digest = sha256(binary)
        second_alias = (
            prepare_second_user(client, device, run / PROFILE)
            if two_users else None
        )
        exercise_remote(client, device, report, expected_digest, second_alias)
        client_copy(client, binary, "/tmp/lifecycle-herdr")
        client_exec(client, "chmod", "755", "/tmp/lifecycle-herdr")
        exercise_local(client, report)
        (report / "summary.json").write_text(json.dumps({
            "schema": 1,
            "profile": PROFILE,
            "remote": "passed",
            "local": "passed",
            "uninstall": "passed",
            "platform": "Linux x86_64 Docker guest",
        }, indent=2) + "\n")
        print(f"passed: evidence in {report}", flush=True)
        return 0
    finally:
        cleanup_errors: list[Exception] = []
        if client is not None:
            try:
                command("docker", "rm", "-f", client)
            except Exception as error:
                cleanup_errors.append(error)
        if device is not None:
            try:
                command("python3", str(DEVICE_SCRIPT), "destroy", str(run), PROFILE)
            except Exception as error:
                cleanup_errors.append(error)
        if cleanup_errors:
            raise HarnessError(
                "cleanup failed: " + "; ".join(str(error) for error in cleanup_errors)
            ) from cleanup_errors[0]


def self_test() -> int:
    """Run focused helper tests without external effects."""
    with tempfile.TemporaryDirectory(prefix="herdr-lifecycle-") as directory:
        root = Path(directory)
        source = root / "source"
        target = root / "target"
        payload = b"source bytes remain unchanged\n"
        source.write_bytes(payload)
        target.parent.mkdir(mode=0o700, exist_ok=True)
        shutil.copyfile(source, target)
        require(sha256(source) == sha256(target), "Digest helper self-test failed")
        require(source.read_bytes() == payload, "Source preservation self-test failed")
    print("self-test: passed", flush=True)
    return 0


def parser() -> argparse.ArgumentParser:
    """Build the command-line parser."""
    result = argparse.ArgumentParser(description=__doc__)
    result.add_argument("run", type=Path, nargs="?",
                        help="private /opt/herdr-workspace/lab/run-* directory")
    result.add_argument("--self-test", action="store_true",
                        help="test pure helpers without Docker, SSH, tmux, or Herdr")
    result.add_argument("--two-users", action="store_true",
                        help="also exercise a second disposable non-root SSH user")
    return result


def main() -> int:
    """Parse arguments and run the requested non-destructive harness mode."""
    args = parser().parse_args()
    if args.self_test:
        return self_test()
    if args.run is None:
        parser().error("RUN is required unless --self-test is used")
    try:
        return run_harness(args.run, args.two_users)
    except subprocess.CalledProcessError as error:
        detail = error.stderr or error.stdout or ""
        print(f"failed: {error}\n{detail}".rstrip(), flush=True)
        return 1
    except (HarnessError, subprocess.TimeoutExpired) as error:
        print(f"failed: {error}", flush=True)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
