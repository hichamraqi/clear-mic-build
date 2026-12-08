# Building Clear Mic v33 for Windows (cross-build from Linux) - reproducible recipe

Toolchain (same compiler build as the v32 exe: rustc 1.100.0, commit 0ef1bc38):
  micromamba create -p /opt/rs -c conda-forge --override-channels rust rust-std-x86_64-pc-windows-gnu
  apt-get install gcc-mingw-w64-x86-64-posix binutils-mingw-w64-x86-64
Upstream DeepFilterNet libDF (path dependency ../upstream/libDF, version 0.5.6):
  download https://codeload.github.com/Rikorose/DeepFilterNet/zip/refs/tags/v0.5.6
  extract so that the folder  upstream/libDF  sits NEXT TO  app/
Build (inside app/):
  export PATH=/opt/rs/bin:$PATH
  cargo build --release --target x86_64-pc-windows-gnu --bin clear-mic -j1
Output: app/target/x86_64-pc-windows-gnu/release/clear-mic.exe
(.cargo/config.toml already sets the mingw linker and static CRT.)
Unit tests run for the changed pure logic: policy.rs (11), clock.rs (13), diagnostics.rs (4) - all pass on Linux.
Windows I/O + UI code (cable.rs, mod.rs incl. tray icon, startup checkbox, single instance) is only compile-checked here
(Wine could not run in the build sandbox); it needs real testing on Windows.
v33-vs-v27.patch = every source change relative to the recovered v24+v27 base.

## Packaging: NVDA speech helper (optional)

For spoken status announcements, ship `nvdaControllerClient64.dll` (from the NVDA project,
licence LGPL-2.1, same licence family as this app; keep its licence text with the package) next to
clear-mic.exe. It is loaded at runtime only when present; without it the app works unchanged but
status changes are not spoken (the Status box still shows everything, and the app says at startup
that the helper is missing).
