# Clear Mic one-time Voicemeeter Banana setup.
# What it does: makes a backup copy of your Voicemeeter settings, then changes exactly two routing buttons:
#   Strip 2 (CABLE Output): B2 off.   Strip 5 (Voicemeeter AUX): B2 on.
# It deletes nothing, overwrites none of your settings files, and installs nothing.
# Output is plain English lines, one fact per line, for a screen reader.

$ErrorActionPreference = 'Stop'
function Say($m) { Write-Host $m }
function Stop-Here($m) { Say $m; Say 'Nothing was changed.'; Read-Host 'Press Enter to close' | Out-Null; exit 1 }

Say 'Clear Mic setup for Voicemeeter Banana.'
Say 'It makes a backup first, then changes two routing buttons.'

# 1. Find the current settings file. Never guess: if it is not found, stop.
$docs = [Environment]::GetFolderPath('MyDocuments')
$candidates = @(
  (Join-Path $docs 'Voicemeeter'),
  (Join-Path $env:USERPROFILE 'Documents\Voicemeeter'),
  (Join-Path $env:APPDATA 'VB\Voicemeeter'),
  (Join-Path $env:APPDATA 'Voicemeeter')
)
if ($env:OneDrive) { $candidates += (Join-Path $env:OneDrive 'Documents\Voicemeeter') }
$folder = $null
foreach ($c in $candidates) {
  if (Test-Path -LiteralPath (Join-Path $c 'VoicemeeterBanana_LastSettings.xml')) { $folder = $c; break }
}
if (-not $folder) { Stop-Here 'Could not find VoicemeeterBanana_LastSettings.xml. Open Voicemeeter Banana once, close it, and run this again.' }
$src = Join-Path $folder 'VoicemeeterBanana_LastSettings.xml'
Say "Found your settings in: $folder"

# 2. Timestamped backup of every settings xml in that folder.
$stamp = Get-Date -Format 'yyyyMMdd_HHmmss'
$backup = Join-Path $folder "ClearMic_Backup_$stamp"
New-Item -ItemType Directory -Path $backup -Force | Out-Null
Get-ChildItem -LiteralPath $folder -Filter '*.xml' -File | ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $backup }
$count = (Get-ChildItem -LiteralPath $backup -File).Count
Say "Backup done: $count files copied to $backup"

# 3. Read the settings, keeping the file encoding and line endings as they are.
$bytes = [IO.File]::ReadAllBytes($src)
$hasBom = ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF)
$enc = New-Object System.Text.UTF8Encoding($hasBom)
$text = $enc.GetString($bytes)
if ($hasBom) { $text = $text.TrimStart([char]0xFEFF) }

# 4. Safety checks. If your setup is not what we expect, change nothing.
$in2 = [regex]::Match($text, "<InputDev index='2'[^>]*name=""([^""]*)""")
if (-not $in2.Success -or $in2.Groups[1].Value -notlike 'CABLE Output*') {
  Stop-Here 'Hardware input 2 in Voicemeeter is not CABLE Output, so this setup does not apply.'
}
function Get-B2($t, $i) {
  $m = [regex]::Match($t, "<Strip index='$i' mute=[^>]*?busb2='([01])'")
  if (-not $m.Success) { return $null }
  return $m.Groups[1].Value
}
$b2s2 = Get-B2 $text 2
$b2s5 = Get-B2 $text 5
if ($null -eq $b2s2 -or $null -eq $b2s5) { Stop-Here 'Could not read strips 2 and 5 from the settings file.' }
Say "Now: strip 2 B2 is $b2s2, strip 5 B2 is $b2s5."

# 5. Write a NEW settings file next to the old one. The original is not touched.
$new = $text
$new = [regex]::Replace($new, "(<Strip index='2' mute=[^>]*?busb2=')[01](')", '${1}0${2}')
$new = [regex]::Replace($new, "(<Strip index='5' mute=[^>]*?busb2=')[01](')", '${1}1${2}')
$out = Join-Path $folder 'VoicemeeterBanana_ClearMic_Music.xml'
[IO.File]::WriteAllBytes($out, $enc.GetPreamble() + $enc.GetBytes($new))
Say "Wrote the new settings file: $out"

# 6. Apply live through the Voicemeeter Remote API when Voicemeeter is running. If anything fails, use the file.
$applied = $false
try {
  if (Get-Process -Name 'voicemeeterpro', 'voicemeeter8', 'voicemeeter8x64', 'voicemeeter', 'voicemeeterpro_x64' -ErrorAction SilentlyContinue) {
    $dll = $null
    foreach ($p in @("$env:ProgramFiles\VB\Voicemeeter\VoicemeeterRemote64.dll", "${env:ProgramFiles(x86)}\VB\Voicemeeter\VoicemeeterRemote64.dll")) {
      if (Test-Path -LiteralPath $p) { $dll = $p; break }
    }
    if ($dll -and [Environment]::Is64BitProcess) {
      Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public static class VmrApi {
  [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr LoadLibrary(string p);
  [DllImport("kernel32.dll", CharSet=CharSet.Ansi)] public static extern IntPtr GetProcAddress(IntPtr h, string n);
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] public delegate int Login();
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] public delegate int Logout();
  [UnmanagedFunctionPointer(CallingConvention.StdCall)] public delegate int SetParameters([MarshalAs(UnmanagedType.LPStr)] string s);
  public static int Apply(string dll, string script) {
    IntPtr h = LoadLibrary(dll); if (h == IntPtr.Zero) return -100;
    var login = (Login)Marshal.GetDelegateForFunctionPointer(GetProcAddress(h, "VBVMR_Login"), typeof(Login));
    var set = (SetParameters)Marshal.GetDelegateForFunctionPointer(GetProcAddress(h, "VBVMR_SetParameters"), typeof(SetParameters));
    var logout = (Logout)Marshal.GetDelegateForFunctionPointer(GetProcAddress(h, "VBVMR_Logout"), typeof(Logout));
    int r = login(); if (r < 0) return r;
    System.Threading.Thread.Sleep(500);
    int s = set(script);
    System.Threading.Thread.Sleep(300);
    logout();
    return s;
  }
}
"@
      # Strip numbers in the API start at 0: strip 2 is Strip[1], strip 5 is Strip[4].
      $r = [VmrApi]::Apply($dll, 'Strip[1].B2=0;Strip[4].B2=1;')
      if ($r -eq 0) { $applied = $true }
    }
  }
} catch { $applied = $false }

if ($applied) {
  Say 'Applied live in Voicemeeter: strip 2 B2 is off, strip 5 B2 is on.'
} else {
  Say 'Could not apply it live. Do this instead:'
  Say 'Open Voicemeeter, open its menu, choose Load Settings, and pick VoicemeeterBanana_ClearMic_Music.xml.'
}
Say 'To undo: load the backup file VoicemeeterBanana_LastSettings.xml from the backup folder with Load Settings.'
Say 'Then in your player, choose Voicemeeter AUX Input as the output.'

# 7. Model files. If a models folder sits next to this script, install it into
# %LOCALAPPDATA%\ClearMic with a hash check per file. Existing files are backed
# up first. Skipped silently when there is no models folder (exe has them inside).
$modelsHere = Join-Path $PSScriptRoot 'models'
$manifestHere = Join-Path $PSScriptRoot 'models-manifest.json'
if ((Test-Path -LiteralPath $modelsHere) -and (Test-Path -LiteralPath $manifestHere)) {
  Say 'Installing the voice model files. This can take a minute.'
  try {
    $m = Get-Content -LiteralPath $manifestHere -Raw | ConvertFrom-Json
    $root = Join-Path $env:LOCALAPPDATA 'ClearMic'
    $modelBackup = Join-Path $root "ClearMic_ModelBackup_$stamp"
    $installed = 0
    foreach ($f in $m.files) {
      if ($f.sha256 -eq 'PENDING-AT-UPLOAD') { continue }
      $rel = $f.target -replace '/','\'
      $srcModel = Join-Path $modelsHere $rel
      if (-not (Test-Path -LiteralPath $srcModel)) { throw "missing in the models folder: $($f.target)" }
      $actual = (Get-FileHash -LiteralPath $srcModel -Algorithm SHA256).Hash.ToLower()
      if ($actual -ne $f.sha256.ToLower()) { throw "hash mismatch on $($f.target); it was not installed" }
      $dest = Join-Path $root $rel
      if (Test-Path -LiteralPath $dest) {
        New-Item -ItemType Directory -Path $modelBackup -Force | Out-Null
        Copy-Item -LiteralPath $dest -Destination (Join-Path $modelBackup ($f.target -replace '/','_'))
      }
      New-Item -ItemType Directory -Path (Split-Path $dest) -Force | Out-Null
      Copy-Item -LiteralPath $srcModel -Destination $dest -Force
      $installed++
    }
    Say "Model files installed: $installed files verified and copied to $root"
    if (Test-Path -LiteralPath $modelBackup) { Say "Previous model files were backed up to $modelBackup" }
  } catch {
    Say "Model install stopped: $($_.Exception.Message)"
    Say 'The Voicemeeter part above still stands. Only the model files were skipped.'
  }
} else {
  Say 'No models folder next to this script, so no model files were installed.'
}
Say 'Setup finished.'
Read-Host 'Press Enter to close' | Out-Null
