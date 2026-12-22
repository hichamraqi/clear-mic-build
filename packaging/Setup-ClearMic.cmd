@echo off
rem Double-click to run the Clear Mic one-time setup. Keep Setup-ClearMic.ps1 in the same folder.
rem Runs only that script, for this one run, and changes no system policy.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0Setup-ClearMic.ps1"
