//! Pure rules for "start with Windows": the Run-key command text and the Task Manager
//! "StartupApproved" flag. The Windows code reads and writes the registry; these rules are tested on every platform.

/// Name of the value under the Run key.
pub const RUN_VALUE: &str = "ClearMic";
/// Argument that makes the program start hidden in the tray.
pub const TRAY_ARGUMENT: &str = "--tray";
/// Bytes read from the StartupApproved value. Windows writes 12 bytes; 32 leaves room.
pub const APPROVED_BYTES: usize = 32;
/// Bit 0 of the first byte set means Task Manager has disabled the entry.
pub const APPROVED_DISABLED_BIT: u8 = 0x01;

/// The exact command stored under the Run key: the program path in quotes, then the tray argument.
pub fn run_command(exe_path: &str) -> String {
    format!("\"{exe_path}\" {TRAY_ARGUMENT}")
}

/// True when a stored Run value is ours. Registry strings may end with NUL characters; case is ignored, as in Windows paths.
pub fn run_value_matches(stored: &str, exe_path: &str) -> bool {
    stored.trim_end_matches('\0').eq_ignore_ascii_case(&run_command(exe_path))
}

/// True when the StartupApproved data says Task Manager disabled the entry. Empty data means no decision was recorded.
pub fn approved_disabled(data: &[u8]) -> bool {
    matches!(data.first(), Some(first) if first & APPROVED_DISABLED_BIT == APPROVED_DISABLED_BIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_quotes_a_path_with_spaces_and_brackets() {
        let path = r"C:\Program Files (x86)\Clear Mic\clear-mic.exe";
        assert_eq!(run_command(path), format!("\"{path}\" --tray"));
    }

    #[test]
    fn stored_value_matches_ignoring_case_and_trailing_nul() {
        let path = r"C:\Apps\Clear Mic\clear-mic.exe";
        let stored = format!("{}\0\0", run_command(path).to_uppercase());
        assert!(run_value_matches(&stored, path));
    }

    #[test]
    fn a_different_program_or_missing_argument_does_not_match() {
        let path = r"C:\Apps\Clear Mic\clear-mic.exe";
        assert!(!run_value_matches(&format!("\"{path}\""), path));
        assert!(!run_value_matches(r#""C:\Old\clear-mic.exe" --tray"#, path));
        assert!(!run_value_matches("", path));
    }

    #[test]
    fn approved_flag_bit_zero_means_disabled() {
        assert!(!approved_disabled(&[]));
        assert!(!approved_disabled(&[0x02, 0, 0]));
        assert!(!approved_disabled(&[0x00]));
        assert!(approved_disabled(&[0x03, 0, 0]));
        assert!(approved_disabled(&[0x01]));
    }
}
