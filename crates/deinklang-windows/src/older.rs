//! What the shared blocks of earlier versions hold that is still worth
//! something: a new effect takes over the settings and the mode of the one it
//! replaces, and an older one that is put back has to be seen to run.
//!
//! Versions 1 and 2 were 128 words long, with one set of settings that was
//! invalid while it was written:
//!
//! | Words | Contents |
//! | --- | --- |
//! | 0..3 | the head, as today |
//! | 8 | sequence counter, odd while somebody writes |
//! | 9 | the mode |
//! | 10..54 | the settings, in the order of [`crate::wire`]; version 1 ended at 51, without the leveller |
//! | 77 | the number of blocks of audio processed |

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::Ordering;

use deinklang_dsp::leveller::LevellerSettings;

use crate::block::{
    AT_MAGIC, AT_VERSION, BYTES, Block, Control, Counter, MAGIC, Mismatch, Mode, VERSION, Words,
    zeroed,
};
use crate::wire;

const WORDS: usize = 128;
const AT_SEQUENCE: usize = 8;
const AT_MODE: usize = 9;
const AT_SETTINGS: usize = 10;
const AT_CALLS: usize = 77;

/// How many bytes tell which version a file is ([`version`]).
pub const HEAD: usize = 4 * (AT_VERSION + 1);

/// The first `limit` bytes of a file, or all of a shorter one. Every local
/// user can write a block and make its file as long as they like, so nobody
/// reads it whole.
pub fn read_start(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let (words, _) = bytes.as_chunks::<4>();
    words.get(at).map(|word| u32::from_le_bytes(*word))
}

/// The version of the block that begins with these bytes, if it is one.
pub fn version(bytes: &[u8]) -> Option<u32> {
    (word(bytes, AT_MAGIC)? == MAGIC)
        .then(|| word(bytes, AT_VERSION))
        .flatten()
}

/// What is wrong with a file of `length` bytes that is shorter than a block
/// of this version, and begins with `head`. That of an older version is not
/// damaged: it is as long as it has to be.
pub fn too_short(head: &[u8], length: u64) -> Mismatch {
    match version(head) {
        Some(version) if version != VERSION => Mismatch::Version(version),
        _ => Mismatch::Short(length),
    }
}

/// How long the block of this version is in bytes, and which of its words
/// counts the blocks of audio. None for a version this program does not know.
pub fn calls(version: u32) -> Option<(usize, usize)> {
    match version {
        1 | 2 => Some((WORDS * 4, AT_CALLS)),
        VERSION => Some((BYTES, Counter::Calls.at())),
        _ => None,
    }
}

/// A file that is as long as a block of this version, as one.
fn in_memory(bytes: &[u8]) -> Box<Words> {
    let words = zeroed();
    for (at, copy) in words.iter().enumerate() {
        copy.store(word(bytes, at).unwrap_or_default(), Ordering::Relaxed);
    }
    words
}

/// What the file of a block tells the object, for this version and those
/// before.
pub fn stored_control(bytes: &[u8]) -> Result<Control, Mismatch> {
    let version = match version(bytes) {
        Some(version @ (1 | 2)) => version,
        _ if bytes.len() < BYTES => return Err(too_short(bytes, bytes.len() as u64)),
        _ => {
            let words = in_memory(bytes);
            let read = Block::attach(&words)?.read_control();
            return read.map(|(_, control)| control).ok_or(Mismatch::NotABlock);
        }
    };
    if bytes.len() < WORDS * 4 {
        return Err(Mismatch::Short(bytes.len() as u64));
    }
    let word = |at: usize| word(bytes, at).unwrap_or_default();
    // Caught while somebody was writing, it holds no set of settings that
    // belong together.
    if word(AT_SEQUENCE) % 2 == 1 {
        return Err(Mismatch::NotABlock);
    }
    let mut settings = wire::decode(&std::array::from_fn(|index| word(AT_SETTINGS + index)));
    if version == 1 {
        // Zeros stand where it would be, and those are a leveller that does
        // nothing once it is switched on.
        settings.leveller = LevellerSettings::default();
    }
    Ok(Control {
        mode: Mode::from_word(word(AT_MODE)),
        original: false,
        settings,
    })
}

/// The mode in the file of a block, also of one of version 1 or 2 whose
/// settings cannot be used. None if the word stands for no mode.
pub fn stored_mode(bytes: &[u8]) -> Option<Mode> {
    match version(bytes)? {
        1 | 2 => Mode::known(word(bytes, AT_MODE)?),
        _ if bytes.len() < BYTES => None,
        _ => Block::attach(&in_memory(bytes)).ok()?.read_mode(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deinklang_dsp::Settings;

    fn control(mode: Mode) -> Control {
        let settings = Settings {
            input_gain_db: 7.5,
            leveller: LevellerSettings {
                enabled: true,
                max_gain_db: 11.0,
                bass_db: 1.5,
            },
            ..Settings::default()
        };
        Control {
            mode,
            original: false,
            settings,
        }
    }

    /// The words of a block of version 1 or 2, as those versions wrote it.
    fn older(version: u32, control: &Control) -> Vec<u32> {
        let mut words = vec![0; 128];
        words[..3].copy_from_slice(&[MAGIC, version, 128]);
        words[8] = 6;
        words[9] = control.mode.word();
        let settings = wire::encode(&control.settings);
        let known = if version == 1 { 41 } else { 44 };
        words[10..10 + known].copy_from_slice(&settings[..known]);
        words
    }

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    fn of_today(control: &Control) -> Vec<u8> {
        let words = zeroed();
        Block::format(&words, control);
        let words = words.iter();
        bytes(
            &words
                .map(|word| word.load(Ordering::Relaxed))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn mode_and_settings_are_read_from_the_file_of_every_version_so_far() {
        for mode in Mode::ALL {
            let control = control(mode);
            for file in [bytes(&older(2, &control)), of_today(&control)] {
                assert_eq!(stored_control(&file), Ok(control));
                assert_eq!(stored_mode(&file), Some(mode));
            }
            // Before there was a leveller: it is as in a new installation.
            let mut without = control;
            without.settings.leveller = LevellerSettings::default();
            let file = bytes(&older(1, &control));
            assert_eq!(stored_control(&file), Ok(without));
            assert_eq!(stored_mode(&file), Some(mode));
        }
    }

    #[test]
    fn the_mode_is_known_for_some_blocks_whose_settings_are_not() {
        for version in [1, 2] {
            let mut words = older(version, &control(Mode::Chain));
            // A writer is half-way.
            words[8] += 1;
            assert_eq!(stored_control(&bytes(&words)), Err(Mismatch::NotABlock));
            assert_eq!(stored_mode(&bytes(&words)), Some(Mode::Chain));
            // No mode this program knows.
            words[9] = 9;
            assert_eq!(stored_mode(&bytes(&words)), None);
            assert_eq!(stored_mode(&bytes(&words[..9])), None);
        }
    }

    #[test]
    fn a_mode_nobody_defined_is_not_known_in_any_version() {
        let words = zeroed();
        let settings = wire::encode(&Settings::default());
        for (mode, known) in [(2, Some(Mode::Chain)), (9, None)] {
            assert!(Block::format(&words, &control(Mode::Probe)).write_words(mode, 0, &settings));
            let today: Vec<_> = words
                .iter()
                .map(|word| word.load(Ordering::Relaxed))
                .collect();
            let mut old = older(2, &control(Mode::Probe));
            old[9] = mode;
            for file in [bytes(&today), bytes(&old)] {
                assert_eq!(stored_mode(&file), known);
                // The effect leaves the audio alone then.
                let goes_by = known.unwrap_or(Mode::Bypass);
                assert_eq!(stored_control(&file).unwrap().mode, goes_by);
            }
        }
        // Settings that are not whole say nothing, not even that.
        let mut damaged = of_today(&control(Mode::Chain));
        damaged[4 * 820] ^= 1;
        assert_eq!(stored_control(&damaged), Err(Mismatch::NotABlock));
        assert_eq!(stored_mode(&damaged), None);
    }

    #[test]
    fn of_a_file_only_as_much_is_read_as_is_asked_for() {
        let path =
            std::env::temp_dir().join(format!("deinklang-older-test-{}.bin", std::process::id()));
        std::fs::write(&path, [1, 2, 3, 4, 5]).unwrap();
        for (limit, read) in [(0, 0), (3, 3), (5, 5), (6, 5)] {
            let start = read_start(&path, limit).unwrap();
            assert_eq!(start, [1, 2, 3, 4, 5][..read], "{limit}");
        }
        std::fs::remove_file(&path).unwrap();
        let missing = read_start(&path, 1).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_file_that_is_no_block_of_a_known_version_holds_nothing() {
        let old = older(2, &control(Mode::Chain));
        let mut later = older(2, &control(Mode::Chain));
        later[1] = VERSION + 1;
        let mut later_and_long = of_today(&control(Mode::Chain));
        later_and_long[4] = VERSION as u8 + 1;
        let today = of_today(&control(Mode::Chain));
        for (file, mismatch) in [
            (vec![], Mismatch::Short(0)),
            (bytes(&old)[1..].to_vec(), Mismatch::Short(511)),
            (bytes(&old)[..511].to_vec(), Mismatch::Short(511)),
            (today[..4_095].to_vec(), Mismatch::Short(4_095)),
            (vec![0; BYTES], Mismatch::NotABlock),
            (bytes(&later), Mismatch::Version(VERSION + 1)),
            (later_and_long, Mismatch::Version(VERSION + 1)),
        ] {
            assert_eq!(stored_control(&file), Err(mismatch));
            if file.len() != 511 {
                assert_eq!(stored_mode(&file), None, "{mismatch}");
            }
        }
    }

    #[test]
    fn a_shorter_block_of_an_older_version_is_not_called_damaged() {
        let old = bytes(&older(2, &control(Mode::Chain)));
        assert_eq!(too_short(&old, 512), Mismatch::Version(2));
        assert_eq!(too_short(&old[..HEAD], 512), Mismatch::Version(2));
        let today = of_today(&control(Mode::Chain));
        assert_eq!(too_short(&today[..100], 100), Mismatch::Short(100));
        assert_eq!(too_short(&[], 0), Mismatch::Short(0));
    }

    #[test]
    fn the_heartbeat_of_every_version_so_far_is_known() {
        assert_eq!(calls(1), Some((512, 77)));
        assert_eq!(calls(2), Some((512, 77)));
        assert_eq!(calls(VERSION), Some((4_096, 141)));
        assert_eq!(calls(VERSION + 1), None);
        assert_eq!(calls(0), None);
    }
}
