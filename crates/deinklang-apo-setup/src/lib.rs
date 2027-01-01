//! The setup of Deinklang's Windows audio effect.
//!
//! Windows has no supported way to put an effect on somebody else's
//! microphone: a driver names its effects in its installation file. What
//! Equalizer APO and others do instead, and what this does, is to write the
//! same registry values by hand. That is delicate: a wrong value takes the
//! microphone's effects, or the microphone, away. So the tool
//!
//! * records every value before it changes it ([`journal`]) and puts
//!   exactly that back on `uninstall`,
//! * checks what can be checked before the first change,
//! * proves that the audio engine runs the effect instead of trusting the
//!   registry ([`selftest`]), and
//! * takes everything back if it does not ([`install`]).
//!
//! What to write where is decided in [`plan`] and carried out against the
//! [`registry::Registry`] trait, so that all of it is tested on any
//! platform against a registry in memory. Only the `win` module, which
//! exists on Windows alone, touches the real machine.
//!
//! The crate is a library as well, for the window: `deinklang-effect` reads
//! with it what is installed ([`place`], [`journal`], [`progress`]), and [`helper`]
//! has the setup work for the window.

pub mod args;
pub mod ending;
pub mod endpoint;
pub mod exit_code;
mod fnv;
pub mod formats;
pub mod helper;
pub mod install;
pub mod journal;
pub mod library;
pub mod lock;
pub mod log;
pub mod mode;
pub mod names;
pub mod paths;
pub mod place;
pub mod plan;
pub mod progress;
pub mod registry;
pub mod replace;
pub mod report;
pub mod retry;
pub mod seen;
pub mod selftest;
pub mod services;
pub mod shared_block;
pub mod text;
#[cfg(windows)]
pub mod win;
pub mod wrap;

#[cfg(windows)]
pub use win::helper::Setup;

use std::io::Write;
use std::path::Path;

use deinklang_dsp::Settings;
use deinklang_service::config::{self, Config, Fault};

use crate::args::{Command, Invocation};

/// The settings the voice chain runs with: those of a Deinklang
/// configuration file, or without one the defaults of the program.
pub fn chain_settings(config: Option<&Path>) -> Result<Settings, String> {
    let config = match config {
        // `load` takes a missing file for a first start; a file somebody
        // names has to be there.
        Some(path) if !path.exists() => return Err(format!("{}: no such file", path.display())),
        Some(path) => Config::load(path).map_err(in_words)?,
        None => Config::default(),
    };
    Ok(config.effective_settings())
}

/// Why a configuration file could not be used, in the one language this
/// tool speaks.
fn in_words(error: config::Error) -> String {
    let file = error.path.display();
    match error.fault {
        Fault::System(words) | Fault::Toml(words) => format!("{file}: {words}"),
        Fault::UnusableNumber(key) => {
            format!("{file}: {key} is not a number that can be used")
        }
        Fault::TooLong(key) => format!("{file}: {key} is too long"),
        Fault::ControlCharacter(key) => format!("{file}: {key} contains a control character"),
    }
}

/// From here on Windows loads libraries for this program from its own
/// directory only. Otherwise it would look next to the program first, which
/// lies in a folder the user can write: whatever is put there under the
/// right name would run with administrator rights. What the program names
/// in its import table is loaded before its first line runs; that this is
/// nothing but Windows' own is checked by `ci/build-windows.sh`.
pub fn load_from_windows_only() -> std::io::Result<()> {
    #[cfg(windows)]
    win::load_from_windows_only()?;
    Ok(())
}

/// How many characters fit on a line of the console this program writes to;
/// none if the output goes anywhere else, where lines stay whole.
pub fn console_width() -> Option<usize> {
    #[cfg(windows)]
    return win::console_width();
    #[cfg(not(windows))]
    None
}

/// Runs the program with the arguments after its name and returns the exit
/// code.
pub fn run(arguments: impl IntoIterator<Item = String>, out: &mut dyn Write) -> u8 {
    let invocation = match args::parse(arguments) {
        Ok(invocation) => invocation,
        Err(reason) => {
            // Nothing to do about a console that is gone.
            let _ = write!(out, "{reason}\n\n{}", text::USAGE);
            return exit_code::MISUSED;
        }
    };
    if invocation.command == Command::Help {
        let _ = write!(out, "{}", text::USAGE);
        return exit_code::DONE;
    }
    on_this_platform(&invocation, out)
}

#[cfg(windows)]
fn on_this_platform(invocation: &Invocation, out: &mut dyn Write) -> u8 {
    win::run(invocation, out)
}

#[cfg(not(windows))]
fn on_this_platform(_invocation: &Invocation, out: &mut dyn Write) -> u8 {
    let _ = writeln!(
        out,
        "This tool sets up an audio effect of Windows and does nothing anywhere else."
    );
    exit_code::FAILED
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::tests::Scratch;
    use deinklang_dsp::{Calibration, Macros};

    fn run_line(line: &str) -> (u8, String) {
        let mut out = Vec::new();
        let code = run(line.split_whitespace().map(str::to_owned), &mut out);
        (code, String::from_utf8(out).unwrap())
    }

    #[test]
    fn help_is_printed_on_request_and_after_a_mistake() {
        for line in ["", "help", "--help"] {
            assert_eq!(run_line(line), (0, text::USAGE.to_owned()));
        }
        let (code, printed) = run_line("instal");
        assert_eq!(code, 2);
        assert!(printed.starts_with("unknown command \"instal\"\n\n"));
        assert!(printed.ends_with(text::USAGE));
    }

    #[cfg(not(windows))]
    #[test]
    fn elsewhere_there_is_nothing_to_say_about_loading_libraries() {
        assert!(load_from_windows_only().is_ok());
    }

    #[cfg(not(windows))]
    #[test]
    fn elsewhere_no_line_is_broken() {
        assert_eq!(console_width(), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn elsewhere_the_tool_says_what_it_is_for() {
        for line in ["list", "uninstall", "install --endpoint 1"] {
            let (code, printed) = run_line(line);
            assert_eq!(code, exit_code::FAILED);
            assert!(printed.contains("Windows"), "{printed}");
        }
    }

    #[test]
    fn the_chain_runs_with_the_program_s_defaults_unless_told_otherwise() {
        let defaults = Macros::default().to_settings(&Calibration::default());
        assert_eq!(chain_settings(None), Ok(defaults));

        // A configuration carried over from the Linux program.
        let scratch = Scratch::new();
        let file = scratch.0.join("config.toml");
        std::fs::write(
            &file,
            "[calibration]\ninput_gain_db = 9.5\n[macros]\ndenoise = 0.0\n",
        )
        .unwrap();
        let settings = chain_settings(Some(&file)).unwrap();
        assert_eq!(settings.input_gain_db, 9.5);
        assert!(!settings.denoise.enabled);
        assert!(settings.limiter.enabled);
        // The leveller is off unless the file turns its control up.
        assert!(!settings.leveller.enabled);
        std::fs::write(&file, "[macros]\nlevelling_db = 12.0\n").unwrap();
        let leveller = chain_settings(Some(&file)).unwrap().leveller;
        assert!(leveller.enabled);
        assert_eq!(leveller.max_gain_db, 12.0);

        let missing = chain_settings(Some(&scratch.0.join("nothing.toml")));
        assert!(missing.unwrap_err().ends_with("nothing.toml: no such file"));
        std::fs::write(&file, "[macros]\ndenoise = \"much\"\n").unwrap();
        let wrong_type = chain_settings(Some(&file)).unwrap_err();
        assert!(wrong_type.contains("config.toml: "), "{wrong_type}");
        assert!(wrong_type.contains("invalid type"), "{wrong_type}");
        std::fs::write(&file, "[macros]\ndenoise = inf\n").unwrap();
        let no_number = chain_settings(Some(&file)).unwrap_err();
        assert!(
            no_number.ends_with("config.toml: macros.denoise is not a number that can be used"),
            "{no_number}"
        );
        // Nothing that could not name a microphone.
        std::fs::write(&file, "input = \"usb\\u0000mic\"\n").unwrap();
        let odd = chain_settings(Some(&file)).unwrap_err();
        assert!(
            odd.ends_with("config.toml: input contains a control character"),
            "{odd}"
        );
        std::fs::write(&file, format!("input = \"{}\"\n", "x".repeat(2000))).unwrap();
        let long = chain_settings(Some(&file)).unwrap_err();
        assert!(long.ends_with("config.toml: input is too long"), "{long}");
    }
}
