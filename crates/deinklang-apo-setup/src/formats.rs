//! What Windows keeps of a microphone's formats, and giving it back.
//!
//! Next to the key with the effects, Windows keeps the formats it worked out
//! for the microphone and its kinds of recording ([`names::is_format`]). The
//! setup does not write them, but what it does can cost them: seen on
//! Windows 11 with an effect of the driver that fails for one kind of
//! recording, an effect tried in another slot made Windows drop nearly all of
//! them, and because working them out anew needs that effect, it could not.
//! From then on no program got the microphone, whatever was put back in the
//! effects key, across restarts of the computer too. Written back by hand
//! while the audio services ran, the microphone opened at once, and still did
//! after they were restarted.
//!
//! So they are in the backup before the first change
//! ([`Journal::keep_formats`]), and every way back has two steps:
//!
//! 1. With the audio services stopped, right after the effects are as before,
//!    what is missing is written ([`put_back`]). Should the program be ended
//!    then, or the microphone not be there, this much is done.
//! 2. Once they run, every kind of recording is opened once, and what is
//!    missing after that is written ([`revive`]). Windows reads the effects
//!    anew when it starts, and was seen to drop the values as late as that,
//!    or when the first recording failed. On a healthy microphone it drops
//!    them as well after a change of the effects, and has them again after
//!    the recordings; then there is nothing left to do.
//!
//! A value that is there is never written over. Where the microphone was dead
//! the values were missing and not wrong, so nothing speaks for it, and one
//! that differs is newer: somebody chose another format since. What is
//! missing then belongs to the old format, and is only written if the
//! microphone does not open without it.

use std::io;

use crate::endpoint::Presence;
use crate::install::System;
use crate::journal::{self, Format, Journal};
use crate::names;
use crate::registry::{REG_BINARY, Registry, Value, same_name};
use crate::selftest::{StreamFault, StreamMode};
use crate::text;

/// The longest value that is kept. Those seen have 48 bytes at most; the
/// limit keeps the backup, which is written anew with every change, small.
pub const LONGEST: usize = 1024;

/// Whether this is such a value, and one the backup may name.
pub fn is_kept(name: &str, value: &Value) -> bool {
    names::is_format(name) && value.kind == REG_BINARY && value.data.len() <= LONGEST
}

/// The values a microphone has now.
pub fn read(registry: &dyn Registry, endpoint: &str) -> io::Result<Vec<Format>> {
    let key = names::properties_key(journal::guid_of(endpoint));
    let values = registry.values(&key)?;
    Ok(values
        .into_iter()
        .filter(|(name, value)| is_kept(name, value))
        .map(|(name, value)| Format::new(endpoint, &name, &value))
        .collect())
}

/// How a microphone's values stand against those in the backup.
#[derive(Default)]
struct Compared {
    missing: Vec<Format>,
    /// The names of those that hold something else.
    changed: Vec<String>,
}

fn compare(registry: &dyn Registry, kept: &[Format]) -> io::Result<Compared> {
    let mut compared = Compared::default();
    for format in kept {
        let key = names::properties_key(journal::guid_of(&format.endpoint));
        match registry.get(&key, &format.name)? {
            // It went with a driver; there is nothing to put the value into.
            None if !registry.key_exists(&key)? => {}
            None => compared.missing.push(format.clone()),
            // Windows writes this one anew at every start.
            Some(_) if same_name(&format.name, names::PERIOD) => {}
            Some(now) if now == format.value()? => {}
            Some(_) => compared.changed.push(format.name.clone()),
        }
    }
    Ok(compared)
}

fn write(registry: &mut dyn Registry, missing: &[Format]) -> io::Result<()> {
    for format in missing {
        let key = names::properties_key(journal::guid_of(&format.endpoint));
        registry.set(&key, &format.name, &format.value()?)?;
    }
    registry.flush()
}

/// The first step, for every microphone the backup has values of. What fails
/// is said and tried again in the second.
pub fn put_back(system: &mut dyn System, journal: &Journal) {
    for endpoint in journal.microphones_with_formats() {
        let kept = journal.formats_of(&endpoint);
        let result = compare(system, &kept).and_then(|compared| {
            if compared.missing.is_empty() || !compared.changed.is_empty() {
                return Ok(0);
            }
            write(system, &compared.missing).map(|()| compared.missing.len())
        });
        match result {
            Ok(0) => {}
            Ok(count) => system.say(&text::formats_put_back(count)),
            Err(error) => system.say(&text::formats_not_put_back(&error)),
        }
    }
}

/// What came of the second step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Revived {
    /// An ordinary recording opens. `differences` says what is not as the
    /// backup has it, one line each.
    Opens { differences: Vec<String> },
    /// It does not open, for this reason, although nothing is missing.
    Shut(String),
    /// Windows does not offer the microphone, or the backup has no values of
    /// it, so nothing was tried.
    NotTried,
    /// A value is missing and could not be written.
    NotWritten(String),
}

/// Opens every kind of recording once: only that shows Windows what it lacks,
/// and one that fails can be what makes it drop the values. Returns what the
/// ordinary one came to.
fn open_all(system: &mut dyn System, endpoint: &str) -> Result<(), StreamFault> {
    let ordinary = system.try_microphone(endpoint, StreamMode::Default);
    for mode in StreamMode::ALL {
        if mode != StreamMode::Default {
            // Whether these open is not for here: they may never have.
            let _ = system.try_microphone(endpoint, mode);
        }
    }
    ordinary
}

/// The second step for one microphone, with the audio services running.
pub fn revive(system: &mut dyn System, journal: &Journal, endpoint: &str) -> Revived {
    let kept = journal.formats_of(endpoint);
    if kept.is_empty() || system.wait_for_microphone(endpoint).is_err() {
        return Revived::NotTried;
    }
    match revive_offered(system, &kept, endpoint) {
        Ok(revived) => revived,
        Err(error) => {
            system.say(&text::formats_not_put_back(&error));
            Revived::NotWritten(error.to_string())
        }
    }
}

fn revive_offered(system: &mut dyn System, kept: &[Format], endpoint: &str) -> io::Result<Revived> {
    let mut opened = open_all(system, endpoint);
    let compared = compare(system, kept)?;
    if !compared.missing.is_empty() {
        if opened.is_ok() && !compared.changed.is_empty() {
            system.say(&text::formats_left(&compared.changed));
        } else {
            write(system, &compared.missing)?;
            system.say(&text::formats_put_back(compared.missing.len()));
            opened = open_all(system, endpoint);
        }
    }
    let fault = match opened {
        Ok(()) => {
            let now = compare(system, kept)?;
            if !now.missing.is_empty() && compared.changed.is_empty() {
                // Written a third time they would go the same way.
                system.say(text::FORMATS_DROPPED_AGAIN);
            }
            let missing = now.missing.iter().map(|format| &format.name);
            let gone = missing.map(|name| format!("{name} is not there any more"));
            let changed = now.changed.iter();
            let changed = changed.map(|name| format!("{name} holds another value"));
            return Ok(Revived::Opens {
                differences: gone.chain(changed).collect(),
            });
        }
        Err(fault) => fault,
    };
    let (StreamFault::Denied(reason)
    | StreamFault::Unavailable(reason)
    | StreamFault::Refused(reason)
    | StreamFault::Unclear(reason)) = fault;
    Ok(Revived::Shut(reason))
}

/// The same for the microphones the installation is not on: the one an
/// effect was moved away from, or was to be moved to. Their values leave the
/// backup, unless one could not be written; then `uninstall` tries again.
/// The audio services have run for a while, so the list tells which of them
/// are there, and nobody waits for one that was pulled out.
pub fn revive_others(system: &mut dyn System, journal: &mut Journal) {
    let current = journal.backup.endpoint.clone();
    for other in journal.microphones_with_formats() {
        if same_name(&other, &current) {
            continue;
        }
        let revived = if is_there(system, &other) {
            revive(system, journal, &other)
        } else {
            Revived::NotTried
        };
        match revived {
            Revived::NotWritten(_) => continue,
            Revived::Shut(reason) => system.say(&text::other_microphone_shut(&reason)),
            Revived::Opens { .. } | Revived::NotTried => {}
        }
        journal.forget_formats_of(&other);
    }
}

/// Whether Windows offers a microphone. While that cannot be told, as with
/// the audio services stopped, it counts as there.
pub fn is_there(system: &mut dyn System, endpoint: &str) -> bool {
    let Ok(endpoints) = system.endpoints() else {
        return true;
    };
    endpoints
        .iter()
        .any(|known| same_name(&known.id, endpoint) && known.presence == Presence::Active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::Endpoint;
    use crate::endpoint::tests::{GUID, endpoint};
    use crate::install::tests::{
        BUILD, EVERY_STREAM, FakeSystem, KeptFormats, LostAgain, bare_machine, ended, kept_values,
        microphone, request, with_formats,
    };
    use crate::install::{Request, install, uninstall};
    use crate::journal::tests::Scratch;
    use crate::names::pid;
    use crate::plan::Slot;
    use crate::registry::memory::MemoryRegistry;
    use deinklang_service::attach::Outcome;
    use std::path::Path;

    const OLDER: u64 = 0x0D;

    /// What a recording runs into while the values are gone: the two errors
    /// of the trials. The first says that it was an effect, the second leaves
    /// that open, and the setup goes another way after each.
    fn faults() -> [StreamFault; 2] {
        [
            StreamFault::Refused("%1 is not a valid Win32 application. (0x800700C1)".to_owned()),
            StreamFault::Unclear("Unspecified error (0x80004005)".to_owned()),
        ]
    }

    const AGAIN: [LostAgain; 3] = [
        LostAgain::Never,
        LostAgain::AtTheStart,
        LostAgain::WithTheRecordingThatFails,
    ];

    fn other() -> Endpoint {
        endpoint(2, "Headset (A50)", Presence::Active)
    }

    /// Two microphones with the formats Windows keeps, the first with an
    /// effect of its driver.
    fn machine() -> MemoryRegistry {
        let driver = [(&*names::fx(pid::MODE), Value::string("{driver mfx}"))];
        let one = with_formats(bare_machine(), GUID).with(&names::fx_key(GUID), &driver);
        with_formats(one, other().guid())
    }

    /// That machine, on which the effect runs as endpoint effect, costs the
    /// formats as stream effect, and the driver's effect fails.
    fn system(fault: &StreamFault, again: LostAgain) -> FakeSystem {
        let mut system = FakeSystem::new(machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        system.endpoints.push(other());
        system.registry.flush().unwrap();
        system.formats = Some(KeptFormats {
            lost_in: vec![Slot::Stream],
            again,
            driver_fails: true,
            fault: Some(fault.clone()),
            ..KeptFormats::default()
        });
        system
    }

    /// Every way Windows can go about it.
    fn each(check: impl Fn(FakeSystem, &str)) {
        for fault in faults() {
            for again in AGAIN {
                let when = format!("{fault:?}, lost again: {again:?}");
                check(system(&fault, again), &when);
            }
        }
    }

    fn plain() -> Request<'static> {
        Request {
            microphone: None,
            allow_unsigned: false,
            mode: None,
            slot: None,
            verify: true,
            replace: false,
            downgrade: false,
        }
    }

    /// Puts an older build on the first microphone, and has one to install
    /// that runs in no slot.
    fn with_an_older_one(system: &mut FakeSystem, backup: &Path) {
        system.carries = OLDER;
        let outcome = install(system, backup, &request(&microphone()));
        assert_eq!(outcome, Outcome::FINISHED, "{:?}", system.said);
        system.carries = BUILD;
        system.broken = vec![BUILD];
        system.fresh();
    }

    fn assert_alive(system: &mut FakeSystem, when: &str) {
        for microphone in [microphone(), other()] {
            assert!(system.opens(&microphone.id), "{when}: {:?}", system.said);
            let key = names::properties_key(microphone.guid());
            for (name, value) in kept_values() {
                let now = system.registry.get(&key, name).unwrap();
                assert_eq!(now, Some(value), "{when}: {name}");
            }
        }
    }

    fn assert_untouched(system: &mut FakeSystem, when: &str) {
        assert_alive(system, when);
        assert_eq!(system.registry.contents(), machine().contents(), "{when}");
    }

    /// What Windows did to the microphones of the trials, all at once.
    fn lose(system: &mut FakeSystem, microphone: &Endpoint) {
        system.drop_formats(&microphone.id);
        assert!(!system.has_formats(&microphone.id));
    }

    #[test]
    fn an_update_refused_in_every_slot_leaves_the_microphone_alive() {
        each(|mut system, when| {
            let scratch = Scratch::new();
            with_an_older_one(&mut system, &scratch.file());
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert!(
                matches!(outcome, Outcome::WentBack | Outcome::MicrophoneUnavailable),
                "{when}: {outcome:?}"
            );
            assert!(system.said("Trying the stream effect"), "{when}");
            assert!(system.said(text::came_to(Outcome::WentBack)), "{when}");
            assert!(!system.said(text::BACK_UNCLEAR), "{when}");
            assert_eq!(system.attached(&microphone().id), [Slot::Endpoint]);
            assert_alive(&mut system, when);

            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert_untouched(&mut system, when);
        });
    }

    #[test]
    fn a_slot_that_was_tried_and_taken_back_leaves_the_microphone_alive() {
        each(|mut system, when| {
            let scratch = Scratch::new();
            let microphone = microphone();
            let asked = Request {
                slot: Some(Slot::Stream),
                ..request(&microphone)
            };
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert!(!matches!(outcome, Outcome::Done { .. }), "{when}");
            // It is, so it may be said.
            assert!(system.said("Everything is as it was before."), "{when}");
            assert!(!scratch.file().exists(), "{when}");
            assert_untouched(&mut system, when);
        });
    }

    #[test]
    fn a_slot_is_not_judged_by_what_the_one_before_it_cost() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        system.formats.as_mut().unwrap().lost_in = vec![Slot::Endpoint];
        system.working = vec![(Slot::Stream, EVERY_STREAM.to_vec())];
        let outcome = install(&mut system, &scratch.file(), &request(&microphone()));
        assert_eq!(outcome, Outcome::FINISHED, "{:?}", system.said);
        assert_eq!(system.attached(&microphone().id), [Slot::Stream]);
    }

    #[test]
    fn a_removal_brings_a_microphone_back_that_lost_its_formats_meanwhile() {
        each(|mut system, when| {
            let scratch = Scratch::new();
            with_an_older_one(&mut system, &scratch.file());
            lose(&mut system, &microphone());
            assert!(!system.opens(&microphone().id), "{when}");
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert!(system.said("written back"), "{when}");
            assert_untouched(&mut system, when);
        });
    }

    /// Does an update on a machine that runs into trouble before one change
    /// after the other, until there are no more.
    fn at_every_change(act: impl Fn(&mut FakeSystem, &Path, usize) -> bool) {
        for fault in faults() {
            for again in AGAIN {
                for at in 1.. {
                    let scratch = Scratch::new();
                    let mut system = system(&fault, again);
                    with_an_older_one(&mut system, &scratch.file());
                    if !act(&mut system, &scratch.file(), at) {
                        assert!(at > 40, "{at}");
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn wherever_an_update_is_broken_off_the_next_run_brings_the_microphone_back() {
        for removing in [true, false] {
            at_every_change(|system, backup, at| {
                let was_ended = ended(system, at, |system| {
                    install(system, backup, &plain());
                });
                system.end_at = None;
                // The computer was started anew.
                system.audio_running = false;
                system.start_audio().unwrap();
                system.fresh();
                let when = format!("ended before change {at}, removing: {removing}");
                if removing {
                    assert_eq!(uninstall(system, backup), Outcome::FINISHED, "{when}");
                    assert_untouched(system, &when);
                } else {
                    install(system, backup, &plain());
                    assert_alive(system, &when);
                    assert_eq!(system.attached(&microphone().id), [Slot::Endpoint]);
                }
                was_ended
            });
        }
    }

    #[test]
    fn whichever_change_of_an_update_fails_a_removal_brings_the_microphone_back() {
        at_every_change(|system, backup, at| {
            let next = system.changes + at;
            system.fail_at = Some(next);
            let outcome = install(system, backup, &plain());
            let when = format!("change {at} failed: {outcome:?}");
            let failed = system.changes >= next;
            // Either it lives, or the backup still has what it lacks.
            let alive = system.opens(&microphone().id);
            assert!(alive || backup.exists(), "{when}");
            system.audio_running |= system.start_audio().is_ok();
            assert_eq!(uninstall(system, backup), Outcome::FINISHED, "{when}");
            assert_alive(system, &when);
            failed
        });
    }

    #[test]
    fn a_value_somebody_changed_is_left_alone_and_named() {
        let changed = Value {
            kind: REG_BINARY,
            data: vec![9; 48],
        };
        let (name, _) = &kept_values()[0];
        let (missing, _) = &kept_values()[1];
        let key = names::properties_key(GUID);
        // While it opens, nothing of the old format is mixed in; if it does
        // not, what is missing comes back, and only that.
        for driver_fails in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            with_an_older_one(&mut system, &scratch.file());
            if driver_fails {
                lose(&mut system, &microphone());
            } else {
                system.formats = None;
                system.registry.delete_value(&key, missing).unwrap();
            }
            system.registry.set(&key, name, &changed).unwrap();
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            let now = |name| system.registry.get(&key, name).unwrap();
            assert_eq!(now(name), Some(changed.clone()));
            assert_eq!(now(missing).is_some(), driver_fails);
            assert_eq!(
                system.said("changed since it was noted down"),
                !driver_fails
            );
            assert_eq!(system.said(&format!("as it is: {name}")), !driver_fails);
        }
    }

    #[test]
    fn a_format_chosen_since_the_installation_is_the_one_that_comes_back() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::AtTheStart);
        with_an_older_one(&mut system, &scratch.file());
        let key = names::properties_key(GUID);
        let chosen = Value {
            kind: REG_BINARY,
            data: vec![9; 48],
        };
        let (name, _) = &kept_values()[0];
        system.registry.set(&key, name, &chosen).unwrap();
        // In no other slot, or Windows would work them out anew there.
        let asked = Request {
            slot: Some(Slot::Stream),
            ..plain()
        };
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert_eq!(outcome, Outcome::WentBack);
        assert!(system.opens(&microphone().id));
        assert_eq!(system.registry.get(&key, name).unwrap(), Some(chosen));
    }

    #[test]
    fn a_backup_of_an_older_setup_has_none_and_works_as_before() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.forget_formats_of(&microphone().id);
        journal.save().unwrap();
        let text = std::fs::read_to_string(scratch.file()).unwrap();
        assert!(!text.contains("formats"), "{text}");

        // An update notes them down before it changes anything.
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::WentBack);
        assert_alive(&mut system, "updated");
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(
            journal.formats_of(&microphone().id).len(),
            kept_values().len()
        );

        // Removed without them: nothing is claimed of what was not looked at.
        journal.forget_formats_of(&microphone().id);
        journal.save().unwrap();
        system.fresh();
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_untouched(&mut system, "removed");
        assert_eq!(system.recordings, 0);
    }

    #[test]
    fn what_cannot_be_written_back_stays_in_the_backup_for_the_next_removal() {
        for installing in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            let microphone = microphone();
            if installing {
                // With the brace, or it would be the key of the effects too.
                system.registry.refuse = vec![r"}\properties".to_owned()];
                let asked = Request {
                    slot: Some(Slot::Stream),
                    ..request(&microphone)
                };
                let outcome = install(&mut system, &scratch.file(), &asked);
                assert_eq!(outcome, Outcome::Failed);
                assert!(!system.said("Everything is as it was"));
            } else {
                with_an_older_one(&mut system, &scratch.file());
                lose(&mut system, &microphone);
                system.registry.refuse = vec![r"}\properties".to_owned()];
                let outcome = uninstall(&mut system, &scratch.file());
                assert_eq!(outcome, Outcome::Failed);
            }
            assert!(system.said(text::FORMATS_STILL_MISSING));
            assert!(system.said("access denied"));
            assert!(system.attached(&microphone.id).is_empty());
            assert!(scratch.file().exists());

            system.registry.refuse.clear();
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert!(!scratch.file().exists());
            assert_untouched(&mut system, "the second time");
        }
    }

    #[test]
    fn a_microphone_that_does_not_open_all_the_same_is_not_called_as_before() {
        for removing in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            if removing {
                with_an_older_one(&mut system, &scratch.file());
            } else {
                system.working.clear();
                // The check before the first change still gets through.
                system.recordings_that_open = 1;
            }
            system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
            if removing {
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            } else {
                install(&mut system, &scratch.file(), &request(&microphone()));
            }
            assert!(system.said(&text::shut_without_us("in use")));
            assert!(!system.said("is as it was before"));
            assert!(!scratch.file().exists());
            assert_untouched(&mut system, "in use");
        }
    }

    #[test]
    fn what_windows_makes_different_is_not_called_as_before() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        system.working.clear();
        system.formats = None;
        let (name, _) = &kept_values()[0];
        let changed = Value {
            kind: REG_BINARY,
            data: vec![9; 48],
        };
        let key = names::properties_key(GUID);
        // Windows writes it while a slot is tried.
        system.windows_writes_formats = vec![(1, *name, changed.clone())];
        install(&mut system, &scratch.file(), &request(&microphone()));
        assert!(system.said(&format!("{name} holds another value")));
        assert!(!system.said("is as it was before"));
        assert_eq!(system.registry.get(&key, name).unwrap(), Some(changed));
    }

    #[test]
    fn values_that_do_not_stay_are_named_and_not_called_as_before() {
        for removing in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::WithEveryRecordingThatFails);
            if removing {
                with_an_older_one(&mut system, &scratch.file());
                system
                    .formats
                    .as_mut()
                    .unwrap()
                    .cost
                    .insert(microphone().id);
                uninstall(&mut system, &scratch.file());
            } else {
                system.working.clear();
                install(&mut system, &scratch.file(), &request(&microphone()));
                assert!(system.said("is not there any more"));
            }
            assert!(system.said(text::FORMATS_DROPPED_AGAIN));
            assert!(!system.said("is as it was before"));
        }
    }

    #[test]
    fn a_microphone_that_is_not_there_gets_what_can_be_given_without_it() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        lose(&mut system, &microphone());
        system.endpoints[0].presence = Presence::Unplugged;
        system.waits = 0;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_eq!(system.recordings, 0);
        assert_eq!(system.waits, 0, "that takes a while on Windows");
        assert_untouched(&mut system, "unplugged");
    }

    #[test]
    fn of_a_microphone_that_went_away_only_the_registry_is_called_as_before() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        system.working.clear();
        // Offered for the check before the first change, and not after.
        system.away_after = Some(1);
        install(&mut system, &scratch.file(), &request(&microphone()));
        assert!(system.said("The registry is as it was before."));
        assert!(!system.said("Everything is"));
        assert_untouched(&mut system, "away");
    }

    #[test]
    fn the_microphone_an_effect_moves_away_from_stays_alive_too() {
        // Whether the new build stays on the other one or not.
        for stays in [true, false] {
            each(|mut system, when| {
                let scratch = Scratch::new();
                with_an_older_one(&mut system, &scratch.file());
                if stays {
                    system.broken.clear();
                }
                // Whatever it was that cost them there, too.
                system
                    .formats
                    .as_mut()
                    .unwrap()
                    .lost_in
                    .push(Slot::Endpoint);
                system.stop_audio().unwrap();
                system.start_audio().unwrap();
                assert!(!system.has_formats(&microphone().id));
                system.formats.as_mut().unwrap().lost_in.clear();
                system.fresh();

                let to = other();
                install(&mut system, &scratch.file(), &request(&to));
                let when = format!("{when}, stays: {stays}");
                assert_alive(&mut system, &when);
                // Only those of the microphone it is on are kept.
                let journal = Journal::load(&scratch.file()).unwrap().unwrap();
                let on = if stays { to } else { microphone() };
                assert_eq!(journal.backup.endpoint, on.id, "{when}");
                assert_eq!(journal.microphones_with_formats(), [on.id], "{when}");
            });
        }
    }

    #[test]
    fn wherever_a_move_is_broken_off_both_microphones_come_back() {
        for again in AGAIN {
            for at in 1.. {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], again);
                with_an_older_one(&mut system, &scratch.file());
                system.broken.clear();
                let to = other();
                let was_ended = ended(&mut system, at, |system| {
                    install(system, &scratch.file(), &request(&to));
                });
                system.end_at = None;
                if !was_ended {
                    assert!(at > 20, "{at}");
                    break;
                }
                // What it cost them so far, in the worst case.
                let journal = Journal::load(&scratch.file()).unwrap().unwrap();
                for on_record in journal.microphones_with_formats() {
                    system.drop_formats(&on_record);
                    let formats = system.formats.as_mut().unwrap();
                    formats.cost.insert(on_record);
                }
                system.audio_running = false;
                let when = format!("{again:?}, ended before change {at}");
                let outcome = uninstall(&mut system, &scratch.file());
                assert_eq!(outcome, Outcome::FINISHED, "{when}");
                assert_untouched(&mut system, &when);
            }
        }
    }

    /// A removal, or a move to the second microphone, with the values of the
    /// other one gone.
    fn with_two_on_record(moving: bool, spoil: impl Fn(&mut FakeSystem)) -> (FakeSystem, bool) {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::AtTheStart);
        with_an_older_one(&mut system, &scratch.file());
        system.broken.clear();
        let from = if moving { microphone() } else { other() };
        if !moving {
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            let formats = read(&system, &from.id).unwrap();
            journal.keep_formats(formats, false).unwrap();
        }
        lose(&mut system, &from);
        system
            .formats
            .as_mut()
            .unwrap()
            .cost
            .insert(from.id.clone());
        spoil(&mut system);
        if moving {
            install(&mut system, &scratch.file(), &request(&other()));
        } else {
            uninstall(&mut system, &scratch.file());
        }
        let on_record = Journal::load(&scratch.file())
            .unwrap()
            .is_some_and(|journal| journal.microphones_with_formats().contains(&from.id));
        (system, on_record)
    }

    #[test]
    fn the_other_microphone_is_named_if_it_stays_shut_and_kept_on_record_if_it_has_to_be() {
        for moving in [false, true] {
            // A driver's effect that fails and keeps the values from staying.
            let (system, on_record) = with_two_on_record(moving, |system| {
                let formats = system.formats.as_mut().unwrap();
                formats.again = LostAgain::WithEveryRecordingThatFails;
                system.shut_whatever = vec![if moving { microphone().id } else { other().id }];
            });
            assert!(system.said(&text::other_microphone_shut("shut")));
            assert!(!on_record, "{moving}");

            let (system, on_record) = with_two_on_record(moving, |system| {
                let guid = if moving {
                    GUID.to_owned()
                } else {
                    other().guid().to_owned()
                };
                system.registry.refuse = vec![format!(r"{guid}\properties")];
            });
            assert!(system.said("access denied"), "{moving}");
            assert!(on_record, "{moving}");
            assert_eq!(system.said(text::FORMATS_STILL_MISSING), !moving);
        }
        // One that was pulled out is not waited for.
        let (system, on_record) = with_two_on_record(false, |system| {
            system.endpoints[1].presence = Presence::Unplugged;
        });
        assert!(system.has_formats(&microphone().id) && !on_record);
    }

    #[test]
    fn the_effect_moves_away_from_a_microphone_that_was_pulled_out() {
        let (system, on_record) = with_two_on_record(true, |system| {
            system.endpoints[0].presence = Presence::Unplugged;
        });
        assert_eq!(system.attached(&other().id), [Slot::Endpoint]);
        assert!(!on_record);
    }

    #[test]
    fn a_microphone_counts_as_there_while_that_cannot_be_told() {
        let mut system = system(&faults()[0], LostAgain::Never);
        assert!(is_there(&mut system, &other().id));
        assert!(!is_there(&mut system, "{another}"));
        system.failing.push("list microphones");
        assert!(is_there(&mut system, "{another}"));
    }

    #[test]
    fn a_microphone_that_works_out_its_formats_anew_is_not_interfered_with() {
        // Healthy: Windows drops them whenever the effects change, and has
        // them again once somebody records.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::AtTheStart);
        let formats = system.formats.as_mut().unwrap();
        formats.driver_fails = false;
        // As the last start with the effect leaves it.
        formats.cost.insert(microphone().id);
        let outcome = install(&mut system, &scratch.file(), &request(&microphone()));
        assert_eq!(outcome, Outcome::FINISHED);
        assert!(system.has_formats(&microphone().id));
        system
            .formats
            .as_mut()
            .unwrap()
            .cost
            .insert(microphone().id);
        system.fresh();
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_untouched(&mut system, "healthy");
        assert!(!system.said("formats"), "{:?}", system.said);
    }

    #[test]
    fn the_backup_only_takes_what_it_may_name() {
        let value = |kind, length| Value {
            kind,
            data: vec![0; length],
        };
        let name = kept_values()[0].0;
        assert!(is_kept(name, &value(REG_BINARY, LONGEST)));
        assert!(!is_kept(name, &value(REG_BINARY, LONGEST + 1)));
        assert!(!is_kept(name, &value(crate::registry::REG_SZ, 2)));
        assert!(!is_kept("Name", &value(REG_BINARY, 2)));
        // The microphone's name is in the same key.
        let kept = read(&machine(), &microphone().id).unwrap();
        assert_eq!(kept.len(), kept_values().len());
    }
}
