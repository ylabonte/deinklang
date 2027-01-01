//! What `mode` does: it writes mode and settings into the shared block of
//! the installed effect, and makes a damaged block anew if it is one this
//! program knows how to make.

use std::io;
use std::path::Path;

use deinklang_windows::block::Trouble;
use deinklang_windows::{Block, Control, Mode};

use crate::journal::Journal;
use crate::shared_block::{self, Installation};
use crate::{chain_settings, text};

/// The shared blocks of the machine, by the names of their files.
pub trait Files {
    type Open: Open;

    /// The block in a file, which stays as it is. Fails if it is not one of
    /// this version.
    fn open(&self, file: &str) -> io::Result<Self::Open>;

    /// Makes a damaged one anew, holding `control`.
    fn mend(&self, file: &str, control: &Control) -> io::Result<Self::Open>;
}

/// A block that is open.
pub trait Open {
    fn block(&self) -> Block<'_>;

    /// Waits until it is on the disk.
    fn save(&self) -> io::Result<()>;

    /// Waits until somebody who looks after the settings has had the time to
    /// put others there ([`shared_block::OVERRULED_WITHIN`]).
    fn let_others_write(&self);
}

/// Sets the mode, with the settings of a configuration file if one is named.
/// Returns whether it stayed, and what to tell the user. The error is the
/// reason why nothing was changed.
pub fn set(
    files: &impl Files,
    backup: &io::Result<Option<Journal>>,
    mode: Mode,
    config: Option<&Path>,
) -> Result<(bool, Vec<String>), String> {
    let file = shared_block::installed_file(backup);
    let (open, made_anew) = match files.open(file) {
        Ok(open) => (open, false),
        Err(error) => {
            let installation = Installation::of(backup);
            let why = |error: &io::Error| {
                format!(
                    "Shared block: {}",
                    shared_block::explained(error, installation, file)
                )
            };
            if !shared_block::can_be_made_anew(Trouble::of(&error), installation, file) {
                return Err(why(&error));
            }
            let control = Control {
                mode,
                original: false,
                settings: chain_settings(config)?,
            };
            let open = files.mend(file, &control).map_err(|error| why(&error))?;
            (open, true)
        }
    };
    let block = open.block();
    // Without a file the chain keeps the settings it has, if it has any.
    let kept = match config {
        None if !made_anew => block.read_control().map(|(_, control)| control.settings),
        _ => None,
    };
    let control = Control {
        mode,
        original: false,
        settings: match kept {
            Some(settings) => settings,
            None => chain_settings(config)?,
        },
    };
    let mut saved = Ok(());
    let set = shared_block::set(block, &control, || {
        saved = open.save();
        open.let_others_write();
    });

    let mut said = Vec::new();
    let stayed = set.is_ok();
    if let Err(why) = set {
        said.push(why.to_owned());
    }
    if let Err(error) = saved {
        said.push(shared_block::not_on_the_disk(&error, stayed));
    }
    if made_anew {
        said.push(shared_block::MADE_ANEW.to_owned());
    }
    if stayed {
        // Otherwise the chain has the settings of whoever overruled this.
        if config.is_none() && kept.is_none() {
            said.push(shared_block::WITH_DEFAULTS.to_owned());
        }
        said.push(text::after_install(mode).to_owned());
    }
    Ok((stayed, said))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::tests::{bare_machine, microphone};
    use crate::journal::tests::Scratch;
    use deinklang_dsp::Settings;
    use deinklang_windows::block::{BYTES, Mismatch, Words, zeroed};
    use deinklang_windows::identity::{BLOCK_FILE, UNNUMBERED_BLOCK_FILE};
    use deinklang_windows::{older, wire};
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::rc::Rc;
    use std::sync::atomic::Ordering;

    type Contents = Rc<RefCell<BTreeMap<String, Vec<u8>>>>;

    /// The files of a machine in memory.
    #[derive(Default)]
    struct Machine {
        files: Contents,
        /// Somebody else writes these as soon as there is time for it.
        others: Option<Control>,
        full_disk: bool,
    }

    struct Mapped {
        name: String,
        words: Box<Words>,
        files: Contents,
        others: Option<Control>,
        full_disk: bool,
    }

    fn unusable(mismatch: Mismatch) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, mismatch)
    }

    fn bytes_of(words: &Words) -> Vec<u8> {
        let words = words.iter().map(|word| word.load(Ordering::Relaxed));
        words.flat_map(u32::to_le_bytes).collect()
    }

    impl Machine {
        fn with(file: &str, holds: &[u8]) -> Self {
            let machine = Self::default();
            let mut files = machine.files.borrow_mut();
            files.insert(file.to_owned(), holds.to_vec());
            drop(files);
            machine
        }

        fn holds(&self, file: &str) -> Option<Control> {
            older::stored_control(self.files.borrow().get(file)?).ok()
        }

        /// The file in the length of a block, whatever it holds.
        fn map(&self, file: &str) -> io::Result<(Mapped, usize)> {
            let files = self.files.borrow();
            let bytes = files.get(file).ok_or(io::ErrorKind::NotFound)?;
            let words = zeroed();
            for (word, four) in words.iter().zip(bytes.as_chunks::<4>().0) {
                word.store(u32::from_le_bytes(*four), Ordering::Relaxed);
            }
            let mapped = Mapped {
                name: file.to_owned(),
                words,
                files: Rc::clone(&self.files),
                others: self.others,
                full_disk: self.full_disk,
            };
            Ok((mapped, bytes.len()))
        }
    }

    // As `deinklang_windows::mapping` does it with files.
    impl Files for Machine {
        type Open = Mapped;

        fn open(&self, file: &str) -> io::Result<Mapped> {
            let (mapped, length) = self.map(file)?;
            if length < BYTES {
                let head = bytes_of(&mapped.words);
                return Err(unusable(older::too_short(&head, length as u64)));
            }
            Block::check(&mapped.words).map_err(unusable)?;
            Ok(mapped)
        }

        fn mend(&self, file: &str, control: &Control) -> io::Result<Mapped> {
            let (mapped, _) = self.map(file)?;
            Block::format(&mapped.words, control);
            let whole = bytes_of(&mapped.words);
            self.files.borrow_mut().insert(file.to_owned(), whole);
            Ok(mapped)
        }
    }

    impl Open for Mapped {
        fn block(&self) -> Block<'_> {
            Block::attach(&self.words).unwrap()
        }

        fn save(&self) -> io::Result<()> {
            if self.full_disk {
                return Err(io::Error::other("full"));
            }
            let mut files = self.files.borrow_mut();
            files.insert(self.name.clone(), bytes_of(&self.words));
            Ok(())
        }

        fn let_others_write(&self) {
            if let Some(others) = &self.others {
                assert!(self.block().write_control(others));
            }
        }
    }

    /// The backup of a whole installation with its block in this file.
    fn installed(file: &str) -> io::Result<Option<Journal>> {
        let scratch = Scratch::new();
        let mut journal =
            Journal::create(&scratch.file(), &microphone().id, "Microphone", None).unwrap();
        journal.finish(&mut bare_machine(), "efx", &[]).unwrap();
        // The first ones did not note the name down.
        journal.backup.block = (file != UNNUMBERED_BLOCK_FILE).then(|| file.to_owned());
        Ok(Some(journal))
    }

    fn control(mode: Mode) -> Control {
        Control {
            mode,
            original: false,
            settings: Settings {
                input_gain_db: 7.5,
                ..Settings::default()
            },
        }
    }

    fn block_with(control: &Control) -> Vec<u8> {
        let words = zeroed();
        Block::format(&words, control);
        bytes_of(&words)
    }

    #[test]
    fn the_mode_changes_and_the_settings_stay() {
        let machine = Machine::with(BLOCK_FILE, &block_with(&control(Mode::Probe)));
        let (stayed, said) = set(&machine, &installed(BLOCK_FILE), Mode::Chain, None).unwrap();
        assert!(stayed);
        assert_eq!(said, [text::after_install(Mode::Chain)]);
        assert_eq!(machine.holds(BLOCK_FILE), Some(control(Mode::Chain)));

        // With those of a file, if one is named.
        let scratch = Scratch::new();
        let config = scratch.0.join("config.toml");
        std::fs::write(&config, "[calibration]\ninput_gain_db = 9.5\n").unwrap();
        let named = set(
            &machine,
            &installed(BLOCK_FILE),
            Mode::Bypass,
            Some(&config),
        );
        assert_eq!(named.unwrap().1, [text::after_install(Mode::Bypass)]);
        let holds = machine.holds(BLOCK_FILE).unwrap();
        assert_eq!(
            (holds.mode, holds.settings.input_gain_db),
            (Mode::Bypass, 9.5)
        );
        // Which has to be there.
        let missing = scratch.0.join("nothing.toml");
        let refused = set(
            &machine,
            &installed(BLOCK_FILE),
            Mode::Chain,
            Some(&missing),
        );
        assert!(refused.unwrap_err().ends_with("no such file"));
        assert_eq!(machine.holds(BLOCK_FILE), Some(holds));
    }

    #[test]
    fn a_damaged_block_of_this_version_is_made_anew() {
        for damaged in [vec![], vec![0; 100], vec![0; BYTES]] {
            let machine = Machine::with(BLOCK_FILE, &damaged);
            let (stayed, said) = set(&machine, &installed(BLOCK_FILE), Mode::Chain, None).unwrap();
            assert!(stayed);
            assert_eq!(
                said,
                [
                    shared_block::MADE_ANEW,
                    shared_block::WITH_DEFAULTS,
                    text::after_install(Mode::Chain)
                ]
            );
            let holds = machine.holds(BLOCK_FILE).unwrap();
            assert_eq!(holds.mode, Mode::Chain);
            assert_eq!(holds.settings, chain_settings(None).unwrap());
        }

        // A block, but the settings in it are not whole.
        let mut spoilt = block_with(&control(Mode::Probe));
        let settings = wire::encode(&control(Mode::Probe).settings);
        let gain = settings[0].to_le_bytes();
        let at = spoilt.windows(4).position(|four| four == gain).unwrap();
        spoilt[at] ^= 1;
        let machine = Machine::with(BLOCK_FILE, &spoilt);
        let (_, said) = set(&machine, &installed(BLOCK_FILE), Mode::Chain, None).unwrap();
        let after = text::after_install(Mode::Chain);
        assert_eq!(said, [shared_block::WITH_DEFAULTS, after]);
    }

    #[test]
    fn the_damaged_block_of_another_version_is_left_to_its_own_setup() {
        for file in [UNNUMBERED_BLOCK_FILE, "shared-2.bin", "shared-4.bin"] {
            for damaged in [vec![], vec![0; 512], vec![0; BYTES], vec![0xAB; BYTES]] {
                let machine = Machine::with(file, &damaged);
                let refused = set(&machine, &installed(file), Mode::Chain, None).unwrap_err();
                let files = machine.files.borrow();
                assert_eq!(files.len(), 1, "{file}");
                assert_eq!(files[file], damaged, "{file}");
                assert!(refused.contains("IT IS DAMAGED"), "{refused}");
                assert!(refused.contains("another version"), "{refused}");
                assert!(refused.contains("the setup it was installed with"));
                // What helps with a block of this version does not here, and
                // the length one has now says nothing about that one.
                assert!(!refused.contains("mode chain"), "{refused}");
                assert!(!refused.contains("4096"), "{refused}");
                assert!(!refused.contains("unprocessed"), "{refused}");
                let quieter = file != "shared-4.bin";
                assert_eq!(refused.contains("12 dB"), quieter, "{refused}");
            }
        }
    }

    #[test]
    fn a_whole_block_of_another_version_is_left_alone_too() {
        let mut older = block_with(&control(Mode::Chain));
        older[4] = 2;
        older.truncate(512);
        let machine = Machine::with("shared-2.bin", &older);
        let refused = set(&machine, &installed("shared-2.bin"), Mode::Chain, None).unwrap_err();
        assert!(refused.contains("layout version 2"), "{refused}");
        assert_eq!(machine.files.borrow()["shared-2.bin"], older);
    }

    #[test]
    fn a_mode_that_did_not_stay_hides_nothing_else_that_went_wrong() {
        let machine = Machine {
            others: Some(control(Mode::Bypass)),
            full_disk: true,
            ..Machine::with(BLOCK_FILE, &[])
        };
        let (stayed, said) = set(&machine, &installed(BLOCK_FILE), Mode::Chain, None).unwrap();
        assert!(!stayed);
        let full = shared_block::not_on_the_disk(&io::Error::other("full"), false);
        assert_eq!(
            said,
            [
                shared_block::OVERRULED,
                full.as_str(),
                shared_block::MADE_ANEW
            ]
        );
        assert!(!full.contains("mode is set"), "{full}");

        let machine = Machine {
            full_disk: true,
            ..Machine::with(BLOCK_FILE, &block_with(&control(Mode::Probe)))
        };
        let (stayed, said) = set(&machine, &installed(BLOCK_FILE), Mode::Chain, None).unwrap();
        assert!(stayed);
        assert!(said[0].contains("The mode is set, but"), "{}", said[0]);
        assert_eq!(said.len(), 2);
    }
}
