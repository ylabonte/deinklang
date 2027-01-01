//! What is wrong with the shared block, and what helps; and writing the
//! settings into it. Without a block it can use the effect passes the audio
//! on as it came; those of versions 1 and 2 turned it down by 12 dB.

use std::time::Duration;
use std::{fmt, io};

use deinklang_windows::block::{Trouble, VERSION};
use deinklang_windows::identity::{BLOCK_FILE, block_version};
use deinklang_windows::{Block, Control};

use crate::journal::Journal;
use crate::retry::in_use;

/// What the backup says about the installation. Only if there is no backup, or
/// one that says so, is it certain that no microphone has the effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installation {
    Whole,
    /// There is none.
    Nothing,
    /// There is none, and nothing to put back. The backup only stays because
    /// it may hold the only copy of what Windows keeps of the formats.
    FormatsKept,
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
            Ok(Some(journal)) if journal.backup.removed => Self::FormatsKept,
            Ok(Some(_)) => Self::Unfinished,
            Ok(None) => Self::Nothing,
            Err(error) if in_use(error) => Self::InUse,
            Err(_) => Self::Unreadable,
        }
    }

    /// Why it is not certain what is installed, and what to do about that.
    fn doubt(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Whole | Self::Nothing | Self::FormatsKept => None,
            Self::Unfinished => Some((
                "the installation is not whole",
                "The first line of `status` says what helps.",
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

/// The file of the shared block the installed effect works with, which may be
/// that of another version. If it is not known what is installed, the one of
/// this.
pub fn installed_file(backup: &io::Result<Option<Journal>>) -> &str {
    let there = backup.as_ref().ok().and_then(Option::as_ref);
    there.map_or(BLOCK_FILE, |journal| journal.backup.block_file())
}

/// Whether `mode` may make the block in the file of this name anew. Only for
/// an installation that is whole: without one there is no effect to talk to,
/// and what is at the block's place may be anybody's. Only one that is damaged:
/// a missing one takes administrator rights to create, and that of another
/// version may be in use. And only in the file of this version: a damaged block
/// does not say which version it was, and an older effect could not use what
/// this program makes.
pub fn can_be_made_anew(trouble: Trouble, installation: Installation, file: &str) -> bool {
    installation == Installation::Whole && trouble == Trouble::Damaged && file == BLOCK_FILE
}

/// What an effect without a block it can use does with the microphone, as far
/// as this program knows, going by the file of its block.
fn meanwhile(file: &str) -> Option<&'static str> {
    match block_version(file)? {
        VERSION => Some("passes the microphone on unprocessed"),
        ..VERSION => Some("turns the microphone down by 12 dB and does nothing else"),
        _ => None,
    }
}

/// What `error`, for which the block in the file of this name could not be
/// used, means, and what to do about it.
pub fn explained(error: &io::Error, installation: Installation, file: &str) -> String {
    let trouble = Trouble::of(error);
    if let Some((doubt, helps)) = installation.doubt() {
        let what = match trouble {
            Trouble::Missing => Some("IT IS MISSING".to_owned()),
            Trouble::Damaged => Some(damaged(error, file)),
            Trouble::OtherVersion | Trouble::Unreachable => None,
        };
        if let Some(what) = what {
            // Without the backup the version of the effect is not known.
            let does = if installation == Installation::Unfinished {
                meanwhile(file)
            } else {
                Some(
                    "passes the microphone on unprocessed, or turns it down by 12 dB if it is an older one",
                )
            };
            let attached = does.map_or(String::new(), |does| {
                format!(" If the effect is attached to a microphone, it {does}.")
            });
            return format!("{what}, and {doubt}.{attached} {helps}");
        }
    }
    let until_then = meanwhile(file).map_or(String::new(), |does| {
        format!(" Until it is there again, the effect {does}.")
    });
    let nothing = matches!(
        installation,
        Installation::Nothing | Installation::FormatsKept
    );
    let ours = file == BLOCK_FILE;
    match trouble {
        Trouble::Missing if nothing => "there is none, as nothing is installed.".to_owned(),
        Trouble::Missing if ours => {
            format!("IT IS MISSING.{until_then} Run `install`: that makes a new one.")
        }
        Trouble::Damaged if nothing => {
            format!("damaged ({error}), and nothing is installed. `uninstall` removes it.")
        }
        Trouble::Damaged if ours => format!(
            "{}, which a power failure can do.{until_then} `deinklang-apo-setup mode chain` makes \
             it anew and switches to the voice chain.",
            damaged(error, file)
        ),
        Trouble::Missing => {
            format!(
                "IT IS MISSING, and it belongs to another version ({file}).{until_then} {ITS_OWN}"
            )
        }
        Trouble::Damaged => format!(
            "{}, which a power failure can do, and it belongs to another version \
             ({file}).{until_then} {ITS_OWN}",
            damaged(error, file)
        ),
        Trouble::OtherVersion => format!("IT IS NOT OF THIS VERSION ({error}). {ITS_OWN}"),
        Trouble::Unreachable => format!(
            "it cannot be opened: {error}. Try again in a terminal that was started as \
             administrator."
        ),
    }
}

/// That the block is damaged, and how as far as that says anything: what is
/// wrong with it is told by how a block of this version has to be.
fn damaged(error: &io::Error, file: &str) -> String {
    if file == BLOCK_FILE {
        format!("IT IS DAMAGED ({error})")
    } else {
        "IT IS DAMAGED".to_owned()
    }
}

const ITS_OWN: &str = "\
Use the setup it was installed with, or run `install` with this one, which \
replaces the effect.";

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
What was set did not stay: somebody else has written other settings at the same \
time or since. A Deinklang that is running does that, because the effect goes \
by what is set in it. Change the settings there, or quit it and run this again.";

/// Said by `mode` when they were not written, because others never let it get
/// that far.
pub const NOT_WRITTEN: &str = "\
What was set did not get into the shared block: other programs kept writing \
settings, until this one gave up. Quit a Deinklang that is running, and run \
this again.";

/// Why `install` does not go on with a block it could not write to.
const KEPT_OUT: &str = "other programs kept writing settings, until this one gave up";

/// Why the settings of an installation are not safely in its block.
#[derive(Debug)]
pub enum NotPrepared {
    /// They are not in the block: it goes by whatever is in there.
    NotWritten(io::Error),
    /// They are in force, but a power failure may cost them.
    NotOnTheDisk(io::Error),
}

impl fmt::Display for NotPrepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotWritten(error) => error.fmt(f),
            Self::NotOnTheDisk(error) => write!(f, "written, but not to the disk: {error}"),
        }
    }
}

impl From<NotPrepared> for io::Error {
    fn from(why: NotPrepared) -> Self {
        match why {
            NotPrepared::NotWritten(error) | NotPrepared::NotOnTheDisk(error) => error,
        }
    }
}

/// Gets the settings of an installation into its block and onto the disk.
/// `write` returns whether they got through ([`Block::write_control`]).
///
/// `save` comes before the installation counts as done: Windows would leave
/// the block in memory for minutes, and a power failure in them would leave a
/// file of zeros.
pub fn prepare(
    write: impl FnOnce() -> bool,
    save: impl FnOnce() -> io::Result<()>,
) -> Result<(), NotPrepared> {
    if !write() {
        return Err(NotPrepared::NotWritten(io::Error::other(KEPT_OUT)));
    }
    save().map_err(NotPrepared::NotOnTheDisk)
}

/// Writes `control` into the block. The error says why it is not what holds
/// after `wait`.
pub fn set(block: Block, control: &Control, wait: impl FnOnce()) -> Result<(), &'static str> {
    let written = block.write_control(control);
    wait();
    holds(block, control, written)
}

/// Whether the block holds `control`, whatever became of writing it. What it
/// held right after that says nothing: others may have been quicker.
fn holds(block: Block, control: &Control, written: bool) -> Result<(), &'static str> {
    match block.read_control() {
        Some((_, read)) if read == control.as_read() => Ok(()),
        _ if written => Err(OVERRULED),
        _ => Err(NOT_WRITTEN),
    }
}

/// Said when what `mode` wrote may not outlive a power failure, whether the
/// mode stayed or not.
pub fn not_on_the_disk(error: &io::Error, stayed: bool) -> String {
    let what = if stayed {
        "The mode is set, but Windows could not write it to the disk"
    } else {
        "Windows could not write the shared block to the disk either"
    };
    format!("{what} ({error}): after a power failure it may be gone.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::tests::{bare_machine, microphone};
    use crate::journal::{self, tests::Scratch};
    use deinklang_dsp::Settings;
    use deinklang_windows::Mode;
    use deinklang_windows::block::Mismatch;
    use deinklang_windows::identity::UNNUMBERED_BLOCK_FILE;
    use std::cell::Cell;
    use std::sync::Barrier;

    #[test]
    fn an_installation_does_not_go_on_without_its_settings() {
        let saved = Cell::new(0);
        let save = || {
            saved.set(saved.get() + 1);
            Ok(())
        };
        let kept_out = prepare(|| false, save).unwrap_err();
        assert!(matches!(&kept_out, NotPrepared::NotWritten(_)));
        assert_eq!(kept_out.to_string(), KEPT_OUT);
        assert_eq!(io::Error::from(kept_out).to_string(), KEPT_OUT);
        assert_eq!(saved.get(), 0);
        prepare(|| true, save).unwrap();
        assert_eq!(saved.get(), 1);
        let full = prepare(|| true, || Err(io::Error::other("full"))).unwrap_err();
        assert!(matches!(&full, NotPrepared::NotOnTheDisk(_)));
        assert_eq!(full.to_string(), "written, but not to the disk: full");
        assert_eq!(io::Error::from(full).to_string(), "full");
    }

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
        assert_eq!(set(block, &chain, || {}), Ok(()));
        // Written once more, and the same.
        let again = || assert!(block.write_control(&chain));
        assert_eq!(set(block, &chain, again), Ok(()));
        let mut others = chain;
        others.settings.output_gain_db = 3.0;
        for theirs in [probe, others] {
            let overrule = || assert!(block.write_control(&theirs));
            assert_eq!(set(block, &chain, overrule), Err(OVERRULED));
            // If they were not written, it says that. Unless they are there
            // all the same: it may have given up right after the last step.
            assert_eq!(holds(block, &chain, false), Err(NOT_WRITTEN));
            assert_eq!(holds(block, &theirs, false), Ok(()));
        }
        assert!(OVERRULED.contains("Deinklang that is running"));
    }

    #[test]
    fn of_two_that_set_something_at_once_only_one_is_told_that_it_did() {
        // The same mode with other settings, which is easily overlooked.
        let chain = |gain: f32| Control {
            mode: Mode::Chain,
            original: false,
            settings: Settings {
                input_gain_db: gain,
                ..Settings::default()
            },
        };
        let block = Block::in_memory(&chain(0.0));
        let both = Barrier::new(2);
        let setter = |gain: f32| {
            let both = &both;
            move || -> Vec<bool> {
                (0..5_000)
                    .map(|_| {
                        both.wait();
                        let set = set(block, &chain(gain), || {
                            both.wait();
                        });
                        // Before anybody writes again.
                        both.wait();
                        set.is_ok()
                    })
                    .collect()
            }
        };
        let (one, other) = std::thread::scope(|scope| {
            let one = scope.spawn(setter(1.0));
            let other = scope.spawn(setter(2.0));
            (one.join().unwrap(), other.join().unwrap())
        });
        for (round, (one, other)) in one.into_iter().zip(other).enumerate() {
            assert_ne!(one, other, "round {round}");
        }
    }

    const DOUBTFUL: [Installation; 3] = [
        Installation::Unfinished,
        Installation::InUse,
        Installation::Unreadable,
    ];

    #[test]
    fn only_no_backup_or_one_that_says_so_means_that_nothing_is_installed() {
        let scratch = Scratch::new();
        let load = || Installation::of(&Journal::load(&scratch.file()));
        assert_eq!(load(), Installation::Nothing);
        let mut journal =
            Journal::create(&scratch.file(), &microphone().id, "Microphone", None).unwrap();
        assert_eq!(load(), Installation::Unfinished);
        journal.finish(&mut bare_machine(), "efx", &[]).unwrap();
        assert_eq!(load(), Installation::Whole);
        // As at the beginning of a removal.
        journal.abandon().unwrap();
        assert_eq!(load(), Installation::Unfinished);
        // And at the end of one that keeps the file for the formats.
        journal.keep_for_formats(&[]);
        assert_eq!(load(), Installation::FormatsKept);
        // Another removal has nothing to take back, and an installation has.
        journal.abandon().unwrap();
        assert_eq!(load(), Installation::FormatsKept);
        journal.renew(&microphone().id, "Microphone", None).unwrap();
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
                let said = explained(&error, installation, BLOCK_FILE);
                assert!(!said.contains("nothing is installed"), "{said}");
                assert!(said.contains("microphone on unprocessed"), "{said}");
                // Only the backup says which version it is.
                let sure = installation == Installation::Unfinished;
                assert_eq!(!said.contains("12 dB if it is an older one"), sure);
                // Which `mode` would refuse.
                assert!(!said.contains("mode chain"), "{said}");
                let busy = installation == Installation::InUse;
                assert_eq!(said.contains("Close that program"), busy, "{said}");
                // There it may cost an older installation that is kept.
                let unfinished = installation == Installation::Unfinished;
                let uninstall = said.contains("Run `uninstall`");
                assert_eq!(uninstall, !busy && !unfinished, "{said}");
                assert_eq!(
                    said.contains("first line of `status`"),
                    unfinished,
                    "{said}"
                );
            }
        }
    }

    #[test]
    fn what_an_effect_does_without_its_block_is_said_by_its_version() {
        let missing = io::Error::from(io::ErrorKind::NotFound);
        for (file, does) in [
            (BLOCK_FILE, Some("on unprocessed")),
            ("shared-2.bin", Some("down by 12 dB")),
            (UNNUMBERED_BLOCK_FILE, Some("down by 12 dB")),
            ("shared-4.bin", None),
        ] {
            for error in [&missing, &error(Mismatch::Short(0))] {
                for (installation, begins) in [
                    (Installation::Whole, "Until it is there again"),
                    (Installation::Unfinished, "If the effect is attached"),
                ] {
                    let said = explained(error, installation, file);
                    assert_eq!(said.contains(begins), does.is_some(), "{said}");
                    for effect in ["on unprocessed", "down by 12 dB"] {
                        assert_eq!(said.contains(effect), does == Some(effect), "{said}");
                    }
                    assert_eq!(
                        said.contains("0 bytes"),
                        file == BLOCK_FILE && error.kind() != io::ErrorKind::NotFound,
                        "{said}"
                    );
                    assert!(!said.contains("  "), "{said}");
                }
            }
            // Of another version, the file is named, and who can help.
            let said = explained(&missing, Installation::Whole, file);
            assert_eq!(
                said.contains("the setup it was installed with"),
                file != BLOCK_FILE
            );
            assert_eq!(said.contains(file), file != BLOCK_FILE, "{said}");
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
                can_be_made_anew(trouble, Installation::Whole, BLOCK_FILE),
                trouble == Trouble::Damaged,
                "{trouble:?}"
            );
            for file in [UNNUMBERED_BLOCK_FILE, "shared-2.bin", "shared-4.bin"] {
                assert!(!can_be_made_anew(trouble, Installation::Whole, file));
            }
            let without = [Installation::Nothing, Installation::FormatsKept];
            for other in DOUBTFUL.into_iter().chain(without) {
                assert!(
                    !can_be_made_anew(trouble, other, BLOCK_FILE),
                    "{trouble:?} {other:?}"
                );
            }
        }
    }

    #[test]
    fn a_block_that_is_there_is_explained_whatever_the_backup_says() {
        // What is wrong is known then, and is not hidden behind the doubt.
        for installation in DOUBTFUL {
            for (error, says) in [
                (error(Mismatch::Version(9)), "NOT OF THIS VERSION"),
                (io::ErrorKind::PermissionDenied.into(), "cannot be opened"),
            ] {
                let said = explained(&error, installation, BLOCK_FILE);
                assert!(said.contains(says), "{said}");
                let (doubt, _) = installation.doubt().unwrap();
                assert!(!said.contains(doubt), "{said}");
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
            let said = explained(&error, installation, BLOCK_FILE);
            assert!(said.contains(helps), "{said}");
            // What the user hears meanwhile, where there is an effect.
            let unheard = matches!(Trouble::of(&error), Trouble::Missing | Trouble::Damaged);
            assert_eq!(said.contains("unprocessed"), installed && unheard, "{said}");
        }
        for nothing in [Installation::Nothing, Installation::FormatsKept] {
            assert_eq!(
                explained(&missing(), nothing, BLOCK_FILE),
                "there is none, as nothing is installed."
            );
        }
        assert!(not_on_the_disk(&io::Error::other("full"), true).contains("(full)"));
    }
}
