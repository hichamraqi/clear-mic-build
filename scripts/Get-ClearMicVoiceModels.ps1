# Installs Clear Mic voice model files under %LOCALAPPDATA%\ClearMic.
# Every file is verified against its SHA-256 in the manifest before use.
# Modes:
#   FromFolder : files (or joined parts) already on this PC, e.g. delivered by the Telegram bot.
#   Online     : download from the URLs in the manifest (filled when the files are hosted).
# Examples:
#   powershell -ExecutionPolicy Bypass -File Get-ClearMicVoiceModels.ps1 -FromFolder D:\models
#   powershell -ExecutionPolicy Bypass -File Get-ClearMicVoiceModels.ps1 -Online
param(
  [string]$FromFolder,
  [switch]$Online,
  [string]$Manifest = (Join-Path $PSScriptRoot "models-manifest.json")
)
$ErrorActionPreference = "Stop"
$m = Get-Content $Manifest -Raw | ConvertFrom-Json
$root = Join-Path $env:LOCALAPPDATA "ClearMic"
foreach ($f in $m.files) {
  if ($f.sha256 -eq "PENDING-AT-UPLOAD") { Write-Host "SKIP (not yet hosted): $($f.target)"; continue }
  $dest = Join-Path $root ($f.target -replace '/','\')
  New-Item -ItemType Directory -Path (Split-Path $dest) -Force | Out-Null
  $tmp = "$dest.part"
  if ($FromFolder) {
    $src = Join-Path $FromFolder ($f.target -replace '/','\')
    if (-not (Test-Path $src)) { throw "missing in ${FromFolder}: $($f.target)" }
    Copy-Item $src $tmp -Force
  } elseif ($Online) {
    $got = $false
    foreach ($b in $m.base_urls.urls) {
      try { Invoke-WebRequest -Uri ($b + $f.target) -OutFile $tmp -TimeoutSec 600; $got = $true; break } catch { Write-Host "mirror failed: $b" }
    }
    if (-not $got) { throw "no mirror had $($f.target)" }
  } else { throw "choose -FromFolder <path> or -Online" }
  $actual = (Get-FileHash $tmp -Algorithm SHA256).Hash.ToLower()
  if ($actual -ne $f.sha256.ToLower()) { Remove-Item $tmp -Force; throw "hash mismatch on $($f.target); file deleted, nothing installed" }
  Move-Item $tmp $dest -Force
  Write-Host "OK: $($f.target)"
}
Write-Host "Done. Models are under $root"
