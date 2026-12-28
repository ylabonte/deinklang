//! `deinklang-apo-setup`: attaches the voice chain to a microphone as a
//! Windows audio effect, and takes it off again.

use std::process::ExitCode;

fn main() -> ExitCode {
    // Before anything that might load a library.
    if let Err(error) = deinklang_apo_setup::load_from_windows_only() {
        eprintln!("Windows cannot be told where to load libraries from: {error}");
        return ExitCode::from(deinklang_apo_setup::exit_code::FAILED);
    }
    let code = deinklang_apo_setup::run(std::env::args().skip(1), &mut std::io::stdout());
    ExitCode::from(code)
}
