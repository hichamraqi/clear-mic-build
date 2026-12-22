//! Settings: one window, five sections, opened by the main window's Settings button.
//!
//! The shape is `shift_page`'s: a child window over the main page, a fixed tab order, Esc closes, every
//! change is spoken and saved. What differs is that this page is where the settings live from now on: it
//! writes `clear_mic::settings::Settings` and then projects the new value back into the main window's
//! controls, so `start()` keeps reading one place while the controls move here a section at a time.
//!
//! Section 1, microphone and route, is here. The other four sections still point at the main window's own
//! controls until their turn comes; the note says so instead of pretending to be finished.
use super::{announce, child, state, wide};
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const S_TITLE: i32 = 300;
const S_NOTE: i32 = 301;
const S_MIC_L: i32 = 302;
const S_MIC: i32 = 303;
const S_ROUTE_L: i32 = 304;
const S_ROUTE: i32 = 305;
const S_REFRESH: i32 = 306;
const S_GAIN_L: i32 = 307;
const S_UP: i32 = 308;
const S_DOWN: i32 = 309;
const S_ZERO: i32 = 310;
const S_STATUS: i32 = 311;
const S_BACK: i32 = 312;
// The five section buttons: one row, the first tab stop on the page.
const S_NR: i32 = 330;
const S_MODEL_L: i32 = 331;
const S_MODEL: i32 = 332;
const S_ATT_L: i32 = 333;
const S_ATT: i32 = 334;
const S_ATT_DOWN: i32 = 335;
const S_ATT_UP: i32 = 336;
const S_BYPASS: i32 = 337;
const S_HUM: i32 = 340;
const S_DEHUM: i32 = 341;
const S_HUM_L: i32 = 342;
const S_MUSIC_ON: i32 = 350;
const S_MR_L: i32 = 351;
const S_MR: i32 = 352;
const S_MP_L: i32 = 353;
const S_MP: i32 = 354;
const S_CALL_L: i32 = 355;
const S_CALL: i32 = 356;
const S_PH_L: i32 = 357;
const S_PH: i32 = 358;
const S_DUCK: i32 = 359;
const S_MON_ON: i32 = 360;
const S_MON_L: i32 = 361;
const S_MON_DEV: i32 = 362;
const S_MON_DOWN: i32 = 363;
const S_MON_UP: i32 = 364;
const S_MON_VOL: i32 = 365;
const S_SHIFT: i32 = 366;
const S_QUALITY: i32 = 367;
const P_DEV: i32 = 320;
const P_FILTER: i32 = 321;
const P_HUM: i32 = 322;
const P_MUSIC: i32 = 323;
const P_LEVEL: i32 = 324;

/// Tab order, visual order. Hidden controls are skipped by `navigation::next_id`, so one order covers
/// every section: the section row is always there, the controls below it belong to the section shown.
pub const PAGE_ORDER: &[i32] = &[
    P_DEV, P_FILTER, P_HUM, P_MUSIC, P_LEVEL, S_MIC, S_ROUTE, S_REFRESH, S_UP, S_DOWN, S_ZERO, S_NR, S_MODEL, S_ATT_DOWN, S_ATT_UP,
    S_BYPASS, S_HUM, S_DEHUM, S_MUSIC_ON, S_MR, S_MP, S_CALL, S_PH, S_DUCK, S_MON_ON, S_MON_DEV, S_MON_DOWN, S_MON_UP, S_SHIFT, S_QUALITY, S_BACK, S_STATUS,
];
/// The controls that belong to section 1, shown together and hidden together.
const SECTION_DEV: &[i32] = &[S_MIC_L, S_MIC, S_ROUTE_L, S_ROUTE, S_REFRESH, S_GAIN_L, S_UP, S_DOWN, S_ZERO];
/// Section 2: the filter and the model that runs it.
const SECTION_FILTER: &[i32] = &[S_NR, S_MODEL_L, S_MODEL, S_ATT_L, S_ATT, S_ATT_DOWN, S_ATT_UP, S_BYPASS];
/// Section 3: the hum, both stages. They used to live on the audio quality page.
const SECTION_HUM: &[i32] = &[S_HUM_L, S_HUM, S_DEHUM];
/// Section 4: music and the levels that belong to it.
const SECTION_MUSIC: &[i32] = &[S_MUSIC_ON, S_MR_L, S_MR, S_MP_L, S_MP, S_CALL_L, S_CALL, S_PH_L, S_PH, S_DUCK];
/// Section 5: self-monitor, and the two pages that hold the rest of the voice settings.
const SECTION_LEVEL: &[i32] = &[S_MON_ON, S_MON_L, S_MON_DEV, S_MON_DOWN, S_MON_UP, S_MON_VOL, S_SHIFT, S_QUALITY];

static PAGE: AtomicUsize = AtomicUsize::new(0);
static CLASS_DONE: AtomicBool = AtomicBool::new(false);

fn page() -> HWND {
    PAGE.load(Ordering::Relaxed) as HWND
}
pub fn is_open() -> bool {
    let h = page();
    !h.is_null() && unsafe { IsWindowVisible(h) } != 0
}
fn status(p: HWND, msg: &str) {
    unsafe { SetWindowTextW(GetDlgItem(p, S_STATUS), wide(msg).as_ptr()) };
    announce::speak(msg);
}

/// Reads the file, applies one change, writes it back, and projects it into the main window so the value
/// that Start reads is the value this page just set. One writer, one file, no second copy in memory.
unsafe fn update(main: HWND, change: impl FnOnce(&mut clear_mic::settings::Settings)) {
    let mut s = super::settings_load().unwrap_or_default();
    change(&mut s);
    super::settings_save(&s);
    super::restore_last(main);
}

unsafe fn fill_devices(p: HWND) {
    let s = state();
    let mic = GetDlgItem(p, S_MIC);
    SendMessageW(mic, CB_RESETCONTENT, 0, 0);
    for d in &s.inputs {
        SendMessageW(mic, CB_ADDSTRING, 0, wide(&format!("{} [device {}]", d.name, d.id)).as_ptr() as isize);
    }
    let route = GetDlgItem(p, S_ROUTE);
    SendMessageW(route, CB_RESETCONTENT, 0, 0);
    for r in [super::Route::VbCable, super::Route::Vac471Lite] {
        SendMessageW(route, CB_ADDSTRING, 0, wide(r.label()).as_ptr() as isize);
    }
    // What the file says, not what the main window happened to hold.
    if let Some(c) = super::settings_load() {
        let by_name = s.inputs.iter().position(|d| clear_mic::settings::same_device(&c.input_name, &d.name));
        let by_interface = (!c.input_interface.is_empty())
            .then(|| s.inputs.iter().position(|d| d.identity.interface == c.input_interface))
            .flatten();
        match by_interface.or(by_name) {
            Some(i) => {
                SendMessageW(mic, CB_SETCURSEL, i, 0);
            }
            None => {
                SendMessageW(mic, CB_SETCURSEL, usize::MAX, 0);
            }
        }
        match c.route {
            Some(r) => {
                SendMessageW(route, CB_SETCURSEL, r as usize, 0);
            }
            None => {
                SendMessageW(route, CB_SETCURSEL, usize::MAX, 0);
            }
        }
    }
}

/// Section 2's controls, from the settings file and the shared runtime values.
unsafe fn fill_filter(p: HWND) {
    let c = super::settings_load().unwrap_or_default();
    SendMessageW(GetDlgItem(p, S_NR), BM_SETCHECK, (if c.noise_reduction { BST_CHECKED } else { BST_UNCHECKED }) as usize, 0);
    let combo = GetDlgItem(p, S_MODEL);
    SendMessageW(combo, CB_RESETCONTENT, 0, 0);
    let mut chosen = 0usize;
    for (i, m) in clear_mic::denoise::Model::ALL.iter().enumerate() {
        let label = if clear_mic::denoise::available(*m, None).is_ok() {
            m.label().to_string()
        } else {
            format!("{} (not installed)", m.label())
        };
        SendMessageW(combo, CB_ADDSTRING, 0, wide(&label).as_ptr() as isize);
        if *m == c.denoise_model {
            chosen = i;
        }
    }
    SendMessageW(combo, CB_SETCURSEL, chosen, 0);
    show_att(p);
    let bypassed = state().bypass.load(Ordering::Relaxed);
    SendMessageW(GetDlgItem(p, S_BYPASS), BM_SETCHECK, (if bypassed { BST_CHECKED } else { BST_UNCHECKED }) as usize, 0);
}

/// Section 5's controls.
unsafe fn fill_level(p: HWND) {
    let c = super::settings_load().unwrap_or_default();
    let outputs = state().outputs.clone();
    let dev = GetDlgItem(p, S_MON_DEV);
    SendMessageW(dev, CB_RESETCONTENT, 0, 0);
    SendMessageW(dev, CB_ADDSTRING, 0, wide("Off: no self-monitor").as_ptr() as isize);
    for n in &outputs {
        SendMessageW(dev, CB_ADDSTRING, 0, wide(n).as_ptr() as isize);
    }
    let pos = outputs.iter().position(|n| clear_mic::settings::same_device(&c.monitor_device, n));
    SendMessageW(dev, CB_SETCURSEL, pos.map(|i| i + 1).unwrap_or(0), 0);
    SendMessageW(GetDlgItem(p, S_MON_ON), BM_SETCHECK, (if c.monitor_on { BST_CHECKED } else { BST_UNCHECKED }) as usize, 0);
    SetWindowTextW(GetDlgItem(p, S_MON_VOL), wide(&format!("{}%", c.monitor_volume.min(100))).as_ptr());
}

/// Section 4's controls: the output list, the two levels, and what the file says.
unsafe fn fill_music(p: HWND) {
    let c = super::settings_load().unwrap_or_default();
    let outputs = state().outputs.clone();
    let render = GetDlgItem(p, S_MR);
    SendMessageW(render, CB_RESETCONTENT, 0, 0);
    for n in &outputs {
        SendMessageW(render, CB_ADDSTRING, 0, wide(n).as_ptr() as isize);
    }
    let phones = GetDlgItem(p, S_MP);
    SendMessageW(phones, CB_RESETCONTENT, 0, 0);
    SendMessageW(phones, CB_ADDSTRING, 0, wide("Off: no headphone monitor").as_ptr() as isize);
    for n in &outputs {
        SendMessageW(phones, CB_ADDSTRING, 0, wide(n).as_ptr() as isize);
    }
    for (id, db) in [(S_CALL, c.call_db), (S_PH, c.phones_db)] {
        let combo = GetDlgItem(p, id);
        SendMessageW(combo, CB_RESETCONTENT, 0, 0);
        for v in -30..=30i32 {
            SendMessageW(combo, CB_ADDSTRING, 0, wide(&format!("{v} dB")).as_ptr() as isize);
        }
        SendMessageW(combo, CB_SETCURSEL, (db + 30).clamp(0, 60) as usize, 0);
    }
    let render_pos = outputs.iter().position(|n| clear_mic::settings::same_device(&c.music_render, n));
    SendMessageW(render, CB_SETCURSEL, render_pos.unwrap_or(usize::MAX), 0);
    let phones_pos = outputs.iter().position(|n| clear_mic::settings::same_device(&c.music_phones, n));
    SendMessageW(phones, CB_SETCURSEL, phones_pos.map(|i| i + 1).unwrap_or(0), 0);
    SendMessageW(GetDlgItem(p, S_MUSIC_ON), BM_SETCHECK, (if c.music_on { BST_CHECKED } else { BST_UNCHECKED }) as usize, 0);
    SendMessageW(GetDlgItem(p, S_DUCK), BM_SETCHECK, (if c.ducking { BST_CHECKED } else { BST_UNCHECKED }) as usize, 0);
}

/// Section 3's two switches, from the settings file.
unsafe fn fill_hum(p: HWND) {
    let q = super::settings_load().map(|c| c.quality).unwrap_or_default();
    SendMessageW(GetDlgItem(p, S_HUM), BM_SETCHECK, (if q.hum_filter { BST_CHECKED } else { BST_UNCHECKED }) as usize, 0);
    SendMessageW(GetDlgItem(p, S_DEHUM), BM_SETCHECK, (if q.dehum { BST_CHECKED } else { BST_UNCHECKED }) as usize, 0);
}

/// The attenuation limit as the number the model is given, not a menu label.
unsafe fn show_att(p: HWND) {
    let v = super::ATTN.load(Ordering::Relaxed).min(clear_mic::denoise::MAX_ATTN_LIMIT_DB);
    let line = if v == 0 { "No limit".to_string() } else { format!("{v} dB") };
    SetWindowTextW(GetDlgItem(p, S_ATT), wide(&line).as_ptr());
}

unsafe fn show_section(p: HWND, which: i32) {
    for &id in SECTION_DEV {
        ShowWindow(GetDlgItem(p, id), if which == P_DEV { SW_SHOW } else { SW_HIDE });
    }
    for &id in SECTION_FILTER {
        ShowWindow(GetDlgItem(p, id), if which == P_FILTER { SW_SHOW } else { SW_HIDE });
    }
    for &id in SECTION_HUM {
        ShowWindow(GetDlgItem(p, id), if which == P_HUM { SW_SHOW } else { SW_HIDE });
    }
    for &id in SECTION_MUSIC {
        ShowWindow(GetDlgItem(p, id), if which == P_MUSIC { SW_SHOW } else { SW_HIDE });
    }
    for &id in SECTION_LEVEL {
        ShowWindow(GetDlgItem(p, id), if which == P_LEVEL { SW_SHOW } else { SW_HIDE });
    }
    let note = match which {
        P_DEV => "Microphone, route and extra gain. These are the settings a session starts with.".to_string(),
        P_FILTER => "Noise reduction, the model that runs it, how much of the voice it may take, and the bypass. The model applies at the next Start.".to_string(),
        P_HUM => "Two stages. The hum filter is a high-pass and a narrow 50 Hz notch before the model; the adaptive de-hum follows the hum pitch in the pauses. Each switch is saved and applies to a running session too.".to_string(),
        P_MUSIC => "Music from a second virtual cable into the call, an optional headphone monitor, and the two levels. Music is off by default and starts with the session.".to_string(),
        P_LEVEL => "Self-monitor: your own processed voice in headphones, never in the call. The two buttons open the pitch page and the audio quality page, which hold the rest of the voice settings.".to_string(),
        _ => String::new(),
    };
    SetWindowTextW(GetDlgItem(p, S_NOTE), wide(&note).as_ptr());
    for (id, on) in [(P_DEV, P_DEV), (P_FILTER, P_FILTER), (P_HUM, P_HUM), (P_MUSIC, P_MUSIC), (P_LEVEL, P_LEVEL)] {
        SendMessageW(GetDlgItem(p, id), BM_SETCHECK, (if which == on { BST_CHECKED } else { BST_UNCHECKED }) as usize, 0);
    }
    repair_focus(p);
}

/// Focus must never sit on a control that just became hidden or disabled.
unsafe fn repair_focus(p: HWND) {
    let f = GetFocus();
    if !(f.is_null() || IsWindowEnabled(f) == 0 || IsWindowVisible(f) == 0) {
        return;
    }
    for &id in PAGE_ORDER {
        let h = GetDlgItem(p, id);
        if !h.is_null() && IsWindowEnabled(h) != 0 && IsWindowVisible(h) != 0 {
            SetFocus(h);
            return;
        }
    }
}

pub unsafe fn open(main: HWND) {
    let mut p = page();
    if p.is_null() {
        if !CLASS_DONE.swap(true, Ordering::Relaxed) {
            let inst = GetModuleHandleW(null_mut());
            let class = wide("ClearMicSettingsPage");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(page_proc),
                hInstance: inst,
                lpszClassName: class.as_ptr(),
                hbrBackground: (COLOR_WINDOW + 1) as HBRUSH,
                ..zeroed()
            };
            RegisterClassW(&wc);
        }
        let inst = GetModuleHandleW(null_mut());
        p = CreateWindowExW(
            0,
            wide("ClearMicSettingsPage").as_ptr(),
            wide("Settings").as_ptr(),
            WS_CHILD,
            0,
            0,
            10,
            10,
            main,
            null_mut(),
            inst,
            null(),
        );
        if p.is_null() {
            CLASS_DONE.store(false, Ordering::Relaxed);
            return;
        }
        PAGE.store(p as usize, Ordering::Relaxed);
    }
    fill_devices(p);
    fill_filter(p);
    fill_hum(p);
    fill_music(p);
    fill_level(p);
    show_section(p, P_DEV);
    let mut r: RECT = zeroed();
    GetClientRect(main, &mut r);
    SetWindowPos(p, null_mut(), 0, 0, r.right, r.bottom, SWP_NOZORDER | SWP_SHOWWINDOW);
    layout(p);
    SetFocus(GetDlgItem(p, S_MIC));
    repair_focus(p);
    status(
        p,
        "Settings. Five sections: microphone and route, filter and model, hum, music, level and gain. Esc closes this page. الإعدادات: خمس صفحات، وEsc يقفل.",
    );
}

pub unsafe fn close(main: HWND) {
    let p = page();
    if !p.is_null() {
        ShowWindow(p, SW_HIDE);
    }
    let b = GetDlgItem(main, super::SETTINGS);
    if IsWindowEnabled(b) != 0 {
        SetFocus(b);
    } else {
        SetFocus(GetDlgItem(main, if state().worker.is_some() { super::STOP } else { super::START }));
    }
}

unsafe fn layout(p: HWND) {
    let mut r: RECT = zeroed();
    GetClientRect(p, &mut r);
    let w = (r.right - 24).max(200);
    let mut y = 10;
    for (id, h) in [
        (S_TITLE, 34),
        (P_DEV, 30),
        (S_NOTE, 44),
        (S_MIC_L, 22),
        (S_MIC, 200),
        (S_ROUTE_L, 22),
        (S_ROUTE, 120),
        (S_REFRESH, 30),
        (S_GAIN_L, 22),
        (S_UP, 30),
        (S_DOWN, 30),
        (S_ZERO, 30),
        (S_NR, 30),
        (S_MODEL_L, 22),
        (S_MODEL, 200),
        (S_ATT_L, 22),
        (S_ATT, 24),
        (S_ATT_DOWN, 30),
        (S_ATT_UP, 30),
        (S_HUM_L, 44),
        (S_HUM, 44),
        (S_DEHUM, 44),
        (S_MUSIC_ON, 30),
        (S_MR_L, 22),
        (S_MR, 200),
        (S_MP_L, 22),
        (S_MP, 200),
        (S_CALL_L, 22),
        (S_CALL, 120),
        (S_PH_L, 22),
        (S_PH, 120),
        (S_DUCK, 30),
        (S_MON_ON, 30),
        (S_MON_L, 22),
        (S_MON_DEV, 200),
        (S_MON_DOWN, 30),
        (S_MON_UP, 30),
        (S_MON_VOL, 24),
        (S_SHIFT, 30),
        (S_QUALITY, 30),
        (S_BYPASS, 44),
        (S_BACK, 30),
        (S_STATUS, 90),
    ] {
        let c = GetDlgItem(p, id);
        if c.is_null() {
            continue;
        }
        // The section row shares one line: five buttons across the width.
        let (x, width) = match id {
            P_DEV | P_FILTER | P_HUM | P_MUSIC | P_LEVEL => {
                let slot = w / 5;
                let idx = (id - P_DEV) as i32;
                (12 + slot * idx, slot - 4)
            }
            S_UP | S_DOWN | S_ZERO | S_BACK | S_REFRESH => (12, 260),
            _ => (12, w),
        };
        SetWindowPos(c, null_mut(), x, y, width, h, SWP_NOZORDER);
        if !matches!(id, P_DEV | P_FILTER | P_HUM | P_MUSIC | P_LEVEL) {
            y += if id == S_MIC || id == S_ROUTE { 30 + 6 } else { h + 6 };
        }
    }
}

pub unsafe fn command(main: HWND, id: i32, notify: u16) {
    let p = page();
    if p.is_null() {
        return;
    }
    match id {
        P_DEV | P_FILTER | P_HUM | P_MUSIC | P_LEVEL => {
            show_section(p, id);
            let name = match id {
                P_DEV => "Microphone and route",
                P_FILTER => "Filter and model",
                P_HUM => "Hum",
                P_MUSIC => "Music",
                _ => "Level and gain",
            };
            status(p, &format!("{name}. {name}."));
        }
        S_MIC if notify as u32 == CBN_SELCHANGE => {
            let i = SendMessageW(GetDlgItem(p, S_MIC), CB_GETCURSEL, 0, 0);
            let s = state();
            let Some(d) = (i >= 0).then(|| s.inputs.get(i as usize)).flatten().cloned() else { return };
            update(main, |c| {
                c.input_name = d.name.clone();
                c.input_interface = d.identity.interface.clone();
            });
            status(p, &format!("Microphone: {}. Saved. المايك: {}.", d.name, d.name));
        }
        S_ROUTE if notify as u32 == CBN_SELCHANGE => {
            let r = SendMessageW(GetDlgItem(p, S_ROUTE), CB_GETCURSEL, 0, 0);
            if !(0..=1).contains(&r) {
                return;
            }
            update(main, |c| c.route = Some(r as u8));
            let label = [super::Route::VbCable, super::Route::Vac471Lite][r as usize].label();
            status(p, &format!("Route: {label}. Saved. المسار: {label}."));
        }
        S_REFRESH => {
            super::refresh(main);
            fill_devices(p);
            fill_music(p);
            status(p, "Device list read again. قايمة الأجهزة اتقرأت تاني.");
        }
        S_UP | S_DOWN | S_ZERO => {
            let s = state();
            let old = s.gain.load(Ordering::Relaxed);
            let next = match id {
                S_UP => (old + 1).min(clear_mic::gain::MAX_EXTRA_DB),
                S_DOWN => old.saturating_sub(1),
                _ => 0,
            };
            update(main, |c| c.gain_db = next);
            status(p, &format!("Extra gain {next} dB, {} dB in total before the limiter. مكسب إضافي {next} dB.", next + 3));
        }
        S_NR => {
            let on = SendMessageW(GetDlgItem(p, S_NR), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
            update(main, |c| c.noise_reduction = on);
            status(p, if on { "Noise reduction on: the voice is cleaned before it is sent. إزالة الضجيج شغالة." } else { "Noise reduction off: the microphone goes out unfiltered. إزالة الضجيج متوقفة." });
        }
        S_MODEL if notify as u32 == CBN_SELCHANGE => {
            let i = SendMessageW(GetDlgItem(p, S_MODEL), CB_GETCURSEL, 0, 0);
            let Some(m) = (i >= 0).then(|| clear_mic::denoise::Model::ALL.get(i as usize)).flatten().copied() else { return };
            update(main, |c| c.denoise_model = m);
            status(p, &format!("Model: {}. It applies at the next Start. الموديل: {}.", m.label(), m.label()));
        }
        S_ATT_DOWN | S_ATT_UP => {
            let old = super::ATTN.load(Ordering::Relaxed).min(clear_mic::denoise::MAX_ATTN_LIMIT_DB);
            let next = if id == S_ATT_UP {
                (old + 1).min(clear_mic::denoise::MAX_ATTN_LIMIT_DB)
            } else {
                old.saturating_sub(1)
            };
            super::ATTN.store(next, Ordering::Relaxed);
            update(main, |c| c.attn_limit_db = next);
            show_att(p);
            status(p, &format!("Largest cut from the voice: {}. أكبر قص من الصوت.", if next == 0 { "no limit".to_string() } else { format!("{next} dB") }));
        }
        S_BYPASS => {
            let on = SendMessageW(GetDlgItem(p, S_BYPASS), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
            state().bypass.store(on, Ordering::Release);
            status(p, if on { "Bypass on: your voice goes to the cable unfiltered, with the level matching and limiter still in the path. تجاوز الفلتر شغّال." } else { "Bypass off: the filter is back in the path. تجاوز الفلتر متوقف." });
        }
        S_HUM | S_DEHUM => {
            let on = SendMessageW(GetDlgItem(p, id), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
            let hum = id == S_HUM;
            update(main, |c| {
                if hum {
                    c.quality.hum_filter = on;
                } else {
                    c.quality.dehum = on;
                }
            });
            // The running session reads the same value the page just wrote.
            if let (Some(live), Some(c)) = (super::quality_live(), super::settings_load()) {
                live.store(&c.quality);
            }
            let line = match (hum, on) {
                (true, true) => "Hum filter on: high-pass 70 Hz plus a narrow 50 Hz notch, before the model. مانع الطنين شغّال.",
                (true, false) => "Hum filter off. مانع الطنين متوقف.",
                (false, true) => "Adaptive de-hum on: it learns the hum pitch in the pauses and notches its harmonics. مانع الطنين المتحرك شغّال.",
                (false, false) => "Adaptive de-hum off. مانع الطنين المتحرك متوقف.",
            };
            status(p, line);
        }
        S_MUSIC_ON | S_DUCK => {
            let on = SendMessageW(GetDlgItem(p, id), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
            let music = id == S_MUSIC_ON;
            update(main, |c| {
                if music {
                    c.music_on = on;
                } else {
                    c.ducking = on;
                }
            });
            status(p, match (music, on) {
                (true, true) => "Music on: it is mixed into the voice sent to the call route. الموسيقى شغالة.",
                (true, false) => "Music off. الموسيقى متوقفة.",
                (false, true) => "Ducking on: the music drops while you speak. خفض الموسيقى وقت الكلام شغّال.",
                (false, false) => "Ducking off. خفض الموسيقى وقت الكلام متوقف.",
            });
        }
        S_MR if notify as u32 == CBN_SELCHANGE => {
            let i = SendMessageW(GetDlgItem(p, S_MR), CB_GETCURSEL, 0, 0);
            let Some(name) = (i >= 0).then(|| state().outputs.get(i as usize).cloned()).flatten() else { return };
            update(main, |c| c.music_render = name.clone());
            status(p, &format!("Music cable: {name}. كابل الموسيقى: {name}."));
        }
        S_MP if notify as u32 == CBN_SELCHANGE => {
            let i = SendMessageW(GetDlgItem(p, S_MP), CB_GETCURSEL, 0, 0);
            let name = if i <= 0 {
                String::new()
            } else {
                state().outputs.get((i - 1) as usize).cloned().unwrap_or_default()
            };
            update(main, |c| c.music_phones = name.clone());
            let line = if name.is_empty() {
                "No headphone monitor.".to_string()
            } else {
                format!("Headphone monitor: {name}. سماعة المونيتور: {name}.")
            };
            status(p, &line);
        }
        S_CALL | S_PH if notify as u32 == CBN_SELCHANGE => {
            let i = SendMessageW(GetDlgItem(p, id), CB_GETCURSEL, 0, 0);
            let db = i.clamp(0, 60) as i32 - 30;
            let call = id == S_CALL;
            update(main, |c| {
                if call {
                    c.call_db = db;
                } else {
                    c.phones_db = db;
                }
            });
            status(p, &format!("{} level {db} dB.", if call { "Call music" } else { "Headphone" }));
        }
        S_MON_ON => {
            let on = SendMessageW(GetDlgItem(p, S_MON_ON), BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
            update(main, |c| c.monitor_on = on);
            status(p, if on { "Self-monitor on: you hear the processed voice in headphones, never in the call. المونيتور شغّال." } else { "Self-monitor off. المونيتور متوقف." });
        }
        S_MON_DEV if notify as u32 == CBN_SELCHANGE => {
            let i = SendMessageW(GetDlgItem(p, S_MON_DEV), CB_GETCURSEL, 0, 0);
            let name = if i <= 0 {
                String::new()
            } else {
                state().outputs.get((i - 1) as usize).cloned().unwrap_or_default()
            };
            update(main, |c| c.monitor_device = name.clone());
            let line = if name.is_empty() {
                "No self-monitor device.".to_string()
            } else {
                format!("Self-monitor device: {name}. جهاز المونيتور: {name}.")
            };
            status(p, &line);
        }
        S_MON_UP | S_MON_DOWN => {
            let mut c = super::settings_load().unwrap_or_default();
            let next = if id == S_MON_UP {
                (c.monitor_volume + 10).min(100)
            } else {
                c.monitor_volume.saturating_sub(10)
            };
            c.monitor_volume = next;
            super::settings_save(&c);
            state().monitor.set_gain(next as f32 / 100.);
            SetWindowTextW(GetDlgItem(p, S_MON_VOL), wide(&format!("{next}%")).as_ptr());
            status(p, &format!("Self-monitor volume {next}%. مستوى المونيتور {next}%."));
        }
        S_SHIFT => super::shift_page::open(main),
        S_QUALITY => super::quality_page::open(main),
        S_BACK => close(main),
        _ => {}
    }
}

/// Tab, Shift+Tab, Enter and Esc on the page. Called from the main window's keyboard hook when it is open.
pub unsafe fn keyboard(main: HWND, m: &MSG) -> bool {
    if m.message != WM_KEYDOWN {
        return false;
    }
    if m.wParam == VK_ESCAPE as usize {
        close(main);
        return true;
    }
    let focus = GetFocus();
    if focus.is_null() {
        return false;
    }
    let p = page();
    if p.is_null() {
        return false;
    }
    if m.wParam == VK_TAB as usize {
        let enabled: Vec<bool> = PAGE_ORDER
            .iter()
            .map(|&id| {
                let h = GetDlgItem(p, id);
                !h.is_null() && IsWindowEnabled(h) != 0 && IsWindowVisible(h) != 0
            })
            .collect();
        if let Some(id) = clear_mic::navigation::next_id(PAGE_ORDER, &enabled, Some(GetDlgCtrlID(focus)), GetKeyState(VK_SHIFT as i32) < 0) {
            SetFocus(GetDlgItem(p, id));
            SendMessageW(main, WM_UPDATEUISTATE, (1usize << 16) | 2, 0);
        }
        return true;
    }
    if m.wParam == VK_RETURN as usize {
        if m.lParam & (1isize << 30) != 0 {
            return true;
        }
        let mut class = [0u16; 32];
        GetClassNameW(focus, class.as_mut_ptr(), 32);
        if super::text(&class) == "Button" && IsWindowEnabled(focus) != 0 {
            SendMessageW(focus, BM_CLICK, 0, 0);
        }
        return true;
    }
    false
}

unsafe extern "system" fn page_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            child(hwnd, "STATIC", "Settings. Five sections. الإعدادات: خمس صفحات.", S_TITLE, 0, 0, 10, 10, 0);
            child(hwnd, "BUTTON", "&1 Microphone and route المايك والمسار", P_DEV, 0, 0, 10, 10, WS_TABSTOP | WS_GROUP as u32 | BS_AUTORADIOBUTTON as u32);
            child(hwnd, "BUTTON", "&2 Filter and model الفلتر والموديل", P_FILTER, 0, 0, 10, 10, WS_TABSTOP | BS_AUTORADIOBUTTON as u32);
            child(hwnd, "BUTTON", "&3 Hum الطنين", P_HUM, 0, 0, 10, 10, WS_TABSTOP | BS_AUTORADIOBUTTON as u32);
            child(hwnd, "BUTTON", "&4 Music الموسيقى", P_MUSIC, 0, 0, 10, 10, WS_TABSTOP | BS_AUTORADIOBUTTON as u32);
            child(hwnd, "BUTTON", "&5 Level and gain المستوى والمكسب", P_LEVEL, 0, 0, 10, 10, WS_TABSTOP | BS_AUTORADIOBUTTON as u32);
            child(hwnd, "STATIC", "", S_NOTE, 0, 0, 10, 10, 0);
            child(hwnd, "STATIC", "&Microphone input. المايك:", S_MIC_L, 0, 0, 10, 10, 0);
            child(hwnd, "COMBOBOX", "", S_MIC, 0, 0, 10, 10, WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL);
            child(hwnd, "STATIC", "Already-installed virtual &route (no automatic choice). المسار:", S_ROUTE_L, 0, 0, 10, 10, 0);
            child(hwnd, "COMBOBOX", "", S_ROUTE, 0, 0, 10, 10, WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL);
            child(hwnd, "BUTTON", "&Refresh devices تحديث الأجهزة", S_REFRESH, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "STATIC", "Extra gain, 0 to +9 dB; the original is 0 dB. المكسب الإضافي:", S_GAIN_L, 0, 0, 10, 10, 0);
            child(hwnd, "BUTTON", "Increase gain زوّد", S_UP, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "BUTTON", "Lower gain قلّل", S_DOWN, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "BUTTON", "&Zero gain صفّر", S_ZERO, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "BUTTON", "&Noise reduction إزالة الضجيج", S_NR, 0, 0, 10, 10, WS_TABSTOP | BS_AUTOCHECKBOX as u32);
            child(hwnd, "STATIC", "&Noise reduction model (applies at the next Start). الموديل:", S_MODEL_L, 0, 0, 10, 10, 0);
            child(hwnd, "COMBOBOX", "", S_MODEL, 0, 0, 10, 10, WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL);
            child(hwnd, "STATIC", "Largest cut from the &voice, dB (0 = no limit, 12 = the model's default). أكبر قص:", S_ATT_L, 0, 0, 10, 10, 0);
            child(hwnd, "EDIT", "12 dB", S_ATT, 0, 0, 10, 10, WS_TABSTOP | WS_BORDER | ES_READONLY as u32);
            child(hwnd, "BUTTON", "More cut قص أكتر", S_ATT_DOWN, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "BUTTON", "Less cut قص أقل", S_ATT_UP, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "BUTTON", "&Bypass the filter تجاوز الفلتر", S_BYPASS, 0, 0, 10, 10, WS_TABSTOP | BS_AUTOCHECKBOX as u32);
            child(hwnd, "STATIC", "Hum. Two stages, each with its own switch. الطنين:", S_HUM_L, 0, 0, 10, 10, 0);
            child(hwnd, "BUTTON", "&Hum filter: high-pass 70 Hz plus a narrow 50 Hz notch, before the model (off by default) مانع الطنين", S_HUM, 0, 0, 10, 10, WS_TABSTOP | BS_AUTOCHECKBOX as u32);
            child(hwnd, "BUTTON", "Adaptive de-&hum: follows the hum pitch in the pauses, 40-450 Hz, notches its harmonics مانع الطنين المتحرك", S_DEHUM, 0, 0, 10, 10, WS_TABSTOP | BS_AUTOCHECKBOX as u32);
            child(hwnd, "BUTTON", "&Play music into the call route (off by default). شغّل موسيقى", S_MUSIC_ON, 0, 0, 10, 10, WS_TABSTOP | BS_AUTOCHECKBOX as u32);
            child(hwnd, "STATIC", "Music cable (the second virtual cable the player uses). كابل الموسيقى:", S_MR_L, 0, 0, 10, 10, 0);
            child(hwnd, "COMBOBOX", "", S_MR, 0, 0, 10, 10, WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL);
            child(hwnd, "STATIC", "Headphone monitor (hearing the music yourself, never the call). سماعة المونيتور:", S_MP_L, 0, 0, 10, 10, 0);
            child(hwnd, "COMBOBOX", "", S_MP, 0, 0, 10, 10, WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL);
            child(hwnd, "STATIC", "Music level in the call, dB. مستوى الموسيقى في المكالمة:", S_CALL_L, 0, 0, 10, 10, 0);
            child(hwnd, "COMBOBOX", "", S_CALL, 0, 0, 10, 10, WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL);
            child(hwnd, "STATIC", "Headphone level, dB. مستوى السماعة:", S_PH_L, 0, 0, 10, 10, 0);
            child(hwnd, "COMBOBOX", "", S_PH, 0, 0, 10, 10, WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL);
            child(hwnd, "BUTTON", "&Duck the music while you speak. اخفض الموسيقى وقت الكلام", S_DUCK, 0, 0, 10, 10, WS_TABSTOP | BS_AUTOCHECKBOX as u32);
            child(hwnd, "BUTTON", "&Self-monitor: hear your processed voice in headphones. المونيتور", S_MON_ON, 0, 0, 10, 10, WS_TABSTOP | BS_AUTOCHECKBOX as u32);
            child(hwnd, "STATIC", "Self-monitor device. جهاز المونيتور:", S_MON_L, 0, 0, 10, 10, 0);
            child(hwnd, "COMBOBOX", "", S_MON_DEV, 0, 0, 10, 10, WS_TABSTOP | CBS_DROPDOWNLIST as u32 | WS_VSCROLL);
            child(hwnd, "BUTTON", "Monitor volume down قلّل صوت المونيتور", S_MON_DOWN, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "BUTTON", "Monitor volume up زوّد صوت المونيتور", S_MON_UP, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "EDIT", "50%", S_MON_VOL, 0, 0, 10, 10, WS_TABSTOP | WS_BORDER | ES_READONLY as u32);
            child(hwnd, "BUTTON", "&Pitch page صفحة درجة الصوت", S_SHIFT, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "BUTTON", "&Audio quality page صفحة الجودة", S_QUALITY, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "BUTTON", "&Close settings الإغلاق", S_BACK, 0, 0, 10, 10, WS_TABSTOP);
            child(hwnd, "EDIT", "", S_STATUS, 0, 0, 10, 10, WS_TABSTOP | WS_BORDER | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32 | WS_VSCROLL);
            0
        }
        WM_COMMAND => {
            command(GetParent(hwnd), (w & 0xffff) as i32, ((w >> 16) & 0xffff) as u16);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_order_has_every_tab_stop_once() {
        for (i, a) in PAGE_ORDER.iter().enumerate() {
            assert!(!PAGE_ORDER[i + 1..].contains(a));
        }
        let e = [true; PAGE_ORDER.len()];
        for &id in PAGE_ORDER {
            let next = clear_mic::navigation::next_id(PAGE_ORDER, &e, Some(id), false);
            assert_eq!(clear_mic::navigation::next_id(PAGE_ORDER, &e, next, true), Some(id));
        }
    }
    #[test]
    fn the_section_row_is_the_first_thing_tab_reaches() {
        assert_eq!(&PAGE_ORDER[..5], &[P_DEV, P_FILTER, P_HUM, P_MUSIC, P_LEVEL]);
    }
}
