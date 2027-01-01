//! What Windows keeps of a microphone's formats, and giving it back. The user
//! reads of it as "Windows' notes on the audio formats".
//!
//! Next to the key with the effects, Windows keeps the formats it worked out
//! for the microphone and its kinds of recording ([`names::is_format`]), 14
//! values on the machine of the trials. The setup does not write them, but
//! what it does can cost them. This is how Windows 11 was seen to behave, in a
//! virtual machine, with a stand-in for an effect of the driver that fails for
//! the recordings of voice chats:
//!
//! * They go when the audio services start and the effects before the mix are
//!   others than those they were made for: seen when a stream effect came or
//!   went, and when all effects did or were switched off. One value stays, of
//!   which nothing suggests that it is a format. Deinklang's in the endpoint
//!   slot costs nothing. Nor did it in the place of the driver's mode effect,
//!   but that need not be so everywhere. By what Windows tells for which
//!   effects they were made is not known: those for different effects were the
//!   same byte for byte.
//! * The next recording makes them anew, one by one, within a moment. So on a
//!   microphone in order, that some or all are missing means nothing. The one
//!   for voice chats is not made where Deinklang's is the only effect, but for
//!   the mode slot.
//! * If an effect fails meanwhile, all go again, and no program gets the
//!   microphone, whatever is put back in the effects key, across restarts of
//!   the computer too. The last go a moment after the recording has returned
//!   ([`wait_until_still`]).
//! * While all are there, a voice chat's recording that fails costs nothing. If
//!   the one for voice chats is missing, it costs all others.
//! * Written back while the audio services are stopped or while they run, they
//!   outlive the next start if the effects before the mix are those they were
//!   made for, and the microphone opens.
//! * Those of a microphone that is not plugged in are left alone at a start.
//! * With the effects switched off ("Audio enhancements") the microphone opened,
//!   and Windows made only five of the values.
//!
//! So values go with the effects that ran when they were made, and that is what
//! the setup goes by: [`FxState::before_the_mix`] counts none while they are
//! switched off, and a record says whether they were ([`Format::off`]). Effects
//! that are found switched off stay so without Deinklang ([`crate::install`]).
//!
//! The machine in memory of the tests does the same, and can be told to behave
//! in other ways that would fit what is known. How this file goes about it was
//! worked out there. An earlier state of it was tried on Windows, and what that
//! showed is in here; this one was not.
//!
//! What Windows held without our effect is in the backup before the first
//! change ([`Journal::keep_formats`]), and nothing it makes of the formats
//! while the effect is on the microphone gets there. Every way back has two
//! steps:
//!
//! 1. With the audio services stopped, right before the effects change, it is
//!    noted whether what Windows has now may not fit after that
//!    ([`doubt_what_will_not_fit`]). Right after the effects are as before,
//!    what is missing is written ([`put_back`]). Should the program be ended
//!    then, or the microphone not be there, this much is done.
//! 2. Once they run, every kind of recording is opened once ([`look`]). If one
//!    fails that an effect may be to blame for, what is missing after that is
//!    written. Last comes an ordinary recording once more, and what is said of
//!    the microphone goes by that one: another kind that fails may have cost
//!    the values after the first.
//!
//! A value that is there is never written over: the user may have chosen
//! another format since. Only what is missing comes from the backup.
//!
//! The user hears of it only where a recording failed for which an effect may be
//! to blame, or was seen to cost values. Otherwise the values are what Windows
//! drops and makes anew all the time. That a microphone is gone or in use says
//! nothing about them.
//!
//! Without a record, as after an installation by an earlier setup, or with one
//! that does not fit the effects there are now, the values from right before
//! the first stop of the audio services are kept in memory ([`remember`]), and
//! are good for this run wherever effects are back that they were seen to serve
//! ([`BeforeTheMix::serves`]): the same before the mix, or the driver's in the
//! place of Deinklang's. A refused update tries other slots, which costs them.
//! So is what is there right before a round of recordings, until that is over.
//! Which copy counts is decided in one place ([`source`]). What is in memory is
//! no record: it does not get into the backup, and is lost with the program.
//! What was missing already when the setup came cannot be cured. If such a
//! microphone opens, but the recordings just cost it its values, the user is
//! told that it may stop ([`text::fragile`]).
//!
//! If the effect stays after a self-test in which some kind of recording did
//! not open, there is a look at its microphone too, also if it only stays
//! because the installation that was to replace it did not get to its first
//! change.
//!
//! The backup may hold the only copy. So it is noted in it ([`Journal::doubt`])
//! if a recording failed for an effect while Deinklang's was on the microphone
//! ([`note_failure`]) or left values missing, if none of the values was left, or
//! if an effect that is not Deinklang's is on it, and a value was missing or
//! those there are may not fit the effects that come back, because the next
//! run may find nothing missing. The note goes when every kind of recording
//! opened after a start of the audio services in the same run, with effects
//! that say something about those that will be there without Deinklang
//! ([`trust`]). The backup only goes if there is no note, or if the audio
//! services started after the last value was written, an ordinary recording
//! opened, and they were still there. A start by another program while the
//! effects are being changed is none of those: the services are stopped once
//! more then, and if they do not stop, the backup stays. If the effects are
//! switched off by then, that recording says nothing of the values made with
//! them on, which go with the backup all the same: with the effects on such a
//! microphone may stop, and with them off it opens again. The user hears of it
//! ([`text::enhancements_off`]). Whatever else it comes to, the backup stays
//! for the next run, and says of itself that it is no installation
//! ([`Journal::keep_for_formats`]). What a look comes to is in the run's list
//! of the microphones ([`crate::seen`]).
//!
//! [`BeforeTheMix::serves`]: crate::endpoint::BeforeTheMix::serves

use std::io;

use crate::endpoint::{BeforeTheMix, FxState, Presence};
use crate::install::System;
use crate::journal::{self, Format, Journal};
use crate::names;
use crate::registry::{REG_BINARY, Registry, Value, same_name};
use crate::seen::{AtFirst, Kept, Seen};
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

/// Those a microphone has before the installation that is about to begin, for
/// the backup, with what they were made for ([`Format::off`]). `original` is
/// what the key of its effects holds.
pub fn originals(
    registry: &dyn Registry,
    endpoint: &str,
    original: &FxState,
) -> io::Result<Vec<Format>> {
    let mut values = read(registry, endpoint)?;
    for value in &mut values {
        value.off = original.effects_disabled();
    }
    Ok(values)
}

/// What to give back to a microphone whose effects are as they are now.
pub enum Source {
    /// What the backup has. It is of no `use` for now where the effects are
    /// switched off and were not when it was made: Windows makes what it needs
    /// without them by itself. But the backup may still be the only one to have
    /// it for the day they are switched on.
    Backup { of_use: bool },
    /// What was there before the setup recorded from it, which is nowhere else.
    Memory(Vec<Format>),
}

impl Source {
    pub fn is_the_backup(&self) -> bool {
        matches!(self, Self::Backup { .. })
    }
}

/// Which copy of a microphone's values is good for the effects it has now, to
/// be asked right before the setup records from it: a recording that fails can
/// be what makes Windows drop them. Two copies are never mixed.
///
/// Every copy goes with the effects its values were made for. The one in the
/// backup is taken if it fits, or if there is none that does: it may still be
/// the only one, also because what it says of the effects may be wrong
/// ([`Journal::keep_formats`]). The other one is
/// what there is now and, of what was there before the first stop
/// ([`remember`]), what is gone, if it fits. Where all recordings open, nothing
/// of it is written: Windows has worked out what it needs, and what is gone is
/// out of date.
pub fn source(
    system: &dyn System,
    journal: Option<&Journal>,
    seen: &mut Seen,
    endpoint: &str,
) -> Source {
    let guid = journal::guid_of(endpoint);
    let state = FxState::read(system, guid);
    let off = state.as_ref().is_ok_and(FxState::effects_disabled);
    let now = state.map(|state| state.before_the_mix());
    let first = seen.of(endpoint).at_first.as_ref().filter(|first| {
        let fits = now.as_ref().is_ok_and(|now| first.effects.serves(now));
        fits && !first.values.is_empty()
    });
    if let Some(journal) = journal
        && let Some(made_for) = journal.formats_were_made_for(system, endpoint)
    {
        let fits = now.is_ok_and(|now| made_for.serves(&now));
        if fits || first.is_none() {
            let of_use = fits || !off;
            return Source::Backup { of_use };
        }
    }
    // Without them the recordings still show whether it opens.
    let mut held = read(system, endpoint).unwrap_or_default();
    for value in first.iter().flat_map(|first| &first.values) {
        if !held.iter().any(|it| same_name(&it.name, &value.name)) {
            held.push(value.clone());
        }
    }
    Source::Memory(held)
}

/// Keeps in memory, right before the audio services stop for the first time,
/// what Windows holds of the microphones, and with which effects. When the
/// services start with others before the mix, it is gone. The effects also say
/// whether the run found them switched off.
pub fn remember(system: &mut dyn System, seen: &mut Seen) {
    expect(system, seen);
    for endpoint in seen.to_look_at() {
        if let Ok(values) = read(system, &endpoint)
            && let Ok(state) = FxState::read(system, journal::guid_of(&endpoint))
        {
            seen.of(&endpoint).at_first = Some(AtFirst {
                values,
                effects: state.before_the_mix(),
            });
        }
    }
}

/// Notes, before the audio services stop, which microphones are worth waiting for
/// once they run again: nobody waits for one that was pulled out long ago. While
/// the sound is down the list does not tell, and all are.
pub fn expect(system: &mut dyn System, seen: &mut Seen) {
    let runs = system.audio_runs();
    for endpoint in seen.to_look_at() {
        seen.of(&endpoint).expected = !runs || is_there(system, &endpoint);
    }
}

/// The effects of a microphone now, and once Deinklang is gone.
fn now_and_then(
    system: &dyn System,
    journal: &Journal,
    endpoint: &str,
) -> io::Result<(FxState, FxState)> {
    let guid = journal::guid_of(endpoint);
    let now = FxState::read(system, guid)?;
    let then = journal.backup.taken_back(guid, &now);
    Ok((now, then))
}

/// Notes, before Deinklang's effect goes off the microphones, for which of them
/// Windows may have to work the formats out anew after that: an effect that is
/// not Deinklang's is on it then, and what runs before the mix now is something
/// else than what those on record were made for, or a value is not the one on
/// record. Should that effect fail, Windows drops all it has. What it has now is
/// no copy, though it is all there: it was made for other effects, which the
/// values need not show. In the trials they were the same byte for byte. So until
/// somebody sees such a microphone open, the backup may have the only ones that
/// are any good. This is noted before the change, because whoever comes later
/// finds the effects as they are to be. If a value is missing, that is noted when
/// it is written ([`give_back`]): the others may be from while the effects were
/// switched off, also if they are on again.
///
/// If it cannot be written down, this run knows it all the same.
pub fn doubt_what_will_not_fit(system: &mut dyn System, journal: &mut Journal, seen: &mut Seen) {
    for endpoint in journal.microphones_with_formats() {
        let Ok((now, then)) = now_and_then(system, journal, &endpoint) else {
            continue;
        };
        let made_for = journal.formats_were_made_for(system, &endpoint);
        // Windows makes those anew without the help of any effect.
        let needless = then.effects_disabled() && made_for == Some(BeforeTheMix::switched_off());
        // Not [`BeforeTheMix::serves`], which is what was seen in the trials:
        // here a mistake would cost the last copy.
        let anew =
            made_for != Some(now.before_the_mix()) || holds_another(system, journal, &endpoint);
        if then.has_others() && !needless && anew {
            let _ = journal.doubt(&endpoint, seen.known_name(system, &endpoint), false);
        }
    }
}

/// Takes a doubt back after every kind of recording opened, if that says
/// anything about the microphone without Deinklang. It does not if the audio
/// services have not started since ([`Seen::started_since`]), nor where what runs
/// before the mix is something else than then: an effect of the driver that fails
/// may be out of the way, or switched off. Nor does it while the effects are off,
/// also if they stay so: they may be on again when the next run looks.
pub fn trust(system: &dyn System, journal: &mut Journal, seen: &Seen, endpoint: &str) {
    let proves = now_and_then(system, journal, endpoint).is_ok_and(|(now, then)| {
        let as_then = now.before_the_mix() == then.before_the_mix();
        !now.effects_disabled() && (!then.others_run() || as_then)
    });
    if seen.started_since && proves {
        journal.trust(endpoint);
    }
}

/// Whether Windows has another value than the backup, under the same name.
fn holds_another(system: &dyn System, journal: &Journal, endpoint: &str) -> bool {
    let key = names::properties_key(journal::guid_of(endpoint));
    journal.formats_of(endpoint).iter().any(|known| {
        let now = system.get(&key, &known.name).ok().flatten();
        now.is_some_and(|now| known.value().is_ok_and(|value| now != value))
    })
}

/// How often the values are counted until Windows is taken to be done with
/// them: when it has not touched them this many times in a row, and after so
/// many at the latest. In the trials the last went less than a tenth of a second
/// after the recording had failed.
const STILL: usize = 6;
const AT_MOST: usize = 40;

/// Waits until Windows is done with what a recording that failed costs. It
/// goes on dropping values for a moment after the recording has returned, and
/// what is not missing yet would not be given back.
pub fn wait_until_still(system: &mut dyn System, endpoint: &str) {
    let count = |system: &dyn System| read(system, endpoint).ok().map(|values| values.len());
    let mut last = count(system);
    let mut still = 0;
    for _ in 0..AT_MOST {
        if still == STILL {
            break;
        }
        system.wait_a_moment();
        let now = count(system);
        still = if now == last { still + 1 } else { 0 };
        last = now;
    }
}

/// What is known when values are written back that Windows does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// Nothing but that they are missing, which is no harm: Windows drops them
    /// when it starts with other effects, and has them again with the next
    /// recording.
    Missing,
    /// The microphone did not open, for a reason that says nothing about it: it
    /// is gone, or in use.
    NotOpened,
    /// An effect may have kept a recording from opening, or a recording was
    /// seen to cost values.
    Harm,
}

impl Found {
    fn harm(self) -> bool {
        self == Self::Harm
    }

    pub fn harm_or(harm: bool, other: Self) -> Self {
        if harm { Self::Harm } else { other }
    }
}

/// Writes those of a microphone's values that are missing, from where they are
/// to come. Returns how many those were. The user hears of it only if harm was
/// `found`, and then also of those written before that. If they come from the
/// backup, it notes that somebody has to look then, also without a failure if
/// none was left, or if an effect that is not Deinklang's could keep Windows from
/// making them anew.
pub fn give_back(
    system: &mut dyn System,
    journal: Option<&mut Journal>,
    seen: &mut Seen,
    endpoint: &str,
    source: &Source,
    found: Found,
) -> io::Result<usize> {
    let given = match (source, journal) {
        (Source::Memory(values), _) => missing(system, endpoint, values),
        (Source::Backup { .. }, None) => Ok(Vec::new()),
        (Source::Backup { of_use }, Some(journal)) => {
            let on_record = journal.formats_of(endpoint);
            missing(system, endpoint, &on_record).and_then(|missing| {
                let none_left = missing.len() == on_record.len();
                let state = FxState::read(system, journal::guid_of(endpoint))?;
                let doubtful = found != Found::Missing || none_left || state.has_others();
                // Or it is noted already, but not that there was harm.
                let known = found.harm() && journal.is_in_doubt(endpoint);
                if known || doubtful && !missing.is_empty() {
                    let name = seen.known_name(system, endpoint);
                    journal.doubt(endpoint, name, found.harm())?;
                }
                Ok(if *of_use { missing } else { Vec::new() })
            })
        }
    };
    let given = given.and_then(|missing| write(system, seen, endpoint, missing));
    let words = match source {
        Source::Backup { .. } => text::formats_put_back,
        Source::Memory(_) => text::formats_given_back,
    };
    let said = match &given {
        Err(error) if found.harm() || !source.is_the_backup() => {
            Err(io::Error::new(error.kind(), error.to_string()))
        }
        _ if found.harm() => Ok(std::mem::take(&mut seen.of(endpoint).unsaid).len()),
        _ => Ok(0),
    };
    tell(system, seen, endpoint, &said, words);
    given
}

/// Whether some recording from the microphone was seen to do harm while the
/// effects were tried, in this run or in an earlier one that left word.
fn harmed(journal: &Journal, seen: &mut Seen, endpoint: &str) -> bool {
    seen.of(endpoint).harmed || journal.has_failed(endpoint)
}

/// Whether any of the values is gone that were there `before` a recording that
/// failed. Not if that cannot be told. Those that were missing already are no
/// sign of anything.
pub fn has_cost(system: &dyn System, endpoint: &str, before: &io::Result<Vec<Format>>) -> bool {
    before.as_ref().is_ok_and(|before| {
        missing(system, endpoint, before).is_ok_and(|missing| !missing.is_empty())
    })
}

/// Notes that an effect may have made a recording fail while Deinklang's is on
/// a microphone on record: from now on its values may be nowhere but in the
/// backup, also for a later run, which may find nothing missing. If it cannot be
/// noted, whatever is written next says so.
pub fn note_failure(
    system: &mut dyn System,
    journal: &mut Journal,
    seen: &mut Seen,
    endpoint: &str,
) {
    let on_record = !journal.formats_of(endpoint).is_empty();
    let state = FxState::read(system, journal::guid_of(endpoint));
    if on_record && state.is_ok_and(|now| now.names_ours()) {
        let _ = journal.doubt(endpoint, seen.known_name(system, endpoint), true);
    }
}

/// Those of the values that are not there now.
fn missing(
    system: &dyn System,
    endpoint: &str,
    known: &[Format],
) -> io::Result<Vec<(String, Value)>> {
    let key = names::properties_key(journal::guid_of(endpoint));
    let mut missing = Vec::new();
    // It can go with a driver; then there is nothing to put a value into.
    if known.is_empty() || !system.key_exists(&key)? {
        return Ok(missing);
    }
    for format in known {
        let value = format.value()?;
        if system.get(&key, &format.name)?.is_none() {
            missing.push((format.name.clone(), value));
        }
    }
    Ok(missing)
}

/// Writes them all, also after one that fails: what is only held in memory is
/// lost if it is not written now. Returns how many, or the first error.
fn write(
    system: &mut dyn System,
    seen: &mut Seen,
    endpoint: &str,
    values: Vec<(String, Value)>,
) -> io::Result<usize> {
    let key = names::properties_key(journal::guid_of(endpoint));
    let mut given = Ok(values.len());
    for (name, value) in values {
        let written = system.set(&key, &name, &value);
        if written.is_ok() {
            seen.gave_back = true;
            seen.started_since = false;
            // One that went twice is still one.
            seen.of(endpoint).unsaid.insert(name);
        }
        given = given.and_then(|count| written.map(|()| count));
    }
    // Not flushed: whatever drops them from the backup does that first.
    given
}

fn tell(
    system: &mut dyn System,
    seen: &mut Seen,
    endpoint: &str,
    given: &io::Result<usize>,
    words: fn(&str, usize) -> String,
) {
    if matches!(given, Ok(0)) {
        return;
    }
    seen.gave_back = true;
    let name = seen.name_of(system, endpoint);
    system.say(&match given {
        Ok(count) => words(&name, *count),
        Err(error) => text::formats_not_put_back(&name, error),
    });
}

/// One ordinary recording outside a look and a test, for the list. What it
/// costs if it fails is written back. If it only says that the microphone is
/// gone or in use, what is missing may just not have been made yet.
pub fn record(
    system: &mut dyn System,
    journal: Option<&mut Journal>,
    seen: &mut Seen,
    endpoint: &str,
) -> Result<(), StreamFault> {
    let source = source(system, journal.as_deref(), seen, endpoint);
    let before = read(system, endpoint);
    let effect = driver_effect_runs(system, endpoint);
    let opened = system.try_microphone(endpoint, StreamMode::Default);
    seen.of(endpoint).tried(opened.clone(), effect);
    let Err(fault) = &opened else {
        return opened;
    };
    wait_until_still(system, endpoint);
    let mut journal = journal;
    if fault.may_be_an_effect()
        && let Some(journal) = &mut journal
    {
        note_failure(system, journal, seen, endpoint);
    }
    if fault.may_be_an_effect() || has_cost(system, endpoint, &before) {
        let given = give_back(system, journal, seen, endpoint, &source, Found::Harm);
        if source.is_the_backup() {
            match given {
                Ok(0) => {}
                Ok(_) => seen.of(endpoint).kept = Some(Kept::DroppedLate),
                Err(error) => seen.of(endpoint).kept = Some(Kept::NotWritten(error.to_string())),
            }
        }
    }
    opened
}

/// Whether an effect of the driver runs on a microphone, as far as that can be
/// told: what is said of a recording that fails goes by it.
pub fn driver_effect_runs(system: &dyn System, endpoint: &str) -> bool {
    FxState::read(system, journal::guid_of(endpoint)).is_ok_and(|now| now.others_run())
}

/// What Windows holds now that is not as the backup has it, for the user. Not
/// of a microphone whose effects are switched off now and were not then, or the
/// other way round: that is said, and its values have to be others. While they
/// are off, Windows makes fewer, so that one is missing is in order.
pub fn differences(system: &mut dyn System, journal: &Journal, seen: &mut Seen) -> Vec<String> {
    let mut found = Vec::new();
    for endpoint in journal.microphones_with_formats() {
        let now = FxState::read(system, journal::guid_of(&endpoint));
        let off = now.as_ref().is_ok_and(FxState::effects_disabled);
        let made_for = journal.formats_were_made_for(system, &endpoint);
        if now.is_ok_and(|now| made_for.is_some_and(|it| !it.serves(&now.before_the_mix()))) {
            continue;
        }
        let name = seen.name_of(system, &endpoint);
        let key = names::properties_key(journal::guid_of(&endpoint));
        for format in journal.formats_of(&endpoint) {
            let what = match (system.get(&key, &format.name), format.value()) {
                (Ok(Some(now)), Ok(value)) if now == value => continue,
                (Ok(None), _) if off => continue,
                (Ok(Some(_)), _) => "holds another value",
                (Ok(None), _) => "is missing",
                (Err(_), _) => "cannot be read",
            };
            found.push(format!("{} {what} ({name})", format.name));
        }
    }
    found
}

/// The first step, for every microphone in the list. What fails is tried again
/// in the second.
pub fn put_back(system: &mut dyn System, journal: &mut Journal, seen: &mut Seen) {
    let mut microphones = journal.microphones_with_formats();
    for endpoint in seen.to_look_at() {
        if !microphones.iter().any(|known| same_name(known, &endpoint)) {
            microphones.push(endpoint);
        }
    }
    for endpoint in microphones {
        let source = source(system, Some(journal), seen, &endpoint);
        let found = Found::harm_or(harmed(journal, seen, &endpoint), Found::Missing);
        let _ = give_back(system, Some(journal), seen, &endpoint, &source, found);
    }
}

/// The same once more after the audio services started, for a microphone that
/// is about to be tested, if an effect failed on it before: what was made for
/// the slot before goes only then. Without that Windows may have worked them
/// out anew just as well, and what it has not is not missed.
pub fn put_back_after_a_failure(
    system: &mut dyn System,
    journal: &mut Journal,
    seen: &mut Seen,
    endpoint: &str,
) {
    if !harmed(journal, seen, endpoint) {
        return;
    }
    let source = source(system, Some(journal), seen, endpoint);
    let given = give_back(system, Some(journal), seen, endpoint, &source, Found::Harm);
    if source.is_the_backup() && given.is_ok_and(|count| count > 0) {
        seen.of(endpoint).kept = Some(Kept::DroppedLate);
    }
}

/// The second step for one microphone, on record or not. What it comes to is
/// in the list. Returns whether values had to be written from the backup although
/// the audio services run: whether those last, only another start shows.
///
/// A recording that does not open because the microphone is gone or in use says
/// nothing about it, neither good nor bad: what is missing is written without a
/// word then, and the backup stays until somebody sees it open.
pub fn look(
    system: &mut dyn System,
    journal: &mut Journal,
    seen: &mut Seen,
    endpoint: &str,
) -> bool {
    let sound = system.audio_runs();
    let offered = sound
        && (seen.of(endpoint).expected || is_there(system, endpoint))
        && system.wait_for_microphone(endpoint).is_ok();
    let before = read(system, endpoint);
    let source = source(system, Some(journal), seen, endpoint);
    // Without a look, what was seen before counts.
    let mut harm = !offered && harmed(journal, seen, endpoint);
    let mut all_open = offered;
    if offered {
        for mode in StreamMode::ALL {
            // Whether they open is not for the list: the others may never
            // have, and the ordinary one has another turn. Many microphones
            // offer no raw mode, and a raw recording that fails for an effect
            // does not fail alone.
            if let Err(fault) = system.try_microphone(endpoint, mode)
                && !mode.raw()
            {
                all_open = false;
                harm |= fault.may_be_an_effect();
            }
        }
    }
    let mut given = Ok(0);
    let mut cost = false;
    if !all_open {
        let mut otherwise = Found::Missing;
        if offered {
            wait_until_still(system, endpoint);
            cost = has_cost(system, endpoint, &before);
            harm |= cost;
            otherwise = Found::NotOpened;
        }
        let found = Found::harm_or(harm, otherwise);
        given = give_back(system, Some(journal), seen, endpoint, &source, found);
    }
    let there = read(system, endpoint);
    let effect = driver_effect_runs(system, endpoint);
    let opened = offered.then(|| system.try_microphone(endpoint, StreamMode::Default));
    if let Some(Err(fault)) = &opened {
        // Nor may this one cost what the backup is about to forget.
        all_open = false;
        harm |= fault.may_be_an_effect();
        wait_until_still(system, endpoint);
        harm |= has_cost(system, endpoint, &there);
        let found = Found::harm_or(harm, Found::NotOpened);
        let more = give_back(system, Some(journal), seen, endpoint, &source, found);
        given = given.and_then(|count| Ok(count + more?));
    }
    if all_open {
        trust(system, journal, seen, endpoint);
    } else if offered && harm {
        note_failure(system, journal, seen, endpoint);
    }
    // Unless what the recording cost is written back, there is nothing to warn
    // of.
    let fragile = cost && given.is_ok();
    if !source.is_the_backup() && journal.formats_of(endpoint).is_empty() {
        // There is no copy that could help if these do not last.
        given = Ok(0);
    }
    // What went with its driver has no use for them any more.
    let key = names::properties_key(journal::guid_of(endpoint));
    let in_doubt = journal.is_in_doubt(endpoint) && system.key_exists(&key).unwrap_or(true);
    let late = sound && (harm || offered) && given.as_ref().is_ok_and(|count| *count > 0);
    // With more of them than before, the next one may cost nothing.
    let as_before = before.is_ok_and(|before| {
        let known = |it: &Format| before.iter().any(|was| same_name(&was.name, &it.name));
        read(system, endpoint).is_ok_and(|now| now.iter().all(known))
    });

    let microphone = seen.of(endpoint);
    microphone.on_record = !journal.formats_of(endpoint).is_empty();
    if offered {
        microphone.failed = false;
        microphone.harmed = false;
        microphone.fragile = fragile && as_before;
    }
    match opened {
        Some(opened) => microphone.tried(opened, effect),
        None if sound => microphone.unlooked = Some(text::NOT_OFFERED),
        None => microphone.unlooked = Some(text::NO_SOUND),
    }
    microphone.kept = match given {
        Err(error) => Some(Kept::NotWritten(error.to_string())),
        // Without harm, that nobody saw it open is all there may be to say.
        Ok(_) if late && harm => Some(Kept::DroppedLate),
        Ok(_) if in_doubt && microphone.on_record && !microphone.opens() => Some(Kept::NotSeen),
        Ok(_) => None,
    };
    late
}

/// The same for the microphones a new installation is not on: the one an
/// effect was moved away from, or was to be moved to. Returns those whose
/// values may leave the backup ([`Journal::finish`]); after the others
/// `uninstall` looks.
pub fn look_at_others(
    system: &mut dyn System,
    journal: &mut Journal,
    seen: &mut Seen,
) -> Vec<String> {
    let mut others = seen.to_look_at();
    others.retain(|other| !same_name(other, &journal.backup.endpoint));
    others.retain(|other| {
        look(system, journal, seen, other);
        let microphone = seen.of(other);
        // The backup stays anyhow, so it may as well wait for a look.
        let unseen = microphone.on_record && microphone.unlooked.is_some();
        microphone.kept.is_none() && !unseen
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
pub(crate) mod tests {
    use super::*;
    use crate::endpoint::tests::{GUID, endpoint};
    use crate::endpoint::{Endpoint, NO_NAME};
    use crate::install::tests::{
        BUILD, EVERY_STREAM, FakeSystem, KeptFormats, OURS, VOICE_CHATS, Windows, bare_machine,
        ended, installed, kept_values, library_of, microphone, no_program, request, values_for,
        with_formats,
    };
    use crate::install::{Request, install, uninstall};
    use crate::journal::tests::Scratch;
    use crate::names::pid;
    use crate::plan::Slot;
    use crate::registry::memory::MemoryRegistry;
    use crate::selftest::Verdict;
    use crate::selftest::tests::no_library;
    use crate::shared_block::Installation;
    use deinklang_service::attach::{Outcome, Stage};
    use std::path::Path;

    const OLDER: u64 = 0x0D;

    /// How many histories the dice play. This many take a second or two. The
    /// first 500,000 found nothing either when this file was last changed.
    const HISTORIES: u64 = 4000;

    /// Said whenever the backup stays although the effect is gone.
    const KEPT: &str = "the backup was kept";

    fn value(byte: u8) -> Value {
        let mut data = vec![byte; 48];
        // Made for the same effects as `kept_values`.
        data[47] = 0;
        Value {
            kind: REG_BINARY,
            data,
        }
    }

    /// What a recording runs into while the values are gone: the two errors
    /// of the trials. The first says that it was an effect, the second leaves
    /// that open, and the setup goes another way after each.
    fn faults() -> [StreamFault; 2] {
        [
            no_program(),
            StreamFault::Unclear("Unspecified error (0x80004005)".to_owned()),
        ]
    }

    const AGAIN: [Windows; 3] = [
        Windows::AsSeen,
        Windows::MindsEveryEffectBeforeTheMix,
        Windows::DropsThemWithAnyFailure,
    ];

    fn other() -> Endpoint {
        endpoint(2, "Headset (A50)", Presence::Active)
    }

    /// Two microphones with the formats Windows keeps, the first with an
    /// effect of its driver.
    fn machine() -> MemoryRegistry {
        let driver = [(&*names::fx(pid::MODE), Value::string("{driver mfx}"))];
        let one = with_formats(bare_machine().with(&names::fx_key(GUID), &driver), GUID);
        with_formats(one, other().guid())
    }

    /// That machine, on which the effect runs as endpoint effect, costs the
    /// formats as stream effect, and the driver's effect fails.
    fn system(fault: &StreamFault, windows: Windows) -> FakeSystem {
        let mut system = FakeSystem::new(machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        system.endpoints.push(other());
        system.registry.flush().unwrap();
        system.formats = Some(KeptFormats {
            windows,
            driver_fails: true,
            fault: Some(fault.clone()),
            refused_in: vec![Slot::Mode],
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

    /// Says whether the driver's effect fails from now on; returns whether it
    /// did.
    fn driver_fails(system: &mut FakeSystem, fails: bool) -> bool {
        let formats = system.formats.as_mut();
        formats.is_some_and(|it| std::mem::replace(&mut it.driver_fails, fails))
    }

    /// Installs on the first microphone before the driver's effect fails. Over
    /// one that failed already, Deinklang's would go into another slot.
    fn installed_before(system: &mut FakeSystem, backup: &Path) {
        let fails = driver_fails(system, false);
        let outcome = install(system, backup, &request(&microphone()));
        assert_eq!(outcome, Outcome::FINISHED, "{:?}", system.said);
        driver_fails(system, fails);
        system.fresh();
    }

    /// Puts an older build on the first microphone, and has one to install
    /// that runs in no slot.
    fn with_an_older_one(system: &mut FakeSystem, backup: &Path) {
        system.carries = OLDER;
        installed_before(system, backup);
        system.carries = BUILD;
        system.broken = vec![BUILD];
    }

    /// Puts Deinklang's into this slot of the first microphone, in order.
    fn with_an_older_one_in(system: &mut FakeSystem, slot: Slot, backup: &Path) {
        system.working = vec![(slot, EVERY_STREAM.to_vec())];
        with_an_older_one(system, backup);
    }

    /// The beginning of what is said of a microphone that did not open.
    fn shut(microphone: &Endpoint, reason: &str) -> String {
        let fault = StreamFault::Denied(reason.to_owned());
        let said = text::shut(&microphone.name, &fault, true, true);
        said.trim_end_matches('.').to_owned()
    }

    fn not_offered(microphone: &Endpoint, on_record: bool) -> String {
        text::not_looked_at(&microphone.name, text::NOT_OFFERED, on_record)
    }

    fn kept(microphone: &Endpoint) -> String {
        text::stays_in_the_backup(&microphone.name, &Kept::NotSeen)
    }

    /// The same, whatever the reason.
    fn stays_on_record(microphone: &Endpoint) -> String {
        format!(
            "the audio formats of {} stays in the backup",
            microphone.name
        )
    }

    /// The reason in that line.
    pub(crate) fn because(why: Kept) -> String {
        let said = text::stays_in_the_backup("", &why);
        said.split_once("backup: ").unwrap().1.to_owned()
    }

    fn names_of(journal: &Journal) -> Seen {
        let mut seen = Seen::default();
        seen.know_all(journal);
        seen
    }

    fn assert_alive(system: &mut FakeSystem, when: &str) {
        for microphone in [microphone(), other()] {
            assert!(system.opens(&microphone.id), "{when}: {:?}", system.said);
            let key = names::properties_key(microphone.guid());
            let state = FxState::read(&system.registry, microphone.guid()).unwrap();
            let windows = system.formats.as_ref().unwrap().windows;
            for (name, value) in values_for(&state, windows) {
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
        // The older one sat in the stream slot, which is therefore the first to
        // be tried. By now the driver's effect fails, so that costs the values,
        // and only with them the next slot is any good.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        system.working = vec![(Slot::Stream, EVERY_STREAM.to_vec())];
        with_an_older_one(&mut system, &scratch.file());
        assert_eq!(system.attached(&microphone().id), [Slot::Stream]);
        system.broken.clear();
        system.working = vec![(Slot::Endpoint, EVERY_STREAM.to_vec())];
        let _ = install(&mut system, &scratch.file(), &plain());
        let ran = system
            .said
            .iter()
            .position(|line| line.contains("the effect ran"));
        let tried = system
            .said
            .iter()
            .position(|line| line.contains("Trying the endpoint"));
        assert!(tried.is_some() && ran > tried, "{:#?}", system.said);
    }

    #[test]
    fn a_removal_brings_a_microphone_back_that_lost_its_formats_meanwhile() {
        each(|mut system, when| {
            let scratch = Scratch::new();
            with_an_older_one(&mut system, &scratch.file());
            lose(&mut system, &microphone());
            assert!(!system.opens(&microphone().id), "{when}");
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert!(system.said("put back from the backup"), "{when}");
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
            let mut system = system(&faults()[0], Windows::AsSeen);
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
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        // As in the dumps: others than before, and one more.
        let key = names::properties_key(GUID);
        let new = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},4";
        for name in [kept_values()[0].0, new] {
            system.registry.set(&key, name, &value(9)).unwrap();
        }
        system.broken.clear();
        driver_fails(&mut system, false);
        assert!(matches!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::Done { .. }
        ));
        driver_fails(&mut system, true);
        lose(&mut system, &microphone());
        system.registry.delete_value(&key, new).unwrap();
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_untouched(&mut system, "after an update");
    }

    #[test]
    fn a_format_chosen_since_the_installation_stays_over_a_way_back() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
        with_an_older_one(&mut system, &scratch.file());
        let key = names::properties_key(GUID);
        let chosen = value(9);
        let (name, _) = &kept_values()[0];
        system.registry.set(&key, name, &chosen).unwrap();
        // In that slot Windows does not drop it.
        let asked = Request {
            slot: Some(Slot::Endpoint),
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
        assert_eq!(system.recordings, 2);
    }

    /// Takes the record away, as if an earlier setup had made the backup.
    fn without_a_record(backup: &Path) {
        let mut journal = Journal::load(backup).unwrap().unwrap();
        journal.forget_formats_of(&microphone().id);
        journal.save().unwrap();
    }

    #[test]
    fn without_a_record_a_dead_microphone_is_not_called_as_before() {
        for windows in AGAIN {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], windows);
            with_an_older_one(&mut system, &scratch.file());
            without_a_record(&scratch.file());
            lose(&mut system, &microphone());
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert!(!system.opens(&microphone().id));
            assert!(!system.said("is as it was before"), "{:?}", system.said);
            assert!(system.said(&shut(&microphone(), "%1 is not a valid")));
            assert!(system.said(text::NO_RECORD));
        }
    }

    #[test]
    fn an_update_that_is_refused_costs_a_microphone_without_a_record_nothing() {
        // As over an installation by an earlier setup, with the older one to go
        // back to or without, and with every slot to try or only the one that
        // costs the values.
        each(|system, when| {
            for (way_back, slot) in [
                (true, None),
                (false, None),
                (true, Some(Slot::Stream)),
                (false, Some(Slot::Stream)),
            ] {
                let when = format!("{when}, {way_back}, {slot:?}");
                let mut system = system.clone();
                let scratch = Scratch::new();
                with_an_older_one(&mut system, &scratch.file());
                without_a_record(&scratch.file());
                if !way_back {
                    system.libraries.clear();
                }
                let asked = Request { slot, ..plain() };
                install(&mut system, &scratch.file(), &asked);
                assert!(system.said("Trying the stream effect"), "{when}");
                assert_eq!(system.said(text::NO_WAY_BACK), !way_back, "{when}");
                assert!(!system.said(&shut(&microphone(), "")), "{when}");
                assert!(!system.said(&text::fragile(&microphone().name)), "{when}");
                assert_alive(&mut system, &when);
                if way_back {
                    assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
                    assert_alive(&mut system, &when);
                }
            }
        });
    }

    #[test]
    fn a_microphone_in_order_without_a_record_hears_nothing_of_a_way_back() {
        // Windows does not run the new build in any slot, and no recording
        // fails. The values go with the stream effect and come back.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        driver_fails(&mut system, false);
        system.formats.as_mut().unwrap().refused_in.clear();
        without_a_record(&scratch.file());
        system.refused.clear();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::WentBack);
        assert!(!system.said("notes on"), "{:#?}", system.said);
        assert_alive(&mut system, "in order");
    }

    #[test]
    fn what_was_held_before_the_first_stop_is_only_for_the_effects_it_was_made_with() {
        // The older one is in the stream slot, and there is no way back to it.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        system.working = vec![(Slot::Stream, EVERY_STREAM.to_vec())];
        with_an_older_one(&mut system, &scratch.file());
        without_a_record(&scratch.file());
        let first = read(&system, &microphone().id).unwrap();
        system.libraries.clear();
        // In that slot Windows makes them anew, but for the voice chats' one.
        let asked = Request {
            slot: Some(Slot::PreMix),
            ..plain()
        };
        install(&mut system, &scratch.file(), &asked);
        assert!(system.said(text::NO_WAY_BACK), "{:?}", system.said);
        // Windows would drop them at the next start.
        let now = read(&system, &microphone().id).unwrap();
        assert!(
            now.iter()
                .all(|it| it.name == names::PERIOD || !first.contains(it))
        );
        assert!(system.said(&text::fragile(&microphone().name)));
    }

    #[test]
    fn everything_is_as_before_only_if_every_microphone_was_seen_to_open() {
        // The effect was to move, and the older one cannot come back.
        for on_record in [true, false] {
            for opens in [true, false] {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], Windows::AsSeen);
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
        // The values are put back from memory, and nobody can look any more.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        without_a_record(&scratch.file());
        system.libraries.clear();
        system.away_after = Some(1);
        let asked = Request {
            slot: Some(Slot::Stream),
            ..plain()
        };
        install(&mut system, &scratch.file(), &asked);
        assert!(system.has_formats(&microphone().id));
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
                let mut system = system(&faults()[0], Windows::AsSeen);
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            system.shut_whatever = vec![microphone().id];
            if removing {
                system.failing = vec!["list keys"];
                uninstall(&mut system, &scratch.file());
                assert!(system.said(&text::undo_incomplete(text::PUT_BACK)));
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
            let mut system = system(&faults()[0], Windows::AsSeen);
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
            // Windows made it for other effects, or the user chose it: nobody
            // can tell without the microphone, so the one before is kept.
            let stays = away && there;
            assert_eq!(system.said(&named), !stays, "{:?}", system.said);
            assert_eq!(system.said(&kept(&microphone())), stays);
            assert_eq!(scratch.file().exists(), stays);
            assert!(!system.said("is as it was before"));
        }
    }

    #[test]
    fn what_cannot_be_written_back_stays_in_the_backup_for_the_next_removal() {
        for installing in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            let microphone = microphone();
            if installing {
                // With the brace, or it would be the key of the effects too.
                system.registry.refuse = vec![r"}\properties".to_owned()];
                let asked = Request {
                    slot: Some(Slot::Stream),
                    ..request(&microphone)
                };
                // That something is left to do for the notes does not take the
                // place of what came of the installation.
                let outcome = install(&mut system, &scratch.file(), &asked);
                assert_eq!(outcome, Outcome::NothingLoaded { consent: false });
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
                // Neither speaks of an effect.
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], Windows::AsSeen);
                if removing {
                    with_an_older_one(&mut system, &scratch.file());
                } else {
                    system.working.clear();
                    system.formats.as_mut().unwrap().driver_fails = false;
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
                assert_eq!(system.said(text::AFTER_UNAVAILABLE), advice);
                assert!(!system.said(text::AFTER_SHUT));
                assert!(!system.said("Everything is as it was before"));
                // Nothing was missing, so nothing is lost with it. But after
                // the stream slot was tried, somebody has to see it open.
                assert_eq!(scratch.file().exists(), !removing);
                assert_eq!(system.said(&kept(&microphone())), !removing);
                let left = Installation::of(&Journal::load(&scratch.file()));
                let expected = if removing {
                    Installation::Nothing
                } else {
                    Installation::FormatsKept
                };
                assert_eq!(left, expected);
                assert!(!system.said("Windows had lost"), "{:?}", system.said);
                assert_untouched(&mut system, "in use");
            }
        }
    }

    /// Does what leads to a removal with values missing, and returns the
    /// outcome and what was said.
    fn removed_after(spoil: impl FnOnce(&mut FakeSystem)) -> (Outcome, FakeSystem, Scratch) {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
        with_an_older_one(&mut system, &scratch.file());
        lose(&mut system, &microphone());
        spoil(&mut system);
        let outcome = uninstall(&mut system, &scratch.file());
        (outcome, system, scratch)
    }

    #[test]
    fn the_backup_stays_until_the_microphone_was_seen_to_open_with_them() {
        type Spoil = fn(&mut FakeSystem);
        let cases: [(Spoil, Spoil, String, Outcome); 6] = [
            (
                |system| system.failing = vec!["start audio"],
                |system| {
                    system.failing.clear();
                    system.start_audio().unwrap();
                },
                because(Kept::NotRestarted),
                Outcome::SoundNotStarted,
            ),
            (
                |system| system.failing = vec!["stop audio"],
                |system| system.failing.clear(),
                because(Kept::NotRestarted),
                Outcome::Failed,
            ),
            (
                |system| system.endpoints[0].presence = Presence::Unplugged,
                |system| system.endpoints[0].presence = Presence::Active,
                because(Kept::NotSeen),
                Outcome::Failed,
            ),
            (
                |system| system.microphone_fault = Some(StreamFault::Denied("denied".into())),
                |system| system.microphone_fault = None,
                because(Kept::NotSeen),
                Outcome::Failed,
            ),
            (
                |system| system.registry.refuse = vec![r"}\properties".to_owned()],
                |system| system.registry.refuse.clear(),
                "access denied".to_owned(),
                Outcome::Failed,
            ),
            (
                |system| {
                    let formats = system.formats.as_mut().unwrap();
                    formats.windows = Windows::DropsThemWithEveryVoiceChat;
                },
                |system| system.formats.as_mut().unwrap().windows = Windows::AsSeen,
                because(Kept::DroppedLate),
                Outcome::Failed,
            ),
        ];
        for (spoil, cure, reason, expected) in cases {
            let reason = &reason;
            for installing in [false, true] {
                let (outcome, mut system, scratch) = removed_after(spoil);
                assert_eq!(outcome, expected, "{reason}");
                // Where the sound did not stop, more than the copy is left.
                let held = system.said("Stopping the audio services failed");
                assert_eq!(system.said(&text::still_held(false)), held, "{reason}");
                assert_eq!(system.said(KEPT), !held, "{reason}");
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
            ("stop audio", Kept::NotRestarted),
            ("start audio", Kept::NotRestarted),
        ] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            system.failing = vec![step];
            uninstall(&mut system, &scratch.file());
            assert!(system.said(&because(reason)));
            assert!(scratch.file().exists());
        }
    }

    #[test]
    fn a_first_installation_taken_back_keeps_the_backup_for_the_same_reasons() {
        for (step, outcome, says) in [
            ("stop audio", Outcome::Failed, &*text::still_held(false)),
            ("start audio", Outcome::SoundNotStarted, KEPT),
        ] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            system.working.clear();
            system.failing_after_test = vec![step];
            let microphone = microphone();
            let asked = request(&microphone);
            assert_eq!(install(&mut system, &scratch.file(), &asked), outcome);
            assert!(system.said(says) && !system.said("is as it was before"));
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
            let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
            spoil(&mut system, &scratch.file());
            assert!(system.said(said), "{said}: {:?}", system.said);
            assert!(system.has_formats(&microphone().id), "{said}");
            assert!(scratch.file().exists(), "{said}");
        };
        let lost = |system: &mut FakeSystem| {
            lose(system, &microphone());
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
            let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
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
                assert!(
                    lives || system.said("Could not put back Windows' notes"),
                    "{at}"
                );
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
                    // Goes with the start, so that there is a second one.
                    system.make_formats_misfit(&microphone().id);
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
                second_stop +=
                    u32::from(stops.count() == 1 && system.said(&because(Kept::NotRestarted)));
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
            if lost {
                system.make_formats_misfit(&microphone().id);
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
            assert_eq!(system.said(&stays_on_record(&microphone())), lost);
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
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        lose(&mut system, &microphone());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let in_the_way = journal::files(&scratch.file())[2].clone();
        std::fs::create_dir(&in_the_way).unwrap();
        let mut seen = Seen::default();
        seen.of(&microphone().id).harmed = true;
        put_back(&mut system, &mut journal, &mut seen);
        assert!(system.said("Could not put back Windows' notes"));
        assert!(!system.has_formats(&microphone().id));
        std::fs::remove_dir(&in_the_way).unwrap();
        put_back(&mut system, &mut journal, &mut Seen::default());
        assert!(system.has_formats(&microphone().id));
    }

    #[test]
    fn after_an_interruption_the_list_is_not_taken_at_its_word() {
        // The sound may have been off, and with it every microphone.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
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
            let mut system = system(&faults()[0], Windows::AsSeen);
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
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            system.broken.clear();
            system.endpoints[0].presence = Presence::Unplugged;
            if noted {
                lose(&mut system, &microphone());
            }
            let to = other();
            install(&mut system, &scratch.file(), &request(&to));
            let name = microphone().name;
            // While nothing speaks of harm, it only waits there.
            assert_eq!(system.said(&kept(&microphone())), noted);
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            assert!(!journal.formats_of(&microphone().id).is_empty());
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
                let kept = kept(&microphone());
                assert!(system.said(&kept), "{:?}", system.said);
                assert!(system.said(&not_offered(&microphone(), true)));
            }
            let text = std::fs::read_to_string(scratch.file()).unwrap();
            assert!(text.contains(&format!("name = \"{name}\"")), "{text}");
        }
    }

    #[test]
    fn a_backup_kept_for_all_its_microphones_names_them_all() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let formats = read(&system, &other().id).unwrap();
        journal.keep_formats(&formats).unwrap();
        system.failing = vec!["stop audio"];
        uninstall(&mut system, &scratch.file());
        for name in [microphone().name, other().name] {
            assert!(system.said(&text::stays_in_the_backup(&name, &Kept::NotRestarted)));
        }

        // Also where each has a reason of its own.
        system.failing.clear();
        for microphone in [microphone(), other()] {
            journal.doubt(&microphone.id, None, true).unwrap();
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
        // other one, whose driver has no effects, is in doubt for a reason of
        // its own.
        for unplugged in [false, true] {
            let scratch = Scratch::new();
            let again = Windows::DropsThemWithEveryVoiceChat;
            let mut system = system(&faults()[0], again);
            with_an_older_one(&mut system, &scratch.file());
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            let formats = read(&system, &other().id).unwrap();
            journal.keep_formats(&formats).unwrap();
            for microphone in [microphone(), other()] {
                lose(&mut system, &microphone);
            }
            if unplugged {
                system.endpoints[1].presence = Presence::Unplugged;
            } else {
                system.shut_whatever = vec![other().id];
            }
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
            for (name, reason) in [
                (microphone().name, Kept::DroppedLate),
                (other().name, Kept::NotSeen),
            ] {
                let kept = text::stays_in_the_backup(&name, &reason);
                assert!(system.said(&kept), "{:?}", system.said);
            }
            assert!(system.said("If you have none of them any more"));
        }
    }

    #[test]
    fn a_microphone_without_a_name_for_the_moment_is_not_noted_as_no_name() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
        let mut system = system(&faults()[0], Windows::AsSeen);
        let id = microphone().id;
        let mut journal = Journal::create(&scratch.file(), &id, "Microphone", None).unwrap();
        system.failing = vec!["registry read"];
        let mut seen = Seen::default();
        look(&mut system, &mut journal, &mut seen, &id);
        assert!(seen.all_open() && !seen.keep_the_backup());
    }

    #[test]
    fn a_backup_that_still_lists_changes_is_not_said_to_hold_nothing_else() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        system.failing = vec!["start audio"];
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
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        // Not even if it got values back before that.
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.doubt(&microphone().id, None, true).unwrap();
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
        let mut system = system(&faults()[0], Windows::DropsThemWithEveryVoiceChat);
        system.working.clear();
        install(&mut system, &scratch.file(), &request(&microphone()));
        assert!(system.said(&because(Kept::DroppedLate)));
        assert!(!system.said("is as it was before"));
        assert!(scratch.file().exists());
    }

    #[test]
    fn what_windows_writes_at_every_start_is_no_difference() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        system.working.clear();
        system.windows_writes_formats = vec![(1, names::PERIOD, value(9))];
        install(&mut system, &scratch.file(), &request(&microphone()));
        assert!(system.said("Everything is as it was before."));
    }

    #[test]
    fn a_microphone_that_is_not_there_gets_what_can_be_given_without_it() {
        for lost in [true, false] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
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
                assert!(!system.said("Windows had lost"));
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
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let formats = read(&system, &other().id).unwrap();
        journal.keep_formats(&formats).unwrap();
        lose(&mut system, &other());
        driver_fails(&mut system, false);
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
        let mut system = system(&faults()[0], Windows::AsSeen);
        system.working.clear();
        driver_fails(&mut system, false);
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
                system.make_formats_misfit(&microphone().id);
                system.stop_audio().unwrap();
                system.start_audio().unwrap();
                assert!(!system.has_formats(&microphone().id));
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
        let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
        with_an_older_one(&mut system, &scratch.file());
        system.broken.clear();
        let from = if moving { microphone() } else { other() };
        if !moving {
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            let formats = read(&system, &from.id).unwrap();
            journal.keep_formats(&formats).unwrap();
        }
        lose(&mut system, &from);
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
                // Or Windows makes them anew, and none is missed.
                system.shut_whatever = vec![id.clone()];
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
        let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
        let formats = system.formats.as_mut().unwrap();
        formats.driver_fails = false;
        let outcome = install(&mut system, &scratch.file(), &request(&microphone()));
        assert_eq!(outcome, Outcome::FINISHED);
        assert!(system.has_formats(&microphone().id));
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
                let mut system = system(&faults()[0], Windows::AsSeen);
                with_an_older_one(&mut system, &scratch.file());
                lose(&mut system, &microphone());
                if removing {
                    system.failing = vec!["list keys"];
                    spoil(&mut system);
                    uninstall(&mut system, &scratch.file());
                    assert!(system.said(&text::undo_incomplete(text::PUT_BACK)));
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
                let mut system = system(&faults()[0], Windows::AsSeen);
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
        let mut system = system(&faults()[0], Windows::AsSeen);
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
        let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
        with_an_older_one(&mut system, &scratch.file());
        system.broken.clear();
        system.working.push((Slot::Mode, EVERY_STREAM.to_vec()));
        let was_ended = ended(&mut system, 12, |system| {
            install(system, &scratch.file(), &plain());
        });
        assert!(was_ended);
        system.end_at = None;
        system.fresh();
        lose(&mut system, &microphone());
        system.audio_running = false;
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert!(matches!(outcome, Outcome::Done { .. }), "{outcome:?}");
        assert!(system.said("put back from the backup"));
        assert!(!system.said(&stays_on_record(&microphone())));
        assert!(!system.said(&shut(&microphone(), "")));
    }

    #[test]
    fn an_installation_nobody_tested_says_that_and_not_that_there_is_no_record() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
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
        // In use during the look before it, and then no more; or the microphone
        // goes away between the two.
        for goes_away in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            system.failing = vec!["self-test"];
            if goes_away {
                system.away_after = Some(2);
            } else {
                system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
                system.recordings_that_open = 1;
                system.fault_ends_after = Some(3);
            }
            install(&mut system, &scratch.file(), &plain());
            assert!(system.said(text::BACK_UNTESTED), "{:?}", system.said);
            let named = system.said(&not_offered(&microphone(), true));
            assert_eq!(named, goes_away, "{:?}", system.said);
            assert!(!system.said(&shut(&microphone(), "")), "{:?}", system.said);
        }
    }

    #[test]
    fn a_last_recording_that_differs_from_the_look_before_it_counts_and_costs_no_values() {
        // The check and the two of the look come before it.
        for on_record in [true, false] {
            for opens in [true, false] {
                let when = format!("{on_record}, {opens}");
                let scratch = Scratch::new();
                let again = Windows::DropsThemWithAnyFailure;
                let mut system = system(&faults()[0], again);
                with_an_older_one(&mut system, &scratch.file());
                if !on_record {
                    without_a_record(&scratch.file());
                }
                system.failing = vec!["self-test"];
                system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
                system.recordings_that_open = if opens { 2 } else { 3 };
                system.fault_ends_after = opens.then_some(3);
                install(&mut system, &scratch.file(), &plain());
                assert_eq!(system.recordings, 4, "{when}");
                assert!(system.said(text::BACK_UNTESTED), "{when}");
                let named = system.said(&shut(&microphone(), "in use"));
                assert_eq!(named, !opens, "{when}: {:?}", system.said);
                assert!(system.has_formats(&microphone().id), "{when}");
                let stays = system.said(&stays_on_record(&microphone()));
                assert_eq!(stays, on_record, "{when}: {:?}", system.said);
            }
        }
    }

    #[test]
    fn the_check_before_an_installation_does_not_cost_the_microphone_its_values() {
        // On a first installation, and over one with a record or without.
        for (there, on_record) in [(false, false), (true, true), (true, false)] {
            for (fault, refused) in [
                (StreamFault::Unavailable("in use".to_owned()), true),
                (StreamFault::Denied("denied".to_owned()), true),
                (faults()[1].clone(), !there),
            ] {
                let when = format!("{there}, {on_record}, {fault:?}");
                let scratch = Scratch::new();
                let again = Windows::DropsThemWithAnyFailure;
                let mut system = system(&faults()[0], again);
                driver_fails(&mut system, false);
                if there {
                    with_an_older_one(&mut system, &scratch.file());
                    system.broken.clear();
                }
                if !on_record && there {
                    without_a_record(&scratch.file());
                }
                system.microphone_fault = Some(fault);
                system.fault_ends_after = Some(1);
                let microphone = microphone();
                install(&mut system, &scratch.file(), &request(&microphone));
                assert_alive(&mut system, &when);
                assert!(system.said("They are put back"), "{when}");
                assert!(!system.said("Nothing was changed."), "{when}");
                assert_eq!(system.said("Nothing else was changed."), refused, "{when}");
                // Nobody has seen yet that they last.
                let stays = system.said(&stays_on_record(&microphone));
                assert_eq!(stays, refused && on_record, "{when}: {:?}", system.said);
                assert_eq!(scratch.file().exists(), there, "{when}");
            }
        }
    }

    #[test]
    fn what_the_check_cost_and_cannot_be_written_back_stays_in_the_backup() {
        let scratch = Scratch::new();
        let again = Windows::DropsThemWithAnyFailure;
        let mut system = system(&faults()[0], again);
        with_an_older_one(&mut system, &scratch.file());
        system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
        system.registry.refuse = vec![r"}\properties".to_owned()];
        install(&mut system, &scratch.file(), &plain());
        assert!(system.said("Could not put back Windows' notes"));
        assert!(system.said(&stays_on_record(&microphone())));
    }

    #[test]
    fn a_value_that_cannot_be_written_back_does_not_cost_the_others() {
        // There is no record yet, so they are nowhere else.
        for at in 0..4 {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::DropsThemWithAnyFailure);
            system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
            let before = read(&system, &microphone().id).unwrap();
            // The first changes of all are the values written back.
            system.fail_at = Some(at + 1);
            install(&mut system, &scratch.file(), &request(&microphone()));
            let after = read(&system, &microphone().id).unwrap();
            assert_eq!(before.len() - after.len(), 1, "{at}: {after:?}");
            assert!(after.iter().all(|format| before.contains(format)), "{at}");
            let error = std::io::Error::other("went wrong");
            let failed = text::formats_not_put_back(&microphone().name, &error);
            assert!(system.said(&failed), "{at}: {:?}", system.said);
            assert!(system.said("Nothing else was changed."), "{at}");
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
                let mut system = system(&faults()[0], Windows::AsSeen);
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

    /// Where the last line is that has this in it.
    fn last(system: &FakeSystem, part: &str) -> Option<usize> {
        system.said.iter().rposition(|line| line.contains(part))
    }

    /// An installation broken off with the effect on the microphone still, or
    /// off it and the values written back, and the sound running.
    fn broken_off(system: &mut FakeSystem, backup: &Path) {
        with_an_older_one(system, backup);
        system.broken.clear();
        lose(system, &microphone());
        // Before the audio services start again.
        assert!(ended(system, 12, |system| {
            install(system, backup, &plain());
        }));
        system.end_at = None;
        system.start_audio().unwrap();
        system.fresh();
        let journal = Journal::load(backup).unwrap().unwrap();
        assert!(journal.is_in_doubt(&microphone().id));
        assert!(journal.backup.slot.is_none());
    }

    #[test]
    fn what_the_check_before_an_installation_finds_replaces_what_the_look_before_it_found() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        broken_off(&mut system, &scratch.file());
        driver_fails(&mut system, false);
        // In use during the look, and free at the check.
        system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
        system.fault_ends_after = Some(2);
        system.failing = vec!["stop audio"];
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::Failed);
        assert_eq!(system.recordings, 3);
        assert!(!system.said("in use"), "{:?}", system.said);
        // It was seen to open with them after all.
        assert!(!system.said(&because(Kept::NotSeen)), "{:?}", system.said);
    }

    #[test]
    fn a_look_that_found_it_shut_is_told_of_if_windows_offers_it_no_more_at_the_check() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        broken_off(&mut system, &scratch.file());
        system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
        system.away_after = Some(2);
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        assert!(system.said("cannot be tested: the microphone is not active"));
        assert!(system.said(&shut(&microphone(), "in use")));
        assert!(system.said(&kept(&microphone())));
    }

    #[test]
    fn a_microphone_found_shut_by_the_check_is_named_once_whatever_fails_after_it() {
        let denied = || Some(StreamFault::Denied("denied".to_owned()));
        // The refusal says it.
        let scratch = Scratch::new();
        let mut one = system(&faults()[0], Windows::AsSeen);
        one.microphone_fault = denied();
        install(&mut one, &scratch.file(), &request(&microphone()));
        let named = |system: &FakeSystem| {
            let lines = system.said.iter();
            lines.filter(|line| line.contains("denied")).count()
        };
        assert!(one.said("cannot be recorded from: denied"));
        assert_eq!(named(&one), 1, "{:?}", one.said);

        // The refusal is about something else.
        let mut two = system(&faults()[0], Windows::AsSeen);
        two.microphone_fault = denied();
        two.failing = vec!["read values"];
        let outcome = install(&mut two, &scratch.file(), &request(&microphone()));
        assert_eq!(outcome, Outcome::Failed);
        assert!(two.said("Cannot read the registry") && two.said("Nothing was changed."));
        assert!(two.said(&shut(&microphone(), "denied")), "{:?}", two.said);
        assert_eq!(named(&two), 1, "{:?}", two.said);
    }

    #[test]
    fn what_the_test_of_an_installation_that_is_there_finds_is_said() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        driver_fails(&mut system, false);
        installed_before(&mut system, &scratch.file());
        system.unheard_from_test = Some((1, Verdict::NoAudio));
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        assert!(system.said("cannot be tested at the moment"));
        let named = shut(&microphone(), "hardly any audio arrived");
        assert!(system.said(&named), "{:?}", system.said);
        // There is a record, so nobody says that there is none.
        assert!(!system.said(text::NO_RECORD));
    }

    #[test]
    fn a_microphone_tried_before_the_change_is_not_said_not_to_have_been_tried() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        broken_off(&mut system, &scratch.file());
        system.shut_whatever = vec![microphone().id];
        let asked = Request {
            verify: false,
            ..plain()
        };
        assert!(installed(&mut system, &scratch.file(), &asked));
        assert!(system.said(&shut(&microphone(), "shut")));
        let named = text::not_looked_at(&microphone().name, text::NOT_TRIED, true);
        assert!(system.said(&named), "{:?}", system.said);
        // Not in this run, that is: with these effects.
        assert!(!system.said("This run did not"));
        assert!(text::NOT_TRIED.ends_with("with the effects that are on it now"));
    }

    /// Windows drops the values when the recording of a voice chat fails.
    ///
    /// So it does if the value for those is missing.
    fn next_failure_costs(system: &mut FakeSystem) {
        system.formats.as_mut().unwrap().driver_fails = true;
        let key = names::properties_key(GUID);
        system.registry.delete_value(&key, VOICE_CHATS).unwrap();
    }

    fn assert_given_back(system: &mut FakeSystem, when: &str) {
        let given = text::formats_given_back(&microphone().name, 4);
        assert!(system.said(&given), "{when}: {:?}", system.said);
        assert!(!system.said(&shut(&microphone(), "")), "{when}");
        assert!(system.has_formats(&microphone().id), "{when}");
        // With the one for voice chats missing, it can happen again.
        assert!(system.said(&text::fragile(&microphone().name)), "{when}");
    }

    #[test]
    fn a_look_does_not_cost_a_microphone_without_a_record_its_values() {
        for removing in [true, false] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            without_a_record(&scratch.file());
            next_failure_costs(&mut system);
            if removing {
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            } else {
                // Refused, and there is no way back.
                system.libraries.clear();
                let asked = Request {
                    slot: Some(Slot::Endpoint),
                    ..plain()
                };
                install(&mut system, &scratch.file(), &asked);
                assert!(system.said("An ordinary recording opens."));
            }
            assert!(!scratch.file().exists());
            assert_given_back(&mut system, &format!("{removing}"));
        }
    }

    #[test]
    fn what_is_said_goes_by_a_recording_after_those_that_can_cost_the_values() {
        // They cannot be written back either.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        without_a_record(&scratch.file());
        next_failure_costs(&mut system);
        system.registry.refuse = vec![r"}\properties".to_owned()];
        uninstall(&mut system, &scratch.file());
        assert!(system.said("Could not put back Windows' notes"));
        assert!(system.said(&shut(&microphone(), "%1 is not a valid")));
    }

    #[test]
    fn values_the_last_recording_costs_are_not_forgotten() {
        for on_record in [true, false] {
            let scratch = Scratch::new();
            let again = Windows::DropsThemWithAnyFailure;
            let mut system = system(&faults()[0], again);
            with_an_older_one(&mut system, &scratch.file());
            if !on_record {
                without_a_record(&scratch.file());
            }
            // The first one opens, the last does not.
            system.recordings_that_open = 1;
            system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
            uninstall(&mut system, &scratch.file());
            assert!(system.has_formats(&microphone().id), "{on_record}");
            assert_eq!(scratch.file().exists(), on_record);
            let kept = text::stays_in_the_backup(&microphone().name, &Kept::DroppedLate);
            assert_eq!(system.said(&kept), on_record, "{:?}", system.said);
        }
    }

    #[test]
    fn what_windows_needs_no_more_is_not_written_back() {
        // Of the time with the effect, on a healthy microphone, with raw mode
        // or without it.
        let name = "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},4";
        let key = names::properties_key(GUID);
        let replaced = plain();
        for (testing, no_raw) in [(false, false), (false, true), (true, false)] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            without_a_record(&scratch.file());
            system.registry.set(&key, name, &value(9)).unwrap();
            system.out_of_date = Some(name);
            system.no_raw = no_raw;
            if testing {
                // All kinds of recording open in the test.
                assert_eq!(
                    install(&mut system, &scratch.file(), &replaced),
                    Outcome::WentBack
                );
            } else {
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            }
            assert_eq!(system.registry.get(&key, name).unwrap(), None);
            assert!(
                !system.said("put back from the backup"),
                "{:?}",
                system.said
            );
        }
    }

    #[test]
    fn a_test_that_costs_the_values_does_not_leave_the_microphone_without_them() {
        // An update, a first installation, and one that finds all in place.
        // The error of the voice chat's recording is one that fits both.
        for (on_record, again) in [(false, true), (true, true), (true, false), (false, false)] {
            let when = format!("{on_record}, again: {again}");
            let scratch = Scratch::new();
            let mut system = system(&faults()[1], Windows::AsSeen);
            installed_before(&mut system, &scratch.file());
            if !on_record {
                without_a_record(&scratch.file());
            }
            next_failure_costs(&mut system);
            let asked = Request {
                replace: again,
                ..plain()
            };
            let outcome = install(&mut system, &scratch.file(), &asked);
            if again {
                assert!(matches!(outcome, Outcome::Done { .. }), "{when}");
            } else {
                assert_eq!(outcome, Outcome::AlreadyThere, "{when}");
            }
            assert_eq!(system.tests, 1);
            if on_record {
                assert!(system.said("put back from the backup"), "{when}");
                // Written before the start, they were seen to last.
                let stays = system.said(&stays_on_record(&microphone()));
                assert_eq!(stays, !again, "{when}: {:?}", system.said);
                assert_alive(&mut system, &when);
            } else {
                assert_given_back(&mut system, &when);
            }
        }
    }

    #[test]
    fn a_test_in_which_all_opened_is_followed_by_no_look() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        driver_fails(&mut system, false);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        // The check before it.
        assert_eq!(system.recordings, 1);
        system.fresh();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::AlreadyThere);
        assert_eq!(system.recordings, 1);
    }

    #[test]
    fn a_second_look_after_the_same_start_does_not_show_that_the_values_last() {
        // The older one is put back, the values are gone after the start and
        // written, and then the voice chat's recording does not open.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
        with_an_older_one(&mut system, &scratch.file());
        system.formats.as_mut().unwrap().refused_in.clear();
        let gone = Verdict::Unclear("unspecified".to_owned());
        let chats = &[StreamMode::Communications];
        system.shut = vec![(Slot::Endpoint, chats, gone)];
        let asked = Request {
            slot: Some(Slot::Mode),
            ..plain()
        };
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert_eq!(outcome, Outcome::WentBack);
        assert_alive(&mut system, "put back");
        let kept = text::stays_in_the_backup(&microphone().name, &Kept::DroppedLate);
        assert!(system.said(&kept), "{:?}", system.said);
    }

    #[test]
    fn a_slot_that_is_not_kept_is_not_looked_at_before_the_next_one() {
        // Each look takes a while, and there is one at the end.
        let shut = |system: &mut FakeSystem| {
            for slot in Slot::ALL {
                let chats = &[StreamMode::Communications];
                system.shut.push((slot, chats, no_library()));
            }
        };
        let scratch = Scratch::new();
        let mut first = system(&faults()[0], Windows::AsSeen);
        first.formats = None;
        shut(&mut first);
        install(&mut first, &scratch.file(), &request(&microphone()));
        assert!(first.tests > 1);
        assert_eq!(first.recordings, 1 + 2);

        // Nor where the test of what is there leads to a new installation:
        // ended at its first change, nobody has looked yet.
        let mut there = system(&faults()[0], Windows::AsSeen);
        there.formats = None;
        installed_before(&mut there, &scratch.file());
        shut(&mut there);
        assert!(ended(&mut there, 1, |there| {
            install(there, &scratch.file(), &plain());
        }));
        assert_eq!((there.tests, there.recordings), (1, 1));

        // Nor after the next one, if all opened there.
        let scratch = Scratch::new();
        let mut second = system(&faults()[0], Windows::AsSeen);
        second.formats = None;
        second.working = Slot::ALL.map(|slot| (slot, EVERY_STREAM.to_vec())).into();
        shut(&mut second);
        second.shut.retain(|(slot, ..)| *slot == Slot::Endpoint);
        assert!(installed(
            &mut second,
            &scratch.file(),
            &request(&microphone())
        ));
        assert_eq!((second.tests, second.recordings), (2, 1));
    }

    #[test]
    fn a_test_whose_installation_does_not_begin_does_not_cost_the_microphone_its_values() {
        // The services do not stop: both go on, or one of them went down and
        // comes back, and Windows may drop the values at that start too.
        let ways = [(false, false), (true, false), (true, true)];
        for on_record in [true, false] {
            for (halfway, misfit) in ways {
                // Without a record nobody has values from before the start.
                if !on_record && misfit {
                    continue;
                }
                let when = format!("{on_record}, {halfway}, {misfit}");
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], Windows::AsSeen);
                installed_before(&mut system, &scratch.file());
                if !on_record {
                    without_a_record(&scratch.file());
                }
                next_failure_costs(&mut system);
                if misfit {
                    system.make_formats_misfit(&microphone().id);
                }
                system.failing = vec!["stop audio"];
                system.stops_halfway = halfway;
                let outcome = install(&mut system, &scratch.file(), &plain());
                assert_eq!(outcome, Outcome::Failed, "{when}");
                assert_eq!(system.tests, 1);
                assert!(system.said("Nothing else was changed."), "{when}");
                assert!(!system.said("Nothing was changed."), "{when}");
                assert!(system.has_formats(&microphone().id), "{when}");
                assert_eq!(
                    system.said(&text::fragile(&microphone().name)),
                    !on_record,
                    "{when}"
                );
                assert!(!system.said(&shut(&microphone(), "")), "{when}");
                assert!(!system.said("Not looked at"), "{when}");
                // Nobody has seen yet that they last.
                let stays = system.said(&stays_on_record(&microphone()));
                assert_eq!(stays, on_record, "{when}: {:?}", system.said);
                let journal = Journal::load(&scratch.file()).unwrap().unwrap();
                assert!(journal.backup.slot.is_some(), "{when}");
                // For later runs, if there is something they may need.
                assert_eq!(journal.has_failed(&microphone().id), on_record);
            }
        }
    }

    #[test]
    fn a_microphone_a_test_left_dead_is_named_if_there_is_no_sound_to_look_at_it() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        installed_before(&mut system, &scratch.file());
        next_failure_costs(&mut system);
        system.failing = vec!["stop audio", "start audio"];
        system.stops_halfway = true;
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::SoundNotStarted);
        let named = text::not_looked_at(&microphone().name, text::NO_SOUND, true);
        assert!(system.said(&named), "{:?}", system.said);
        assert!(system.has_formats(&microphone().id));
    }

    #[test]
    fn a_microphone_a_test_left_dead_is_named_if_the_backup_takes_no_note() {
        // Nor may its values be written then: they are in the backup, and the
        // next run brings them back.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        installed_before(&mut system, &scratch.file());
        next_failure_costs(&mut system);
        let in_the_way = journal::files(&scratch.file())[2].clone();
        std::fs::create_dir(&in_the_way).unwrap();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::Failed);
        assert_eq!(system.tests, 1);
        assert!(system.said("The backup cannot be updated"));
        for named in [
            shut(&microphone(), "%1 is not a valid"),
            stays_on_record(&microphone()),
        ] {
            let said = last(&system, &named);
            let refusal = last(&system, "Nothing was changed.");
            assert!(said > refusal, "{:?}", system.said);
        }
        std::fs::remove_dir(&in_the_way).unwrap();
        system.formats.as_mut().unwrap().windows = Windows::AsSeen;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert_alive(&mut system, "afterwards");
    }

    #[test]
    fn the_test_of_an_older_effect_that_is_put_back_does_not_cost_the_values_either() {
        // The voice chat's recording fails every time, and each time that
        // costs them; the look before that test does not help then.
        for on_record in [true, false] {
            let when = format!("{on_record}");
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            if !on_record {
                without_a_record(&scratch.file());
            }
            next_failure_costs(&mut system);
            let formats = system.formats.as_mut().unwrap();
            formats.windows = Windows::DropsThemWithEveryVoiceChat;
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::WentBack, "{when}: {:?}", system.said);
            assert!(system.has_formats(&microphone().id), "{when}");
            assert!(!system.said(&shut(&microphone(), "")), "{when}");
        }
    }

    #[test]
    fn a_microphone_that_stays_shut_does_not_lose_the_reason_to_keep_its_values() {
        // Shut at the look after an interruption, and at the check after it.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        broken_off(&mut system, &scratch.file());
        system.shut_whatever = vec![microphone().id];
        system.failing = vec!["stop audio"];
        install(&mut system, &scratch.file(), &plain());
        assert!(system.said(&kept(&microphone())), "{:?}", system.said);
    }

    #[test]
    fn values_written_late_are_tried_again_also_if_the_last_recording_fails() {
        // Dropped at the start; then in use, for one recording.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
        with_an_older_one(&mut system, &scratch.file());
        system.make_formats_misfit(&microphone().id);
        system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
        system.fault_ends_after = Some(1);
        let outcome = uninstall(&mut system, &scratch.file());
        assert_eq!(outcome, Outcome::FINISHED, "{:?}", system.said);
        let starts = system.steps.iter().filter(|step| *step == "start audio");
        assert_eq!(starts.count(), 2);
        assert!(!scratch.file().exists());
        assert_untouched(&mut system, "late");
    }

    #[test]
    fn a_test_without_a_verdict_does_not_cost_an_installation_that_is_there_its_microphone() {
        // The values go before the ordinary recording of the test, which then
        // fails for want of them; so the setup ends with that.
        let scratch = Scratch::new();
        let mut system = system(&faults()[1], Windows::AsSeen);
        installed_before(&mut system, &scratch.file());
        system.unheard_from_test = Some((1, Verdict::Unclear("unspecified".to_owned())));
        next_failure_costs(&mut system);
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        assert!(system.has_formats(&microphone().id), "{:?}", system.said);
    }

    #[test]
    fn a_refused_test_does_not_cost_the_values_of_a_microphone_without_a_record() {
        // Every slot is refused for the voice chat's recording.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        without_a_record(&scratch.file());
        next_failure_costs(&mut system);
        let asked = Request {
            slot: Some(Slot::Endpoint),
            ..plain()
        };
        install(&mut system, &scratch.file(), &asked);
        assert!(system.said(text::came_to(Outcome::WentBack)));
        assert_given_back(&mut system, "refused");
    }

    #[test]
    fn what_was_seen_is_said_before_the_backup_forgets_the_microphone() {
        // Wherever a removal is ended: either the next one still knows of it,
        // or this one has said it.
        let mut gone = 0;
        for at in 1.. {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            system.shut_whatever = vec![microphone().id];
            if !ended(&mut system, at, |system| {
                uninstall(system, &scratch.file());
            }) {
                break;
            }
            let said = system.said(&shut(&microphone(), "shut"));
            let known = scratch.file().exists();
            assert!(said || known, "{at}: {:?}", system.said);
            // The last change before the file goes is that the registry is
            // written to the disk.
            gone += u32::from(said);
        }
        assert!(gone > 0);
    }

    #[test]
    fn what_is_written_without_sound_is_not_said_to_have_been_dropped_after_the_start() {
        // A value of the effect cannot be put back, so the formats are only
        // written once the services should run, which they do not.
        let (outcome, system, _) = removed_after(|system| {
            system.registry.refuse = vec!["FxProperties".to_owned()];
            system.failing = vec!["start audio"];
            system.stops_halfway = true;
        });
        assert_eq!(outcome, Outcome::SoundNotStarted);
        assert!(system.has_formats(&microphone().id));
        assert!(
            !system.said(&because(Kept::DroppedLate)),
            "{:?}",
            system.said
        );
        assert!(system.said(&because(Kept::NotRestarted)));
    }

    #[test]
    fn a_microphone_keeps_the_name_it_had_when_it_was_chosen() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        system.working.clear();
        system.formats.as_mut().unwrap().driver_fails = false;
        // From the test on nobody can ask Windows any more.
        system.failing_after_test = vec!["list microphones"];
        system.recordings_that_open = 1;
        system.microphone_fault = Some(StreamFault::Unavailable("in use".to_owned()));
        install(&mut system, &scratch.file(), &request(&microphone()));
        assert!(system.said(&shut(&microphone(), "in use")));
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

    /// Switches "audio enhancements" on or off, on a microphone that has any.
    fn switch_effects(system: &mut FakeSystem, microphone: &Endpoint, on: bool) {
        let key = names::fx_key(microphone.guid());
        if !system.registry.key_exists(&key).unwrap() {
            return;
        }
        if on {
            let registry = &mut system.registry;
            registry.delete_value(&key, names::DISABLE_EFFECTS).unwrap();
        } else {
            let off = Value::dword(1);
            let registry = &mut system.registry;
            registry.set(&key, names::DISABLE_EFFECTS, &off).unwrap();
        }
    }

    /// The machine of these tests with a microphone whose driver has no effects.
    fn without_a_driver_effect(system: &mut FakeSystem) {
        let key = names::fx_key(GUID);
        system.registry.delete_key(&key).unwrap();
        system.drop_formats(&microphone().id);
        assert!(system.opens(&microphone().id));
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
            match dice.below(12) {
                0..=2 => system.drop_formats(&microphone.id),
                3 => system.make_formats_misfit(&microphone.id),
                // As an earlier setup leaves it.
                4 => {
                    let key = names::properties_key(microphone.guid());
                    system.registry.delete_value(&key, VOICE_CHATS).unwrap();
                }
                _ => {}
            }
            // By the user, or by Windows after ten failures.
            if dice.once_in(4) {
                switch_effects(system, &microphone, dice.once_in(3));
            }
            if dice.once_in(5)
                && let Ok(Some(mut journal)) = Journal::load(backup)
            {
                journal.forget_formats_of(&microphone.id);
                journal.save().unwrap();
            }
        }
        let formats = system.formats.as_mut().unwrap();
        formats.windows = dice.one_of(&[
            Windows::AsSeen,
            Windows::MindsEveryEffectBeforeTheMix,
            Windows::DropsThemWithAnyFailure,
            Windows::DropsThemWithEveryVoiceChat,
            Windows::TellsNothing,
        ]);
        formats.driver_fails = !dice.once_in(3);
        formats.fault = Some(dice.one_of(&[0, 1])).map(|at| faults()[at].clone());
        let refused_in = [&[Slot::Mode][..], &[Slot::Mode, Slot::Stream, Slot::PreMix]];
        formats.refused_in = dice.one_of(&refused_in).to_vec();
        let slot = dice.one_of(&[
            Slot::Endpoint,
            Slot::Endpoint,
            Slot::Mode,
            Slot::Stream,
            Slot::PreMix,
        ]);
        system.working = vec![(slot, EVERY_STREAM.to_vec())];
        if dice.once_in(4) {
            system.audio_running = false;
        }
        system.carries = dice.one_of(&[OLDER, BUILD]);
        system.broken = dice.one_of(&[&[][..], &[BUILD], &[OLDER, BUILD]]).to_vec();
        if dice.once_in(8) {
            // By somebody else, whatever the audio services hold.
            system.libraries.clear();
            system.held = None;
        }
        // Windows gives the effects up by itself, during a test or a recording.
        let off = |test| (test, names::DISABLE_EFFECTS, Value::dword(1));
        let test = dice.once_in(8).then(|| 1 + dice.below(3) as usize);
        system.windows_writes = test.map(off).into_iter().collect();
        system.gives_up_after = dice.once_in(8).then(|| 1 + dice.below(5) as usize);
        let steps = [
            "start audio",
            "stop audio",
            "list keys",
            "install library",
            "self-test",
            "registry read",
            "read values",
            "read a value",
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
        // In use for a while.
        system.microphone_fault = dice.once_in(6).then(|| faults()[1].clone());
        system.fault_ends_after = Some(1 + dice.below(4) as usize);
        system.away_after = dice.once_in(8).then(|| 1 + dice.below(3) as usize);
        let next = system.changes + 1 + dice.below(60) as usize;
        system.fail_at = dice.once_in(4).then_some(next);
        // Another program starts the audio services.
        let next = system.changes + 1 + dice.below(60) as usize;
        let there_already = dice.once_in(2);
        system.comes_at = dice.once_in(4).then_some((next, there_already));
        // One that was on its way has got there since, or gave up.
        system.starting = false;
        system.never_runs = dice.once_in(4);
        system.fresh();
    }

    /// Whether a microphone works for everything once whatever was in the way is
    /// gone, nobody has the effect on it, and the services start.
    fn would_open(system: &FakeSystem, endpoint: &str, copy: &[Format]) -> bool {
        let mut system = system.clone();
        for microphone in &mut system.endpoints {
            microphone.presence = Presence::Active;
        }
        system.failing.clear();
        system.never_runs = false;
        system.fail_at = None;
        system.shut_whatever.clear();
        system.gives_up_after = None;
        // What does not fit the effects goes with the first start.
        system.audio_running = false;
        system.start_audio().unwrap();
        let key = names::properties_key(journal::guid_of(endpoint));
        for format in copy {
            let value = format.value().unwrap();
            system.registry.set(&key, &format.name, &value).unwrap();
        }
        system.audio_running = false;
        system.start_audio().unwrap();
        system.opens(endpoint)
    }

    /// The first of the rules: a microphone that would work with the values the
    /// backup had `before` works without them if they are no longer in it.
    fn assert_no_copy_is_thrown_away(
        system: &FakeSystem,
        before: Option<&Journal>,
        backup: &Path,
        when: &str,
    ) {
        let now = Journal::load(backup).unwrap();
        let Some(before) = before else { return };
        for endpoint in before.microphones_with_formats() {
            let kept = now
                .as_ref()
                .is_some_and(|now| !now.formats_of(&endpoint).is_empty());
            let copy = before.formats_of(&endpoint);
            // Recorded when they did not fit any more what was there before
            // Deinklang ([`FakeSystem::make_formats_misfit`]). Windows drops
            // those by itself at the next start, and if they do not show it,
            // nothing tells the setup. The README says so.
            let unfit = |format: &Format| format.value().unwrap().data.ends_with(&[0xFF]);
            if copy.iter().any(unfit) {
                continue;
            }
            let lost = !would_open(system, &endpoint, &[]) && would_open(system, &endpoint, &copy);
            assert!(
                kept || !lost,
                "the only copy is gone: {endpoint}, {when}: {:#?}",
                system.said
            );
        }
    }

    /// Holds what a run said against what the machine saw it do, which was
    /// like `before`. `copy` is the backup as it was then. What is said last
    /// counts.
    fn assert_all_is_said(
        system: &FakeSystem,
        before: &FakeSystem,
        backup: &Path,
        copy: Option<&Journal>,
        when: &str,
    ) {
        let named = copy.iter().flat_map(|it| it.backup.microphones());
        let known: Vec<_> = named.map(|(endpoint, _)| endpoint.to_owned()).collect();
        let last = |part: &str| system.said.iter().rposition(|it| it.contains(part));
        let journal = Journal::load(backup).unwrap();
        let on_record = journal.map_or(Vec::new(), |it| it.microphones_with_formats());
        let mut all_open = true;
        for microphone in [microphone(), other()] {
            let name = &microphone.name;
            let one = system.history.get(&microphone.id).cloned();
            let one = one.unwrap_or_default();
            let when = format!("{name}, {one:?}, {when}: {:#?}", system.said);
            // Or that it opens for now.
            let opened = last(&text::fragile(name));
            let shut = last(&shut(&microphone, "")).filter(|at| Some(*at) > opened);
            let unlooked = last(&format!("Not looked at in the end: {name}. "));
            let unlooked = unlooked.filter(|at| Some(*at) > opened);
            // A refusal says itself what the check before the first change
            // found.
            let refused = system.said(&format!("{name} cannot be ")) && !one.changed;
            match one.opened {
                // It may have gone away since, and that is said.
                Some(true) => assert!(shut.is_none(), "it opens: {when}"),
                Some(false) => assert!(shut.is_some() || refused, "shut and not said: {when}"),
                None if one.changed => {
                    assert!(unlooked.is_some(), "nobody looked, not said: {when}");
                }
                None => {}
            }
            assert!(
                shut.is_none() || one.last == Some(false),
                "it was not shut when it was last tried: {when}"
            );
            assert!(
                opened.is_none() || shut.or(unlooked).is_some() || one.last == Some(true),
                "it was not seen to open: {when}"
            );
            let stays = last(&stays_on_record(&microphone));
            // The one way out after which nobody looks, as README says: one of
            // the two services stopped, and the installation did not begin.
            let begun = |stage: &Stage| matches!(stage, Stage::Trying { .. } | Stage::PuttingBack);
            let unread = system.stops_halfway
                && system.said("Stopping the audio services failed")
                && !system.stages.iter().any(begun);
            if one.written.is_some() {
                let count = |it: &FakeSystem| read(&it.registry, &microphone.id).unwrap().len();
                let without = system.said(&format!("While this setup tried {name}, Windows lost"));
                let failed = system.said(&format!(
                    "Could not put back Windows' notes on the audio formats of {name}: "
                ));
                // With some of them left, or after a recording that opened, it
                // was in order as far as anybody knows, and that nobody looked
                // is said.
                let in_order = count(before) > 1 || one.last == Some(true);
                // Or it was shut before, which is said as well.
                let known = shut.is_some() || on_record.contains(&microphone.id);
                let quiet = unlooked.is_some() && (in_order || known);
                // Or they are there although the services started since, or it was
                // said that they were written, and the backup has them still.
                let given = last(&format!(
                    "notes on the audio formats of {name}. Without them"
                ));
                // More than the backup had Windows makes itself.
                let copy = copy.map_or(Vec::new(), |it| it.formats_of(&microphone.id));
                let whole = missing(system, &microphone.id, &copy).is_ok_and(|it| it.is_empty());
                let as_many = count(system) >= count(before).max(2);
                let lasted = one.written == Some(true) && (as_many || whole && !copy.is_empty());
                let good = lasted || given.is_some() && on_record.contains(&microphone.id);
                // What Windows drops at a start with the effects it had before
                // was no good before the setup came either, and it opens.
                let stale = !one.changed && one.last == Some(true);
                let stale = stale && !on_record.contains(&microphone.id);
                // Written while services ran that did not stop: without a copy
                // there is nothing to keep, and it is said that nobody knows.
                let unknown = !on_record.contains(&microphone.id)
                    && system.said("Stopping the audio services failed")
                    && system.said(&format!("as they were is not known ({name})"));
                let said = stays.is_some() || without || failed || quiet || good;
                let said = said || stale || unknown;
                assert!(said, "not seen to last, and not said: {when}");
                // Only one change fails in a run, so while the effects are as
                // they were, one value is lost at most. If a start costs more,
                // it is because they did not fit before, and without a
                // recording since it is said that nobody looked.
                let there = count(system) + 1 >= count(before);
                let said = stays.is_some() || without || one.changed || there || unlooked.is_some();
                let said = said || unread && shut.is_some();
                assert!(said, "more is lost than what failed: {when}");
            }
            let there = on_record.contains(&microphone.id);
            assert!(stays.is_none() || there, "not in the backup: {when}");
            if (one.changed || one.opened.is_some()) && !unread {
                let named = shut.or(unlooked).or(stays).is_some() || refused;
                let dead = system.clone().is_dead(&microphone.id);
                assert!(named || !dead, "left dead, and not said: {when}");
            }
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

    /// Holds what a run did with the switch of the effects, and said of it,
    /// against the machine. `copy` is the backup as it was before.
    fn assert_the_switch_is_left_alone(
        system: &FakeSystem,
        before: &FakeSystem,
        copy: Option<&Journal>,
        when: &str,
    ) {
        let mut undisturbed = before.failing.is_empty() && before.fail_at.is_none();
        undisturbed &= before.failing_after_test.is_empty();
        // A service that hangs while it starts cannot be stopped either.
        undisturbed &= before.comes_at.is_none() || !before.never_runs;
        for microphone in [microphone(), other()] {
            let when = format!("{}, {when}: {:#?}", microphone.name, system.said);
            let state = |of: &FakeSystem| FxState::read(&of.registry, microphone.guid()).unwrap();
            let (was, is) = (state(before), state(system));
            let on = !is.effects_disabled();
            // An installation that stays needs them on, and one that cannot be
            // taken back has them.
            let there = is.names_ours();
            let new = there && (system.said("Installed as") || !undisturbed);
            let refused = system.said("Could not put back");
            assert!(
                !was.effects_disabled() || !on || new || refused,
                "on: {when}"
            );
            // What Windows switches off while the slots are tried is on again,
            // but not what it does in the look after that.
            let changed = copy.is_some_and(|it| {
                let then = it.backup.taken_back(microphone.guid(), &was);
                then.effects_disabled()
            });
            let gave_up = before.gives_up_after.is_some();
            let lost = !was.effects_disabled() && !on && undisturbed && !gave_up;
            assert!(!lost || there || changed, "off: {when}");
            let said = system.said(&left_off(&microphone));
            assert!(!said || !on, "said to be off, and is not: {when}");
            let as_before = system.said("is as it was before.") && !on;
            assert!(!as_before || was.effects_disabled(), "it is not: {when}");
            let touched = system.history.get(&microphone.id);
            let touched = touched.is_some_and(|it| it.changed);
            let unreadable = |step: &&str| ["registry read", "read values"].contains(step);
            let mut failing = before.failing.iter().chain(&before.failing_after_test);
            let silent = touched && !on && !said && !failing.any(unreadable);
            assert!(!silent, "off, and not said: {when}");
        }
    }

    #[test]
    fn a_microphone_in_order_hears_nothing_of_its_formats() {
        // With an effect of the driver or without any, in every slot, plugged
        // in or not when the effect goes, tested or not: Windows drops the
        // values at a start and has them again with the next recording.
        for windows in AGAIN {
            for (bare, verify) in [(false, true), (true, true), (false, false), (true, false)] {
                for slot in Slot::ALL {
                    for steps in [&[][..], &[false], &[true], &[false, true]] {
                        for end in [End::Plain, End::Unplugged, End::WithoutARecord] {
                            in_order(windows, (bare, verify), slot, steps, end);
                        }
                    }
                }
            }
        }
    }

    /// A microphone in order whose driver has an effect, with Deinklang's in the
    /// stream slot, in the way of nothing.
    fn in_the_stream_slot(system: &mut FakeSystem, backup: &Path) {
        driver_fails(system, false);
        system.working = vec![(Slot::Stream, EVERY_STREAM.to_vec())];
        let first = microphone();
        let asked = Request {
            slot: Some(Slot::Stream),
            ..request(&first)
        };
        assert_eq!(install(system, backup, &asked), Outcome::FINISHED);
        system.fresh();
    }

    #[test]
    fn values_made_for_other_effects_are_no_reason_to_forget_those_on_record() {
        // All of them are there when the effect goes, or one is missing, and
        // nobody can see that the driver's effect fails by now. Whatever ends
        // the removal, the next one knows of it.
        let key = names::properties_key(GUID);
        for (fault, missing) in faults().into_iter().zip([false, true]) {
            for at in 1.. {
                let scratch = Scratch::new();
                let mut system = system(&fault, Windows::AsSeen);
                in_the_stream_slot(&mut system, &scratch.file());
                driver_fails(&mut system, true);
                if missing {
                    system.registry.delete_value(&key, VOICE_CHATS).unwrap();
                }
                system.endpoints[0].presence = Presence::Unplugged;
                let was_ended = ended(&mut system, at, |system| {
                    let outcome = uninstall(system, &scratch.file());
                    assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
                });
                system.end_at = None;
                let when = format!("{missing}, ended before change {at}");
                for _ in 0..2 {
                    system.fresh();
                    let outcome = uninstall(&mut system, &scratch.file());
                    assert_eq!(outcome, Outcome::Failed, "{when}: {:#?}", system.said);
                    assert!(system.said(&kept(&microphone())), "{when}");
                    assert!(!system.said("Windows had lost"), "{when}");
                }
                // Plugged in again, it is as good as lost.
                system.endpoints[0].presence = Presence::Active;
                system.audio_running = false;
                system.start_audio().unwrap();
                assert!(!system.opens(&microphone().id), "{when}");
                let outcome = uninstall(&mut system, &scratch.file());
                assert_eq!(outcome, Outcome::FINISHED, "{when}: {:#?}", system.said);
                assert_untouched(&mut system, &when);
                assert!(!scratch.file().exists());
                if !was_ended {
                    assert!(at > 10, "{at}");
                    break;
                }
            }
        }
    }

    #[test]
    fn that_the_values_are_those_on_record_byte_for_byte_proves_nothing() {
        // As it was in the trials: what they were made for, they do not show.
        for (slot, stays) in [(Slot::Stream, true), (Slot::Endpoint, false)] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            in_the_stream_slot(&mut system, &scratch.file());
            if slot == Slot::Endpoint {
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
                with_an_older_one_in(&mut system, slot, &scratch.file());
            }
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            let key = names::properties_key(GUID);
            for format in journal.formats_of(&microphone().id) {
                let value = format.value().unwrap();
                system.registry.set(&key, &format.name, &value).unwrap();
            }
            system.endpoints[0].presence = Presence::Unplugged;
            system.fresh();
            uninstall(&mut system, &scratch.file());
            assert_eq!(scratch.file().exists(), stays, "{slot:?}");
            assert_eq!(system.said(&kept(&microphone())), stays);
        }
    }

    #[test]
    fn a_microphone_in_use_that_got_values_back_waits_for_somebody_to_see_it() {
        // Some were missing in the endpoint slot, where nothing else speaks for
        // keeping the backup.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        driver_fails(&mut system, false);
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        next_failure_costs(&mut system);
        system.in_use = true;
        let mut seen = Seen::default();
        look(&mut system, &mut journal, &mut seen, &microphone().id);
        assert!(journal.is_in_doubt(&microphone().id));
        assert!(!journal.has_failed(&microphone().id));
        assert!(!system.said("Windows had lost"), "{:?}", system.said);
    }

    #[test]
    fn a_test_that_cost_values_did_harm_whatever_it_ran_into() {
        // The reason Windows gives names no effect, and the values went.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        installed_before(&mut system, &scratch.file());
        driver_fails(&mut system, false);
        system.costs_at_test = Some(1);
        let unavailable = Verdict::Unavailable("gone for a moment".to_owned());
        system.unheard_from_test = Some((1, unavailable));
        // Nothing else has them then.
        without_a_record(&scratch.file());
        let before = read(&system, &microphone().id).unwrap();
        install(&mut system, &scratch.file(), &plain());
        assert!(system.said("While this setup tried"), "{:#?}", system.said);
        assert_eq!(read(&system, &microphone().id).unwrap().len(), before.len());
    }

    #[test]
    fn a_value_that_is_not_the_one_on_record_is_no_copy_of_it() {
        // In the endpoint slot, where Deinklang's changes nothing for Windows.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        system.make_formats_misfit(&microphone().id);
        system.endpoints[0].presence = Presence::Unplugged;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        assert!(system.said(&kept(&microphone())));
    }

    #[test]
    fn a_microphone_another_program_uses_alone_is_not_said_to_have_lost_anything() {
        // It is in order, and Windows has dropped the values because the stream
        // effect went, as always. Nobody can tell before it is free.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        in_the_stream_slot(&mut system, &scratch.file());
        system.in_use = true;
        let outcome = uninstall(&mut system, &scratch.file());
        assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
        for alarm in ["Windows had lost", "Windows lost", "had failed"] {
            assert!(!system.said(alarm), "{alarm}: {:#?}", system.said);
        }
        assert!(system.said(&shut(&microphone(), "another program")));
        assert!(system.said(&kept(&microphone())), "{:#?}", system.said);
        // What was written while the services ran has outlived another start.
        let starts = system.steps.iter().filter(|step| *step == "start audio");
        assert_eq!(starts.count(), 2);
        system.in_use = false;
        system.fresh();
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert!(!system.said("notes on"), "{:#?}", system.said);
        assert_alive(&mut system, "free again");
    }

    /// The fault of the trials without a record: an earlier setup put the
    /// effect into this slot, in the place of the driver's, and the driver's
    /// has begun to fail since. All values are there.
    fn in_the_place_of_the_driver(system: &mut FakeSystem, slot: Slot, backup: &Path) {
        system.carries = OLDER;
        driver_fails(system, false);
        system.working = vec![(slot, EVERY_STREAM.to_vec())];
        let first = microphone();
        let asked = Request {
            slot: Some(slot),
            ..request(&first)
        };
        assert_eq!(install(system, backup, &asked), Outcome::FINISHED);
        without_a_record(backup);
        // From before the installation, when the driver's effect was in order.
        let guid = journal::guid_of(&first.id);
        system.registry = with_formats(system.registry.clone(), guid);
        let key = names::properties_key(guid);
        let (name, value) = &kept_values()[4];
        assert_eq!(*name, VOICE_CHATS);
        system.registry.set(&key, name, value).unwrap();
        driver_fails(system, true);
        system.carries = BUILD;
        system.broken = vec![BUILD];
        system.fresh();
    }

    #[test]
    fn what_was_there_with_the_effect_in_the_place_of_the_driver_s_comes_back_with_that_one() {
        // The new build is refused in the stream slot, which costs the values,
        // and the older one cannot come back.
        for slot in [Slot::Mode, Slot::PreMix] {
            for fault in faults() {
                let scratch = Scratch::new();
                let mut system = system(&fault, Windows::AsSeen);
                in_the_place_of_the_driver(&mut system, slot, &scratch.file());
                system.libraries.clear();
                let asked = Request {
                    slot: Some(Slot::Stream),
                    replace: true,
                    ..plain()
                };
                install(&mut system, &scratch.file(), &asked);
                assert!(system.said(text::NO_WAY_BACK), "{:#?}", system.said);
                assert!(system.attached(&microphone().id).is_empty());
                assert_untouched(&mut system, &format!("{slot:?}, {fault:?}"));
            }
        }
    }

    #[test]
    fn an_installation_ended_in_the_place_of_the_driver_s_effect_costs_the_next_nothing() {
        for slot in [Slot::Mode, Slot::PreMix] {
            let mut in_between = 0;
            for at in 1.. {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], Windows::AsSeen);
                in_the_place_of_the_driver(&mut system, slot, &scratch.file());
                let was_ended = ended(&mut system, at, |system| {
                    install(system, &scratch.file(), &plain());
                });
                system.end_at = None;
                if !was_ended {
                    break;
                }
                system.audio_running = false;
                system.start_audio().unwrap();
                // Whatever the first one left of them: the next one costs none.
                let key = names::properties_key(GUID);
                if system.registry.get(&key, VOICE_CHATS).unwrap().is_none() {
                    continue;
                }
                in_between += u32::from(system.attached(&microphone().id) == [slot]);
                system.fresh();
                install(&mut system, &scratch.file(), &plain());
                let when = format!("{slot:?}, ended before change {at}");
                let there = system.registry.get(&key, VOICE_CHATS).unwrap();
                assert!(there.is_some(), "{when}: {:#?}", system.said);
                assert!(system.opens(&microphone().id), "{when}");
            }
            assert!(in_between > 0, "{slot:?}");
        }
    }

    #[test]
    fn an_older_effect_that_comes_back_gets_all_that_was_there_with_it() {
        // In the place of the driver's nothing fails with it, so nobody would
        // miss the value for voice chats before the older one goes. In the
        // stream slot the driver's effect fails, and without the values the
        // recordings would, too.
        for slot in [Slot::Mode, Slot::PreMix, Slot::Stream] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            in_the_place_of_the_driver(&mut system, slot, &scratch.file());
            if slot == Slot::Stream {
                // As Windows makes the others for that slot.
                let key = names::properties_key(GUID);
                let (other, mut value) = (kept_values()[0].0, kept_values()[4].1.clone());
                let made = system.registry.get(&key, other).unwrap().unwrap();
                *value.data.last_mut().unwrap() = *made.data.last().unwrap();
                system.registry.set(&key, VOICE_CHATS, &value).unwrap();
            }
            let before = read(&system, &microphone().id).unwrap();
            let asked = Request {
                slot: Some(if slot == Slot::Stream {
                    Slot::Endpoint
                } else {
                    Slot::Stream
                }),
                ..plain()
            };
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert_eq!(outcome, Outcome::WentBack, "{slot:?}: {:#?}", system.said);
            assert_eq!(system.attached(&microphone().id), [slot]);
            // Every ordinary recording opened: the check before all else, and
            // two in each look at the older one, of which there is another if
            // that of a voice chat does not open. Without the values before the
            // start the first of those would not have.
            let looks = if slot == Slot::Stream { 2 } else { 1 };
            let opened = 1 + 2 * looks;
            assert_eq!(system.recordings, opened, "{slot:?}: {:#?}", system.said);
            let now = read(&system, &microphone().id).unwrap();
            for value in &before {
                assert!(
                    now.contains(value),
                    "{slot:?}: {value:?}, {:#?}",
                    system.said
                );
            }
        }
    }

    #[test]
    fn a_microphone_whose_effects_were_switched_off_gets_through_all_of_it() {
        // The installation switches them on, and with them the driver's effect
        // that fails; the removal switches them off again.
        for fault in faults() {
            let scratch = Scratch::new();
            let driver = [
                (&*names::fx(pid::MODE), Value::string("{driver mfx}")),
                (names::DISABLE_EFFECTS, Value::dword(1)),
            ];
            let one = bare_machine().with(&names::fx_key(GUID), &driver);
            let mut system = system(&fault, Windows::AsSeen);
            system.registry = with_formats(with_formats(one, GUID), other().guid());
            let original = system.registry.contents();
            assert!(system.opens(&microphone().id));
            system.working = vec![(Slot::Mode, EVERY_STREAM.to_vec())];
            let first = microphone();
            install(&mut system, &scratch.file(), &request(&first));
            system.fresh();
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(outcome, Outcome::FINISHED, "{:#?}", system.said);
            assert!(system.opens(&microphone().id), "{fault:?}");
            assert_eq!(system.registry.contents(), original, "{fault:?}");
        }
    }

    #[test]
    fn a_note_that_went_twice_is_counted_once() {
        // Before the services start, and after the recording of a voice chat.
        let (_, system, _) = removed_after(|system| {
            system.formats.as_mut().unwrap().windows = Windows::DropsThemWithEveryVoiceChat;
        });
        let there = kept_values().len() - 1;
        let said = text::formats_put_back(&microphone().name, there);
        let lost: Vec<_> = system
            .said
            .iter()
            .filter(|line| line.contains("Windows had lost"))
            .collect();
        assert_eq!(lost, [&said, &said]);
    }

    #[test]
    fn where_values_were_put_back_nobody_says_that_nothing_was() {
        // What went on before did not finish, and this one does not get
        // further than its checks.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.supersede(None).unwrap();
        lose(&mut system, &microphone());
        system.library_missing = true;
        install(&mut system, &scratch.file(), &plain());
        assert!(system.said("They are put back from the backup"));
        let refused = text::still_unfinished(true, true);
        assert!(refused.contains("nothing else put back"));
        let last = system.said.iter().any(|line| line.ends_with(&refused));
        assert!(last, "{:#?}", system.said);
    }

    #[test]
    fn a_file_that_is_left_is_said_to_be_also_if_the_backup_stays() {
        let (outcome, system, _) = removed_after(|system| {
            system.endpoints[0].presence = Presence::Unplugged;
            system.failing = vec!["remove libraries"];
        });
        assert_eq!(outcome, Outcome::Failed);
        assert!(system.said(KEPT) && system.said(text::FILE_LEFT_OVER));
    }

    /// The sound is started anew, and somebody records.
    fn starts_anew(system: &mut FakeSystem) {
        system.audio_running = false;
        system.start_audio().unwrap();
        system.opens(&microphone().id);
        system.fresh();
    }

    fn effects_are_off(system: &FakeSystem) -> bool {
        FxState::read(&system.registry, GUID)
            .unwrap()
            .effects_disabled()
    }

    fn left_off(microphone: &Endpoint) -> String {
        text::enhancements_off(&microphone.name)
    }

    /// Holds that the effects of the first microphone are switched off, and that
    /// this is said once.
    fn assert_left_off(system: &mut FakeSystem, when: &str) {
        assert!(effects_are_off(system), "{when}: {:#?}", system.said);
        let line = left_off(&microphone());
        let said = system.said.iter().filter(|it| **it == line).count();
        assert_eq!(said, 1, "{when}: {:#?}", system.said);
        assert!(system.opens(&microphone().id), "{when}: {:#?}", system.said);
        // And after the next start.
        starts_anew(system);
        assert_alive(system, when);
    }

    const SLOTS: [Slot; 4] = [Slot::Endpoint, Slot::Stream, Slot::Mode, Slot::PreMix];

    /// An older build in this slot whose microphone had its effects switched off
    /// since, as the setup advises. `fails` is whether the driver's does.
    fn switched_off_since(slot: Slot, fails: bool, backup: &Path) -> FakeSystem {
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one_in(&mut system, slot, backup);
        driver_fails(&mut system, fails);
        switch_effects(&mut system, &microphone(), false);
        starts_anew(&mut system);
        system
    }

    #[test]
    fn effects_that_were_switched_off_stay_off_whatever_takes_deinklang_s_away() {
        type Act = fn(&mut FakeSystem, &Path) -> Outcome;
        let acts: [(&str, Act); 7] = [
            ("removed", |system, backup| {
                let outcome = uninstall(system, backup);
                let stops = system.steps.iter().filter(|step| *step == "stop audio");
                assert_eq!(stops.count(), 1, "one pause of the sound is enough");
                assert!(!backup.exists());
                outcome
            }),
            ("moved away", |system, backup| {
                // The driver of the other one is in order.
                system.broken.clear();
                let to = other();
                let key = names::fx_key(to.guid());
                system.registry.delete_key(&key).unwrap();
                install(system, backup, &request(&to))
            }),
            ("the older one comes back", |system, backup| {
                let outcome = install(system, backup, &plain());
                assert!(!system.attached(&microphone().id).is_empty());
                outcome
            }),
            ("it cannot", |system, backup| {
                system.libraries.clear();
                let outcome = install(system, backup, &plain());
                assert!(system.said(text::NO_WAY_BACK));
                // They may have been on before the first installation.
                assert!(!system.said("is as it was before"), "{:#?}", system.said);
                outcome
            }),
            ("fails before a slot is tried", |system, backup| {
                system.failing = vec!["prepare block"];
                install(system, backup, &plain())
            }),
            ("fails before the backup is renewed", |system, backup| {
                system.libraries.clear();
                system.failing = vec!["list keys"];
                install(system, backup, &plain())
            }),
            ("fails at the library", |system, backup| {
                system.failing = vec!["install library"];
                install(system, backup, &plain())
            }),
        ];
        for (what, act) in acts {
            for slot in SLOTS {
                for fails in [false, true] {
                    let when = format!("{what}, {slot:?}, {fails}");
                    let scratch = Scratch::new();
                    let mut system = switched_off_since(slot, fails, &scratch.file());
                    let outcome = act(&mut system, &scratch.file());
                    let done = matches!(outcome, Outcome::Done { .. });
                    assert_eq!(done, ["removed", "moved away"].contains(&what), "{when}");
                    assert_left_off(&mut system, &when);
                }
            }
        }
    }

    #[test]
    fn a_removal_that_is_ended_leaves_no_effects_on_that_were_off() {
        for at in 1.. {
            let scratch = Scratch::new();
            let mut system = switched_off_since(Slot::Stream, true, &scratch.file());
            let was_ended = ended(&mut system, at, |system| {
                uninstall(system, &scratch.file());
            });
            assert!(effects_are_off(&system), "{at}");
            if !was_ended {
                assert!(at > 10, "{at}");
                break;
            }
        }
    }

    #[test]
    fn effects_that_were_off_before_an_installation_are_off_again_after_it() {
        // Before the first one, or before the update that followed.
        for slot in SLOTS {
            for update in [false, true] {
                let when = format!("{slot:?}, {update}");
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], Windows::AsSeen);
                driver_fails(&mut system, false);
                if update {
                    with_an_older_one_in(&mut system, slot, &scratch.file());
                    system.broken.clear();
                }
                switch_effects(&mut system, &microphone(), false);
                starts_anew(&mut system);
                system.working = vec![(slot, EVERY_STREAM.to_vec())];
                let outcome = install(&mut system, &scratch.file(), &request(&microphone()));
                assert_eq!(outcome, Outcome::FINISHED, "{when}");
                // An installation needs them.
                assert!(!effects_are_off(&system), "{when}");
                assert!(!system.said(&left_off(&microphone())), "{when}");
                system.fresh();
                // One that is refused goes back to the older one as it was, and
                // that had them.
                system.broken = vec![BUILD + 1];
                system.carries = BUILD + 1;
                install(&mut system, &scratch.file(), &plain());
                assert!(system.said(text::came_to(Outcome::WentBack)), "{when}");
                assert!(!effects_are_off(&system), "{when}");
                system.fresh();
                let outcome = uninstall(&mut system, &scratch.file());
                assert_eq!(outcome, Outcome::FINISHED, "{when}: {:#?}", system.said);
                // It was this removal that switched them off.
                assert!(!system.said("leaves them"), "{when}: {:#?}", system.said);
                assert_left_off(&mut system, &when);
            }
        }
    }

    #[test]
    fn an_older_effect_put_back_after_an_ended_update_does_not_get_the_effects_on() {
        // The update switches them on to try its own.
        for slot in SLOTS {
            for at in 1.. {
                let scratch = Scratch::new();
                let mut system = switched_off_since(slot, true, &scratch.file());
                let was_ended = ended(&mut system, at, |system| {
                    install(system, &scratch.file(), &plain());
                });
                system.end_at = None;
                system.fresh();
                install(&mut system, &scratch.file(), &plain());
                let when = format!("{slot:?}, ended before change {at}");
                assert!(system.said(text::came_to(Outcome::WentBack)), "{when}");
                assert_left_off(&mut system, &when);
                if !was_ended {
                    assert!(at > 10, "{at}");
                    break;
                }
            }
        }
    }

    #[test]
    fn a_copy_made_with_the_effects_on_waits_for_somebody_to_see_the_microphone() {
        // Unplugged, with nothing missing. One that was made with the effects
        // off is not needed while they are.
        for before in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::TellsNothing);
            driver_fails(&mut system, false);
            if before {
                switch_effects(&mut system, &microphone(), false);
                starts_anew(&mut system);
            }
            with_an_older_one(&mut system, &scratch.file());
            if !before {
                switch_effects(&mut system, &microphone(), false);
            }
            system.endpoints[0].presence = Presence::Unplugged;
            uninstall(&mut system, &scratch.file());
            assert!(effects_are_off(&system));
            assert!(system.said(&left_off(&microphone())));
            assert_eq!(scratch.file().exists(), !before, "{:#?}", system.said);
        }
    }

    #[test]
    fn what_opens_while_the_effects_are_off_says_nothing_of_a_copy_made_with_them_on() {
        // An installation on another microphone is refused meanwhile. Nothing is
        // missing after it, and the values do not show what they were made for.
        for slot in SLOTS {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::TellsNothing);
            driver_fails(&mut system, false);
            with_an_older_one_in(&mut system, slot, &scratch.file());
            switch_effects(&mut system, &microphone(), false);
            install(&mut system, &scratch.file(), &request(&other()));
            switch_effects(&mut system, &microphone(), true);
            driver_fails(&mut system, true);
            system.endpoints[0].presence = Presence::Unplugged;
            system.fresh();
            uninstall(&mut system, &scratch.file());
            let copy = Journal::load(&scratch.file()).unwrap();
            let kept = copy.is_some_and(|it| !it.formats_of(&microphone().id).is_empty());
            assert!(kept, "{slot:?}: {:#?}", system.said);
        }
    }

    #[test]
    fn what_opens_before_the_sound_starts_anew_says_nothing_of_a_copy() {
        // Plugged in again after a removal, with the values for the stream slot.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::TellsNothing);
        in_the_stream_slot(&mut system, &scratch.file());
        system.endpoints[0].presence = Presence::Unplugged;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        system.endpoints[0].presence = Presence::Active;
        // An installation that ends before its first change looks at it.
        system.library_missing = true;
        system.fresh();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::PartMissing);
        assert_eq!(system.history[&microphone().id].opened, Some(true));
        assert!(!system.said("backup"), "{:#?}", system.said);
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert!(journal.is_in_doubt(&microphone().id));
        // So the next removal that cannot look keeps the copy, which is needed.
        driver_fails(&mut system, true);
        system.endpoints[0].presence = Presence::Unplugged;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        system.endpoints[0].presence = Presence::Active;
        starts_anew(&mut system);
        assert!(system.is_dead(&microphone().id));
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
        assert!(system.opens(&microphone().id), "{:#?}", system.said);
    }

    #[test]
    fn values_written_late_keep_the_backup_if_the_sound_does_not_stop_again() {
        let mut second_stops = 0;
        for at in 1.. {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            in_the_stream_slot(&mut system, &scratch.file());
            driver_fails(&mut system, true);
            system.fail_at = Some(system.changes + at);
            uninstall(&mut system, &scratch.file());
            let count = |name| system.steps.iter().filter(|step| *step == name).count();
            // The first stop worked, and so did both starts.
            if system.said("Stopping the audio services failed")
                && (count("stop audio"), count("start audio")) == (1, 2)
                && system.steps.iter().position(|it| it == "stop audio")
                    < system.steps.iter().position(|it| it == "start audio")
            {
                second_stops += 1;
                assert!(system.said(&because(Kept::NotRestarted)));
                assert!(scratch.file().exists(), "{:#?}", system.said);
            }
            if system.changes < system.fail_at.unwrap() {
                break;
            }
        }
        assert_eq!(second_stops, 1);
    }

    /// The ways another program can start the audio services at a change: they
    /// run by the next one, or are still on their way.
    const SOMEBODY: [bool; 2] = [true, false];

    /// Has `act` done on a machine with Deinklang's in the stream slot, whose
    /// audio services another program starts before one change after the other.
    /// `fails` is whether the driver's effect does by then.
    fn started_by_another(fails: bool, act: impl Fn(&mut FakeSystem, &Path, &str)) {
        for windows in [AGAIN[0], AGAIN[1], AGAIN[2], Windows::TellsNothing] {
            for there_already in SOMEBODY {
                for at in 1.. {
                    let scratch = Scratch::new();
                    let mut system = system(&faults()[0], windows);
                    in_the_stream_slot(&mut system, &scratch.file());
                    driver_fails(&mut system, fails);
                    let last = system.changes + at;
                    system.comes_at = Some((last, there_already));
                    let when = format!("{windows:?}, {there_already}, before change {at}");
                    act(&mut system, &scratch.file(), &when);
                    if system.changes < last {
                        assert!(at > 5, "{when}");
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn nothing_goes_while_the_audio_services_hold_the_effect_and_the_next_run_finishes() {
        type Prepare = fn(&mut FakeSystem, &Path);
        type Act = fn(&mut FakeSystem, &Path) -> Outcome;
        let older: Prepare = |system, backup| {
            system.carries = OLDER;
            installed_before(system, backup);
            system.carries = BUILD;
        };
        let set_up: Act = |system, backup| install(system, backup, &request(&microphone()));
        let replace: Act = |system, backup| install(system, backup, &plain());
        let moves: Act = |system, backup| install(system, backup, &request(&other()));
        let removes: Act = |system, backup| uninstall(system, backup);
        let with_a_leftover: Prepare = |system, backup| {
            system.carries = OLDER;
            installed_before(system, backup);
            system.carries = BUILD;
            let key = names::fx_key(other().guid());
            let name = names::fx(pid::ENDPOINT);
            let registry = &mut system.registry;
            registry.create_key(&key).unwrap();
            registry.set(&key, &name, &Value::string(OURS)).unwrap();
            starts_anew(system);
        };
        let cases: [(&str, Prepare, Act); 11] = [
            ("first", |_, _| {}, set_up),
            ("replace", older, replace),
            ("move", older, moves),
            ("remove", older, removes),
            (
                "remove, no notes on record",
                |system, backup| {
                    installed_before(system, backup);
                    without_a_record(backup);
                },
                removes,
            ),
            (
                "remove, no backup",
                |system, backup| {
                    installed_before(system, backup);
                    std::fs::remove_file(backup).unwrap();
                },
                removes,
            ),
            (
                "first, over a leftover without a backup",
                |system, backup| {
                    installed_before(system, backup);
                    std::fs::remove_file(backup).unwrap();
                },
                set_up,
            ),
            (
                "first, over one on another microphone",
                |system, backup| {
                    let to = other();
                    install(system, backup, &request(&to));
                    std::fs::remove_file(backup).unwrap();
                    system.fresh();
                },
                set_up,
            ),
            (
                "remove, with a leftover on another microphone",
                with_a_leftover,
                removes,
            ),
            (
                "replace, with a leftover on another microphone",
                with_a_leftover,
                set_up,
            ),
            (
                "remove, over a backup only kept for the formats",
                |system, backup| {
                    installed_before(system, backup);
                    let mut journal = Journal::load(backup).unwrap().unwrap();
                    journal.backup.slot = None;
                    journal.backup.changes.clear();
                    journal.backup.keys.clear();
                    journal.keep_for_formats(&[]);
                },
                removes,
            ),
        ];
        for (case, prepare, act) in cases {
            let mut kept = 0;
            for (runs, no_stop_from) in [true, false]
                .into_iter()
                .flat_map(|runs| (1..=4).map(move |from| (runs, from)))
            {
                // Before no change, and before one after the other.
                'starts: for at in 0.. {
                    for there_already in SOMEBODY {
                        let scratch = Scratch::new();
                        let backup = &scratch.file();
                        let mut system = system(&faults()[0], Windows::AsSeen);
                        driver_fails(&mut system, false);
                        prepare(&mut system, backup);
                        system.broken = if runs { vec![] } else { vec![BUILD] };
                        system.no_stop_from = Some(no_stop_from);
                        let last = system.changes + at;
                        system.comes_at = (at > 0).then_some((last, there_already));
                        let when = format!(
                            "{case}, runs {runs}, no stop from {no_stop_from}, \
                             started before {at}, {there_already}"
                        );
                        // The machine looks itself whether something is gone.
                        let outcome = act(&mut system, backup);
                        let over = system.changes < last;
                        let none = [microphone(), other()]
                            .iter()
                            .all(|it| system.attached(&it.id).is_empty());
                        let when = format!("{when}: {outcome:?}, {:#?}", system.said);
                        if system.held.is_some() && none {
                            kept += 1;
                            assert_eq!(outcome, Outcome::Failed, "{when}");
                            let said = [true, false].map(text::still_held);
                            assert!(said.iter().any(|it| system.said(it)), "{when}");
                            assert!(!system.said("effect is removed"), "{when}");
                            assert!(!system.said("is as it was before"), "{when}");
                            assert!(!system.blocks.is_empty(), "{when}");
                            let state = Installation::of(&Journal::load(backup));
                            assert_eq!(state, Installation::Unfinished, "{when}");
                            finished_by_the_next(&system, backup, &when);
                        } else if outcome == Outcome::FINISHED && case.starts_with("remove") {
                            assert_eq!(system.held, None, "{when}");
                            assert_eq!(system.registered(), None, "{when}");
                            assert!(system.libraries.is_empty(), "{when}");
                        }
                        if over {
                            break 'starts;
                        }
                    }
                }
            }
            assert!(kept > 0, "{case}");
        }
    }

    #[test]
    fn a_leftover_goes_with_an_installation_that_is_taken_back_if_the_sound_stops_later() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        installed_before(&mut system, &scratch.file());
        std::fs::remove_file(scratch.file()).unwrap();
        // Only the first stop fails.
        system.fail_at = Some(system.changes + 1);
        let outcome = install(&mut system, &scratch.file(), &request(&microphone()));
        assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
        assert!(system.said("The installation failed: went wrong"));
        assert_eq!(system.registered(), None);
        assert!(system.libraries.is_empty() && !scratch.file().exists());
        assert!(system.attached(&microphone().id).is_empty());
    }

    /// The computer is started anew, and either run puts in order what was kept:
    /// the removal, and an installation of any build.
    fn finished_by_the_next(system: &FakeSystem, backup: &Path, when: &str) {
        for build in [None, Some(OLDER), Some(BUILD)] {
            let scratch = Scratch::new();
            std::fs::copy(backup, scratch.file()).unwrap();
            let mut system = system.clone();
            system.no_stop_from = None;
            system.comes_at = None;
            system.starting = false;
            system.one_runs = false;
            system.never_runs = false;
            system.broken.clear();
            starts_anew(&mut system);
            assert_eq!(system.held, None, "{when}");
            assert!(system.opens(&microphone().id), "{when}");
            if let Some(build) = build {
                system.carries = build;
                let outcome = install(&mut system, &scratch.file(), &request(&microphone()));
                let said = &system.said;
                assert_eq!(outcome, Outcome::FINISHED, "{build:x}: {said:#?}, {when}");
                let there: Vec<_> = system.libraries.iter().cloned().collect();
                assert_eq!(there, [library_of(build)], "{when}");
                system.fresh();
            }
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(outcome, Outcome::FINISHED, "{:#?}, {when}", system.said);
            assert!(!scratch.file().exists(), "{when}");
            assert_eq!(system.registered(), None, "{when}");
            assert!(
                system.libraries.is_empty() && system.blocks.is_empty(),
                "{when}"
            );
            assert!(system.opens(&microphone().id), "{when}");
        }
    }

    /// That the copy stays, or also the files Windows may still hold, and never
    /// that the effect is removed.
    fn says_what_is_left(system: &FakeSystem) -> bool {
        let held = system.said(&text::still_held(false));
        let files = !system.libraries.is_empty() && system.registered().is_some();
        held == files && held != system.said(KEPT) && !system.said("effect is removed")
    }

    #[test]
    fn a_removal_during_which_somebody_starts_the_sound_loses_no_copy() {
        started_by_another(true, |system, backup, when| {
            let outcome = uninstall(system, backup);
            assert_eq!(outcome, Outcome::FINISHED, "{when}: {:#?}", system.said);
            assert!(!backup.exists(), "{when}");
            starts_anew(system);
            assert!(system.opens(&microphone().id), "{when}");
        });
    }

    #[test]
    fn a_service_that_never_gets_to_run_costs_no_copy() {
        for fails in [true, false] {
            let stops = std::cell::Cell::new(0);
            started_by_another(fails, |system, backup, when| {
                system.never_runs = true;
                let outcome = uninstall(system, backup);
                system.never_runs = false;
                system.comes_at = None;
                if system.starting {
                    assert_eq!(outcome, Outcome::SoundNotStarted, "{when}");
                    // Or they were started at the very moment this run does.
                    let stop = system.said("was still starting after 30s");
                    let start = system.said("it did not start within 30s");
                    assert!(stop || start, "{when}: {:#?}", system.said);
                    stops.set(stops.get() + usize::from(stop));
                    assert!(system.said(&because(Kept::NotRestarted)), "{when}");
                    assert!(says_what_is_left(system) && backup.exists(), "{when}");
                    // The computer is started anew.
                    system.starting = false;
                    system.one_runs = false;
                    starts_anew(system);
                    let again = uninstall(system, backup);
                    assert_eq!(again, Outcome::FINISHED, "{when}: {:#?}", system.said);
                }
                assert!(!backup.exists(), "{when}");
                starts_anew(system);
                assert!(system.opens(&microphone().id), "{when}");
            });
            assert!(stops.get() > 0, "{fails}");
        }
    }

    #[test]
    fn a_removal_without_a_backup_has_windows_read_the_effects_anew_too() {
        started_by_another(false, |system, backup, when| {
            std::fs::remove_file(backup).unwrap();
            let outcome = uninstall(system, backup);
            assert_eq!(outcome, Outcome::FINISHED, "{when}: {:#?}", system.said);
            assert!(system.attached(&microphone().id).is_empty(), "{when}");
            assert!(!system.unread && system.audio_running, "{when}");
            assert!(!system.said("Stopping the audio services"), "{when}");
        });
    }

    #[test]
    fn notes_without_a_copy_that_no_start_has_shown_to_last_are_said_to_be_unknown() {
        // Windows dropped them for the slot that was tried. They are written
        // from memory on the way back, while the services do not stop any more.
        type Setting = fn(&mut FakeSystem, &Path);
        let cases: [(&str, Setting, usize); 5] = [
            ("without a record", |_, backup| without_a_record(backup), 1),
            ("with one", |_, _| {}, 0),
            (
                "said already, as the older one cannot come back",
                |system, backup| {
                    without_a_record(backup);
                    system.libraries.clear();
                },
                1,
            ),
            (
                "they stop",
                |system, backup| {
                    without_a_record(backup);
                    system.failing_after_test.clear();
                },
                0,
            ),
            (
                "said to have been lost and given back",
                |system, backup| {
                    without_a_record(backup);
                    driver_fails(system, true);
                },
                0,
            ),
        ];
        for (what, set, times) in cases {
            let scratch = Scratch::new();
            let windows = Windows::MindsEveryEffectBeforeTheMix;
            let mut system = system(&faults()[0], windows);
            with_an_older_one(&mut system, &scratch.file());
            driver_fails(&mut system, false);
            system.failing_after_test = vec!["stop audio"];
            set(&mut system, &scratch.file());
            let asked = Request {
                slot: Some(Slot::PreMix),
                ..plain()
            };
            install(&mut system, &scratch.file(), &asked);
            let unknown = text::notes_not_known(&microphone().name);
            let said = system.said.iter().filter(|line| line.contains(&unknown));
            assert_eq!(said.count(), times, "{what}: {:#?}", system.said);
            let given = system.said("Windows lost");
            assert_eq!(
                given,
                what.ends_with("given back"),
                "{what}: {:#?}",
                system.said
            );
        }
    }

    #[test]
    fn of_a_microphone_that_does_not_open_more_is_said_than_that_its_notes_are_unknown() {
        for opens in [true, false] {
            let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
            let mut seen = Seen::default();
            seen.not_stopped = true;
            let known = seen.of(&microphone().id);
            known.unsaid.insert("a value".to_owned());
            let fault = StreamFault::Unclear("it is dead".to_owned());
            known.tried(if opens { Ok(()) } else { Err(fault) }, false);
            seen.tell(&mut system);
            let unknown = text::notes_not_known(&microphone().name);
            assert_eq!(system.said(&unknown), opens, "{:?}", system.said);
            assert_eq!(system.said("it is dead"), !opens, "{:?}", system.said);
        }
    }

    #[test]
    fn a_microphone_in_order_hears_nothing_of_somebody_who_starts_the_sound() {
        started_by_another(false, |system, backup, when| {
            let outcome = uninstall(system, backup);
            assert_eq!(outcome, Outcome::FINISHED, "{when}: {:#?}", system.said);
            assert!(!backup.exists(), "{when}");
            for alarm in ["notes on", "Stopping the audio services", "did not open"] {
                assert!(!system.said(alarm), "{when}: {:#?}", system.said);
            }
            starts_anew(system);
            assert!(system.opens(&microphone().id), "{when}");
            assert!(system.has_formats(&microphone().id), "{when}");
        });
    }

    #[test]
    fn a_backup_kept_because_the_sound_did_not_stop_again_goes_with_the_next_removal() {
        for fails in [true, false] {
            let kept = std::cell::Cell::new(0);
            for later in 1..25 {
                started_by_another(fails, |system, backup, when| {
                    let when = format!("{when}, {later} later one fails, {fails}");
                    let (at, _) = system.comes_at.unwrap();
                    system.fail_at = Some(at + later);
                    let outcome = uninstall(system, backup);
                    system.fail_at = None;
                    system.comes_at = None;
                    // If values have to be written, another stop makes up for it.
                    if system.said(&because(Kept::NotRestarted)) {
                        let stop = system.said("Stopping the audio services failed");
                        let start = system.said("Starting the audio services failed");
                        assert!(stop || start, "{when}: {:#?}", system.said);
                        kept.set(kept.get() + usize::from(stop));
                        let expected = if system.audio_running {
                            Outcome::Failed
                        } else {
                            Outcome::SoundNotStarted
                        };
                        assert_eq!(outcome, expected, "{when}: {:#?}", system.said);
                        assert!(says_what_is_left(system) && backup.exists(), "{when}");
                    }
                    // The computer is started anew.
                    starts_anew(system);
                    if backup.exists() {
                        let again = uninstall(system, backup);
                        assert_eq!(again, Outcome::FINISHED, "{when}: {:#?}", system.said);
                        assert!(!backup.exists(), "{when}");
                        starts_anew(system);
                    }
                    assert!(system.opens(&microphone().id), "{when}");
                });
            }
            assert!(kept.get() > 0, "{fails}");
        }
    }

    #[test]
    fn an_installation_during_which_somebody_starts_the_sound_loses_no_copy() {
        // Refused, and moved to the other microphone at the first try, so that
        // there is only one start.
        let to = other();
        let moves = Request {
            slot: Some(Slot::Stream),
            ..request(&to)
        };
        for (asked, runs) in [(plain(), false), (moves, true)] {
            started_by_another(false, |system, backup, when| {
                system.carries = 0xAB00;
                if !runs {
                    system.broken = vec![system.carries];
                }
                let outcome = install(system, backup, &asked);
                system.comes_at = None;
                let moved = matches!(outcome, Outcome::Done { .. });
                let when = format!("{when}, {outcome:?}");
                assert_eq!(moved, runs, "{when}: {:#?}", system.said);
                // The driver's effect fails from the next start on, when the one
                // who removes Deinklang's cannot look.
                driver_fails(system, true);
                system.endpoints[0].presence = Presence::Unplugged;
                system.fresh();
                uninstall(system, backup);
                system.endpoints[0].presence = Presence::Active;
                starts_anew(system);
                if backup.exists() {
                    let again = uninstall(system, backup);
                    assert_eq!(again, Outcome::FINISHED, "{when}: {:#?}", system.said);
                    starts_anew(system);
                }
                assert!(system.opens(&microphone().id), "{when}: {:#?}", system.said);
            });
        }
    }

    #[test]
    fn a_start_of_only_one_of_the_audio_services_says_nothing_of_a_copy() {
        // The other one is there from before a removal that was ended.
        for one_runs in [true, false] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::TellsNothing);
            in_the_stream_slot(&mut system, &scratch.file());
            system.endpoints[0].presence = Presence::Unplugged;
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
            system.endpoints[0].presence = Presence::Active;
            system.audio_running = false;
            system.one_runs = one_runs;
            system.library_missing = true;
            install(&mut system, &scratch.file(), &plain());
            assert_eq!(system.history[&microphone().id].last, Some(true));
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            assert_eq!(journal.is_in_doubt(&microphone().id), one_runs);
        }
    }

    #[test]
    fn what_is_missing_while_the_effects_are_off_is_noted_too() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        switch_effects(&mut system, &microphone(), false);
        let key = names::properties_key(GUID);
        system.registry.delete_value(&key, VOICE_CHATS).unwrap();
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        put_back(&mut system, &mut journal, &mut Seen::default());
        assert!(journal.is_in_doubt(&microphone().id));
    }

    #[test]
    fn an_installation_nobody_tests_says_nothing_of_a_look_before_it() {
        // The microphone was unplugged at the removal and is in use now.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        in_the_stream_slot(&mut system, &scratch.file());
        system.endpoints[0].presence = Presence::Unplugged;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        system.endpoints[0].presence = Presence::Active;
        system.in_use = true;
        system.fresh();
        let asked = Request {
            verify: false,
            ..plain()
        };
        assert!(installed(&mut system, &scratch.file(), &asked));
        let stays = stays_on_record(&microphone());
        assert!(!system.said(&stays), "{:#?}", system.said);
    }

    #[test]
    fn a_copy_said_to_be_from_without_effects_waits_too_once_they_are_on() {
        // It has all values, and so has Windows, but those were made for others.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::TellsNothing);
        recorded_as_off(&mut system, &scratch.file());
        system.endpoints[0].presence = Presence::Unplugged;
        let outcome = uninstall(&mut system, &scratch.file());
        assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
        assert!(system.said(&kept(&microphone())));
    }

    #[test]
    fn a_copy_stays_while_others_from_memory_were_not_seen_to_last() {
        // The one in the backup says that the effects were off, but Windows had
        // not read that yet: it is good. Those that Windows has now are not.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::MindsEveryEffectBeforeTheMix);
        driver_fails(&mut system, false);
        switch_effects(&mut system, &microphone(), false);
        with_an_older_one(&mut system, &scratch.file());
        system.failing.push("stop audio");
        uninstall(&mut system, &scratch.file());
        system.failing.clear();
        switch_effects(&mut system, &microphone(), true);
        system.make_formats_misfit(&microphone().id);
        driver_fails(&mut system, true);
        system.fresh();
        install(&mut system, &scratch.file(), &request(&other()));
        let copy = Journal::load(&scratch.file()).unwrap().expect("no backup");
        assert_eq!(copy.formats_of(&microphone().id).len(), 5);
        assert!(
            system.said(&because(Kept::DroppedLate)),
            "{:#?}",
            system.said
        );
    }

    #[test]
    fn an_older_effect_that_does_not_run_because_the_effects_are_off_is_said_to() {
        for (slot, runs) in [(Slot::Stream, false), (Slot::Endpoint, true)] {
            let scratch = Scratch::new();
            let mut system = switched_off_since(slot, false, &scratch.file());
            install(&mut system, &scratch.file(), &plain());
            let because_off = text::back_not_run(true, false);
            assert_eq!(system.said(&because_off), !runs, "{:#?}", system.said);
            assert!(!because_off.contains("--allow-unsigned"));
            assert!(!system.said("after a reboot"), "{:#?}", system.said);
        }
    }

    #[test]
    fn effects_that_went_off_in_this_run_are_not_said_to_have_been_off_before() {
        // The recordings of the look at the older effect, or of its test, are
        // what makes Windows give up.
        let mut seen = 0;
        for failures in 1..12 {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one_in(&mut system, Slot::Stream, &scratch.file());
            driver_fails(&mut system, true);
            system.gives_up_after = Some(failures);
            install(&mut system, &scratch.file(), &plain());
            let not_run = "but the test did not see it run";
            let line = system.said.iter().find(|it| it.contains(not_run));
            if let Some(line) = line.filter(|it| it.contains("switched off")) {
                seen += 1;
                assert!(!line.contains("before,"), "{failures}: {line}");
            }
        }
        assert!(seen > 0);
    }

    #[test]
    fn effects_that_windows_switches_off_while_the_setup_records_are_spoken_of() {
        // With the tenth failure, which the setup's own recordings bring about.
        let scratch = Scratch::new();
        let mut refused = system(&faults()[0], Windows::AsSeen);
        lose(&mut refused, &microphone());
        refused.gives_up_after = Some(1);
        install(&mut refused, &scratch.file(), &request(&microphone()));
        assert!(refused.said(text::SHUT_BY_ANOTHER) && refused.said("Nothing was changed."));
        assert!(refused.said(&left_off(&microphone())));
        // One that is refused does not call that as before.
        for failures in 1..12 {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            system.working.clear();
            system.broken = vec![BUILD];
            system.gives_up_after = Some(failures);
            install(&mut system, &scratch.file(), &request(&microphone()));
            let as_before = system.said("is as it was before");
            assert_ne!(as_before, effects_are_off(&system), "{:#?}", system.said);
        }
        for failures in 1..12 {
            for on_record in [true, false] {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], Windows::AsSeen);
                installed_before(&mut system, &scratch.file());
                if !on_record {
                    without_a_record(&scratch.file());
                }
                lose(&mut system, &microphone());
                system.gives_up_after = Some(failures);
                uninstall(&mut system, &scratch.file());
                let when = format!("{failures}, {on_record}: {:#?}", system.said);
                assert_eq!(
                    system.said(&left_off(&microphone())),
                    effects_are_off(&system)
                );
                // The one that failed ran when it did.
                assert!(!system.said(text::AFTER_UNAVAILABLE), "{when}");
                assert!(!effects_are_off(&system) || system.opens(&microphone().id));
            }
        }
    }

    /// What is said instead of "as it was before" if nothing differs but that the
    /// effects are off.
    const ITS_OWN_CHANGES: &str = "The installation's own changes are taken back.";

    #[test]
    fn effects_windows_switched_off_in_the_last_look_are_not_called_as_before() {
        // The installation ends before it has read what the microphone's key
        // holds, so nothing can be held against that.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        system.fail_at = Some(system.changes + 2);
        system.gives_up_after = Some(1);
        let outcome = install(&mut system, &scratch.file(), &request(&microphone()));
        assert_eq!(outcome, Outcome::Failed);
        assert!(effects_are_off(&system) && system.said(&left_off(&microphone())));
        assert!(system.said(ITS_OWN_CHANGES), "{:#?}", system.said);
        assert!(!system.said("as it was before"), "{:#?}", system.said);
    }

    #[test]
    fn effects_windows_switched_off_in_the_first_look_are_not_called_as_before() {
        // The look at what an earlier removal had left comes before the checks,
        // and what it finds from then on is what the installation goes back to.
        for off_before in [false, true] {
            for failures in 1..=4 {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], Windows::AsSeen);
                in_the_stream_slot(&mut system, &scratch.file());
                system.endpoints[0].presence = Presence::Unplugged;
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
                system.endpoints[0].presence = Presence::Active;
                if off_before {
                    switch_effects(&mut system, &microphone(), false);
                }
                driver_fails(&mut system, true);
                lose(&mut system, &microphone());
                system.fresh();
                system.broken = vec![BUILD];
                system.gives_up_after = Some(failures);
                install(&mut system, &scratch.file(), &request(&microphone()));
                let when = format!("{off_before}, {failures}: {:#?}", system.said);
                assert!(effects_are_off(&system), "{when}");
                assert!(system.said(&left_off(&microphone())), "{when}");
                assert_eq!(system.said("is as it was before"), off_before, "{when}");
                assert_eq!(system.said(ITS_OWN_CHANGES), !off_before, "{when}");
            }
        }
    }

    #[test]
    fn values_made_while_the_effects_were_off_are_no_copy_of_those_on_record() {
        // Nobody recorded and no sound was started since they were switched on
        // again, and the values do not show it.
        for slot in SLOTS {
            for at in 1.. {
                let scratch = Scratch::new();
                let mut system = system(&faults()[0], Windows::TellsNothing);
                driver_fails(&mut system, false);
                with_an_older_one_in(&mut system, slot, &scratch.file());
                driver_fails(&mut system, true);
                switch_effects(&mut system, &microphone(), false);
                starts_anew(&mut system);
                switch_effects(&mut system, &microphone(), true);
                system.endpoints[0].presence = Presence::Unplugged;
                let was_ended = ended(&mut system, at, |system| {
                    uninstall(system, &scratch.file());
                });
                system.end_at = None;
                let when = format!("{slot:?}, ended before change {at}: {:#?}", system.said);
                system.fresh();
                assert_eq!(
                    uninstall(&mut system, &scratch.file()),
                    Outcome::Failed,
                    "{when}"
                );
                system.endpoints[0].presence = Presence::Active;
                system.audio_running = false;
                system.start_audio().unwrap();
                assert!(!system.opens(&microphone().id), "{when}");
                assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
                starts_anew(&mut system);
                assert!(system.opens(&microphone().id), "{when}");
                if !was_ended {
                    break;
                }
            }
        }
    }

    #[test]
    fn values_that_went_with_an_interruption_are_waited_for_at_the_next_removal() {
        // The installation that goes on from there writes them back, but the
        // microphone is unplugged. After that nothing is missing.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.supersede(None).unwrap();
        next_failure_costs(&mut system);
        system.endpoints[0].presence = Presence::Unplugged;
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        assert!(system.has_formats(&microphone().id));
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        assert!(system.said(&kept(&microphone())));
    }

    #[test]
    fn a_legacy_effect_of_the_driver_that_comes_back_is_not_taken_to_have_run() {
        // Windows ignores it while Deinklang's is in a newer slot.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        let key = names::fx_key(GUID);
        system
            .registry
            .delete_value(&key, &names::fx(pid::MODE))
            .unwrap();
        let legacy = Value::string("{driver lfx}");
        let name = names::fx(pid::PRE_MIX);
        system.registry.set(&key, &name, &legacy).unwrap();
        installed_before(&mut system, &scratch.file());
        assert_eq!(system.attached(&microphone().id), [Slot::Endpoint]);
        assert!(!driver_effect_runs(&system, &microphone().id));
        system.endpoints[0].presence = Presence::Unplugged;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        assert!(system.said(&kept(&microphone())), "{:#?}", system.said);
        assert!(driver_effect_runs(&system, &microphone().id));
        // What cannot be read is not blamed.
        system.failing = vec!["registry read"];
        assert!(!driver_effect_runs(&system, &microphone().id));
    }

    #[test]
    fn an_installation_that_breaks_off_over_a_kept_backup_is_unfinished_work() {
        let (_, mut system, scratch) =
            removed_after(|system| system.endpoints[0].presence = Presence::Unplugged);
        system.fresh();
        system.failing_after_test.clear();
        system.failing = vec!["list keys"];
        let outcome = install(&mut system, &scratch.file(), &request(&other()));
        assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
        let state = Installation::of(&Journal::load(&scratch.file()));
        assert_eq!(state, Installation::Unfinished);
    }

    #[test]
    fn effects_switched_off_stay_so_while_nobody_can_see_the_microphone() {
        for fails in [true, false] {
            for slot in SLOTS {
                for in_use in [false, true] {
                    let when = format!("{fails}, {slot:?}, {in_use}");
                    let scratch = Scratch::new();
                    let mut system = system(&faults()[0], Windows::AsSeen);
                    with_an_older_one_in(&mut system, slot, &scratch.file());
                    driver_fails(&mut system, fails);
                    switch_effects(&mut system, &microphone(), false);
                    starts_anew(&mut system);
                    system.in_use = in_use;
                    if !in_use {
                        system.endpoints[0].presence = Presence::Unplugged;
                    }
                    let outcome = uninstall(&mut system, &scratch.file());
                    assert_eq!(outcome, Outcome::Failed, "{when}: {:#?}", system.said);
                    assert!(system.said(&kept(&microphone())), "{when}");
                    for alarm in ["Windows had lost", "Windows lost", "had failed"] {
                        assert!(!system.said(alarm), "{when}, {alarm}: {:#?}", system.said);
                    }
                    system.in_use = false;
                    system.endpoints[0].presence = Presence::Active;
                    assert_left_off(&mut system, &when);
                    starts_anew(&mut system);
                    // The copy was made with them on. Now it goes, and that is
                    // when to say what to do if somebody switches them on.
                    let outcome = uninstall(&mut system, &scratch.file());
                    assert_eq!(outcome, Outcome::FINISHED, "{when}: {:#?}", system.said);
                    assert!(!scratch.file().exists(), "{when}");
                    assert_left_off(&mut system, &when);
                }
            }
        }
    }

    #[test]
    fn the_switch_of_the_effects_is_the_users_once_the_effect_is_gone() {
        for (fault, at_once) in faults()
            .into_iter()
            .flat_map(|it| [(it.clone(), false), (it, true)])
        {
            // Windows drops the values again and again, so the backup stays.
            let scratch = Scratch::new();
            let mut system = system(&fault, Windows::DropsThemWithEveryVoiceChat);
            with_an_older_one(&mut system, &scratch.file());
            lose(&mut system, &microphone());
            for _ in 0..2 {
                let outcome = uninstall(&mut system, &scratch.file());
                assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
                system.fresh();
            }
            // As the setup advises then.
            switch_effects(&mut system, &microphone(), false);
            starts_anew(&mut system);
            // Neither an installation that does not begin touches the switch,
            // nor the next removal.
            if !at_once {
                system.failing = vec!["stop audio"];
                install(&mut system, &scratch.file(), &request(&microphone()));
                assert!(system.said("Nothing was changed."), "{:#?}", system.said);
                assert!(!system.said("did not finish"), "{:#?}", system.said);
                assert!(!system.said("Taking back what"), "{:#?}", system.said);
                assert!(effects_are_off(&system));
                system.failing.clear();
                system.fresh();
            }
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(outcome, Outcome::FINISHED, "{:#?}", system.said);
            assert!(!scratch.file().exists());
            assert!(!system.said("Restoring"), "{:#?}", system.said);
            // Windows had not lost what it does not make in this state.
            assert!(!system.said("Windows had lost"), "{:#?}", system.said);
            // One pause of the sound is enough.
            let stops = system.steps.iter().filter(|step| *step == "stop audio");
            assert_eq!(stops.count(), 1, "{:?}", system.steps);
            assert_left_off(&mut system, "kept");
        }
    }

    #[test]
    fn a_copy_that_an_installation_elsewhere_makes_the_backup_forget_is_spoken_of() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::DropsThemWithEveryVoiceChat);
        with_an_older_one(&mut system, &scratch.file());
        lose(&mut system, &microphone());
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        switch_effects(&mut system, &microphone(), false);
        starts_anew(&mut system);
        let other = other();
        let key = names::fx_key(other.guid());
        system.registry.delete_key(&key).unwrap();
        system.broken.clear();
        let outcome = install(&mut system, &scratch.file(), &request(&other));
        assert!(
            matches!(outcome, Outcome::Done { .. }),
            "{:#?}",
            system.said
        );
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert!(journal.formats_of(&microphone().id).is_empty());
        assert_left_off(&mut system, "forgotten");
    }

    #[test]
    fn a_switch_that_cannot_be_read_is_none_of_a_kept_backups_business() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::DropsThemWithEveryVoiceChat);
        with_an_older_one(&mut system, &scratch.file());
        lose(&mut system, &microphone());
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        let kept = || Journal::load(&scratch.file()).unwrap().unwrap().backup;
        assert!(kept().removed);
        // Nothing of the effect is there to be put back, so nothing fails. But
        // whether anything of it is left cannot be told, and the backup says no
        // longer that all of it is gone.
        system.fresh();
        system.failing = vec!["registry read"];
        let outcome = uninstall(&mut system, &scratch.file());
        assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
        assert!(!system.said("Could not put back HK"), "{:#?}", system.said);
        assert!(!system.said(names::DISABLE_EFFECTS), "{:#?}", system.said);
        assert!(
            system.said("The library stays in place."),
            "{:#?}",
            system.said
        );
        assert!(!kept().removed);
    }

    #[test]
    fn what_windows_switches_off_in_an_attempt_is_on_again_also_after_a_failure() {
        for fault in faults() {
            let scratch = Scratch::new();
            let mut system = system(&fault, Windows::AsSeen);
            let off = (1, names::DISABLE_EFFECTS, Value::dword(1));
            system.windows_writes.push(off);
            let first = microphone();
            let asked = Request {
                slot: Some(Slot::Stream),
                ..request(&first)
            };
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert!(!matches!(outcome, Outcome::Done { .. }));
            assert!(!effects_are_off(&system));
            assert!(!system.said(&left_off(&microphone())), "{:#?}", system.said);
            assert_untouched(&mut system, "switched off meanwhile");
        }
    }

    #[test]
    fn a_record_from_while_the_effects_were_off_does_not_stand_in_for_what_was_there() {
        for fault in faults() {
            let scratch = Scratch::new();
            let mut system = system(&fault, Windows::AsSeen);
            switch_effects(&mut system, &microphone(), false);
            starts_anew(&mut system);
            // The installation switches them on.
            with_an_older_one(&mut system, &scratch.file());
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            let record = journal.formats_of(&microphone().id);
            assert!(!record.is_empty() && record.iter().all(|it| it.off));
            assert!(!effects_are_off(&system));
            // An update that is refused tries the stream slot, which costs the
            // values that are good for the effects as they are now.
            let outcome = install(&mut system, &scratch.file(), &plain());
            let refused = matches!(outcome, Outcome::WentBack | Outcome::MicrophoneUnavailable);
            assert!(refused, "{outcome:?}: {:#?}", system.said);
            starts_anew(&mut system);
            assert!(system.opens(&microphone().id), "{:#?}", system.said);
            // And the removal goes by the record.
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            assert!(effects_are_off(&system));
            assert!(system.opens(&microphone().id));
        }
    }

    /// Values that were made with the effects on, in a backup that says they were
    /// off: the user switched them off, and no sound was started since. The
    /// installation is ended before it does anything else.
    fn recorded_as_off(system: &mut FakeSystem, backup: &Path) {
        switch_effects(system, &microphone(), false);
        assert!(ended(system, 6, |system| {
            install(system, backup, &request(&microphone()));
        }));
        system.end_at = None;
        let journal = Journal::load(backup).unwrap().unwrap();
        let record = journal.formats_of(&microphone().id);
        assert!(record.len() == kept_values().len() - 1 && record.iter().all(|it| it.off));
        switch_effects(system, &microphone(), true);
        system.fresh();
    }

    #[test]
    fn a_copy_that_does_not_seem_to_fit_is_not_given_up_if_there_is_no_other() {
        for fault in faults() {
            let scratch = Scratch::new();
            let mut system = system(&fault, Windows::AsSeen);
            recorded_as_off(&mut system, &scratch.file());
            system.drop_formats(&microphone().id);
            system.endpoints[0].presence = Presence::Unplugged;
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            assert!(!journal.formats_of(&microphone().id).is_empty());
            system.endpoints[0].presence = Presence::Active;
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            starts_anew(&mut system);
            assert_alive(&mut system, "plugged in again");
        }
    }

    #[test]
    fn a_copy_from_while_the_effects_were_off_only_gives_way_to_one_that_has_it_all() {
        for whole in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            driver_fails(&mut system, false);
            recorded_as_off(&mut system, &scratch.file());
            if !whole {
                let key = names::properties_key(GUID);
                system.registry.delete_value(&key, VOICE_CHATS).unwrap();
            }
            let now = read(&system.registry, &microphone().id).unwrap();
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            journal.keep_formats(&now).unwrap();
            let record = journal.formats_of(&microphone().id);
            assert_eq!(record.len(), kept_values().len() - 1);
            assert_eq!(record.iter().all(|it| !it.off), whole);
        }
    }

    #[test]
    fn what_windows_made_with_the_effects_on_is_no_difference_while_they_are_off() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let mut seen = names_of(&journal);
        switch_effects(&mut system, &microphone(), false);
        // All of them others, and two that Windows does not make then.
        starts_anew(&mut system);
        let found = differences(&mut system, &journal, &mut seen);
        assert!(found.is_empty(), "{found:?}");
        // The record is still one from while they were on: with them on again,
        // it is what counts.
        assert_eq!(
            journal.formats_were_made_for(&system, &microphone().id),
            Some(FxState::read(&machine(), GUID).unwrap().before_the_mix())
        );
        switch_effects(&mut system, &microphone(), true);
        let found = differences(&mut system, &journal, &mut seen);
        assert!(!found.is_empty());
    }

    #[test]
    fn a_refused_installation_right_after_the_effects_went_off_alarms_nobody() {
        // Windows reads the switch when the setup starts the sound, and makes two
        // values less than those from before.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::TellsNothing);
        driver_fails(&mut system, false);
        system.broken = vec![BUILD];
        switch_effects(&mut system, &microphone(), false);
        install(&mut system, &scratch.file(), &request(&microphone()));
        assert!(!system.said("is missing"), "{:#?}", system.said);
        assert!(
            system.said("Everything is as it was before."),
            "{:#?}",
            system.said
        );
        assert!(system.said(&left_off(&microphone())));
        starts_anew(&mut system);
        assert!(system.opens(&microphone().id));
    }

    #[test]
    fn a_backup_that_is_kept_does_not_forget_that_a_recording_had_failed() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        lose(&mut system, &microphone());
        next_failure_costs(&mut system);
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.doubt(&microphone().id, None, true).unwrap();
        system.endpoints[0].presence = Presence::Unplugged;
        // The next one that cannot look either gives the same reason.
        for _ in 0..2 {
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
            assert!(system.said(&kept(&microphone())), "{:#?}", system.said);
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            assert!(journal.backup.removed && journal.has_failed(&microphone().id));
            system.fresh();
        }
    }

    #[test]
    fn the_driver_is_only_blamed_if_an_effect_of_it_runs() {
        for (bare, off, blamed) in [
            (false, false, true),
            (true, false, false),
            (false, true, false),
        ] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            driver_fails(&mut system, false);
            if bare {
                without_a_driver_effect(&mut system);
            }
            if off {
                switch_effects(&mut system, &microphone(), false);
                starts_anew(&mut system);
            }
            installed_before(&mut system, &scratch.file());
            system.shut_whatever.push(microphone().id);
            uninstall(&mut system, &scratch.file());
            let when = format!("{bare}, {off}: {:#?}", system.said);
            assert!(system.said(&shut(&microphone(), "shut")), "{when}");
            assert_eq!(system.said(text::AFTER_SHUT), blamed, "{when}");
            assert_eq!(system.said(text::AFTER_UNAVAILABLE), !blamed, "{when}");
            // There may be nothing left to remove.
            assert!(!system.said("`uninstall` leaves"), "{when}");
        }
    }

    #[test]
    fn of_a_microphone_in_use_nobody_says_that_windows_lost_something() {
        // Off before the installation, which was in the stream slot and then in
        // the mode slot. Windows drops the values at the start, as always, and
        // nobody can record.
        for slot in SLOTS {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            driver_fails(&mut system, false);
            switch_effects(&mut system, &microphone(), false);
            with_an_older_one_in(&mut system, Slot::Stream, &scratch.file());
            system.broken.clear();
            system.working = vec![(slot, EVERY_STREAM.to_vec())];
            let asked = Request {
                slot: Some(slot),
                replace: true,
                ..plain()
            };
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert!(
                matches!(outcome, Outcome::Done { .. }),
                "{:#?}",
                system.said
            );
            system.fresh();
            system.in_use = true;
            uninstall(&mut system, &scratch.file());
            assert!(
                !system.said(&because(Kept::DroppedLate)),
                "{:#?}",
                system.said
            );
            assert!(!system.said("lost"), "{:#?}", system.said);
        }
    }

    #[test]
    fn a_refused_installation_is_not_called_failed_because_of_another_microphone() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one_in(&mut system, Slot::Stream, &scratch.file());
        system.endpoints[0].presence = Presence::Unplugged;
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        system.fresh();
        system.working.clear();
        let outcome = install(&mut system, &scratch.file(), &request(&other()));
        assert_eq!(outcome, Outcome::NothingLoaded { consent: false });
        // The first terminal says both.
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert!(journal.backup.removed);
        let kept = Installation::FormatsKept;
        let lines: Vec<_> =
            text::in_the_first_terminal(outcome, kept, text::finish(false), false).collect();
        assert_eq!(lines, [text::came_to(outcome), text::FORMATS_WAIT]);
    }

    #[test]
    fn a_microphone_nobody_could_test_is_not_said_not_to_have_opened() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        driver_fails(&mut system, false);
        system.endpoints[0].presence = Presence::Unplugged;
        let outcome = install(&mut system, &scratch.file(), &request(&other()));
        assert_eq!(outcome, Outcome::WentBack, "{:#?}", system.said);
        assert!(!system.said(&shut(&microphone(), "")), "{:#?}", system.said);
        assert!(system.said(&not_offered(&microphone(), true)));
    }

    #[test]
    fn an_installation_nobody_tests_says_that_an_earlier_failure_is_open() {
        for failed in [true, false] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            system.broken.clear();
            if failed {
                let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
                journal.doubt(&microphone().id, None, true).unwrap();
            }
            let asked = Request {
                verify: false,
                ..plain()
            };
            install(&mut system, &scratch.file(), &asked);
            let said = system.said(&kept(&microphone()));
            assert_eq!(said, failed, "{:#?}", system.said);
        }
    }

    #[test]
    fn nothing_dropped_is_said_of_a_failure_on_record_if_there_is_no_sound() {
        let (outcome, system, scratch) = removed_after(|system| {
            system.registry.refuse = vec!["FxProperties".to_owned()];
            system.failing = vec!["start audio"];
            system.stops_halfway = true;
        });
        assert_eq!(outcome, Outcome::SoundNotStarted);
        // The same, but with a recording that had failed.
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.doubt(&microphone().id, None, true).unwrap();
        let mut system = system;
        lose(&mut system, &microphone());
        let mut seen = names_of(&journal);
        let late = look(&mut system, &mut journal, &mut seen, &microphone().id);
        assert!(system.has_formats(&microphone().id));
        assert!(!late);
        assert_eq!(seen.of(&microphone().id).kept, Some(Kept::NotSeen));
    }

    #[test]
    fn what_was_written_before_an_error_is_not_forgotten() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        lose(&mut system, &microphone());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        system.fail_at = Some(system.changes + 2);
        let mut seen = Seen::default();
        let source = Source::Backup { of_use: true };
        let id = microphone().id;
        let (journal, found) = (Some(&mut journal), Found::Missing);
        let given = give_back(&mut system, journal, &mut seen, &id, &source, found);
        assert!(given.is_err());
        assert_eq!(seen.nothing_changed(), "Nothing else was changed.");
    }

    #[test]
    fn nobody_is_told_that_a_microphone_may_stop_if_nothing_could_be_put_back() {
        // Then it says so, and what is gone is not said to be back.
        for (refused, on_record) in [(false, false), (true, false), (true, true)] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            if !on_record {
                without_a_record(&scratch.file());
            }
            next_failure_costs(&mut system);
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            if refused {
                system.registry.refuse = vec![r"}\properties".to_owned()];
            }
            let mut seen = Seen::default();
            look(&mut system, &mut journal, &mut seen, &microphone().id);
            let fragile = seen.of(&microphone().id).fragile;
            assert_eq!(fragile, !refused, "{:#?}", system.said);
        }
        // Nor if nobody knows whether anything was lost.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        system.failing = vec!["read a value"];
        let mut seen = Seen::default();
        look(&mut system, &mut journal, &mut seen, &microphone().id);
        assert!(!seen.of(&microphone().id).fragile, "{:#?}", system.said);
        // Or whether it has cost anything that another program has it.
        system.in_use = true;
        system.fresh();
        let tried = record(&mut system, None, &mut seen, &microphone().id);
        assert!(
            tried.is_err() && system.said.is_empty(),
            "{:?}",
            system.said
        );
    }

    #[test]
    fn what_windows_drops_at_a_start_is_not_said_to_be_lost_if_nobody_can_look() {
        // The microphone goes away while the services start.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        in_the_stream_slot(&mut system, &scratch.file());
        system.away_after = Some(0);
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        assert!(system.said(&kept(&microphone())), "{:#?}", system.said);
        assert!(
            !system.said(&because(Kept::DroppedLate)),
            "{:#?}",
            system.said
        );
        // Nor is the sound stopped once more for something nobody can see.
        let stops = system.steps.iter().filter(|step| *step == "stop audio");
        assert_eq!(stops.count(), 1);
        assert!(system.has_formats(&microphone().id));
    }

    #[test]
    fn a_backup_that_only_stays_for_the_formats_is_no_newer_installation() {
        let (_, mut system, scratch) =
            removed_after(|system| system.endpoints[0].presence = Presence::Unplugged);
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.backup.program = Some("99.0.0".to_owned());
        journal.save().unwrap();
        system.fresh();
        system.broken.clear();
        // The window offers to set up then, and has no way on if it is refused.
        let to = other();
        let outcome = install(&mut system, &scratch.file(), &request(&to));
        assert!(
            matches!(outcome, Outcome::Done { tested: true, .. }),
            "{outcome:?}: {:#?}",
            system.said
        );
        assert!(!system.attached(&to.id).is_empty());
        // The copy for the other microphone is not given up for it.
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert!(journal.is_in_doubt(&microphone().id));
        assert!(!journal.backup.removed);
    }

    #[test]
    fn a_backup_that_only_stays_for_the_formats_is_no_unfinished_work() {
        let (_, mut system, scratch) =
            removed_after(|system| system.endpoints[0].presence = Presence::Unplugged);
        let load = || Journal::load(&scratch.file());
        assert_eq!(Installation::of(&load()), Installation::FormatsKept);
        // The next installation does not go on from anything, and one that is
        // refused changes nothing.
        system.fresh();
        install(&mut system, &scratch.file(), &request(&microphone()));
        assert!(!system.said("did not finish"), "{:#?}", system.said);
        assert!(!system.said("still unfinished"), "{:#?}", system.said);
        assert!(system.said("Nothing was changed."), "{:#?}", system.said);
        assert_eq!(Installation::of(&load()), Installation::FormatsKept);
        // One that goes ahead is one, from its first change to its end.
        let to = other();
        system.broken.clear();
        for at in 1.. {
            let mut system = system.clone();
            let before = std::fs::read(scratch.file()).unwrap();
            let was_ended = ended(&mut system, at, |system| {
                assert!(installed(system, &scratch.file(), &request(&to)));
            });
            // Nothing of that is left to take back.
            assert!(!system.said("Taking back what"), "{:#?}", system.said);
            let state = Installation::of(&load());
            let touched = !system.attached(&to.id).is_empty() || system.registered().is_some();
            let expected = [
                Installation::FormatsKept,
                Installation::Unfinished,
                Installation::Whole,
            ];
            assert!(expected.contains(&state), "{at}: {state:?}");
            assert!(!touched || state != Installation::FormatsKept, "{at}");
            if !was_ended {
                assert_eq!(state, Installation::Whole);
                break;
            }
            std::fs::write(scratch.file(), before).unwrap();
        }
        // A removal that is ended is unfinished again.
        assert!(ended(&mut system, 1, |system| {
            let mut asked = Journal::load(&scratch.file()).unwrap().unwrap();
            asked.abandon().unwrap();
            uninstall(system, &scratch.file());
        }));
        assert_eq!(Installation::of(&load()), Installation::Unfinished);
    }

    /// How a microphone in order is when the effect goes.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum End {
        Plain,
        Unplugged,
        /// As after an installation by an earlier setup.
        WithoutARecord,
    }

    /// Installs, once more for each of the steps (to the other microphone, if
    /// it says so), and removes.
    fn in_order(
        windows: Windows,
        (bare, verify): (bool, bool),
        slot: Slot,
        steps: &[bool],
        end: End,
    ) {
        let when = format!("{windows:?}, {bare}, {verify}, {slot:?}, {steps:?}, {end:?}");
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], windows);
        driver_fails(&mut system, false);
        if bare {
            without_a_driver_effect(&mut system);
        }
        system.working = vec![(slot, EVERY_STREAM.to_vec())];
        // The driver's effect was out of the way until then.
        let away_from_the_driver = !bare && slot != Slot::Endpoint && !steps.contains(&true);
        let first = microphone();
        let mut runs = vec![Some(request(&first))];
        let to = other();
        runs.extend(steps.iter().map(|moves| {
            Some(Request {
                replace: true,
                ..if *moves { request(&to) } else { plain() }
            })
        }));
        for asked in runs.iter_mut().flatten().filter(|_| !verify) {
            asked.verify = false;
            asked.slot = Some(slot);
        }
        runs.push(None);
        for run in runs {
            system.fresh();
            let outcome = match &run {
                Some(asked) => install(&mut system, &scratch.file(), asked),
                None => {
                    if end == End::WithoutARecord {
                        without_a_record(&scratch.file());
                    }
                    if end == End::Unplugged {
                        for microphone in &mut system.endpoints {
                            microphone.presence = Presence::Unplugged;
                        }
                    }
                    uninstall(&mut system, &scratch.file())
                }
            };
            let done = matches!(outcome, Outcome::Done { tested, .. } if tested == verify);
            // Untested, Windows may have had no reason yet to work any out.
            let unseen = !verify && outcome == Outcome::Failed;
            if run.is_none() && end == End::Unplugged && (away_from_the_driver || unseen) {
                // Whether the driver's effect gets on with what Windows holds,
                // nobody can see. That is said, and no harm claimed.
                assert_eq!(outcome, Outcome::Failed, "{when}: {:#?}", system.said);
                let on = if steps.contains(&true) {
                    other()
                } else {
                    microphone()
                };
                assert!(system.said(&kept(&on)), "{when}");
                for alarm in ["Windows had lost", "Windows lost", "had failed"] {
                    assert!(!system.said(alarm), "{when}, {alarm}: {:#?}", system.said);
                }
                for microphone in &mut system.endpoints {
                    microphone.presence = Presence::Active;
                }
                system.fresh();
                let again = uninstall(&mut system, &scratch.file());
                assert_eq!(again, Outcome::FINISHED, "{when}: {:#?}", system.said);
                assert!(!system.said("notes on"), "{when}: {:#?}", system.said);
                continue;
            }
            let fine = if run.is_some() {
                done
            } else {
                outcome == Outcome::FINISHED
            };
            assert!(fine, "{when}: {outcome:?}, {:#?}", system.said);
            // That there is no record is said where nobody tried it.
            let quiet = verify || end != End::WithoutARecord;
            for alarm in [
                "Windows had lost",
                "Windows lost",
                "had failed",
                if quiet { "notes on" } else { "backup was kept" },
                "backup was kept",
                "stays in the backup",
                "voice chat.",
            ] {
                assert!(!system.said(alarm), "{when}, {alarm}: {:#?}", system.said);
            }
        }
        assert!(!scratch.file().exists(), "{when}");
        system.endpoints[0].presence = Presence::Active;
        assert!(system.opens(&microphone().id), "{when}");
    }

    #[test]
    fn a_microphone_the_next_voice_chat_may_cost_is_named() {
        // The one value was missing before anybody could note it down. After a
        // refused update with a way back, and after a removal.
        let named = |system: &FakeSystem| {
            let at = system
                .said
                .iter()
                .rposition(|it| *it == text::fragile(&microphone().name));
            at.is_some()
        };
        for removing in [false, true] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            without_a_record(&scratch.file());
            next_failure_costs(&mut system);
            let act = |system: &mut FakeSystem| {
                if removing {
                    uninstall(system, &scratch.file())
                } else {
                    let asked = Request {
                        slot: Some(Slot::Endpoint),
                        ..plain()
                    };
                    install(system, &scratch.file(), &asked)
                }
            };
            let wanted = if removing {
                Outcome::FINISHED
            } else {
                Outcome::WentBack
            };
            assert_eq!(act(&mut system), wanted, "{:?}", system.said);
            assert!(named(&system), "{removing}: {:#?}", system.said);
            // It is true.
            assert!(!system.is_dead(&microphone().id));
            assert!(!system.opens(&microphone().id));
        }
        // Not with the driver's effect in order, nor with the value on record,
        // nor if it was there before the first stop.
        for (fails, on_record, lost) in [
            (false, false, true),
            (true, true, true),
            (true, false, false),
        ] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            if !on_record {
                without_a_record(&scratch.file());
            }
            if lost {
                next_failure_costs(&mut system);
            }
            driver_fails(&mut system, fails);
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::FINISHED);
            let when = format!("{fails}, {on_record}, {lost}");
            assert!(!named(&system), "{when}: {:#?}", system.said);
            assert!(system.opens(&microphone().id), "{when}");
        }
    }

    #[test]
    fn a_doubt_goes_when_every_kind_of_recording_opened() {
        // In a look, and in the test of an installation in the endpoint slot.
        // In the place of the driver's effect that proves nothing about it.
        for (slot, stays) in [
            (Slot::Endpoint, false),
            (Slot::Stream, true),
            (Slot::Mode, true),
        ] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            driver_fails(&mut system, false);
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            journal.doubt(&microphone().id, None, true).unwrap();
            journal.save().unwrap();
            system.broken.clear();
            system.working = vec![(slot, EVERY_STREAM.to_vec())];
            let asked = Request {
                slot: Some(slot),
                ..plain()
            };
            assert!(installed(&mut system, &scratch.file(), &asked));
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            assert_eq!(journal.is_in_doubt(&microphone().id), stays, "{slot:?}");
        }
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        driver_fails(&mut system, false);
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.doubt(&microphone().id, None, true).unwrap();
        // As with many microphones, which is no reason for a doubt.
        system.no_raw = true;
        // Not before the audio services have started.
        let mut seen = Seen::default();
        for started in [false, true] {
            seen.started_since = started;
            look(&mut system, &mut journal, &mut seen, &microphone().id);
            assert_eq!(journal.is_in_doubt(&microphone().id), !started);
        }
        // Nor if a value was written since.
        let key = names::properties_key(GUID);
        system.registry.delete_value(&key, VOICE_CHATS).unwrap();
        put_back(&mut system, &mut journal, &mut seen);
        look(&mut system, &mut journal, &mut seen, &microphone().id);
        assert!(journal.is_in_doubt(&microphone().id));
    }

    #[test]
    fn a_doubt_stays_if_only_one_of_the_audio_services_stopped() {
        // The effect cannot be taken off, and the look finds all in order.
        for stopped in [true, false] {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            driver_fails(&mut system, false);
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            journal.doubt(&microphone().id, None, true).unwrap();
            system.registry.refuse = vec!["FxProperties".to_owned()];
            if !stopped {
                // The start works, but one service has run all the while.
                system.failing = vec!["stop audio"];
                system.stops_halfway = true;
            }
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(outcome, Outcome::UndoIncomplete);
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            assert_eq!(journal.is_in_doubt(&microphone().id), !stopped);
        }
    }

    #[test]
    fn a_doubt_stays_if_the_audio_services_only_stopped_for_the_first_try() {
        // They started anew for the test of the update, but on the way back from
        // it only one of them stops. What opens then proves nothing.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one_in(&mut system, Slot::Stream, &scratch.file());
        driver_fails(&mut system, false);
        system.failing_after_test = vec!["stop audio"];
        system.stops_halfway = true;
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::Failed);
        assert!(system.attached(&microphone().id).is_empty());
        assert_eq!(system.history[&microphone().id].opened, Some(true));
        assert!(system.said(&because(Kept::NotRestarted)));
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert!(journal.is_in_doubt(&microphone().id), "{:#?}", system.said);
    }

    #[test]
    fn a_microphone_that_got_more_back_than_there_was_is_not_said_to_be_about_to_stop() {
        // The value for voice chats could not be written before the start.
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        with_an_older_one(&mut system, &scratch.file());
        next_failure_costs(&mut system);
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        let mut seen = Seen::default();
        look(&mut system, &mut journal, &mut seen, &microphone().id);
        assert!(!seen.of(&microphone().id).fragile);
        assert_alive(&mut system, "with all of them");
    }

    #[test]
    fn what_a_test_may_have_cost_is_noted_before_anything_else_happens() {
        // The next run finds a microphone nobody can try.
        let mut seen = 0;
        for at in 1.. {
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            with_an_older_one(&mut system, &scratch.file());
            let was_ended = ended(&mut system, at, |system| {
                install(system, &scratch.file(), &plain());
            });
            if !was_ended {
                break;
            }
            if system.tests == 1 {
                seen += 1;
                let journal = Journal::load(&scratch.file()).unwrap().unwrap();
                assert!(journal.is_in_doubt(&microphone().id), "{at}");
            }
        }
        assert!(seen > 0);
    }

    #[test]
    fn what_was_about_to_stop_before_the_installation_does_not_count_after_it() {
        let scratch = Scratch::new();
        let mut system = system(&faults()[0], Windows::AsSeen);
        broken_off(&mut system, &scratch.file());
        assert!(system.opens(&microphone().id));
        without_a_record(&scratch.file());
        next_failure_costs(&mut system);
        // The driver's effect makes way, and every kind of recording opens.
        system.working = vec![(Slot::Mode, EVERY_STREAM.to_vec())];
        assert!(installed(&mut system, &scratch.file(), &plain()));
        let fragile = text::fragile(&microphone().name);
        assert!(!system.said(&fragile), "{:#?}", system.said);
    }

    #[test]
    fn whatever_happens_every_microphone_that_is_not_plainly_good_is_named() {
        // How often each kind of end was seen, or the dice miss some.
        let mut ends = std::collections::BTreeMap::new();
        for history in 1..=HISTORIES {
            let mut dice = Dice(history.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let scratch = Scratch::new();
            let mut system = system(&faults()[0], Windows::AsSeen);
            if dice.once_in(4) {
                without_a_driver_effect(&mut system);
            }
            for run in 1..=1 + dice.below(4) {
                meanwhile(&mut system, &scratch.file(), &mut dice);
                let journal = Journal::load(&scratch.file()).unwrap();
                let removing = dice.once_in(3);
                let microphones = [microphone(), other()];
                let asked = Request {
                    microphone: dice.one_of(&[
                        None,
                        Some(microphones[0].guid()),
                        Some(microphones[1].guid()),
                    ]),
                    slot: dice.one_of(&[
                        None,
                        None,
                        Some(Slot::Stream),
                        Some(Slot::Endpoint),
                        Some(Slot::PreMix),
                    ]),
                    verify: !dice.once_in(5),
                    replace: dice.once_in(2),
                    ..plain()
                };
                let when = format!("history {history}, run {run}, {removing}, {asked:?}");
                let before = system.clone();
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
                    let copy = journal.as_ref();
                    let backup = &scratch.file();
                    assert_all_is_said(&system, &before, backup, copy, &when);
                    assert_the_switch_is_left_alone(&system, &before, copy, &when);
                }
                let before = journal.as_ref();
                assert_no_copy_is_thrown_away(&system, before, &scratch.file(), &when);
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
