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
