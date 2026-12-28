# Smoke tests for packaging/install.ps1 against a fake release folder on disk (no network). Runs in CI on Windows.
#   powershell -ExecutionPolicy Bypass -File packaging/tests/install_ps1.ps1
$ErrorActionPreference = "Stop"
$script = Join-Path $PSScriptRoot "..\install.ps1" | Resolve-Path
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("oos-test-" + [guid]::NewGuid())
$app = "osu-offset-suggester"
$target = "x86_64-pc-windows-msvc"
$failures = 0

# A fake release whose "exe" is a text file holding its version.
function New-Release([string]$version, [switch]$Broken) {
    $dir = Join-Path $work "releases\v$version"
    $name = "$app-v$version-$target"
    New-Item -ItemType Directory -Force (Join-Path $dir $name) | Out-Null
    Set-Content (Join-Path $dir "$name\$app.exe") $version -Encoding ASCII
    Compress-Archive (Join-Path $dir $name) (Join-Path $dir "$name.zip")
    Remove-Item (Join-Path $dir $name) -Recurse
    Copy-Item $script (Join-Path $dir "install.ps1")
    $sums = foreach ($file in @("$name.zip", "install.ps1")) {
        "$((Get-FileHash -Algorithm SHA256 (Join-Path $dir $file)).Hash.ToLower())  $file"
    }
    Set-Content (Join-Path $dir "SHA256SUMS.txt") $sums -Encoding ASCII
    if ($Broken) { Add-Content (Join-Path $dir "$name.zip") "corrupted" }
}

function Invoke-Installer([string]$latest, [string[]]$arguments) {
    $env:OOS_PREFIX = Join-Path $work "home"
    $env:OOS_LATEST = $latest
    $env:OOS_BASE_URL = ([System.Uri](Join-Path $work "releases")).AbsoluteUri
    & powershell -NoProfile -ExecutionPolicy Bypass -File $script @arguments | Out-Host
    return $LASTEXITCODE
}

function Check([string]$name, [bool]$passed) {
    if ($passed) { Write-Host "ok   $name" } else { Write-Host "FAIL $name"; $script:failures++ }
}

$exe = Join-Path $work "home\Local\Programs\$app\$app.exe"
$data = Join-Path $work "home\Roaming\$app\data"
function Installed { (Get-Content $exe -Raw).Trim() }

try {
    New-Release "1.0.0"
    New-Release "1.1.0"
    New-Release "1.2.0" -Broken

    Invoke-Installer "1.0.0" @() | Out-Null
    Check "installs_exe" ((Installed) -eq "1.0.0")
    Check "keeps_setup_script" (Test-Path (Join-Path $data "setup.ps1"))
    Check "writes_shortcut" (Test-Path (Join-Path $work "home\Roaming\Microsoft\Windows\Start Menu\Programs\osu! Offset Suggester.lnk"))

    Invoke-Installer "1.1.0" @("-Update") | Out-Null
    Check "update_replaces_exe" ((Installed) -eq "1.1.0")

    $code = Invoke-Installer "1.2.0" @("-Update")
    Check "bad_checksum_fails" ($code -ne 0)
    Check "bad_checksum_changes_nothing" ((Installed) -eq "1.1.0")

    Set-Content (Join-Path $data "history.json") "[]"
    Invoke-Installer "1.1.0" @("-Uninstall") | Out-Null
    Check "uninstall_removes_app" (-not (Test-Path $exe))
    Check "uninstall_keeps_data" (Test-Path (Join-Path $data "history.json"))
} finally {
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures -gt 0) { Write-Host "$failures failed"; exit 1 }
Write-Host "all passed"
