//! Attaching Deinklang to a microphone where that is a step of its own: a
//! change to the whole machine, which takes administrator rights and is
//! made by a helper. This is what the window and such a helper say to each
//! other about it, in words that fit every platform. On Linux there is
//! nothing to attach.

/// What the helper is asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Attach {
        /// The microphone, by the name the system gives it. None where the
        /// platform attaches without one.
        microphone: Option<String>,
        /// Do it anew even if everything seems to be in place, which is
        /// what repairing and updating ask for.
        replace: bool,
        /// The user has agreed to the price of going on without a
        /// signature (on Windows a switch for the whole machine). Never set
        /// without having asked.
        consent: bool,
    },
    Remove,
    /// Only start the system's sound again.
    StartSound,
}

/// How far a job is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The system asks the user for permission.
    Asking,
    Preparing,
    /// The `n`th of `of` ways to attach, counted from 1.
    Trying {
        n: u32,
        of: u32,
    },
    Testing,
    PuttingBack,
}

/// Which programs get the processed voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Every kind of recording the microphone offers was seen to go through
    /// the processing.
    Every,
    /// At least one kind was not, or could not be tested.
    NotEvery,
}

/// What a job came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Attached. `tested` is whether the processing was seen to run. The
    /// other jobs end with [`Outcome::FINISHED`].
    Done {
        reach: Reach,
        tested: bool,
    },
    AlreadyThere,
    /// The user or the system did not grant the rights; nothing changed.
    Declined,
    /// The system did not run the processing, or only in ways that keep some
    /// programs from recording; everything was put back.
    /// `consent` is whether it was allowed to go without a signature.
    NothingLoaded {
        consent: bool,
    },
    /// The new version did not run or could not be installed; the one before
    /// is back in place.
    WentBack,
    /// Not everything could be put back, so the rest stays as well.
    UndoIncomplete,
    /// The system's sound is not running. Said before anything else that
    /// went wrong, and also if the job itself succeeded.
    SoundNotStarted,
    NoSuchMicrophone,
    /// The system does not let the helper record.
    MicrophoneDenied,
    /// Nothing can be tested on the microphone: it is unplugged, switched off,
    /// delivers nothing, or does not open and the system does not say why.
    MicrophoneUnavailable,
    /// The directory the helper keeps its records in is not its own.
    PlaceRefused,
    NewerInstalled,
    /// The helper came without what it is to attach.
    PartMissing,
    /// Another helper is at work.
    AlreadyWorking,
    /// The record of an installation cannot be read.
    Unreadable,
    /// The helper ended without saying what came of it.
    Stopped,
    /// Anything else; the helper's log says what.
    Failed,
}

impl Outcome {
    /// Removing or starting the sound went well: there is nothing to reach
    /// and nothing to test.
    pub const FINISHED: Self = Self::Done {
        reach: Reach::Every,
        tested: true,
    };
}
