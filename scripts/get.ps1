# Installs the latest published Notchvox for the current user, without the source code:
#
#   irm https://github.com/dev-toolings-private/notchvox/releases/latest/download/get.ps1 | iex
#
# It downloads the archive of the release, checks its SHA-256 against the one GitHub
# publishes, then runs the install.ps1 that is inside. Run again, it updates.
#
# As a file, it also takes an archive already on this PC (-Archive), and hands every other
# parameter to install.ps1.
#
# Everything is in a function: piped into `iex`, this runs in the user's own session, which
# must keep its settings, and must not be closed by an `exit`.
function Install-Notchvox {
    [CmdletBinding(PositionalBinding = $false)]
    param(
        [string]$Archive,
        [Parameter(ValueFromRemainingArguments)][string[]]$InstallArgs
    )

    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'    # PowerShell 5.1 downloads far slower with its bar
    $repository = 'dev-toolings-private/notchvox'
    $work = Join-Path ([IO.Path]::GetTempPath()) "notchvox-$([guid]::NewGuid())"
    New-Item -ItemType Directory $work | Out-Null
    try {
        if (-not $Archive) {
            $release = Invoke-RestMethod "https://api.github.com/repos/$repository/releases/latest"
            $asset = @($release.assets | Where-Object { $_.name -like 'notchvox-*-windows-x64.zip' })[0]
            if (-not $asset) { throw "Release $($release.tag_name) has no archive for Windows." }
            if ($asset.digest -notmatch '^sha256:[0-9a-f]{64}$') { throw "GitHub gives no SHA-256 for $($asset.name): nothing installed." }
            Write-Host "Downloading Notchvox $($release.tag_name)..."
            $Archive = Join-Path $work $asset.name
            Invoke-WebRequest $asset.browser_download_url -OutFile $Archive -UseBasicParsing
            $hash = (Get-FileHash $Archive -Algorithm SHA256).Hash.ToLower()
            if ("sha256:$hash" -ne $asset.digest) { throw "$($asset.name) is not the published file (sha256 $hash): nothing installed." }
        }

        Expand-Archive $Archive (Join-Path $work 'files')
        $install = @(Get-ChildItem (Join-Path $work 'files') -Recurse -Filter install.ps1)[0]
        if (-not $install) { throw 'This archive has no install.ps1: it is older than this script.' }
        # Windows refuses script files by default: this allows that one, this once.
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $install.FullName @InstallArgs
        if ($LASTEXITCODE -ne 0) { throw "install.ps1 failed (code $LASTEXITCODE)." }
    }
    finally { Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue }
}

Install-Notchvox @args
