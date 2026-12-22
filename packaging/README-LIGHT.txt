Clear Mic 3.0.0.5 - light package
=================================

This package is the plain build of Clear Mic: noise reduction, music,
voice pitch and self-monitoring. Screen-reader friendly: every step
works with the keyboard only.

What is in this package
-----------------------
1. clear-mic.exe           - the app.
2. onnxruntime.dll        - ONNX Runtime (Microsoft, MIT). Needed only for the DPDFNet
                           noise-reduction models; without it DeepFilterNet3 still runs
                           and the DPDFNet entries say the file is missing.
3. nvdaControllerClient64.dll - NVDA speech helper (NV Access, LGPL-2.1).
                           Optional but recommended: without it, status
                           messages are not spoken and appear only in the
                           Status box.
4. Setup-ClearMic.cmd      - double-click once for the Voicemeeter setup.
                           It backs up your settings first, then changes
                           two routing buttons.
5. Setup-ClearMic.ps1      - the same setup, for PowerShell.
6. ClearMic_UserGuide_AR.txt - the full guide (Arabic).
7. licenses\               - licence texts for everything above, including
                           NOTICE-dpdfnet.md (Apache-2.0 weights).

Running
-------
1. Keep the exe and the dll in one folder, anywhere you like.
2. Double-click Setup-ClearMic.cmd once, if you have not done it before.
3. Press Enter on clear-mic.exe.

Nothing in this package uploads audio or sends it anywhere.

Starting by itself
------------------
Clear Mic remembers the microphone and the route you chose. If the microphone is not connected when
you open the app, it says so and starts the session by itself as soon as the microphone appears, so a
re-plug does not need a restart of the app. F5 looks at the device list again right away.

If something goes wrong
-----------------------
The Status box says how the session ended, and the message ends with a code in brackets:
[R-10] the capture buffer filled up, [R-11] it kept filling up again, [R-12] the virtual output took no
audio, [R-13] the microphone stopped delivering audio or a Windows audio call failed (plug the
microphone back in and press Start), [R-14] the microphone or the virtual route could not be opened at
Start, so no audio was captured. A plain Stop by you has no code.

Where the logs are
------------------
%LOCALAPPDATA%\ClearMic\sessions holds one JSON log file per session, and a copy in errors\ for a
session that ended badly. The Export diagnostics button saves a ZIP in %LOCALAPPDATA%\ClearMic\
diagnostics with the unchanged log, a SUMMARY.md of the newest session and the timing files. Nothing is
uploaded anywhere. Sessions are all kept: only when the whole folder passes 100 MB is the oldest session
deleted first, and a session that recorded a problem is never deleted automatically. Delete logs removes
them on request and keeps the errors\ copies.
