//! The shared block between two processes: what the setup or the app
//! writes arrives in another process (the audio engine, in real life), and
//! what that one reports comes back.
//!
//! The second process is this test binary again, started with the name of
//! the one test that plays the other side.
#![cfg(windows)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::Ordering;

use deinklang_dsp::leveller::LevellerSettings;
use deinklang_dsp::{Meters, Settings};
use deinklang_windows::block::{BYTES, Counter, Trouble, VERSION};
use deinklang_windows::{Block, Control, Mode, State, mapping};

/// Names the block file for the process that plays the audio engine.
const FILE_VARIABLE: &str = "DEINKLANG_TEST_OTHER_SIDE";

fn settings() -> Settings {
    Settings {
        output_gain_db: -7.5,
        leveller: LevellerSettings {
            enabled: true,
            max_gain_db: 12.5,
            bass_db: 1.5,
        },
        ..Settings::default()
    }
}

#[test]
fn settings_cross_to_another_process_and_its_report_comes_back() {
    let file = std::env::temp_dir().join(format!(
        "deinklang-processes-test-{}.bin",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&file);
    let block = mapping::open_or_create(
        &file,
        &Control {
            mode: Mode::Bypass,
            settings: Settings::default(),
        },
    )
    .unwrap();
    assert_eq!(block.status().counter(Counter::Calls), 0);
    block.write_control(&Control {
        mode: Mode::Chain,
        settings: settings(),
    });

    let mut other = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_other_side_of_the_block", "--nocapture"])
        .env(FILE_VARIABLE, &file)
        .spawn()
        .unwrap();
    let other_process = other.id();
    assert!(other.wait().unwrap().success(), "the other process failed");

    let status = block.status();
    assert_eq!(status.process, other_process);
    assert_ne!(status.process, std::process::id());
    assert_eq!(
        (status.rate, status.channels, status.max_frames),
        (48_000, 2, 480)
    );
    assert_eq!(status.state, State::Chain);
    assert_eq!(status.counter(Counter::Calls), 3);
    assert_eq!(status.counter(Counter::Frames), 1_440);
    assert_eq!(status.error, 0x8000_4005);
    let levels = block.take_levels();
    assert_eq!(levels.input_peak, 0.75);
    assert_eq!(levels.output_peak, 0.5);
    assert_eq!(levels.leveller_db, 9.25);

    // The file is the block: opening it again finds what both wrote.
    let again = mapping::open(&file).unwrap();
    assert_eq!(again.status().counter(Counter::Calls), 3);
    assert_eq!(again.read_control().unwrap().1.mode, Mode::Chain);
    // Windows keeps the file for as long as it is mapped; the temporary
    // directory is cleared by the system.
    let _ = std::fs::remove_file(&file);
}

/// Does nothing as a test of its own; started by the test above, it is
/// the process that receives the settings and reports.
#[test]
fn the_other_side_of_the_block() {
    let Some(file) = std::env::var_os(FILE_VARIABLE) else {
        return;
    };
    // Like the processing object: opens what exists, never creates.
    let block = mapping::open(&PathBuf::from(file)).unwrap();
    let (_, control) = block.read_control().unwrap();
    assert_eq!(control.mode, Mode::Chain);
    assert_eq!(control.settings, settings());

    block.stream_started(std::process::id(), 48_000, 2, 480);
    for _ in 0..3 {
        block.beat(480, State::Chain);
    }
    block.set_error(0x8000_4005);
    block.publish(&Meters {
        input_peak: 0.75,
        output_peak: 0.5,
        leveller_db: 9.25,
        ..Meters::default()
    });
}

#[test]
fn a_file_that_is_not_a_block_is_not_opened_but_replaced_when_asked_to() {
    let file = std::env::temp_dir().join(format!(
        "deinklang-processes-test-{}-other.bin",
        std::process::id()
    ));
    let none = mapping::open(&file).err().unwrap();
    assert_eq!(Trouble::of(&none), Trouble::Missing, "{none}");
    // Too short for a block: refused, and not made longer by looking.
    for length in [0, 100] {
        std::fs::write(&file, vec![0xAB_u8; length]).unwrap();
        let refused = mapping::open(&file).err().unwrap();
        assert_eq!(Trouble::of(&refused), Trouble::Damaged, "{refused}");
        assert_eq!(std::fs::metadata(&file).unwrap().len(), length as u64);
    }
    std::fs::write(&file, vec![0xAB_u8; 600]).unwrap();
    // Refused as often as asked; nothing stays behind that a later try
    // would run into.
    for _ in 0..1_000 {
        assert!(mapping::open(&file).is_err());
    }
    assert_eq!(std::fs::read(&file).unwrap(), vec![0xAB_u8; 600]);

    let control = Control {
        mode: Mode::Probe,
        settings: settings(),
    };
    let block = mapping::open_or_create(&file, &control).unwrap();
    assert_eq!(block.read_control().unwrap().1, control);
    assert_eq!(
        mapping::open(&file).unwrap().read_control().unwrap().1,
        control
    );
    let _ = std::fs::remove_file(&file);
}

#[test]
fn a_damaged_block_is_made_anew_where_it_is_and_no_other_is_touched() {
    // One file for each case: Windows does not let anybody cut a file that
    // is mapped.
    let file = |case: &str| {
        let file = std::env::temp_dir().join(format!(
            "deinklang-processes-test-{}-{case}.bin",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&file);
        file
    };
    let control = Control {
        mode: Mode::Chain,
        settings: settings(),
    };
    let none = file("none");
    let missing = mapping::mend(&none, &control).err().unwrap();
    assert_eq!(Trouble::of(&missing), Trouble::Missing, "{missing}");
    assert!(!none.exists(), "a file is not for this function to create");

    // What a power failure leaves: the file with its length, and zeros.
    // And one that never got its length.
    for (case, left) in [("zeros", vec![0_u8; BYTES]), ("empty", Vec::new())] {
        let file = file(case);
        std::fs::write(&file, left).unwrap();
        let block = mapping::mend(&file, &control).unwrap();
        mapping::save(&file, &block).unwrap();
        assert_eq!(
            mapping::open(&file).unwrap().read_control().unwrap().1,
            control
        );
        // As the bytes of the file and not only in the memory they share.
        let written = std::fs::read(&file).unwrap();
        assert_eq!(written.len(), BYTES);
        assert_ne!(written, vec![0; BYTES]);
        // Whole again: what it holds stays.
        let other = Control {
            mode: Mode::Bypass,
            ..control
        };
        let same = mapping::mend(&file, &other).unwrap();
        assert_eq!(same.read_control().unwrap().1, control);
        let _ = std::fs::remove_file(&file);
    }
}

#[test]
fn the_block_of_another_version_is_left_to_that_version() {
    let file = std::env::temp_dir().join(format!(
        "deinklang-processes-test-{}-version.bin",
        std::process::id()
    ));
    let words = Block::zeroed();
    let _ = Block::format(
        words,
        &Control {
            mode: Mode::Probe,
            settings: settings(),
        },
    );
    let mut bytes: Vec<u8> = words
        .iter()
        .flat_map(|word| word.load(Ordering::Relaxed).to_le_bytes())
        .collect();
    // The version is the second word.
    bytes[4..8].copy_from_slice(&(VERSION + 1).to_le_bytes());
    std::fs::write(&file, &bytes).unwrap();
    let control = Control {
        mode: Mode::Chain,
        settings: settings(),
    };
    for refused in [mapping::open(&file), mapping::mend(&file, &control)] {
        assert_eq!(Trouble::of(&refused.err().unwrap()), Trouble::OtherVersion);
    }
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    let _ = std::fs::remove_file(&file);
}
