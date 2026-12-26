//! `deinklang-apo-setup`: attaches the voice chain to a microphone as a
//! Windows audio effect, and takes it off again.

use std::process::ExitCode;

fn main() -> ExitCode {
    let code = deinklang_apo_setup::run(std::env::args().skip(1), &mut std::io::stdout());
    ExitCode::from(code)
}
