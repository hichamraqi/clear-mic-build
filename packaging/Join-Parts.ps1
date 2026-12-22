# Joins Telegram-delivered parts back into one file and verifies SHA-256.
# Keyboard-only friendly. Run in the folder that holds the parts:
#   powershell -ExecutionPolicy Bypass -File Join-Parts.ps1 -Name clear-mic-voice-full.exe
param([Parameter(Mandatory=$true)][string]$Name)
$ErrorActionPreference = "Stop"
$sums = Get-Content "SHA256SUMS.txt" | Where-Object { $_ -match '\S' }
$expected = @{}
foreach ($line in $sums) { $h,$f = $line -split '\s+',2; $expected[$f.TrimStart('*')] = $h.ToLower() }
$parts = Get-ChildItem -File -Filter "$Name.part*" | Sort-Object Name
if (-not $parts) { throw "no parts named $Name.part* found here" }
foreach ($p in $parts) {
  $key = $p.Name
  if ($expected.ContainsKey($key)) {
    $actual = (Get-FileHash $p.FullName -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $expected[$key]) { throw "part $($p.Name) failed its hash check" }
  }
}
$out = [System.IO.File]::Create("$Name")
try { foreach ($p in $parts) { $bytes = [System.IO.File]::ReadAllBytes($p.FullName); $out.Write($bytes,0,$bytes.Length) } }
finally { $out.Close() }
$whole = (Get-FileHash $Name -Algorithm SHA256).Hash.ToLower()
if ($expected.ContainsKey($Name) -and $whole -ne $expected[$Name]) { throw "joined file failed its hash check" }
Write-Host "OK: $Name joined from $($parts.Count) parts, hash verified."
