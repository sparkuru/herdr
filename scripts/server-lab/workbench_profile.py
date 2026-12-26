"""Linux x86_64 only. On the lab host, prepare private RUN/herdr and
herdr-lab:linux per README.md. Run serially, recording the source diff separately.

    python3 scripts/server-lab/workbench_profile.py "$RUN" --revision "$REV"

Keep profile-*/ private. After interruption inspect full/device.json before
devices.py destroy RUN full. Latencies include observation and scheduling costs.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import math
from pathlib import Path
import re
import signal
import tempfile
import time

import continuity as transfer
import devices
import lifecycle as lab
from workbench import Workbench


# Debian's git dependency includes Perl. Use the same uid as Herdr for fdinfo.
# Only the full *server* has an isolated network namespace (client uses host).
COUNTERS = r"""
use strict;
use JSON::PP;
use POSIX qw(sysconf _SC_CLK_TCK);
use Time::HiRes qw(clock_gettime CLOCK_MONOTONIC);
sub read_file {
    open my $f, '<', $_[0] or die "$_[0]: $!";
    local $/;
    return scalar <$f>;
}
my %p;
my %wanted = map { sprintf("%x", (stat $_)[1]) => $_ } @ARGV;
for my $dir (glob '/proc/[0-9]*') {
    next unless (readlink("$dir/exe") // '') eq '/usr/local/bin/herdr';
    my @stat = split / /, read_file("$dir/stat");
    my ($rss) = read_file("$dir/status") =~ /^VmRSS:\s+(\d+)/m;
    die "No RSS" unless defined $rss;
    my ($fds, $watches, @paths) = (0, 0);
    for my $fd (glob "$dir/fd/*") {
        next unless (readlink($fd) // '') =~ /inotify/;
        $fds++;
        $fd =~ s|/fd/|/fdinfo/|;
        my $info = read_file($fd);
        while ($info =~ /^inotify wd:\S+ ino:([0-9a-f]+)/mg) {
            $watches++;
            push @paths, $wanted{$1} if exists $wanted{$1};
        }
    }
    $p{"$stat[0]-$stat[21]"} = {ticks => $stat[13]+$stat[14], rss_kib => 0+$rss,
                                inotify_fds => $fds, watches => $watches, paths => \@paths};
}
my %data = (processes => \%p, hz => sysconf(_SC_CLK_TCK), at => clock_gettime(CLOCK_MONOTONIC));
if (@ARGV) {
    for (split /\n/, read_file('/proc/net/dev')) {
        next unless /^\s*([^:]+):\s*(.*)$/ && $1 ne 'lo';
        my @fields = split /\s+/, $2;
        $data{rx_bytes} += $fields[0];
        $data{tx_bytes} += $fields[8];
    }
}
print encode_json(\%data);
"""

# An independent inotify instance sees directory accesses (including Git).
# IN_OPEN and IN_CLOSE_NOWRITE delimit repeated IN_ACCESS events. Ignore
# named children and count directory access events, not exact syscall totals.
# Linux amd64 syscall numbers for inotify_init1 and inotify_add_watch.
WRITER = r"""
use strict;
use JSON::PP;
use Time::HiRes qw(clock_gettime CLOCK_MONOTONIC sleep);
use Fcntl qw(O_NONBLOCK);
my ($root, $count) = @ARGV;
my $fd = syscall(294, O_NONBLOCK);
die "inotify_init1: $!" if $fd < 0;
open my $events, '<&=', $fd or die $!;
my (%dirs, %reads, %times);
for my $path ($root, "$root/sub") {
    my $wd = syscall(254, $fd, $path, 0x31);
    die "inotify_add_watch: $!" if $wd < 0;
    $dirs{$wd} = $path;
    $reads{$path} = 0;
}
sleep 4 unless $count;
for my $i (1..$count) {
    my $name = sprintf("tick%04d", $i);
    $times{$name} = clock_gettime(CLOCK_MONOTONIC);
    open my $f, '>', "$root/sub/noise" or die $!;
    print $f "$i\n";
    close $f or die $!;
    if ($i == 1) {
        open my $marker, '>', "$root/sub/$name" or die $!;
        close $marker or die $!;
    } else {
        rename sprintf("$root/sub/tick%04d", $i-1), "$root/sub/$name" or die $!;
    }
    sleep 0.01 if $i < $count;
}
sleep 1.5 if $count;
while (1) {
    my $n = sysread($events, my $data, 65536);
    last if !defined($n) && $!{EAGAIN};
    die "inotify read: $!" unless $n;
    for (my $i=0; $i<$n;) {
        my ($wd, $mask, $cookie, $len) = unpack('lLLL', substr($data, $i, 16));
        die "observer overflow or lost watch" if $mask & 0xc000;
        $reads{$dirs{$wd}}++ if !$len && ($mask & 1);
        $i += 16 + $len;
    }
}
print encode_json({times => \%times, directory_access => \%reads});
"""


def snapshot(p):
    return dict(server=json.loads(p.remote("perl", "-e", COUNTERS, transfer.A, transfer.A + "/sub")),
                client=json.loads(p.local("perl", "-e", COUNTERS)))


def resources(before, after):
    result = {}
    for side, initial in before.items():
        final = after[side]
        a, b = initial["processes"], final["processes"]
        lab.require(a and a.keys() == b.keys(), f"{side} Herdr process set changed or empty")
        elapsed = final["at"] - initial["at"]
        cpu = sum(b[k]["ticks"] - a[k]["ticks"] for k in a) / final["hz"]
        result[side] = dict(seconds=elapsed, cpu_seconds=cpu, cpu_percent=100 * cpu / elapsed,
                            rss_kib=[sum(row["rss_kib"] for row in s.values()) for s in (a, b)],
                            before=a, after=b)
    for key in ("rx_bytes", "tx_bytes"):
        delta = after["server"][key] - before["server"][key]
        lab.require(delta >= 0, "Guest network counter reset")
        result[key] = delta
    return result


def distribution(samples):
    values = sorted(samples)
    return dict(samples_ms=samples, p50_ms=values[math.ceil(len(values) * .5) - 1],
                p95_ms=values[math.ceil(len(values) * .95) - 1], max_ms=max(values))


def toggle(p, text):
    rows = text.splitlines()
    label = "WORKSPACE"
    hits = [(x + 1, y + 1) for y, row in enumerate(rows) for x, c in enumerate(row)
            if c == label[0] and "".join(r[x:x+1] for r in rows[y:y+len(label)]) == label]
    lab.require(len(hits) == 1, f"Ambiguous activity rail: {hits}")
    p.click(*hits[0])


def watch(p, stage, count):
    before = snapshot(p)
    seen = {}
    # Both containers share the lab kernel's monotonic time base.
    with ThreadPoolExecutor(max_workers=1) as pool:
        writer = pool.submit(p.remote, "perl", "-e", WRITER, transfer.A, str(count))
        deadline = time.monotonic() + 15
        final = f"tick{count:04}"
        while count and final not in seen:
            if writer.done():
                writer.result()
            lab.require(time.monotonic() < deadline, f"{stage}: no final update")
            frame = lab.tmux_exec(p.client, "capture-pane", "-p", "-t", lab.TMUX_SESSION)
            now = time.monotonic()
            for name in re.findall(r"tick\d{4}", frame):
                if name not in seen:
                    seen[name] = now
                    (p.report / f"{stage}-{name}.txt").write_text(frame)
            time.sleep(.04)
        observed = json.loads(writer.result())
    after = snapshot(p)
    times = observed["times"]
    samples = [(at - times[name]) * 1000 for name, at in seen.items()]
    result = dict(resources=resources(before, after), writes=count,
                  directory_access=observed["directory_access"], updates=list(seen))
    if count:
        result.update(latency=distribution(samples), writer_span_s=times[final] - times["tick0001"])
    p.log(stage, **result)
    for snap in (before, after):
        paths = {path for proc in snap["server"]["processes"].values() for path in proc["paths"]}
        lab.require(paths == {transfer.A, transfer.A + "/sub"}, "Missing native Files watches")
    if not count:
        p.expect(stage, "▾ sub", "keep", "■ +mark1", absent=(r"tick\d{4}",))
        return result
    lab.require(min(samples) >= 0, "Different clock domains")
    lab.require(observed["directory_access"][transfer.A + "/sub"] > 0, "No subdirectory reads")
    if count > 1:
        lab.require(min(seen.values()) < times[final], "No visible progress during writes")
    p.expect(stage, "▾ sub", "keep", final, "■ +mark1")
    return result


# Time send-to-visible inside the client. Keep Docker exec outside the interval.
# The actual result includes the expanded shell cwd, absent from the keystrokes.
INPUT = r"""
use strict;
use Time::HiRes qw(clock_gettime CLOCK_MONOTONIC sleep);
my ($session, $suffix, $cwd) = @ARGV;
my $start = clock_gettime(CLOCK_MONOTONIC);
system('tmux', 'send-keys', '-t', $session, "echo ACK-$suffix-\$PWD", 'Enter') == 0 or die;
while (1) {
    open my $capture, '-|', 'tmux', 'capture-pane', '-p', '-t', $session or die $!;
    my $frame = do { local $/; <$capture> };
    close $capture or die;
    my $elapsed = clock_gettime(CLOCK_MONOTONIC) - $start;
    die "No PTY response: $suffix" if $elapsed > 5;
    if (index($frame, "ACK-$suffix-$cwd") >= 0) {
        print 1000 * $elapsed, "\n", $frame;
        last;
    }
    sleep 0.005;
}
"""


def inputs(p, phase):
    samples = []
    for i in range(10):
        suffix = f"{phase}{i:02}"
        raw = p.local("perl", "-e", INPUT, lab.TMUX_SESSION, suffix, transfer.B)
        elapsed, frame = raw.split("\n", 1)
        samples.append(float(elapsed))
        (p.report / f"{suffix}.txt").write_text(frame)
        time.sleep(.1)
    result = distribution(samples)
    p.log(phase, **result)
    return result


def progress(p, started):
    while True:
        rows = transfer.partials(p.local, transfer.LOCAL)
        if len(rows) == 1:
            size, inode, _ = rows[0].split()
            if 0 < int(size) < transfer.SIZE:
                return int(size), inode
        lab.require(time.monotonic() - started < transfer.SIZE / (1024 * transfer.RATE),
                    f"No live partial download: {rows}")
        time.sleep(.1)


def download(p, text):
    root = transfer.A
    original = transfer.inventory(p.remote, root)
    other = transfer.inventory(p.remote, transfer.B)
    lab.require(not transfer.inventory(p.local, transfer.LOCAL), "Nonempty download destination")
    expected = {name: p.remote("sha256sum", f"{root}/{name}").split()[0] for name in transfer.FILES}
    for name in transfer.FILES:
        p.hit(text, r"□(?= +" + re.escape(name) + r"\b)")
        text = p.expect("selected", "■ +" + re.escape(name))
    lab.require(all(re.search("■ +" + re.escape(name), text) for name in transfer.FILES),
                "Lost marked download")
    p.hit(text, "Transfers")
    text = p.expect("panel", "Drag from Files", "Drop local files", "Download")
    p.hit(text, "Download")
    p.expect("review", "Save to", transfer.LOCAL, "2 items", r"a\.bin", r"b\.txt")
    p.send("Enter")
    started = time.monotonic()
    text = p.expect("approved", "1 active", "Queued", "Cancel", r"a\.bin", r"b\.txt")
    toggle(p, text)
    text = p.expect("hidden", "LabB", absent=("mark1", "Transfers"))
    p.hit(text, "LabB")
    p.expect("foreground", "ROOT=" + transfer.B, absent=("mark1", "Transfers"))
    first, inode = progress(p, started)
    latency = inputs(p, "busy")
    last, current = progress(p, started)
    lab.require(inode == current and last > first, "No overlapping download progress")
    p.log("overlap", inode=inode, first_bytes=first, last_bytes=last)
    deadline = started + transfer.SIZE / (1024 * transfer.RATE) + 10
    while True:
        received = transfer.inventory(p.local, transfer.LOCAL)
        if all(any(line.endswith(" ./" + name) for line in received) for name in transfer.FILES):
            break
        lab.require(time.monotonic() < deadline, f"Incomplete download: {received}")
        time.sleep(.25)
    actual = {name: p.local("sha256sum", f"{transfer.LOCAL}/{name}").split()[0]
              for name in transfer.FILES}
    result = dict(download_seconds=time.monotonic() - started, expected=expected, actual=actual,
                  input=latency, first_bytes=first, last_bytes=last, rate_kib_s=transfer.RATE)
    p.log("download", **result)
    lab.require(actual == expected and len(received) == 2 * len(expected), "Destination mismatch")
    lab.require(not transfer.partials(p.local, transfer.LOCAL), "Remaining partial download")
    lab.require(transfer.inventory(p.remote, root) == original, "Source changed")
    lab.require(transfer.inventory(p.remote, transfer.B) == other, "Wrong workspace modified")
    p.hit(p.expect("finished-away", "LabA"), "LabA")
    toggle(p, p.expect("owner", "ROOT=" + root))
    text = p.expect("restored", "mark1", "Files +Search")
    if "Back" not in text:
        p.hit(p.expect("collapsed", "Transfers"), "Transfers")
    p.expect("completed", r"✓ +a\.bin", r"✓ +b\.txt",
             r"2 done · 0 skipped · 0 failed|✓2 –0 ×0", absent=("Queued", "1 active"))
    return result


def exercise(p, summary):
    p.remote("sh", "-ec", """
        cd "$1"
        mkdir sub
        touch sub/keep
        head -c "$2" /dev/urandom > a.bin
        echo second > b.txt
    """, "sh", transfer.A, str(transfer.SIZE))
    text = p.expect("initial", "LabA", "LabB", "ROOT=" + transfer.A)
    p.hit(text, "LabB")
    p.expect("baseline", "ROOT=" + transfer.B)
    summary["baseline"] = inputs(p, "idle")
    p.send("echo ROOT=$PWD", "Enter")
    text = p.expect("return", "LabA")
    p.hit(text, "LabA")
    toggle(p, p.expect("ready", "ROOT=" + transfer.A))
    text = p.expect("files", "Files +Search", "Transfers", "mark1", "▸ sub")
    p.hit(text, r"□(?= +mark1)")
    text = p.expect("marked", "■ +mark1")
    p.hit(text, r"(?<=▸ )sub")
    p.expect("expanded", "▾ sub", "keep", "■ +mark1")
    time.sleep(1)
    summary["idle"] = watch(p, "idle", 0)
    summary["wake"] = watch(p, "wake", 1)
    p.remote("unlink", transfer.A + "/sub/tick0001")
    p.expect("removed", "keep", absent=("tick0001",))
    summary["burst"] = watch(p, "burst", 400)
    text = p.expect("preserved", "■ +mark1", "tick0400")
    p.hit(text, r"■(?= +mark1)")
    text = p.expect("clear", "□ +mark1", absent=("■ +mark1",))
    summary["download"] = download(p, text)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--revision", required=True)
    args = parser.parse_args()
    devices.validate_run(args.run)
    folder = args.run / "full"
    report = Path(tempfile.mkdtemp(prefix="profile-", dir=args.run))
    print(report, flush=True)
    summary = dict(revision=args.revision, passed=False, cleanup="pending")
    device = p = None
    try:
        device = devices.create(folder)
        devices.verify(folder, device)
        summary.update(alias=device["alias"], sha256=device["sha256"], version=device["version"])
        p = Workbench(transfer.create_client(device), device, report)
        p.attach(args.run, args.revision)
        exercise(p, summary)
        p.status("after", True)
        summary["passed"] = True
    except (Exception, SystemExit, KeyboardInterrupt) as error:
        summary["error"] = f"{type(error).__name__}: {error}"
        if p:
            try:
                p.expect("failure")
            except Exception as capture:
                summary["capture_error"] = str(capture)
        raise
    finally:
        try:
            if device is not None:
                devices.destroy(folder, device)
                summary["cleanup"] = "destroyed"
            else:
                summary["cleanup"] = "inspect full" if folder.exists() else "no active profile"
        except (Exception, SystemExit, KeyboardInterrupt):
            summary.update(passed=False, cleanup="failed")
            raise
        finally:
            (report / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    main()
