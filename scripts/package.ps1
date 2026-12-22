# Makes the archive to publish with a release: the program, the script that installs it and
# every license that must go with it. Run after `cargo build --release` and
# scripts\licenses.ps1: `make package` does all three.
param(
    [string]$Out = (Join-Path $PSScriptRoot '..\target')
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$files = @(
    (Join-Path $root 'target\release\notchvox.exe'),
    (Join-Path $root 'target\THIRD-PARTY-LICENSES.txt'),
    (Join-Path $root 'scripts\install.ps1'),
    (Join-Path $root 'LICENSE'),
    (Join-Path $root 'NOTICE.md'),
    (Join-Path $root 'CHANGELOG.md'),
    (Join-Path $root 'README.md'),
    (Join-Path $root 'README.fr.md')
)
foreach ($file in $files) {
    if (-not (Test-Path $file)) { Write-Host "Nothing packaged: $file is missing."; exit 1 }
}

$name = "notchvox-$version-windows-x64"
$stage = Join-Path $Out $name
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item $files $stage
$zip = Join-Path $Out "$name.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path $stage -DestinationPath $zip
Remove-Item $stage -Recurse -Force

$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
Write-Host "$zip"
Write-Host "sha256 $hash"
