#![cfg_attr(windows,windows_subsystem="windows")]
#[cfg(windows)]mod win;

/// `clear-mic --analyze-log <file>` prints a plain summary of one session log. It works on every platform.
/// On Windows the program has no console window, so redirect the output to a file to read it.
fn analyze_log(path: &str, arabic: bool) -> i32 {
    match std::fs::read_to_string(path) {
        Ok(text) => match if arabic { clear_mic::log_analyze::summarize_ar(&text) } else { clear_mic::log_analyze::summarize(&text) } {
            Ok(report) => {
                println!("{report}");
                0
            }
            Err(error) => {
                println!("The log file is damaged: {error}");
                2
            }
        },
        Err(_) => {
            println!("The log file could not be read.");
            1
        }
    }
}

pub fn main() {
    let args: Vec<String> = std::env::args().collect();
    if matches!(args.get(1).map(String::as_str), Some("--analyze-log" | "--analyze-log-ar")) {
        let arabic = args[1] == "--analyze-log-ar";
        let code = match args.get(2) {
            Some(path) => analyze_log(path, arabic),
            None => {
                println!("Usage: clear-mic --analyze-log <file>   (or --analyze-log-ar for Arabic)");
                1
            }
        };
        std::process::exit(code);
    }
    if args.get(1).map(String::as_str) == Some("--selftest") {
        let checks = clear_mic::selftest::run_checks();
        println!("{}", clear_mic::selftest::to_json(&checks));
        std::process::exit(clear_mic::selftest::exit_code(&checks));
    }
    #[cfg(windows)]
    win::main();
    #[cfg(not(windows))]
    eprintln!("Clear Mic GUI requires Windows. Use measure for offline verification.");
}
