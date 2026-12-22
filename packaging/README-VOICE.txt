Clear Mic 3.0.0.5 - voice build test package
=============================================

This package is the voice-enabled build of Clear Mic. Screen-reader
friendly: every step below works with the keyboard only.

What is in this package
-----------------------
1. clear-mic-voice.exe   - the app with the voice engine registered.
2. onnxruntime.dll       - ONNX Runtime 1.23.2 (Microsoft, MIT licence).
                           Must stay beside the exe.
3. nvdaControllerClient64.dll - NVDA speech helper (NV Access, LGPL-2.1).
                           Optional but recommended: without it, status
                           messages are not spoken and appear only in the
                           Status box.
4. licenses\             - licence texts for everything above.
5. SHA256SUMS.txt        - hashes of the exe and dlls.

Model files (if not embedded in the exe)
----------------------------------------
If the models are not embedded, install them once:
- Shared engine graphs go to:  %LOCALAPPDATA%\ClearMic\engine
- Voice packs go to:           %LOCALAPPDATA%\ClearMic\voices\<pack name>
Run scripts\Get-ClearMicVoiceModels.ps1 with PowerShell to do this
automatically, or copy the folders by hand. Every file is hash-checked;
a mismatch makes the app refuse the pack and say why.

Running
-------
1. Keep the exe and the two dlls in one folder, anywhere you like.
2. Press Enter on clear-mic-voice.exe.
3. Everything else works exactly like the normal Clear Mic: the Voice
   button opens the voice page, entry 0 is always Off, and Off is
   bit-identical to the plain build.
4. If conversion cannot keep up on your machine, the session stops with
   a clear message. Your raw microphone is never sent through silently.

Nothing in this package uploads audio or sends it anywhere.
