//! What the setup came to, as the one number a program can leave behind.
//!
//! Whoever started the setup with administrator rights sees nothing of it
//! but its exit code: the setup itself, which asks for the rights and
//! starts itself anew, and the window ([`crate::helper`]). So these numbers
//! do not change, and new ones are added at the end.
//!
//! 1 is not among them: the Task Manager and `taskkill /F` end a program
//! with it, and a setup that was ended while the sound was off must not be
//! taken for one that failed and cleaned up.

use deinklang_service::attach::{Outcome, Reach};

pub const DONE: u8 = 0;
/// The arguments were not understood; nothing was begun.
pub const MISUSED: u8 = 2;
pub const FAILED: u8 = 20;

/// The exit code for an outcome. [`Reach`] is not in it: that is recorded
/// in the backup, which everybody may read.
pub fn exit_code(outcome: Outcome) -> u8 {
    match outcome {
        Outcome::Done { tested: true, .. } => DONE,
        Outcome::Failed => FAILED,
        Outcome::AlreadyThere => 3,
        Outcome::NothingLoaded { consent: false } => 4,
        Outcome::NothingLoaded { consent: true } => 5,
        Outcome::UndoIncomplete => 6,
        Outcome::SoundNotStarted => 7,
        Outcome::NoSuchMicrophone => 8,
        Outcome::PlaceRefused => 9,
        Outcome::NewerInstalled => 10,
        Outcome::PartMissing => 11,
        Outcome::AlreadyWorking => 12,
        Outcome::MicrophoneDenied => 13,
        Outcome::MicrophoneUnavailable => 14,
        Outcome::WentBack => 15,
        Outcome::Unreadable => 16,
        Outcome::Done { tested: false, .. } => 17,
        Outcome::Declined => 18,
        Outcome::Stopped => 19,
        Outcome::ShutsOut => 21,
        Outcome::OutOfTime { consent: false } => 22,
        Outcome::OutOfTime { consent: true } => 23,
        // What does not start leaves no code. It has one so that there is one
        // for every outcome, and nobody gives the number another meaning.
        Outcome::Blocked => 24,
        Outcome::NotStarted => 25,
        // Nor does what was ended: whoever waited for it finds this out.
        Outcome::CutShort => 26,
        // The setup leaves `FAILED` then, and the backup says the rest
        // ([`crate::helper`]).
        Outcome::RecordKept => 27,
    }
}

/// What an exit code says. Windows has codes of its own for a program that
/// was ended or crashed, and anything unknown means just that.
pub fn outcome(code: u32, reach: Reach) -> Outcome {
    match code {
        0 => Outcome::Done {
            reach,
            tested: true,
        },
        3 => Outcome::AlreadyThere,
        4 => Outcome::NothingLoaded { consent: false },
        5 => Outcome::NothingLoaded { consent: true },
        6 => Outcome::UndoIncomplete,
        7 => Outcome::SoundNotStarted,
        8 => Outcome::NoSuchMicrophone,
        9 => Outcome::PlaceRefused,
        10 => Outcome::NewerInstalled,
        11 => Outcome::PartMissing,
        12 => Outcome::AlreadyWorking,
        13 => Outcome::MicrophoneDenied,
        14 => Outcome::MicrophoneUnavailable,
        15 => Outcome::WentBack,
        16 => Outcome::Unreadable,
        17 => Outcome::Done {
            reach,
            tested: false,
        },
        18 => Outcome::Declined,
        // Misuse is a mistake in whoever put the arguments together.
        2 | 20 => Outcome::Failed,
        21 => Outcome::ShutsOut,
        22 => Outcome::OutOfTime { consent: false },
        23 => Outcome::OutOfTime { consent: true },
        24 => Outcome::Blocked,
        25 => Outcome::NotStarted,
        26 => Outcome::CutShort,
        27 => Outcome::RecordKept,
        _ => Outcome::Stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_stands_for_one_outcome_and_back() {
        for code in (0..=27).filter(|code| ![1, MISUSED].contains(code)) {
            for reach in [Reach::Every, Reach::NotEvery] {
                assert_eq!(exit_code(outcome(code.into(), reach)), code);
            }
        }
    }

    #[test]
    fn a_program_that_was_ended_did_not_say_what_came_of_it() {
        assert_eq!(outcome(MISUSED.into(), Reach::Every), Outcome::Failed);
        // By force, a code of a later setup, a crash (access violation), a
        // console that was closed, a panic.
        for code in [1, 28, 0xC000_0005, 0xC000_013A, 101, u32::MAX] {
            assert_eq!(outcome(code, Reach::Every), Outcome::Stopped, "{code}");
        }
    }

    #[test]
    fn what_was_reached_is_for_the_caller_to_add() {
        assert_eq!(
            outcome(17, Reach::NotEvery),
            Outcome::Done {
                reach: Reach::NotEvery,
                tested: false
            }
        );
        assert_eq!(exit_code(Outcome::FINISHED), DONE);
    }
}
