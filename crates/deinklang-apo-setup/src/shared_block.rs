//! What is wrong with the shared block, and what helps. Without a block it
//! can use the effect knows no mode, and does the 12 dB probe.

use std::io;

use deinklang_windows::block::Trouble;

/// Whether `mode` may make the block anew. Only for an installation that
/// is whole: without one there is no effect to talk to, and what is at the
/// block's place may be anybody's. And only one that is damaged: a missing
/// one takes administrator rights to create, and that of another version
/// may be in use.
pub fn can_be_made_anew(trouble: Trouble, installed: bool) -> bool {
    installed && trouble == Trouble::Damaged
}

/// What `error`, for which the block could not be used, means, and what to
/// do about it. `installed` says whether the backup tells of a whole
/// installation.
pub fn explained(error: &io::Error, installed: bool) -> String {
    let trouble = Trouble::of(error);
    match (trouble, installed) {
        (Trouble::Missing, false) => "there is none, as nothing is installed.".to_owned(),
        (Trouble::Missing, true) => format!(
            "IT IS MISSING. {UNTIL_THEN} Run `uninstall` and then `install`: that makes a new one."
        ),
        (Trouble::Damaged, true) => format!(
            "IT IS DAMAGED ({error}), which a power failure can do. {UNTIL_THEN} \
             `deinklang-apo-setup mode chain` makes it anew and switches to the voice chain."
        ),
        (Trouble::Damaged, false) => {
            format!("damaged ({error}), and nothing is installed. `uninstall` removes it.")
        }
        (Trouble::OtherVersion, _) => format!(
            "IT IS NOT OF THIS VERSION ({error}). Use the setup it was installed with, or run \
             `uninstall` and then `install` with this one."
        ),
        (Trouble::Unreachable, _) => format!(
            "it cannot be opened: {error}. Try again in a terminal that was started as \
             administrator."
        ),
    }
}

const UNTIL_THEN: &str = "\
Until it is there again, the effect turns the microphone down by 12 dB and \
does nothing else.";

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
    use deinklang_windows::block::Mismatch;

    fn error(mismatch: Mismatch) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, mismatch)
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
                can_be_made_anew(trouble, true),
                trouble == Trouble::Damaged,
                "{trouble:?}"
            );
            assert!(!can_be_made_anew(trouble, false), "{trouble:?}");
        }
    }

    #[test]
    fn everything_that_can_be_wrong_with_the_block_comes_with_what_helps() {
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let refused = || io::Error::from(io::ErrorKind::PermissionDenied);
        for (error, installed, helps) in [
            (missing(), true, "Run `uninstall` and then `install`"),
            (
                error(Mismatch::NotABlock),
                true,
                "mode chain` makes it anew",
            ),
            (error(Mismatch::NotABlock), false, "`uninstall` removes it"),
            (
                error(Mismatch::Version(1)),
                true,
                "`uninstall` and then `install`",
            ),
            (error(Mismatch::Version(9)), false, "version 9"),
            (refused(), true, "as administrator"),
            (refused(), false, "as administrator"),
        ] {
            let said = explained(&error, installed);
            assert!(said.contains(helps), "{said}");
            // What the user hears meanwhile, where there is an effect.
            let quiet = matches!(Trouble::of(&error), Trouble::Missing | Trouble::Damaged);
            assert_eq!(said.contains("12 dB"), installed && quiet, "{said}");
        }
        assert_eq!(
            explained(&missing(), false),
            "there is none, as nothing is installed."
        );
        assert!(not_on_the_disk(&io::Error::other("full")).contains("(full)"));
    }
}
