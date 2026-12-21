# Windows PowerShell 5.1. Keep all protocol bytes outside the text pipeline.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# Windows PowerShell 5.1's console stream can stall on a second pipe read.
# Reuse its existing SafeFileHandle without compiling a helper on the host.
# A one-byte buffer prevents read-ahead into the native bridge.
$consoleInput = [Console]::OpenStandardInput()
$handleField = $consoleInput.GetType().GetFields([Reflection.BindingFlags]'NonPublic,Instance') |
    Where-Object { $_.FieldType -eq [Microsoft.Win32.SafeHandles.SafeFileHandle] } |
    Select-Object -First 1
if (!$handleField) { throw 'Windows PowerShell cannot access the SSH input pipe' }
$wireIn = [IO.FileStream]::new($handleField.GetValue($consoleInput), [IO.FileAccess]::Read, 1, $false)
$wireOut = [Console]::OpenStandardOutput()
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$limit = 16MB
$installDir = $null
$outBytes = [byte[]]::new($limit)
$errBytes = [byte[]]::new($limit)

function Write-ControlLine([string]$line) {
    $bytes = [Text.Encoding]::ASCII.GetBytes($line + "`n")
    $wireOut.Write($bytes, 0, $bytes.Length)
    $wireOut.Flush()
}

function Receive-InstallFile([string]$path, [long]$remaining) {
    if (!$installDir -or $path -notin @("$installDir\install.ps1", "$installDir\herdr-windows-x86_64.zip")) {
        throw 'Unexpected SSH upload destination'
    }
    if ([IO.File]::GetAttributes($installDir) -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Invalid SSH upload directory'
    }
    $file = [IO.File]::Open($path, 'CreateNew', 'Write', 'None')
    try {
        $chunk = [byte[]]::new(65536)
        while ($remaining -gt 0) {
            $n = $wireIn.Read($chunk, 0, [int][Math]::Min([long]$chunk.Length, $remaining))
            if (!$n) { throw 'Truncated SSH upload' }
            $file.Write($chunk, 0, $n)
            $remaining -= $n
        }
    } finally {
        $file.Dispose()
    }
    Write-ControlLine 'result 0 0 0'
}

$arch = $env:PROCESSOR_ARCHITEW6432
if (!$arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
Write-ControlLine "`nherdr-windows-ready:1:$arch"
while ($true) {
    # Read exactly through LF. Buffered readers can swallow a bridge frame.
    $header = [Text.StringBuilder]::new()
    while (($b = $wireIn.ReadByte()) -ne 10) {
        if ($b -lt 0 -and !$header.Length) { exit 0 }
        if ($b -lt 32 -or $b -gt 126 -or $header.Length -ge 65536) {
            throw 'Invalid SSH request header'
        }
        [void]$header.Append([char]$b)
    }
    if ($header.ToString() -cnotmatch '^(run|upload|bridge) ([0-9]+) ([A-Za-z0-9+/]+=*)$') {
        throw 'Invalid SSH request'
    }
    $op = $Matches[1]
    $size = [long]$Matches[2]
    $body = $utf8.GetString([Convert]::FromBase64String($Matches[3]))
    if ($op -eq 'upload') {
        Receive-InstallFile $body $size
        continue
    }
    if ($size -ne 0 -or $body -cnotmatch '^powershell\.exe (-NoLogo -NoProfile -NonInteractive -EncodedCommand [A-Za-z0-9+/]+=*)\z') {
        throw 'Invalid SSH PowerShell command'
    }
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $PSHOME 'powershell.exe'
    $start.Arguments = $Matches[1]
    $start.UseShellExecute = $false
    if ($op -eq 'bridge') {
        # No redirects. The bridge inherits the original binary SSH handles.
        $child = [Diagnostics.Process]::Start($start)
        $child.WaitForExit()
        exit $child.ExitCode
    }

    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $child = [Diagnostics.Process]::Start($start)
    try {
        $child.StandardInput.Close()
        # Drain both streams concurrently. Fixed-size buffers fail closed on
        # overflow, including when the child is blocked writing another chunk.
        $outStream = [IO.MemoryStream]::new($outBytes)
        $errStream = [IO.MemoryStream]::new($errBytes)
        $outTask = $child.StandardOutput.BaseStream.CopyToAsync($outStream)
        $errTask = $child.StandardError.BaseStream.CopyToAsync($errStream)
        while (!$child.WaitForExit(50)) {
            if ($outTask.IsFaulted -or $errTask.IsFaulted) { throw 'SSH capture failed' }
        }
        if (![Threading.Tasks.Task]::WaitAll([Threading.Tasks.Task[]]@($outTask, $errTask), 5000)) {
            throw 'SSH output did not close'
        }
        $outLen = $outStream.Position
        $errLen = $errStream.Position
        if ($outLen + $errLen -gt $limit) { throw 'SSH response too large' }
        if ($child.ExitCode -eq 0 -and [Text.Encoding]::ASCII.GetString($outBytes, 0, $outLen) -match '(?m)^herdr-remote-install-dir:1:([A-Za-z0-9+/]+=*)\r?$') {
            $dir = $utf8.GetString([Convert]::FromBase64String($Matches[1]))
            $temp = [IO.Path]::GetTempPath()
            if ([IO.Path]::GetFileName($dir) -notmatch '^herdr-remote-[a-f0-9]{32}$' -or
                $dir -ne [IO.Path]::Combine($temp, [IO.Path]::GetFileName($dir))) {
                throw 'Invalid SSH installation directory'
            }
            $installDir = $dir
        }
        Write-ControlLine "result $($child.ExitCode) $outLen $errLen"
        $wireOut.Write($outBytes, 0, $outLen)
        $wireOut.Write($errBytes, 0, $errLen)
        $wireOut.Flush()
    } finally {
        if (!$child.HasExited) { $child.Kill() }
        $child.Dispose()
    }
}
