# osu! Offset Suggester installer for Windows: installs, updates and uninstalls. Run it again any time.
#   irm https://github.com/zNyash/osu-offset-suggester/releases/latest/download/install.ps1 | iex
# With options, save it first:  powershell -ExecutionPolicy Bypass -File install.ps1 -Uninstall
# A copy is kept in the data folder as setup.ps1; the app runs it with -Update -WaitPid when a newer release is out.
# Works on Windows PowerShell 5.1 and PowerShell 7.
param(
    [switch]$Update,        # same as no option, with less output (what the app runs)
    [string]$Version = "",  # install that release instead of the newest
    [switch]$Uninstall,     # remove the app (history and settings are kept)
    [switch]$DeleteData,    # with -Uninstall: also delete history and settings
    [int]$WaitPid = 0       # wait for this process to exit, then start the new version in this window
)

$ErrorActionPreference = "Stop"
$Repo = "zNyash/osu-offset-suggester"
$App = "osu-offset-suggester"
$Target = "x86_64-pc-windows-msvc"

function Get-Paths {
    # OOS_PREFIX stands in for the user's AppData folder in tests.
    if ($env:OOS_PREFIX) {
        $local = Join-Path $env:OOS_PREFIX "Local"
        $roaming = Join-Path $env:OOS_PREFIX "Roaming"
    } else {
        $local = $env:LOCALAPPDATA
        $roaming = $env:APPDATA
    }
    $installDir = Join-Path $local "Programs\$App"
    $appData = Join-Path $roaming $App
    [pscustomobject]@{
        InstallDir  = $installDir
        Exe         = Join-Path $installDir "$App.exe"
        DataDir     = Join-Path $appData "data"
        ConfigDir   = Join-Path $appData "config"
        AppData     = $appData
        KeptScript  = Join-Path $appData "data\setup.ps1"
        VersionFile = Join-Path $appData "data\installed-version"
        Shortcut    = Join-Path $roaming "Microsoft\Windows\Start Menu\Programs\osu! Offset Suggester.lnk"
    }
}

function Test-ReleaseVersion([string]$text) {
    return $text -match '^\d+\.\d+\.\d+$'
}

# The newest stable release, from the redirect of releases/latest (no API, no rate limit).
function Get-LatestVersion {
    if ($env:OOS_LATEST) { return $env:OOS_LATEST }
    $request = [System.Net.HttpWebRequest]::Create("https://github.com/$Repo/releases/latest")
    $request.Method = "HEAD"
    $request.AllowAutoRedirect = $false
    $request.UserAgent = $App
    $request.Timeout = 10000
    $response = $request.GetResponse()
    try {
        $location = $response.Headers["Location"]
    } finally {
        $response.Close()
    }
    if ($location -match '/releases/tag/v([^/]+)$') { return $Matches[1] }
    return ""
}

# Downloads NAME from the release into $tmp. OOS_BASE_URL replaces GitHub in tests (file:// works too).
function Get-ReleaseFile([string]$name, [string]$version, [string]$tmp) {
    $base = if ($env:OOS_BASE_URL) { $env:OOS_BASE_URL } else { "https://github.com/$Repo/releases/download" }
    $client = New-Object System.Net.WebClient
    try {
        $client.DownloadFile("$base/v$version/$name", (Join-Path $tmp $name))
    } catch {
        throw "couldn't download $name"
    } finally {
        $client.Dispose()
    }
}

# Checks $tmp\NAME against SHA256SUMS.txt.
function Assert-Checksum([string]$name, [string]$tmp) {
    $expected = $null
    foreach ($line in Get-Content (Join-Path $tmp "SHA256SUMS.txt")) {
        $parts = $line -split '\s+', 2
        if ($parts.Count -eq 2 -and $parts[1].TrimStart('*') -eq $name) { $expected = $parts[0] }
    }
    if (-not $expected) { throw "$name is missing from SHA256SUMS.txt" }
    $actual = (Get-FileHash -Algorithm SHA256 (Join-Path $tmp $name)).Hash
    if ($actual -ne $expected) { throw "$name doesn't match its checksum; nothing was changed" }
}

function Write-Shortcut($paths) {
    New-Item -ItemType Directory -Force (Split-Path $paths.Shortcut) | Out-Null
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($paths.Shortcut)
    $link.TargetPath = $paths.Exe
    $link.WorkingDirectory = $paths.InstallDir
    $link.Description = "Suggest global and per-beatmap offsets for osu! stable"
    $link.Save()
}

# Replaces the exe. A running exe can't be overwritten but can be renamed, so the old one moves aside first.
function Install-Exe([string]$newExe, $paths) {
    New-Item -ItemType Directory -Force $paths.InstallDir | Out-Null
    $old = "$($paths.Exe).old"
    Remove-Item $old -Force -ErrorAction SilentlyContinue
    if (Test-Path $paths.Exe) { Move-Item $paths.Exe $old -Force }
    Move-Item $newExe $paths.Exe -Force
    Remove-Item $old -Force -ErrorAction SilentlyContinue
}

function Invoke-Install($paths) {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $version = $Version
    $pinned = [bool]$version
    if (-not $version) {
        $version = Get-LatestVersion
        if (-not $version) { throw "couldn't find the newest release (offline?)" }
    }
    if (-not (Test-ReleaseVersion $version)) { throw "not a release version: $version" }

    $installed = ""
    if (Test-Path $paths.VersionFile) { $installed = (Get-Content $paths.VersionFile -Raw).Trim() }
    if ($installed -eq $version -and (Test-Path $paths.Exe) -and -not $pinned) {
        Write-Host "Already on the newest version ($version)."
        return
    }

    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("$App-" + [guid]::NewGuid())
    New-Item -ItemType Directory $tmp | Out-Null
    try {
        $archive = "$App-v$version-$Target.zip"
        if (-not $Update) { Write-Host "Downloading $App $version..." }
        Get-ReleaseFile "SHA256SUMS.txt" $version $tmp
        Get-ReleaseFile $archive $version $tmp
        Get-ReleaseFile "install.ps1" $version $tmp
        Assert-Checksum $archive $tmp
        Assert-Checksum "install.ps1" $tmp
        Expand-Archive (Join-Path $tmp $archive) $tmp -Force
        $newExe = Join-Path $tmp "$App-v$version-$Target\$App.exe"
        if (-not (Test-Path $newExe)) { throw "$archive has no $App.exe" }

        if ($WaitPid -gt 0) {
            Wait-Process -Id $WaitPid -Timeout 30 -ErrorAction SilentlyContinue
        }
        Install-Exe $newExe $paths
        New-Item -ItemType Directory -Force $paths.DataDir | Out-Null
        Copy-Item (Join-Path $tmp "install.ps1") $paths.KeptScript -Force
        Set-Content -Path $paths.VersionFile -Value $version -Encoding ASCII
        Write-Shortcut $paths
    } finally {
        Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    if ($installed) {
        Write-Host "Updated $installed -> $version."
    } else {
        Write-Host "Installed $version to $($paths.Exe). Open it from the Start Menu: osu! Offset Suggester."
    }
}

function Invoke-Uninstall($paths) {
    foreach ($file in @($paths.Exe, $paths.Shortcut, $paths.KeptScript, $paths.VersionFile)) {
        Remove-Item $file -Force -ErrorAction SilentlyContinue
    }
    Remove-Item $paths.InstallDir -Recurse -Force -ErrorAction SilentlyContinue
    if ($DeleteData) {
        Remove-Item $paths.AppData -Recurse -Force -ErrorAction SilentlyContinue
        Write-Host "Removed $App and your history and settings."
    } else {
        Write-Host "Removed $App. Your history and settings are kept in $($paths.AppData)."
    }
}

function Start-App($paths) {
    # Started from the app's update: open it again in this window, without checking a second time.
    $env:OSU_OFFSET_SUGGESTER_NO_UPDATE = "1"
    & $paths.Exe
}

function Main {
    if ($DeleteData -and -not $Uninstall) { throw "-DeleteData only goes with -Uninstall" }
    $paths = Get-Paths
    if ($Uninstall) {
        Invoke-Uninstall $paths
        return
    }
    try {
        Invoke-Install $paths
    } catch {
        if ($WaitPid -le 0) { throw }
        Write-Host "Update failed, starting the current version. ($($_.Exception.Message))"
    }
    if ($WaitPid -gt 0 -and (Test-Path $paths.Exe)) { Start-App $paths }
}

Main
