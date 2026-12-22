# In-app updater spec (Phase 1 + 2, approved 2026-12-08)

For the app-side implementer (UI agent). CI/hosting side is already in place
(release-voice.yml "Updater channel" steps + packaging/make-update-manifest.sh).

## Goal

"Check for updates" inside the app. Fully screen-reader friendly. Downloads the
exe alone, verifies it, swaps it in, keeps a rollback copy. No admin, no
PowerShell, no scripts of any kind (the author's machine kills PowerShell before
line 1). Never touches settings, voice packs, or user data. Voice assets are
never on the update channel.

## Channel

GitHub release tag `updates` on the public mirror repo
(hichamraqi/clear-mic-build). Stable asset URLs:

- Manifest:  https://github.com/hichamraqi/clear-mic-build/releases/download/updates/update-full.json
             (update-light.json for the Light variant)
- Signature: same name + `.sig` (hex-encoded ed25519, lowercase, no whitespace)
- Exe:       clear-mic-voice.exe / clear-mic.exe

Manifest JSON (exact bytes are what gets signed):

```json
{
  "app": "clear-mic-voice",
  "build": "48033691583-fdbfeaf",
  "sha256": "<hex of the exe>",
  "size": 27048960,
  "url": "https://github.com/hichamraqi/clear-mic-build/releases/download/updates/clear-mic-voice.exe"
}
```

`build` = "<github-run-id>-<commit-sha>". Run ids increase monotonically, so a
plain string compare on the numeric prefix (or the whole string with a
zero-padded parse) answers "is this newer". The exe embeds its own stamp from
the CLEAR_MIC_BUILD_STAMP env var at build time (CI sets it; local dev builds
default to "dev"). Expose the stamp in the status/about text so support can ask
"which build do you see".

## Trust (Phase 2, built together with Phase 1)

- The manifest is signed with ed25519. Signature covers the exact manifest
  file bytes, nothing else. The .sig asset is 64 bytes hex-encoded.
- The app embeds the 32-byte public key (hex in
  packaging/update-public-key.hex, currently
  b50e72c53823c01a5e97ae3c44be0fad801a6b5d799a70dbd419adf8ce581e11).
- Verify order, always: fetch manifest -> verify signature -> fetch exe ->
  verify sha256 + size -> swap. Any failure: announce, delete partial files,
  current install untouched.
- Until the UPDATE_SIGNING_KEY repo secret exists (our PATs cannot create
  secrets; the author would have to add it in the repo settings), manifests are
  signed by the release owner at delivery time and the .sig is uploaded with
  the manifest. The app MUST refuse an update when the .sig is missing or
  invalid. Never fall back to trusting the hash alone.
- Suggested Rust crates: ed25519-dalek (verify only, no signing in the app),
  sha2. HTTP via WinHTTP/WinINet (windows crate, OS TLS) - do not pull
  openssl or reqwest+rustls into the app for this.

## Flow (all announcements via the existing NVDA status line)

1. Button "Check for updates" on the main page (standard BUTTON, tab order,
   accelerator key). Announce "Checking for updates".
2. GET the manifest for the running variant. Compare build stamp.
   - Same or older: announce "You have the latest version, build X".
   - Newer: announce "Update available: build Y. Press the Update button to
     install it." Show an "Update" button and a "Not now" button. Nothing
     downloads before he confirms.
3. On Update: download exe to
   %LOCALAPPDATA%\ClearMic\updates\clear-mic-voice.new.exe (user-writable).
   Announce progress coarsely (start, halfway, done) - not every percent.
4. Verify sha256 and size against the manifest. Mismatch: delete the file,
   announce "Update failed, your current version is unchanged".
5. Swap: a running exe cannot be overwritten but CAN be renamed on Windows.
   - rename clear-mic-voice.exe -> clear-mic-voice.backup.exe (replace any
     older backup only after the new exe is verified)
   - rename the .new.exe -> clear-mic-voice.exe
   - announce "Update installed. Close and reopen Clear Mic to finish."
   The rollback copy lives next to the exe (portable folder is
   user-writable; if the exe was adopted under %LOCALAPPDATA%\ClearMic the
   same applies there).
6. Rollback: "Restore previous version" button (same page). Renames the
   backup back over the current exe, announces the result, asks to restart.
   Keep exactly one backup; delete it only when a newer update has been
   verified and swapped in.
7. First run after an update: nothing special required, but if a
   clear-mic-voice.new.exe is found at startup, the last update was
   interrupted - delete the partial file and announce "Update did not finish,
   your previous version is still installed".

## Hard rules

- File whitelist: the updater may only create/replace clear-mic-voice.exe
  (or clear-mic.exe for Light) and its own .new/.backup siblings under the
  exe folder and %LOCALAPPDATA%\ClearMic\updates. It must never touch
  voices/, engine/, runtime/, settings, or any user file.
- No admin ever. If any step gets access-denied, announce it and stop.
- No PowerShell, no cmd, no external helper process. All file ops in Rust.
- Every state change is announced in text (NVDA), no color-only or
  icon-only feedback. All controls keyboard reachable.
- Light and Full each watch their own manifest (update-light.json /
  update-full.json) and their own exe name.
- Network errors are announced plainly ("no connection" / "server error"),
  never silent.

## Out of scope (Phase 3, not approved yet)

Binary delta patches (~0.8 MB vs ~14 MB exe). Only if full-exe downloads
prove painful for the author.
