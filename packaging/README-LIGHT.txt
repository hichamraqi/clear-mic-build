Clear Mic 3.0.0.5 - light package
=================================

This package is the plain build of Clear Mic: noise reduction, music,
voice pitch and self-monitoring. Screen-reader friendly: every step
works with the keyboard only.

What is in this package
-----------------------
1. clear-mic.exe           - the app.
2. nvdaControllerClient64.dll - NVDA speech helper (NV Access, LGPL-2.1).
                           Optional but recommended: without it, status
                           messages are not spoken and appear only in the
                           Status box.
3. Setup-ClearMic.cmd      - double-click once for the Voicemeeter setup.
                           It backs up your settings first, then changes
                           two routing buttons.
4. Setup-ClearMic.ps1      - the same setup, for PowerShell.
5. ClearMic_UserGuide_AR.txt - the full guide (Arabic).
6. licenses\               - licence texts for everything above.

Running
-------
1. Keep the exe and the dll in one folder, anywhere you like.
2. Double-click Setup-ClearMic.cmd once, if you have not done it before.
3. Press Enter on clear-mic.exe.

Nothing in this package uploads audio or sends it anywhere.
