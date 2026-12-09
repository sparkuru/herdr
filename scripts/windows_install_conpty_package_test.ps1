param(
    [Parameter(Mandatory = $true)]
    [string]$ArchivePath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$installerPath = (Resolve-Path -LiteralPath "$PSScriptRoot\..\distribution\install.ps1").Path
$bootstrapPath = (Resolve-Path -LiteralPath "$PSScriptRoot\..\distribution\install.cmd").Path
$bootstrapContent = Get-Content -LiteralPath $bootstrapPath -Raw
foreach ($forbiddenCommand in @("curl.exe", "Invoke-RestMethod", "Invoke-WebRequest", "Invoke-Expression", "iex")) {
    if ($bootstrapContent -match "(?i)\b$([regex]::Escape($forbiddenCommand))\b") {
        throw "CMD bootstrap uses forbidden PowerShell network execution: $forbiddenCommand"
    }
}
$parseErrors = $null
$tokens = $null
$installerAst = [System.Management.Automation.Language.Parser]::ParseFile(
    $installerPath,
    [ref]$tokens,
    [ref]$parseErrors
)
if ($parseErrors.Count -ne 0) {
    throw ($parseErrors | Out-String)
}
$forbiddenPowerShellCommands = @(
    $installerAst.FindAll(
        { param($node) $node -is [System.Management.Automation.Language.CommandAst] },
        $true
    ) |
        ForEach-Object { $_.GetCommandName() } |
        Where-Object {
            $_ -in @("curl.exe", "Invoke-RestMethod", "Invoke-WebRequest", "Invoke-Expression", "irm", "iwr", "iex")
        }
)
if ($forbiddenPowerShellCommands.Count -ne 0) {
    throw "installer uses forbidden PowerShell network execution: $($forbiddenPowerShellCommands -join ', ')"
}
foreach ($functionName in @("Prepend-PathEntry", "Update-PathRegistryEntry")) {
    $definition = $installerAst.FindAll(
        {
            param($node)
            $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
                $node.Name -eq $functionName
        },
        $true
    ) | Select-Object -First 1
    if ($null -eq $definition) {
        throw "installer is missing function $functionName"
    }
    Invoke-Expression $definition.Extent.Text
}

$pathTestVariable = "HERDR_INSTALLER_PATH_TEST"
$oldPathTestVariable = [Environment]::GetEnvironmentVariable($pathTestVariable, "Process")
$ownedPathTestVariable = "HERDR_INSTALLER_OWNED_PATH_TEST"
$oldOwnedPathTestVariable = [Environment]::GetEnvironmentVariable($ownedPathTestVariable, "Process")
$testRegistryPath = "Software\HerdrInstallerTests-$([Guid]::NewGuid().ToString('N'))"
$testEnvironmentKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($testRegistryPath)
if ($null -eq $testEnvironmentKey) {
    throw "unable to create temporary installer test registry key"
}
try {
    [Environment]::SetEnvironmentVariable($pathTestVariable, "C:\expanded", "Process")
    [Environment]::SetEnvironmentVariable($ownedPathTestVariable, "C:\Herdr", "Process")
    $testEnvironmentKey.SetValue(
        "Path",
        "C:\Herdr\releases\deleted;%$ownedPathTestVariable%\bin;C:\Herdr\bin;%$pathTestVariable%\bin;`"C:\Program Files\Tool`";C:\existing;C:\Herdr\releases\old\nested;C:\Herdr\releases-old\old;C:\Herdr\releases\deleted",
        [Microsoft.Win32.RegistryValueKind]::ExpandString
    )
    $ownedEntries = @("C:\Herdr\bin", "C:\Herdr\current")
    $pathChanged = Update-PathRegistryEntry `
        -EnvironmentKey $testEnvironmentKey `
        -Entry "C:\Herdr\releases\new" `
        -OwnedEntriesToRemove $ownedEntries `
        -OwnedEntryParentToRemove "C:\Herdr\releases"
    if (-not $pathChanged) {
        throw "installer PATH update reported no change"
    }
    if (Update-PathRegistryEntry `
        -EnvironmentKey $testEnvironmentKey `
        -Entry "C:\Herdr\releases\new" `
        -OwnedEntriesToRemove $ownedEntries `
        -OwnedEntryParentToRemove "C:\Herdr\releases") {
        throw "installer PATH update was not idempotent"
    }

    $options = [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames
    $rawPath = $testEnvironmentKey.GetValue("Path", $null, $options)
    $expectedPath = "C:\Herdr\releases\new;%$pathTestVariable%\bin;`"C:\Program Files\Tool`";C:\existing;C:\Herdr\releases\old\nested;C:\Herdr\releases-old\old"
    if ($rawPath -cne $expectedPath) {
        throw "installer changed raw PATH: expected '$expectedPath', got '$rawPath'"
    }
    if ($testEnvironmentKey.GetValueKind("Path") -ne [Microsoft.Win32.RegistryValueKind]::ExpandString) {
        throw "installer changed the PATH registry value kind"
    }
} finally {
    $testEnvironmentKey.Dispose()
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($testRegistryPath, $false)
    [Environment]::SetEnvironmentVariable($pathTestVariable, $oldPathTestVariable, "Process")
    [Environment]::SetEnvironmentVariable($ownedPathTestVariable, $oldOwnedPathTestVariable, "Process")
}

$archive = (Resolve-Path -LiteralPath $ArchivePath).Path
$root = Join-Path $env:RUNNER_TEMP ("herdr-installer-test-" + [Guid]::NewGuid().ToString("N"))
$herdrHome = Join-Path $root "home"
$installDir = Join-Path $root "bin"
New-Item -ItemType Directory -Force -Path $root | Out-Null
$hash = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLowerInvariant()

$listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
$manifestUrl = "http://127.0.0.1:$port/latest.json"
$oldHerdrHome = $env:HERDR_HOME
$oldInstallerUrl = $env:HERDR_INSTALLER_URL
$oldChannel = $env:HERDR_CHANNEL
$oldProcessPath = $env:Path
$registryOptions = [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames
$realUserEnvironmentKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
if ($null -eq $realUserEnvironmentKey) {
    throw "unable to open the current user's environment registry key"
}
$realUserPathExisted = $realUserEnvironmentKey.GetValueNames() -contains "Path"
$realUserPath = if ($realUserPathExisted) {
    $realUserEnvironmentKey.GetValue("Path", $null, $registryOptions)
} else {
    $null
}
$realUserPathKind = if ($realUserPathExisted) {
    $realUserEnvironmentKey.GetValueKind("Path")
} else {
    $null
}
$realUserEnvironmentKey.Dispose()
try {
    $blockedHome = Join-Path $root "blocked-home"
    $blockedBin = Join-Path $root "blocked-bin"
    New-Item -ItemType Directory -Force -Path $blockedBin | Out-Null
    $existingHerdr = Join-Path $blockedBin "herdr.exe"
    [System.IO.File]::WriteAllBytes($existingHerdr, [byte[]](1, 2, 3))
    $env:HERDR_HOME = $blockedHome
    $env:HERDR_INSTALLER_URL = $manifestUrl
    $env:HERDR_CHANNEL = "stable"

    $blocked = $false
    try {
        & $installerPath -Channel stable -ManifestUrl $manifestUrl -InstallDir $blockedBin
    } catch {
        if ($_.Exception.Message -notlike "This fork does not install upstream Herdr binaries.*") {
            throw
        }
        $blocked = $true
    }
    if (-not $blocked) { throw "PowerShell installer accepted an upstream download" }
    & $bootstrapPath -ManifestUrl $manifestUrl -InstallDir $blockedBin
    if ($LASTEXITCODE -eq 0) { throw "CMD installer accepted an upstream download" }
    if ($listener.Pending()) { throw "installer attempted to download a manifest or bootstrap" }
    if (Test-Path -LiteralPath $blockedHome) { throw "blocked installer created an installation home" }
    if (([System.IO.File]::ReadAllBytes($existingHerdr) -join ',') -cne '1,2,3') {
        throw "blocked installer modified an existing executable"
    }
    $realUserEnvironmentKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment")
    try {
        $blockedPath = $realUserEnvironmentKey.GetValue("Path", $null, $registryOptions)
        if ($blockedPath -cne $realUserPath -or $env:Path -cne $oldProcessPath) {
            throw "blocked installer modified PATH"
        }
    } finally {
        $realUserEnvironmentKey.Dispose()
    }

    $env:HERDR_HOME = $herdrHome
    $env:Path = $oldProcessPath
    $partialLocalModeRejected = $false
    try {
        & $installerPath -InstallDir $installDir -LocalPackagePath $archive
    } catch {
        if ($_.Exception.Message -notlike "Local package mode requires*") { throw }
        $partialLocalModeRejected = $true
    }
    if (-not $partialLocalModeRejected) { throw "installer accepted partial local-package inputs" }

    $localArgs = @{
        ManifestUrl = $manifestUrl
        InstallDir = $installDir
        LocalPackagePath = $archive
        LocalPackageFormat = "zip"
        LocalPackageIdentity = "0.0.0-fork.installer-test"
        LocalPackageSha256 = $hash
    }
    $invalidArgs = $localArgs.Clone()
    $invalidArgs.LocalPackageFormat = "exe"
    $invalidFormatRejected = $false
    try { & $installerPath @invalidArgs } catch {
        if ($_.Exception.Message -notlike "Local Herdr package must be a complete Windows ZIP*") { throw }
        $invalidFormatRejected = $true
    }
    if (-not $invalidFormatRejected) { throw "installer accepted an incomplete executable-only package" }

    $invalidArgs = $localArgs.Clone()
    $invalidArgs.LocalPackageSha256 = "0" * 64
    $badLocalChecksumRejected = $false
    try { & $installerPath @invalidArgs } catch {
        if ($_.Exception.Message -notlike "Herdr checksum did not match.*") { throw }
        $badLocalChecksumRejected = $true
    }
    if (-not $badLocalChecksumRejected) { throw "installer accepted the wrong local package checksum" }
    if (Test-Path -LiteralPath $herdrHome) { throw "invalid local package modified the installation home" }

    & $installerPath @localArgs
    if (-not (Test-Path -LiteralPath (Join-Path $installDir "herdr.exe") -PathType Leaf)) {
        throw "installer did not activate the verified local package"
    }
    $badCachedChecksumRejected = $false
    try { & $installerPath @invalidArgs } catch {
        if ($_.Exception.Message -notlike "Herdr checksum did not match.*") { throw }
        $badCachedChecksumRejected = $true
    }
    if (-not $badCachedChecksumRejected) { throw "installer skipped checksum verification for an existing release" }
    if ($listener.Pending()) { throw "local package installation attempted a network download" }

    $required = @(
        "herdr.exe",
        "conpty\herdr-conpty.json",
        "conpty\conpty.dll",
        "conpty\x64\OpenConsole.exe",
        "conpty\arm64\OpenConsole.exe",
        "THIRD-PARTY-NOTICES\Microsoft.Windows.Console.ConPTY-LICENSE.txt",
        "THIRD-PARTY-NOTICES\Microsoft.Windows.Console.ConPTY-NOTICE.md"
    )
    foreach ($relative in $required) {
        if (-not (Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf)) {
            throw "installer did not activate required file $relative"
        }
    }

    $releasesDir = Join-Path $herdrHome "packages\standalone\releases"
    $releaseDir = Get-ChildItem -LiteralPath $releasesDir -Directory |
        Where-Object { -not $_.Name.StartsWith(".staging.") } |
        Select-Object -First 1
    if ($null -eq $releaseDir) {
        throw "installer did not create a versioned release"
    }

    $digestMarker = Join-Path $releaseDir.FullName ".herdr-package-sha256"
    if ([System.IO.File]::ReadAllText($digestMarker) -cne $hash) {
        throw "installer did not record the full local package digest"
    }
    $originalExecutableHash = (Get-FileHash -Algorithm SHA256 (Join-Path $installDir "herdr.exe")).Hash
    $packageTree = Join-Path $root "repacked-package"
    Expand-Archive -LiteralPath $archive -DestinationPath $packageTree
    $alternateExe = Join-Path $packageTree "herdr.exe"
    $exeStream = [System.IO.File]::Open($alternateExe, [System.IO.FileMode]::Append, [System.IO.FileAccess]::Write)
    try { $exeStream.WriteByte(42) } finally { $exeStream.Dispose() }
    $alternateExecutableHash = (Get-FileHash -Algorithm SHA256 $alternateExe).Hash
    if ($alternateExecutableHash -ceq $originalExecutableHash) {
        throw "alternate executable fixture did not change"
    }
    $alternateArchive = Join-Path $root "alternate.zip"
    $packageEntries = @(Get-ChildItem -LiteralPath $packageTree -Force | ForEach-Object { $_.FullName })
    Compress-Archive -LiteralPath $packageEntries -DestinationPath $alternateArchive
    $alternateHash = (Get-FileHash -Algorithm SHA256 $alternateArchive).Hash.ToLowerInvariant()
    if ($alternateHash -ceq $hash) { throw "alternate archive fixture did not change" }
    $alternateArgs = $localArgs.Clone()
    $alternateArgs.LocalPackagePath = $alternateArchive
    $alternateArgs.LocalPackageSha256 = $alternateHash.ToUpperInvariant()
    & $installerPath @alternateArgs
    if ((Get-FileHash -Algorithm SHA256 (Join-Path $installDir "herdr.exe")).Hash -cne $alternateExecutableHash) {
        throw "installer reused a different package with the same identity"
    }
    if ([System.IO.File]::ReadAllText($digestMarker) -cne $alternateHash) {
        throw "installer did not bind the activated release to the full alternate package digest"
    }

    $reservedMarker = Join-Path $packageTree ".herdr-package-sha256"
    [System.IO.File]::WriteAllText($reservedMarker, $hash)
    $reservedArchive = Join-Path $root "reserved-marker.zip"
    $packageEntries = @(Get-ChildItem -LiteralPath $packageTree -Force | ForEach-Object { $_.FullName })
    Compress-Archive -LiteralPath $packageEntries -DestinationPath $reservedArchive
    $reservedArgs = $localArgs.Clone()
    $reservedArgs.LocalPackagePath = $reservedArchive
    $reservedArgs.LocalPackageSha256 = (Get-FileHash -Algorithm SHA256 $reservedArchive).Hash
    $reservedRejected = $false
    try { & $installerPath @reservedArgs } catch {
        if ($_.Exception.Message -notlike "Local Herdr package contains the reserved installer digest marker.*") { throw }
        $reservedRejected = $true
    }
    if (-not $reservedRejected) { throw "installer accepted a package-provided digest marker" }
    if ((Get-FileHash -Algorithm SHA256 (Join-Path $installDir "herdr.exe")).Hash -cne $alternateExecutableHash) {
        throw "rejected package replaced the active executable"
    }
    if ([System.IO.File]::ReadAllText($digestMarker) -cne $alternateHash) {
        throw "rejected package changed the active release digest"
    }

    & $installerPath @localArgs
    if ((Get-FileHash -Algorithm SHA256 (Join-Path $installDir "herdr.exe")).Hash -cne $originalExecutableHash) {
        throw "installer did not reactivate the original package for the same identity"
    }
    Remove-Item -LiteralPath $digestMarker -Force
    [System.IO.File]::WriteAllText((Join-Path $releaseDir.FullName "legacy-fixture"), "legacy")
    & $installerPath @localArgs
    if (Test-Path -LiteralPath (Join-Path $releaseDir.FullName "legacy-fixture")) {
        throw "installer reused a legacy release without a package digest"
    }
    if ([System.IO.File]::ReadAllText($digestMarker) -cne $hash) {
        throw "installer did not record the digest while migrating a legacy release"
    }

    Remove-Item -LiteralPath (Join-Path $releaseDir.FullName "conpty\conpty.dll") -Force
    $missingArgs = $localArgs.Clone()
    $missingArgs.LocalPackagePath = Join-Path $root "missing.zip"
    $missingPackageRejected = $false
    try { & $installerPath @missingArgs } catch { $missingPackageRejected = $true }
    if (-not $missingPackageRejected) { throw "installer accepted a missing local package" }
    if (-not (Test-Path -LiteralPath (Join-Path $releaseDir.FullName "herdr.exe") -PathType Leaf)) {
        throw "failed repair removed the existing release"
    }

    $stagedConpty = Join-Path $releasesDir ".staging.$($releaseDir.Name).$PID\conpty\conpty.dll"

    $transientLockState = @{ Handle = $null; Acquired = $false; Released = $false }
    $transientLockTimer = New-Object System.Timers.Timer
    $transientLockTimer.Interval = 300
    $transientLockTimer.AutoReset = $false
    $transientLockSource = "HerdrTransientInstallerLock-$PID"
    $transientLockRelease = Register-ObjectEvent `
        -InputObject $transientLockTimer `
        -EventName Elapsed `
        -SourceIdentifier $transientLockSource `
        -MessageData $transientLockState `
        -Action {
            $state = $event.MessageData
            if ($null -ne $state.Handle) {
                $state.Handle.Dispose()
                $state.Handle = $null
            }
            $state.Released = $true
        }
    $lockStagedFileTransiently = {
        if (-not $transientLockState.Acquired) {
            $transientLockState.Handle = [System.IO.File]::Open(
                $stagedConpty,
                [System.IO.FileMode]::Open,
                [System.IO.FileAccess]::Read,
                [System.IO.FileShare]::Read
            )
            $transientLockState.Acquired = $true
            $transientLockTimer.Start()
        }
    }.GetNewClosure()
    $transientLockBreakpoint = Set-PSBreakpoint -Script $installerPath -Variable "backupDir" -Mode Write -Action $lockStagedFileTransiently
    try {
        & $installerPath @localArgs
        if (-not $transientLockState.Acquired) {
            throw "installer did not acquire the transient staged-file lock"
        }
        if (-not $transientLockState.Released) {
            throw "installer activated the release before the transient lock was released"
        }
        if (-not (Test-Path -LiteralPath (Join-Path $releaseDir.FullName "conpty\conpty.dll") -PathType Leaf)) {
            throw "installer did not repair the release after the transient lock cleared"
        }
    } finally {
        Remove-PSBreakpoint -Breakpoint $transientLockBreakpoint
        $transientLockTimer.Stop()
        Unregister-Event -SourceIdentifier $transientLockSource -ErrorAction SilentlyContinue
        Remove-Job -Id $transientLockRelease.Id -Force -ErrorAction SilentlyContinue
        if ($null -ne $transientLockState.Handle) {
            $transientLockState.Handle.Dispose()
        }
        $transientLockTimer.Dispose()
    }

    Remove-Item -LiteralPath (Join-Path $releaseDir.FullName "conpty\conpty.dll") -Force
    $lockState = @{ Handle = $null }
    $lockStagedFile = {
        if ($null -eq $lockState.Handle) {
            $lockState.Handle = [System.IO.File]::Open(
                $stagedConpty,
                [System.IO.FileMode]::Open,
                [System.IO.FileAccess]::Read,
                [System.IO.FileShare]::Read
            )
        }
    }.GetNewClosure()
    $swapBreakpoint = Set-PSBreakpoint -Script $installerPath -Variable "backupDir" -Mode Write -Action $lockStagedFile
    try {
        $swapFailed = $false
        try {
            & $installerPath @localArgs
        } catch {
            $swapFailed = $true
        }
        if ($null -eq $lockState.Handle) {
            throw "installer did not acquire the staged file handle before the swap"
        }
        if (-not $swapFailed) {
            throw "installer unexpectedly activated a release with a locked staged file"
        }
        if (-not (Test-Path -LiteralPath (Join-Path $releaseDir.FullName "herdr.exe") -PathType Leaf)) {
            throw "failed activation did not restore the prior release"
        }
        if (@(Get-ChildItem -LiteralPath $releasesDir -Force -Directory -Filter ".backup.$($releaseDir.Name).*").Count -ne 0) {
            throw "failed activation stranded a release backup"
        }
        foreach ($junction in @($installDir, (Join-Path $herdrHome "packages\standalone\current"))) {
            if (-not (Test-Path -LiteralPath (Join-Path $junction "herdr.exe") -PathType Leaf)) {
                throw "failed activation left an invalid installer junction at $junction"
            }
        }
    } finally {
        Remove-PSBreakpoint -Breakpoint $swapBreakpoint
        if ($null -ne $lockState.Handle) {
            $lockState.Handle.Dispose()
        }
    }

    & $installerPath @localArgs
    if (-not (Test-Path -LiteralPath (Join-Path $installDir "conpty\conpty.dll") -PathType Leaf)) {
        throw "installer did not repair an incomplete release"
    }

    $x64HostDir = Join-Path $releaseDir.FullName "conpty\x64"
    $junctionTarget = Join-Path $root "junction-target"
    Move-Item -LiteralPath $x64HostDir -Destination $junctionTarget
    New-Item -ItemType Junction -Path $x64HostDir -Target $junctionTarget | Out-Null
    & $installerPath @localArgs
    $repairedHostDir = Get-Item -LiteralPath (Join-Path $installDir "conpty\x64") -Force
    if ($repairedHostDir.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "installer accepted a reparse-point ConPTY directory"
    }

    $currentDir = Join-Path $herdrHome "packages\standalone\current"
    $unrelatedPathOne = Join-Path $env:SystemRoot "System32"
    $unrelatedPathTwo = Join-Path $root "unrelated-two"
    New-Item -ItemType Directory -Force -Path $unrelatedPathTwo | Out-Null
    $staleReleasePath = Join-Path $releasesDir "0.0.0-deleted-x86_64-pc-windows-msvc"
    $nestedReleasePath = Join-Path $releaseDir.FullName "nested"
    $similarReleasePath = "$releasesDir-old\old"
    $pathBeforeStable = "$installDir;$staleReleasePath;$($releaseDir.FullName);$currentDir;$unrelatedPathOne;$nestedReleasePath;$similarReleasePath;$installDir;$unrelatedPathTwo"
    $realUserEnvironmentKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
    try {
        $realUserEnvironmentKey.SetValue("Path", $pathBeforeStable, [Microsoft.Win32.RegistryValueKind]::ExpandString)
    } finally {
        $realUserEnvironmentKey.Dispose()
    }
    $env:Path = $pathBeforeStable

    $nextLocalArgs = $localArgs.Clone()
    $nextLocalArgs.LocalPackageIdentity = "0.0.1-fork.installer-test"
    $nextLocalArgs["Retain"] = 1
    & $installerPath @nextLocalArgs
    $nextReleaseDir = Get-ChildItem -LiteralPath (Join-Path $herdrHome "packages\standalone\releases") -Directory |
        Where-Object { $_.Name.StartsWith("0.0.1-") } |
        Select-Object -First 1
    if ($null -eq $nextReleaseDir) {
        throw "installer did not install the next local Windows package"
    }
    if (Test-Path -LiteralPath $releaseDir.FullName) {
        throw "installer did not prune the old concrete release"
    }
    $expectedPath = "$($nextReleaseDir.FullName);$unrelatedPathOne;$nestedReleasePath;$similarReleasePath;$unrelatedPathTwo"
    $realUserEnvironmentKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment")
    try {
        $actualPath = $realUserEnvironmentKey.GetValue("Path", $null, $registryOptions)
        if ($actualPath -cne $expectedPath -or $env:Path -cne $expectedPath) {
            throw "installer did not replace managed PATH entries while preserving unrelated entries"
        }
        if ($realUserEnvironmentKey.GetValueKind("Path") -ne [Microsoft.Win32.RegistryValueKind]::ExpandString) {
            throw "installer changed the real PATH registry value kind"
        }
    } finally {
        $realUserEnvironmentKey.Dispose()
    }
    $pathDirectory = Get-Item -LiteralPath ($env:Path.Split(";")[0]) -Force
    if (($pathDirectory.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        -not $pathDirectory.FullName.Equals($nextReleaseDir.FullName, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "installer PATH does not start with the active concrete release directory"
    }
    $resolvedHerdr = Get-Command herdr -CommandType Application -ErrorAction Stop
    if (-not $resolvedHerdr.Source.Equals(
        (Join-Path $nextReleaseDir.FullName "herdr.exe"),
        [System.StringComparison]::OrdinalIgnoreCase
    )) {
        throw "installed command does not resolve through the active concrete release"
    }
    & herdr --version *> $null
    if ($LASTEXITCODE -ne 0) {
        throw "installed command failed from the concrete release PATH entry"
    }
    foreach ($junction in @($installDir, $currentDir)) {
        $junctionItem = Get-Item -LiteralPath $junction -Force
        if (-not ($junctionItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            -not ([string]$junctionItem.Target).Equals($nextReleaseDir.FullName, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "installer did not preserve compatibility junction $junction"
        }
    }
    foreach ($relative in $required) {
        if (-not (Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf)) {
            throw "local installer did not activate required file $relative"
        }
    }

    $fakeBin = Join-Path $root "fake-existing"
    $fakeInvocationMarker = Join-Path $root "fake-existing-invoked"
    New-Item -ItemType Directory -Force -Path $fakeBin | Out-Null
    @"
@echo off
echo invoked>"$fakeInvocationMarker"
if "%1"=="channel" if "%2"=="show" (
  echo preview
  exit /b 0
)
exit /b 1
"@ | Out-File -LiteralPath (Join-Path $fakeBin "herdr.cmd") -Encoding ascii

    $preserveHome = Join-Path $root "preserve-home"
    $preserveBin = Join-Path $root "preserve-bin"
    $env:HERDR_HOME = $preserveHome
    $env:Path = "$fakeBin;$oldProcessPath"
    $preserveArgs = $localArgs.Clone()
    $preserveArgs.InstallDir = $preserveBin
    $preserveArgs.LocalPackageIdentity = "0.0.2-fork.installer-test"
    & $installerPath @preserveArgs
    $installedRelease = Get-ChildItem -LiteralPath (Join-Path $preserveHome "packages\standalone\releases") -Directory |
        Where-Object { $_.Name.StartsWith("0.0.2-fork.installer-test-") } |
        Select-Object -First 1
    if ($null -eq $installedRelease) { throw "local package installation failed with an unrelated Herdr command on PATH" }
    if (Test-Path -LiteralPath $fakeInvocationMarker) { throw "installer invoked an unrecognized Herdr command" }
    if ($listener.Pending()) { throw "installer attempted a network download" }

} finally {
    $env:HERDR_HOME = $oldHerdrHome
    $env:HERDR_INSTALLER_URL = $oldInstallerUrl
    $env:HERDR_CHANNEL = $oldChannel
    $env:Path = $oldProcessPath
    $listener.Stop()
    $realUserEnvironmentKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
    try {
        if ($realUserPathExisted) {
            $realUserEnvironmentKey.SetValue("Path", $realUserPath, $realUserPathKind)
        } else {
            $realUserEnvironmentKey.DeleteValue("Path", $false)
        }
    } finally {
        $realUserEnvironmentKey.Dispose()
    }
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
