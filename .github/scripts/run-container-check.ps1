<#
.SYNOPSIS
    Runs container-check.ps1 against a spacehound.exe in a clean Windows
    Server Core container. Used by ci.yml (sandbox-cli) and release.yml
    (verify-sandbox).

.DESCRIPTION
    Server Core, not Nano Server: spacehound links shell32.dll, which Nano
    Server does not have. The container has no Visual C++ Redistributable,
    unlike the runner itself, so a missing runtime DLL shows up here.
    The exe and the check script are mounted read-only at C:\sh.

.EXAMPLE
    ./.github/scripts/run-container-check.ps1 -Exe target/release/spacehound.exe -Image mcr.microsoft.com/windows/servercore:ltsc2022
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Image,
    [string]$Version
)

$ErrorActionPreference = 'Stop'

$temp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [IO.Path]::GetTempPath() }
$stage = Join-Path $temp 'spacehound-container-check'
Remove-Item -Recurse -Force -Path $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item -Path $Exe -Destination (Join-Path $stage 'spacehound.exe')
Copy-Item -Path (Join-Path $PSScriptRoot 'container-check.ps1') -Destination $stage

docker version --format 'Docker {{.Server.Version}} ({{.Server.Os}})'
if ($LASTEXITCODE -ne 0) { throw 'Docker is not available' }
docker pull --quiet $Image
if ($LASTEXITCODE -ne 0) { throw "Could not pull $Image" }

$check = @('-File', 'C:\sh\container-check.ps1', '-Exe', 'C:\sh\spacehound.exe')
if ($Version) { $check += @('-Version', $Version) }
docker run --rm --mount "type=bind,source=$stage,target=C:\sh,readonly" $Image `
    powershell -NoLogo -NoProfile -ExecutionPolicy Bypass @check
exit $LASTEXITCODE
