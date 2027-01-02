//! How the audio side is doing: one table, read from the top, of which the
//! first row that fits is the answer. What a row needs is in [`Facts`].

use deinklang_apo_setup::endpoint::{Endpoint, FxState, Presence};
use deinklang_apo_setup::plan::Slot;
use deinklang_apo_setup::registry::same_name;
use deinklang_apo_setup::replace::build_name;
use deinklang_engine::Error;
use deinklang_service::attach::Reach;
use deinklang_service::proto::{AudioState, ProcessorTrouble};
use deinklang_windows::block::{Entry, State, Trouble, VERSION};

use crate::installation::{Installation, Whole};
use crate::recording::{Hearing, Refusal};
use crate::senses::{Seen, Silence};

/// How the way to the shared block is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// It is being opened.
    Opening,
    Open,
    /// It cannot be used; why, and in Windows' words.
    Blocked(Trouble, String),
}

/// What the table goes by: the machine, and what was seen to move in the
/// block.
pub struct Facts<'a> {
    pub seen: &'a Seen,
    /// The build of the effect this program came with. An ordinary build of
    /// the program has none, and then every build will do.
    pub build: Option<u64>,
    pub way: &'a Way,
    /// Whether audio is being processed, and the instances that do it.
    pub moves: bool,
    pub live: &'a [Entry],
    /// Whether the effect was seen to run although Windows has the effects of
    /// this microphone switched off.
    pub in_spite: bool,
    /// Whether no audio was processed for a while in which this program's own
    /// recording delivered, or in which another program recorded.
    pub still_while_we_hear: bool,
    pub still_while_others_record: bool,
}

pub fn state(facts: &Facts) -> AudioState {
    let seen = facts.seen;
    if !seen.claimed {
        return AudioState::Failed(Error::AlreadyRunning.into());
    }
    let whole = match (&seen.installation, without_sound(seen)) {
        (Installation::Changing, _) => {
            return seen
                .at_work
                .map_or(AudioState::Connecting, AudioState::SettingUp);
        }
        // Before the sound: whoever finishes it starts that first.
        (
            Installation::Unfinished {
                older_kept,
                newer: false,
            },
            _,
        ) => {
            return failed(match older_kept {
                true => ProcessorTrouble::HalfReplaced,
                false => ProcessorTrouble::Incomplete,
            });
        }
        (Installation::Whole(_), _) if !seen.session_active => {
            return failed(ProcessorTrouble::OtherUser);
        }
        (_, Some(state)) => return state,
        (Installation::Nothing, None) => return AudioState::NotAttached,
        (Installation::Unreadable(why), None) => {
            return failed(ProcessorTrouble::Unreadable(*why));
        }
        (Installation::Unfinished { .. }, None) => return failed(ProcessorTrouble::Newer),
        (Installation::Whole(whole), None) => whole,
    };
    match trouble(facts, whole) {
        Some(trouble) => failed(trouble),
        None if *facts.way == Way::Opening => AudioState::Connecting,
        None if serves_another(facts, whole) => AudioState::Running,
        None => AudioState::Ready,
    }
}

/// What there is to say if the sound is off. Without it nothing can be said of
/// the microphone.
fn without_sound(seen: &Seen) -> Option<AudioState> {
    match (seen.silence, seen.at_work) {
        (Silence::No, _) => None,
        // One that starts the sound again, or has stopped it.
        (_, Some(stage)) => Some(AudioState::SettingUp(stage)),
        (Silence::Lasting, None) => Some(failed(ProcessorTrouble::SoundOff)),
        (Silence::Brief, None) => Some(AudioState::Connecting),
    }
}

fn failed(trouble: ProcessorTrouble) -> AudioState {
    AudioState::Failed(trouble.into())
}

/// What is wrong with an installation that is whole.
fn trouble(facts: &Facts, whole: &Whole) -> Option<ProcessorTrouble> {
    let seen = facts.seen;
    let build = facts.build.map(build_name);
    let another = whole.block != Some(VERSION) || build.is_some() && whole.build != build;
    if another && whole.newer {
        return Some(ProcessorTrouble::Newer);
    }
    // An update cannot be tested on a microphone that is not there, and would
    // come to nothing after the user has been asked for permission. A newer one
    // goes before that, because there is nothing to update then.
    let there = |endpoints| {
        microphone(endpoints, &whole.endpoint)
            .is_some_and(|microphone| microphone.presence == Presence::Active)
    };
    match &seen.endpoints {
        Ok(endpoints) if !there(endpoints) => return Some(ProcessorTrouble::MicrophoneGone),
        _ if another => return Some(ProcessorTrouble::Outdated),
        Ok(_) => {}
        Err(words) => return Some(ProcessorTrouble::System(words.clone())),
    }
    if let Some(effects) = &seen.effects {
        // Not every slot obeys the switch. What is seen goes before what it
        // says: there is nothing to repair then.
        if effects.effects_disabled() && !facts.in_spite {
            return Some(ProcessorTrouble::SwitchedOff);
        }
        if !names_us(effects, whole) {
            return Some(ProcessorTrouble::Incomplete);
        }
    }
    if let Way::Blocked(trouble, words) = facts.way {
        return Some(match trouble {
            Trouble::Missing | Trouble::Damaged => ProcessorTrouble::Incomplete,
            Trouble::OtherVersion => ProcessorTrouble::Outdated,
            Trouble::Unreachable => ProcessorTrouble::OutOfReach(words.clone()),
        });
    }
    let instance = |state| facts.live.iter().find(|entry| entry.state == state);
    if instance(State::Faulted).is_some() {
        return Some(ProcessorTrouble::Faulted);
    }
    if let Some(entry) = instance(State::WrongRate) {
        return Some(ProcessorTrouble::WrongRate(entry.rate));
    }
    if let Hearing::Failed(refusal) = &seen.recording {
        return Some(match refusal {
            Refusal::Denied => ProcessorTrouble::AccessDenied,
            Refusal::InUse => ProcessorTrouble::ExclusiveUse,
            Refusal::Other(words) => ProcessorTrouble::System(words.clone()),
        });
    }
    let should_run = facts.still_while_we_hear
        || facts.still_while_others_record && whole.reach() == Reach::Every;
    should_run.then_some(ProcessorTrouble::NotRunning)
}

/// Whether the audio that is processed is another program's.
fn serves_another(facts: &Facts, whole: &Whole) -> bool {
    match facts.seen.others_recording {
        _ if !facts.moves => false,
        Some(false) => false,
        // Not known. That something is processed is then all there is to go by.
        None => true,
        Some(true) => {
            // In these slots streams share an instance: all of them, or those
            // of one processing mode. In the others each may have its own, and
            // one of them may be ours. The price in the mode slot: if ours is
            // the only one there and the other program records in a mode that
            // goes past the effect, this still says that it is served. That
            // there are such modes is for [`Whole::reach`] to say.
            let shared = matches!(whole.slot, Some(Slot::Endpoint | Slot::Mode));
            let ours = usize::from(matches!(facts.seen.recording, Hearing::Open { .. }));
            shared || facts.live.len() > ours
        }
    }
}

/// The installation's microphone, by its `id`, among those there are.
pub fn microphone<'a>(endpoints: &'a [Endpoint], id: &str) -> Option<&'a Endpoint> {
    let mut endpoints = endpoints.iter();
    endpoints.find(|endpoint| same_name(&endpoint.id, id))
}

/// Whether the registry still has the effect where the setup put it.
fn names_us(effects: &FxState, whole: &Whole) -> bool {
    match whole.slot {
        Some(slot) => slot.holds_ours(effects),
        None => effects.names_ours(),
    }
}

#[cfg(test)]
mod tests {
    use deinklang_apo_setup::selftest::Reaches;
    use deinklang_service::attach::Stage;
    use deinklang_service::attach::offer::{Remedy, offer};
    use deinklang_service::proto::Unread;

    use super::*;
    use crate::scripted::{BUILD, OURS, endpoint, healthy, slots, switched_off, whole};

    /// Everything the table goes by, owned.
    #[derive(Clone)]
    struct Case {
        seen: Seen,
        /// What is installed, if that is whole.
        whole: Whole,
        build: Option<u64>,
        way: Way,
        moves: bool,
        live: Vec<Entry>,
        in_spite: bool,
        still_while_we_hear: bool,
        still_while_others_record: bool,
    }

    impl Case {
        /// Everything is in place, and nobody records.
        fn new() -> Self {
            Self {
                seen: healthy(),
                whole: whole(),
                build: Some(BUILD),
                way: Way::Open,
                moves: false,
                live: Vec::new(),
                in_spite: false,
                still_while_we_hear: false,
                still_while_others_record: false,
            }
        }

        fn state(&self) -> AudioState {
            let mut seen = self.seen.clone();
            if matches!(seen.installation, Installation::Whole(_)) {
                seen.installation = Installation::Whole(self.whole.clone());
            }
            state(&Facts {
                seen: &seen,
                build: self.build,
                way: &self.way,
                moves: self.moves,
                live: &self.live,
                in_spite: self.in_spite,
                still_while_we_hear: self.still_while_we_hear,
                still_while_others_record: self.still_while_others_record,
            })
        }
    }

    /// `case` with something changed.
    fn with(change: impl FnOnce(&mut Case)) -> AudioState {
        let mut case = Case::new();
        change(&mut case);
        case.state()
    }

    fn entry(number: u32, state: State) -> Entry {
        Entry {
            number,
            process: 1,
            state,
            beat: 1,
            rate: 384_000,
        }
    }

    /// Another program records, and gets the processed voice.
    fn served(case: &mut Case) {
        case.moves = true;
        case.live = vec![entry(1, State::Chain)];
        case.seen.others_recording = Some(true);
    }

    type Change = fn(&mut Case);

    /// Every row of the table but the last two, from the top.
    fn rows() -> Vec<(&'static str, Change, AudioState)> {
        use ProcessorTrouble::*;
        vec![
            (
                "claim",
                |case| case.seen.claimed = false,
                AudioState::Failed(Error::AlreadyRunning.into()),
            ),
            (
                "session",
                |case| case.seen.session_active = false,
                failed(OtherUser),
            ),
            (
                "a setup that has the sound off",
                |case| {
                    case.seen.silence = Silence::Brief;
                    case.seen.at_work = Some(Stage::Preparing);
                },
                AudioState::SettingUp(Stage::Preparing),
            ),
            (
                "sound",
                |case| {
                    case.seen.silence = Silence::Lasting;
                    case.seen.at_work = None;
                },
                failed(SoundOff),
            ),
            (
                "newer build",
                |case| {
                    case.whole.build = Some("00000000000000cd".to_owned());
                    case.whole.newer = true;
                },
                failed(Newer),
            ),
            (
                "older build",
                |case| case.whole.build = Some("00000000000000cd".to_owned()),
                failed(Outdated),
            ),
            (
                "older block",
                |case| case.whole.block = Some(2),
                failed(Outdated),
            ),
            (
                "no list of microphones",
                |case| case.seen.endpoints = Err("no service".to_owned()),
                failed(System("no service".to_owned())),
            ),
            (
                "microphone",
                |case| {
                    let endpoints = case.seen.endpoints.clone();
                    case.seen.endpoints = endpoints.map(|_| Vec::new());
                },
                failed(MicrophoneGone),
            ),
            (
                "switched off",
                |case| {
                    let effects = case.seen.effects.as_mut().unwrap();
                    effects.values.push(switched_off());
                },
                failed(SwitchedOff),
            ),
            (
                "registry",
                |case| {
                    let effects = case.seen.effects.as_mut().unwrap();
                    effects.values.retain(|(name, _)| *name != OURS);
                },
                failed(Incomplete),
            ),
            (
                "block",
                |case| case.way = Way::Blocked(Trouble::Unreachable, "in use".to_owned()),
                failed(OutOfReach("in use".to_owned())),
            ),
            (
                "faulted",
                |case| case.live.push(entry(8, State::Faulted)),
                failed(Faulted),
            ),
            (
                "wrong rate",
                |case| case.live.push(entry(9, State::WrongRate)),
                failed(WrongRate(384_000)),
            ),
            (
                "refused",
                |case| case.seen.recording = Hearing::Failed(Refusal::InUse),
                failed(ExclusiveUse),
            ),
            (
                "not running",
                |case| case.still_while_we_hear = true,
                failed(NotRunning),
            ),
        ]
    }

    #[test]
    fn every_row_of_the_table_has_its_state() {
        for (row, change, expected) in rows() {
            assert_eq!(with(change), expected, "{row}");
            // Nor does it matter that a program gets the processed voice.
            let both = |case: &mut Case| {
                served(case);
                change(case);
            };
            assert_eq!(with(both), expected, "{row}");
        }
    }

    #[test]
    fn of_several_rows_the_first_counts() {
        let rows = rows();
        for (first, (row, _, expected)) in rows.iter().enumerate() {
            let all = with(|case| {
                // From the end, since a row may take away what one below it
                // needs.
                for (_, change, _) in rows[first..].iter().rev() {
                    change(case);
                }
            });
            assert_eq!(all, *expected, "{row}");
        }
    }

    #[test]
    fn without_a_whole_installation_that_is_all_there_is_to_say() {
        let unfinished = |older_kept, newer| Installation::Unfinished { older_kept, newer };
        let unreadable = |why| {
            let state = failed(ProcessorTrouble::Unreadable(why));
            (Installation::Unreadable(why), state)
        };
        // And whether that goes before the sound that is off.
        for ((installation, expected), before_the_sound) in [
            ((Installation::Nothing, AudioState::NotAttached), false),
            ((Installation::Changing, AudioState::Connecting), true),
            (unreadable(Unread::InUse), false),
            (unreadable(Unread::Newer), false),
            (unreadable(Unread::Damaged), false),
            (unreadable(Unread::Foreign), false),
            (
                (
                    unfinished(false, false),
                    failed(ProcessorTrouble::Incomplete),
                ),
                true,
            ),
            (
                (
                    unfinished(true, false),
                    failed(ProcessorTrouble::HalfReplaced),
                ),
                true,
            ),
            (
                (unfinished(false, true), failed(ProcessorTrouble::Newer)),
                false,
            ),
            (
                (unfinished(true, true), failed(ProcessorTrouble::Newer)),
                false,
            ),
        ] {
            let mut everything_wrong = Case::new();
            for (_, change, _) in rows().iter().skip(1).rev() {
                change(&mut everything_wrong);
            }
            everything_wrong.seen.installation = installation.clone();
            everything_wrong.seen.at_work = None;
            everything_wrong.seen.silence = Silence::No;
            assert_eq!(everything_wrong.state(), expected, "{installation:?}");
            everything_wrong.seen.silence = Silence::Lasting;
            let silent = match before_the_sound {
                true => expected,
                false => failed(ProcessorTrouble::SoundOff),
            };
            assert_eq!(everything_wrong.state(), silent, "{installation:?}");
            everything_wrong.seen.claimed = false;
            let not_ours = AudioState::Failed(Error::AlreadyRunning.into());
            assert_eq!(everything_wrong.state(), not_ours);
        }
    }

    #[test]
    fn no_state_is_taken_for_word_of_the_sound_that_can_be_told_without_it() {
        use deinklang_service::attach::offer::tells_of_sound;

        let unfinished = |older_kept, newer| Installation::Unfinished { older_kept, newer };
        let installations = [
            Installation::Whole(whole()),
            Installation::Nothing,
            Installation::Changing,
            Installation::Unreadable(Unread::Damaged),
            unfinished(false, false),
            unfinished(true, false),
            unfinished(false, true),
        ];
        let unchanged: (_, Change, _) = ("healthy", |_| {}, AudioState::Ready);
        for (name, change, _) in rows().into_iter().chain([unchanged]) {
            for installation in &installations {
                for silence in [Silence::Brief, Silence::Lasting] {
                    for at_work in [None, Some(Stage::Preparing)] {
                        let state = with(|case| {
                            change(case);
                            case.seen.installation = installation.clone();
                            case.seen.silence = silence;
                            case.seen.at_work = at_work;
                        });
                        assert!(
                            !tells_of_sound(&state),
                            "{name}, {installation:?}: {state:?}"
                        );
                    }
                }
            }
        }
        assert!(tells_of_sound(&with(|_| {})));
    }

    #[test]
    fn a_setup_at_work_is_shown_while_the_record_is_open_or_the_sound_is_off() {
        let stage = Stage::Trying { n: 2, of: 4 };
        let working = |installation, silence| {
            with(|case| {
                case.seen.installation = installation;
                case.seen.silence = silence;
                case.seen.at_work = Some(stage);
            })
        };
        let whole = || Installation::Whole(whole());
        let shown = AudioState::SettingUp(stage);
        assert_eq!(working(Installation::Changing, Silence::No), shown);
        assert_eq!(working(whole(), Silence::Brief), shown);
        // It has begun, or tidies up: what is there still counts.
        assert_eq!(working(whole(), Silence::No), AudioState::Ready);
        assert_eq!(
            working(Installation::Nothing, Silence::No),
            AudioState::NotAttached
        );
        // The sound went away a moment ago, and nobody knows why.
        let brief = with(|case| case.seen.silence = Silence::Brief);
        assert_eq!(brief, AudioState::Connecting);
    }

    #[test]
    fn a_program_built_without_an_effect_takes_every_build() {
        let mut case = Case::new();
        case.whole.build = None;
        assert_eq!(case.state(), failed(ProcessorTrouble::Outdated));
        case.build = None;
        assert_eq!(case.state(), AudioState::Ready);
        case.whole.build = Some("00000000000000cd".to_owned());
        assert_eq!(case.state(), AudioState::Ready);
    }

    #[test]
    fn a_microphone_that_is_there_but_cannot_be_used_is_gone() {
        for (presence, expected) in [
            (Presence::Active, AudioState::Ready),
            (Presence::Disabled, failed(ProcessorTrouble::MicrophoneGone)),
            (
                Presence::NotPresent,
                failed(ProcessorTrouble::MicrophoneGone),
            ),
            (
                Presence::Unplugged,
                failed(ProcessorTrouble::MicrophoneGone),
            ),
        ] {
            let state = with(|case| {
                let mut ours = endpoint(1, presence);
                ours.id = ours.id.to_uppercase();
                case.seen.endpoints = Ok(vec![endpoint(2, Presence::Active), ours]);
            });
            assert_eq!(state, expected, "{presence:?}");
        }
    }

    #[test]
    fn an_unplugged_microphone_goes_before_another_build() {
        type Change = fn(&mut Case);
        let build: Change = |case| case.whole.build = Some("00000000000000cd".to_owned());
        let block: Change = |case| case.whole.block = Some(2);
        for another in [build, block] {
            let unplugged = |case: &mut Case| {
                another(case);
                case.seen.endpoints = Ok(vec![endpoint(1, Presence::Unplugged)]);
            };
            assert_eq!(with(unplugged), failed(ProcessorTrouble::MicrophoneGone));
            let newer = |case: &mut Case| {
                unplugged(case);
                case.whole.newer = true;
            };
            assert_eq!(with(newer), failed(ProcessorTrouble::Newer));
            // Whether it is plugged in is not known, and the other build is.
            let no_list = |case: &mut Case| {
                another(case);
                case.seen.endpoints = Err("no service".to_owned());
            };
            assert_eq!(with(no_list), failed(ProcessorTrouble::Outdated));
        }
    }

    #[test]
    fn with_the_effects_off_a_repair_is_offered_whatever_else_is_broken() {
        // Windows switches them off once an effect has failed a few times, and
        // why it failed cannot be seen behind that any more.
        let broken: [(&str, Change); 4] = [
            ("nothing that is seen", |_| ()),
            ("its library", |case| case.still_while_we_hear = true),
            ("its entry on the microphone", |case| {
                case.seen.effects = Some(slots(&[], false));
            }),
            ("its block", |case| {
                case.way = Way::Blocked(Trouble::Missing, String::new());
            }),
        ];
        for (what, change) in broken {
            let state = with(|case| {
                change(case);
                let effects = case.seen.effects.as_mut().unwrap();
                effects.values.push(switched_off());
            });
            assert_eq!(state, failed(ProcessorTrouble::SwitchedOff), "{what}");
            assert_eq!(offer(&state).remedy, Some(Remedy::Repair), "{what}");
        }
    }

    #[test]
    fn effects_that_are_switched_off_and_run_all_the_same_need_no_repair() {
        let state = with(|case| {
            served(case);
            case.in_spite = true;
            case.seen.effects = Some(slots(&[(OURS, true)], true));
        });
        assert_eq!(state, AudioState::Running);
    }

    #[test]
    fn the_effect_has_to_be_in_the_slot_it_was_put_in() {
        let elsewhere = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5";
        let state = |slot, values: &[(&str, bool)]| {
            with(|case| {
                case.whole.slot = slot;
                case.seen.effects = Some(slots(values, false));
            })
        };
        let incomplete = failed(ProcessorTrouble::Incomplete);
        assert_eq!(
            state(Some(Slot::Endpoint), &[(elsewhere, true)]),
            incomplete
        );
        assert_eq!(
            state(Some(Slot::Stream), &[(elsewhere, true)]),
            AudioState::Ready
        );
        assert_eq!(state(Some(Slot::Endpoint), &[(OURS, false)]), incomplete);
        // A slot of a later version: anywhere will do.
        assert_eq!(state(None, &[(elsewhere, true)]), AudioState::Ready);
        assert_eq!(state(None, &[(elsewhere, false)]), incomplete);
        // Not known is not wrong.
        let unknown = with(|case| case.seen.effects = None);
        assert_eq!(unknown, AudioState::Ready);
    }

    #[test]
    fn what_keeps_the_block_from_being_used_is_told_by_what_helps() {
        for (trouble, expected) in [
            (Trouble::Missing, ProcessorTrouble::Incomplete),
            (Trouble::Damaged, ProcessorTrouble::Incomplete),
            (Trouble::OtherVersion, ProcessorTrouble::Outdated),
            (
                Trouble::Unreachable,
                ProcessorTrouble::OutOfReach("words".to_owned()),
            ),
        ] {
            let state = with(|case| case.way = Way::Blocked(trouble, "words".to_owned()));
            assert_eq!(state, failed(expected), "{trouble:?}");
        }
        assert_eq!(with(|case| case.way = Way::Opening), AudioState::Connecting);
    }

    #[test]
    fn a_refused_recording_says_why() {
        for (refusal, expected) in [
            (Refusal::Denied, ProcessorTrouble::AccessDenied),
            (Refusal::InUse, ProcessorTrouble::ExclusiveUse),
            (
                Refusal::Other("words".to_owned()),
                ProcessorTrouble::System("words".to_owned()),
            ),
        ] {
            let state = with(|case| case.seen.recording = Hearing::Failed(refusal));
            assert_eq!(state, failed(expected));
        }
    }

    #[test]
    fn that_others_go_past_the_effect_is_a_fault_only_if_nobody_can() {
        let not_running = failed(ProcessorTrouble::NotRunning);
        let state = |reaches: Option<Reaches>| {
            with(|case| {
                case.still_while_others_record = true;
                case.seen.others_recording = Some(true);
                case.whole.reaches = reaches;
            })
        };
        assert_eq!(state(whole().reaches), not_running);
        // The program may record in one of the ways that go past it.
        assert_eq!(state(Some(Reaches::default())), AudioState::Ready);
        assert_eq!(state(None), AudioState::Ready);
    }

    #[test]
    fn it_runs_when_another_program_gets_the_processed_voice() {
        let state = |others, slot, moves, instances: u32, listening| {
            with(|case| {
                case.seen.others_recording = others;
                case.whole.slot = Some(slot);
                case.seen.effects = None;
                case.moves = moves;
                case.live = (0..instances)
                    .map(|number| entry(number + 1, State::Chain))
                    .collect();
                if listening {
                    case.seen.recording = Hearing::Open { rate: 48_000 };
                }
            })
        };
        let (ready, running) = (AudioState::Ready, AudioState::Running);
        let (one, each) = (Slot::Endpoint, Slot::Stream);
        // Nothing moves, whoever records.
        assert_eq!(state(Some(true), one, false, 0, false), ready);
        assert_eq!(state(None, one, false, 0, false), ready);
        // Only this program records.
        assert_eq!(state(Some(false), one, true, 1, true), ready);
        assert_eq!(state(Some(false), each, true, 1, true), ready);
        // In the endpoint slot there is one instance for all.
        assert_eq!(state(Some(true), one, true, 1, true), running);
        assert_eq!(state(Some(true), one, true, 1, false), running);
        // In the mode slot there is one for all that record in the same mode.
        assert_eq!(state(Some(true), Slot::Mode, true, 1, true), running);
        assert_eq!(state(Some(false), Slot::Mode, true, 1, true), ready);
        // Elsewhere the one there is may be ours.
        assert_eq!(state(Some(true), each, true, 1, true), ready);
        assert_eq!(state(Some(true), each, true, 2, true), running);
        assert_eq!(state(Some(true), each, true, 1, false), running);
        // Windows does not say who records.
        assert_eq!(state(None, each, true, 1, true), running);
    }
}
