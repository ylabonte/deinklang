//! What is wrong with the shared block, and what helps; and writing the
//! settings into it. Without a block it can use the effect passes the audio
//! on as it came.

use std::io;
use std::time::Duration;

use deinklang_windows::block::Trouble;
use deinklang_windows::{Block, Control};

use crate::journal::Journal;
use crate::retry::in_use;

/// What the backup says about the installation. Only if there is no backup
/// is it certain that no microphone has the effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installation {
    Whole,
    /// There is none.
    Nothing,
    /// One that was interrupted, or a removal that was: the effect may be
    /// attached.
    Unfinished,
    /// Not known, because another program has the backup open.
    InUse,
    /// Not known, because the backup cannot be read for another reason.
    Unreadable,
}

impl Installation {
    /// By what loading the backup came to.
    pub fn of(backup: &io::Result<Option<Journal>>) -> Self {
        match backup {
            Ok(Some(journal)) if journal.backup.slot.is_some() => Self::Whole,
            Ok(Some(_)) => Self::Unfinished,
            Ok(None) => Self::Nothing,
            Err(error) if in_use(error) => Self::InUse,
            Err(_) => Self::Unreadable,
        }
    }

    /// Why it is not certain what is installed, and what to do about that.
    fn doubt(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Whole | Self::Nothing => None,
            Self::Unfinished => Some((
                "the installation is not whole",
                "Run `uninstall`: it puts back what was changed.",
            )),
            Self::InUse => Some((
                "whether Deinklang is installed is not known, because another program has the \
                 backup open",
                "Close that program and run `status`: it then says what helps.",
            )),
            Self::Unreadable => Some((
                "whether Deinklang is installed is not known, because the backup cannot be read",
                "Run `uninstall`: it takes everything back, or says what is in the way.",
            )),
        }
    }
}

/// Whether `mode` may make the block anew. Only for an installation that
/// is whole: without one there is no effect to talk to, and what is at the
/// block's place may be anybody's. And only one that is damaged: a missing
/// one takes administrator rights to create, and that of another version
/// may be in use.
pub fn can_be_made_anew(trouble: Trouble, installation: Installation) -> bool {
    installation == Installation::Whole && trouble == Trouble::Damaged
}

/// What `error`, for which the block could not be used, means, and what to
/// do about it.
pub fn explained(error: &io::Error, installation: Installation) -> String {
    let trouble = Trouble::of(error);
    if let Some((doubt, helps)) = installation.doubt() {
        match trouble {
            Trouble::Missing => {
                return format!("IT IS MISSING, and {doubt}. {IF_ATTACHED} {helps}");
            }
            Trouble::Damaged => {
                return format!("IT IS DAMAGED ({error}), and {doubt}. {IF_ATTACHED} {helps}");
            }
            Trouble::OtherVersion | Trouble::Unreachable => {}
        }
    }
    let nothing = installation == Installation::Nothing;
    match (trouble, nothing) {
        (Trouble::Missing, true) => "there is none, as nothing is installed.".to_owned(),
        (Trouble::Missing, false) => {
            format!("IT IS MISSING. {UNTIL_THEN} Run `install`: that makes a new one.")
        }
        (Trouble::Damaged, false) => format!(
            "IT IS DAMAGED ({error}), which a power failure can do. {UNTIL_THEN} \
             `deinklang-apo-setup mode chain` makes it anew and switches to the voice chain."
        ),
        (Trouble::Damaged, true) => {
            format!("damaged ({error}), and nothing is installed. `uninstall` removes it.")
        }
        (Trouble::OtherVersion, _) => format!(
            "IT IS NOT OF THIS VERSION ({error}). Use the setup it was installed with, or run \
             `install` with this one, which replaces the effect."
        ),
        (Trouble::Unreachable, _) => format!(
            "it cannot be opened: {error}. Try again in a terminal that was started as \
             administrator."
        ),
    }
}

const UNTIL_THEN: &str = "\
Until it is there again, the effect passes the microphone on unprocessed.";

const IF_ATTACHED: &str = "\
If the effect is attached to a microphone, it passes it on unprocessed.";

/// Said by `mode` when it made the block anew.
pub const MADE_ANEW: &str = "\
The shared block was damaged, which a power failure can do, and was made \
anew. The effect takes it up when a program next opens the microphone: end \
the recording in programs that are using it now, and start it again.";

/// Added to that when no configuration was named: the settings that were
/// in the block are gone.
pub const WITH_DEFAULTS: &str = "\
The voice chain has its default settings again (`mode chain --config FILE` \
takes others).";

/// How long to wait before looking whether the settings stayed. A Deinklang
/// that runs looks after its own once a second.
pub const OVERRULED_WITHIN: Duration = Duration::from_millis(1_500);

/// Said by `mode` when they did not.
pub const OVERRULED: &str = "\
The mode did not stay: somebody else has written other settings since. A \
Deinklang that is running does that, because the effect goes by what is set in \
it. Change the settings there, or quit it and run this again.";

/// Writes `control` into the block and returns whether it still holds after
/// `wait`.
pub fn set(block: Block, control: &Control, wait: impl FnOnce()) -> bool {
    block.write_control(control);
    // As the effect reads it, which brings numbers into their range.
    let written = block.read_control();
    wait();
    let holds = |read: Option<(u32, Control)>| read.map(|(_, control)| control);
    holds(written).is_some_and(|written| {
        written.mode == control.mode && holds(block.read_control()) == Some(written)
    })
}

/// Said when the mode was set and may not outlive a power failure.
pub fn not_on_the_disk(error: &io::Error) -> String {
    format!(
        "The mode is set, but Windows could not write it to the disk ({error}): after a power \
         failure it may be gone."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::tests::{bare_machine, microphone};
    use crate::journal::{self, tests::Scratch};
    use deinklang_dsp::Settings;
    use deinklang_windows::Mode;
    use deinklang_windows::block::Mismatch;

    fn error(mismatch: Mismatch) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, mismatch)
    }

    #[test]
    fn a_mode_that_somebody_else_overrules_is_not_called_set() {
        let probe = Control {
            mode: Mode::Probe,
            original: false,
            settings: Settings::default(),
        };
        let block = Block::in_memory(&probe);
        // One number is out of its range, and is brought back into it: that
        // is nobody's doing.
        let mut chain = Control {
            mode: Mode::Chain,
            ..probe
        };
        chain.settings.input_gain_db = 1_000.0;
        assert!(set(block, &chain, || {}));
        // Written once more, and the same.
        assert!(set(block, &chain, || block.write_control(&chain)));
        let mut others = chain;
        others.settings.output_gain_db = 3.0;
        for theirs in [probe, others] {
            assert!(!set(block, &chain, || block.write_control(&theirs)));
        }
        assert!(OVERRULED.contains("Deinklang that is running"));
    }

    const DOUBTFUL: [Installation; 3] = [
        Installation::Unfinished,
        Installation::InUse,
        Installation::Unreadable,
    ];

    #[test]
    fn only_a_backup_that_is_not_there_says_that_nothing_is_installed() {
        let scratch = Scratch::new();
        let load = || Installation::of(&Journal::load(&scratch.file()));
        assert_eq!(load(), Installation::Nothing);
        let mut journal =
            Journal::create(&scratch.file(), &microphone().id, "Microphone", None).unwrap();
        assert_eq!(load(), Installation::Unfinished);
        journal.finish(&mut bare_machine(), "efx").unwrap();
        assert_eq!(load(), Installation::Whole);
        // As at the beginning of a removal.
        journal.reopen().unwrap();
        assert_eq!(load(), Installation::Unfinished);
        for file in journal::files(&scratch.file()) {
            std::fs::write(file, "not a backup").unwrap();
        }
        assert_eq!(load(), Installation::Unreadable);
        let busy = Err(io::ErrorKind::ResourceBusy.into());
        assert_eq!(Installation::of(&busy), Installation::InUse);
    }

    #[test]
    fn where_the_effect_may_be_attached_nobody_says_that_nothing_is_installed() {
        for installation in DOUBTFUL {
            for error in [
                io::Error::from(io::ErrorKind::NotFound),
                error(Mismatch::NotABlock),
            ] {
                let said = explained(&error, installation);
                assert!(!said.contains("nothing is installed"), "{said}");
                assert!(said.contains("passes it on unprocessed"), "{said}");
                // Which `mode` would refuse.
                assert!(!said.contains("mode chain"), "{said}");
                let busy = installation == Installation::InUse;
                assert_eq!(said.contains("Close that program"), busy, "{said}");
                assert_eq!(said.contains("Run `uninstall`"), !busy, "{said}");
            }
        }
    }

    #[test]
    fn only_a_damaged_block_of_a_whole_installation_is_made_anew() {
        for trouble in [
            Trouble::Missing,
            Trouble::Damaged,
            Trouble::OtherVersion,
            Trouble::Unreachable,
        ] {
            assert_eq!(
                can_be_made_anew(trouble, Installation::Whole),
                trouble == Trouble::Damaged,
                "{trouble:?}"
            );
            for other in DOUBTFUL.into_iter().chain([Installation::Nothing]) {
                assert!(!can_be_made_anew(trouble, other), "{trouble:?} {other:?}");
            }
        }
    }

    #[test]
    fn everything_that_can_be_wrong_with_the_block_comes_with_what_helps() {
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let refused = || io::Error::from(io::ErrorKind::PermissionDenied);
        for (error, installed, helps) in [
            (missing(), true, "Run `install`"),
            (
                error(Mismatch::NotABlock),
                true,
                "mode chain` makes it anew",
            ),
            (error(Mismatch::NotABlock), false, "`uninstall` removes it"),
            (error(Mismatch::Version(1)), true, "`install` with this one"),
            (error(Mismatch::Version(9)), false, "version 9"),
            (refused(), true, "as administrator"),
            (refused(), false, "as administrator"),
        ] {
            let installation = if installed {
                Installation::Whole
            } else {
                Installation::Nothing
            };
            let said = explained(&error, installation);
            assert!(said.contains(helps), "{said}");
            // What the user hears meanwhile, where there is an effect.
            let unheard = matches!(Trouble::of(&error), Trouble::Missing | Trouble::Damaged);
            assert_eq!(said.contains("unprocessed"), installed && unheard, "{said}");
        }
        assert_eq!(
            explained(&missing(), Installation::Nothing),
            "there is none, as nothing is installed."
        );
        assert!(not_on_the_disk(&io::Error::other("full")).contains("(full)"));
    }
}
