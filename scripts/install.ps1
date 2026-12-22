# Installs Notchvox for the current user, or removes it with -Uninstall. No administrator
# rights: everything goes under the user's own folders. `make install` builds the release
# first, then runs this. It is also in the published archive, next to the program, and
# installs that one; a copy stays in the installed folder, to remove Notchvox later.
#
# The other parameters are there for the tests: they move every place this script writes.
param(
    [switch]$Uninstall,
    [switch]$NoStart,
    [string]$Source,
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\Notchvox'),
    [string]$StartMenu = [Environment]::GetFolderPath('Programs'),
    [string]$RunKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
)

$ErrorActionPreference = 'Stop'
# In the archive everything is in one folder; in the repository, the program and its
# third-party licenses are where the build leaves them.
$packaged = Test-Path (Join-Path $PSScriptRoot 'notchvox.exe')
$from = if ($packaged) { $PSScriptRoot } else { Join-Path $PSScriptRoot '..' }
$built = if ($packaged) { $PSScriptRoot } else { Join-Path $from 'target' }
if (-not $Source) { $Source = Join-Path $built $(if ($packaged) { 'notchvox.exe' } else { 'release\notchvox.exe' }) }
$exe = Join-Path $Destination 'notchvox.exe'
$shortcut = Join-Path $StartMenu 'Notchvox.lnk'

# Windows locks a running program: the copy of it that runs from here must stop first.
function Stop-Installed {
    Get-Process -Name notchvox -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and ($_.Path -ieq $exe) } |
        ForEach-Object { Stop-Process -Id $_.Id -Force; $_.WaitForExit(5000) | Out-Null }
}

# What starts with Windows, as the switch in the settings wrote it. Empty when it is off.
function Get-Startup {
    $entry = Get-ItemProperty -Path $RunKey -Name 'Notchvox' -ErrorAction SilentlyContinue
    if ($entry) { $entry.Notchvox } else { '' }
}

if ($Uninstall) {
    Stop-Installed
    # Only our own entry: one that starts another copy of Notchvox is left alone.
    if ((Get-Startup).ToLower().Contains($exe.ToLower())) {
        Remove-ItemProperty -Path $RunKey -Name 'Notchvox'
        Write-Host 'Notchvox no longer starts with Windows.'
    }
    if (Test-Path $shortcut) { Remove-Item $shortcut -Force }
    if (Test-Path $Destination) { Remove-Item $Destination -Recurse -Force }
    Write-Host "Notchvox is removed from $Destination."
    Write-Host "Your settings and conversations are kept in $(Join-Path $env:APPDATA 'notchvox'): delete that folder to forget them."
    exit 0
}

if (-not (Test-Path $Source)) {
    Write-Host "Nothing to install: $Source is missing. Build it first with: cargo build --release"
    exit 1
}
$Source = (Resolve-Path $Source).Path
if ($Source -ieq $exe) {
    Write-Host "Notchvox is already installed in $Destination. To remove it, add -Uninstall."
    exit 0
}

Stop-Installed
New-Item -ItemType Directory -Force $Destination | Out-Null
Copy-Item $Source $exe -Force
# The licenses go with the program, as they ask. The third-party ones are written by
# scripts\licenses.ps1, which `make install` runs first.
$beside = @(
    (Join-Path $from 'LICENSE'),
    (Join-Path $from 'NOTICE.md'),
    (Join-Path $built 'THIRD-PARTY-LICENSES.txt'),
    $PSCommandPath
)
foreach ($file in $beside) {
    if (Test-Path $file) { Copy-Item $file $Destination -Force }
}

New-Item -ItemType Directory -Force $StartMenu | Out-Null
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut($shortcut)
$link.TargetPath = $exe
$link.WorkingDirectory = $Destination
$link.Description = 'Notchvox: dictate into any app or coding agent'
$link.Save()

# It started with Windows from somewhere else, a build folder for instance: from now on
# the installed one starts. Off stays off.
$startup = Get-Startup
if ($startup -and -not $startup.ToLower().Contains($exe.ToLower())) {
    Set-ItemProperty -Path $RunKey -Name 'Notchvox' -Value "`"$exe`""
    Write-Host 'Notchvox starts with Windows from its new place.'
}

Write-Host "Notchvox is installed in $Destination, and in the Start menu."
Write-Host "To remove it: powershell -ExecutionPolicy Bypass -File `"$(Join-Path $Destination 'install.ps1')`" -Uninstall"
if (-not $NoStart) {
    Start-Process -FilePath $exe -WorkingDirectory $Destination
    Write-Host 'It is running.'
}
