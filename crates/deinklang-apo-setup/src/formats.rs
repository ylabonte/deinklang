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
//! So what Windows held without our effect is in the backup before the first
//! change ([`Journal::keep_formats`]), and nothing it makes of the formats
//! while the effect is on the microphone gets there. Every way back has two
//! steps:
//!
//! 1. With the audio services stopped, right after the effects are as before,
//!    what is missing is written ([`put_back`]). Should the program be ended
//!    then, or the microphone not be there, this much is done.
//! 2. Once they run, every kind of recording is opened once, and what is
//!    missing after that is written ([`look`]). Windows reads the effects
//!    anew when it starts, and was seen to drop the values as late as that,
//!    or when the first recording failed. On a healthy microphone it drops
//!    them as well after a change of the effects, and has them again after
//!    the recordings; then there is nothing left to do.
//!
//! A value that is there is never written over: the user may have chosen
//! another format since. Only what is missing comes from the backup.
//!
//! The backup may hold the only copy. So it goes only if nothing was
//! missing, or if the audio services started after the values were written,
//! an ordinary recording opened, and they were still there. Whatever else it
//! comes to, it stays for the next run, and says itself which microphone that
//! is about ([`Journal::doubt`]): the next run finds nothing missing. What a
//! look comes to is in the run's list of the microphones ([`crate::seen`]).

use std::io;

use crate::endpoint::Presence;
use crate::install::System;
use crate::journal::{self, Format, Journal};
use crate::names;
use crate::registry::{REG_BINARY, Registry, Value, same_name};
use crate::seen::Seen;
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

/// Writes those of a microphone's values that are missing, and says so.
/// Returns how many those were.
fn give_back(
    system: &mut dyn System,
    journal: &mut Journal,
    seen: &mut Seen,
    endpoint: &str,
) -> io::Result<usize> {
    let given = write_missing(system, journal, seen, endpoint);
    match &given {
        Ok(0) => {}
        Ok(count) => {
            let name = seen.name_of(system, endpoint);
            system.say(&text::formats_put_back(&name, *count));
        }
        Err(error) => {
            let name = seen.name_of(system, endpoint);
            system.say(&text::formats_not_put_back(&name, error));
        }
    }
    given
}

fn write_missing(
    system: &mut dyn System,
    journal: &mut Journal,
    seen: &mut Seen,
    endpoint: &str,
) -> io::Result<usize> {
    let key = &names::properties_key(journal::guid_of(endpoint));
    let on_record = journal.formats_of(endpoint);
    let mut written = 0;
    // It can go with a driver; then there is nothing to put a value into.
    if on_record.is_empty() || !system.key_exists(key)? {
        return Ok(written);
    }
    for format in on_record {
        let value = format.value()?;
        if system.get(key, &format.name)?.is_none() {
            journal.doubt(endpoint, seen.known_name(system, endpoint))?;
            system.set(key, &format.name, &value)?;
            written += 1;
        }
    }
    // Not flushed: whatever drops them from the backup does that first.
    Ok(written)
}

/// What Windows holds now that is not as the backup has it, for the user.
pub fn differences(system: &mut dyn System, journal: &Journal, seen: &mut Seen) -> Vec<String> {
    let mut found = Vec::new();
    for endpoint in journal.microphones_with_formats() {
        let name = seen.name_of(system, &endpoint);
        let key = names::properties_key(journal::guid_of(&endpoint));
        for format in journal.formats_of(&endpoint) {
            let what = match (system.get(&key, &format.name), format.value()) {
                (Ok(Some(now)), Ok(value)) if now == value => continue,
                (Ok(Some(_)), _) => "holds another value",
                (Ok(None), _) => "is missing",
                (Err(_), _) => "cannot be read",
            };
            found.push(format!("{} {what} ({name})", format.name));
        }
    }
    found
}

/// The first step, for every microphone the backup has values of. What fails
/// is said and tried again in the second.
pub fn put_back(system: &mut dyn System, journal: &mut Journal, seen: &mut Seen) {
    for endpoint in journal.microphones_with_formats() {
        let _ = give_back(system, journal, seen, &endpoint);
    }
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

/// The second step for one microphone, on record or not. What it comes to is
/// in the list. `away` is why it is not to be opened, or none if it is worth
/// waiting for. Returns whether values had to be written although the audio
/// services run: whether those last, only another start shows.
pub fn look(
    system: &mut dyn System,
    journal: &mut Journal,
    seen: &mut Seen,
    endpoint: &str,
    away: Option<&'static str>,
) -> bool {
    let offered = away.is_none() && system.wait_for_microphone(endpoint).is_ok();
    let opened = offered.then(|| open_all(system, endpoint));
    let given = give_back(system, journal, seen, endpoint);
    // What went with its driver has no use for them any more.
    let key = names::properties_key(journal::guid_of(endpoint));
    let in_doubt = journal.is_in_doubt(endpoint) && system.key_exists(&key).unwrap_or(true);
    let late = away != Some(text::NO_SOUND) && given.as_ref().is_ok_and(|count| *count > 0);

    let microphone = seen.of(endpoint);
    microphone.on_record = !journal.formats_of(endpoint).is_empty();
    match opened {
        Some(opened) => microphone.tried(opened),
        None => microphone.not_tried(away.unwrap_or(text::NOT_OFFERED)),
    }
    microphone.kept = match given {
        Err(error) => Some(error.to_string()),
        Ok(_) if late => Some(text::DROPPED_LATE.to_owned()),
        Ok(_) if in_doubt && !microphone.opens() => Some(text::NOT_SEEN.to_owned()),
        Ok(_) => None,
    };
    late
}

/// The same for the microphones a new installation is not on: the one an
/// effect was moved away from, or was to be moved to. Returns those whose
/// values may leave the backup ([`Journal::finish`]); after the others
/// `uninstall` looks. Nobody waits for one that was pulled out, or that
/// Windows does not offer yet.
pub fn look_at_others(
    system: &mut dyn System,
    journal: &mut Journal,
    seen: &mut Seen,
) -> Vec<String> {
    let mut others = seen.to_look_at();
    others.retain(|other| !same_name(other, &journal.backup.endpoint));
    others.retain(|other| {
        let away = (!is_there(system, other)).then_some(text::NOT_OFFERED);
        look(system, journal, seen, other, away);
        let microphone = seen.of(other);
        if microphone.on_record && microphone.unlooked.is_some() && microphone.kept.is_none() {
            microphone.kept = Some(text::NOT_SEEN.to_owned());
        }
        microphone.kept.is_none()
    });
    others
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
    use crate::endpoint::tests::{GUID, endpoint};
    use crate::endpoint::{Endpoint, NO_NAME};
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

    /// How many histories the dice play. 300,000 found nothing more; this many
    /// take a second or two.
    const HISTORIES: u64 = 4000;

    /// Said whenever the backup stays although the effect is gone.
    const KEPT: &str = "the backup was kept";

    fn value(byte: u8) -> Value {
        Value {
            kind: REG_BINARY,
            data: vec![byte; 48],
        }
    }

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

    /// The beginning of what is said of a microphone that did not open.
    fn shut(microphone: &Endpoint, reason: &str) -> String {
        let fault = StreamFault::Denied(reason.to_owned());
        let said = text::shut(&microphone.name, &fault, true);
        said.trim_end_matches('.').to_owned()
    }

    fn not_offered(microphone: &Endpoint, on_record: bool) -> String {
        text::not_looked_at(&microphone.name, text::NOT_OFFERED, on_record)
    }

    fn kept(microphone: &Endpoint) -> String {
        text::stays_in_the_backup(&microphone.name, text::NOT_SEEN)
    }

    /// The same, whatever the reason.
    fn stays_on_record(microphone: &Endpoint) -> String {
        format!("the formats of {} stays in the backup", microphone.name)
    }

    fn names_of(journal: &Journal) -> Seen {
        let mut seen = Seen::default();
        seen.know_all(&journal.backup);
        seen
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
        for (fault, stops_halfway) in faults().into_iter().zip([false, true]) {
            for again in AGAIN {
                for at in 1.. {
                    let scratch = Scratch::new();
                    let mut system = system(&fault, again);
                    system.stops_halfway = stops_halfway;
                    with_an_older_one(&mut system, &scratch.file());
                    if !act(&mut system, &scratch.file(), at) {
                        assert!(at > 30, "{at}");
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

    /// What has to hold after every run, whatever failed in it.
    fn assert_nothing_is_lost(
        system: &mut FakeSystem,
        backup: &Path,
        outcome: Outcome,
        when: &str,
    ) {
        let silent = outcome == Outcome::SoundNotStarted;
        assert!(system.audio_running || silent, "no sound, {when}");
        let journal = Journal::load(backup).unwrap();
        let on_record = journal.map_or(Vec::new(), |it| it.microphones_with_formats());
        for microphone in [microphone(), other()] {
            // Either it is as it was, or the backup still has what it lacks.
            let as_before = system.attached(&microphone.id).is_empty()
                && system.has_formats(&microphone.id)
                && system.opens(&microphone.id);
            let known = on_record.contains(&microphone.id);
            assert!(as_before || known, "{}, {when}", microphone.name);
        }
    }

    #[test]
    fn whichever_change_of_an_update_or_a_move_fails_a_removal_brings_the_microphones_back() {
        let to = other();
        for (asked, runs) in [
            (plain(), false),
            (request(&to), true),
            (request(&to), false),
        ] {
            at_every_change(|system, backup, at| {
                if runs {
                    system.broken.clear();
                }
                let next = system.changes + at;
                system.fail_at = Some(next);
                let outcome = install(system, backup, &asked);
                let when = format!("change {at} failed, {runs}: {outcome:?}");
                let failed = system.changes >= next;
                assert_nothing_is_lost(system, backup, outcome, &when);
                system.audio_running |= system.start_audio().is_ok();
                assert_eq!(uninstall(system, backup), Outcome::FINISHED, "{when}");
                assert_alive(system, &when);
                failed
            });
        }
    }

    #[test]
    fn only_what_is_missing_comes_from_the_backup() {
        let (name, _) = &kept_values()[0];
        let (missing, original) = &kept_values()[1];
        let key = names::properties_key(GUID);
        // Whether the microphone would open without them or not.
        for driver_fails in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            system.formats.as_mut().unwrap().driver_fails = driver_fails;
            with_an_older_one(&mut system, &scratch.file());
            lose(&mut system, &microphone());
            system.registry.set(&key, name, &value(9)).unwrap();
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            let now = |name| system.registry.get(&key, name).unwrap();
            assert_eq!(now(name), Some(value(9)));
            assert_eq!(now(missing).as_ref(), Some(original));
        }
    }

    #[test]
    fn what_windows_makes_of_the_formats_with_the_effect_is_no_original() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        // As in the dumps: others than before, and one more.
        let key = names::properties_key(GUID);
        let new = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},4";
        for name in [kept_values()[0].0, new] {
            system.registry.set(&key, name, &value(9)).unwrap();
        }
        system.broken.clear();
        assert!(matches!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::Done { .. }
        ));
        lose(&mut system, &microphone());
        system.registry.delete_value(&key, new).unwrap();
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_untouched(&mut system, "after an update");
    }

    #[test]
    fn a_format_chosen_since_the_installation_stays_over_a_way_back() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::AtTheStart);
        with_an_older_one(&mut system, &scratch.file());
        let key = names::properties_key(GUID);
        let chosen = value(9);
        let (name, _) = &kept_values()[0];
        system.registry.set(&key, name, &chosen).unwrap();
        // Windows does not drop it this time.
        system.formats.as_mut().unwrap().lost_in.clear();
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
    fn a_backup_of_an_older_setup_has_none_and_gets_none_while_the_effect_is_there() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.forget_formats_of(&microphone().id);
        journal.save().unwrap();
        system.broken.clear();
        install(&mut system, &scratch.file(), &plain());
        let text = std::fs::read_to_string(scratch.file()).unwrap();
        assert!(!text.contains("formats"), "{text}");

        // Whether the microphone opens is looked at all the same.
        system.fresh();
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_untouched(&mut system, "removed");
        assert_eq!(system.recordings, 1);
    }

    /// Takes the record away, as if an earlier setup had made the backup.
    fn without_a_record(backup: &Path) {
        let mut journal = Journal::load(backup).unwrap().unwrap();
        journal.forget_formats_of(&microphone().id);
        journal.save().unwrap();
    }

    #[test]
    fn without_a_record_a_dead_microphone_is_not_called_as_before() {
        for again in AGAIN {
            for removing in [false, true] {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], again);
                with_an_older_one(&mut system, &scratch.file());
                without_a_record(&scratch.file());
                let asked = Request {
                    slot: Some(Slot::Stream),
                    ..plain()
                };
                if removing {
                    lose(&mut system, &microphone());
                    assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
                } else {
                    let outcome = install(&mut system, &scratch.file(), &asked);
                    assert!(matches!(outcome, Outcome::NothingLoaded { .. }));
                    assert!(system.said(text::NONE_LEFT));
                }
                assert!(!system.opens(&microphone().id));
                assert!(!system.said("is as it was before"), "{:?}", system.said);
                assert!(system.said(&shut(&microphone(), "%1 is not a valid")));
                assert!(system.said(text::NO_RECORD));
            }
        }
    }

    #[test]
    fn everything_is_as_before_only_if_every_microphone_was_seen_to_open() {
        // The effect was to move, and the older one cannot come back.
        for on_record in [true, false] {
            for opens in [true, false] {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], LostAgain::Never);
                with_an_older_one(&mut system, &scratch.file());
                if !on_record {
                    without_a_record(&scratch.file());
                }
                system.libraries.clear();
                if !opens {
                    system.shut_whatever = vec![microphone().id];
                }
                let to = other();
                install(&mut system, &scratch.file(), &request(&to));
                assert!(system.said(text::NO_WAY_BACK));
                let everything = system.said("Everything is as it was before");
                assert_eq!(everything, on_record && opens, "{:?}", system.said);
                let registry = system.said("The registry is as it was before");
                assert_eq!(registry, on_record && !opens, "{:?}", system.said);
                let named = system.said(&shut(&microphone(), "shut"));
                assert_eq!(named, !opens, "{:?}", system.said);
                let names = &microphone().name;
                let unknown = text::taken_back_without_a_record(names, opens);
                assert_eq!(system.said(&unknown), !on_record, "{:?}", system.said);
            }
        }
    }

    #[test]
    fn a_registry_nobody_has_a_record_of_is_not_called_as_before() {
        // The values are gone, and the microphone too before the last look.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        without_a_record(&scratch.file());
        system.libraries.clear();
        system.away_after = Some(1);
        let asked = Request {
            slot: Some(Slot::Stream),
            ..plain()
        };
        install(&mut system, &scratch.file(), &asked);
        assert!(!system.has_formats(&microphone().id));
        assert!(!system.said("is as it was before"), "{:?}", system.said);
        let name = &microphone().name;
        assert!(system.said(&not_offered(&microphone(), false)));
        assert!(system.said(&text::taken_back_without_a_record(name, false)));
    }

    #[test]
    fn the_microphone_moved_away_from_is_looked_at_without_a_record_too() {
        for unplugged in [false, true] {
            // Ended before each change, the last time not at all.
            for at in 1.. {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], LostAgain::Never);
                with_an_older_one(&mut system, &scratch.file());
                without_a_record(&scratch.file());
                system.broken.clear();
                lose(&mut system, &microphone());
                if unplugged {
                    system.endpoints[0].presence = Presence::Unplugged;
                }
                let to = other();
                let was_ended = ended(&mut system, at, |system| {
                    let outcome = install(system, &scratch.file(), &request(&to));
                    assert!(matches!(outcome, Outcome::Done { .. }), "{outcome:?}");
                });
                system.end_at = None;
                if was_ended {
                    let outcome = uninstall(&mut system, &scratch.file());
                    assert_eq!(outcome, Outcome::FINISHED);
                }
                let told = if unplugged {
                    system.said(&not_offered(&microphone(), false))
                } else {
                    let named = shut(&microphone(), "%1 is not a valid");
                    system.said(&named) && system.said(text::NO_RECORD)
                };
                assert!(told, "{unplugged}, {at}: {:?}", system.said);
                if !was_ended {
                    assert!(at > 20, "{at}");
                    break;
                }
            }
        }
    }

    #[test]
    fn nobody_waits_for_a_microphone_that_was_pulled_out_without_a_record_either() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        without_a_record(&scratch.file());
        system.endpoints[0].presence = Presence::Unplugged;
        system.waits = 0;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_eq!(system.waits, 0);
        assert!(system.said(&not_offered(&microphone(), false)));
    }

    #[test]
    fn a_removal_that_does_not_finish_looks_at_the_microphone_too() {
        // The effect is off it, and only a leftover cannot be looked for; or
        // the older one cannot be put back.
        for removing in [true, false] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            with_an_older_one(&mut system, &scratch.file());
            system.shut_whatever = vec![microphone().id];
            if removing {
                system.failing = vec!["list keys"];
                uninstall(&mut system, &scratch.file());
                assert!(system.said("The library stays in place"));
            } else {
                system.failing = vec!["install library", "look for the library"];
                install(&mut system, &scratch.file(), &plain());
                assert!(system.said(text::NOT_PUT_BACK));
            }
            let named = shut(&microphone(), "shut");
            assert!(system.said(&named), "{:?}", system.said);
        }
    }

    #[test]
    fn where_a_leftover_is_removed_nobody_claims_to_have_looked() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        for file in journal::files(&scratch.file()) {
            let _ = std::fs::remove_file(file);
        }
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert!(system.attached(&microphone().id).is_empty());
        assert_eq!(system.recordings, 0);
        let name = &microphone().name;
        assert!(system.said(&text::not_looked_at(name, text::NOT_TRIED, false)));
    }

    #[test]
    fn a_format_changed_since_is_named_whether_the_microphone_was_tried_or_not() {
        for (away, there) in [(false, true), (true, true), (true, false)] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            with_an_older_one(&mut system, &scratch.file());
            system.libraries.clear();
            let (name, _) = &kept_values()[0];
            let key = names::properties_key(GUID);
            system.registry.set(&key, name, &value(9)).unwrap();
            let to = other();
            if away {
                system.endpoints[0].presence = Presence::Unplugged;
            }
            if !there {
                // With its driver, while the effect was on the other one.
                system.registry.delete_key(&key).unwrap();
            }
            install(&mut system, &scratch.file(), &request(&to));
            assert!(system.said(text::NO_WAY_BACK), "{:?}", system.said);
            let what = if there {
                "holds another value"
            } else {
                "is missing"
            };
            let named = format!("{name} {what} ({})", microphone().name);
            assert!(system.said(&named), "{:?}", system.said);
            assert!(!system.said("is as it was before"));
        }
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
            assert!(system.said(KEPT));
            assert!(system.said("access denied"));
            assert!(system.attached(&microphone.id).is_empty());
            // Noted before the first of them is written, or an end in between
            // would leave no trace.
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            assert!(journal.is_in_doubt(&microphone.id));

            system.registry.refuse.clear();
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert!(!scratch.file().exists());
            assert_untouched(&mut system, "the second time");
        }
    }

    #[test]
    fn a_microphone_that_does_not_open_all_the_same_is_not_called_as_before() {
        for removing in [false, true] {
            for (fault, advice) in [
                (StreamFault::Unavailable("in use".to_owned()), true),
                (StreamFault::Denied("in use".to_owned()), false),
            ] {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], LostAgain::Never);
                if removing {
                    with_an_older_one(&mut system, &scratch.file());
                } else {
                    system.working.clear();
                    system.formats.as_mut().unwrap().lost_in.clear();
                    // The check before the first change still gets through.
                    system.recordings_that_open = 1;
                }
                system.microphone_fault = Some(fault);
                if removing {
                    assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
                } else {
                    install(&mut system, &scratch.file(), &request(&microphone()));
                }
                assert!(system.said(&shut(&microphone(), "in use")));
                assert_eq!(system.said(text::AFTER_SHUT), advice);
                assert!(!system.said("Everything is as it was before"));
                // Nothing was missing, so nothing is lost with it.
                assert!(!scratch.file().exists());
                assert_untouched(&mut system, "in use");
            }
        }
    }

    /// Does what leads to a removal with values missing, and returns the
    /// outcome and what was said.
    fn removed_after(spoil: impl FnOnce(&mut FakeSystem)) -> (Outcome, FakeSystem, Scratch) {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::AtTheStart);
        with_an_older_one(&mut system, &scratch.file());
        lose(&mut system, &microphone());
        let formats = system.formats.as_mut().unwrap();
        formats.cost.insert(microphone().id);
        spoil(&mut system);
        let outcome = uninstall(&mut system, &scratch.file());
        (outcome, system, scratch)
    }

    #[test]
    fn the_backup_stays_until_the_microphone_was_seen_to_open_with_them() {
        type Spoil = fn(&mut FakeSystem);
        let cases: [(Spoil, Spoil, &str, Outcome); 6] = [
            (
                |system| system.failing = vec!["start audio"],
                |system| {
                    system.failing.clear();
                    system.start_audio().unwrap();
                },
                text::DID_NOT_START,
                Outcome::SoundNotStarted,
            ),
            (
                |system| system.failing = vec!["stop audio"],
                |system| system.failing.clear(),
                text::DID_NOT_STOP,
                Outcome::Failed,
            ),
            (
                |system| system.endpoints[0].presence = Presence::Unplugged,
                |system| system.endpoints[0].presence = Presence::Active,
                text::NOT_SEEN,
                Outcome::Failed,
            ),
            (
                |system| system.microphone_fault = Some(StreamFault::Denied("denied".into())),
                |system| system.microphone_fault = None,
                text::NOT_SEEN,
                Outcome::Failed,
            ),
            (
                |system| system.registry.refuse = vec![r"}\properties".to_owned()],
                |system| system.registry.refuse.clear(),
                "access denied",
                Outcome::Failed,
            ),
            (
                |system| {
                    let formats = system.formats.as_mut().unwrap();
                    formats.again = LostAgain::WithEveryRecordingThatFails;
                },
                |system| system.formats.as_mut().unwrap().cost.clear(),
                text::DROPPED_LATE,
                Outcome::Failed,
            ),
        ];
        for (spoil, cure, reason, expected) in cases {
            for installing in [false, true] {
                let (outcome, mut system, scratch) = removed_after(spoil);
                assert_eq!(outcome, expected, "{reason}");
                assert!(system.said(KEPT), "{reason}");
                assert!(system.said(reason), "{reason}: {:?}", system.said);
                let kept = system.said.last().unwrap();
                assert!(
                    kept.contains(&microphone().name) && kept.contains(reason),
                    "{kept}"
                );
                assert!(!system.said("effect is removed"), "{reason}");
                assert!(system.attached(&microphone().id).is_empty(), "{reason}");
                assert!(scratch.file().exists(), "{reason}");

                cure(&mut system);
                system.fresh();
                if installing {
                    system.broken.clear();
                    install(&mut system, &scratch.file(), &plain());
                    assert_alive(&mut system, reason);
                }
                let outcome = uninstall(&mut system, &scratch.file());
                assert_eq!(outcome, Outcome::FINISHED, "{reason}: {:?}", system.said);
                assert!(!scratch.file().exists(), "{reason}");
                assert_untouched(&mut system, reason);
            }
        }
    }

    #[test]
    fn the_backup_stays_if_a_stop_or_start_fails_even_when_nothing_was_missing() {
        // Windows has not looked at the driver's effects yet, and may drop
        // the values when it does.
        for (step, reason) in [
            ("stop audio", text::DID_NOT_STOP),
            ("start audio", text::DID_NOT_START),
        ] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            with_an_older_one(&mut system, &scratch.file());
            system.failing = vec![step];
            uninstall(&mut system, &scratch.file());
            assert!(system.said(reason));
            assert!(scratch.file().exists());
        }
    }

    #[test]
    fn a_first_installation_taken_back_keeps_the_backup_for_the_same_reasons() {
        for (step, outcome) in [
            ("stop audio", Outcome::Failed),
            ("start audio", Outcome::SoundNotStarted),
        ] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            system.working.clear();
            system.failing_after_test = vec![step];
            let microphone = microphone();
            let asked = request(&microphone);
            assert_eq!(install(&mut system, &scratch.file(), &asked), outcome);
            assert!(system.said(KEPT) && !system.said("is as it was before"));
            assert!(scratch.file().exists());
            system.failing.clear();
            system.start_audio().unwrap();
            system.fresh();
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert_untouched(&mut system, step);
        }
    }

    #[test]
    fn wherever_the_work_stops_unfinished_the_microphone_lives() {
        // Lost once more when the audio services start, so that only the
        // second step gives them back.
        let unfinished = |spoil: &dyn Fn(&mut FakeSystem, &Path), said: &str| {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::AtTheStart);
            spoil(&mut system, &scratch.file());
            assert!(system.said(said), "{said}: {:?}", system.said);
            assert!(system.has_formats(&microphone().id), "{said}");
            assert!(scratch.file().exists(), "{said}");
        };
        let lost = |system: &mut FakeSystem| {
            lose(system, &microphone());
            let formats = system.formats.as_mut().unwrap();
            formats.cost.insert(microphone().id);
        };
        // The older one could not be put back.
        unfinished(
            &|system, backup| {
                with_an_older_one(system, backup);
                lost(system);
                system.failing = vec!["install library", "look for the library"];
                install(system, backup, &plain());
            },
            text::NOT_PUT_BACK,
        );
        // A value could not be put back.
        unfinished(
            &|system, backup| {
                with_an_older_one(system, backup);
                lost(system);
                system.registry.refuse = vec!["FxProperties".to_owned()];
                // What is missing is not written while the effect stays, so
                // the second step finds it.
                uninstall(system, backup);
            },
            "Not everything could be put back",
        );
    }

    #[test]
    fn a_removal_that_cannot_be_noted_down_leaves_the_microphone_alive() {
        let mut seen = 0;
        for at in 1.. {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::AtTheStart);
            with_an_older_one(&mut system, &scratch.file());
            // So nothing can come back, and that is what has to be noted.
            system.libraries.clear();
            let next = system.changes + at;
            let in_the_way = journal::files(&scratch.file())[2].clone();
            system.obstacle = Some((next, in_the_way));
            let asked = Request {
                slot: Some(Slot::Stream),
                ..plain()
            };
            install(&mut system, &scratch.file(), &asked);
            if system.changes < next {
                break;
            }
            if system.said(text::NO_WAY_BACK) && system.said(&text::unfinished(true)) {
                // What could not be noted either is not written, and said.
                let lives = system.has_formats(&microphone().id);
                assert!(lives || system.said("Could not put back what"), "{at}");
                seen += u32::from(lives);
                std::fs::remove_dir(&journal::files(&scratch.file())[2]).unwrap();
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
                assert_untouched(&mut system, "noted down");
            }
        }
        assert!(seen > 0);
    }

    #[test]
    fn whichever_change_of_a_removal_fails_the_next_one_brings_the_microphone_back() {
        for stops_halfway in [false, true] {
            let mut second_stop = 0;
            for at in 1.. {
                let mut next = 0;
                let (outcome, mut system, scratch) = removed_after(|system| {
                    next = system.changes + at;
                    system.fail_at = Some(next);
                    system.stops_halfway = stops_halfway;
                });
                if system.changes < next {
                    break;
                }
                let when = format!("change {at} failed, {stops_halfway}: {outcome:?}");
                assert_nothing_is_lost(&mut system, &scratch.file(), outcome, &when);
                let stops = system.steps.iter().filter(|step| *step == "stop audio");
                second_stop += u32::from(stops.count() == 1 && system.said(text::DID_NOT_STOP));
                system.start_audio().unwrap();
                let outcome = uninstall(&mut system, &scratch.file());
                assert_eq!(outcome, Outcome::FINISHED, "{when}: {:?}", system.said);
                assert_untouched(&mut system, &when);
            }
            assert!(second_stop > 0);
        }
    }

    #[test]
    fn one_microphone_nobody_saw_work_is_enough_to_keep_the_backup() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        system.broken.clear();
        system.endpoints[0].presence = Presence::Unplugged;
        let to = other();
        install(&mut system, &scratch.file(), &request(&to));
        // The one the effect moved to opens, and comes last.
        lose(&mut system, &microphone());
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        assert!(system.said(&kept(&microphone())) && scratch.file().exists());
    }

    #[test]
    fn without_a_test_the_microphone_moved_away_from_stays_on_record() {
        for (again, lost) in AGAIN.into_iter().flat_map(|it| [(it, false), (it, true)]) {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], again);
            with_an_older_one(&mut system, &scratch.file());
            system
                .formats
                .as_mut()
                .unwrap()
                .cost
                .insert(microphone().id);
            if lost {
                lose(&mut system, &microphone());
            }
            let to = other();
            let asked = Request {
                verify: false,
                ..request(&to)
            };
            assert!(matches!(
                install(&mut system, &scratch.file(), &asked),
                Outcome::Done { .. }
            ));
            assert!(system.said(&stays_on_record(&microphone())));
            if lost {
                // Not looked at this time either.
                system.endpoints[0].presence = Presence::Unplugged;
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
                assert!(scratch.file().exists());
                system.endpoints[0].presence = Presence::Active;
            }
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert_untouched(&mut system, &format!("{again:?}, {lost}"));
        }
    }

    #[test]
    fn what_was_written_back_is_on_the_disk_before_the_backup_goes() {
        // Dropped again at the start, so written after everything else.
        let (outcome, mut system, scratch) = removed_after(|_| {});
        assert_eq!(outcome, Outcome::FINISHED);
        assert!(!scratch.file().exists());
        system.registry.lose_power();
        assert!(system.has_formats(&microphone().id));
    }

    #[test]
    fn without_a_note_that_they_were_missing_no_values_are_written() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        lose(&mut system, &microphone());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let in_the_way = journal::files(&scratch.file())[2].clone();
        std::fs::create_dir(&in_the_way).unwrap();
        put_back(&mut system, &mut journal, &mut Seen::default());
        assert!(system.said("Could not put back what"));
        assert!(!system.has_formats(&microphone().id));
        std::fs::remove_dir(&in_the_way).unwrap();
        put_back(&mut system, &mut journal, &mut Seen::default());
        assert!(system.has_formats(&microphone().id));
    }

    #[test]
    fn after_an_interruption_the_list_is_not_taken_at_its_word() {
        // The sound may have been off, and with it every microphone.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        assert!(ended(&mut system, 2, |system| {
            uninstall(system, &scratch.file());
        }));
        system.end_at = None;
        system.endpoints[0].presence = Presence::NotPresent;
        system.waits = 0;
        uninstall(&mut system, &scratch.file());
        assert_eq!(system.waits, 1);
    }

    #[test]
    fn a_removal_ended_before_the_sound_came_back_does_not_miss_the_microphone() {
        // Also where the changes are taken back already, and the backup looks
        // like one that was only kept for the formats.
        for at in 1.. {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            with_an_older_one(&mut system, &scratch.file());
            lose(&mut system, &microphone());
            let was_ended = ended(&mut system, at, |system| {
                uninstall(system, &scratch.file());
            });
            system.end_at = None;
            if !was_ended {
                assert!(at > 10, "{at}");
                break;
            }
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(outcome, Outcome::FINISHED, "{at}: {:?}", system.said);
            assert_untouched(&mut system, &format!("ended before change {at}"));
        }
    }

    #[test]
    fn a_kept_backup_says_which_microphone_it_is_kept_for() {
        for noted in [true, false] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            with_an_older_one(&mut system, &scratch.file());
            system.broken.clear();
            system.endpoints[0].presence = Presence::Unplugged;
            if noted {
                lose(&mut system, &microphone());
            }
            let to = other();
            install(&mut system, &scratch.file(), &request(&to));
            let name = microphone().name;
            assert!(system.said(&kept(&microphone())));
            if noted {
                // What Windows calls it now does not matter any more.
                system.endpoints[0].name = "(no name)".to_owned();
            } else {
                // Only now, with the file about the other one.
                lose(&mut system, &microphone());
            }
            for _ in 0..2 {
                system.fresh();
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
                assert!(system.said(KEPT), "{:?}", system.said);
                assert!(system.said(&kept(&microphone())), "{:?}", system.said);
                assert!(system.said(&not_offered(&microphone(), true)));
            }
            let text = std::fs::read_to_string(scratch.file()).unwrap();
            assert!(text.contains(&format!("name = \"{name}\"")), "{text}");
        }
    }

    #[test]
    fn a_backup_kept_for_all_its_microphones_names_them_all() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let formats = read(&system, &other().id).unwrap();
        journal.keep_formats(&formats).unwrap();
        system.failing = vec!["stop audio"];
        uninstall(&mut system, &scratch.file());
        for name in [microphone().name, other().name] {
            assert!(system.said(&text::stays_in_the_backup(&name, text::DID_NOT_STOP)));
        }

        // Also where each has a reason of its own.
        system.failing.clear();
        for microphone in [microphone(), other()] {
            journal.doubt(&microphone.id, None).unwrap();
        }
        for endpoint in &mut system.endpoints {
            endpoint.presence = Presence::Unplugged;
        }
        system.fresh();
        uninstall(&mut system, &scratch.file());
        for microphone in [microphone(), other()] {
            assert!(system.said(&kept(&microphone)), "{:?}", system.said);
        }

        // A name that was not to be had for the note is asked for again.
        let name = names_of(&journal).name_of(&mut system, &other().id);
        assert_eq!(name, other().name);
        // Of one that nobody has a name for, that is said.
        let name = Seen::default().name_of(&mut system, "{another}");
        assert_eq!(name, "microphone {another} (its name is not known)");
    }

    #[test]
    fn every_microphone_in_doubt_is_named_before_the_backup_may_be_deleted() {
        // Windows drops the values of the first again after every write. The
        // other one is in doubt for the same reason, or for one of its own.
        for unplugged in [false, true] {
            let scratch = Scratch::new();
            let again = LostAgain::WithEveryRecordingThatFails;
            let mut system = system(&faults()[0], again);
            with_an_older_one(&mut system, &scratch.file());
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            let formats = read(&system, &other().id).unwrap();
            journal.keep_formats(&formats).unwrap();
            for microphone in [microphone(), other()] {
                lose(&mut system, &microphone);
                let formats = system.formats.as_mut().unwrap();
                formats.cost.insert(microphone.id);
            }
            if unplugged {
                system.endpoints[1].presence = Presence::Unplugged;
            }
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
            let other_reason = if unplugged {
                text::NOT_SEEN
            } else {
                text::DROPPED_LATE
            };
            for (name, reason) in [
                (microphone().name, text::DROPPED_LATE),
                (other().name, other_reason),
            ] {
                let kept = text::stays_in_the_backup(&name, reason);
                assert!(system.said(&kept), "{:?}", system.said);
            }
            assert!(system.said("Only if every microphone named below is gone for good"));
        }
    }

    #[test]
    fn a_microphone_without_a_name_for_the_moment_is_not_noted_as_no_name() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let formats = read(&system, &other().id).unwrap();
        journal.keep_formats(&formats).unwrap();
        lose(&mut system, &other());
        system.endpoints[1].name = NO_NAME.to_owned();
        let mut seen = names_of(&journal);
        put_back(&mut system, &mut journal, &mut seen);
        assert!(journal.is_in_doubt(&other().id));
        let name = seen.name_of(&mut system, &other().id);
        assert_eq!(name, text::unnamed(&other().id));
        system.endpoints[1].name = other().name;
        assert_eq!(seen.name_of(&mut system, &other().id), other().name);
        // Nor is it taken for one where the backup itself says so.
        let path = scratch.file().with_extension("two");
        let two = Journal::create(&path, &other().id, NO_NAME, None).unwrap();
        let name = names_of(&two).name_of(&mut system, &other().id);
        assert_eq!(name, other().name);
    }

    #[test]
    fn a_microphone_the_effect_was_to_move_away_from_keeps_its_name_in_the_backup() {
        // Windows does not list it any more, but the backup says what it is.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.supersede(None).unwrap();
        journal.undo(&mut system.registry, journal::Undo::Everything);
        let to = other();
        journal.renew(&to.id, &to.name, None).unwrap();
        system.endpoints.remove(0);
        // Also in another run.
        for journal in [journal, Journal::load(&scratch.file()).unwrap().unwrap()] {
            let mut seen = names_of(&journal);
            let name = seen.name_of(&mut system, &microphone().id);
            assert_eq!(name, microphone().name);
            assert!(seen.to_look_at().contains(&other().id));
        }
    }

    #[test]
    fn a_microphone_without_a_record_opens_or_not_whatever_the_registry_says() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        let id = microphone().id;
        let mut journal = Journal::create(&scratch.file(), &id, "Microphone", None).unwrap();
        system.failing = vec!["registry read"];
        let mut seen = Seen::default();
        look(&mut system, &mut journal, &mut seen, &id, None);
        assert!(seen.all_open() && !seen.keep_the_backup());
    }

    #[test]
    fn a_backup_that_still_lists_changes_is_not_said_to_hold_nothing_else() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        system.failing = vec!["stop audio"];
        // From after the note that the removal began.
        system.obstacle = Some((
            system.changes + 1,
            journal::files(&scratch.file())[2].clone(),
        ));
        uninstall(&mut system, &scratch.file());
        assert!(system.said("It still lists what is put back"));
        assert!(system.said(KEPT) && system.said("nothing else in it is needed"));
        assert!(!system.said("nothing else is in it"));
    }

    #[test]
    fn a_microphone_whose_key_went_with_its_driver_is_no_obstacle() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        // Not even if it got values back before that.
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.doubt(&microphone().id, None).unwrap();
        system.formats = None;
        system.endpoints.remove(0);
        let key = names::properties_key(GUID);
        system.registry.delete_key(&key).unwrap();
        let outcome = uninstall(&mut system, &scratch.file());
        assert_eq!(outcome, Outcome::FINISHED, "{:?}", system.said);
        assert!(!scratch.file().exists());
    }

    #[test]
    fn what_windows_makes_different_is_not_called_as_before() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        system.working.clear();
        system.formats = None;
        let (name, _) = &kept_values()[0];
        let changed = value(9);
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
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::WithEveryRecordingThatFails);
        system.working.clear();
        install(&mut system, &scratch.file(), &request(&microphone()));
        assert!(system.said(text::DROPPED_LATE));
        assert!(!system.said("is as it was before"));
        assert!(scratch.file().exists());
    }

    #[test]
    fn what_windows_writes_at_every_start_is_no_difference() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        system.working.clear();
        system.windows_writes_formats = vec![(1, names::PERIOD, value(9))];
        install(&mut system, &scratch.file(), &request(&microphone()));
        assert!(system.said("Everything is as it was before."));
    }

    #[test]
    fn a_microphone_that_is_not_there_gets_what_can_be_given_without_it() {
        for lost in [true, false] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            with_an_older_one(&mut system, &scratch.file());
            if lost {
                lose(&mut system, &microphone());
            }
            system.endpoints[0].presence = Presence::Unplugged;
            system.waits = 0;
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(system.recordings, 0);
            assert_eq!(system.waits, 0, "that takes a while on Windows");
            assert_untouched(&mut system, "unplugged");
            // Nobody saw it work with what was written.
            assert_eq!(scratch.file().exists(), lost);
            assert_eq!(outcome == Outcome::FINISHED, !lost);
            if lost {
                // And the next run, which finds nothing missing, knows that.
                system.fresh();
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
                assert!(system.said(KEPT) && system.said(&kept(&microphone())));
                assert_eq!(system.waits, 0, "nor the second time");
                assert!(scratch.file().exists());
            }
            system.endpoints[0].presence = Presence::Active;
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert!(!scratch.file().exists());
        }
    }

    #[test]
    fn a_microphone_in_use_at_every_removal_stays_on_record() {
        let in_use = Some(StreamFault::Unavailable("in use".to_owned()));
        let (first, mut system, scratch) =
            removed_after(|system| system.microphone_fault = in_use.clone());
        assert_eq!(first, Outcome::Failed);
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        assert!(scratch.file().exists());
        system.microphone_fault = None;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_untouched(&mut system, "in use");
    }

    #[test]
    fn a_doubt_about_one_microphone_is_none_about_the_other() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let formats = read(&system, &other().id).unwrap();
        journal.keep_formats(&formats).unwrap();
        lose(&mut system, &other());
        // Shut, but nothing of it was missing; the other one opens again.
        system.shut_whatever = vec![microphone().id];
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert!(system.said(&shut(&microphone(), "shut")));
        assert!(!scratch.file().exists());
    }

    #[test]
    fn an_installation_waits_for_no_microphone_that_was_pulled_out_either() {
        let (_, mut system, scratch) =
            removed_after(|system| system.endpoints[0].presence = Presence::Unplugged);
        system.broken.clear();
        system.waits = 0;
        let to = other();
        let asked = Request {
            verify: false,
            ..request(&to)
        };
        assert!(matches!(
            install(&mut system, &scratch.file(), &asked),
            Outcome::Done { .. }
        ));
        assert_eq!(system.waits, 0);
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
                // Those of the other one are only kept if there was no start
                // since they were written.
                let journal = Journal::load(&scratch.file()).unwrap().unwrap();
                let on = if stays { to } else { microphone() };
                assert_eq!(journal.backup.endpoint, on.id, "{when}");
                let on_record = journal.microphones_with_formats();
                assert!(on_record.contains(&on.id), "{when}");
                let off = if stays { microphone() } else { other() };
                let kept = system.said(&stays_on_record(&off));
                assert_eq!(on_record.len() == 2, kept, "{when}");
                let outcome = uninstall(&mut system, &scratch.file());
                assert_eq!(outcome, Outcome::FINISHED, "{when}");
                assert_untouched(&mut system, &when);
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
            journal.keep_formats(&formats).unwrap();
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
            let id = if moving { microphone().id } else { other().id };
            // Nothing is missing, or it was: then that may be why.
            for lost in [false, true] {
                let (system, on_record) = with_two_on_record(moving, |system| {
                    if !lost {
                        let guid = journal::guid_of(&id);
                        system.registry = with_formats(system.registry.clone(), guid);
                        system.formats.as_mut().unwrap().cost.clear();
                    }
                    system.shut_whatever = vec![id.clone()];
                });
                let of = if moving { microphone() } else { other() };
                assert!(system.said(&shut(&of, "shut")), "{:?}", system.said);
                assert_eq!(on_record, lost, "{moving}");
            }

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
            assert_eq!(system.said(KEPT), !moving);
        }
        // One that was pulled out is not waited for.
        let (system, on_record) = with_two_on_record(false, |system| {
            system.endpoints[1].presence = Presence::Unplugged;
        });
        assert!(system.has_formats(&microphone().id) && on_record);
        assert!(system.said(&kept(&other())) && system.said(KEPT));
    }

    #[test]
    fn the_effect_moves_away_from_a_microphone_that_was_pulled_out() {
        let (system, on_record) = with_two_on_record(true, |system| {
            system.endpoints[0].presence = Presence::Unplugged;
        });
        assert_eq!(system.attached(&other().id), [Slot::Endpoint]);
        // Until somebody sees it work with them.
        assert!(on_record && system.said(&stays_on_record(&microphone())));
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
        // And so is one that is no format.
        assert_eq!(kept.len(), kept_values().len() - 1);
    }

    #[test]
    fn what_was_seen_of_one_microphone_is_said_whatever_there_is_about_another() {
        // The first has no record and does not open; the backup has to stay
        // for the second, which nobody can look at.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        without_a_record(&scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let formats = read(&system, &other().id).unwrap();
        journal.keep_formats(&formats).unwrap();
        lose(&mut system, &microphone());
        lose(&mut system, &other());
        system.endpoints[1].presence = Presence::Unplugged;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        assert!(system.said(&shut(&microphone(), "%1 is not a valid")));
        assert!(system.said(text::NO_RECORD));
        assert!(system.said(&not_offered(&other(), true)));
        assert!(system.said(&kept(&other())));
        assert!(!system.said(&stays_on_record(&microphone())));
    }

    #[test]
    fn unfinished_work_says_what_became_of_a_microphone_that_got_values_back() {
        type Spoil = fn(&mut FakeSystem);
        let shut_now: Spoil = |system| system.shut_whatever = vec![microphone().id];
        let unplugged: Spoil = |system| system.endpoints[0].presence = Presence::Unplugged;
        let silent: Spoil = |system| system.failing.push("start audio");
        for removing in [true, false] {
            for spoil in [shut_now, unplugged, silent] {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], LostAgain::Never);
                with_an_older_one(&mut system, &scratch.file());
                lose(&mut system, &microphone());
                if removing {
                    system.failing = vec!["list keys"];
                    spoil(&mut system);
                    uninstall(&mut system, &scratch.file());
                    assert!(system.said("The library stays in place"));
                } else {
                    system.failing = vec!["install library", "look for the library"];
                    spoil(&mut system);
                    let asked = Request {
                        verify: false,
                        microphone: Some(GUID),
                        ..plain()
                    };
                    install(&mut system, &scratch.file(), &asked);
                    if system.endpoints[0].presence != Presence::Active {
                        // Refused before anything was done to it.
                        assert!(system.said("Nothing was changed"));
                        continue;
                    }
                    assert!(system.said(text::NOT_PUT_BACK));
                }
                let name = &microphone().name;
                let no_sound = text::not_looked_at(name, text::NO_SOUND, true);
                let what = if !system.shut_whatever.is_empty() {
                    shut(&microphone(), "shut")
                } else if system.failing.contains(&"start audio") {
                    no_sound
                } else {
                    not_offered(&microphone(), true)
                };
                assert!(system.said(&what), "{what}: {:?}", system.said);
                assert!(system.said(&stays_on_record(&microphone())));
            }
        }
    }

    #[test]
    fn a_refusal_after_an_interruption_says_what_the_look_found() {
        for on_record in [true, false] {
            let mut seen = 0;
            for at in 1.. {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], LostAgain::Never);
                with_an_older_one(&mut system, &scratch.file());
                if !on_record {
                    without_a_record(&scratch.file());
                }
                system.broken.clear();
                let to = other();
                let was_ended = ended(&mut system, at, |system| {
                    install(system, &scratch.file(), &request(&to));
                });
                system.end_at = None;
                if !was_ended {
                    break;
                }
                let journal = Journal::load(&scratch.file()).unwrap().unwrap();
                let from_it = journal.backup.previous.is_some();
                if journal.backup.slot.is_some() {
                    continue;
                }
                system.fresh();
                system.shut_whatever = vec![microphone().id];
                system.endpoints[1].presence = Presence::Unplugged;
                let outcome = install(&mut system, &scratch.file(), &request(&to));
                assert_eq!(outcome, Outcome::MicrophoneUnavailable);
                assert!(from_it);
                let named = shut(&microphone(), "shut");
                assert!(system.said(&named), "{at}: {:?}", system.said);
                seen += 1;
            }
            assert!(seen > 7, "{seen}");
        }
    }

    #[test]
    fn a_leftover_that_went_is_told_of_although_the_next_one_stays() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        let ours = Value::string(crate::install::tests::OURS);
        for microphone in [microphone(), other()] {
            let key = names::fx_key(microphone.guid());
            let name = names::fx(pid::ENDPOINT);
            system.registry.create_key(&key).unwrap();
            system.registry.set(&key, &name, &ours).unwrap();
        }
        // The services stop, one leftover goes, and the next one does not.
        system.fail_at = Some(system.changes + 3);
        uninstall(&mut system, &scratch.file());
        assert!(system.said("Looking for leftovers failed"));
        for microphone in [microphone(), other()] {
            let gone = system.attached(&microphone.id).is_empty();
            let named = text::not_looked_at(&microphone.name, text::NOT_TRIED, false);
            assert_eq!(system.said(&named), gone, "{:?}", system.said);
        }
        assert_eq!(system.attached(&microphone().id).len(), 0);
        assert_eq!(system.attached(&other().id).len(), 1);
    }

    #[test]
    fn a_leftover_is_not_looked_at_and_nobody_waits_for_it() {
        // Next to an installation, on a microphone that no backup names.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        with_an_older_one(&mut system, &scratch.file());
        let key = names::fx_key(other().guid());
        let ours = Value::string(crate::install::tests::OURS);
        system.registry.create_key(&key).unwrap();
        let name = names::fx(pid::STREAM);
        system.registry.set(&key, &name, &ours).unwrap();
        system.waits = 0;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_eq!(system.waits, 1);
        let named = text::not_looked_at(&other().name, text::NOT_TRIED, false);
        assert!(system.said(&named), "{:?}", system.said);
    }

    #[test]
    fn what_the_look_after_an_interruption_left_open_is_settled_by_the_installation() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::AtTheStart);
        with_an_older_one(&mut system, &scratch.file());
        system.broken.clear();
        let was_ended = ended(&mut system, 12, |system| {
            install(system, &scratch.file(), &plain());
        });
        assert!(was_ended);
        system.end_at = None;
        system.fresh();
        lose(&mut system, &microphone());
        let formats = system.formats.as_mut().unwrap();
        formats.cost.insert(microphone().id);
        system.audio_running = false;
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert!(matches!(outcome, Outcome::Done { .. }), "{outcome:?}");
        assert!(system.said("They are written back"));
        assert!(!system.said(&stays_on_record(&microphone())));
        assert!(!system.said(&shut(&microphone(), "")));
    }

    #[test]
    fn an_installation_nobody_tested_says_that_and_not_that_there_is_no_record() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], LostAgain::Never);
        let microphone = microphone();
        let asked = Request {
            verify: false,
            ..request(&microphone)
        };
        install(&mut system, &scratch.file(), &asked);
        let named = text::not_looked_at(&microphone.name, text::NOT_TRIED, true);
        assert!(system.said(&named), "{:?}", system.said);
        assert!(!system.said(text::NO_RECORD));
    }

    #[test]
    fn of_an_older_effect_that_cannot_be_watched_the_last_recording_counts() {
        // The values are gone at the first one and back at the second; or
        // the microphone goes away between the two.
        for goes_away in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            with_an_older_one(&mut system, &scratch.file());
            system.failing = vec!["self-test"];
            if goes_away {
                system.away_after = Some(2);
            } else {
                let formats = system.formats.as_mut().unwrap();
                formats.lost_in = vec![Slot::Endpoint];
                formats.driver_fails = false;
                formats.again = LostAgain::AtTheStart;
            }
            install(&mut system, &scratch.file(), &plain());
            assert!(system.said(text::BACK_UNTESTED), "{:?}", system.said);
            let named = system.said(&not_offered(&microphone(), true));
            assert_eq!(named, goes_away, "{:?}", system.said);
            assert!(!system.said(&shut(&microphone(), "")), "{:?}", system.said);
        }
    }

    #[test]
    fn what_was_said_before_the_backup_forgets_is_said_again_if_it_does_not() {
        // The first microphone is in doubt after a move that worked, but that
        // cannot be noted down, and there is no way back.
        for unplugged in [false, true] {
            let mut seen = 0;
            for at in 1.. {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], LostAgain::Never);
                with_an_older_one(&mut system, &scratch.file());
                system.broken.clear();
                system.libraries.clear();
                lose(&mut system, &microphone());
                if unplugged {
                    system.endpoints[0].presence = Presence::Unplugged;
                } else {
                    system.shut_whatever = vec![microphone().id];
                }
                let next = system.changes + at;
                system.fail_at = Some(next);
                let to = other();
                install(&mut system, &scratch.file(), &request(&to));
                if system.changes < next {
                    break;
                }
                let said = |part: &str| system.said.iter().rposition(|it| it.contains(part));
                if let Some(kept) = said(KEPT) {
                    seen += u32::from(system.said("the effect ran"));
                    let named = said(&stays_on_record(&microphone()));
                    assert!(named > Some(kept), "{at}: {:?}", system.said);
                }
            }
            assert!(seen > 0);
        }
    }

    /// Numbers that look random and are the same every time (xorshift).
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, limit: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) % limit
        }

        /// Once in so many times.
        fn once_in(&mut self, times: u64) -> bool {
            self.below(times) == 0
        }

        fn one_of<T: Copy>(&mut self, from: &[T]) -> T {
            from[self.below(from.len() as u64) as usize]
        }
    }

    /// What happens to the machine between two runs of the setup, and what
    /// is to go wrong in the next.
    fn meanwhile(system: &mut FakeSystem, backup: &Path, dice: &mut Dice) {
        system.shut_whatever.clear();
        for at in 0..2 {
            let microphone = [microphone(), other()][at].clone();
            let away = dice.once_in(4);
            system.endpoints[at].presence = if away {
                Presence::Unplugged
            } else {
                Presence::Active
            };
            if dice.once_in(4) {
                system.shut_whatever.push(microphone.id.clone());
            }
            if dice.once_in(4) {
                system.drop_formats(&microphone.id);
                let formats = system.formats.as_mut().unwrap();
                formats.cost.insert(microphone.id.clone());
            }
            if dice.once_in(5)
                && let Ok(Some(mut journal)) = Journal::load(backup)
            {
                journal.forget_formats_of(&microphone.id);
                journal.save().unwrap();
            }
        }
        let formats = system.formats.as_mut().unwrap();
        formats.again = dice.one_of(&[
            LostAgain::Never,
            LostAgain::AtTheStart,
            LostAgain::WithTheRecordingThatFails,
            LostAgain::WithEveryRecordingThatFails,
        ]);
        formats.lost_in = dice.one_of(&[&[][..], &[Slot::Stream]]).to_vec();
        formats.fault = Some(dice.one_of(&[0, 1])).map(|at| faults()[at].clone());
        system.carries = dice.one_of(&[OLDER, BUILD]);
        system.broken = dice.one_of(&[&[][..], &[BUILD], &[OLDER, BUILD]]).to_vec();
        if dice.once_in(8) {
            system.libraries.clear();
        }
        let steps = [
            "start audio",
            "stop audio",
            "list keys",
            "install library",
            "self-test",
        ];
        system.failing.clear();
        system.failing_after_test.clear();
        if dice.once_in(4) {
            system.failing.push(dice.one_of(&steps));
        }
        if dice.once_in(6) {
            system.failing_after_test.push(dice.one_of(&steps));
        }
        system.stops_halfway = dice.once_in(2);
        system.away_after = dice.once_in(8).then(|| 1 + dice.below(3) as usize);
        let next = system.changes + 1 + dice.below(60) as usize;
        system.fail_at = dice.once_in(4).then_some(next);
        system.fresh();
    }

    /// Holds what a run said against what the machine saw it do. `known` are
    /// the microphones the backup named before.
    fn assert_all_is_said(system: &FakeSystem, known: &[String], when: &str) {
        let mut all_open = true;
        for microphone in [microphone(), other()] {
            let name = &microphone.name;
            let one = system.history.get(&microphone.id).cloned();
            let one = one.unwrap_or_default();
            let when = format!("{name}, {one:?}, {when}: {:#?}", system.said);
            let said_shut = system.said(&shut(&microphone, ""));
            // What the checks before the first change found is said by them.
            let checked = system.said(&format!("{name} cannot be "))
                || system.said(&format!("{name} does not open for an ordinary recording"));
            let unlooked = system.said(&format!("Not looked at in the end: {name}. "));
            match one.opened {
                Some(true) => {}
                Some(false) => assert!(
                    said_shut || checked && !one.changed,
                    "shut and not said: {when}"
                ),
                None if one.changed => assert!(unlooked, "nobody looked, not said: {when}"),
                None => {}
            }
            if one.written.is_some() {
                let said = system.said(&stays_on_record(&microphone));
                assert!(said, "not seen to last, and not said: {when}");
            }
            assert!(!said_shut || one.ever_shut, "nobody saw that: {when}");
            if one.changed || one.opened.is_some() || known.contains(&microphone.id) {
                all_open &= one.opened == Some(true);
            }
        }
        for claim in [
            "Everything is as it was before",
            "An ordinary recording opens.",
        ] {
            let claimed = system.said(claim);
            assert!(all_open || !claimed, "{claim}, {when}: {:#?}", system.said);
        }
    }

    #[test]
    fn whatever_happens_every_microphone_that_is_not_plainly_good_is_named() {
        // How often each kind of end was seen, or the dice miss some.
        let mut ends = std::collections::BTreeMap::new();
        for history in 1..=HISTORIES {
            let mut dice = Dice(history.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], LostAgain::Never);
            for run in 1..=1 + dice.below(4) {
                meanwhile(&mut system, &scratch.file(), &mut dice);
                let journal = Journal::load(&scratch.file()).unwrap();
                let backup = journal.iter().flat_map(|it| it.backup.microphones());
                let known: Vec<_> = backup.map(|(endpoint, _)| endpoint.to_owned()).collect();
                let removing = dice.once_in(3);
                let microphones = [microphone(), other()];
                let asked = Request {
                    microphone: dice.one_of(&[
                        None,
                        Some(microphones[0].guid()),
                        Some(microphones[1].guid()),
                    ]),
                    slot: dice.one_of(&[None, Some(Slot::Stream), Some(Slot::Endpoint)]),
                    verify: !dice.once_in(5),
                    replace: dice.once_in(2),
                    ..plain()
                };
                let when = format!("history {history}, run {run}, {removing}, {asked:?}");
                let mut outcome = None;
                let mut run = |system: &mut FakeSystem| {
                    outcome = Some(if removing {
                        uninstall(system, &scratch.file())
                    } else {
                        install(system, &scratch.file(), &asked)
                    });
                };
                let at = 1 + dice.below(60) as usize;
                let was_ended = if dice.once_in(4) {
                    ended(&mut system, at, run)
                } else {
                    run(&mut system);
                    false
                };
                system.end_at = None;
                if !was_ended {
                    let end = format!("{:?}", outcome.unwrap());
                    *ends.entry(end).or_insert(0) += 1;
                    assert_all_is_said(&system, &known, &when);
                }
            }
        }
        for end in [
            Outcome::Failed,
            Outcome::SoundNotStarted,
            Outcome::UndoIncomplete,
            Outcome::WentBack,
            Outcome::MicrophoneUnavailable,
            Outcome::NothingLoaded { consent: false },
            Outcome::FINISHED,
        ] {
            let end = format!("{end:?}");
            assert!(ends.get(&end) > Some(&5), "{end}: {ends:?}");
        }
    }
}
