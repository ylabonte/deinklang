//! The directory under `%ProgramData%` and the files in it, on a real file
//! system: what the setup made is taken again, and what somebody else put
//! in its place is refused.
//!
//! These tests need administrator rights. They make a directory that
//! belongs to the administrators, give files away to another owner and
//! create links, none of which an ordinary account may do. So they are
//! left out by default and run where the tests run as an administrator
//! (the CI machine does): `cargo test -- --include-ignored`.
#![cfg(windows)]

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use deinklang_dsp::Settings;
use deinklang_windows::{Control, Mode, mapping};

/// A path of this test's own that does not exist yet.
fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "deinklang-directory-test-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    path
}

/// What the setup does before it creates anything.
fn as_the_setup() {
    mapping::own_as_administrators().unwrap();
}

fn control() -> Control {
    Control {
        mode: Mode::Probe,
        settings: Settings::default(),
    }
}

/// Makes the account the tests run as the owner, the way an ordinary user
/// is the owner of what they create.
fn give_to_this_account(path: &Path) {
    let account = std::env::var("USERNAME").unwrap();
    let changed = Command::new("icacls")
        .arg(path)
        .args(["/setowner", &account])
        .output()
        .unwrap();
    assert!(changed.status.success(), "{changed:?}");
}

fn assert_refused(result: io::Result<impl Sized>, because: &str) {
    let Err(error) = result else {
        panic!("accepted, but it {because}");
    };
    assert!(error.to_string().contains(because), "{error}");
}

#[test]
#[ignore = "needs administrator rights"]
fn what_the_setup_made_is_taken_again() {
    as_the_setup();
    let directory = scratch("made");
    mapping::secure_directory(&directory).unwrap();
    // It is there now, it is the administrators', and it is accepted.
    mapping::secure_directory(&directory).unwrap();

    let file = directory.join("backup.toml");
    mapping::verify_file(&file).unwrap();
    std::fs::write(&file, "version = 1\n").unwrap();
    mapping::verify_file(&file).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "version = 1\n");

    std::fs::create_dir(directory.join("setup.log")).unwrap();
    assert_refused(
        mapping::verify_file(&directory.join("setup.log")),
        "is a directory where a file has to be",
    );
    assert_refused(
        mapping::secure_directory(&file),
        "is a file where a directory has to be",
    );
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
#[ignore = "needs administrator rights"]
fn what_somebody_without_administrator_rights_made_is_refused() {
    as_the_setup();
    let directory = scratch("foreign");
    std::fs::create_dir(&directory).unwrap();
    give_to_this_account(&directory);
    assert_refused(
        mapping::secure_directory(&directory),
        "without administrator rights",
    );

    // The same for a file in a directory that is in order.
    let directory = scratch("foreign-file");
    mapping::secure_directory(&directory).unwrap();
    let file = directory.join("backup.toml");
    std::fs::write(&file, "version = 1\n").unwrap();
    give_to_this_account(&file);
    assert_refused(mapping::verify_file(&file), "without administrator rights");
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
#[ignore = "needs administrator rights"]
fn a_link_is_not_followed() {
    as_the_setup();
    let real = scratch("real");
    mapping::secure_directory(&real).unwrap();
    let link = scratch("link");
    std::os::windows::fs::symlink_dir(&real, &link).unwrap();
    assert_refused(mapping::secure_directory(&link), "is a link");

    // A link where the block should be: neither read nor written through.
    let target = real.join("target.bin");
    std::fs::write(&target, [0xAB_u8; 600]).unwrap();
    let block = real.join("shared.bin");
    std::os::windows::fs::symlink_file(&target, &block).unwrap();
    assert_refused(mapping::verify_file(&block), "is a link");
    assert_refused(mapping::open(&block), "is a link");
    assert_refused(mapping::open_or_create(&block, &control()), "is a link");
    assert_eq!(std::fs::read(&target).unwrap(), [0xAB_u8; 600]);

    std::fs::remove_dir(&link).unwrap();
    std::fs::remove_dir_all(&real).unwrap();
}
