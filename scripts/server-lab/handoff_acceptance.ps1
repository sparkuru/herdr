<#
Dedicated x64 guest console, clean lab account, trusted extracted package roots.
Use a fresh directory under a writable local parent. Keep the login through shutdown.
powershell -NoProfile -ExecutionPolicy RemoteSigned -File .\handoff_acceptance.ps1 hot "$env:LOCALAPPDATA\m1h" C:\lab\a C:\lab\b
powershell -NoProfile -ExecutionPolicy RemoteSigned -File .\handoff_acceptance.ps1 crash "$env:LOCALAPPDATA\m1c" C:\lab\a
powershell -NoProfile -ExecutionPolicy RemoteSigned -File .\handoff_acceptance.ps1 before-running "$env:LOCALAPPDATA\m1r" C:\lab\a
# Coordinator performs normal guest restart, then:
powershell -NoProfile -ExecutionPolicy RemoteSigned -File .\handoff_acceptance.ps1 after "$env:LOCALAPPDATA\m1r"

powershell -NoProfile -ExecutionPolicy RemoteSigned -File .\handoff_acceptance.ps1 takeover "$env:LOCALAPPDATA\m5" C:\lab\a
powershell -NoProfile -ExecutionPolicy RemoteSigned -File .\handoff_acceptance.ps1 before-takeover "$env:LOCALAPPDATA\m6" C:\lab\a
# After a normal guest restart by the coordinator:
powershell -NoProfile -ExecutionPolicy RemoteSigned -File .\handoff_acceptance.ps1 after "$env:LOCALAPPDATA\m6"
Use -Source default or -Target default on separate fresh takeover runs.
Run as tester. No phase reboots the guest.

Repeat before-waiting and after with another directory and restart. Run
after while uptime is below the printed before value. Observe notices
separately. Record source revisions alongside hashes. Failure leaves
evidence and processes. Use stop ROOT to explicitly stop this run only.
#>
param(
    [ValidateSet('hot','crash','before-running','before-waiting','takeover','before-takeover','after','stop')]
    [string]$Phase, [string]$Root, [string]$Package, [string]$Replacement,
    [ValidateSet('default','project-a')][string]$Source = 'project-a',
    [ValidateSet('default','project-b')][string]$Target = 'project-b'
)
$ErrorActionPreference = 'Stop'

$simulation = @'
param($Mode, $Key)
$ErrorActionPreference = 'Stop'
if ((Get-ExecutionPolicy -Scope Process) -ne 'RemoteSigned') {
    throw 'Expected process-scoped RemoteSigned for the simulated agent'
}
$dir = (Get-Location).Path
if ((Split-Path $dir -Parent) -ne $PSScriptRoot -or
    (Split-Path $dir -Leaf) -notin 'default','project-a','project-b','stopped') {
    throw 'Wrong restored directory'
}
Add-Content starts "$Mode $Key $PID" -Encoding ASCII
if ($Mode -eq 'new') {
    New-Item -ItemType File -Path history -Value ($Key + [Environment]::NewLine) | Out-Null
}
$prior = [IO.File]::ReadAllLines("$dir\history")
if ($prior[0] -cne $Key) { throw 'Wrong conversation' }
[Console]::WriteLine("HISTORY " + ($prior -join ' '))
$tickPath = "$dir\tick"
$tick = 0
if ($Mode -eq 'resume') {
    # Continue from the last persisted tick so a pre-reboot sample remains comparable.
    $stream = [IO.FileStream]::new($tickPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try {
        $reader = [IO.StreamReader]::new($stream, [Text.Encoding]::ASCII)
        try {
            while ($null -ne ($saved = $reader.ReadLine())) { $tick = [int]$saved }
        } finally { $reader.Dispose() }
    } finally { $stream.Dispose() }
    if ($tick -le 0) { throw 'Missing persisted progress' }
}
$line = ''
while ($true) {
    $tick++
    if ($tick % 5 -eq 0) {
        $bytes = [Text.Encoding]::ASCII.GetBytes("$tick" + [Environment]::NewLine)
        $stream = [IO.FileStream]::new($tickPath, [IO.FileMode]::Append, [IO.FileAccess]::Write, [IO.FileShare]::ReadWrite)
        try {
            $stream.Write($bytes, 0, $bytes.Length)
        } finally { $stream.Dispose() }
    }
    if ($Mode -eq 'new' -and (Test-Path pooled) -and !(Test-Path observed)) {
        [Console]::WriteLine("POOL $Key $tick")
        Set-Content observed $tick -Encoding ASCII
    }
    if ($Mode -eq 'new' -and (Test-Path trigger) -and !(Test-Path done)) {
        if ((Get-Content trigger) -eq 'flood') {
            for ($i = 0; $i -lt 32768; $i++) {
                # Change the whole row so ConPTY cannot reuse a constant suffix.
                [Console]::WriteLine(('{0:D5} ' -f $i) * 11)
                if ($i % 16 -eq 0) { Start-Sleep -Milliseconds 10 }
            }
        }
        [Console]::WriteLine("TAIL $Key $tick")
        Set-Content done $tick -Encoding ASCII
    }
    while ([Console]::KeyAvailable) {
        $event = [Console]::ReadKey($true)
        if ($event.Key -eq 'Enter') {
            Add-Content history $line -Encoding ASCII
            if ($line -cmatch '^(blocked|working)_') {
                # No --session or socket override. Exercise the original child environment.
                $state = $Matches[1]
                $report = @('pane','report-agent',$env:HERDR_PANE_ID,'--source','lab','--agent','mock',
                    '--state',$state,'--','powershell.exe','-NoProfile','-ExecutionPolicy','RemoteSigned',
                    '-File','..\agent.ps1','resume',$Key)
                & "$PSScriptRoot\bin\herdr.exe" @report | Out-Null
                if ($LASTEXITCODE -ne 0) { throw 'Child callback failed' }
                $step = $line.Substring(0, $line.Length - $Key.Length).Split('_')[1]
                [Console]::WriteLine("CALLBACK $env:HERDR_TERMINAL_ID $step")
            }
            [Console]::WriteLine("RECEIPT $line")
            $line = ''
        } else {
            $line += $event.KeyChar
        }
    }
    Start-Sleep -Milliseconds 50
}
'@

function Assert-Probe($Condition, $Message) {
    if (!$Condition) { throw $Message }
}

# Independent guest observations. Some VM firmware repeats the boot GUID.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class HandoffBoot {
    [DllImport("ntdll.dll")]
    private static extern int NtQuerySystemInformation(
        uint infoClass, [Out] long[] data, uint size, out uint returned);

    [DllImport("kernel32.dll")]
    private static extern ulong GetTickCount64();

    public static long[] Read() {
        // SystemTimeOfDayInformation starts with BootTime and CurrentTime
        // in 100 ns FILETIME units. Sample the monotonic counter alongside it.
        long[] data = new long[6];
        uint returned;
        int status = NtQuerySystemInformation(3, data, 48, out returned);
        long uptime = checked((long)GetTickCount64());
        if (status < 0 || returned < 16)
            throw new InvalidOperationException(String.Format(
                "SystemTimeOfDayInformation unavailable (NTSTATUS 0x{0:X8}, {1} bytes)", status, returned));
        return new long[] { data[0] / 10000, data[1] / 10000, uptime };
    }
}
'@

function Get-BootSample {
    $values = [HandoffBoot]::Read()
    [pscustomobject]@{ bootMs=$values[0]; observedMs=$values[1]; uptimeMs=$values[2] }
}

function Assert-BootSample($Sample, $Label) {
    foreach ($field in 'bootMs','observedMs','uptimeMs') {
        Assert-Probe ($Sample.$field -is [long] -or $Sample.$field -is [int]) "Missing $Label $field"
    }
    Write-Host "$Label FILETIME ms boot=$($Sample.bootMs) observed=$($Sample.observedMs) uptime=$($Sample.uptimeMs)"
    Assert-Probe ($Sample.bootMs -gt 0 -and $Sample.observedMs -gt $Sample.bootMs -and
        $Sample.uptimeMs -gt 0 -and
        [Math]::Abs($Sample.observedMs - $Sample.bootMs - $Sample.uptimeMs) -le 2000) "Inconsistent $Label clocks"
}

function Wait-Probe($Label, [scriptblock]$Check) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (!(& $Check)) {
        Assert-Probe ($clock.Elapsed.TotalSeconds -lt 90) "Timeout waiting for $Label"
        Start-Sleep -Milliseconds 250
    }
}

function Assert-Regular($Path) {
    $item = Get-Item -LiteralPath $Path -Force
    Assert-Probe (!($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) "Reparse point $Path"
}

function Get-Digest($Path) {
    Assert-Regular $Path
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}

function Copy-Package($Source) {
    $src = (Get-Item -LiteralPath $Source).FullName
    Assert-Regular $src
    Assert-Probe (!$Root.StartsWith($src + '\', [StringComparison]::OrdinalIgnoreCase)) 'Nested destination'
    foreach ($file in 'herdr.exe','conpty\conpty.dll','conpty\herdr-conpty.json',
                      'conpty\x64\OpenConsole.exe','conpty\arm64\OpenConsole.exe') {
        Assert-Probe (Test-Path -LiteralPath "$src\$file" -PathType Leaf) "Missing $file"
    }
    # Overwrite even identical files. A directory rename would miss locked DLLs.
    foreach ($item in Get-ChildItem -LiteralPath $src -Recurse -Force) {
        Assert-Regular $item.FullName
        $relative = $item.FullName.Substring($src.Length + 1)
        $target = "$Root\bin\$relative"
        if (Test-Path -LiteralPath $target) { Assert-Regular $target }
        if ($item.PSIsContainer) {
            [IO.Directory]::CreateDirectory($target) | Out-Null
        } else {
            [IO.File]::Copy($item.FullName, $target, $true)
            $digest = Get-Digest $target
            Assert-Probe ($digest -eq (Get-Digest $item.FullName)) "Copy mismatch $relative"
            Write-Host "Copied $relative $digest"
        }
    }
}

function Save-Probe {
    $record | ConvertTo-Json -Depth 6 | Set-Content "$Root\probe.json" -Encoding UTF8
}

function Invoke-Herdr {
    $output = & $exe @args
    if ($LASTEXITCODE -ne 0) { throw "Herdr failed ($LASTEXITCODE) $args" }
    $output -join [Environment]::NewLine
}

function Test-Running($Name) {
    $status = Invoke-Herdr '--session' $Name status '--json' | ConvertFrom-Json
    Assert-Probe ($status.target.session -ceq $Name -and $status.server.running -is [bool]) "Invalid status $Name"
    if ($status.server.running) {
        Assert-Probe ($status.server.version -eq $status.client.version -and
            $status.server.capabilities.deferred_handoff_v1) "Wrong runtime $Name"
    }
    $status.server.running
}

function Get-Owners {
    Get-Process -Name herdr,OpenConsole -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -like "$Root\local\Herdr-ConPTY-*\*" }
}

function Start-Server($Name) {
    $options = @{
        FilePath=$exe; ArgumentList=@('--session',$Name,'server'); WorkingDirectory=$Root
        WindowStyle='Hidden'; RedirectStandardError="$Root\$Name-$([guid]::NewGuid()).log"
    }
    $proc = Start-Process @options -PassThru
    $servers[$Name] = $proc
    Wait-Probe "$Name server" { Test-Running $Name }
    Assert-Probe (!$proc.HasExited -and $proc.Path -eq $exe) "Unexpected server $Name"
    Write-Host "$Name server $($proc.Id)"
}

function Wait-Output($Name, $Marker, [switch]$Restoring, $Pane = $record.panes.$Name.pane) {
    # Only the read client is retried. Keep stderr separate from terminal text
    # and avoid Windows PowerShell turning native stderr into a terminating error.
    Assert-Probe ($Name -match '^[\w-]+$' -and $pane -match '^[\w:-]+$') 'Invalid read target'
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $exe
    $info.Arguments = "--session $Name pane read $pane --source recent-unwrapped --lines 100 --format text"
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $info.RedirectStandardError = $true
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $attempts = 0
    $lastError = 'none'
    while ($clock.ElapsedMilliseconds -lt 90000) {
        $attempts++
        $reader = [Diagnostics.Process]::Start($info)
        try {
            $stdout = $reader.StandardOutput.ReadToEndAsync()
            $stderr = $reader.StandardError.ReadToEndAsync()
            $remaining = [Math]::Max(0L, 90000L - $clock.ElapsedMilliseconds)
            if (!$reader.WaitForExit([int]$remaining)) {
                $reader.Kill()
                break
            }
            if ($reader.ExitCode -eq 0) {
                if ($stdout.Result.Contains($Marker)) { return }
            } else {
                $detail = $stderr.Result.Trim()
                $lastError = "exit $($reader.ExitCode): " + $detail.Substring(0, [Math]::Min(512, $detail.Length))
                try { $code = ($detail | ConvertFrom-Json).error.code } catch { $code = $null }
                if (!$Restoring -or $reader.ExitCode -ne 1 -or $code -notin 'pane_not_found','pane_not_ready') {
                    throw "$Name $pane read #$attempts failed, $lastError"
                }
            }
        } finally {
            $reader.Dispose()
        }
        Start-Sleep -Milliseconds 250
    }
    throw "$Name $pane timed out waiting for $Marker after $attempts reads, last read error: $lastError"
}

function Send-Receipt($Name, $Label) {
    $entry = $record.panes.$Name
    $token = "$Label$($entry.key)"
    Invoke-Herdr '--session' $Name pane run $entry.pane $token | Out-Null
    Wait-Output $Name "RECEIPT $token"
}

function New-Fixture($Name, $State) {
    $folder = "$Root\$Name"
    New-Item -ItemType Directory -Path $folder | Out-Null
    Start-Server $Name
    $response = Invoke-Herdr '--session' $Name workspace create '--cwd' $folder '--label' $Name '--focus' | ConvertFrom-Json
    $pane = $response.result.root_pane.pane_id
    Assert-Probe ($pane -is [string] -and ![string]::IsNullOrWhiteSpace($pane)) "$Name missing result.root_pane.pane_id"
    $key = [guid]::NewGuid().ToString('N').Substring(0,16)
    $agent = @('powershell.exe','-NoProfile','-ExecutionPolicy','RemoteSigned','-File','..\agent.ps1')
    Invoke-Herdr '--session' $Name pane run $pane "$($agent -join ' ') new $key" | Out-Null
    Wait-Probe "$Name agent" { Test-Path "$folder\tick" }
    # Get-Content attaches provider metadata that ConvertTo-Json would persist.
    $lines = [IO.File]::ReadAllLines("$folder\starts")
    Assert-Probe ($lines.Length -eq 1) "$Name expected one initial launch"
    $first = [string]$lines[0]
    Assert-Probe ($first -cmatch "^new $key [0-9]+$") 'Unexpected agent start'
    $record.panes | Add-Member -NotePropertyName $Name -NotePropertyValue ([pscustomobject]@{
        pane=$pane; key=$key; start=[string]$first; child=[int]($first.Split(' ')[2])
    })
    Write-Host "$Name $pane $first"
    Send-Receipt $Name first
    $resume = $agent + @('resume',$key)
    $report = @('--session',$Name,'pane','report-agent',$pane,'--source','lab','--agent','mock',
        '--state',$State,'--') + $resume
    Invoke-Herdr @report | Out-Null
    if ($Name -ne 'stopped') {
        $data = "$Root\h\data"
        if ($Name -ne 'default') { $data += "\sessions\$Name" }
        Wait-Probe "$Name saved resume" {
            if (!(Test-Path "$data\session.json")) { return $false }
            $snapshot = Get-Content "$data\session.json" -Raw -Encoding UTF8 | ConvertFrom-Json
            foreach ($tab in $snapshot.workspaces.tabs) {
                foreach ($entry in $tab.panes.PSObject.Properties.Value) {
                    if ($entry.agent_resume.argv -contains $key) {
                        Assert-Probe (($entry.agent_resume.argv -join [char]0) -ceq ($resume -join [char]0)) "Wrong $Name resume arguments"
                        $last = $entry.last_agent
                        Assert-Probe ($last.state -ieq $State -and $last.unix_seconds) "Missing $Name $State observation"
                        Write-Host "$Name $State $($last.unix_seconds) $($entry.terminal_size)"
                        return $true
                    }
                }
            }
            return $false
        }
    }
    Save-Probe
}

function Assert-Agent($Name, $Cold, $Second) {
    $entry = $record.panes.$Name
    $folder = "$Root\$Name"
    $key = $entry.key
    $expected = @($key,"first$key")
    if ($Second) { $expected += "second$key" }
    $actual = [IO.File]::ReadAllLines("$folder\history")
    Assert-Probe (($actual -join '|') -ceq ($expected -join '|')) "$Name repeated or unexpected input"
    $starts = [IO.File]::ReadAllLines("$folder\starts")
    Assert-Probe ($starts.Length -eq (1 + [int]$Cold)) "$Name unexpected launch count $($starts.Length)"
    Assert-Probe ($entry.start -is [string] -and $entry.start -ceq "new $key $($entry.child)" -and
        [string]::Equals($starts[0], $entry.start, [StringComparison]::Ordinal)) "$Name initial launch mismatch"
    if ($Cold) { Assert-Probe ($starts[-1] -cmatch "^resume $key [0-9]+$") "$Name wrong resume" }
    $child = Get-Process -Id ([int]($starts[-1].Split(' ')[2]))
    Assert-Probe ($child.ProcessName -eq 'powershell') "$Name missing child"
    $children[$Name] = $child
    Write-Host "$Name $($starts[-1]) inputs $($actual.Length - 1)"
}

function Stop-Fixtures {
    $owners = @(Get-Owners)
    Invoke-Herdr server stop '--all' | Out-Null
    foreach ($proc in @($servers.Values) + @($children.Values) + $owners) {
        Assert-Probe ($proc.WaitForExit(15000)) "Process survived stop $($proc.Id)"
    }
    Wait-Probe 'ConPTY cleanup' { !(Get-Owners) }
    foreach ($name in $record.panes.PSObject.Properties.Name) {
        Assert-Probe (!(Test-Running $name)) "$name still running"
    }
    $record.ready = $false
    Save-Probe
}

function Get-Result($Name) {
    (Invoke-Herdr '--session' $Name @args | ConvertFrom-Json).result
}

function Assert-Rejected($Name, $Code) {
    # Only fixture IDs and fixed command words are accepted here.
    $words = @('--session',$Name) + $args
    foreach ($word in $words) { Assert-Probe ($word -match '^[\w:-]+$') 'Invalid command word' }
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $exe
    $info.Arguments = $words -join ' '
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardError = $true
    $proc = [Diagnostics.Process]::Start($info)
    try {
        $detail = $proc.StandardError.ReadToEndAsync()
        Assert-Probe ($proc.WaitForExit(30000)) "Timeout expecting $Code"
        Assert-Probe ($proc.ExitCode -eq 1 -and ($detail.Result | ConvertFrom-Json).error.code -ceq $Code) "Expected $Code for $words"
    } finally {
        $proc.Dispose()
    }
}

function Assert-SourceEmpty {
    $left = (Get-Result $a pane list).panes | Where-Object {
        $_.terminal_id -ceq $terminal -or $_.agent -eq 'mock'
    }
    Assert-Probe (!$left -and (Get-Result $a agent pool).terminals.Count -eq 0) 'Source retained terminal or callback'
}

function Assert-Mount($Name, $Workspace) {
    $found = @((Get-Result $Name pane list).panes | Where-Object terminal_id -CEQ $terminal)
    Assert-Probe ($found.Count -eq 1 -and $found[0].workspace_id -ceq $Workspace -and
        $found[0].focused -and (Get-Result $Name agent pool).terminals.Count -eq 0) "Wrong mount or focus $Name"
    $item.pane = $found[0].pane_id
    Write-Host "Controller $Name $Workspace $($item.pane) $terminal"
}

function Assert-Conversation {
    $starts = [IO.File]::ReadAllLines("$folder\starts")
    Assert-Probe ($starts.Length -eq (1 + [int]$cold) -and $starts[0] -ceq $item.start) 'Duplicate or changed agent'
    if ($cold) { Assert-Probe ($starts[-1] -cmatch "^resume $key [0-9]+$") 'Wrong conversation' }
    $child = Get-Process -Id ([int]($starts[-1].Split(' ')[2]))
    Assert-Probe ($child.ProcessName -eq 'powershell') 'Missing child'
    $children[$a] = $child
    $actual = [IO.File]::ReadAllLines("$folder\history")
    Assert-Probe (($actual -join '|') -ceq ($expected -join '|')) 'Repeated or unexpected input'
    Write-Host "$($starts[-1]) inputs $($actual.Length - 1)"
}

function Read-ProgressTick($Path) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        try {
            $stream = [IO.FileStream]::new($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
            try {
                # Two complete Int32 records fit in this tail. Ignore an unfinished append.
                $offset = [Math]::Max(0L, $stream.Length - 64L)
                $stream.Position = $offset
                $tail = [byte[]]::new(64)
                $count = $stream.Read($tail, 0, $tail.Length)
                $rows = [Text.Encoding]::ASCII.GetString($tail, 0, $count).Split([char]10)
                if ($rows.Length -ge 2 -and ($offset -eq 0 -or $rows.Length -ge 3)) {
                    $line = $rows[-2].Trim()
                    if ($line.Length) { return [int]$line }
                }
            } finally { $stream.Dispose() }
        } catch {
            # Retry only transient sharing or byte-range locks.
            $cause = $_.Exception.GetBaseException()
            if ($cause -isnot [IO.IOException] -or ($cause.HResult -band 0xffff) -notin 32,33) { throw }
        }
        Assert-Probe ($timer.Elapsed.TotalSeconds -lt 5) "Timeout reading progress from $Path"
        Start-Sleep -Milliseconds 50
    }
}

function Assert-Progress {
    $tick = Read-ProgressTick "$folder\tick"
    Wait-Probe 'Agent progress' { (Read-ProgressTick "$folder\tick") -gt $tick }
    Write-Host "Progress $tick $(Read-ProgressTick "$folder\tick")"
    Assert-Conversation
}

function Send-Report($Name, $Label) {
    $state = $Label.Split('_')[0]
    $token = "$Label$key"
    Invoke-Herdr '--session' $Name pane run $item.pane $token | Out-Null
    Wait-Output $Name "RECEIPT $token" -Pane $item.pane
    Wait-Output $Name "CALLBACK $terminal $($Label.Split('_')[1])" -Pane $item.pane
    $expected.Add($token)
    $pane = (Get-Result $Name pane get $item.pane).pane
    Assert-Probe ($pane.terminal_id -ceq $terminal -and $pane.agent_status -ceq $state) "Missing callback $Name $Label"
    Write-Host "$Name callback $Label"
    Assert-Conversation
}

function Test-Recovery($Name, $Owner) {
    $data = "$Root\h\data"
    if ($Name -ne 'default') { $data += "\sessions\$Name" }
    if (!(Test-Path "$data\session.json")) { return $false }
    $snapshot = Get-Content "$data\session.json" -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($snapshot.pool.PSObject.Properties.Name -ccontains $terminal) { return $false }
    $refs = @(foreach ($tab in $snapshot.workspaces.tabs) {
        foreach ($entry in $tab.panes.PSObject.Properties.Value) {
            if ($entry.terminal_id -ceq $terminal -or $entry.agent_resume.argv -ccontains $key) { $entry }
        }
    })
    if (!$Owner) { return $refs.Count -eq 0 }
    $resume = @('powershell.exe','-NoProfile','-ExecutionPolicy','RemoteSigned','-File','..\agent.ps1','resume',$key)
    return ($refs.Count -eq 1 -and $refs[0].terminal_id -ceq $terminal -and
        ($refs[0].agent_resume.argv -join [char]0) -ceq ($resume -join [char]0))
}

function Invoke-Takeover {
    $cold = $Phase -eq 'after'
    if (!$cold) {
        $record | Add-Member -NotePropertyName source -NotePropertyValue $Source
        $record | Add-Member -NotePropertyName target -NotePropertyValue $Target
        New-Fixture $Source working
    }
    $a = $record.source
    $b = $record.target
    $folder = "$Root\$a"
    $item = $record.panes.$a
    $key = $item.key
    $expected = [Collections.Generic.List[string]]::new()
    $expected.Add($key)
    $expected.Add("first$key")
    $reports = 'blocked_mount','working_taken','blocked_stopped','working_restarted','blocked_hot','working_final'
    if ($cold) {
        $terminal = $item.terminal
        $workspace = $item.target
        foreach ($label in $reports) { $expected.Add("$label$key") }
        $client = Start-Process -FilePath $exe -WorkingDirectory $Root -PassThru
        foreach ($name in $a,$b) { Wait-Probe "$name automatic start" { Test-Running $name } }
        Wait-Output $b "HISTORY $key first$key" -Restoring -Pane $item.pane
        Assert-Progress
        Assert-SourceEmpty
        Assert-Mount $b $workspace
        Assert-Probe (!$client.HasExited) 'Ordinary client exited'
        Send-Report $b blocked_cold
    } else {
        $initial = (Get-Result $a pane get $item.pane).pane
        $terminal = $initial.terminal_id
        $origin = $initial.workspace_id
        Invoke-Herdr '--session' $a tab create '--workspace' $origin '--no-focus' | Out-Null
        $dest = (Get-Result $a workspace create '--cwd' $Root).workspace.workspace_id
        Assert-Probe ((Get-Result $a agent background $item.pane).terminal_id -ceq $terminal) 'Background changed identity'
        Invoke-Herdr '--session' $a workspace close $origin | Out-Null
        $remaining = (Get-Result $a workspace list).workspaces
        Assert-Probe ($remaining.Count -eq 1 -and $remaining[0].workspace_id -ceq $dest) 'Origin not closed'
        Assert-Rejected $a workspace_not_found agent attach $terminal '--workspace' $origin
        Assert-Rejected $a pane_not_found pane run $item.pane stale
        $pool = (Get-Result $a agent pool).terminals
        Assert-Probe ($pool.Count -eq 1 -and $pool[0].terminal_id -ceq $terminal -and
            $pool[0].agent_status -ceq 'working') 'Missing background agent'
        [IO.File]::WriteAllText("$folder\pooled", 'finish')
        Wait-Probe 'Background output' { (Test-Path "$folder\observed") -and [int](Get-Content "$folder\observed") -gt 0 }
        Assert-Progress
        Invoke-Herdr '--session' $a agent attach $terminal '--workspace' $dest | Out-Null
        Assert-Mount $a $dest
        Wait-Output $a "POOL $key $(Get-Content "$folder\observed")"
        $old = $item.pane
        Send-Report $a $reports[0]
        Start-Server $b
        $workspace = (Get-Result $b workspace create '--cwd' $Root).workspace.workspace_id
        Invoke-Herdr '--session' $b agent takeover $terminal '--from' $a '--workspace' $workspace | Out-Null
        Assert-Mount $b $workspace
        $item | Add-Member -NotePropertyName terminal -NotePropertyValue $terminal
        $item | Add-Member -NotePropertyName target -NotePropertyValue $workspace
        Save-Probe
        Assert-SourceEmpty
        Assert-Rejected $a pane_not_found pane run $old stale
        Assert-Rejected $a terminal_not_pooled agent terminate $terminal
        Wait-Probe 'Transferred recovery' { (Test-Recovery $a $false) -and (Test-Recovery $b $true) }
        Send-Report $b $reports[1]
        Invoke-Herdr '--session' $a server stop | Out-Null
        Assert-Probe ($servers[$a].WaitForExit(15000) -and !(Test-Running $a)) 'Source still online'
        Send-Report $b $reports[2]
        Assert-Probe (!(Test-Running $a)) 'Callback restarted source'
        Start-Server $a
        Assert-SourceEmpty
        Assert-Rejected $a pane_not_found pane run $old stale
        Send-Report $b $reports[3]
        Invoke-Herdr '--session' $b server handoff | Out-Null
        Assert-Probe ($servers[$b].WaitForExit(15000) -and !(Test-Running $b) -and (Test-Running $a)) 'Wrong handoff scope'
        [IO.File]::WriteAllText("$folder\trigger", 'finish')
        Wait-Probe 'Detached output' { (Test-Path "$folder\done") -and [int](Get-Content "$folder\done") -gt 0 }
        Assert-Progress
        Start-Server $b
        Wait-Output $b "TAIL $key $(Get-Content "$folder\done")" -Restoring -Pane $item.pane
        Assert-Mount $b $workspace
        Send-Report $b $reports[4]
        Send-Report $b $reports[5]
        Wait-Probe 'Final recovery' { (Test-Recovery $a $false) -and (Test-Recovery $b $true) }
    }
    Assert-SourceEmpty
    Assert-Progress
    if ($Phase -eq 'before-takeover') {
        $record.before = Get-BootSample
        Assert-BootSample $record.before 'before'
        $record.ready = $true
        Save-Probe
        Write-Host 'Prepared for coordinator shutdown'
        return
    }
    Assert-Probe ((Get-Result $b agent background $item.pane).terminal_id -ceq $terminal) 'Target lost terminal'
    Invoke-Herdr '--session' $b agent terminate $terminal | Out-Null
    Assert-Probe ($children[$a].WaitForExit(15000)) 'Agent survived explicit termination'
    Assert-Probe ((Get-Result $b agent pool).terminals.Count -eq 0 -and (Test-Running $a)) 'Termination affected wrong session'
    Stop-Fixtures
    Assert-Probe (!(Test-Running $b)) 'Target survived cleanup'
    if ($cold) { Assert-Probe ($client.WaitForExit(15000)) 'Client survived stop' }
    Write-Host "$Phase takeover passed"
}

Assert-Probe ($Source -ne $Target -and $env:PROCESSOR_ARCHITECTURE -eq 'AMD64' -and $Phase -and
    $Root -match '^[a-zA-Z]:\\(?:[\w .-]+\\)*[\w-]+$' -and
    [IO.Path]::GetFullPath($Root) -eq $Root) 'Use an absolute local run path under a writable directory'
$parent = Get-Item -LiteralPath (Split-Path -Parent $Root) -Force
while ($parent) {
    Assert-Regular $parent.FullName
    $parent = $parent.Parent
}
$account = [Security.Principal.WindowsIdentity]::GetCurrent().User
$exe = "$Root\bin\herdr.exe"
$servers = @{}
$children = @{}
$states = [ordered]@{'default'='working'; 'project-a'='blocked'; 'project-b'='idle'}
$names = @($states.Keys)
if ($Phase -eq 'crash') { $names = @('project-a') }
if ($Phase -in 'after','stop') {
    foreach ($dir in $Root,"$Root\bin","$Root\h","$Root\local","$Root\probe.json") { Assert-Regular $dir }
    $record = Get-Content "$Root\probe.json" -Raw | ConvertFrom-Json
    Assert-Probe ($record.root -eq $Root -and $record.machine -eq $env:COMPUTERNAME -and
        $record.sid -eq $account.Value -and $record.hash -eq (Get-Digest $exe)) 'Run identity mismatch'
    if ($Phase -eq 'after') {
        Assert-Probe ($record.ready -is [bool] -and $record.ready -and
            $record.phase -in 'before-running','before-waiting','before-takeover') 'Need prepared guest'
        Assert-BootSample $record.before 'before'
        $after = Get-BootSample
        Assert-BootSample $after 'after'
        Assert-Probe ($after.bootMs -gt $record.before.observedMs -and
            $after.uptimeMs -lt $record.before.uptimeMs) 'Guest restart not proven by boot time and uptime reset'
        $record.after = $after
        Save-Probe
    }
} else {
    Assert-Probe ($Package -and !(Test-Path -LiteralPath $Root)) 'Need package and fresh root'
    if ($Phase -eq 'hot') {
        Assert-Probe ($Replacement -and (Get-Digest "$Replacement\herdr.exe") -ne
            (Get-Digest "$Package\herdr.exe")) 'Need distinct compatible packages'
    }
    New-Item -ItemType Directory -Path $Root | Out-Null
    # Change only the new directory's DACL. Never write owner or audit fields.
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetAccessRuleProtection($true,$false)
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
        $account,'FullControl','ContainerInherit,ObjectInherit','None','Allow'))
    [IO.Directory]::SetAccessControl($Root, $acl)
    foreach ($part in 'bin','h\config','local','profile','temp','roaming') {
        [IO.Directory]::CreateDirectory("$Root\$part") | Out-Null
    }
    Copy-Package $Package
    $simulation | Set-Content "$Root\agent.ps1" -Encoding ASCII
    @('onboarding = false','[terminal]','default_shell = "powershell.exe"',
        '[session]','resume_agents_on_restore = true') | Set-Content "$Root\h\config\config.toml" -Encoding ASCII
    $record = [pscustomobject]@{root=$Root; machine=$env:COMPUTERNAME; sid=$account.Value; before=$null; after=$null
        hash=(Get-Digest $exe); phase=$Phase; ready=$false; panes=[pscustomobject]@{}}
    Save-Probe
}

Get-ChildItem Env:HERDR_* | ForEach-Object { Remove-Item "Env:$($_.Name)" }
$env:HERDR_HOME = "$Root\h"
$env:USERPROFILE = "$Root\profile"
$env:HOME = $env:USERPROFILE
$env:LOCALAPPDATA = "$Root\local"
$env:APPDATA = "$Root\roaming"
$env:TEMP = $env:TMP = "$Root\temp"
Set-Location $Root
Write-Host "$Phase $env:COMPUTERNAME $($record.hash) $(Invoke-Herdr '--version')"
if ($Phase -eq 'stop') { Stop-Fixtures; return }
if ($record.phase -in 'takeover','before-takeover') { Invoke-Takeover; return }
if ($Phase -ne 'after') {
    New-Fixture stopped idle
    Invoke-Herdr '--session' stopped server handoff | Out-Null
    Assert-Probe ($servers.stopped.WaitForExit(15000)) 'Stopped server still running'
    $stopped = Get-Process -Id $record.panes.stopped.child
    Invoke-Herdr '--session' stopped server stop | Out-Null
    Assert-Probe ($stopped.WaitForExit(15000)) 'Waiting child survived stop'
    Wait-Probe 'waiting stop' { !(Get-Owners) }
    foreach ($name in $names) { New-Fixture $name $states[$name] }
    $original = @(Get-Owners)
    foreach ($proc in $original) { Write-Host "Owner $($proc.Id) $($proc.Path)" }
    foreach ($type in 'herdr','OpenConsole') {
        Assert-Probe (@($original | Where-Object ProcessName -eq $type).Count -ge $names.Count) "Missing $type"
    }
    if ($Phase -ne 'before-running') {
        if ($Phase -eq 'crash') {
            $victim = $servers['project-a']
            Assert-Probe (!$victim.HasExited -and $victim.Path -eq $exe) 'Lost foreground server'
            $victim.Kill()
        } else {
            Invoke-Herdr server handoff '--all' | Out-Null
        }
        foreach ($name in $names) {
            Assert-Probe ($servers[$name].WaitForExit(15000) -and !(Test-Running $name)) "$name still online"
            $trigger = if ($Phase -eq 'hot') { 'flood' } else { 'finish' }
            [IO.File]::WriteAllText("$Root\$name\signal", $trigger)
            [IO.File]::Move("$Root\$name\signal","$Root\$name\trigger")
        }
        if ($Phase -eq 'hot') {
            Copy-Package $Replacement
            $record.hash = Get-Digest $exe
            Save-Probe
            Write-Host "Replacement $($record.hash) $(Invoke-Herdr '--version')"
        }
        foreach ($name in $names) {
            Wait-Probe "$name detached output" {
                (Test-Path "$Root\$name\done") -and
                    (Read-ProgressTick "$Root\$name\tick") -gt [int](Get-Content "$Root\$name\done")
            }
            Write-Host "$name detached ticks $(Get-Content "$Root\$name\done") $(Read-ProgressTick "$Root\$name\tick")"
            Assert-Agent $name $false $false
        }
    }
    if ($Phase -like 'before-*') {
        $record.before = Get-BootSample
        Assert-BootSample $record.before 'before'
        $record.ready = $true
        Save-Probe
        Write-Host 'Prepared for coordinator shutdown'
        return
    }
}
if ($Phase -eq 'crash') {
    Start-Server 'project-a'
} else {
    $client = Start-Process -FilePath $exe -WorkingDirectory $Root -PassThru
}
$cold = $Phase -eq 'after'
foreach ($name in $names) {
    Wait-Probe "$name automatic start" { Test-Running $name }
    $key = $record.panes.$name.key
    $marker = if ($cold) { "HISTORY $key first$key" } else { "TAIL $key $(Get-Content "$Root\$name\done")" }
    Wait-Output $name $marker -Restoring
    Assert-Agent $name $cold $false
}
Start-Sleep -Seconds 2
if ($Phase -ne 'crash') { Assert-Probe (!$client.HasExited) 'Ordinary client exited' }
foreach ($name in $names) {
    Assert-Agent $name $cold $false
    Send-Receipt $name second
}
Start-Sleep -Seconds 1
foreach ($name in $names) { Assert-Agent $name $cold $true }
Assert-Probe (!(Test-Running stopped) -and @(Get-Content "$Root\stopped\starts").Count -eq 1) 'Revived stopped'
if (!$cold) {
    foreach ($proc in $original) { Assert-Probe (!$proc.HasExited) 'Lost original host' }
}
Stop-Fixtures
Write-Host "$Phase passed"
