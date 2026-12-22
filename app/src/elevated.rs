//! Whether this process runs elevated. A test that makes a file unreadable depends on it: an elevated
//! process ignores the read-only attribute, so the test must skip itself instead of failing.
//!
//! It lives in the library, not in the Windows binary, because the same test is compiled two ways: as
//! part of the binary and as a module included by an integration test, and only a library path resolves
//! in both.

/// True when the current process token is elevated. A failure to ask is reported, never assumed.
#[cfg(windows)]
pub fn is_elevated() -> Result<bool, ()> {
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            let _ = GetLastError();
            return Err(());
        }
        let mut elevation: TOKEN_ELEVATION = zeroed();
        let mut bytes = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut _,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut bytes,
        );
        CloseHandle(token);
        if ok == 0 || bytes != size_of::<TOKEN_ELEVATION>() as u32 {
            return Err(());
        }
        Ok(elevation.TokenIsElevated != 0)
    }
}

/// Not Windows: nothing to ask.
#[cfg(not(windows))]
pub fn is_elevated() -> Result<bool, ()> {
    Ok(false)
}
