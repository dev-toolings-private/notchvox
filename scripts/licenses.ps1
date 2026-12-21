# Writes the licenses of every crate that ends up in notchvox.exe into one text file, to
# go with the program wherever it is given away: MIT, Apache-2.0 and BSD all ask for
# their text and their copyright lines to follow the binary.
#
# Only what is linked into the Windows program: no build tool, no test helper. A text
# shared by many crates (Apache-2.0 mostly) is written once, with the crates that use it.
param(
    [string]$Out = (Join-Path $PSScriptRoot '..\target\THIRD-PARTY-LICENSES.txt')
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

Push-Location $root
try { $tree = & cargo tree -e normal --target x86_64-pc-windows-msvc --prefix none --format '{p}|{l}|{r}' }
finally { Pop-Location }
if ($LASTEXITCODE -ne 0) { Write-Host 'cargo tree failed: no license file written.'; exit 1 }

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$registries = @(Get-ChildItem (Join-Path $cargoHome 'registry\src') -Directory -ErrorAction SilentlyContinue)
$isLicense = '^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICEN[CS]E)'
$sha = [Security.Cryptography.SHA256]::Create()

$crates = @()
$texts = @{}      # hash of a text -> the text, and who uses it
foreach ($line in ($tree | ForEach-Object { $_ -replace ' \(\*\)$', '' } | Sort-Object -Unique)) {
    if ($line -notmatch '^(\S+) v(\S+)(?: \((.*)\))?\|(.*)\|(.*)$') { continue }
    $name, $version, $where, $license, $repository = $Matches[1], $Matches[2], $Matches[3], $Matches[4], $Matches[5]
    if ($name -eq 'notchvox') { continue }

    # A crate of this repository says where it is; the others are in cargo's registry.
    $folder = $null
    if ($where -and (Test-Path $where -PathType Container)) { $folder = $where }
    else {
        foreach ($registry in $registries) {
            $try = Join-Path $registry.FullName "$name-$version"
            if (Test-Path $try) { $folder = $try; break }
        }
    }
    $files = @()
    if ($folder) { $files = @(Get-ChildItem $folder -File | Where-Object { $_.Name -match $isLicense } | Sort-Object Name) }
    foreach ($file in $files) {
        $text = [IO.File]::ReadAllText($file.FullName).Replace("`r`n", "`n").Trim()
        if (-not $text) { continue }
        # The same words, whatever the line breaks and the spaces.
        $same = [Text.Encoding]::UTF8.GetBytes(($text -replace '\s+', ' ').ToLowerInvariant())
        $hash = [BitConverter]::ToString($sha.ComputeHash($same))
        if (-not $texts.ContainsKey($hash)) { $texts[$hash] = @{ Text = $text; Users = New-Object Collections.Generic.List[string] } }
        $texts[$hash].Users.Add("$name $version ($($file.Name))")
    }
    $crates += [pscustomobject]@{ Name = $name; Version = $version; License = $license; Repository = $repository; Files = $files.Count }
}
if ($crates.Count -eq 0) { Write-Host 'No crate found: no license file written.'; exit 1 }

$rule = '=' * 88
$text = New-Object Text.StringBuilder
[void]$text.AppendLine('THIRD-PARTY LICENSES')
[void]$text.AppendLine('')
[void]$text.AppendLine("Notchvox is built from the $($crates.Count) open-source Rust crates listed here, each under its own")
[void]$text.AppendLine('license. Their license texts follow the list. Notchvox itself is under the MIT license:')
[void]$text.AppendLine('see LICENSE, and NOTICE.md for the code it carries and the names it mentions.')
[void]$text.AppendLine('')
[void]$text.AppendLine('A few crates are published without a license file. Their license is named in the list;')
[void]$text.AppendLine('its text is the standard one, which other crates carry below.')
[void]$text.AppendLine('')
[void]$text.AppendLine($rule)
[void]$text.AppendLine('THE CRATES')
[void]$text.AppendLine($rule)
[void]$text.AppendLine('')
foreach ($crate in $crates) {
    $note = if ($crate.Files -eq 0) { '   [no license file in the package: see its repository]' } else { '' }
    [void]$text.AppendLine("$($crate.Name) $($crate.Version)   $($crate.License)   $($crate.Repository)$note")
}
# The texts most crates share come first.
foreach ($entry in ($texts.Values | Sort-Object { -$_.Users.Count }, { $_.Users[0] })) {
    [void]$text.AppendLine('')
    [void]$text.AppendLine($rule)
    [void]$text.AppendLine("Used by $($entry.Users.Count): " + ($entry.Users -join ', '))
    [void]$text.AppendLine($rule)
    [void]$text.AppendLine('')
    [void]$text.AppendLine($entry.Text)
}

New-Item -ItemType Directory -Force (Split-Path $Out) | Out-Null
[IO.File]::WriteAllText($Out, $text.ToString().Replace("`r`n", "`n"), (New-Object Text.UTF8Encoding $false))
$without = @($crates | Where-Object { $_.Files -eq 0 }).Count
Write-Host "$($crates.Count) crates, $($texts.Count) distinct license texts, $without without a license file: $Out"
