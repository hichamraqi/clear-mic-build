# CI check for packaging/Setup-ClearMic.ps1. Runs on a Windows runner.
# 1. Syntax parse (Parser::ParseFile). 2. Dry run against a mock Voicemeeter
# settings file. 3. Negative test: wrong hardware input must change nothing.
$ErrorActionPreference = 'Stop'
$repo = $env:GITHUB_WORKSPACE; if (-not $repo) { $repo = (Get-Location).Path }
$script = Join-Path $repo 'packaging\Setup-ClearMic.ps1'

# 1. Parse
$errs = $null
[System.Management.Automation.Language.Parser]::ParseFile($script, [ref]$null, [ref]$errs) | Out-Null
if ($errs -and $errs.Count -gt 0) { $errs | ForEach-Object { Write-Host "PARSE ERROR: $_" }; exit 1 }
Write-Host 'parse: ok'

# Mock settings
$vm = Join-Path $env:USERPROFILE 'Documents\Voicemeeter'
New-Item -ItemType Directory -Path $vm -Force | Out-Null
$mock = @'
<VoicemeeterBananaSettings>
<InputDev index='0' type='MME' name="Headset Microphone" />
<InputDev index='2' type='MME' name="CABLE Output (VB-Audio Virtual Cable)" />
<Strip index='2' mute="0" solo="0" mono="0" gain="0.0" busb2='1' busa1='1' />
<Strip index='5' mute="0" solo="0" mono="0" gain="0.0" busb2='0' busa1='1' />
</VoicemeeterBananaSettings>
'@
$src = Join-Path $vm 'VoicemeeterBanana_LastSettings.xml'
[System.IO.File]::WriteAllText($src, $mock, (New-Object System.Text.UTF8Encoding($false)))

# 2. Dry run (Enter piped for the final Read-Host)
$out = '' | powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script 2>&1 | Out-String
Write-Host $out
if ($out -notmatch 'Wrote the new settings file') { Write-Host 'FAIL: new settings file not written'; exit 1 }
if ($out -notmatch 'Backup done:') { Write-Host 'FAIL: no backup made'; exit 1 }
$newFile = Join-Path $vm 'VoicemeeterBanana_ClearMic_Music.xml'
if (-not (Test-Path -LiteralPath $newFile)) { Write-Host 'FAIL: new file missing'; exit 1 }
$newText = [System.IO.File]::ReadAllText($newFile)
if ($newText -notmatch "<Strip index='2' mute=[^>]*?busb2='0'") { Write-Host 'FAIL: strip 2 B2 not turned off'; exit 1 }
if ($newText -notmatch "<Strip index='5' mute=[^>]*?busb2='1'") { Write-Host 'FAIL: strip 5 B2 not turned on'; exit 1 }
$origText = [System.IO.File]::ReadAllText($src)
if ($origText -notmatch "<Strip index='2' mute=[^>]*?busb2='1'") { Write-Host 'FAIL: original file was modified'; exit 1 }
Write-Host 'dry run: ok (backup made, new file flipped B2 on strips 2 and 5, original untouched)'

# 3. Negative: CABLE Output absent -> must stop and write nothing
Remove-Item -LiteralPath $newFile -Force
$bad = $mock -replace "CABLE Output \(VB-Audio Virtual Cable\)", "Some Other Device"
[System.IO.File]::WriteAllText($src, $bad, (New-Object System.Text.UTF8Encoding($false)))
$out2 = '' | powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script 2>&1 | Out-String
Write-Host $out2
if ($out2 -notmatch 'does not apply') { Write-Host 'FAIL: wrong-device case not refused'; exit 1 }
if (Test-Path -LiteralPath $newFile) { Write-Host 'FAIL: wrong-device case wrote a file'; exit 1 }
Write-Host 'negative test: ok (refused, nothing written)'
Write-Host 'ALL SETUP SCRIPT CHECKS PASSED'
# The negative test above makes the child powershell exit 1 on purpose; that leaves
# $LASTEXITCODE=1 and pwsh -command would propagate it. All checks passed, so exit 0.
exit 0
