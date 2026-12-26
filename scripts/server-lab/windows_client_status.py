"""Check a disposable Windows KVM client against a fresh Linux full device.

Run on hack4fun with the two SHA-256 values from the build. The coordinator
owns the guest overlay and must discard it after the run, including on failure.
"""

import argparse
import base64
from contextlib import contextmanager, ExitStack, nullcontext
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import select
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import traceback

import devices
from single_ssh import digest, process_commands


KVM = devices.LAB / "windows-zSb2kBiG/windows-x86_64"
SSH = [
    "ssh", "-F", "/dev/null", "-p", "49272", "-o", "BatchMode=yes",
    "-o", "IdentitiesOnly=yes", "-o", "IdentityAgent=none",
    "-o", "StrictHostKeyChecking=yes", "-o", "HostKeyAlias=herdr-win01-windows-x86_64",
    "-o", f"UserKnownHostsFile={KVM}/known_hosts", "-i", str(KVM / "key"),
]
DEST = "tester@127.0.0.1"
PROFILE = r"C:\Users\tester"
KEY = r".\测试 key"
QUICK_CASES = ("unknown", "changed", "redirected_identity_first")
FULL_CASES = (
    "unknown", "changed", "native_changed", "changed_console", "native_ssh",
    "redirected_identity_first", "redirected_remote_first", "console_identity_first", "console_remote_first",
)
GUARD = r"""
$ErrorActionPreference='Stop'
$ProgressPreference='SilentlyContinue'
if ($env:COMPUTERNAME -ne 'herdr-win01' -or
    [Security.Principal.WindowsIdentity]::GetCurrent().Name -ne 'herdr-win01\tester' -or
    $env:USERPROFILE -ne 'C:\Users\tester' -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {exit 81}
function Plain($p) {
    if (([IO.File]::GetAttributes($p) -band [IO.FileAttributes]::ReparsePoint)) {exit 82}
}
Plain $env:USERPROFILE
"""
NATIVE_SSH = r"""
$ssh = @(Get-Command ssh.exe -CommandType Application)[0].Source
if ($ssh -notin @('C:\Program Files\HerdrLab\OpenSSH-Win64\ssh.exe',
                  'C:\Windows\System32\OpenSSH\ssh.exe')) {exit 91}
$bin = Split-Path -Parent $ssh
Plain $bin
Plain $ssh
$keygen = Join-Path $bin 'ssh-keygen.exe'
Plain $keygen
"""


class CheckFailed(Exception):
    pass


def check(ok, reason):
    if not ok:
        raise CheckFailed(reason)


def encoded(body):
    command = base64.b64encode((GUARD + body).encode("utf-16le")).decode()
    check(len(command) < 7700, "cmd_length")
    return "powershell.exe -NoLogo -NoProfile -NonInteractive -EncodedCommand " + command


def diagnostic(raw):
    data = raw.lower()
    return [s for s in ("host key failure", "identification has changed", "host key verification failed",
                        "authentication failure", "permission denied", "timed out", "timeout",
                        "connection refused", "connection reset", "bad configuration",
                        "identity file", "ssh exit 255", "pty allocation request failed",
                        "binary discovery", "platform detection", "not accessible",
                        "connection timed out", "banner exchange", "kex_exchange_identification",
                        "offending ed25519 key", "strict checking", "connection closed")
            if s.encode() in data]


def console_run(body):
    # Keep an isolated terminal open until ssh exits. communicate() only
    # drains the two controller pipes and never writes or closes the slave.
    master, slave = os.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 120, 240, 0, 0))
        return subprocess.run([*SSH, "-tt", DEST, encoded(body)], stdin=slave,
                              capture_output=True, timeout=35)
    finally:
        os.close(slave)
        os.close(master)


def guest(body, *, console=False, expected=0, evidence=None):
    if console:
        result = console_run(body)
    else:
        result = subprocess.run([*SSH, "-T", DEST, encoded(body)],
                                stdin=subprocess.DEVNULL, capture_output=True, timeout=35)
    output = result.stdout
    if console:
        # ConPTY merges the child's streams and sends VT cursor/title controls.
        output = re.sub(rb"\x1b\][^\x07]*?(?:\x07|\x1b\\)|\x1b\[[0-?]*[ -/]*[@-~]", b"", output)
        output = output.replace(b"\r", b"").replace(b"\n", b"")
    if evidence is not None:
        timing = re.search(rb"LABTIME (\d+) (\d+)\r?\n", result.stderr)
        if timing:
            evidence.update(child_ms=int(timing[1]), drain_ms=int(timing[2]))
        evidence.update(transport_exit=result.returncode, stdout_bytes=len(result.stdout),
                        stderr_bytes=len(result.stderr) - (len(timing[0]) if timing else 0),
                        signals=diagnostic(output + result.stderr))
        if not console:
            evidence["exit"] = result.returncode
        if console and (result.returncode == 92 or b"LABDEADLINE;" in output):
            evidence["deadline"] = "child"
        elif not console and result.returncode in (92, 94):
            evidence["deadline"] = "child" if result.returncode == 92 else "output_drain"
    if console:
        # Windows OpenSSH can return zero for a nonzero PTY child. Only the
        # original final marker can establish the child's actual exit code.
        check(b"LABDEADLINE;" not in output, "console_child_timeout")
        if b"LABEXIT=" not in output and (result.returncode == 83 or
                (result.returncode == 255 and b"PTY allocation request failed" in result.stderr)):
            return None
        check(output.count(b"LABEXIT=") <= 1, "duplicate_console_exit")
        marker = re.search(rb"LABEXIT=(-?\d+),(\d+);\s*\Z", output)
        check(marker, "missing_console_exit")
        child_exit = int(marker[1])
        if evidence is not None:
            evidence.update(exit=child_exit, child_exit=child_exit, child_ms=int(marker[2]))
        check(child_exit == expected, "unexpected_child_exit")
        check(result.returncode in (0, child_exit), "console_transport_mismatch")
        output = output[:marker.start()]
    elif result.returncode != expected:
        raise CheckFailed(dict(exit=result.returncode, signals=diagnostic(output + result.stderr)))
    return output.decode("utf-8-sig").strip()


def passive_opens(device):
    # Network namespace of the verified disposable full container only.
    rows = [line.split() for line in devices.call(
        "docker", "exec", device["id"], "cat", "/proc/net/snmp").splitlines()
            if line.startswith("Tcp:")]
    return int(rows[1][rows[0].index("PassiveOpens")])


@contextmanager
def tunnel(device, report, port):
    forward = f"127.0.0.1:{port}:127.0.0.1:{device['port']}"
    ready = encoded(f"""
$listeners = @([Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners() |
    Where-Object {{$_.Port -eq {port}}})
if ($listeners.Count -ne 1 -or $listeners[0].Address.ToString() -ne '127.0.0.1') {{exit 84}}
[Console]::WriteLine('ready')
[void][Console]::ReadLine()
""")
    state = dict(closed=False, ready=False, forwarded=0, connect_errors=0)
    report.setdefault("tunnels", []).append(state)
    child = subprocess.Popen([*SSH, "-vv", "-T", "-o", "ExitOnForwardFailure=yes", "-R", forward, DEST, ready],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def drain():
        # Never retain debug lines. A full stderr pipe would block forwarding.
        for line in child.stderr:
            if b"client_request_forwarded_tcpip: listen" in line:
                state["forwarded"] += 1
            if b"connect failed" in line or (b"connect_to " in line and b"failed" in line):
                state["connect_errors"] += 1

    reader = threading.Thread(target=drain, daemon=True)
    try:
        reader.start()
        check(select.select([child.stdout], [], [], 25)[0], "forward_timeout")
        check(child.stdout.readline().strip() == b"ready" and child.poll() is None, "forward_listener")
        state["ready"] = True
        yield child, state
    finally:
        try:
            child.stdin.close()
            child.wait(timeout=5)
        except (BrokenPipeError, subprocess.TimeoutExpired):
            state["forced_close"] = True
            child.kill()
            child.wait()
        if reader.ident is not None:
            reader.join(timeout=3)
        child.stdout.close()
        child.stderr.close()
        state.update(closed=child.poll() is not None, exit=child.returncode)
        report["tunnel_closed"] = all(item["closed"] for item in report["tunnels"])
        report["loopback_verified"] = all(item["ready"] for item in report["tunnels"])


def version(value):
    match = re.fullmatch(r"herdr (v?\d+\.\d+\.\d+[a-zA-Z0-9.+_-]*)", value)
    check(match, "version_format")
    return match[1]


def public_key(value):
    fields = value.split()
    check(len(fields) >= 2 and fields[0] == "ssh-ed25519", "key_type")
    blob = base64.b64decode(fields[1], validate=True)
    check(len(blob) == 51 and blob.startswith(b"\0\0\0\x0bssh-ed25519\0\0\0 "), "key_format")
    return " ".join(fields[:2])


def stopped(device):
    cid = device["id"]
    check(all(Path(argv[0]).name != "herdr" for argv in process_commands(cid)), "linux_process")
    actual = devices.call("docker", "exec", cid, "sha256sum", "/usr/local/bin/herdr")
    check(actual.split()[0] == device["sha256"], "linux_binary_changed")


def exclusive(files, path, content):
    payload = base64.b64encode(content.encode("ascii")).decode()
    guest(rf"""
Plain "$env:USERPROFILE\.ssh"
$b=[Convert]::FromBase64String('{payload}')
$f=[IO.File]::Open('{path}', 'CreateNew', 'Write', 'None')
try {{$f.Write($b,0,$b.Length)}} finally {{$f.Dispose()}}
""")
    files[path] = content


@contextmanager
def guest_files(report):
    """Register only acknowledged CreateNew writes. Recheck each independently."""
    files = {}
    try:
        yield files
    finally:
        report["guest_cleanup"] = cleanup = {}
        for path in sorted(files, key=lambda p: not p.endswith(r"\config")):
            kind = "config" if path.endswith(r"\config") else path.rsplit("-", 1)[1]
            checksum = hashlib.sha256(files[path].encode("ascii")).hexdigest()
            try:
                guest(rf"""
Plain "$env:USERPROFILE\.ssh"
$path = '{path}'
Plain $path
$f = [IO.File]::Open($path, 'Open', 'Read', 'Delete')
try {{
    if ((Get-FileHash -InputStream $f -Algorithm SHA256).Hash -ne '{checksum}') {{exit 85}}
    [IO.File]::Delete($path)
}} finally {{$f.Dispose()}}
if (Test-Path -LiteralPath $path) {{exit 93}}
""")
                cleanup[kind] = "removed"
            except (CheckFailed, OSError, subprocess.SubprocessError) as error:
                cleanup[kind] = error.args[0] if isinstance(error, CheckFailed) else type(error).__name__
        if sys.exc_info()[0] is None:
            check(all(v == "removed" for v in cleanup.values()), "guest_cleanup")


def verify_files(files):
    body = 'Plain "$env:USERPROFILE\\.ssh"\n'
    for path, content in files.items():
        checksum = hashlib.sha256(content.encode("ascii")).hexdigest()
        body += f"Plain '{path}'\nif ((Get-FileHash -LiteralPath '{path}').Hash -ne '{checksum}') {{exit 85}}\n"
    guest(body)


def verify_status(output, alias, report, rejection=None):
    try:
        data = json.loads(output)
    except json.JSONDecodeError as error:
        raise CheckFailed(dict(invalid_json_at=error.pos, length=len(output),
                               signals=diagnostic(output.encode()))) from None
    target = data["target"]
    check(target["host"] == alias and target["session"] == "default", "status_destination")
    if rejection:
        error = data["error"].lower()
        check("timed out" not in error and "timeout" not in error and
              "host key failure, ssh exit 255" in error and
              "host key verification failed" in error and
              ("remote host identification has changed" in error if rejection == "changed"
               else "identification has changed" not in error),
              dict(rejection=rejection, signals=diagnostic(error.encode())))
        return
    check(data["client"]["version"] == report["windows_version"], "status_client_version")
    check(target["os"] == "linux" and target["arch"] == "x86_64", "status_platform")
    check(target["version"] == report["linux_version"], "status_target_version")
    check(target["compatible"] is True, "status_compatibility")
    server = data["server"]
    check(server["status"] == "not_running" and server["running"] is False and
          server["capabilities"] is None and server["version"] is None, "status_server")


def exercise(args, device, report, files, pending):
    alias = device["alias"]
    unknown, changed = alias + "-unknown", alias + "-changed"
    ssh_dir = PROFILE + r"\.ssh"
    config = ssh_dir + r"\config"
    negative = ssh_dir + "\\" + alias + "-negative"
    known = ssh_dir + "\\" + alias + "-known"
    root = PROFILE + "\\" + args.folder
    work = root + "\\" + alias
    report["stage"] = "guest_key"
    public = public_key(guest(NATIVE_SSH + rf"""
Plain '{root}'
Plain '{ssh_dir}'
if (Test-Path -LiteralPath '{config}') {{exit 86}}
[void](New-Item -ItemType Directory -Path '{work}')
Set-Location -LiteralPath '{work}'
& $keygen -q -t ed25519 -N '""' -C herdr-lab -f labkey
if ($LASTEXITCODE -ne 0) {{exit 87}}
[IO.File]::Move('{work}\labkey','{work}\测试 key')
[Console]::WriteLine([IO.File]::ReadAllText('{work}\labkey.pub'))
"""))
    subprocess.run(["docker", "exec", "-i", device["id"], "sh", "-ec", "cat >> /etc/ssh/lab.pub"],
                   input=("\n" + public + "\n").encode(), timeout=15, check=True, capture_output=True)

    report["stage"] = "exclusive_config"
    # Reproduce the shared forward first. Every control has a fresh listener,
    # but HostKeyAlias still selects the same immutable trust entry.
    ports = secrets.SystemRandom().sample(range(50000, 65000), 8)
    names = [alias + f"-{i}" for i in range(1, 8)]
    settings = f"Host {unknown} {changed}\n    Port {ports[0]}\n"
    for name, port in zip(names, ports[1:]):
        settings += f"Host {name}\n    Port {port}\n"
    for name, key_alias, trust in ((unknown, unknown, negative),
                                   (" ".join([changed, *names[:2]]), changed, negative),
                                   (" ".join(names[2:]), alias, known)):
        trust = trust.replace("\\", "/")
        settings += f"""Host {name}
    HostKeyAlias {key_alias}
    UserKnownHostsFile {trust}
"""
    settings += f"""Host {alias}-*
    HostName 127.0.0.1
    User tester
    HostKeyAlgorithms ssh-ed25519
    StrictHostKeyChecking yes
    UpdateHostKeys no
    CheckHostIP no
    IdentitiesOnly yes
    IdentityAgent none
    ForwardAgent no
    BatchMode yes
    ConnectTimeout 6
"""
    exclusive(files, negative, f"{changed} {public}\n")
    check(not pending, "interrupted")
    exclusive(files, config, settings)
    check(not pending, "interrupted")

    setup = NATIVE_SSH + rf"""
Plain '{root}'
Plain '{work}'
Plain '{root}\herdr.exe'
if ((Get-FileHash -LiteralPath '{root}\herdr.exe').Hash -ne '{args.windows_sha256}') {{exit 88}}
Set-Location -LiteralPath '{work}'
$env:TEMP=$env:TMP='{work}'
"""

    def status(evidence, name, first, console=False, rejection=None):
        evidence.update(mode="console" if console else "redirected",
                        order="identity_first" if first else "remote_first")
        identity = f'-i "{KEY}"'
        remote = f"--remote {name}"
        flags = f"{identity} {remote}" if first else f"{remote} {identity}"
        program = rf"'{root}\herdr.exe'"
        output = guest(setup + launch(program, flags + " status --json", console),
                       console=console, expected=1 if rejection else 0, evidence=evidence)
        if output is None:
            evidence["result"] = "not_run"
            return
        verify_status(output, name, report, rejection)
        if rejection:
            evidence.update(rejected=rejection, ssh_exit=255)
        else:
            evidence.update(compatible=True, running=False, capabilities="unknown",
                            target_version=report["linux_version"])

    def launch(program, arguments, console):
        start = rf"""
$p = New-Object Diagnostics.ProcessStartInfo
$p.FileName = {program}
$p.Arguments = '{arguments}'
$p.WorkingDirectory = '{work}'
$p.UseShellExecute = $false
"""
        if console:
            # The native control never uses redirected Win32 output handles.
            deadline = 12000 if program == "$ssh" else 22000
            return start + rf"""
if ([Console]::IsInputRedirected -or [Console]::IsOutputRedirected -or [Console]::IsErrorRedirected) {{exit 83}}
$clock = [Diagnostics.Stopwatch]::StartNew()
$c = [Diagnostics.Process]::Start($p)
if (!$c.WaitForExit({deadline})) {{$c.Kill(); $c.WaitForExit(); [Console]::WriteLine('LABDEADLINE;'); exit 92}}
[Console]::WriteLine("LABEXIT=$($c.ExitCode),$($clock.ElapsedMilliseconds);")
exit $c.ExitCode
"""
        return start + r"""
if (![Console]::IsInputRedirected -or ![Console]::IsOutputRedirected) {exit 89}
$p.RedirectStandardInput = $true
$p.RedirectStandardOutput = $true
$p.RedirectStandardError = $true
$clock = [Diagnostics.Stopwatch]::StartNew()
$c = [Diagnostics.Process]::Start($p)
$c.StandardInput.Close()
$outTask = $c.StandardOutput.ReadToEndAsync()
$errTask = $c.StandardError.ReadToEndAsync()
$done = $c.WaitForExit(22000)
$ms = $clock.ElapsedMilliseconds
if (!$done) {$c.Kill(); $c.WaitForExit()}
$ok = $outTask.Wait(3000) -and $errTask.Wait(3000)
[Console]::Error.WriteLine("LABTIME $ms $($clock.ElapsedMilliseconds-$ms)")
if ($errTask.IsCompleted -and !$errTask.IsFaulted) {[Console]::Error.Write($errTask.Result)}
if (!$ok) {exit 94}
[Console]::Write($outTask.Result)
if (!$done) {exit 92}
exit $c.ExitCode
"""

    def native(evidence, name, reject):
        evidence["mode"] = "console"
        command = "echo $(hostname) $(id -un) $(uname -sm) $(herdr --version)"
        flags = f'-n -i "{KEY}" {name} "{command}"'
        output = guest(setup + launch("$ssh", flags, True), expected=255 if reject else 0,
                       console=True, evidence=evidence)
        if output is None:
            evidence["result"] = "not_run"
            return
        if reject:
            warning = output.lower()
            check(evidence["child_exit"] == 255 and "remote host identification has changed" in warning and
                  "host key verification failed" in warning and
                  "timed out" not in warning and "timeout" not in warning,
                  "native_changed_diagnostic")
        else:
            check(output == f"{alias} tester Linux x86_64 {device['version']}",
                  "native_identity")

    def probe(label, index, action, *params, shared=None):
        report["stage"] = label
        evidence = dict(case=label, result="failed")
        report["checks"].append(evidence)
        check(not pending, "interrupted")
        verify_files(files)
        devices.verify(args.run / "full", device)
        stopped(device)
        passed = False
        try:
            with (nullcontext(shared) if shared else tunnel(device, report, ports[index])) as channel:
                child, state = channel
                evidence["tunnel"] = len(report["tunnels"])
                check(child.poll() is None, "forward_lost")
                before = passive_opens(device)
                forwarded = state["forwarded"]
                errors = state["connect_errors"]
                start = time.monotonic()
                try:
                    action(evidence, *params)
                finally:
                    if evidence["result"] != "not_run":
                        report["actual_checks"] += 1
                    evidence.update(elapsed_ms=round((time.monotonic() - start) * 1000),
                                    tunnel_alive=child.poll() is None,
                                    linux_passive_opens=passive_opens(device) - before,
                                    connect_errors=state["connect_errors"] - errors,
                                    forwarded=state["forwarded"] - forwarded)
                if evidence["result"] != "not_run":
                    check(evidence["tunnel_alive"], "forward_lost")
                    check(evidence["linux_passive_opens"] > 0, "no_linux_connection")
            passed = evidence["result"] != "not_run"
        except (CheckFailed, subprocess.TimeoutExpired, KeyError, TypeError, ValueError, AttributeError) as error:
            evidence["result"] = "failed"
            evidence["reason"] = error.args[0] if isinstance(error, CheckFailed) else type(error).__name__
            if isinstance(error, subprocess.TimeoutExpired):
                evidence["deadline"] = "controller"
            signals = evidence.get("signals", [])
            if "deadline" in evidence or "timed out" in signals or "timeout" in signals:
                evidence["failure_kind"] = "banner_timeout" if "banner exchange" in signals else "timeout"
            elif "banner exchange" in signals:
                evidence["failure_kind"] = "banner_exchange"
            elif "identification has changed" in signals:
                evidence["failure_kind"] = "changed_key_banner_present"
            elif label in ("changed", "native_changed", "changed_console"):
                evidence["failure_kind"] = "changed_key_banner_missing"
        finally:
            # These are safety gates, never soft failures.
            verify_files(files)
            evidence["trust_unchanged"] = True
            stopped(device)
            # work was created exclusively for this run and is both TEMP and TMP.
            guest(setup + r"""
if ([IO.Directory]::GetFiles($env:TEMP,'herdr-ssh-*.tmp').Length) {exit 90}
if ([IO.Directory]::GetDirectories($env:TEMP,'herdr-ssh-*').Length) {exit 95}
""")
            evidence["capture_cleanup"] = True
        if passed:
            evidence["result"] = "passed"
        if evidence["result"] != "failed":
            evidence.pop("signals", None)

    with ExitStack() as stack:
        try:
            shared = stack.enter_context(tunnel(device, report, ports[0]))
        except CheckFailed as error:
            for label in ("unknown", "changed"):
                report["checks"].append(dict(case=label, result="failed", reason=error.args[0]))
        else:
            probe("unknown", 0, status, unknown, True, False, "unknown", shared=shared)
            probe("changed", 0, status, changed, False, False, "changed", shared=shared)
    if not args.quick:
        probe("native_changed", 1, native, names[0], True)
        probe("changed_console", 2, status, names[1], False, True, "changed")
    report["stage"] = "pin_docker_key"
    devices.verify(args.run / "full", device)
    real = public_key(devices.call("docker", "exec", device["id"], "cat", "/etc/ssh/ssh_host_ed25519_key.pub"))
    check(real != public, "wrong_key_fixture")
    exclusive(files, known, f"{alias} {real}\n")
    check(not pending, "interrupted")
    if args.quick:
        probe("redirected_identity_first", 4, status, names[3], True)
        return
    probe("native_ssh", 3, native, names[2], False)
    report["native_ssh"] = report["checks"][-1]["result"]
    for index in range(4, 8):
        console = index >= 6
        first = index % 2 == 0
        label = ("console" if console else "redirected") + ("_identity_first" if first else "_remote_first")
        probe(label, index, status, names[index - 1], first, console)
    outcomes = [item["result"] for item in report["checks"] if item.get("mode") == "console"]
    report["console"] = "failed" if "failed" in outcomes else (
        "not_run" if len(outcomes) != 5 or "not_run" in outcomes else "passed")


def run(args, report):
    report["stage"] = "candidate_hashes"
    binary = args.run / "herdr"
    check(binary.is_file() and not binary.is_symlink() and digest(binary) == args.linux_sha256,
          "linux_sha256")
    root = PROFILE + "\\" + args.folder
    actual = guest(rf"""
Plain '{root}'
Plain '{root}\herdr.exe'
[Console]::WriteLine((Get-FileHash -LiteralPath '{root}\herdr.exe').Hash)
""")
    check(actual.lower() == args.windows_sha256, "windows_sha256")
    report.update(windows_sha256=actual.lower(), linux_sha256=args.linux_sha256)
    report["stage"] = "windows_version"
    report["windows_version"] = version(guest(rf"""
Plain '{root}'
Plain '{root}\herdr.exe'
& '{root}\herdr.exe' --version
exit $LASTEXITCODE
"""))
    report["stage"] = "openssh_version"
    ssh_version = guest(NATIVE_SSH + r"""
$p = New-Object System.Diagnostics.ProcessStartInfo
$p.FileName = $ssh
$p.Arguments = '-V'
$p.UseShellExecute = $false
$p.RedirectStandardError = $true
$child = [Diagnostics.Process]::Start($p)
[Console]::Write($child.StandardError.ReadToEnd())
$child.WaitForExit()
exit $child.ExitCode
""")
    match = re.match(r"OpenSSH_for_Windows_[0-9.]+p[0-9]+\b", ssh_version)
    check(match, "openssh_version")
    report["openssh"] = match[0]
    folder = args.run / "full"
    check(not folder.exists() and not folder.is_symlink(), "occupied_full")
    report["stage"] = "create_full"
    # Let CreateNew and device creation finish registering ownership before
    # acting on a signal. Never interrupt cleanup halfway through.
    pending = []

    def interrupt(number, frame):
        pending.append(number)
        if (len(pending) == 1 and report["stage"] not in
                ("create_full", "exclusive_config", "pin_docker_key") and
                "guest_cleanup" not in report and not report.get("reclaiming")):
            raise InterruptedError()

    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, interrupt)
    device = devices.create(folder)
    try:
        report["stage"] = "verify_full"
        check(not pending, "interrupted")
        devices.verify(folder, device)
        check(0 < device["port"] <= 65535 and device["sha256"] == args.linux_sha256, "device_candidate")
        report["linux_version"] = version(device["version"])
        stopped(device)
        report["stage"] = "loopback_forward"
        with guest_files(report) as files:
            exercise(args, device, report, files, pending)
        report["stage"] = "final_inventory"
        devices.verify(folder, device)
        stopped(device)
    finally:
        report["reclaiming"] = True
        report["reclaimed"] = False
        devices.destroy(folder, device)
        archive = folder.with_name("full-" + device["id"][:12])
        check(archive.is_dir() and not (archive / "key").exists() and
              not devices.call("docker", "ps", "-aq", "--no-trunc", "--filter", "id=" + device["id"]),
              "device_residual")
        report.update(reclaimed=True, reclaiming=False)
    check(not pending, "interrupted")
    expected = QUICK_CASES if args.quick else FULL_CASES
    check(tuple(item["case"] for item in report["checks"]) == expected, "case_inventory")
    report["stage"] = "complete"
    if not any(item["result"] == "failed" for item in report["checks"]):
        if all(item["result"] == "passed" for item in report["checks"]):
            check(report["actual_checks"] == len(expected), "check_count")
            check(report["console"] == ("not_run" if args.quick else "passed"), "console_scope")
            report["result"] = "passed"
        else:
            report["result"] = "partial"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--quick", action="store_true",
                        help="run only redirected unknown, changed and identity-first status checks")
    parser.add_argument("--folder", choices=("h1226-1", "h1226-2"), required=True)
    parser.add_argument("--windows-sha256", type=str.lower, required=True)
    parser.add_argument("--linux-sha256", type=str.lower, required=True)
    args = parser.parse_args()
    report = dict(schema=1, result="failed", stage="preflight", checks=[],
                  scope="quick" if args.quick else "full", actual_checks=0,
                  expected_checks=len(QUICK_CASES if args.quick else FULL_CASES),
                  console="not_run", native_ssh="not_run")
    evidence = None
    # devices.call inherits stderr. Never relay SSH, Docker or PowerShell diagnostics.
    with open(os.devnull, "wb") as null:
        os.dup2(null.fileno(), 2)
    try:
        check(socket.gethostname() == "hack4fun", "controller_identity")
        devices.validate_run(args.run)
        check(all(re.fullmatch("[0-9a-f]{64}", value) for value in
                  (args.windows_sha256, args.linux_sha256)), "expected_sha256")
        evidence = tempfile.NamedTemporaryFile(mode="w", dir=args.run, prefix="windows-status-",
                                               suffix=".json", delete=False)
        report["report"] = Path(evidence.name).name
        run(args, report)
    except (Exception, SystemExit, KeyboardInterrupt) as error:
        report["failure"] = type(error).__name__
        report["locations"] = [f"{Path(item.filename).name}:{item.lineno}" for item in
                               traceback.extract_tb(error.__traceback__)
                               if Path(item.filename).name in ("windows_client_status.py", "devices.py", "single_ssh.py")]
        if isinstance(error, CheckFailed):
            report["reason"] = error.args[0]
        elif isinstance(error, subprocess.CalledProcessError):
            report["exit"] = error.returncode
    output = json.dumps(report, sort_keys=True)
    if evidence:
        with evidence:
            evidence.write(output + "\n")
    print(output)
    return {"passed": 0, "partial": 2}.get(report["result"], 1)


if __name__ == "__main__":
    sys.exit(main())
