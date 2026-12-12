<#
.SYNOPSIS
    Installs the desktop app's .msi silently, starts the app, and uninstalls
    it again. Used by release.yml (verify-sandbox) on a runner VM.

.DESCRIPTION
    Needs administrator rights (GitHub's runners have them). Fails when:
    msiexec does not return 0 or 3010; spacehound-desktop.exe is not
    installed; the app is no longer running 5 seconds after starting with
    --demo; or the install folder is still there after uninstalling.
    msiexec writes install.log and uninstall.log into -LogDir.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Msi,
    [Parameter(Mandatory = $true)][string]$LogDir
)

$ErrorActionPreference = 'Stop'
$Msi = (Resolve-Path -LiteralPath $Msi).Path
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null

function Invoke-Msiexec([string[]]$Arguments, [string]$What) {
    $process = Start-Process -FilePath msiexec.exe -ArgumentList $Arguments -PassThru
    $null = $process.Handle   # keeps the exit code readable after it ends
    if (-not $process.WaitForExit(15 * 60 * 1000)) {
        $process.Kill()
        throw "$What did not finish within 15 minutes"
    }
    # 0: done. 3010: done, a restart is needed to finish.
    if ($process.ExitCode -notin 0, 3010) { throw "$What failed with msiexec exit code $($process.ExitCode)" }
    Write-Output "$What finished (msiexec exit code $($process.ExitCode))"
}

# Where Windows says the app is installed, or the Tauri default
# (C:\Program Files\<productName>, productName in crates/desktop/tauri.conf.json).
function Find-InstallDir {
    $keys = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
    $entry = Get-ItemProperty -Path $keys -ErrorAction SilentlyContinue |
        Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'spacehound' } | Select-Object -First 1
    if ($entry -and $entry.PSObject.Properties['InstallLocation'] -and $entry.InstallLocation) {
        return $entry.InstallLocation.TrimEnd('\')
    }
    $default = Join-Path $env:ProgramFiles 'spacehound'
    if (Test-Path (Join-Path $default 'spacehound-desktop.exe')) { return $default }
    $found = Get-ChildItem -Path $env:ProgramFiles, ${env:ProgramFiles(x86)} -Filter spacehound-desktop.exe -Recurse -Depth 2 -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($found) { return $found.DirectoryName }
    return $default
}

Write-Output "Installing $Msi"
Invoke-Msiexec @('/i', "`"$Msi`"", '/qn', '/norestart', '/l*v', "`"$(Join-Path $LogDir 'install.log')`"") 'Install'

$dir = Find-InstallDir
$exe = Join-Path $dir 'spacehound-desktop.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "spacehound-desktop.exe is not in $dir after installing" }
Write-Output "Installed: $exe"

$app = Start-Process -FilePath $exe -ArgumentList '--demo' -PassThru
$null = $app.Handle
Start-Sleep -Seconds 5
if ($app.HasExited) {
    $code = $app.ExitCode
    $hint = if ($code -eq -1073741515) { ' (0xC0000135 STATUS_DLL_NOT_FOUND: a DLL is missing)' } else { '' }
    throw "spacehound-desktop.exe --demo stopped within 5 seconds, exit code $code$hint"
}
Write-Output 'spacehound-desktop.exe --demo is still running after 5 seconds'
taskkill.exe /PID $app.Id /T /F | Out-Null
$app.WaitForExit(30000) | Out-Null
# WebView2's helper processes end on their own once the app is gone.
Start-Sleep -Seconds 3

Invoke-Msiexec @('/x', "`"$Msi`"", '/qn', '/norestart', '/l*v', "`"$(Join-Path $LogDir 'uninstall.log')`"") 'Uninstall'
if (Test-Path -LiteralPath $exe) { throw "$exe is still there after uninstalling" }
if (Test-Path -LiteralPath $dir) {
    Get-ChildItem -LiteralPath $dir -Recurse -Force | Select-Object -ExpandProperty FullName
    throw "The install folder $dir is still there after uninstalling"
}
Write-Output "Uninstalled: $dir is gone"
