//! What the window offers to do about the state of the processing, and what
//! after a job has ended: the one place that decides which button there is.
//! Nothing here draws, asks the system or has words for the user, and all of
//! it is a table, so that a new state or outcome does not compile until it has
//! its row.
//!
//! An [`Offer`] follows from the [`AudioState`]: at most one [`Remedy`], and
//! whether the microphone can be changed or the processing be taken off it. A
//! remedy that is work for the helper has an [`Errand`], and that becomes a
//! [`Job`]. What came of the job is [`Ended`], from which the [`Step`]s follow
//! that make sense then.

use super::{Job, Outcome, Warning};
use crate::proto::{AudioState, ProcessorTrouble, Trouble, Unread};

/// Why the helper is sent, in the user's terms. Several of them are the same
/// job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errand {
    /// Put the processing on a microphone for the first time.
    SetUp,
    /// Put it on another microphone.
    Move,
    /// Put this version in the place of an older one.
    Update,
    /// Put anew what is there and not in order.
    Repair,
    Remove,
    StartSound,
}

/// What helps in a state, for a button next to the sentence that says what is
/// wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remedy {
    SetUp,
    Update,
    Repair,
    /// Choose another microphone.
    Choose,
    StartSound,
    /// The system's own page with the settings of the microphone.
    SoundSettings,
    /// The system's own page on which programs may use the microphone.
    PrivacySettings,
    /// The folder with the helper's log ([`super::Attacher::folder`]).
    Folder,
}

impl Remedy {
    /// The errand behind it, if it takes the helper.
    pub const fn errand(self) -> Option<Errand> {
        match self {
            Self::SetUp => Some(Errand::SetUp),
            Self::Update => Some(Errand::Update),
            Self::Repair => Some(Errand::Repair),
            Self::Choose => Some(Errand::Move),
            Self::StartSound => Some(Errand::StartSound),
            Self::SoundSettings | Self::PrivacySettings | Self::Folder => None,
        }
    }
}

/// What can be done in a state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub remedy: Option<Remedy>,
    /// Whether the processing can be put on another microphone. In no state
    /// yet: the window has no page for it.
    pub moves: bool,
    /// Whether it can be taken off the microphone.
    pub removes: bool,
}

impl Offer {
    const NOTHING: Self = Self {
        remedy: None,
        moves: false,
        removes: false,
    };

    const fn remedy(remedy: Remedy) -> Self {
        Self {
            remedy: Some(remedy),
            ..Self::NOTHING
        }
    }

    const fn and_removal(self) -> Self {
        Self {
            removes: true,
            ..self
        }
    }

    /// The same once an update or a repair has ended in the very state it
    /// began in: another one would do no better, and stop the sound of the
    /// machine for it. Whoever begins the jobs has to remember that state.
    #[must_use]
    pub const fn in_vain(self) -> Self {
        match self.remedy {
            Some(Remedy::Update | Remedy::Repair) => Self {
                remedy: Some(Remedy::Folder),
                ..self
            },
            _ => self,
        }
    }
}

/// What to offer in `state`.
///
/// Four troubles have no remedy here yet although there will be one: an older
/// version, processing that is switched off or does not run, and a microphone
/// that is gone. Until then the sentence that goes with them says what helps.
pub const fn offer(state: &AudioState) -> Offer {
    use ProcessorTrouble::*;
    let trouble = match state {
        AudioState::NotAttached => return Offer::remedy(Remedy::SetUp),
        // The next look tells, or a setup is at work: a second one would be
        // turned away.
        AudioState::Connecting | AudioState::SettingUp(_) => return Offer::NOTHING,
        AudioState::Ready | AudioState::Running => return Offer::NOTHING.and_removal(),
        AudioState::Failed(Trouble::Engine(_)) => return Offer::NOTHING,
        AudioState::Failed(Trouble::Processor(trouble)) => trouble,
    };
    match trouble {
        Incomplete | HalfReplaced => Offer::remedy(Remedy::Repair).and_removal(),
        // Whatever is installed can only be judged once there is sound.
        SoundOff => Offer::remedy(Remedy::StartSound),
        AccessDenied => Offer::remedy(Remedy::PrivacySettings).and_removal(),
        WrongRate(_) => Offer::remedy(Remedy::SoundSettings).and_removal(),
        // The helper does nothing without its record, not even a removal.
        Unreadable(Unread::Damaged | Unread::Foreign) => Offer::remedy(Remedy::Folder),
        Unreadable(Unread::InUse | Unread::Newer) => Offer::NOTHING,
        // The helper puts nothing older in its place, but takes it off.
        Newer => Offer::NOTHING.and_removal(),
        Outdated | SwitchedOff | NotRunning | MicrophoneGone => Offer::NOTHING.and_removal(),
        Faulted | ExclusiveUse | OutOfReach(_) | System(_) => Offer::NOTHING.and_removal(),
        // The processing is theirs as well, and they are using it.
        OtherUser => Offer::NOTHING,
    }
}

/// The job for an errand. `chosen` is the microphone the user picked, by the
/// name the system gives it, and counts only where one is to be picked:
/// what is updated or repaired is the one of the helper's own record, whatever
/// the window believes that to be. None if a microphone has to be picked and
/// was not; without a name the helper would take that of the record.
pub fn job(errand: Errand, chosen: Option<&str>, consent: bool) -> Option<Job> {
    let microphone = match errand {
        Errand::SetUp | Errand::Move => Some(chosen?.to_owned()),
        Errand::Update | Errand::Repair => None,
        Errand::Remove => return Some(Job::Remove),
        Errand::StartSound => return Some(Job::StartSound),
    };
    Some(Job::Attach {
        microphone,
        consent,
    })
}

/// What it takes to do once more what a job for `errand` was to do, now that
/// things are as `state` says. An update and a repair go by the helper's own
/// record. If such a job has taken everything back, there is none any more, and
/// the helper would not know which microphone is meant: it has to be set up from
/// the beginning, by its name.
pub const fn once_more(errand: Errand, state: &AudioState) -> Errand {
    match (errand, state) {
        (Errand::Update | Errand::Repair, AudioState::NotAttached) => Errand::SetUp,
        _ => errand,
    }
}

/// A way on after a job has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The same errand, with the same microphone and consent, as far as that is
    /// still possible ([`once_more`]).
    Again,
    /// The question whether to do without a signature, and then the same as
    /// [`Self::Again`] with that consent.
    Unsigned,
    /// Back to the choice of the microphone.
    Choose,
    /// Measure the voice: the processing runs for the first time.
    Calibrate,
    /// The folder with the window's own log. The helper could not use its
    /// own or was never started, so that says nothing.
    OwnLog,
    Remedy(Remedy),
}

impl Step {
    /// The errand this step can lead to, after a job for `errand`.
    fn begins(self, errand: Errand) -> Option<Errand> {
        match self {
            Self::Again | Self::Unsigned => Some(errand),
            Self::Choose => Some(Errand::Move),
            Self::Remedy(remedy) => remedy.errand(),
            Self::Calibrate | Self::OwnLog => None,
        }
    }
}

/// A job that is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    pub errand: Errand,
    pub outcome: Outcome,
    /// Whether the job before it was the same errand and ended the same way.
    pub repeated: bool,
    /// Whether the helper had kept its record already when this one began
    /// ([`Outcome::RecordKept`]). Whoever begins the jobs has to remember that:
    /// neither the state nor the outcome of a second try tells.
    pub kept: bool,
}

impl Ended {
    /// Whether this leaves the machine without sound, as far as the helper can
    /// tell: it was to start that and did not say that it has, or found it off
    /// after another job.
    pub const fn lacks_sound(&self) -> bool {
        match self.outcome {
            Outcome::Done { .. } | Outcome::AlreadyThere => false,
            Outcome::SoundNotStarted | Outcome::CutShort => true,
            _ => matches!(self.errand, Errand::StartSound),
        }
    }

    /// Whether the record was kept, by this removal or by one before it, and
    /// nothing speaks against that it still is: what the next try has to know
    /// ([`Self::kept`]), also if it is begun while the state does not tell what is
    /// in place, as without sound. One that came to nothing changes nothing, and
    /// one that is done has given the record up. In very rare cases such a one
    /// does not say that it is done, because the sound went off or the helper was
    /// ended right after it: then this is wrong, and another try finds nothing
    /// left to look at.
    pub const fn has_kept(&self, state: &AudioState) -> bool {
        let done = matches!(self.outcome, Outcome::Done { .. } | Outcome::AlreadyThere);
        (self.kept || matches!(self.outcome, Outcome::RecordKept))
            && matches!(self.errand, Errand::Remove)
            && !offer(state).removes
            && !done
    }

    /// Whether the processing is seen to be off and the record is kept all the
    /// same, so that another removal looks once more. While there is no sound no
    /// microphone can be looked at, and that comes first.
    pub const fn keeps_record(&self, state: &AudioState) -> bool {
        self.has_kept(state) && matches!(state, AudioState::NotAttached) && !self.lacks_sound()
    }

    /// What it comes to once there is sound after all ([`tells_of_sound`]),
    /// whoever has started it: the same as if the helper had. Why it did not
    /// matters to nobody any more, and there is nothing left to try again. Only
    /// a job that was cut short and was for something else still is, and so is a
    /// record that was kept before the job.
    #[must_use]
    pub const fn with_sound(self) -> Self {
        if matches!(self.outcome, Outcome::CutShort) && !matches!(self.errand, Errand::StartSound) {
            return Self {
                outcome: Outcome::Stopped,
                ..self
            };
        }
        if self.kept && matches!(self.errand, Errand::Remove) {
            return Self {
                outcome: Outcome::RecordKept,
                ..self
            };
        }
        Self {
            errand: Errand::StartSound,
            outcome: Outcome::FINISHED,
            repeated: false,
            kept: false,
        }
    }
}

/// Whether the system's sound runs for certain in `state`. Most states are told
/// only while it does; those that go before it, and those that pass by, say
/// nothing about it.
pub const fn tells_of_sound(state: &AudioState) -> bool {
    use ProcessorTrouble::*;
    match state {
        AudioState::NotAttached | AudioState::Ready | AudioState::Running => true,
        AudioState::Connecting | AudioState::SettingUp(_) => false,
        AudioState::Failed(Trouble::Engine(_)) => false,
        AudioState::Failed(Trouble::Processor(trouble)) => match trouble {
            SoundOff | Incomplete | HalfReplaced | OtherUser => false,
            Outdated | Newer | SwitchedOff | NotRunning | MicrophoneGone => true,
            AccessDenied | WrongRate(_) | Unreadable(_) => true,
            Faulted | ExclusiveUse | OutOfReach(_) | System(_) => true,
        },
    }
}

/// What to offer after a job, at most two things, the best one last. To be
/// asked again when `state` changes: it lags behind the end of a job by a
/// moment. That there is always a way to close the page goes without saying.
pub fn next(ended: &Ended, state: &AudioState, warning: Option<Warning>) -> Vec<Step> {
    const FOLDER: Step = Step::Remedy(Remedy::Folder);
    let &Ended {
        errand,
        outcome,
        repeated,
        kept: _,
    } = ended;
    let remedy = offer(state).remedy.map(Step::Remedy);
    let same = once_more(errand, state);
    let itself = remedy.filter(|step| step.begins(same) == Some(same));
    // Once more may help; the same twice is something to look into.
    let once = |first: Option<Step>| if repeated { Some(FOLDER) } else { first };
    let unsigned = match warning {
        // It would be the switch for nothing.
        Some(Warning::BlocksUnsigned) => FOLDER,
        Some(Warning::PartMissing) | None => Step::Unsigned,
    };
    let steps = match outcome {
        // It is up to the user to connect the microphone, which may be at any
        // time, so that stays also if a later try has come to nothing. Which
        // microphone it is stands in the helper's log only.
        _ if ended.keeps_record(state) => {
            let own = matches!(outcome, Outcome::NotStarted | Outcome::PlaceRefused);
            let log = if own { Step::OwnLog } else { FOLDER };
            [Some(log), Some(Step::Again)]
        }
        Outcome::Done { tested, .. } => match errand {
            Errand::Remove => [None, None],
            // It runs, says the helper, and the state still says it does not.
            Errand::StartSound if itself.is_some() => [None, once(remedy)],
            Errand::StartSound => [None, remedy],
            _ if !tested => [None, Some(FOLDER)],
            Errand::SetUp | Errand::Move if in_order(state) => [None, Some(Step::Calibrate)],
            _ if in_order(state) || unsettled(state) => [None, None],
            _ => [None, once(remedy)],
        },
        Outcome::Declined => [None, Some(Step::Again)],
        Outcome::NothingLoaded { consent: false } => [None, Some(unsigned)],
        Outcome::OutOfTime { consent: false } if repeated => [None, Some(unsigned)],
        Outcome::OutOfTime { .. } => [None, once(Some(Step::Again))],
        Outcome::NothingLoaded { consent: true } | Outcome::ShutsOut => {
            [Some(FOLDER), Some(Step::Choose)]
        }
        Outcome::WentBack | Outcome::Unreadable => [None, Some(FOLDER)],
        Outcome::MicrophoneUnavailable => [once(Some(Step::Again)), Some(Step::Choose)],
        // It may only have to be plugged in.
        Outcome::NoSuchMicrophone if !can_choose(state) => [None, once(Some(Step::Again))],
        Outcome::NoSuchMicrophone => [None, Some(Step::Choose)],
        Outcome::MicrophoneDenied => [
            Some(Step::Again),
            Some(Step::Remedy(Remedy::PrivacySettings)),
        ],
        Outcome::SoundNotStarted => [None, once(Some(Step::Remedy(Remedy::StartSound)))],
        // Unless it was that very job, nobody has tried to start it yet.
        Outcome::CutShort if matches!(errand, Errand::StartSound) => {
            [None, once(Some(Step::Remedy(Remedy::StartSound)))]
        }
        Outcome::CutShort => [None, Some(Step::Remedy(Remedy::StartSound))],
        // The state does not say yet that nothing is attached.
        Outcome::RecordKept => [Some(FOLDER), Some(Step::Again)],
        // Nothing is left that could be taken off, or be looked into.
        _ if errand == Errand::Remove && matches!(state, AudioState::NotAttached) => [None, None],
        // The state then calls for a repair, which would put back on what was
        // to come off.
        Outcome::UndoIncomplete | Outcome::Stopped | Outcome::Failed
            if errand == Errand::Remove =>
        {
            [None, once(Some(Step::Again))]
        }
        Outcome::UndoIncomplete => [None, once(remedy)],
        Outcome::Stopped | Outcome::Failed => {
            // The same errand is tried again rather than begun anew, with the
            // microphone and the consent there were.
            let other = remedy.filter(|_| itself.is_none());
            [None, once(other.or(Some(Step::Again)))]
        }
        Outcome::PlaceRefused => [None, Some(Step::OwnLog)],
        // The helper has no word on it.
        Outcome::NotStarted if repeated => [None, Some(Step::OwnLog)],
        Outcome::NotStarted => [Some(Step::OwnLog), Some(Step::Again)],
        Outcome::AlreadyThere
        | Outcome::AlreadyWorking
        | Outcome::NewerInstalled
        | Outcome::PartMissing
        | Outcome::Blocked => [None, None],
    };
    let possible = steps.into_iter().flatten().filter(|step| match step {
        // Nothing is attached then, but there is a record to look at once more.
        Step::Again if ended.keeps_record(state) => true,
        Step::Again | Step::Unsigned => can_begin(same, state),
        Step::Choose => can_choose(state),
        Step::Remedy(remedy) => remedy
            .errand()
            .is_none_or(|errand| can_begin(errand, state)),
        Step::Calibrate | Step::OwnLog => true,
    });
    possible.collect()
}

const fn in_order(state: &AudioState) -> bool {
    matches!(state, AudioState::Ready | AudioState::Running)
}

/// Whether the state is about to become another one by itself.
const fn unsettled(state: &AudioState) -> bool {
    matches!(state, AudioState::Connecting | AudioState::SettingUp(_))
}

/// Whether the microphone can be chosen: on the card of the first set-up, or
/// where it can be changed.
const fn can_choose(state: &AudioState) -> bool {
    matches!(state, AudioState::NotAttached) || offer(state).moves
}

/// Whether the helper would not turn the errand away from the start.
const fn can_begin(errand: Errand, state: &AudioState) -> bool {
    use ProcessorTrouble::{Newer, Unreadable};
    match (state, errand) {
        (AudioState::SettingUp(_), _) => false,
        (_, Errand::StartSound) => true,
        // There is no installation on record, and nothing to take off. A record
        // that is kept without one (`Ended::keeps_record`) is up to [`next`].
        (AudioState::NotAttached, Errand::Update | Errand::Repair | Errand::Remove) => false,
        (AudioState::Failed(Trouble::Processor(Unreadable(_))), _) => false,
        (AudioState::Failed(Trouble::Processor(Newer)), errand) => {
            matches!(errand, Errand::Remove)
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use deinklang_engine::Error;

    use super::super::{Reach, Stage};
    use super::ProcessorTrouble::*;
    use super::*;

    const ERRANDS: [Errand; 6] = [
        Errand::SetUp,
        Errand::Move,
        Errand::Update,
        Errand::Repair,
        Errand::Remove,
        Errand::StartSound,
    ];

    const FOLDER: Step = Step::Remedy(Remedy::Folder);
    const REPAIR: Step = Step::Remedy(Remedy::Repair);
    const UNTESTED: Outcome = Outcome::Done {
        reach: Reach::Every,
        tested: false,
    };

    fn failed(trouble: ProcessorTrouble) -> AudioState {
        AudioState::Failed(trouble.into())
    }

    /// Every state with what it offers: the remedy, and whether to remove.
    fn table() -> Vec<(AudioState, Option<Remedy>, bool)> {
        let words = || "words".to_owned();
        vec![
            (AudioState::NotAttached, Some(Remedy::SetUp), false),
            (AudioState::Connecting, None, false),
            (AudioState::SettingUp(Stage::Testing), None, false),
            (AudioState::Ready, None, true),
            (AudioState::Running, None, true),
            (failed(Outdated), None, true),
            (failed(Newer), None, true),
            (failed(Incomplete), Some(Remedy::Repair), true),
            (failed(HalfReplaced), Some(Remedy::Repair), true),
            (failed(SoundOff), Some(Remedy::StartSound), false),
            (failed(SwitchedOff), None, true),
            (failed(NotRunning), None, true),
            (failed(MicrophoneGone), None, true),
            (failed(AccessDenied), Some(Remedy::PrivacySettings), true),
            (
                failed(WrongRate(384_000)),
                Some(Remedy::SoundSettings),
                true,
            ),
            (failed(Unreadable(Unread::InUse)), None, false),
            (failed(Unreadable(Unread::Newer)), None, false),
            (
                failed(Unreadable(Unread::Foreign)),
                Some(Remedy::Folder),
                false,
            ),
            (
                failed(Unreadable(Unread::Damaged)),
                Some(Remedy::Folder),
                false,
            ),
            (failed(Faulted), None, true),
            (failed(ExclusiveUse), None, true),
            (failed(OutOfReach(words())), None, true),
            (failed(System(words())), None, true),
            (failed(OtherUser), None, false),
            (
                AudioState::Failed(Error::AlreadyRunning.into()),
                None,
                false,
            ),
        ]
    }

    const OUTCOMES: [Outcome; 27] = [
        Outcome::FINISHED,
        UNTESTED,
        Outcome::AlreadyThere,
        Outcome::Declined,
        Outcome::NothingLoaded { consent: false },
        Outcome::NothingLoaded { consent: true },
        Outcome::ShutsOut,
        Outcome::OutOfTime { consent: false },
        Outcome::OutOfTime { consent: true },
        Outcome::WentBack,
        Outcome::UndoIncomplete,
        Outcome::RecordKept,
        Outcome::SoundNotStarted,
        Outcome::CutShort,
        Outcome::NoSuchMicrophone,
        Outcome::MicrophoneDenied,
        Outcome::MicrophoneUnavailable,
        Outcome::PlaceRefused,
        Outcome::NewerInstalled,
        Outcome::PartMissing,
        Outcome::Blocked,
        Outcome::NotStarted,
        Outcome::AlreadyWorking,
        Outcome::Unreadable,
        Outcome::Stopped,
        Outcome::Failed,
        Outcome::Done {
            reach: Reach::NotEvery,
            tested: true,
        },
    ];

    /// Calls `check` with every end of a job there can be.
    fn whatever_ends(check: impl Fn(Ended, &AudioState, Option<Warning>, &[Step])) {
        let warnings = [
            None,
            Some(Warning::PartMissing),
            Some(Warning::BlocksUnsigned),
        ];
        for (state, ..) in table() {
            for errand in ERRANDS {
                for outcome in OUTCOMES {
                    for (repeated, kept) in
                        [(false, false), (true, false), (false, true), (true, true)]
                    {
                        let ended = Ended {
                            errand,
                            outcome,
                            repeated,
                            kept,
                        };
                        for warning in warnings {
                            check(ended, &state, warning, &next(&ended, &state, warning));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_state_offers_what_the_table_says() {
        for (state, remedy, removes) in table() {
            let wanted = Offer {
                remedy,
                moves: false,
                removes,
            };
            assert_eq!(offer(&state), wanted, "{state:?}");
        }
    }

    #[test]
    fn a_repair_that_changed_nothing_is_not_offered_again() {
        for (state, remedy, removes) in table() {
            let wanted = match remedy {
                Some(Remedy::Repair) => Some(Remedy::Folder),
                other => other,
            };
            let there = offer(&state).in_vain();
            assert_eq!((there.remedy, there.removes), (wanted, removes));
        }
        let update = Offer::remedy(Remedy::Update);
        assert_eq!(update.in_vain().remedy, Some(Remedy::Folder));
    }

    #[test]
    fn what_is_repaired_is_the_microphone_of_the_record() {
        for consent in [false, true] {
            let attach = |microphone: Option<&str>| {
                Some(Job::Attach {
                    microphone: microphone.map(str::to_owned),
                    consent,
                })
            };
            for errand in [Errand::Update, Errand::Repair] {
                assert_eq!(job(errand, Some("chosen"), consent), attach(None));
                assert_eq!(job(errand, None, consent), attach(None));
            }
            for errand in [Errand::SetUp, Errand::Move] {
                assert_eq!(job(errand, Some("chosen"), consent), attach(Some("chosen")));
                assert_eq!(job(errand, None, consent), None, "nothing was chosen");
            }
            assert_eq!(job(Errand::Remove, None, consent), Some(Job::Remove));
            let sound = job(Errand::StartSound, None, consent);
            assert_eq!(sound, Some(Job::StartSound));
        }
    }

    #[test]
    fn what_has_no_record_any_more_is_set_up_and_not_repaired() {
        for (state, ..) in table() {
            for errand in ERRANDS {
                let by_the_record = matches!(errand, Errand::Update | Errand::Repair);
                let wanted = match state {
                    AudioState::NotAttached if by_the_record => Errand::SetUp,
                    _ => errand,
                };
                assert_eq!(once_more(errand, &state), wanted, "{state:?}");
            }
        }
    }

    #[test]
    fn every_remedy_that_takes_the_helper_has_its_errand() {
        for (remedy, errand) in [
            (Remedy::SetUp, Some(Errand::SetUp)),
            (Remedy::Update, Some(Errand::Update)),
            (Remedy::Repair, Some(Errand::Repair)),
            (Remedy::Choose, Some(Errand::Move)),
            (Remedy::StartSound, Some(Errand::StartSound)),
            (Remedy::SoundSettings, None),
            (Remedy::PrivacySettings, None),
            (Remedy::Folder, None),
        ] {
            assert_eq!(remedy.errand(), errand);
        }
    }

    #[test]
    fn every_outcome_leads_on_as_the_table_says() {
        use Errand::{Remove, Repair, SetUp, StartSound};
        use Step::{Again, Calibrate, Choose, OwnLog, Unsigned};
        let sound = Step::Remedy(Remedy::StartSound);
        let privacy = Step::Remedy(Remedy::PrivacySettings);
        let no_switch = Outcome::OutOfTime { consent: false };
        let switch = Outcome::OutOfTime { consent: true };
        let (none, incomplete) = (AudioState::NotAttached, failed(Incomplete));
        // What is offered the first time, and when it happens again.
        type Row<'a> = (Errand, Outcome, &'a AudioState, &'a [Step], &'a [Step]);
        let rows: &[Row] = &[
            (
                SetUp,
                Outcome::FINISHED,
                &AudioState::Ready,
                &[Calibrate],
                &[Calibrate],
            ),
            (
                SetUp,
                Outcome::FINISHED,
                &AudioState::Running,
                &[Calibrate],
                &[Calibrate],
            ),
            (Repair, Outcome::FINISHED, &AudioState::Ready, &[], &[]),
            (SetUp, Outcome::FINISHED, &AudioState::Connecting, &[], &[]),
            (
                SetUp,
                Outcome::FINISHED,
                &failed(AccessDenied),
                &[privacy],
                &[FOLDER],
            ),
            (Repair, Outcome::FINISHED, &incomplete, &[REPAIR], &[FOLDER]),
            (
                SetUp,
                Outcome::FINISHED,
                &failed(NotRunning),
                &[],
                &[FOLDER],
            ),
            (SetUp, UNTESTED, &AudioState::Ready, &[FOLDER], &[FOLDER]),
            (Remove, Outcome::FINISHED, &none, &[], &[]),
            (
                StartSound,
                Outcome::FINISHED,
                &incomplete,
                &[REPAIR],
                &[REPAIR],
            ),
            (StartSound, Outcome::FINISHED, &AudioState::Ready, &[], &[]),
            (Repair, Outcome::AlreadyThere, &AudioState::Ready, &[], &[]),
            (SetUp, Outcome::Declined, &none, &[Again], &[Again]),
            (
                Remove,
                Outcome::Declined,
                &AudioState::Ready,
                &[Again],
                &[Again],
            ),
            (SetUp, no_switch, &none, &[Again], &[Unsigned]),
            (SetUp, switch, &none, &[Again], &[FOLDER]),
            (
                SetUp,
                Outcome::NothingLoaded { consent: false },
                &none,
                &[Unsigned],
                &[Unsigned],
            ),
            (
                SetUp,
                Outcome::NothingLoaded { consent: true },
                &none,
                &[FOLDER, Choose],
                &[FOLDER, Choose],
            ),
            (
                SetUp,
                Outcome::ShutsOut,
                &none,
                &[FOLDER, Choose],
                &[FOLDER, Choose],
            ),
            // There is no page to choose on.
            (Repair, Outcome::ShutsOut, &incomplete, &[FOLDER], &[FOLDER]),
            (
                Repair,
                Outcome::WentBack,
                &AudioState::Ready,
                &[FOLDER],
                &[FOLDER],
            ),
            (
                SetUp,
                Outcome::MicrophoneUnavailable,
                &none,
                &[Again, Choose],
                &[FOLDER, Choose],
            ),
            (
                Repair,
                Outcome::MicrophoneUnavailable,
                &incomplete,
                &[Again],
                &[FOLDER],
            ),
            (
                SetUp,
                Outcome::MicrophoneDenied,
                &none,
                &[Again, privacy],
                &[Again, privacy],
            ),
            (
                SetUp,
                Outcome::NoSuchMicrophone,
                &none,
                &[Choose],
                &[Choose],
            ),
            (
                Repair,
                Outcome::NoSuchMicrophone,
                &incomplete,
                &[Again],
                &[FOLDER],
            ),
            (
                SetUp,
                Outcome::UndoIncomplete,
                &incomplete,
                &[REPAIR],
                &[FOLDER],
            ),
            (
                Remove,
                Outcome::UndoIncomplete,
                &incomplete,
                &[Again],
                &[FOLDER],
            ),
            (
                SetUp,
                Outcome::SoundNotStarted,
                &failed(SoundOff),
                &[sound],
                &[FOLDER],
            ),
            (
                StartSound,
                Outcome::SoundNotStarted,
                &failed(SoundOff),
                &[sound],
                &[FOLDER],
            ),
            // It was stopped for the job that was cut short, and nobody has
            // tried to start it since.
            (
                Remove,
                Outcome::CutShort,
                &failed(SoundOff),
                &[sound],
                &[sound],
            ),
            (
                StartSound,
                Outcome::CutShort,
                &failed(SoundOff),
                &[sound],
                &[FOLDER],
            ),
            // Everything was taken back: the microphone is set up once more.
            (
                Repair,
                Outcome::NothingLoaded { consent: false },
                &none,
                &[Unsigned],
                &[Unsigned],
            ),
            (Repair, no_switch, &none, &[Again], &[Unsigned]),
            (Repair, Outcome::Failed, &none, &[Again], &[FOLDER]),
            (SetUp, Outcome::AlreadyWorking, &none, &[], &[]),
            (SetUp, Outcome::NewerInstalled, &failed(Newer), &[], &[]),
            (SetUp, Outcome::PartMissing, &none, &[], &[]),
            (SetUp, Outcome::Blocked, &none, &[], &[]),
            (SetUp, Outcome::PlaceRefused, &none, &[OwnLog], &[OwnLog]),
            (
                SetUp,
                Outcome::NotStarted,
                &none,
                &[OwnLog, Again],
                &[OwnLog],
            ),
            (
                Repair,
                Outcome::Unreadable,
                &failed(Unreadable(Unread::Damaged)),
                &[FOLDER],
                &[FOLDER],
            ),
            (SetUp, Outcome::Stopped, &incomplete, &[REPAIR], &[FOLDER]),
            (SetUp, Outcome::Failed, &none, &[Again], &[FOLDER]),
            (
                Repair,
                Outcome::Failed,
                &AudioState::Ready,
                &[Again],
                &[FOLDER],
            ),
            (Remove, Outcome::Failed, &incomplete, &[Again], &[FOLDER]),
            (Remove, Outcome::Stopped, &incomplete, &[Again], &[FOLDER]),
            // It was ended after it had taken everything off.
            (Remove, Outcome::Stopped, &none, &[], &[]),
            (Remove, Outcome::Failed, &none, &[], &[]),
            // There is nothing to take off, but a microphone to look at.
            (
                Remove,
                Outcome::RecordKept,
                &none,
                &[FOLDER, Again],
                &[FOLDER, Again],
            ),
        ];
        for &(errand, outcome, state, first, again) in rows {
            for (repeated, wanted) in [(false, first), (true, again)] {
                let ended = Ended {
                    errand,
                    outcome,
                    repeated,
                    kept: false,
                };
                assert_eq!(next(&ended, state, None), wanted, "{ended:?}, {state:?}");
            }
        }
        for outcome in OUTCOMES {
            let there = rows
                .iter()
                .any(|row| std::mem::discriminant(&row.1) == std::mem::discriminant(&outcome));
            assert!(there, "no row for {outcome:?}");
        }
    }

    #[test]
    fn once_there_is_sound_nothing_is_offered_that_would_start_it() {
        whatever_ends(|ended, state, warning, _| {
            let wanted = match (ended.errand, ended.outcome) {
                (_, Outcome::Done { .. } | Outcome::AlreadyThere) => false,
                (_, Outcome::SoundNotStarted | Outcome::CutShort) => true,
                (Errand::StartSound, _) => true,
                _ => false,
            };
            assert_eq!(ended.lacks_sound(), wanted, "{ended:?}");
            if wanted && tells_of_sound(state) {
                let after = ended.with_sound();
                assert!(!after.lacks_sound(), "{ended:?}");
                let steps = next(&after, state, warning);
                // What was cut short is still to be done; the rest is over.
                let open = ended.outcome == Outcome::CutShort && ended.errand != Errand::StartSound;
                if open {
                    let cut_short = (ended.errand, Outcome::Stopped, ended.repeated);
                    assert_eq!((after.errand, after.outcome, after.repeated), cut_short);
                    assert_eq!(after.kept, ended.kept);
                } else if ended.kept && ended.errand == Errand::Remove {
                    // So is the look at what was kept before.
                    let looks = (after.errand, after.outcome, after.kept);
                    assert_eq!(looks, (Errand::Remove, Outcome::RecordKept, true));
                } else {
                    let remedy = offer(state).remedy.map(Step::Remedy);
                    assert_eq!(steps, Vec::from_iter(remedy), "{ended:?}, {state:?}");
                }
                assert!(!steps.contains(&Step::Remedy(Remedy::StartSound)));
            }
        });
    }

    #[test]
    fn there_are_never_more_than_two_ways_on_and_none_twice() {
        whatever_ends(|ended, state, _, steps| {
            assert!(steps.len() <= 2, "{ended:?}, {state:?}: {steps:?}");
            assert!(steps.len() < 2 || steps[0] != steps[1], "{ended:?}");
        });
    }

    #[test]
    fn the_switch_is_offered_only_when_no_way_ran() {
        let none_ran = [
            (Outcome::NothingLoaded { consent: false }, false),
            (Outcome::NothingLoaded { consent: false }, true),
            // The first time not every way was tried.
            (Outcome::OutOfTime { consent: false }, true),
        ];
        whatever_ends(|ended, state, warning, steps| {
            if steps.contains(&Step::Unsigned) {
                let there = (ended.outcome, ended.repeated);
                assert!(none_ran.contains(&there), "{ended:?}, {state:?}");
                assert_ne!(warning, Some(Warning::BlocksUnsigned));
            }
        });
        for (outcome, repeated) in none_ran {
            let ended = Ended {
                errand: Errand::SetUp,
                outcome,
                repeated,
                kept: false,
            };
            let after = |warning| next(&ended, &AudioState::NotAttached, warning);
            assert_eq!(after(None), [Step::Unsigned]);
            assert_eq!(after(Some(Warning::PartMissing)), [Step::Unsigned]);
            assert_eq!(after(Some(Warning::BlocksUnsigned)), [FOLDER]);
        }
    }

    #[test]
    fn the_same_twice_is_not_offered_a_third_time() {
        whatever_ends(|ended, state, _, steps| {
            // There the user has changed something in between, or can.
            let theirs = matches!(
                ended.outcome,
                Outcome::Declined | Outcome::MicrophoneDenied | Outcome::RecordKept
            ) || ended.keeps_record(state);
            if ended.repeated && !theirs {
                assert!(!steps.contains(&Step::Again), "{ended:?}, {state:?}");
                let itself = steps
                    .iter()
                    // With the switch, or elsewhere, it is another try.
                    .filter(|step| !matches!(step, Step::Unsigned | Step::Choose))
                    .any(|step| step.begins(ended.errand) == Some(ended.errand));
                assert!(!itself, "{ended:?}, {state:?}: {steps:?}");
            }
        });
    }

    #[test]
    fn a_newer_installation_is_offered_no_update_and_no_repair() {
        whatever_ends(|ended, state, _, steps| {
            if *state != failed(Newer) {
                return;
            }
            for step in steps {
                let begins = step.begins(ended.errand);
                let harmless = matches!(begins, None | Some(Errand::Remove | Errand::StartSound));
                assert!(harmless, "{ended:?}: {step:?}");
            }
        });
    }

    #[test]
    fn what_is_on_no_microphone_is_not_offered_to_be_removed() {
        whatever_ends(|ended, state, _, steps| {
            let removes = |step: &Step| step.begins(ended.errand) == Some(Errand::Remove);
            let nothing_there = *state == AudioState::NotAttached && !ended.keeps_record(state);
            assert!(!nothing_there || !steps.iter().any(removes), "{ended:?}");
        });
    }

    #[test]
    fn a_record_that_was_kept_can_be_looked_at_again_whatever_a_later_try_came_to() {
        whatever_ends(|ended, state, _, steps| {
            let done = matches!(ended.outcome, Outcome::Done { .. } | Outcome::AlreadyThere);
            let kept = ended.errand == Errand::Remove
                && (ended.kept || ended.outcome == Outcome::RecordKept)
                && *state == AudioState::NotAttached
                // The sound comes first, and the record after it (`with_sound`).
                && !(done || ended.lacks_sound());
            assert_eq!(ended.keeps_record(state), kept, "{ended:?}, {state:?}");
            if kept {
                // The helper's own log says nothing of a try it never began.
                let log = match ended.outcome {
                    Outcome::NotStarted | Outcome::PlaceRefused => Step::OwnLog,
                    _ => FOLDER,
                };
                assert_eq!(steps, [log, Step::Again], "{ended:?}");
            }
        });
    }

    #[test]
    fn what_cannot_be_read_gets_no_job_and_a_setup_at_work_no_second_one() {
        whatever_ends(|ended, state, _, steps| {
            let silent = match state {
                AudioState::SettingUp(_) => true,
                AudioState::Failed(Trouble::Processor(Unreadable(_))) => false,
                _ => return,
            };
            for step in steps {
                let begins = step.begins(ended.errand);
                // The sound can be started without the record.
                let harmless = !silent && begins == Some(Errand::StartSound);
                assert!(begins.is_none() || harmless, "{ended:?}: {step:?}");
            }
        });
    }
}
