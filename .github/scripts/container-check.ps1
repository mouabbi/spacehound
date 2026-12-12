<#
.SYNOPSIS
    Checks spacehound.exe inside a clean Windows Server Core container.

.DESCRIPTION
    Runs inside mcr.microsoft.com/windows/servercore (Windows PowerShell 5.1),
    started by run-container-check.ps1. The container has no Visual C++
    Redistributable, so this shows the terminal app starts on a bare Windows:

    1. spacehound.exe imports no C runtime DLL (it is built with +crt-static),
       and starting it never fails with STATUS_DLL_NOT_FOUND.
    2. --version, --help, --demo --plain, --demo --json, --demo --drives work.
    3. A real scan (--dry-run --plain and --json on C:) changes nothing: a
       throwaway tree with a junction and a name ending in a space is listed
       and hashed before and after, and must be identical.

    Prints PASS / WARN / FAIL per check and exits 1 when anything failed.

.PARAMETER Exe
    The spacehound.exe to check.

.PARAMETER Version
    When given, --version must print exactly this version.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [string]$Version
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$DllNotFound = -1073741515   # 0xC0000135 STATUS_DLL_NOT_FOUND
$LoaderErrors = @{
    -1073741515 = 'STATUS_DLL_NOT_FOUND (0xC0000135): a DLL is missing'
    -1073741511 = 'STATUS_ENTRYPOINT_NOT_FOUND (0xC0000139): a DLL is too old'
    -1073741502 = 'STATUS_DLL_INIT_FAILED (0xC0000142)'
    -1073741701 = 'STATUS_INVALID_IMAGE_FORMAT (0xC000007B)'
}

$results = New-Object System.Collections.Generic.List[object]

function Add-Result([string]$Name, [string]$Status, [string]$Detail = '') {
    $results.Add([pscustomobject]@{ Status = $Status; Check = $Name; Detail = $Detail })
    Write-Output ("[{0}] {1}{2}" -f $Status, $Name, $(if ($Detail) { " - $Detail" } else { '' }))
    if ($Status -eq 'WARN') { Write-Output "::warning::container check: $Name - $Detail" }
    if ($Status -eq 'FAIL') { Write-Output "::error::container check: $Name - $Detail" }
}

function Test-Check([string]$Name, [scriptblock]$Body) {
    try {
        $detail = & $Body
        Add-Result $Name 'PASS' ([string]$detail)
    } catch {
        Add-Result $Name 'FAIL' $_.Exception.Message
    }
}

# Runs spacehound with stdin closed and output captured, so it can never
# wait for a key, and gives up after a timeout.
function Invoke-Spacehound([string[]]$Arguments, [int]$TimeoutSeconds = 120) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.Arguments = $Arguments -join ' '
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [Text.Encoding]::UTF8
    $process = [Diagnostics.Process]::Start($psi)
    $process.StandardInput.Close()
    $out = $process.StandardOutput.ReadToEndAsync()
    $err = $process.StandardError.ReadToEndAsync()
    if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
        try { $process.Kill() } catch { }
        throw "spacehound $($psi.Arguments) did not finish within $TimeoutSeconds s"
    }
    $process.WaitForExit()
    $code = $process.ExitCode
    if ($LoaderErrors.ContainsKey($code)) {
        throw "spacehound $($psi.Arguments) could not start: $($LoaderErrors[$code])"
    }
    [pscustomobject]@{ Code = $code; Out = $out.Result; Err = $err.Result }
}

function Assert-Ok($Run, [string]$What) {
    if ($Run.Code -ne 0) { throw "$What exited with $($Run.Code): $($Run.Err.Trim())" }
    if (-not $Run.Out.Trim()) { throw "$What printed nothing" }
}

# The DLLs a PE file imports, read from its import table.
function Get-PeImports([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    if ([BitConverter]::ToUInt32($bytes, $pe) -ne 0x4550) { throw "$Path is not a PE file" }
    $coff = $pe + 4
    $sections = [BitConverter]::ToUInt16($bytes, $coff + 2)
    $optionalSize = [BitConverter]::ToUInt16($bytes, $coff + 16)
    $optional = $coff + 20
    $magic = [BitConverter]::ToUInt16($bytes, $optional)
    $directories = if ($magic -eq 0x20B) { $optional + 112 } else { $optional + 96 }
    $importRva = [BitConverter]::ToUInt32($bytes, $directories + 8)
    $table = $optional + $optionalSize
    $toOffset = {
        param($rva)
        for ($i = 0; $i -lt $sections; $i++) {
            $s = $table + 40 * $i
            $va = [BitConverter]::ToUInt32($bytes, $s + 12)
            $size = [Math]::Max([BitConverter]::ToUInt32($bytes, $s + 8), [BitConverter]::ToUInt32($bytes, $s + 16))
            if ($rva -ge $va -and $rva -lt $va + $size) { return $rva - $va + [BitConverter]::ToUInt32($bytes, $s + 20) }
        }
        throw "RVA $rva is in no section"
    }
    $names = @()
    if ($importRva -eq 0) { return $names }
    $entry = & $toOffset $importRva
    while ($true) {
        $nameRva = [BitConverter]::ToUInt32($bytes, $entry + 12)
        if ($nameRva -eq 0) { break }
        $start = & $toOffset $nameRva
        $end = $start
        while ($bytes[$end] -ne 0) { $end++ }
        $names += [Text.Encoding]::ASCII.GetString($bytes, $start, $end - $start)
        $entry += 20
    }
    $names
}

# A sorted listing of everything under the roots: each folder, the size, write
# time and SHA-256 of each file, and the target of each junction, which is not
# entered. Folder times are left out: NTFS updates them lazily after files are
# made, and an added or removed entry shows in the listing anyway.
# Uses \\?\ paths so a name ending in a space is read as it is.
function Get-Snapshot([string[]]$Roots) {
    $lines = New-Object System.Collections.Generic.List[string]
    $sha = [Security.Cryptography.SHA256]::Create()
    $walk = {
        param([IO.DirectoryInfo]$Dir)
        foreach ($item in $Dir.EnumerateFileSystemInfos()) {
            $name = $item.FullName
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                $plain = $name -replace '^\\\\\?\\', ''
                $target = (Get-Item -LiteralPath $plain -Force).Target -join ';'
                $lines.Add("link|$name|$target")
            } elseif ($item -is [IO.DirectoryInfo]) {
                $lines.Add("dir|$name")
                & $walk $item
            } else {
                $stream = [IO.File]::OpenRead($name)
                try { $hash = [BitConverter]::ToString($sha.ComputeHash($stream)) -replace '-', '' } finally { $stream.Dispose() }
                $lines.Add("file|$name|$($item.Length)|$($item.LastWriteTimeUtc.Ticks)|$hash")
            }
        }
    }
    foreach ($root in $Roots) {
        $dir = New-Object IO.DirectoryInfo("\\?\$root")
        $lines.Add("root|$root|$($dir.Exists)")
        if ($dir.Exists) { & $walk $dir }
    }
    @($lines | Sort-Object)
}

Write-Output "spacehound container check"
Write-Output ("Windows {0}, PowerShell {1}, user {2}" -f [Environment]::OSVersion.Version, $PSVersionTable.PSVersion, $env:USERNAME)
Write-Output "Checking $Exe"

# --- 1. no C runtime DLL needed -------------------------------------------------

$runtime = @('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll') | Where-Object { Test-Path (Join-Path $env:WINDIR "System32\$_") }
if ($runtime) {
    Add-Result 'Container has no Visual C++ runtime' 'WARN' "found $($runtime -join ', ') in System32: the start-up check proves less, the import check still holds"
} else {
    Add-Result 'Container has no Visual C++ runtime' 'PASS' 'vcruntime140.dll, vcruntime140_1.dll and msvcp140.dll are absent from System32'
}

Test-Check 'Imports no C runtime DLL' {
    $imports = @(Get-PeImports $Exe)
    $crt = @($imports | Where-Object { $_ -match '^(vcruntime|msvcp|ucrtbase|api-ms-win-crt-)' })
    if ($crt.Count -gt 0) { throw "imports $($crt -join ', '): build with -C target-feature=+crt-static" }
    "imports $($imports -join ', ')"
}

Test-Check 'Starts (no STATUS_DLL_NOT_FOUND)' {
    $run = Invoke-Spacehound @('--version')
    if ($run.Code -eq $DllNotFound) { throw 'a DLL is missing' }
    "exit code $($run.Code)"
}

# --- 2. the options -------------------------------------------------------------------

Test-Check '--version' {
    $run = Invoke-Spacehound @('--version')
    Assert-Ok $run '--version'
    $line = $run.Out.Trim()
    if ($line -notmatch '^spacehound \d+\.\d+\.\d+') { throw "unexpected output: $line" }
    if ($Version -and $line -ne "spacehound $Version") { throw "expected 'spacehound $Version', got '$line'" }
    $line
}

Test-Check '--help' {
    $run = Invoke-Spacehound @('--help')
    Assert-Ok $run '--help'
    foreach ($flag in '--demo', '--plain', '--json', '--drives', '--dry-run') {
        if (-not $run.Out.Contains($flag)) { throw "the help does not mention $flag" }
    }
}

Test-Check 'An unknown option exits with 2' {
    $run = Invoke-Spacehound @('--no-such-option')
    if ($run.Code -ne 2) { throw "exit code $($run.Code)" }
}

Test-Check '--demo --plain' {
    $run = Invoke-Spacehound @('--demo', '--plain')
    Assert-Ok $run '--demo --plain'
    "$(($run.Out -split "`n").Count) lines"
}

Test-Check '--demo --json is valid JSON' {
    $run = Invoke-Spacehound @('--demo', '--json')
    Assert-Ok $run '--demo --json'
    $value = $run.Out | ConvertFrom-Json
    if (-not $value.drive -or @($value.categories).Count -lt 1) { throw 'no drive or no categories in the JSON' }
    "$(@($value.categories).Count) categories, drive $($value.drive.name)"
}

Test-Check '--demo --drives' {
    $run = Invoke-Spacehound @('--demo', '--drives')
    Assert-Ok $run '--demo --drives'
}

Test-Check '--demo --drives --json is valid JSON' {
    $run = Invoke-Spacehound @('--demo', '--drives', '--json')
    Assert-Ok $run '--demo --drives --json'
    $value = $run.Out | ConvertFrom-Json
    if (@($value.drives).Count -lt 1) { throw 'no drives in the JSON' }
    "$(@($value.drives).Count) drives"
}

# --- 3. a real scan changes nothing ---------------------------------------------------
# --plain and --json always scan a whole drive (crates/cli/src/plain.rs), so the
# tree goes where the system drive's scan looks: Downloads (Documents), %TEMP%
# (Caches, the category that is deleted for good) and a top-level folder that
# a junction in Downloads points to.

$downloads = Join-Path $env:USERPROFILE 'Downloads\spacehound-check'
$cache = Join-Path $env:TEMP 'spacehound-check-cache'
$outside = 'C:\spacehound-check-target'
$junction = Join-Path $downloads 'link-to-outside'
$spaced = Join-Path $downloads 'name ends in a space '
$roots = @($downloads, $cache, $outside)

$treeReady = $false
Test-Check 'Build the throwaway tree' {
    foreach ($dir in $roots + @((Join-Path $downloads 'node_modules\left-pad'), (Join-Path $outside 'inner'))) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    $random = New-Object byte[] (4MB)
    (New-Object Random 42).NextBytes($random)
    [IO.File]::WriteAllBytes((Join-Path $downloads 'big.bin'), $random)
    [IO.File]::WriteAllBytes((Join-Path $outside 'inner\precious.bin'), $random)
    [IO.File]::WriteAllBytes((Join-Path $cache 'cache-entry.tmp'), $random)
    Set-Content -LiteralPath (Join-Path $downloads 'notes.txt') -Value 'keep me'
    Set-Content -LiteralPath (Join-Path $downloads 'tool-setup.exe') -Value 'not a real installer'
    Set-Content -LiteralPath (Join-Path $downloads 'node_modules\left-pad\index.js') -Value 'module.exports = 1;'
    Set-Content -LiteralPath (Join-Path $outside 'precious.txt') -Value 'reached only through the junction'
    Set-Content -LiteralPath (Join-Path $cache 'log.txt') -Value 'cache log'

    $made = cmd /c mklink /J "$junction" "$outside" 2>&1
    if ($LASTEXITCODE -ne 0) { throw "mklink /J failed: $made" }
    if (-not ((Get-Item -LiteralPath $junction -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'the junction is not a reparse point' }

    # Only a \\?\ path keeps the trailing space; a plain path would drop it.
    [IO.File]::WriteAllText("\\?\$spaced", 'the name ends in a space')
    $found = @((New-Object IO.DirectoryInfo("\\?\$downloads")).EnumerateFiles() | Where-Object { $_.Name.EndsWith(' ') })
    if ($found.Count -ne 1) { throw 'could not make a file whose name ends in a space' }
    $script:treeReady = $true
    "junction $junction -> $outside, file '$(Split-Path -Leaf $spaced)'"
}

if ($treeReady) {
    $before = Get-Snapshot $roots
    Write-Output "Snapshot before the scans: $($before.Count) entries"

    Test-Check '--dry-run --plain --drive C' {
        $run = Invoke-Spacehound @('--dry-run', '--plain', '--drive', 'C') 900
        Assert-Ok $run '--dry-run --plain --drive C'
        Write-Output $run.Out | Out-Host
    }

    Test-Check '--dry-run --json --drive C is valid JSON' {
        $run = Invoke-Spacehound @('--dry-run', '--json', '--drive', 'C') 900
        Assert-Ok $run '--dry-run --json --drive C'
        $value = $run.Out | ConvertFrom-Json
        if (@($value.categories).Count -lt 1) { throw 'no categories in the JSON' }
        $paths = @($value.categories | ForEach-Object { $_.largest } | ForEach-Object { $_.path })
        $through = @($paths | Where-Object { $_ -and $_.StartsWith($junction + '\', [StringComparison]::OrdinalIgnoreCase) })
        if ($through.Count -gt 0) { throw "listed items through the junction: $($through -join ', ')" }
        "measured $($value.measured) bytes of $($value.used) used"
    }

    Test-Check 'Nothing was modified' {
        $after = Get-Snapshot $roots
        $diff = @(Compare-Object -ReferenceObject $before -DifferenceObject $after)
        if ($diff.Count -gt 0) {
            $diff | ForEach-Object { Write-Output ("  {0} {1}" -f $_.SideIndicator, $_.InputObject) } | Out-Host
            throw "$($diff.Count) entries differ between before and after"
        }
        if (-not ((Get-Item -LiteralPath $junction -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'the junction is gone' }
        "$($after.Count) entries identical, junction and trailing-space file intact"
    }
}

# --- summary ------------------------------------------------------------------------------

$failed = @($results | Where-Object { $_.Status -eq 'FAIL' }).Count
$results | Format-Table -AutoSize -Wrap | Out-String -Width 200 | Write-Output
if ($failed -gt 0) {
    Write-Output "FAIL: $failed of $($results.Count) checks failed"
    exit 1
}
Write-Output "PASS: all $($results.Count) checks passed"
exit 0
