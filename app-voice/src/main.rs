#![cfg_attr(windows,windows_subsystem="windows")]
//! Clear Mic with the ONNX voice engine registered and its files built in.
//! First start: unpack the payload appended to this exe into %LOCALAPPDATA%\ClearMic (voices, engine, runtime), hash-checked,
//! no network, no admin. Later starts skip it. Then register the engine and run the normal app main, included unchanged.
#[allow(unused_attributes,dead_code)]
#[path = "../../app/src/bin/clear-mic.rs"]
mod app_main;

use std::path::PathBuf;

fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(|l| PathBuf::from(l).join("ClearMic"))
        .unwrap_or_else(|| PathBuf::from("ClearMic-data"))
}

/// Accessible notice: a message box is read by NVDA without any extra code.
fn notice(text: &str) {
    // Started by Windows at sign-in (--tray): never show a dialog, the user did not ask for anything.
    if std::env::args_os().any(|a| a == "--tray") { return; }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("Clear Mic - voice files").as_ptr(), MB_OK | MB_ICONINFORMATION) };
    }
    #[cfg(not(windows))]
    eprintln!("{text}");
}

/// Returns Err(message) when the built-in files could not be installed. The app then does not register the engine, so a chosen voice is refused.
fn unpack() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dest = data_dir();
    // Files placed next to the exe are adopted first, so a folder copy also sets itself up.
    if let Some(dir) = exe.parent() { let _ = clear_mic::payload::adopt_sibling(dir, &dest); }
    let mut f = std::fs::File::open(&exe).map_err(|e| e.to_string())?;
    let Some(bytes) = clear_mic::payload::pending(&mut f, &dest)? else { return Ok(()) };
    notice(&format!(
        "Clear Mic will now unpack its voice files, about {} megabytes, into your user folder. This takes about a minute. Press OK, then wait. A message tells you when it is done. Nothing is downloaded and nothing needs administrator rights.",
        bytes / (1 << 20)
    ));
    let out = clear_mic::payload::extract(&mut f, &dest, &mut |_, _| {})?;
    notice(&format!("Voice files are ready ({:?}). Clear Mic will open now.", out));
    Ok(())
}

fn main() {
    if let Err(e) = unpack() {
        notice(&format!("The built-in voice files could not be installed: {e}. Clear Mic opens without the voice engine; choosing a voice will be refused. Your normal voice and all other features work."));
    } else {
        let dll = data_dir().join("runtime").join("onnxruntime.dll");
        if dll.is_file() {
            // ort load-dynamic reads this before the first session is built.
            std::env::set_var("ORT_DYLIB_PATH", &dll);
        }
        let f = clear_mic_engine::RvcOnnxFactory::new(&data_dir().join("engine").to_string_lossy());
        let _ = clear_mic::voicepack::register_factory(Box::new(f));
    }
    app_main::main();
}
