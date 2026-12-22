//! The heartbeat's resource columns: fixed-size numbers only, never a device name or a window title.
//!
//! Handles, threads and working-set bytes are counts and sizes, so a log can show a leak without carrying
//! anything about what the process is doing. The foreground column is a coarse class (own/other/none) and
//! never an application name: that would be personal data in a file the member may share.
#[repr(C)]
struct MemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
}
#[repr(C)]
struct ThreadEntry {
    size: u32,
    usage: u32,
    thread_id: u32,
    owner_process: u32,
    base_priority: i32,
    delta_priority: i32,
    flags: u32,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut core::ffi::c_void;
    fn GetCurrentProcessId() -> u32;
    fn GetProcessHandleCount(process: *mut core::ffi::c_void, count: *mut u32) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> *mut core::ffi::c_void;
    fn Thread32First(snapshot: *mut core::ffi::c_void, entry: *mut ThreadEntry) -> i32;
    fn Thread32Next(snapshot: *mut core::ffi::c_void, entry: *mut ThreadEntry) -> i32;
    fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
}
#[link(name = "psapi")]
unsafe extern "system" {
    fn GetProcessMemoryInfo(process: *mut core::ffi::c_void, counters: *mut MemoryCounters, cb: u32) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> *mut core::ffi::c_void;
    fn GetWindowThreadProcessId(window: *mut core::ffi::c_void, process: *mut u32) -> u32;
}
/// One heartbeat's worth of resource numbers. Zero means the call failed, and the log says so in the
/// schema rather than pretending the process has no handles.
#[derive(Clone, Copy, Default)]
pub struct Res {
    pub handles: u32,
    pub threads: u32,
    pub ws_bytes: u64,
    pub fg: &'static str,
}
/// Samples the resource columns on its own thread once a second and keeps the last values, so the audio
/// thread only ever reads a few atomics. A Toolhelp snapshot walks every thread on the machine, and that
/// has no business inside a 10 ms audio frame.
pub struct Sampler {
    handles: std::sync::atomic::AtomicU32,
    threads: std::sync::atomic::AtomicU32,
    ws_bytes: std::sync::atomic::AtomicU64,
    fg: std::sync::atomic::AtomicU8,
}
impl Sampler {
    /// Starts the sampler. The thread holds a weak reference, so it stops within a second of the session
    /// dropping the `Arc`.
    pub fn spawn() -> std::sync::Arc<Self> {
        use std::sync::{Arc, Weak, atomic::Ordering};
        let sampler = Arc::new(Self {
            handles: std::sync::atomic::AtomicU32::new(0),
            threads: std::sync::atomic::AtomicU32::new(0),
            ws_bytes: std::sync::atomic::AtomicU64::new(0),
            fg: std::sync::atomic::AtomicU8::new(0),
        });
        let weak: Weak<Self> = Arc::downgrade(&sampler);
        let _ = std::thread::Builder::new().name("resmon".into()).spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let Some(s) = weak.upgrade() else { break };
            let r = sample();
            s.handles.store(r.handles, Ordering::Relaxed);
            s.threads.store(r.threads, Ordering::Relaxed);
            s.ws_bytes.store(r.ws_bytes, Ordering::Relaxed);
            s.fg.store(match r.fg { "own" => 1, "other" => 2, _ => 0 }, Ordering::Relaxed);
        });
        sampler
    }
    /// The last values, read as a few atomics on the audio thread.
    pub fn cached(&self) -> Res {
        use std::sync::atomic::Ordering;
        Res {
            handles: self.handles.load(Ordering::Relaxed),
            threads: self.threads.load(Ordering::Relaxed),
            ws_bytes: self.ws_bytes.load(Ordering::Relaxed),
            fg: match self.fg.load(Ordering::Relaxed) { 1 => "own", 2 => "other", _ => "none" },
        }
    }
}
const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
const INVALID_HANDLE: isize = -1;
pub fn sample() -> Res {
    unsafe {
        let process = GetCurrentProcess();
        let mut handles = 0u32;
        if GetProcessHandleCount(process, &mut handles) == 0 {
            handles = 0;
        }
        let mut counters = MemoryCounters {
            cb: core::mem::size_of::<MemoryCounters>() as u32,
            page_fault_count: 0,
            peak_working_set_size: 0,
            working_set_size: 0,
            quota_peak_paged_pool_usage: 0,
            quota_paged_pool_usage: 0,
            quota_peak_non_paged_pool_usage: 0,
            quota_non_paged_pool_usage: 0,
            pagefile_usage: 0,
            peak_pagefile_usage: 0,
        };
        let mut ws_bytes = 0u64;
        if GetProcessMemoryInfo(process, &mut counters, core::mem::size_of::<MemoryCounters>() as u32) != 0 {
            ws_bytes = counters.working_set_size as u64;
        }
        // Threads: one Toolhelp snapshot per heartbeat, counted for this process only.
        let mut threads = 0u32;
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if !snapshot.is_null() && snapshot as isize != INVALID_HANDLE {
            let mut entry = ThreadEntry {
                size: core::mem::size_of::<ThreadEntry>() as u32,
                usage: 0,
                thread_id: 0,
                owner_process: 0,
                base_priority: 0,
                delta_priority: 0,
                flags: 0,
            };
            let mut ok = Thread32First(snapshot, &mut entry) != 0;
            while ok {
                if entry.owner_process == current_process_id() {
                    threads = threads.saturating_add(1);
                }
                entry.size = core::mem::size_of::<ThreadEntry>() as u32;
                ok = Thread32Next(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
        }
        // Foreground: a coarse class only.
        let window = GetForegroundWindow();
        let fg = if window.is_null() {
            "none"
        } else {
            let mut owner = 0u32;
            GetWindowThreadProcessId(window, &mut owner);
            if owner == current_process_id() {
                "own"
            } else {
                "other"
            }
        };
        Res { handles, threads, ws_bytes, fg }
    }
}
fn current_process_id() -> u32 {
    unsafe { GetCurrentProcessId() }
}
