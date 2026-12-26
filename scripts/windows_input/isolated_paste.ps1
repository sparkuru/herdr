#Requires -Version 5.1
# Run in a fresh x64 Windows PowerShell process with -NoProfile -NonInteractive.
param([Parameter(Mandatory=$true)][string]$ExePath, [switch]$Bundled)
$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitProcess) { throw 'Requires x64 Windows PowerShell' }
$backend = 'system'
if ($Bundled) {
    if ($ExePath -notmatch '^[a-zA-Z]:\\' -or $ExePath.Substring(2).Contains(':') -or
        $env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -or $env:PROCESSOR_ARCHITEW6432) {
        throw 'Bundled requires native AMD64 and an absolute local candidate path'
    }
    $backend = 'bundled'
}
$candidate = Get-Item -LiteralPath $ExePath
if ($candidate.PSIsContainer -or $candidate.Extension -ne '.exe' -or
    $candidate.FullName -notmatch '^[a-zA-Z]:\\') { throw 'Expected a local candidate exe' }

$session = 'paste' + [Guid]::NewGuid().ToString('N')
$root = Join-Path ([IO.Path]::GetTempPath()) $session
$acl = New-Object System.Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true, $false)
$acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
    [Security.Principal.WindowsIdentity]::GetCurrent().User, 'FullControl',
    'ContainerInherit,ObjectInherit', 'None', 'Allow'))
$oldTemp = $env:TEMP
$oldTmp = $env:TMP
$result = 1
if (Test-Path -LiteralPath $root) { throw 'Scratch path collision' }
$null = [IO.Directory]::CreateDirectory($root, $acl)
try {
    $env:TEMP = $env:TMP = $root
    # One canonical nonce even when a child sees an 8.3 path or different casing.
    [IO.File]::WriteAllText((Join-Path $root 'session.id'), $session, [Text.Encoding]::ASCII)
    $helper = Join-Path $root 'receiver.exe'
    # Use the inbox .NET Framework compiler. Keep its intermediate files private.
    $provider = New-Object Microsoft.CSharp.CSharpCodeProvider
    try {
        $options = New-Object System.CodeDom.Compiler.CompilerParameters
        $options.GenerateExecutable = $true
        $options.CompilerOptions = '/platform:x64'
        $options.OutputAssembly = $helper
        $null = $options.ReferencedAssemblies.Add('System.dll')
        $null = $options.ReferencedAssemblies.Add('System.Core.dll')
        $compiled = $provider.CompileAssemblyFromFile($options, [string[]]@(
            (Join-Path $PSScriptRoot 'isolated_paste.cs')))
        if ($compiled.Errors.HasErrors) {
            foreach ($item in $compiled.Errors) { Write-Output "compiler $($item.ErrorNumber) line $($item.Line)" }
            throw 'Probe compilation failed'
        }
    } finally { $provider.Dispose() }
    $digest = (Get-FileHash -LiteralPath $candidate.FullName -Algorithm SHA256).Hash
    Write-Output "host=$env:COMPUTERNAME session=$session candidate_sha256=$digest"
    & $helper drive $candidate.FullName $session $backend
    $result = $LASTEXITCODE
    Write-Output "driver_exit=$result"
} finally {
    $env:TEMP = $oldTemp
    $env:TMP = $oldTmp
    for ($attempt = 0; $attempt -lt 20; $attempt++) {
        try { [IO.Directory]::Delete($root, $true); break }
        catch [IO.IOException] { Start-Sleep -Milliseconds 100 }
    }
    if (Test-Path -LiteralPath $root) { throw "Cleanup incomplete for $session" }
}
exit $result
