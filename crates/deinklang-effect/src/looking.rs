//! Puts the picture of the machine together that the audio side goes by. This
//! runs on a thread of its own: each of the questions can take its time.

use std::time::Duration;

use deinklang_apo_setup::endpoint::{Endpoint, FxState};
use deinklang_apo_setup::place::Place;

use crate::installation::{Installation, Records};
use crate::recording::Hearing;
use crate::senses::Seen;

/// How often it is looked what is installed and who records.
pub const EVERY: Duration = Duration::from_millis(500);

/// How often everything else is asked for, which changes more rarely.
const RARELY: Duration = Duration::from_secs(1);

/// A program's use of a microphone, as Windows lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    pub process: u32,
    /// Whether it records right now.
    pub active: bool,
}

/// What Windows is asked for the picture. Every answer may take a while.
pub trait Machine {
    /// Whether this user is the one in front of the machine. None if Windows
    /// does not say.
    fn session_active(&mut self) -> Option<bool>;

    /// All microphones, also those that cannot be used; or why they cannot be
    /// listed, in Windows' words.
    fn endpoints(&mut self) -> Result<Vec<Endpoint>, String>;

    /// What the registry says about the effects of the microphone. None if it
    /// cannot be read.
    fn effects(&mut self, endpoint: &str) -> Option<FxState>;

    /// Who uses the microphone. None if Windows does not say, and in the place
    /// of a session that gave no answer: it can end while it is asked.
    fn sessions(&mut self, endpoint: &str) -> Option<Vec<Option<Session>>>;
}

pub struct Looker<M> {
    machine: M,
    /// None if Windows does not say where the setup keeps its files.
    records: Option<Records>,
    /// This program, whose own recording is no other's.
    process: u32,
    /// When everything is to be asked for again.
    ask_at: Duration,
    seen: Seen,
}

impl<M: Machine> Looker<M> {
    /// `place` is where the setup keeps its files, and `claimed` whether
    /// this process is the one that looks after the effect.
    pub fn new(machine: M, place: Option<Place>, claimed: bool, process: u32) -> Self {
        Self {
            machine,
            records: place.map(Records::new),
            process,
            ask_at: Duration::ZERO,
            seen: Seen {
                claimed,
                // Until Windows says otherwise: somebody has started this.
                session_active: true,
                installation: Installation::Unreadable,
                changes: 0,
                endpoints: Ok(Vec::new()),
                effects: None,
                others_recording: None,
                recording: Hearing::Closed,
            },
        }
    }

    /// The machine at `now`, on any steady clock. To be asked [`EVERY`] so
    /// often. What our own recording is doing is not in it.
    pub fn look(&mut self, now: Duration) -> Seen {
        let Self {
            machine,
            records,
            seen,
            ..
        } = self;
        let mut anew = false;
        if let Some(records) = records {
            seen.installation = records.look(now);
            anew = records.changes() != seen.changes;
            seen.changes = records.changes();
        }
        let everything = anew || now >= self.ask_at;
        if everything {
            self.ask_at = now + RARELY;
            // While it does not say, what it said last holds.
            seen.session_active = machine.session_active().unwrap_or(seen.session_active);
        }
        // A setup at work stops and starts the sound of the machine. What is
        // asked in between waits, or comes to nothing.
        if everything && seen.installation != Installation::Changing {
            seen.endpoints = machine.endpoints();
        }
        let Installation::Whole(whole) = &seen.installation else {
            seen.effects = None;
            seen.others_recording = None;
            return seen.clone();
        };
        if everything {
            seen.effects = machine.effects(&whole.endpoint);
        }
        let ours = self.process;
        seen.others_recording = machine.sessions(&whole.endpoint).and_then(|sessions| {
            let other = |session: &Session| session.active && session.process != ours;
            // One that records is enough, whatever the rest are. That nobody
            // does takes an answer from each.
            let found = sessions.iter().flatten().any(other);
            (found || sessions.iter().all(Option::is_some)).then_some(found)
        });
        seen.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use deinklang_apo_setup::endpoint::Presence;

    use super::*;
    use crate::installation::tests::Directory;
    use crate::scripted::{ENDPOINT, OURS, endpoint, slots};

    const US: u32 = 7;

    /// What the machine of the tests answers, and what it was asked.
    #[derive(Default)]
    struct World {
        session: Option<bool>,
        sessions: Option<Vec<Option<Session>>>,
        effects: Option<FxState>,
        asked: Vec<&'static str>,
    }

    #[derive(Clone, Default)]
    struct Scripted(Rc<RefCell<World>>);

    impl Machine for Scripted {
        fn session_active(&mut self) -> Option<bool> {
            self.0.borrow_mut().asked.push("session");
            self.0.borrow().session
        }

        fn endpoints(&mut self) -> Result<Vec<Endpoint>, String> {
            self.0.borrow_mut().asked.push("endpoints");
            Ok(vec![endpoint(1, Presence::Active)])
        }

        fn effects(&mut self, endpoint: &str) -> Option<FxState> {
            assert_eq!(endpoint, ENDPOINT);
            self.0.borrow_mut().asked.push("effects");
            self.0.borrow().effects.clone()
        }

        fn sessions(&mut self, endpoint: &str) -> Option<Vec<Option<Session>>> {
            assert_eq!(endpoint, ENDPOINT);
            self.0.borrow_mut().asked.push("sessions");
            self.0.borrow().sessions.clone()
        }
    }

    impl Scripted {
        fn asked(&self) -> Vec<&'static str> {
            std::mem::take(&mut self.0.borrow_mut().asked)
        }
    }

    fn at(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    #[test]
    fn what_changes_rarely_is_asked_for_every_second_and_the_rest_with_every_look() {
        let directory = Directory::new();
        let mut journal = directory.install(Some("efx"));
        let world = Scripted::default();
        world.0.borrow_mut().effects = Some(slots(&[(OURS, true)], false));
        let mut looker = Looker::new(world.clone(), Some(directory.place()), true, US);
        let seen = looker.look(at(0));
        assert!(matches!(seen.installation, Installation::Whole(_)));
        assert!(seen.claimed && seen.changes == 1);
        assert_eq!(seen.endpoints, Ok(vec![endpoint(1, Presence::Active)]));
        assert!(seen.effects.is_some());
        let everything = ["session", "endpoints", "effects", "sessions"];
        assert_eq!(world.asked(), everything);
        looker.look(at(500));
        assert_eq!(world.asked(), ["sessions"]);
        looker.look(at(1_000));
        assert_eq!(world.asked(), everything);
        // Installed anew: nothing of before is taken for it.
        journal.backup.slot = Some("sfx".to_owned());
        journal.save().unwrap();
        world.0.borrow_mut().effects = None;
        let seen = looker.look(at(1_500));
        assert_eq!((seen.changes, seen.effects.is_none()), (2, true));
        assert_eq!(world.asked(), everything);
    }

    #[test]
    fn another_program_records_if_it_is_active_and_not_this_one() {
        let directory = Directory::new();
        directory.install(Some("efx"));
        let world = Scripted::default();
        let mut looker = Looker::new(world.clone(), Some(directory.place()), true, US);
        let session = |process, active| Some(Session { process, active });
        for (sessions, others) in [
            (None, None),
            (Some(vec![]), Some(false)),
            (Some(vec![session(US, true)]), Some(false)),
            (Some(vec![session(8, false)]), Some(false)),
            (
                Some(vec![session(US, true), session(8, false), session(9, true)]),
                Some(true),
            ),
            // One that gave no answer hides nobody who records, and could
            // itself be the only one who does.
            (Some(vec![None, session(9, true)]), Some(true)),
            (Some(vec![session(9, true), None]), Some(true)),
            (Some(vec![session(US, true), None]), None),
        ] {
            world.0.borrow_mut().sessions = sessions.clone();
            let seen = looker.look(at(0));
            assert_eq!(seen.others_recording, others, "{sessions:?}");
        }
    }

    #[test]
    fn who_is_in_front_of_the_machine_holds_until_windows_says_otherwise() {
        let world = Scripted::default();
        let mut looker = Looker::new(world.clone(), None, true, US);
        let mut look = |now, says| {
            world.0.borrow_mut().session = says;
            looker.look(at(now)).session_active
        };
        assert!(look(0, None), "whoever has started this");
        assert!(!look(1_000, Some(false)));
        assert!(!look(2_000, None));
        assert!(look(3_000, Some(true)));
    }

    #[test]
    fn while_a_setup_works_the_sound_of_the_machine_is_left_alone() {
        let directory = Directory::new();
        let mut journal = directory.install(Some("efx"));
        let world = Scripted::default();
        world.0.borrow_mut().effects = Some(slots(&[(OURS, true)], false));
        world.0.borrow_mut().sessions = Some(vec![]);
        let mut looker = Looker::new(world.clone(), Some(directory.place()), true, US);
        looker.look(at(0));
        world.asked();
        journal.backup.slot = None;
        journal.save().unwrap();
        for now in [1_000, 2_000, 3_000] {
            let seen = looker.look(at(now));
            assert_eq!(seen.installation, Installation::Changing);
            assert_eq!(world.asked(), ["session"]);
            // The microphones are those of before, and nothing else is known.
            assert_eq!(seen.endpoints.map(|found| found.len()), Ok(1));
            assert!(seen.effects.is_none() && seen.others_recording.is_none());
        }
        // Left behind, there is nothing to spare.
        assert_eq!(
            looker.look(at(9_000)).installation,
            Installation::Unfinished { older_kept: false }
        );
        assert_eq!(world.asked(), ["session", "endpoints"]);
    }

    #[test]
    fn a_machine_that_does_not_say_where_the_setup_is_has_no_known_installation() {
        let mut looker = Looker::new(Scripted::default(), None, false, US);
        let seen = looker.look(at(0));
        assert_eq!(seen.installation, Installation::Unreadable);
        assert!(!seen.claimed && seen.endpoints.is_ok());
    }
}
