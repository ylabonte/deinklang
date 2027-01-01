//! The program itself, as far as it can be started without touching the
//! machine: it says how it is used, and its exit code says how that went.

use std::process::{Command, Output};

use deinklang_apo_setup::{exit_code, text};

fn setup(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_deinklang-apo-setup"))
        .args(arguments)
        .output()
        .unwrap()
}

#[test]
fn the_program_says_how_it_is_used() {
    let help = setup(&["help"]);
    assert_eq!(help.status.code(), Some(exit_code::DONE.into()));
    assert_eq!(String::from_utf8(help.stdout).unwrap(), text::USAGE);

    let misused = setup(&["instal"]);
    assert_eq!(misused.status.code(), Some(exit_code::MISUSED.into()));
}

/// `list` is the one command that asks for microphones and changes nothing. The
/// others work on what `the_machine_every_command_works_on_can_ask_for_microphones`
/// tests in the library.
#[cfg(windows)]
#[test]
fn the_program_asks_windows_for_the_microphones() {
    let listed = setup(&["list"]);
    let said = String::from_utf8(listed.stdout).unwrap();
    // The machine may have no microphone and no sound, which is another error
    // than "CoInitialize has not been called" (0x800401F0).
    assert!(!said.starts_with("COM: "), "{said}");
    assert!(!said.contains("os error -2147221008"), "{said}");
    let known = [exit_code::DONE, exit_code::FAILED].map(|code| Some(code.into()));
    assert!(known.contains(&listed.status.code()), "{said}");
}
