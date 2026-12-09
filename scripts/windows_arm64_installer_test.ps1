param(
    [Parameter(Mandatory = $true)]
    [string]$ArchivePath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$architecture = [System.Runtime.InteropServices.RuntimeInformation, mscorlib]::OSArchitecture.ToString()
Write-Host "OS architecture: $architecture"
Write-Host "Process architecture: $([System.Runtime.InteropServices.RuntimeInformation, mscorlib]::ProcessArchitecture)"
Write-Host "PowerShell: $($PSVersionTable.PSVersion) $($PSVersionTable.PSEdition)"
Write-Host "Windows: $([Environment]::OSVersion.VersionString)"
if ($architecture -ne "Arm64") {
    throw "This test requires Windows ARM64, found $architecture."
}

$root = Join-Path $env:RUNNER_TEMP ("herdr-windows-arm64-installer-test-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $root | Out-Null
$installer = (Resolve-Path (Join-Path $PSScriptRoot "..\distribution\install.ps1")).Path
$archive = (Resolve-Path -LiteralPath $ArchivePath).Path
$hash = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLowerInvariant()
$oldHerdrHome = $env:HERDR_HOME
$oldInstallDir = $env:HERDR_INSTALL_DIR
$oldChannel = $env:HERDR_CHANNEL
$registryOptions = [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames
$environmentKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
if ($null -eq $environmentKey) { throw "Unable to open the user environment registry key." }
$pathExisted = $environmentKey.GetValueNames() -contains "Path"
$oldPath = if ($pathExisted) { $environmentKey.GetValue("Path", $null, $registryOptions) } else { $null }
$oldPathKind = if ($pathExisted) { $environmentKey.GetValueKind("Path") } else { $null }
$environmentKey.Dispose()

try {
    $env:HERDR_HOME = Join-Path $root "home"
    $env:HERDR_INSTALL_DIR = Join-Path $root "bin"
    $env:HERDR_CHANNEL = "stable"
    $previousErrorActionPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $installerOutput = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $installer `
            -LocalPackagePath $archive `
            -LocalPackageFormat zip `
            -LocalPackageIdentity "0.0.0-fork.arm64-installer-test" `
            -LocalPackageSha256 $hash 2>&1
        $installerExitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousErrorActionPreference
    }
    $installerOutput | ForEach-Object { Write-Host $_ }
    if ($installerExitCode -ne 0) {
        throw "The installer failed on Windows ARM64 with exit code $installerExitCode."
    }

    $installedHerdr = Join-Path $env:HERDR_INSTALL_DIR "herdr.exe"
    if (-not (Test-Path -LiteralPath $installedHerdr -PathType Leaf)) {
        throw "The installer exited successfully without activating herdr.exe."
    }
    & $installedHerdr --version
    if ($LASTEXITCODE -ne 0) {
        throw "The installed x86_64 Herdr executable failed with exit code $LASTEXITCODE."
    }

    $releases = Join-Path $env:HERDR_HOME "packages\standalone\releases"
    if (@(Get-ChildItem -LiteralPath $releases -Force -Directory -Filter ".staging.*" -ErrorAction SilentlyContinue).Count -ne 0) {
        throw "The installer succeeded but left a staging directory behind."
    }

    Write-Host "Windows ARM64 installer test passed."
} finally {
    $env:HERDR_HOME = $oldHerdrHome
    $env:HERDR_INSTALL_DIR = $oldInstallDir
    $env:HERDR_CHANNEL = $oldChannel
    $environmentKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
    try {
        if ($pathExisted) {
            $environmentKey.SetValue("Path", $oldPath, $oldPathKind)
        } else {
            $environmentKey.DeleteValue("Path", $false)
        }
    } finally {
        $environmentKey.Dispose()
    }
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
