//! Installing and uninstalling, as a sequence of steps against the registry
//! and the rest of the system. Both are behind traits, so that the
//! sequence, with its fallbacks and its way back, runs in tests on any
//! platform.
//!
//! Before the first change, installing checks what can be known without
//! one: the library is at hand, the microphone is there, this program may
//! record from it, and what is installed already is neither newer nor just
//! what is asked for. Whatever is wrong with that ends it with everything
//! as it was, the sound included. Only what an earlier run left half done is
//! told first, and its sound started: every answer has to fit that machine
//! too. Nor does a microphone that cannot be recorded from end it where
//! Deinklang's effect is on it, may be the cause, and is replaced here.
//!
//! The last of these checks tries the other kinds of recording as well, and
//! refuses nothing: what does not open now is not held against the new
//! effect ([`selftest::Baseline`]). Otherwise a broken effect of the driver
//! would keep Deinklang from ever being installed or updated, because every
//! slot has the same fault. The rules around it:
//!
//! * If the installed build was tested just now, that test is the
//!   measure, and nothing is tried twice. With --no-verify nothing
//!   is judged, so nothing is measured either.
//! * It says what was so with whatever is on the microphone. With an older
//!   build there, a kind that both refuse is no worse than before, and the
//!   new one stays in the first slot of which that is true. Another slot
//!   might be a cure, but looking for it costs a pause of the sound for each,
//!   in every update, and mostly in vain. So the user is told and can
//!   ask for that with --replace.
//! * With --replace, and where the installed build is replaced because
//!   recordings do not open with it or it was not seen to run, the other
//!   slots are tried first for one in which every kind opens. If there is
//!   none, or the test in one of them leaves open what is wrong, the first is
//!   taken after all that was no worse than before. One that costs raw mode for
//!   certain ([`Judgement::KindLost`]) is only the last resort: also one in
//!   which the test leaves something else open goes before it. No search if it
//!   did not run because audio enhancements are switched off: the slot is not
//!   to blame for that.
//! * Nor is there a search if the test in the first slot that will do leaves
//!   open what is wrong ([`Judgement::GoodEnough`]). The first slot works, and
//!   leaving it can cost it: over a broken effect of the driver in the mode
//!   slot, the stream slot was seen to shut every kind, and the way back to the
//!   endpoint slot did not open one again, because Windows had dropped the
//!   formats it keeps for the microphone and could not find them anew. With a
//!   clear refusal the same happens on the way, but the search goes on to the
//!   slot of the broken effect, takes its place, and so puts it right. That is
//!   also why a refusal of the ordinary recording does not end the search:
//!   turning back there would be too late.
//! * Where an interruption left Deinklang's effect on the microphone, and
//!   where not even an ordinary recording opens with it there, nothing is
//!   measured: what is there is half-done or broken work, and a kind that it
//!   keeps shut may have opened without it. The run that excuses nothing
//!   leaves either a new effect that works or a machine in order, which the
//!   next one can measure.
//! * An installation that is kept although a kind stays shut notes that
//!   down ([`selftest::Reached::StillShut`]), so that the next `install`
//!   finds it in place and does not repair it again. The note is from a time
//!   when the machine was in order, so it stands in for what this run cannot
//!   see ([`Baseline::recall`]). It never goes before what this run did see: a
//!   kind that opened before the first change is not excused, whatever is
//!   noted, and not because audio enhancements are off either. So in the two
//!   cases above the noted kinds are tried for that alone. That one does not
//!   open then proves nothing: the note may be out of date, and what is on
//!   the microphone to blame. For the next run the note holds until the kind
//!   is seen to open with audio enhancements on.
//!
//! Then:
//!
//! 1. Stop the audio services, so that the audio engine lets go of the
//!    library and does not see half an installation.
//! 2. If the effect is installed already, take back what that installation
//!    changed in the registry. Its library and its shared block stay.
//! 3. Create the shared block, copy the library, register its COM class and
//!    the processing object, and set the switch for unsigned effects if the
//!    user asked for it, now or the last time.
//! 4. Attach the object to one slot of the microphone, start the audio
//!    services, and run the self-test. If the audio engine did not run the
//!    object, take the slot back and try the next
//!    ([`crate::plan::order`]). The same if some kind of recording does not
//!    open because Windows could not load or start an effect, unless it is
//!    known not to have opened before, even if the object ran for the
//!    others. If an ordinary one does not open for any other reason, or
//!    delivers too little to tell by, that says nothing certain about the
//!    slot, whatever the others did, and no other one is tried but one that
//!    was good enough already.
//! 5. If the object runs, the installation is whole, and the library and
//!    the block of the one before go.
//! 6. If no slot works, or anything fails on the way, take everything
//!    back. If there was an installation before, attach that one again, by
//!    the same steps 3 and 4. It is only left out if its library or its
//!    microphone is gone, or if an ordinary recording, now that it is
//!    attached, does not open because Windows cannot load or start an
//!    effect. Whatever else is seen or not seen is said and no reason to
//!    give it up. If a step of putting it back fails, that is tried once
//!    more; if it fails again, the work stays unfinished, with everything
//!    that it takes to put it back later.
//!    That its settings do not get into the shared block does not keep it
//!    from coming back: every user can write there, and so could cost the
//!    machine its effect.
//!
//! So there are never two installations in the registry, and between the
//! two there is none: the originals are read when the older one is taken
//! back, and never mistaken for its values.
//!
//! Every registry change goes through the [`Journal`], which writes it to
//! the backup file first. The file is there before the sound stops for the
//! first time and goes after everything else is done; one that is there
//! already is carried on and not removed in between. It says that an
//! installation is whole only while nothing is being done to it, and names
//! one that was to be replaced only while that one can come back. So
//! whatever ends the program half-way, the next one knows that it did:
//! `uninstall` takes back what the file lists, and `install` does the same
//! and goes on from there.
//!
//! Taking back has one rule above the others: the effect is removed whole
//! or not at all. If a value cannot be put back, the microphone may still
//! name the effect, so its registration and its library stay until a later
//! `uninstall` gets everything back. And nothing is called "as it was
//! before" without a look at what the microphone's values hold.
//!
//! How it ended is an [`Outcome`]. That the sound does not run is said
//! before anything else: it is what the user notices, and what has to be
//! put right first.

use std::collections::VecDeque;
use std::io;
use std::path::Path;

use deinklang_service::attach::{Outcome, Reach, Stage};
use deinklang_windows::identity::{
    APO_FLAGS, BLOCK_FILE, COPYRIGHT, FRIENDLY_NAME, IID_AUDIO_PROCESSING_OBJECT, MAJOR_VERSION,
    MINOR_VERSION, guid_string,
};
use deinklang_windows::{Control, Mode};

use crate::chain_settings;
use crate::endpoint::{self, Endpoint, FxState, Presence, Unselected, is_ours, is_registered};
use crate::journal::{self, Backup, Change, Journal, Previous, Undo, Undone};
use crate::names;
use crate::plan::{self, Slot};
use crate::registry::{Registry, Value, same_name};
use crate::replace::{self, PROGRAM, is_newer};
use crate::selftest::{
    self, Baseline, Earlier, Judgement, ModeResult, Reaches, StreamFault, StreamMode, Verdict,
};
use crate::shared_block::NotPrepared;
use crate::text;

/// The machine as installing sees it: the registry and everything else it
/// touches.
pub trait System: Registry {
    /// Stops the Windows audio services, and with them the audio engine.
    /// Stopping what is stopped is not an error.
    fn stop_audio(&mut self) -> io::Result<()>;

    /// Starts them again, and the services that had to stop with them.
    /// Only the audio services themselves count: one of the others that
    /// does not come back is said and passed.
    fn start_audio(&mut self) -> io::Result<()>;

    /// The microphones Windows knows.
    fn endpoints(&mut self) -> io::Result<Vec<Endpoint>>;

    /// Waits until Windows offers the microphone, which takes a while after
    /// the audio services started; not for ever, and then the reason is for
    /// the user.
    fn wait_for_microphone(&mut self, endpoint: &str) -> Result<(), String>;

    /// Records from the microphone for a moment, the way a program does that
    /// asks for this kind of stream, to see whether it opens and delivers. It
    /// has to be there already ([`System::wait_for_microphone`]).
    fn try_microphone(&mut self, endpoint: &str, mode: StreamMode) -> Result<(), StreamFault>;

    /// The build of the library there is to install, or why there is none.
    fn library(&self) -> Result<u64, String>;

    /// Copies the library to where the audio engine can load it and
    /// returns that path.
    fn install_library(&mut self) -> io::Result<String>;

    /// Whether there is one of these copies at this path. Anything that lies
    /// elsewhere is not ours to register.
    fn has_library(&self, path: &str) -> io::Result<bool>;

    /// Removes the copies of every build but the one at the path `keep`; a
    /// missing one is not an error.
    fn remove_libraries(&mut self, keep: Option<&str>) -> io::Result<()>;

    /// What the shared block in the file of this name holds; none if there
    /// is none, or none this program can read.
    fn read_block(&self, file: &str) -> Option<Control>;

    /// The mode in the shared block in the file of this name. Known for some
    /// blocks whose settings this program cannot read.
    fn read_mode(&self, file: &str) -> Option<Mode>;

    /// Creates the shared block of this version ([`BLOCK_FILE`]) if there is
    /// none, and writes this into it. The error says whether it is in there
    /// all the same.
    fn prepare_block(&mut self, control: &Control) -> Result<(), NotPrepared>;

    /// Removes the shared blocks of every version but the file named
    /// `keep`; a missing one is not an error.
    fn remove_blocks(&mut self, keep: Option<&str>) -> io::Result<()>;

    /// Opens the microphone in every kind of stream and reports whether the
    /// object ran, going by the shared block in the file named `block`.
    /// Waits for the microphone first ([`System::wait_for_microphone`]).
    /// Fails if that cannot be watched.
    fn self_test(&mut self, endpoint: &str, block: &str) -> io::Result<Vec<ModeResult>>;

    /// Notes how far the work is.
    fn stage(&mut self, stage: Stage);

    /// Tells the user, and the log file, what is going on.
    fn say(&mut self, line: &str);

    /// Puts what the log file has been told on the disk, for when the power
    /// fails.
    fn keep_log(&mut self);
}

/// What the user asked for.
#[derive(Clone, Debug)]
pub struct Request<'a> {
    /// The microphone, as the user put it ([`endpoint::select`]). None for
    /// the one the effect is on already.
    pub microphone: Option<&'a str>,
    /// Set the switch that lets the audio engine load unsigned effects.
    pub allow_unsigned: bool,
    /// The mode the object starts in. None for the one it is in already
    /// (the voice chain, if that is not known), and for the probe where
    /// there is none yet.
    pub mode: Option<Mode>,
    /// Use this slot and no other.
    pub slot: Option<Slot>,
    /// Run the self-test and act on it. Without it the first slot stays
    /// whatever happens, for machines that want a reboot in between.
    pub verify: bool,
    /// Install anew even if everything is in place.
    pub replace: bool,
    /// Also in the place of a newer version.
    pub downgrade: bool,
}

/// The values that register the library as a COM class and as an audio
/// processing object: key, value name ("" is the default value), value.
///
/// The second group is what `RegisterAPO` writes from `APO_REG_PROPERTIES`;
/// the names and types are those of Microsoft's INF sample ("Implementing
/// Audio Processing Objects" on Learn). The audio engine skips an object
/// whose key lacks any of them, without an error.
pub fn registration(library: &str) -> Vec<(String, &'static str, Value)> {
    let apo = |name: &'static str, value: Value| (names::apo_key(), name, value);
    vec![
        (names::class_key(), "", Value::string(FRIENDLY_NAME)),
        (names::server_key(), "", Value::string(library)),
        // Any thread may call the object.
        (names::server_key(), "ThreadingModel", Value::string("Both")),
        apo("FriendlyName", Value::string(FRIENDLY_NAME)),
        apo("Copyright", Value::string(COPYRIGHT)),
        apo("MajorVersion", Value::dword(MAJOR_VERSION)),
        apo("MinorVersion", Value::dword(MINOR_VERSION)),
        apo("Flags", Value::dword(APO_FLAGS)),
        apo("MinInputConnections", Value::dword(1)),
        apo("MaxInputConnections", Value::dword(1)),
        apo("MinOutputConnections", Value::dword(1)),
        apo("MaxOutputConnections", Value::dword(1)),
        apo("MaxInstances", Value::dword(u32::MAX)),
        apo("NumAPOInterfaces", Value::dword(1)),
        apo(
            "APOInterface0",
            Value::string(&guid_string(IID_AUDIO_PROCESSING_OBJECT)),
        ),
    ]
}

/// Removes every trace of the object's class identifier that no backup
/// accounts for: effect values on any microphone that name it, and its two
/// registrations. A dangling identifier would make Windows fail to start
/// the microphone's effects and, after ten failures, switch them off.
pub fn sweep(registry: &mut dyn Registry) -> io::Result<Vec<String>> {
    let mut notes = sweep_effects(registry, &[])?;
    for key in [names::apo_key(), names::class_key()] {
        if registry.key_exists(&key)? {
            registry.delete_key(&key)?;
            notes.push(format!("Removed a leftover of Deinklang: {key}"));
        }
    }
    // The library may go next, and nothing on the disk may still name it.
    registry.flush()?;
    Ok(notes)
}

/// The first half of [`sweep`]: the effect values. Those in `recorded` are
/// left alone, because their originals are still to be put back.
fn sweep_effects(registry: &mut dyn Registry, recorded: &[Change]) -> io::Result<Vec<String>> {
    let mut notes = Vec::new();
    for endpoint in registry.subkeys(names::CAPTURE)? {
        let key = names::fx_key(&endpoint);
        for (name, value) in registry.values(&key)? {
            let known = recorded
                .iter()
                .any(|change| same_name(&change.key, &key) && same_name(&change.name, &name));
            if !known && value.as_string().is_some_and(|class| is_ours(&class)) {
                registry.delete_value(&key, &name)?;
                notes.push(format!(r"Removed a leftover of Deinklang: {key}\{name}"));
            }
        }
    }
    Ok(notes)
}

/// Everything the checks before the first change found, and the backup that
/// says from here on that something is under way.
struct Ready {
    journal: Journal,
    /// Whether the backup is that of an earlier installation, whose changes
    /// have to be taken back first.
    found: bool,
    /// The slot of that one, if it was whole.
    whole: Option<String>,
    job: Job,
    /// What the shared block of the earlier installation held.
    before: Option<Control>,
    /// Whether an ordinary recording opened before the first change, or was
    /// not tried.
    opened: bool,
    /// Whether the other kinds were tried then.
    measured: bool,
    /// Whether the microphone's effects were switched off then.
    off: bool,
}

/// One installation to bring about.
struct Job {
    /// The microphone, as the audio API names it, and for the user.
    endpoint: String,
    endpoint_name: String,
    /// The slot to use and no other.
    only: Option<Slot>,
    /// The slot to try first.
    first: Option<Slot>,
    unsigned: bool,
    verify: bool,
    /// What is known of the other kinds of recording from before the first
    /// change.
    baseline: Baseline,
    /// Whether to look for a slot in which every kind opens before one is
    /// taken that is only no worse than before.
    thorough: bool,
    /// What the shared block is to hold; none to leave it alone.
    control: Option<Control>,
    /// The library that is there already, for an installation that is put
    /// back. Only the proof that it keeps the microphone shut speaks against
    /// it. None to install the one at hand.
    previous: Option<Previous>,
}

/// Why the installation did not begin: the outcome, and the reason in
/// words.
type Refusal = (Outcome, String);

fn failed(reason: String) -> Refusal {
    (Outcome::Failed, reason)
}

/// The earlier installation, if there is one.
fn found(backup: io::Result<Option<Journal>>) -> Result<Option<Journal>, Refusal> {
    backup.map_err(|error| {
        (
            Outcome::Unreadable,
            format!(
                "There is a backup of an earlier installation that cannot be read: {} {}",
                text::reason(&error),
                text::WITHOUT_SOUND
            ),
        )
    })
}

/// Refuses to put an older effect in the place of a newer one.
fn not_older(there: &Backup) -> Result<(), Refusal> {
    let previous = there.previous.as_ref();
    let programs = [
        there.program.as_deref(),
        previous.and_then(|previous| previous.program.as_deref()),
    ];
    match programs
        .into_iter()
        .flatten()
        .find(|program| is_newer(program, PROGRAM))
    {
        Some(program) => Err((
            Outcome::NewerInstalled,
            text::newer_installed(program, PROGRAM, there.slot.is_some()),
        )),
        None => Ok(()),
    }
}

/// The microphone to install on: the one the user names, or else the one
/// the effect is on already.
fn choose(
    system: &mut dyn System,
    request: &Request,
    there: Option<&Backup>,
) -> Result<Endpoint, Refusal> {
    let list = |system: &mut dyn System| {
        system.endpoints().map_err(|error| {
            failed(format!(
                "Cannot list the microphones: {error}. {}",
                text::WITHOUT_SOUND
            ))
        })
    };
    let mut endpoints = list(system)?;
    let wanted = match (request.microphone, there) {
        (Some(wanted), _) => wanted,
        (None, Some(there)) => there.endpoint_guid(),
        (None, None) => {
            return Err((
                Outcome::NoSuchMicrophone,
                text::NO_MICROPHONE_NAMED.to_owned(),
            ));
        }
    };
    // After an interruption the sound was started just now.
    if there.is_some_and(|there| there.slot.is_none())
        && let Ok(found) = endpoint::find(&endpoints, wanted)
        && found.presence != Presence::Active
    {
        // If that is in vain, the list says what the microphone is.
        let _ = system.wait_for_microphone(&found.id);
        endpoints = list(system)?;
    }
    let endpoint =
        endpoint::select(&endpoints, wanted).map_err(|refused| match (refused, there) {
            (Unselected::NotActive(reason), _) => (Outcome::MicrophoneUnavailable, reason),
            (Unselected::Unknown(_), Some(there)) if request.microphone.is_none() => (
                Outcome::NoSuchMicrophone,
                text::microphone_gone(&there.endpoint_name),
            ),
            (Unselected::Unknown(reason), _) => (Outcome::NoSuchMicrophone, reason),
        })?;
    if !is_registered(system, endpoint.guid()).map_err(unreadable)? {
        return Err(failed(format!(
            r"The registry has no key for {} where Windows keeps its microphones ({}\{}). \
              Without it there is nothing to attach the effect to.",
            endpoint.name,
            names::CAPTURE,
            endpoint.guid()
        )));
    }
    Ok(endpoint.clone())
}

fn unreadable(error: io::Error) -> Refusal {
    failed(format!("Cannot read the registry: {error}."))
}

/// An ordinary recording, once the microphone is there: right after the
/// audio services started it may not be, and that is nobody's fault.
fn try_recording(system: &mut dyn System, endpoint: &str) -> Result<(), StreamFault> {
    system
        .wait_for_microphone(endpoint)
        .map_err(StreamFault::Unavailable)?;
    system.try_microphone(endpoint, StreamMode::Default)
}

/// Tries the other kinds of recording, once an ordinary one was tried, and
/// says which do not open or hardly deliver. The sound runs all the while.
fn measure(system: &mut dyn System, endpoint: &Endpoint) -> Result<Baseline, Refusal> {
    let mut baseline = Baseline::default();
    let mut failed = Vec::new();
    for mode in &StreamMode::ALL[1..] {
        let earlier = match system.try_microphone(&endpoint.id, *mode) {
            Ok(()) => Earlier::Opened,
            Err(fault) => {
                let verdict = Verdict::from(fault);
                let earlier = Earlier::of(&verdict);
                if verdict != Verdict::NotOffered {
                    failed.push(ModeResult {
                        mode: *mode,
                        verdict,
                    });
                }
                earlier
            }
        };
        baseline.note(*mode, earlier);
    }
    for line in selftest::table(&failed) {
        system.say(&line);
    }
    let shut = baseline.shut();
    if !shut.is_empty() {
        let state = FxState::read(system, endpoint.guid()).map_err(unreadable)?;
        system.say(&text::shut_from_the_start(&shut, state.names_ours()));
    }
    let mut unheard: Vec<_> = failed.iter().map(|result| result.mode).collect();
    unheard.retain(|mode| !shut.contains(mode));
    if !unheard.is_empty() {
        system.say(&text::unheard_from_the_start(&unheard));
    }
    Ok(baseline)
}

/// Refuses if the microphone cannot be recorded from: then nothing could be
/// tested on it. Unless Deinklang's effect is on it and may be what keeps it
/// from opening: a new installation is what repairs that. If a replacement
/// left it there and the older installation can come back, that goes for
/// whatever the microphone runs into, as long as Windows offers it at all.
/// Not if it is the older one that is on it: that is what would come back.
/// Returns whether it opened.
fn can_be_tested(
    system: &mut dyn System,
    endpoint: &Endpoint,
    there: Option<&Backup>,
) -> Result<bool, Refusal> {
    let name = &endpoint.name;
    let offered = system.wait_for_microphone(&endpoint.id);
    let away = offered.is_err();
    let tried = offered
        .map_err(StreamFault::Unavailable)
        .and_then(|()| system.try_microphone(&endpoint.id, StreamMode::Default));
    let Err(fault) = tried else {
        return Ok(true);
    };
    let state = FxState::read(system, endpoint.guid()).map_err(unreadable)?;
    let ours = state.names_ours();
    let keeps_older = there.is_some_and(Backup::keeps_older);
    let older_is_on = there.is_some_and(|there| older_is_on(there, endpoint, &state));
    let certain = matches!(fault, StreamFault::Refused(_));
    // `uninstall` would cost the older one.
    let silent_since = if there.is_some() && !keeps_older {
        text::SILENT_SINCE
    } else {
        ""
    };
    let (outcome, what, reason, helps) = match fault {
        StreamFault::Refused(reason) | StreamFault::Unclear(reason) if ours => {
            system.say(&text::shut_before(name, certain, &reason));
            return Ok(false);
        }
        StreamFault::Denied(reason) | StreamFault::Unavailable(reason)
            if ours && keeps_older && !older_is_on && !away =>
        {
            system.say(&text::blocked_by_the_unfinished(name, &reason));
            return Ok(false);
        }
        StreamFault::Denied(reason) => (
            Outcome::MicrophoneDenied,
            "recorded from",
            reason,
            silent_since,
        ),
        StreamFault::Refused(reason) => (
            Outcome::MicrophoneUnavailable,
            "tested",
            reason,
            text::SHUT_BY_ANOTHER,
        ),
        StreamFault::Unavailable(reason)
        | StreamFault::Unclear(reason)
        | StreamFault::NotOffered(reason) => (
            Outcome::MicrophoneUnavailable,
            "tested",
            reason,
            silent_since,
        ),
    };
    Err((
        outcome,
        format!("{name} cannot be {what}: {reason}.{helps}"),
    ))
}

/// Whether what a replacement that did not finish left on the microphone is
/// the installation it was to replace, not taken off yet or back again.
fn older_is_on(there: &Backup, endpoint: &Endpoint, state: &FxState) -> bool {
    there.previous.as_ref().is_some_and(|previous| {
        previous.library == there.library
            && same_name(&previous.endpoint, &endpoint.id)
            && Slot::from_name(&previous.slot).is_none_or(|slot| slot.holds_ours(state))
    })
}

/// Why the installation that is there is replaced, or the refusal if there
/// is nothing to do: everything is in place, and the audio engine runs it.
/// Then what an older build left behind goes, which needs no pause of the
/// sound: it was in use when it was to be removed, or that was interrupted.
/// `opened` is whether an ordinary recording opens with it. With the reason
/// comes what the test showed, if there was one. What it noted as shut and
/// opens now is struck from the note.
fn replacing(
    system: &mut dyn System,
    journal: &mut Journal,
    request: &Request,
    endpoint: &Endpoint,
    build: u64,
    block: Option<&Control>,
    opened: bool,
) -> Result<(String, Option<Vec<ModeResult>>), Refusal> {
    let there = &journal.backup;
    let untested = |reason: String| Ok((reason, None));
    let reason =
        replace::why_replace(system, there, request, endpoint, build, block).map_err(unreadable)?;
    if let Some(reason) = reason {
        return untested(reason);
    }
    if !opened {
        return untested("an ordinary recording does not open with it".to_owned());
    }
    let state = FxState::read(system, endpoint.guid()).map_err(unreadable)?;
    // What a test sees goes before what the switch says: the endpoint slot
    // may run in spite of it, and then there is nothing to repair.
    let off = state.effects_disabled();
    let switched_off = || "audio enhancements are switched off for the microphone".to_owned();
    if off && !request.verify {
        return untested(switched_off());
    }
    if request.verify {
        system.say(text::testing(off));
        system.stage(Stage::Testing);
        let results = match system.self_test(&endpoint.id, there.block_file()) {
            Ok(results) => results,
            Err(error) => return untested(format!("it cannot be tested ({error})")),
        };
        for line in selftest::table(&results) {
            system.say(&line);
        }
        let noted = there.reaches;
        let known = Baseline::kept_with(noted);
        let judged = selftest::judge(&results, &known);
        let reason = match judged {
            Judgement::Loaded => None,
            Judgement::NoWorse | Judgement::KindLost | Judgement::GoodEnough => {
                let shut = Reaches::of(&results, &known).still_shut();
                if !shut.is_empty() {
                    let others = OtherSlots::not_tried(judged);
                    system.say(&text::kept_though_shut(&shut, others));
                }
                None
            }
            Judgement::LocksOut => Some("with it some recordings do not open".to_owned()),
            Judgement::NotLoaded if off => Some(switched_off()),
            Judgement::NotLoaded => Some("the audio engine does not run it".to_owned()),
            Judgement::Untestable | Judgement::Unclear => {
                return Err((
                    Outcome::MicrophoneUnavailable,
                    format!(
                        "{} cannot be tested at the moment, so it is not known whether the \
                         effect works.",
                        endpoint.name
                    ),
                ));
            }
        };
        if let Some(reason) = reason {
            return Ok((reason, Some(results)));
        }
        // With the effects switched off that it opens says nothing.
        if let Some(noted) = noted
            && !off
            && let Err(error) = journal.note_reaches(noted.updated(&results))
        {
            system.say(&format!("What opens now could not be noted: {error}."));
        }
    }
    if off {
        system.say(text::ENHANCEMENTS_OFF_BUT_RUNS);
    }
    tidy(system, &journal.backup);
    Err((Outcome::AlreadyThere, text::ALREADY_THERE.to_owned()))
}

/// Says that an earlier run was interrupted, and starts the sound, which
/// that may have left stopped: without it no microphone can be found or
/// tried, and whatever the checks come to, the user needs it.
fn after_an_interruption(system: &mut dyn System) -> Result<(), Refusal> {
    system.say(text::GOING_ON);
    if start_audio(system) {
        Ok(())
    } else {
        Err((
            Outcome::SoundNotStarted,
            "Without them nothing can be installed.".to_owned(),
        ))
    }
}

/// Checks everything that can be known without a change to the machine,
/// and starts the backup, or notes in the one that is `there` that the
/// installation it tells of is being replaced. The sound runs all the
/// while.
fn prepare(
    system: &mut dyn System,
    backup: &Path,
    mut there: Option<Journal>,
    request: &Request,
) -> Result<Ready, Refusal> {
    let build = system
        .library()
        .map_err(|reason| (Outcome::PartMissing, reason))?;
    if let Some(journal) = &there
        && !request.downgrade
    {
        not_older(&journal.backup)?;
    }
    let there_already = there.as_ref().map(|journal| &journal.backup);
    let endpoint = choose(system, request, there_already)?;
    let opened = !request.verify || can_be_tested(system, &endpoint, there_already)?;

    let before = block_before(system, there_already);
    // A block without an installation is a leftover: its settings are as
    // good as any, but nobody chose a mode for this one.
    let known = there_already.and_then(|there| mode_before(system, there));
    let first = there_already.is_none_or(|there| there.slot.is_none() && there.previous.is_none());
    let control = Control {
        // Somebody whose microphone works must not find it 12 dB quieter
        // after an update, so the probe is only for the first time.
        mode: request
            .mode
            .or(known)
            .unwrap_or(if first { Mode::Probe } else { Mode::Chain }),
        original: false,
        settings: match before {
            Some(before) => before.settings,
            None => chain_settings(None).map_err(failed)?,
        },
    };
    let mut job = Job {
        endpoint: endpoint.id.clone(),
        endpoint_name: endpoint.name.clone(),
        only: request.slot,
        first: None,
        unsigned: request.allow_unsigned,
        verify: request.verify,
        baseline: Baseline::default(),
        thorough: request.replace || !opened,
        control: Some(control),
        previous: None,
    };

    let whole = there_already.and_then(|there| there.slot.clone());
    let unfinished = there_already.is_some() && whole.is_none();
    let mut tested = None;
    let mut because = String::new();
    let state = FxState::read(system, endpoint.guid()).map_err(unreadable)?;
    let off = state.effects_disabled();
    // What an interruption left there may itself keep a kind shut.
    let left_behind = unfinished && state.names_ours();
    if let Some(journal) = &mut there {
        (because, tested) = replacing(
            system,
            journal,
            request,
            &endpoint,
            build,
            before.as_ref(),
            opened,
        )?;
    }
    // If it only does not run because the effects are switched off, the slot
    // is not to blame.
    job.thorough |= tested
        .as_ref()
        .is_some_and(|results| !off || selftest::loaded(results));
    let measured = request.verify && !left_behind && opened;
    if measured {
        job.baseline = match &tested {
            Some(results) => Baseline::of(results),
            None => measure(system, &endpoint)?,
        };
        if Slot::PreMix.holds_ours(&state) {
            job.baseline.doubt_what_is_not_offered();
        }
    }
    if let Some(journal) = &mut there {
        job.unsigned |= journal.backup.sets_switch();
        journal
            .supersede(known.map(Mode::name))
            .map_err(|error| failed(text::not_updated(&error)))?;
        if let Some(previous) = &journal.backup.previous {
            system.say(&format!(
                "Installed on {} now: {}. In its place comes {}, because {because}.",
                previous.endpoint_name,
                replace::described(previous.program.as_deref(), previous.build.as_deref()),
                replace::described(Some(PROGRAM), Some(&replace::build_name(build))),
            ));
            if before.is_none() {
                system.say(text::SETTINGS_LOST);
                if known.or(request.mode).is_none() {
                    system.say(text::MODE_LOST);
                }
            }
            job.unsigned |= previous.unsigned;
            if same_name(&previous.endpoint, &endpoint.id) {
                job.first = Slot::from_name(&previous.slot);
                if request.verify {
                    // The note may be out of date. What opens even now is not
                    // excused by it.
                    if !measured {
                        for mode in previous.reaches.unwrap_or_default().still_shut() {
                            if system.try_microphone(&endpoint.id, mode).is_ok() {
                                job.baseline.note(mode, Earlier::Opened);
                            }
                        }
                    }
                    let noted = job.baseline.recall(previous.reaches);
                    if !noted.is_empty() {
                        system.say(&text::known_to_be_shut(&noted));
                    }
                }
            }
        }
    }
    let found = there.is_some();
    let journal = match there {
        Some(journal) => journal,
        None => {
            let original = FxState::read(system, endpoint.guid()).map_err(unreadable)?;
            let enhancements = original.get(names::DISABLE_EFFECTS);
            Journal::create(backup, &endpoint.id, &endpoint.name, enhancements).map_err(
                |error| {
                    failed(format!(
                        "Cannot write the backup to {}: {error}.",
                        backup.display()
                    ))
                },
            )?
        }
    };
    Ok(Ready {
        journal,
        found,
        whole,
        job,
        before,
        opened,
        measured,
        off,
    })
}

/// The files of the shared blocks the effect may have worked with so far,
/// the latest first. The backup only names a new one once that is written
/// ([`attach`]), so one that an earlier way back left behind is not among
/// them.
fn blocks_of(there: &Backup) -> impl Iterator<Item = &str> {
    let previous = there.previous.as_ref();
    [
        Some(there.block_file()),
        previous.map(|previous| previous.block.as_str()),
    ]
    .into_iter()
    .flatten()
}

/// What the shared block holds that the effect has worked with so far, if
/// this program can read it.
fn block_before(system: &dyn System, there: Option<&Backup>) -> Option<Control> {
    match there {
        Some(there) => blocks_of(there).find_map(|file| system.read_block(file)),
        None => system.read_block(BLOCK_FILE),
    }
}

/// The mode the effect has worked in so far, if that much is known: more
/// blocks give it away than can be read, and a replacement that was
/// interrupted has noted it down.
fn mode_before(system: &dyn System, there: &Backup) -> Option<Mode> {
    let noted = || Mode::from_name(there.previous.as_ref()?.mode.as_deref()?);
    blocks_of(there)
        .find_map(|file| system.read_mode(file))
        .or_else(noted)
}

/// Attaches the object to the microphone, in the place of an installation
/// that is there. In the end either this one is installed, or the one
/// before is again, or the microphone is as it was without either, and the
/// outcome says which; or something could not be put back, and it says
/// that.
pub fn install(system: &mut dyn System, backup: &Path, request: &Request) -> Outcome {
    system.stage(Stage::Preparing);
    let there = match found(Journal::load(backup)) {
        Ok(there) => there,
        Err((outcome, reason)) => {
            system.say(&format!("{reason} Nothing was changed."));
            return outcome;
        }
    };
    let unfinished = there
        .as_ref()
        .is_some_and(|journal| journal.backup.slot.is_none());
    let older_kept = there
        .as_ref()
        .is_some_and(|journal| journal.backup.keeps_older());
    let begun = if unfinished {
        after_an_interruption(system)
    } else {
        Ok(())
    };
    let Ready {
        mut journal,
        found,
        whole,
        job,
        before,
        opened,
        measured,
        off,
    } = match begun.and_then(|()| prepare(system, backup, there, request)) {
        Ok(ready) => ready,
        Err((outcome, reason)) => {
            let machine = if unfinished {
                text::still_unfinished(older_kept)
            } else if outcome == Outcome::AlreadyThere {
                text::INSTALLATION_KEPT.to_owned()
            } else {
                "Nothing was changed.".to_owned()
            };
            system.say(&format!("{reason} {machine}"));
            return outcome;
        }
    };
    system.say(&format!(
        "Installing on {} {}.",
        job.endpoint_name,
        journal::guid_of(&job.endpoint)
    ));
    system.say(&text::keep_open(journal.backup.keeps_older()));

    let stopped = system.stop_audio();
    if found {
        if let Err(error) = stopped {
            return leave_as_it_is(system, journal, whole, &error);
        }
        system.say(&format!(
            "Taking back what the installation on {} changed.",
            journal.backup.endpoint_name
        ));
        if !take_back(system, &mut journal, Undo::Untouched) {
            return left_incomplete(system, &journal);
        }
    }

    let mut original = None;
    let mut ran = false;
    let attempt = stopped.and_then(|()| attach(system, &mut journal, &job, &mut original));
    let ended = match attempt {
        Ok(Attempt::Installed { slot, others, .. }) => {
            tidy(system, &journal.backup);
            system.say(&format!("Installed as {}.", slot.title()));
            system.say(slot.limits());
            if let Some(control) = job.control {
                system.say(text::after_install(control.mode));
            }
            let reaches = journal.backup.reaches;
            let shut = reaches.unwrap_or_default().still_shut();
            if let Some(others) = others {
                if shut.is_empty() {
                    system.say(text::other_slots(others));
                } else {
                    system.say(&text::kept_though_shut(&shut, others));
                }
            }
            return Outcome::Done {
                reach: reaches.map_or(Reach::NotEvery, |reaches| reaches.reach()),
                tested: request.verify,
            };
        }
        Ok(Attempt::NotLoaded { locks_out, waited }) => {
            ran = locks_out || waited;
            if waited {
                system.say(text::NOT_ANY_MORE);
            } else {
                system.say(text::no_slot(ran, job.only.is_some()));
                if ran && !measured {
                    system.say(text::NOT_MEASURED);
                } else if ran && off {
                    system.say(text::MEASURED_WHILE_OFF);
                }
            }
            Outcome::NothingLoaded {
                consent: switch_is_set(system),
            }
        }
        Ok(Attempt::Untestable) => {
            system.say(text::UNTESTABLE);
            Outcome::MicrophoneUnavailable
        }
        Ok(Attempt::Unclear { ran }) => {
            system.say(&text::unclear(switch_is_set(system), opened, ran));
            Outcome::MicrophoneUnavailable
        }
        Err(error) => {
            system.say(&format!("The installation failed: {error}"));
            Outcome::Failed
        }
    };

    let replaced = journal.backup.previous.is_some();
    if replaced {
        match go_back(
            system,
            &mut journal,
            before,
            &job,
            &mut original,
            ended,
            (off, unfinished),
        ) {
            Ok(outcome) => return outcome,
            Err(older_ran) => ran |= older_ran,
        }
    }
    let back = roll_back(system, journal, original.as_ref(), replaced);
    if let Outcome::NothingLoaded { consent } = ended
        && !ran
    {
        system.say(text::nothing_loaded(consent));
    }
    back.unwrap_or(ended)
}

/// The audio services did not stop, so nothing of the installation that is
/// there was touched: it is whole, if it was before.
fn leave_as_it_is(
    system: &mut dyn System,
    mut journal: Journal,
    whole: Option<String>,
    error: &io::Error,
) -> Outcome {
    let older_kept = journal.backup.keeps_older();
    system.say(&format!("Stopping the audio services failed: {error}"));
    let started = start_audio(system);
    match whole.map(|slot| journal.finish(system, &slot)) {
        Some(Ok(())) => system.say("Nothing was changed."),
        Some(Err(error)) => system.say(&text::not_updated(&error)),
        None => system.say(&text::unfinished(older_kept)),
    }
    if started {
        Outcome::Failed
    } else {
        Outcome::SoundNotStarted
    }
}

/// What came of putting the installation before back.
enum Back {
    /// `settings` is whether it has its mode and its settings again.
    InPlace { settings: Result<(), NotPrepared> },
    /// Windows cannot load or start an effect for an ordinary recording with
    /// it. It is off the microphone again. `ran` is whether it ran for other
    /// kinds all the same.
    Shut { ran: bool },
    /// Its library or its microphone is gone, or this program does not know
    /// its slot.
    Nowhere,
    /// Something of the new one could not be taken back first.
    Incomplete,
}

/// Puts back the installation that was to be replaced, whose library and
/// block are still there. `tried` is the job of the new one, and `ended` what
/// came of it; `off` is whether audio enhancements were switched off before,
/// and `unfinished` whether a run was interrupted that may have switched them
/// on. An error if the one before is not to be had either; then there is only
/// taking everything back, and it says whether that one was seen to run.
fn go_back(
    system: &mut dyn System,
    journal: &mut Journal,
    before: Option<Control>,
    tried: &Job,
    original: &mut Option<FxState>,
    ended: Outcome,
    (off, unfinished): (bool, bool),
) -> Result<Outcome, bool> {
    let mut back = put_back(system, journal, before, tried, original);
    if let Err(error) = &back {
        // A file that is in use for a moment must not cost an installation.
        system.say(&format!(
            "Putting it back failed: {error}. This is tried once more."
        ));
        back = put_back(system, journal, before, tried, original);
    }
    match back {
        Ok(Back::InPlace { settings }) => {
            tidy(system, &journal.backup);
            // Not where it failed: that try may not have been the last, and
            // the effect may not have stayed.
            if let Err(why) = settings {
                system.say(&match why {
                    NotPrepared::NotWritten(error) => text::settings_not_put_back(&error),
                    NotPrepared::NotOnTheDisk(error) => text::settings_not_on_the_disk(&error),
                });
            }
            // Only now is it known in every case what was there before.
            if off || unfinished && original.as_ref().is_some_and(FxState::effects_disabled) {
                system.say(text::BACK_WITH_ENHANCEMENTS);
            }
            // Why is said already, and is not always that it did not run.
            system.say(text::came_to(Outcome::WentBack));
            Ok(match ended {
                // Nothing certain speaks against the new one.
                Outcome::MicrophoneUnavailable => ended,
                _ => Outcome::WentBack,
            })
        }
        Ok(Back::Shut { ran }) => {
            system.say(text::BACK_SHUT);
            Err(ran)
        }
        Ok(Back::Nowhere) => {
            system.say(text::NO_WAY_BACK);
            Err(false)
        }
        Ok(Back::Incomplete) => Ok(left_incomplete(system, journal)),
        Err(error) => {
            system.say(&format!("Putting it back failed again: {error}."));
            Ok(leave_unfinished(system, journal))
        }
    }
}

/// One try of [`go_back`]. After an error the next one, or
/// [`leave_unfinished`], begins with taking back what this one did.
fn put_back(
    system: &mut dyn System,
    journal: &mut Journal,
    before: Option<Control>,
    tried: &Job,
    original: &mut Option<FxState>,
) -> io::Result<Back> {
    system.stage(Stage::PuttingBack);
    let Some(job) = way_back(system, journal, before, tried)? else {
        return Ok(Back::Nowhere);
    };
    system.say(&format!(
        "Putting the effect that was there before back on {}.",
        job.endpoint_name
    ));
    system.stop_audio()?;
    if !take_back(system, journal, Undo::Everything) {
        return Ok(Back::Incomplete);
    }
    Ok(match attach(system, journal, &job, original)? {
        Attempt::Installed { settings, .. } => Back::InPlace { settings },
        other => Back::Shut {
            ran: matches!(
                other,
                Attempt::NotLoaded {
                    locks_out: true,
                    ..
                }
            ),
        },
    })
}

/// The installation before could not be put back, but it is not given up
/// either: the microphone gets its own effects back, and the files and the
/// backup stay, from which the next `install` can put it back.
fn leave_unfinished(system: &mut dyn System, journal: &mut Journal) -> Outcome {
    if !detach(system, journal) {
        return left_incomplete(system, journal);
    }
    let started = start_audio(system);
    system.say(text::NOT_PUT_BACK);
    if started {
        Outcome::Failed
    } else {
        Outcome::SoundNotStarted
    }
}

/// How to put back the installation that is being replaced, if everything
/// for it is still there. `before` is what its shared block held.
fn way_back(
    system: &dyn System,
    journal: &Journal,
    before: Option<Control>,
    tried: &Job,
) -> io::Result<Option<Job>> {
    let known = journal.backup.previous.clone().and_then(|previous| {
        let slot = Slot::from_name(&previous.slot)?;
        Some((slot, previous.library.clone()?, previous))
    });
    let Some((slot, library, previous)) = known else {
        return Ok(None);
    };
    let guid = journal::guid_of(&previous.endpoint);
    if !system.has_library(&library)? || !is_registered(system, guid)? {
        return Ok(None);
    }
    let mode = previous.mode.as_deref().and_then(Mode::from_name);
    // The block of another version was not touched.
    let control = (previous.block == BLOCK_FILE)
        .then_some(before)
        .flatten()
        .map(|before| Control {
            mode: mode.unwrap_or(before.mode),
            ..before
        });
    // What was measured on another microphone says nothing about this one,
    // but what it noted itself does.
    let baseline = if same_name(&previous.endpoint, &tried.endpoint) {
        tried.baseline
    } else {
        Baseline::kept_with(previous.reaches)
    };
    Ok(Some(Job {
        endpoint: previous.endpoint.clone(),
        endpoint_name: previous.endpoint_name.clone(),
        only: Some(slot),
        first: None,
        unsigned: previous.unsigned,
        verify: true,
        baseline,
        thorough: false,
        control,
        previous: Some(previous),
    }))
}

/// Removes the libraries and blocks of other builds than the installation
/// `there`, which is whole. One that Windows does not let go of does no
/// harm.
fn tidy(system: &mut dyn System, there: &Backup) {
    let libraries = system.remove_libraries(there.library.as_deref());
    let blocks = system.remove_blocks(Some(there.block_file()));
    for (what, removed) in [("library", libraries), ("shared block", blocks)] {
        if let Err(error) = removed {
            system.say(&text::other_file_stays(what, &error));
        }
    }
}

/// Whether the audio engine is let load effects that are not signed.
pub fn switch_is_set(system: &dyn System) -> bool {
    let value = system.get(names::AUDIO, names::SWITCH).ok().flatten();
    value.and_then(|value| value.as_dword()) == Some(1)
}

/// Puts the value that switches the microphone's effects off back to what
/// it held before the installation (`before`), if the effects were on then
/// and are off now. Returns whether there was something to put back.
///
/// Windows sets the value by itself once an effect failed to start ten
/// times (Learn, "Implementing Audio Processing Objects", section
/// "Troubleshooting APO Load Failures"), and names an effect that is not
/// signed as a reason. Trying slot after slot is how an installation gets
/// there. Left as it is, the value would keep the next slot from loading
/// and the driver's own effects from coming back.
fn restore_enhancements(
    system: &mut dyn System,
    effects: &str,
    before: Option<&Value>,
) -> io::Result<bool> {
    let off = |value: Option<&Value>| value.is_some_and(|value| value.as_dword() != Some(0));
    let now = system.get(effects, names::DISABLE_EFFECTS)?;
    if off(before) || !off(now.as_ref()) {
        return Ok(false);
    }
    match before {
        Some(value) => system.set(effects, names::DISABLE_EFFECTS, value)?,
        None => system.delete_value(effects, names::DISABLE_EFFECTS)?,
    }
    system.say(text::ENHANCEMENTS_RESTORED);
    Ok(true)
}

/// What came of trying the slots.
enum Attempt {
    /// `settings` is an error only for an installation that is put back: it
    /// is there although they are not, or not safely, in its shared block.
    /// `others` is none if nothing speaks against the slot and no search was
    /// asked for.
    Installed {
        slot: Slot,
        others: Option<OtherSlots>,
        settings: Result<(), NotPrepared>,
    },
    /// No slot works. The audio services are stopped. `locks_out` is whether
    /// the object ran in one, but some kind of recording did not open there;
    /// `waited` is whether one was good enough until the search came back to it.
    NotLoaded { locks_out: bool, waited: bool },
    /// The microphone did not open for the test, or hardly delivered.
    Untestable,
    /// It did not open, and that may be the effect's fault or its own. `ran` is
    /// whether the object ran in a slot before.
    Unclear { ran: bool },
}

/// What there is to say of the other slots where one is kept that leaves
/// something to be desired, or was looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OtherSlots {
    /// Not all were tried, and `--replace` does that.
    Untried,
    /// Not all were tried, and `--replace` does not do it either: what is wrong
    /// is not clear ([`Judgement::GoodEnough`]).
    LeftAlone,
    /// The search for a better one ended before it had tried them all.
    CutShort,
    AllTried,
    /// The search ended with a slot that nothing speaks against.
    NotNeeded,
}

impl OtherSlots {
    fn not_tried(judged: Judgement) -> Self {
        match judged {
            Judgement::GoodEnough => Self::LeftAlone,
            _ => Self::Untried,
        }
    }
}

/// The slots to try for a job on a microphone in this state, in order.
fn slots(job: &Job, original: &FxState) -> Vec<Slot> {
    if let Some(slot) = job.only {
        return vec![slot];
    }
    let mut slots = plan::order(original).to_vec();
    // Stable: the others keep their order.
    slots.sort_by_key(|slot| Some(*slot) != job.first);
    slots
}

/// Steps 3 to 5, with the audio services stopped and nothing of Deinklang
/// in the registry that is on record. `original` becomes what the
/// microphone's key held before, as soon as that is known.
fn attach(
    system: &mut dyn System,
    journal: &mut Journal,
    job: &Job,
    original: &mut Option<FxState>,
) -> io::Result<Attempt> {
    match sweep(system) {
        Ok(notes) => notes.iter().for_each(|note| system.say(note)),
        // The installation that is put back gives a leftover its library
        // again, which without it would be missing.
        Err(error) if job.previous.is_some() => {
            system.say(&format!("Looking for leftovers failed: {error}."));
        }
        Err(error) => return Err(error),
    }
    let guid = journal::guid_of(&job.endpoint);
    let original: &FxState = original.insert(FxState::read(system, guid)?);
    let enhancements = original.get(names::DISABLE_EFFECTS);
    // Before the backup names it: until then the settings are taken from the
    // block before, and not from whatever is in this file.
    let settings = match &job.control {
        Some(control) => system.prepare_block(control),
        None => Ok(()),
    };
    // The installation that is put back ran before without this, and does so
    // again: with other settings, or with none, it is still better than no
    // effect at all.
    let settings = match settings {
        Err(why) if job.previous.is_none() => return Err(why.into()),
        settings => settings,
    };
    journal.renew(&job.endpoint, &job.endpoint_name, enhancements)?;

    let library = match &job.previous {
        Some(previous) => {
            journal.backup.build.clone_from(&previous.build);
            journal.backup.program.clone_from(&previous.program);
            journal.backup.block = Some(previous.block.clone());
            previous.library.clone().unwrap_or_default()
        }
        None => {
            let build = system.library().map_err(io::Error::other)?;
            journal.backup.build = Some(replace::build_name(build));
            system.install_library()?
        }
    };
    journal.backup.library = Some(library.clone());
    journal.save()?;
    journal.create_key(system, &names::class_key(), true)?;
    journal.create_key(system, &names::apo_key(), true)?;
    system.create_key(&names::server_key())?;
    for (key, name, value) in registration(&library) {
        system.set(&key, name, &value)?;
    }
    system.say(&format!("Registered {library}."));

    if switch_is_set(system) {
        system.say(text::SWITCH_ALREADY_SET);
    } else if job.unsigned {
        journal.create_key(system, names::AUDIO, false)?;
        journal.set(system, names::AUDIO, names::SWITCH, Some(&Value::dword(1)))?;
        system.say(text::SWITCH_SET);
    } else {
        system.say(text::SWITCH_EXPLAINED);
    }

    let fx_key = names::fx_key(guid);
    let mut slots = VecDeque::from(slots(job, original));
    let mut of = slots.len() as u32;
    let mut n = 0;
    let mut locks_out = false;
    // How the slot was judged that will do and waits at the end of the line,
    // and whether the others in it were not all tried.
    let mut waiting = None;
    let mut cut_short = false;
    while let Some(slot) = slots.pop_front() {
        if waiting.is_some() && slots.is_empty() && !cut_short {
            system.say(text::SEARCH_COMPLETE);
        }
        n += 1;
        system.stage(Stage::Trying { n, of });
        // The audio services are stopped at this point, and the key holds
        // what it held before the installation.
        let mark = journal.mark();
        system.say(&format!("Trying the {}.", slot.title()));
        for note in plan::consequences(slot, original) {
            system.say(&note);
        }
        journal.create_key(system, &fx_key, false)?;
        for edit in plan::edits(slot, original) {
            journal.set(system, &fx_key, &edit.name, edit.value.as_ref())?;
        }
        system.start_audio()?;

        let judged = test(system, journal, job, slot)?;
        // One that costs raw mode for certain is the last resort.
        if waiting == Some(Judgement::KindLost)
            && matches!(judged, Judgement::NoWorse | Judgement::GoodEnough)
            && slots.pop_back().is_some()
        {
            waiting = None;
            of -= 1;
        }
        match judged {
            // Going on could cost the one that waits, and this one is no better
            // as far as can be told.
            Judgement::GoodEnough | Judgement::Untestable | Judgement::Unclear
                if waiting.is_some() && !slots.is_empty() =>
            {
                if slots.len() > 1 {
                    system.say(text::SEARCH_ENDED);
                    slots.drain(..slots.len() - 1);
                    of = n + 1;
                    cut_short = true;
                }
            }
            Judgement::Loaded
            | Judgement::NoWorse
            | Judgement::KindLost
            | Judgement::GoodEnough => {
                let lacking = matches!(judged, Judgement::NoWorse | Judgement::KindLost);
                if !lacking || !job.thorough || slots.is_empty() {
                    journal.finish(system, slot.name())?;
                    // One that is put back is judged as loaded.
                    let others = if judged == Judgement::Loaded {
                        let searched = job.thorough && job.verify && job.only.is_none();
                        searched.then_some(OtherSlots::NotNeeded)
                    } else if cut_short {
                        Some(OtherSlots::CutShort)
                    } else if slots.is_empty() && job.only.is_none() {
                        Some(OtherSlots::AllTried)
                    } else {
                        Some(OtherSlots::not_tried(judged))
                    };
                    // Where a search does not help, or did not get there.
                    let by_hand =
                        matches!(others, Some(OtherSlots::LeftAlone | OtherSlots::CutShort));
                    let reaches = journal.backup.reaches.unwrap_or_default();
                    if by_hand && !reaches.unknown().is_empty() {
                        system.say(text::ANOTHER_SLOT_BY_HAND);
                    }
                    return Ok(Attempt::Installed {
                        slot,
                        others,
                        settings,
                    });
                }
                if waiting.is_none() || slots.len() > 1 {
                    system.say(text::LOOKING_ON);
                }
                if waiting.is_none() {
                    waiting = Some(judged);
                    slots.push_back(slot);
                    of += 1;
                }
            }
            Judgement::Untestable => return Ok(Attempt::Untestable),
            Judgement::Unclear => {
                let ran = locks_out || waiting.is_some();
                return Ok(Attempt::Unclear { ran });
            }
            Judgement::LocksOut => locks_out = true,
            Judgement::NotLoaded => {}
        }
        system.stop_audio()?;
        restore_enhancements(system, &fx_key, enhancements)?;
        journal.undo_to(system, mark)?;
    }
    let waited = waiting.is_some();
    Ok(Attempt::NotLoaded { locks_out, waited })
}

/// Runs the self-test with the object in this slot, if the job asks for it, and
/// notes down what it saw.
fn test(
    system: &mut dyn System,
    journal: &mut Journal,
    job: &Job,
    slot: Slot,
) -> io::Result<Judgement> {
    if !job.verify {
        system.say("Not tested, as asked. Run `selftest` to see whether it works.");
        return Ok(Judgement::Loaded);
    }
    system.stage(Stage::Testing);
    let block = journal.backup.block_file().to_owned();
    let results = match (system.self_test(&job.endpoint, &block), &job.previous) {
        (Ok(results), _) => results,
        (Err(error), None) => return Err(error),
        (Err(error), Some(previous)) => {
            // The block of a version this program does not know, for one,
            // cannot be watched.
            system.say(&format!("It cannot be tested: {error}"));
            journal.backup.reaches = previous.reaches;
            return Ok(unwatched(system, &job.endpoint));
        }
    };
    for line in selftest::table(&results) {
        system.say(&line);
    }
    let before = job.baseline.in_slot(slot);
    let judged = selftest::judge(&results, &before);
    let worse = selftest::worse(&results, &before);
    let shut = matches!(worse, Some((StreamMode::Default, _)));
    match worse {
        Some((StreamMode::Default, reason)) => system.say(&text::refused(reason)),
        Some((mode, reason)) if judged == Judgement::LocksOut => {
            let earlier = before.earlier(mode);
            system.say(&text::locked_out(mode.label(), earlier, reason));
        }
        _ => {}
    }
    let reaches = Reaches::of(&results, &before);
    if matches!(
        judged,
        Judgement::NoWorse | Judgement::KindLost | Judgement::GoodEnough
    ) {
        let still = reaches.still_shut();
        if !still.is_empty() {
            system.say(&text::still_shut(&still));
        }
        let maybe = selftest::maybe_worse(&results, &before);
        if !maybe.is_empty() {
            system.say(&text::maybe_locked_out(&maybe));
        }
        let lost = selftest::not_offered_now(&results, &before);
        if !lost.is_empty() {
            system.say(&text::not_offered_now(&lost));
        }
    }
    // The one thing that cannot be found out again afterwards.
    system.keep_log();
    journal.backup.reaches = Some(reaches);
    let Some(previous) = &job.previous else {
        return Ok(judged);
    };
    // Its own note is about the time before it, so it stays true whatever
    // was seen just now while something else was on the microphone.
    let noted = Baseline::kept_with(previous.reaches).in_slot(slot);
    journal.backup.reaches = Some(Reaches::of(&results, &noted));
    // The one that is put back may have been like that all along, or need a
    // reboot: only that ordinary recordings do not open speaks against it.
    if shut {
        return Ok(judged);
    }
    let unknown = if selftest::unclear(&results) {
        text::BACK_UNCLEAR
    } else {
        match judged {
            Judgement::NotLoaded => {
                system.say(&text::back_not_run(switch_is_set(system)));
                return Ok(Judgement::Loaded);
            }
            Judgement::Loaded
            | Judgement::NoWorse
            | Judgement::KindLost
            | Judgement::GoodEnough
            | Judgement::LocksOut => {
                return Ok(Judgement::Loaded);
            }
            Judgement::Untestable | Judgement::Unclear => text::BACK_UNTESTED,
        }
    };
    system.say(unknown);
    journal.backup.reaches = previous.reaches;
    Ok(Judgement::Loaded)
}

/// The same for the effect that is put back if it cannot be watched at work:
/// whether an ordinary recording opens with it is all there is to know.
fn unwatched(system: &mut dyn System, endpoint: &str) -> Judgement {
    let back = match try_recording(system, endpoint) {
        Ok(()) => text::BACK_UNTESTED,
        Err(StreamFault::Unavailable(reason)) => {
            system.say(&text::not_recorded(&reason));
            text::BACK_UNTESTED
        }
        Err(StreamFault::Refused(reason)) => {
            system.say(&text::does_not_open(&reason));
            return Judgement::NotLoaded;
        }
        Err(
            StreamFault::Unclear(reason)
            | StreamFault::Denied(reason)
            | StreamFault::NotOffered(reason),
        ) => {
            system.say(&text::does_not_open(&reason));
            text::BACK_UNCLEAR
        }
    };
    system.say(back);
    Judgement::Loaded
}

/// Puts the registry back to what the backup recorded. Returns whether
/// nothing is left to put back; if something is, the keys that register
/// the effect are still there (see [`Journal::undo`]).
fn take_back(system: &mut dyn System, journal: &mut Journal, how: Undo) -> bool {
    let effects = names::fx_key(journal.backup.endpoint_guid());
    // Read by `Journal::load`, or written by this run: the value is sound.
    let before = journal
        .backup
        .enhancements
        .as_ref()
        .and_then(|stored| stored.value().ok());
    // Before the rest: with the value in it, a key the installation
    // created would not be empty and would stay.
    if let Err(error) = restore_enhancements(system, &effects, before.as_ref()) {
        system.say(&format!(
            r"Could not put back {effects}\{}: {error}",
            names::DISABLE_EFFECTS
        ));
        return false;
    }
    let undone = journal.undo(system, how);
    tell(system, &undone)
}

/// The registry's part of step 6, with the audio services stopped if they
/// let themselves be stopped. Returns whether nothing is left to put back.
fn detach(system: &mut dyn System, journal: &mut Journal) -> bool {
    system.stage(Stage::PuttingBack);
    system.say("Taking everything back.");
    let stopped = system.stop_audio();
    report(system, "Stopping the audio services", stopped);
    // A microphone that goes on naming the effect needs its registration and
    // its library, so this is found out before either goes.
    match sweep_effects(system, &journal.backup.changes) {
        Ok(notes) => notes.iter().for_each(|note| system.say(note)),
        Err(error) => {
            system.say(&format!("Looking for leftovers failed: {error}."));
            return false;
        }
    }
    take_back(system, journal, Undo::Everything)
}

/// Step 6: puts everything back, whatever state the installation is in.
/// `original` is what the microphone's key held before, if it came to that;
/// `replaced` is whether there was an installation before this one, which is
/// gone too then. Returns what is worse than what led here, if anything is:
/// no sound, or something that could not be put back.
fn roll_back(
    system: &mut dyn System,
    mut journal: Journal,
    original: Option<&FxState>,
    replaced: bool,
) -> Option<Outcome> {
    if !detach(system, &mut journal) {
        return Some(left_incomplete(system, &journal));
    }
    // Its files go next, and nothing may say then that it is kept. If that
    // cannot be noted down, they stay.
    if let Err(error) = journal.abandon() {
        system.say(&text::not_updated(&error));
        let started = start_audio(system);
        system.say(&text::unfinished(journal.backup.keeps_older()));
        return Some(if started {
            Outcome::Failed
        } else {
            Outcome::SoundNotStarted
        });
    }
    let library = system.remove_libraries(None);
    report(system, "Removing the library", library);
    let block = system.remove_blocks(None);
    report(system, "Removing the shared block", block);
    let started = start_audio(system);

    let guid = journal.backup.endpoint_guid().to_owned();
    discard(system, journal);
    // Windows may have written to the key while the effect was tried.
    let differences = match (original, FxState::read(system, &guid)) {
        (None, _) => Vec::new(),
        (Some(original), Ok(now)) => original.differences(&now),
        (Some(_), Err(error)) => vec![format!("it cannot be read: {error}")],
    };
    if replaced {
        system.say(text::NONE_LEFT);
    }
    if !differences.is_empty() {
        system.say(&format!(
            "The installation's own changes are taken back, but the microphone's effect \
             settings are not what they were before: {}.",
            differences.join("; ")
        ));
    } else {
        let what = if started {
            "Everything"
        } else {
            "The registry"
        };
        let when = if replaced {
            " Deinklang was installed"
        } else {
            ""
        };
        system.say(&format!("{what} is as it was before{when}."));
    }
    (!started).then_some(Outcome::SoundNotStarted)
}

/// What is left if a value could not be put back: the effect stays whole,
/// and the sound comes back.
fn left_incomplete(system: &mut dyn System, journal: &Journal) -> Outcome {
    let started = start_audio(system);
    system.say(&text::undo_incomplete(journal.backup.keeps_older()));
    if started {
        Outcome::UndoIncomplete
    } else {
        Outcome::SoundNotStarted
    }
}

/// Removes the backup, as the last thing that is done.
fn discard(system: &mut dyn System, journal: Journal) {
    if let Err(error) = journal.discard(system) {
        system.say(&text::backup_stays(&error));
    }
}

/// Says what went wrong with a step that the sequence carries on without.
fn report(system: &mut dyn System, step: &str, result: io::Result<()>) {
    if let Err(error) = result {
        system.say(&format!("{step} failed: {error}"));
    }
}

/// Starts the audio services and says what to do if they do not start.
/// Returns whether they run.
fn start_audio(system: &mut dyn System) -> bool {
    match system.start_audio() {
        Ok(()) => true,
        Err(error) => {
            system.say(&format!("Starting the audio services failed: {error}"));
            system.say(text::AUDIO_NOT_STARTED);
            false
        }
    }
}

/// Passes on what undoing came to; returns whether nothing is left to undo.
fn tell(system: &mut dyn System, undone: &Undone) -> bool {
    for note in &undone.notes {
        system.say(note);
    }
    for failure in &undone.failures {
        system.say(&format!("Could not put back {failure}"));
    }
    if let Some(reason) = &undone.unrecorded {
        system.say(&format!(
            "The backup file could not be updated ({reason}). It still lists what is put back, \
             which is no harm."
        ));
    }
    undone.failures.is_empty()
}

/// Starts the audio services of a machine that was left without them, by
/// an installation that was interrupted or by anything else.
pub fn start_sound(system: &mut dyn System) -> Outcome {
    if start_audio(system) {
        system.say("The Windows audio services run.");
        Outcome::FINISHED
    } else {
        Outcome::SoundNotStarted
    }
}

/// Detaches the object and restores what the backup recorded.
pub fn uninstall(system: &mut dyn System, backup: &Path) -> Outcome {
    system.stage(Stage::Preparing);
    let mut journal = match Journal::load(backup) {
        Ok(journal) => journal,
        Err(error) => {
            system.say(&format!(
                "The backup cannot be read: {error}. Nothing was changed.{} {}",
                text::way_out(&error),
                text::WITHOUT_SOUND
            ));
            return Outcome::Unreadable;
        }
    };
    // Whoever removes everything does not want an older one back either.
    if let Some(journal) = &mut journal
        && let Err(error) = journal.abandon()
    {
        if journal.backup.slot.is_some() {
            system.say(&format!(
                "{} Nothing was changed. Run `uninstall` to try again.",
                text::not_updated(&error)
            ));
            return Outcome::Failed;
        }
        // Something is under way already, as the file says, and the sound may
        // be stopped: the removal is what helps, also without that note.
        journal.backup.previous = None;
    }
    system.say(&text::keep_open(false));
    system.stage(Stage::PuttingBack);
    let stopped = system.stop_audio();
    report(system, "Stopping the audio services", stopped);

    match &mut journal {
        Some(journal) => {
            system.say(&format!(
                "Restoring what the installation on {} changed.",
                journal.backup.endpoint_name
            ));
            if journal.recovered {
                system.say(text::BACKUP_RECOVERED);
            }
            let switch_restored = journal
                .backup
                .changes
                .iter()
                .any(|change| change.name == names::SWITCH);
            if !take_back(system, journal, Undo::Untouched) {
                // The effect stays whole: no sweeping, no removing.
                return left_incomplete(system, journal);
            }
            if switch_restored {
                system.say(text::SWITCH_RESTORED);
            }
        }
        None => system.say("There is no backup: nothing is recorded as changed."),
    }

    let swept = sweep(system);
    let complete = match &swept {
        Ok(notes) => {
            for note in notes {
                system.say(note);
            }
            let library = system.remove_libraries(None);
            report(system, "Removing the library", library);
            let block = system.remove_blocks(None);
            report(system, "Removing the shared block", block);
            true
        }
        Err(error) => {
            // A microphone may still name the effect, so that has to stay
            // where Windows finds it.
            system.say(&format!(
                "Looking for leftovers failed: {error}. The library stays in place. Run \
                 `uninstall` to try again."
            ));
            false
        }
    };
    let started = start_audio(system);
    if complete {
        match journal {
            Some(journal) => discard(system, journal),
            None => {
                let removed = journal::remove_spares(backup);
                report(system, "Removing an old backup file", removed);
            }
        }
        system.say("Deinklang's effect is removed.");
    }
    match (started, complete) {
        (false, _) => Outcome::SoundNotStarted,
        (true, true) => Outcome::FINISHED,
        (true, false) => Outcome::Failed,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::endpoint::Presence;
    use crate::endpoint::tests::{GUID, endpoint};
    use crate::journal::tests::Scratch;
    use crate::names::pid;
    use crate::registry::memory::MemoryRegistry;
    use crate::report::{Snapshot, status};
    use crate::selftest::tests::{no_library, results};
    use crate::selftest::{Reached, not_opened, stream_fault};
    use crate::shared_block::Installation;
    use deinklang_windows::identity::library_name;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    /// A machine that records what is done to it, and in which the audio
    /// engine runs the object only in the slots named.
    #[derive(Clone, Default)]
    pub struct FakeSystem {
        pub registry: MemoryRegistry,
        /// Slots in which the self-test finds the object running, with the
        /// kinds of stream it runs for.
        pub working: Vec<(Slot, Vec<StreamMode>)>,
        /// Another program keeps the object busy during the self-test.
        pub busy: bool,
        /// Whether there is a library to install.
        pub library_missing: bool,
        /// The microphones there are.
        pub endpoints: Vec<Endpoint>,
        /// Whether the audio services were just started, and nobody has
        /// waited for the microphone to come back since. Until then the list
        /// does not show it as active.
        pub coming_back: bool,
        /// After so many ordinary recordings, waiting for it is in vain.
        pub away_after: Option<usize>,
        /// How many of them were tried so far.
        pub recordings: usize,
        /// The first ones open whatever there is to run into.
        pub recordings_that_open: usize,
        /// What an ordinary recording runs into.
        pub microphone_fault: Option<StreamFault>,
        /// From the self-test of this number (from 1) on, no stream can be
        /// judged, for this reason.
        pub unheard_from_test: Option<(usize, Verdict)>,
        /// From this one on, all is well again.
        pub heard_from_test: Option<usize>,
        /// Steps that fail, by the name they are recorded under.
        pub failing: Vec<&'static str>,
        /// What happened, in order.
        pub steps: Vec<String>,
        pub said: Vec<String>,
        /// The last line said each time the log was put on the disk.
        pub kept: Vec<String>,
        pub stages: Vec<Stage>,
        pub audio_running: bool,
        /// The paths of the libraries that are there.
        pub libraries: BTreeSet<String>,
        /// The files with shared blocks. One of another version is there,
        /// and cannot be read.
        pub blocks: BTreeMap<String, Option<Control>>,
        /// What can be told of the mode in such a block.
        pub foreign_mode: Option<Mode>,
        /// The build of the library to install.
        pub carries: u64,
        /// Builds the audio engine does not run, in no slot.
        pub broken: Vec<u64>,
        /// Streams that do not open with such a build in this slot, and
        /// what comes of them instead.
        pub refused: Vec<(Slot, &'static [StreamMode], Verdict)>,
        /// The same with any build, as if an effect of the driver were to
        /// blame.
        pub shut: Vec<(Slot, &'static [StreamMode], Verdict)>,
        /// A broken effect of the driver: its slot, the streams that do not
        /// open because of it, and what comes of them instead. It does no
        /// harm while Deinklang's takes its place, or while the microphone's
        /// effects are switched off.
        pub broken_driver: Option<(Slot, &'static [StreamMode], Verdict)>,
        /// With Deinklang's effect in this slot over the broken one of the
        /// driver nothing opens at all.
        pub drops_formats: Option<Slot>,
        /// Nor does anything after that, in whatever slot it is or without it:
        /// Windows has dropped the formats it keeps for the microphone. Until
        /// the broken effect is out of the way once.
        pub formats_dropped: bool,
        /// The recordings of the other kinds that were tried.
        pub others_tried: Vec<StreamMode>,
        /// The kinds that were seen to open before the sound was stopped for
        /// the first time.
        pub seen_open: Vec<StreamMode>,
        /// Whether the endpoint slot, too, runs nothing while the
        /// microphone's effects are switched off. The others never do.
        pub endpoint_obeys: bool,
        /// How often the self-test ran.
        pub tests: usize,
        /// What Windows itself writes into the microphone's effects key
        /// while the self-test of the given number (from 1) runs.
        pub windows_writes: Vec<(usize, &'static str, Value)>,
        /// Steps that fail from the end of the first self-test on, by the
        /// names of `failing`.
        pub failing_after_test: Vec<&'static str>,
        /// From the first self-test on, the microphone's effects key takes
        /// no more writes.
        pub locks_after_test: bool,
        /// How many changes to the machine were asked for so far.
        pub changes: usize,
        /// The one of them that fails, and the one before which the
        /// program is ended, counted from 1.
        pub fail_at: Option<usize>,
        /// Another one that fails.
        pub fail_too: Option<usize>,
        pub end_at: Option<usize>,
        /// Before this change a directory comes to be at this path, where
        /// the setup wants to write a file.
        pub obstacle: Option<(usize, PathBuf)>,
    }

    /// What a program that was ended leaves in place of an outcome.
    #[derive(Debug, PartialEq)]
    struct Ended;

    impl FakeSystem {
        pub fn new(registry: MemoryRegistry, working: &[(Slot, &[StreamMode])]) -> Self {
            Self {
                registry,
                working: working
                    .iter()
                    .map(|(slot, modes)| (*slot, modes.to_vec()))
                    .collect(),
                audio_running: true,
                endpoints: vec![microphone()],
                carries: BUILD,
                ..Self::default()
            }
        }

        /// Counts a change to the machine, and lets it fail or ends the
        /// program if it is its turn.
        fn change(&mut self) -> io::Result<()> {
            self.changes += 1;
            if let Some((_, path)) = self.obstacle.take_if(|(at, _)| *at == self.changes) {
                std::fs::create_dir(path).unwrap();
            }
            if self.end_at == Some(self.changes) {
                // Unwinds without the noise of a panic.
                std::panic::resume_unwind(Box::new(Ended));
            }
            if [self.fail_at, self.fail_too].contains(&Some(self.changes)) {
                return Err(io::Error::other("went wrong"));
            }
            Ok(())
        }

        /// What has to hold whatever happened: if the microphone names the
        /// effect, Windows finds it.
        pub fn assert_no_dangling_effect(&self, when: &str) {
            if self
                .endpoints
                .iter()
                .all(|microphone| self.attached(&microphone.id).is_empty())
            {
                return;
            }
            let library = self.registered().expect(when);
            assert!(self.libraries.contains(&library), "{when}: no library");
            for (key, name, value) in registration(&library) {
                assert_eq!(
                    self.registry.get(&key, name).unwrap(),
                    Some(value),
                    "{when}: {key} {name}"
                );
            }
        }

        /// The library the audio engine loads.
        pub fn registered(&self) -> Option<String> {
            let library = self.registry.get(&names::server_key(), "").unwrap();
            library.and_then(|value| value.as_string())
        }

        /// The mode in the shared block of this version.
        pub fn mode(&self) -> Option<Mode> {
            self.read_block(BLOCK_FILE).map(|control| control.mode)
        }

        /// Forgets what happened so far, for the next act.
        pub fn fresh(&mut self) {
            self.steps.clear();
            self.said.clear();
            self.stages.clear();
            self.tests = 0;
            self.recordings = 0;
            self.others_tried.clear();
            self.seen_open.clear();
        }

        fn see(&mut self, mode: StreamMode, opens: bool) {
            if opens && !self.steps.iter().any(|step| step == "stop audio") {
                self.seen_open.push(mode);
            }
        }

        fn step(&mut self, name: &'static str) -> io::Result<()> {
            if self.failing.contains(&name) {
                self.steps.push(format!("{name} (fails)"));
                return Err(io::Error::other(format!("{name} went wrong")));
            }
            self.change()?;
            self.steps.push(name.to_owned());
            Ok(())
        }

        pub fn said(&self, part: &str) -> bool {
            self.said.iter().any(|line| line.contains(part))
        }

        /// The broken effect of the driver, unless Deinklang's takes its place
        /// or the microphone's effects are switched off.
        fn driver_at_work(
            &self,
            state: &FxState,
        ) -> Option<&(Slot, &'static [StreamMode], Verdict)> {
            self.broken_driver.as_ref().filter(|(slot, ..)| {
                state.get(&names::fx(pid_of(*slot))).is_some()
                    && !slot.holds_ours(state)
                    && !state.effects_disabled()
            })
        }

        /// What comes of a recording of this kind because of an effect that is
        /// on the microphone; none if it opens.
        fn shut_by_an_effect(&self, endpoint: &str, mode: StreamMode) -> Option<Verdict> {
            let attached = self.attached(endpoint);
            let library = self.registered().unwrap_or_default();
            let broken = |build: &u64| library_of(*build) == library;
            let ours = self
                .refused
                .iter()
                .filter(|_| self.broken.iter().any(broken));
            let state = FxState::read(&self.registry, journal::guid_of(endpoint)).unwrap();
            let driver = self.driver_at_work(&state);
            if let Some((.., verdict)) = driver
                && (self.formats_dropped
                    || self.drops_formats.is_some_and(|slot| attached == [slot]))
            {
                return Some(verdict.clone());
            }
            let with_ours = ours
                .chain(&self.shut)
                .filter(|(slot, ..)| attached == [*slot]);
            driver
                .into_iter()
                .chain(with_ours)
                .rfind(|(_, modes, _)| modes.contains(&mode))
                .map(|(.., verdict)| verdict.clone())
                // As Windows 11 26H2 did every time.
                .or_else(|| {
                    (attached == [Slot::PreMix] && mode.raw()).then_some(Verdict::NotOffered)
                })
        }

        /// The slots that hold the object right now.
        pub fn attached(&self, endpoint: &str) -> Vec<Slot> {
            let guid = endpoint.rsplit('.').next().unwrap();
            let state = FxState::read(&self.registry, guid).unwrap();
            Slot::ALL
                .into_iter()
                .filter(|slot| {
                    state
                        .get(&names::fx(pid_of(*slot)))
                        .and_then(Value::as_string)
                        .is_some_and(|class| is_ours(&class))
                })
                .collect()
        }
    }

    impl Registry for FakeSystem {
        fn key_exists(&self, key: &str) -> io::Result<bool> {
            if self.failing.contains(&"registry read") {
                return Err(io::Error::other("cannot read"));
            }
            self.registry.key_exists(key)
        }

        fn subkeys(&self, key: &str) -> io::Result<Vec<String>> {
            if self.failing.contains(&"list keys") {
                return Err(io::Error::other("cannot list keys"));
            }
            self.registry.subkeys(key)
        }

        fn values(&self, key: &str) -> io::Result<Vec<(String, Value)>> {
            if self.failing.contains(&"read values") {
                return Err(io::Error::other("cannot read"));
            }
            self.registry.values(key)
        }

        fn get(&self, key: &str, name: &str) -> io::Result<Option<Value>> {
            self.registry.get(key, name)
        }

        fn set(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()> {
            assert!(
                !self.audio_running || self.fail_at.is_some(),
                "the engine may see half a change"
            );
            self.change()?;
            if self.failing.contains(&"registry set") {
                return Err(io::Error::other(format!("set {key}: went wrong")));
            }
            self.registry.set(key, name, value)
        }

        fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
            self.change()?;
            self.registry.delete_value(key, name)
        }

        fn create_key(&mut self, key: &str) -> io::Result<()> {
            self.change()?;
            self.registry.create_key(key)
        }

        fn delete_key(&mut self, key: &str) -> io::Result<()> {
            self.change()?;
            self.registry.delete_key(key)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.change()?;
            self.registry.flush()
        }
    }

    impl System for FakeSystem {
        fn stop_audio(&mut self) -> io::Result<()> {
            self.step("stop audio")?;
            self.audio_running = false;
            Ok(())
        }

        fn start_audio(&mut self) -> io::Result<()> {
            self.step("start audio")?;
            self.coming_back |= !self.audio_running;
            self.audio_running = true;
            Ok(())
        }

        fn endpoints(&mut self) -> io::Result<Vec<Endpoint>> {
            if self.failing.contains(&"list microphones") {
                return Err(io::Error::other("the audio service does not run"));
            }
            let mut endpoints = self.endpoints.clone();
            if self.coming_back {
                for endpoint in &mut endpoints {
                    endpoint.presence = Presence::NotPresent;
                }
            }
            Ok(endpoints)
        }

        fn wait_for_microphone(&mut self, endpoint: &str) -> Result<(), String> {
            let known = self.endpoints.iter().find(|known| known.id == endpoint);
            let gone = known.unwrap().presence != Presence::Active;
            let away = |after| self.recordings >= after;
            if gone || self.away_after.is_some_and(away) {
                return Err("the microphone is not active".to_owned());
            }
            self.coming_back = false;
            Ok(())
        }

        fn try_microphone(&mut self, endpoint: &str, mode: StreamMode) -> Result<(), StreamFault> {
            assert!(self.audio_running, "nothing to record without audio");
            assert!(self.endpoints.iter().any(|known| known.id == endpoint));
            // The answer would be that the audio service does not run.
            assert!(!self.coming_back, "nobody waited for the microphone");
            let by_an_effect = match self.shut_by_an_effect(endpoint, mode) {
                None | Some(Verdict::Ran | Verdict::DidNotRun | Verdict::Busy) => Ok(()),
                Some(Verdict::NotOffered) => Err(StreamFault::NotOffered(String::new())),
                Some(Verdict::NoAudio) => Err(StreamFault::Unavailable("silent".to_owned())),
                Some(Verdict::Unavailable(reason)) => Err(StreamFault::Unavailable(reason)),
                Some(Verdict::Refused(reason)) => Err(StreamFault::Refused(reason)),
                Some(Verdict::Unclear(reason)) => Err(StreamFault::Unclear(reason)),
            };
            if mode != StreamMode::Default {
                self.see(mode, by_an_effect.is_ok());
                self.others_tried.push(mode);
                return by_an_effect;
            }
            self.recordings += 1;
            if self.recordings <= self.recordings_that_open {
                return Ok(());
            }
            self.microphone_fault.clone().map_or(by_an_effect, Err)
        }

        fn library(&self) -> Result<u64, String> {
            if self.library_missing {
                Err(text::NO_LIBRARY.to_owned())
            } else {
                Ok(self.carries)
            }
        }

        fn install_library(&mut self) -> io::Result<String> {
            assert!(!self.audio_running, "the engine may hold the library");
            self.step("install library")?;
            let library = library_of(self.carries);
            self.libraries.insert(library.clone());
            Ok(library)
        }

        fn has_library(&self, path: &str) -> io::Result<bool> {
            if self.failing.contains(&"look for the library") {
                return Err(io::Error::other("cannot list the libraries"));
            }
            Ok(self.libraries.contains(path))
        }

        fn remove_libraries(&mut self, keep: Option<&str>) -> io::Result<()> {
            self.step("remove libraries")?;
            self.libraries
                .retain(|library| Some(library.as_str()) == keep);
            Ok(())
        }

        fn read_block(&self, file: &str) -> Option<Control> {
            self.blocks.get(file).copied().flatten()
        }

        fn read_mode(&self, file: &str) -> Option<Mode> {
            let block = self.blocks.get(file)?;
            block.map_or(self.foreign_mode, |control| Some(control.mode))
        }

        fn prepare_block(&mut self, control: &Control) -> Result<(), NotPrepared> {
            self.step("prepare block")
                .map_err(NotPrepared::NotWritten)?;
            self.blocks.insert(BLOCK_FILE.to_owned(), Some(*control));
            if self.failing.contains(&"save block") {
                let error = io::Error::other("save block went wrong");
                return Err(NotPrepared::NotOnTheDisk(error));
            }
            Ok(())
        }

        fn remove_blocks(&mut self, keep: Option<&str>) -> io::Result<()> {
            self.step("remove blocks")?;
            self.blocks.retain(|file, _| Some(file.as_str()) == keep);
            Ok(())
        }

        fn self_test(&mut self, endpoint: &str, block: &str) -> io::Result<Vec<ModeResult>> {
            assert!(self.audio_running, "nothing to test without audio");
            if self.read_block(block).is_none() {
                return Err(io::Error::other(format!("{block} is of another version")));
            }
            if self.failing.contains(&"self-test") {
                return Err(io::Error::other("the shared block cannot be opened"));
            }
            let there = self.wait_for_microphone(endpoint);
            self.steps.push("self-test".to_owned());
            self.tests += 1;
            let attached = self.attached(endpoint);
            assert!(
                attached.len() <= 1,
                "the object is in two slots: {attached:?}"
            );
            let ran = attached
                .first()
                .and_then(|slot| self.working.iter().find(|(working, _)| working == slot))
                .map(|(_, modes)| modes.clone())
                .unwrap_or_default();
            let library = self.registered().unwrap_or_default();
            let broken = self
                .broken
                .iter()
                .any(|build| library_of(*build) == library);
            let guid = endpoint.rsplit('.').next().unwrap();
            let off = FxState::read(&self.registry, guid)
                .unwrap()
                .effects_disabled()
                && (self.endpoint_obeys || attached != [Slot::Endpoint]);
            let mut results = results(if broken || off { &[] } else { &ran });
            for result in &mut results {
                if let Some(verdict) = self.shut_by_an_effect(endpoint, result.mode) {
                    result.verdict = verdict;
                }
            }
            let state = FxState::read(&self.registry, guid).unwrap();
            let at_work = self.driver_at_work(&state).is_some();
            let drops = self.drops_formats.is_some_and(|slot| attached == [slot]);
            self.formats_dropped = at_work && (self.formats_dropped || drops);
            if self.busy {
                results[0].verdict = Verdict::Busy;
            }
            if let Some((first, verdict)) = &self.unheard_from_test
                && self.tests >= *first
                && self.heard_from_test.is_none_or(|again| self.tests < again)
            {
                for result in &mut results {
                    result.verdict = verdict.clone();
                }
            }
            if let Err(reason) = there {
                for result in &mut results {
                    result.verdict = Verdict::Unavailable(reason.clone());
                }
            }
            for (test, name, value) in self.windows_writes.clone() {
                if test == self.tests {
                    let guid = endpoint.rsplit('.').next().unwrap();
                    self.registry
                        .set(&names::fx_key(guid), name, &value)
                        .unwrap();
                }
            }
            for result in &results {
                let opens = Earlier::of(&result.verdict) == Earlier::Opened;
                self.see(result.mode, opens);
            }
            self.failing.append(&mut self.failing_after_test);
            if self.locks_after_test {
                self.registry.refuse.push("FxProperties".to_owned());
            }
            Ok(results)
        }

        fn stage(&mut self, stage: Stage) {
            // Between two runs of the setup there is time enough.
            self.coming_back &= stage != Stage::Preparing;
            self.stages.push(stage);
        }

        fn say(&mut self, line: &str) {
            self.said.push(line.to_owned());
        }

        fn keep_log(&mut self) {
            self.kept.extend(self.said.last().cloned());
        }
    }

    /// The number in the name of the value that holds a slot's effect.
    fn pid_of(slot: Slot) -> u32 {
        match slot {
            Slot::Endpoint => pid::ENDPOINT,
            Slot::PreMix => pid::PRE_MIX,
            Slot::Stream => pid::STREAM,
            Slot::Mode => pid::MODE,
        }
    }

    pub fn microphone() -> Endpoint {
        endpoint(1, "Microphone (Scarlett 2i2 USB)", Presence::Active)
    }

    /// Where the library of a build is installed.
    pub fn library_of(build: u64) -> String {
        format!(r"C:\Program Files\Deinklang\{}", library_name(build))
    }

    pub const BUILD: u64 = 0xAB;
    const LIBRARY: &str = r"C:\Program Files\Deinklang\deinklang_apo-00000000000000ab.dll";

    pub fn installed(system: &mut FakeSystem, backup: &Path, request: &Request) -> bool {
        matches!(install(system, backup, request), Outcome::Done { .. })
    }

    pub fn removed(system: &mut FakeSystem, backup: &Path) -> bool {
        uninstall(system, backup) == Outcome::FINISHED
    }

    pub fn request(microphone: &Endpoint) -> Request<'_> {
        Request {
            microphone: Some(microphone.guid()),
            allow_unsigned: false,
            mode: None,
            slot: None,
            verify: true,
            replace: false,
            downgrade: false,
        }
    }

    /// A machine with one microphone whose driver registers no effects.
    pub fn bare_machine() -> MemoryRegistry {
        MemoryRegistry::default()
            .with(&format!(r"{}\{GUID}\Properties", names::CAPTURE), &[])
            .with(names::AUDIO, &[])
            .with(r"SOFTWARE\Classes\CLSID", &[])
            .with(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects", &[])
    }

    /// A machine whose microphone has effects of its driver in three
    /// slots, and enhancements switched off.
    pub fn vendor_machine() -> MemoryRegistry {
        bare_machine().with(
            &names::fx_key(GUID),
            &[
                (&names::fx(pid::STREAM), Value::string("{vendor sfx}")),
                (&names::fx(pid::MODE), Value::string("{vendor mfx}")),
                (&names::fx(pid::ENDPOINT), Value::string("{vendor efx}")),
                (
                    &names::modes(pid::STREAM),
                    Value::strings(&[names::MODE_DEFAULT]),
                ),
                (names::DISABLE_EFFECTS, Value::dword(1)),
            ],
        )
    }

    pub fn slot_value(system: &FakeSystem, pid: u32) -> Option<String> {
        system
            .get(&names::fx_key(GUID), &names::fx(pid))
            .unwrap()
            .and_then(|value| value.as_string())
    }

    pub const OURS: &str = "{00FC2DDE-A6EB-4EA6-AD32-98820846177C}";
    pub const EVERY_STREAM: &[StreamMode] = &StreamMode::ALL;

    #[test]
    fn the_endpoint_effect_is_used_where_it_works() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));

        assert_eq!(
            system.steps,
            [
                "stop audio",
                "prepare block",
                "install library",
                "start audio",
                "self-test",
                "remove libraries",
                "remove blocks"
            ]
        );
        assert!(system.audio_running);
        assert_eq!(system.mode(), Some(Mode::Probe));
        assert_eq!(slot_value(&system, pid::ENDPOINT).as_deref(), Some(OURS));
        assert_eq!(
            system
                .get(&names::fx_key(GUID), &names::modes(pid::ENDPOINT))
                .unwrap(),
            Some(Value::strings(&[names::MODE_DEFAULT]))
        );
        // The class is registered completely.
        for (key, name, value) in registration(LIBRARY) {
            assert_eq!(system.get(&key, name).unwrap(), Some(value), "{key} {name}");
        }
        // The switch was explained and not touched.
        assert_eq!(system.get(names::AUDIO, names::SWITCH).unwrap(), None);
        assert!(system.said("DisableProtectedAudioDG"));
        assert!(system.said("Installed as endpoint effect (EFX)."));
        assert!(system.said("raw streams included"));
        assert!(system.said("12 dB"));

        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(journal.backup.slot.as_deref(), Some("efx"));
        assert_eq!(journal.backup.endpoint, microphone.id);
        assert_eq!(journal.backup.library.as_deref(), Some(LIBRARY));
        assert_eq!(journal.backup.build.as_deref(), Some("00000000000000ab"));
        assert_eq!(journal.backup.reaches.unwrap().reach(), Reach::Every);
        assert_eq!(
            system.stages,
            [
                Stage::Preparing,
                Stage::Trying { n: 1, of: 4 },
                Stage::Testing
            ]
        );
    }

    #[test]
    fn the_registration_is_the_documented_set_of_values() {
        let values = registration(r"C:\x\deinklang_apo.dll");
        let names: Vec<&str> = values.iter().map(|(_, name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "",
                "",
                "ThreadingModel",
                "FriendlyName",
                "Copyright",
                "MajorVersion",
                "MinorVersion",
                "Flags",
                "MinInputConnections",
                "MaxInputConnections",
                "MinOutputConnections",
                "MaxOutputConnections",
                "MaxInstances",
                "NumAPOInterfaces",
                "APOInterface0",
            ]
        );
        let value = |name: &str| {
            values
                .iter()
                .rev()
                .find(|(_, existing, _)| *existing == name)
                .map(|(_, _, value)| value.clone())
                .unwrap()
        };
        assert_eq!(value("MajorVersion"), Value::dword(1));
        assert_eq!(value("Flags"), Value::dword(0xF));
        assert_eq!(value("MaxInstances"), Value::dword(0xFFFF_FFFF));
        assert_eq!(
            value("APOInterface0"),
            Value::string("{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}")
        );
        assert_eq!(values[1].2, Value::string(r"C:\x\deinklang_apo.dll"));
        assert_eq!(value("ThreadingModel"), Value::string("Both"));
    }

    #[test]
    fn slots_are_tried_in_order_until_one_works_and_never_two_at_once() {
        let scratch = Scratch::new();
        // A driver that only runs legacy effects, and not for raw streams.
        let working: &[StreamMode] = &[StreamMode::Default, StreamMode::Communications];
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::PreMix, working)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));

        assert_eq!(
            system.steps,
            [
                "stop audio",
                "prepare block",
                "install library",
                "start audio",
                "self-test",
                "stop audio",
                "start audio",
                "self-test",
                "remove libraries",
                "remove blocks"
            ]
        );
        assert_eq!(slot_value(&system, pid::PRE_MIX).as_deref(), Some(OURS));
        // The failed attempt left nothing behind.
        assert_eq!(slot_value(&system, pid::ENDPOINT), None);
        assert_eq!(
            system
                .get(&names::fx_key(GUID), &names::modes(pid::ENDPOINT))
                .unwrap(),
            None
        );
        assert!(system.said("Trying the endpoint effect (EFX)."));
        assert!(system.said("Installed as legacy pre-mix effect (LFX)."));
        assert!(system.said("raw                 the effect did NOT run"));
        assert!(system.said("legacy slot"));
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(journal.backup.slot.as_deref(), Some("lfx"));
    }

    #[test]
    fn nothing_that_loads_means_everything_is_put_back() {
        for machine in [bare_machine(), vendor_machine()] {
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(machine.clone(), &[]);
            let microphone = microphone();
            let mut request = request(&microphone);
            request.allow_unsigned = true;
            assert!(!installed(&mut system, &scratch.file(), &request));

            assert_eq!(system.registry.contents(), machine.contents());
            assert_eq!(system.tests, 4, "all four slots were tried");
            assert!(system.audio_running);
            assert!(system.libraries.is_empty());
            assert_eq!(system.mode(), None);
            assert!(!scratch.file().exists());
            assert!(system.said("did not run the effect in any slot"));
            assert!(system.said("Everything is as it was before."));
            // The switch was set and it still did not load: say so.
            assert!(system.said("although the switch was set"));
        }
    }

    #[test]
    fn without_the_switch_a_failure_points_at_it() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[]);
        let microphone = microphone();
        assert!(!installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.said("--allow-unsigned"));
        assert!(!system.said("although the switch was set"));
    }

    #[test]
    fn the_switch_is_only_set_on_request_and_recorded() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        let mut request = request(&microphone);
        request.allow_unsigned = true;
        assert!(installed(&mut system, &scratch.file(), &request));
        assert_eq!(
            system.get(names::AUDIO, names::SWITCH).unwrap(),
            Some(Value::dword(1))
        );
        assert!(system.said("is set now"));

        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), bare_machine().contents());
        assert!(system.said("put back to what it was"));
    }

    #[test]
    fn a_switch_somebody_else_set_is_left_alone() {
        let scratch = Scratch::new();
        let machine = bare_machine().with(names::AUDIO, &[(names::SWITCH, Value::dword(1))]);
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        let mut request = request(&microphone);
        request.allow_unsigned = true;
        assert!(installed(&mut system, &scratch.file(), &request));
        assert!(system.said("is set already"));

        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), machine.contents());
        assert!(!system.said("put back to what it was"));
    }

    #[test]
    fn a_driver_s_effects_are_replaced_and_come_back_on_uninstall() {
        let scratch = Scratch::new();
        let machine = vendor_machine();
        // The endpoint slot is ignored on this driver; the stream slot works.
        let working: &[StreamMode] = &[StreamMode::Default];
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Stream, working)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));

        assert_eq!(slot_value(&system, pid::STREAM).as_deref(), Some(OURS));
        assert_eq!(
            slot_value(&system, pid::ENDPOINT).as_deref(),
            Some("{vendor efx}"),
            "the failed attempt was taken back"
        );
        // The driver's mode list stayed, enhancements are on.
        assert_eq!(
            system
                .get(&names::fx_key(GUID), &names::modes(pid::STREAM))
                .unwrap(),
            Some(Value::strings(&[names::MODE_DEFAULT]))
        );
        assert_eq!(
            system
                .get(&names::fx_key(GUID), names::DISABLE_EFFECTS)
                .unwrap(),
            None
        );
        assert!(system.said("Takes the place of the driver's effect {vendor sfx}"));
        assert!(system.said("Audio enhancements are switched off"));
        // With newer effects present, the legacy slot is not second.
        assert_eq!(system.tests, 2);

        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), machine.contents());
        assert_eq!(
            system.steps,
            [
                "stop audio",
                "remove libraries",
                "remove blocks",
                "start audio"
            ]
        );
        assert!(system.said("Deinklang's effect is removed."));
        assert!(!scratch.file().exists());
    }

    #[test]
    fn the_legacy_slot_puts_the_newer_effects_aside_and_back() {
        let scratch = Scratch::new();
        let machine = vendor_machine();
        let working: &[StreamMode] = &[StreamMode::Default];
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::PreMix, working)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert_eq!(system.tests, 4, "the legacy slot came last");
        for newer in [pid::STREAM, pid::MODE, pid::ENDPOINT] {
            assert_eq!(slot_value(&system, newer), None);
        }

        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), machine.contents());
    }

    #[test]
    fn a_missing_effects_key_is_created_and_removed_again() {
        let scratch = Scratch::new();
        let machine = bare_machine();
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
        assert!(!system.key_exists(&names::fx_key(GUID)).unwrap());
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.key_exists(&names::fx_key(GUID)).unwrap());
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), machine.contents());

        // Windows 11 24H2 puts keys of its own below a new FxProperties
        // key; then it has to stay.
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        let windows_own = format!(r"{}\{{08e54ab7}}\User", names::fx_key(GUID));
        system.registry.create_key(&windows_own).unwrap();
        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert!(system.said("in place: it is not empty"));
        assert!(system.values(&names::fx_key(GUID)).unwrap().is_empty());
        assert!(system.key_exists(&windows_own).unwrap());
    }

    #[test]
    fn a_step_that_fails_takes_the_installation_back() {
        for failing in ["install library", "prepare block", "start audio"] {
            let scratch = Scratch::new();
            let machine = vendor_machine();
            let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
            system.failing.push(failing);
            let microphone = microphone();
            assert!(!installed(
                &mut system,
                &scratch.file(),
                &request(&microphone)
            ));
            assert!(system.said(&format!("The installation failed: {failing} went wrong")));
            assert_eq!(system.registry.contents(), machine.contents(), "{failing}");
            assert!(system.libraries.is_empty());
            assert!(!scratch.file().exists());
            if failing == "start audio" {
                // The registry is back, but that is not "everything".
                assert!(system.said("Starting the audio services failed"));
                assert!(system.said("net start audiosrv"));
                assert!(system.said("The registry is as it was before."));
                assert!(!system.said("Everything is as it was before."));
            } else {
                assert!(system.audio_running, "{failing}");
                assert!(system.said("Everything is as it was before."));
            }
        }
    }

    #[test]
    fn a_microphone_without_its_registry_key_is_not_touched() {
        let scratch = Scratch::new();
        let microphone = microphone();
        // The key is missing, or it is there without what Windows keeps
        // in it: the identifier does not lead to the endpoint.
        for machine in [
            MemoryRegistry::default().with(names::CAPTURE, &[]),
            MemoryRegistry::default().with(&format!(r"{}\{GUID}", names::CAPTURE), &[]),
        ] {
            let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
            assert!(!installed(
                &mut system,
                &scratch.file(),
                &request(&microphone)
            ));
            assert!(system.steps.is_empty());
            assert!(system.registry.writes.is_empty());
            assert_eq!(system.registry.contents(), machine.contents());
            assert!(!scratch.file().exists());
            assert!(system.said("The registry has no key for Microphone (Scarlett 2i2 USB)"));
            assert!(system.said("Nothing was changed."));
        }

        // An identifier that names no key at all.
        let odd = Endpoint {
            id: "something".to_owned(),
            ..microphone
        };
        let mut system = FakeSystem::new(bare_machine(), &[]);
        system.endpoints = vec![odd.clone()];
        let mut request = request(&odd);
        request.microphone = Some("1");
        assert_eq!(
            install(&mut system, &scratch.file(), &request),
            Outcome::Failed
        );
        assert!(system.steps.is_empty());
    }

    #[test]
    fn a_registry_that_cannot_be_read_stops_the_installation_before_it_begins() {
        let scratch = Scratch::new();
        let microphone = microphone();
        for failing in ["registry read", "read values"] {
            let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
            system.failing.push(failing);
            assert!(!installed(
                &mut system,
                &scratch.file(),
                &request(&microphone)
            ));
            assert!(system.said("Cannot read the registry: cannot read. Nothing was changed."));
            assert!(system.steps.is_empty(), "{failing}");
            assert!(system.registry.writes.is_empty());
            assert!(!scratch.file().exists());
        }
    }

    #[test]
    fn the_window_is_asked_to_stay_open_before_the_sound_stops() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.said("Keep this window open"));
        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert!(system.said("Keep this window open"));
    }

    #[test]
    fn effects_windows_switched_off_during_the_attempts_are_switched_on_again() {
        for machine in [
            bare_machine(),
            bare_machine().with(
                &names::fx_key(GUID),
                &[
                    (&names::fx(pid::STREAM), Value::string("{vendor sfx}")),
                    // There, and saying "on".
                    (names::DISABLE_EFFECTS, Value::dword(0)),
                ],
            ),
        ] {
            let scratch = Scratch::new();
            // No slot loads, and with the third failure Windows gives up
            // on the microphone's effects.
            let mut system = FakeSystem::new(machine.clone(), &[]);
            system
                .windows_writes
                .push((3, names::DISABLE_EFFECTS, Value::dword(1)));
            let microphone = microphone();
            assert!(!installed(
                &mut system,
                &scratch.file(),
                &request(&microphone)
            ));
            assert_eq!(system.tests, 4, "the fourth slot was still tried");
            assert_eq!(system.registry.contents(), machine.contents());
            assert!(system.said("They are on again, as they were."));
            assert!(system.said("Everything is as it was before."));
            assert!(!scratch.file().exists());
        }

        // A slot that works after one that made Windows give up: the
        // value does not stay to keep the effect from running.
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::PreMix, EVERY_STREAM)]);
        system
            .windows_writes
            .push((1, names::DISABLE_EFFECTS, Value::dword(1)));
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert_eq!(
            system
                .get(&names::fx_key(GUID), names::DISABLE_EFFECTS)
                .unwrap(),
            None
        );
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), bare_machine().contents());
    }

    #[test]
    fn effects_switched_off_while_installed_are_as_before_after_uninstalling() {
        // Enhancements on before, in both ways the registry can say so.
        for before in [None, Some(Value::dword(0))] {
            let machine = match &before {
                None => bare_machine(),
                Some(value) => bare_machine().with(
                    &names::fx_key(GUID),
                    &[(names::DISABLE_EFFECTS, value.clone())],
                ),
            };
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
            let microphone = microphone();
            assert!(installed(
                &mut system,
                &scratch.file(),
                &request(&microphone)
            ));
            // Later the effect fails to start often enough.
            system
                .registry
                .set(
                    &names::fx_key(GUID),
                    names::DISABLE_EFFECTS,
                    &Value::dword(1),
                )
                .unwrap();
            system.fresh();
            assert!(removed(&mut system, &scratch.file()));
            assert!(system.said("They are on again, as they were."));
            assert_eq!(system.registry.contents(), machine.contents(), "{before:?}");
        }

        // Off before the installation: off again afterwards, and nothing
        // to say about it.
        let scratch = Scratch::new();
        let machine = vendor_machine();
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        system
            .registry
            .set(
                &names::fx_key(GUID),
                names::DISABLE_EFFECTS,
                &Value::dword(1),
            )
            .unwrap();
        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert!(!system.said("on again"));
        assert_eq!(system.registry.contents(), machine.contents());
    }

    #[test]
    fn effects_that_cannot_be_switched_on_again_keep_the_installation_whole() {
        let scratch = Scratch::new();
        let machine = bare_machine().with(
            &names::fx_key(GUID),
            &[(names::DISABLE_EFFECTS, Value::dword(0))],
        );
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        system
            .registry
            .set(
                &names::fx_key(GUID),
                names::DISABLE_EFFECTS,
                &Value::dword(1),
            )
            .unwrap();
        let there = system.registry.contents();

        system.failing.push("registry set");
        system.fresh();
        assert!(!removed(&mut system, &scratch.file()));
        assert!(system.said(&format!(
            r"Could not put back {}\{}: ",
            names::fx_key(GUID),
            names::DISABLE_EFFECTS
        )));
        assert!(system.said("backup was kept"));
        assert_eq!(system.registry.contents(), there);
        assert!(!system.libraries.is_empty());
        assert!(system.audio_running);

        system.failing.clear();
        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), machine.contents());
    }

    #[test]
    fn what_windows_left_in_the_key_is_not_called_as_before() {
        let scratch = Scratch::new();
        let machine = vendor_machine();
        let mut system = FakeSystem::new(machine.clone(), &[]);
        // Windows notes something of its own while the effect is tried.
        system
            .windows_writes
            .push((2, "{windows},1", Value::dword(7)));
        let microphone = microphone();
        assert!(!installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.said(
            "the microphone's effect settings are not what they were before: {windows},1 was \
             not there, is 7."
        ));
        assert!(!system.said("is as it was before"));
        // The installation's own changes are back all the same.
        let mut expected = machine;
        expected
            .set(&names::fx_key(GUID), "{windows},1", &Value::dword(7))
            .unwrap();
        assert_eq!(system.registry.contents(), expected.contents());
        assert!(!scratch.file().exists());
    }

    #[test]
    fn a_registry_that_refuses_takes_the_installation_back() {
        let scratch = Scratch::new();
        let machine = bare_machine();
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
        system.registry.refuse.push("FxProperties".to_owned());
        let microphone = microphone();
        assert!(!installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.said("access denied"));
        assert_eq!(system.registry.contents(), machine.contents());
        assert!(system.audio_running);
        assert!(!scratch.file().exists());
    }

    #[test]
    fn an_incomplete_way_back_keeps_the_backup_and_the_effect_whole() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Stream, EVERY_STREAM)]);
        let microphone = microphone();
        let mut request = request(&microphone);
        request.slot = Some(Slot::Stream);
        assert!(installed(&mut system, &scratch.file(), &request));
        let there = system.registry.contents();

        system.registry.refuse.push("FxProperties".to_owned());
        system.fresh();
        assert!(!removed(&mut system, &scratch.file()));
        assert!(system.said("Could not put back"));
        assert!(system.said("backup was kept"));
        assert!(!system.said("is removed"));
        assert!(!system.said("leftover"));
        assert!(scratch.file().exists());
        assert!(system.audio_running);
        // The microphone still names the effect, and the effect is still
        // there to be found: registered, with its library.
        assert_eq!(slot_value(&system, pid::STREAM).as_deref(), Some(OURS));
        assert_eq!(system.registry.contents(), there);
        assert!(!system.libraries.is_empty());
        assert_eq!(system.mode(), Some(Mode::Probe));
        assert_eq!(system.steps, ["stop audio", "start audio"]);

        system.registry.refuse.clear();
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), bare_machine().contents());
        assert!(system.libraries.is_empty());
    }

    #[test]
    fn a_value_that_cannot_be_written_back_is_not_swept_away_instead() {
        let scratch = Scratch::new();
        let machine = vendor_machine();
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));

        // Values can be deleted but not written: the driver's effect
        // cannot come back into the slot.
        system.failing.push("registry set");
        system.fresh();
        assert!(!removed(&mut system, &scratch.file()));
        assert!(system.said("Could not put back"));
        assert!(!system.said("leftover"));
        assert_eq!(
            slot_value(&system, pid::ENDPOINT).as_deref(),
            Some(OURS),
            "still ours, for the next run to replace"
        );
        assert!(!system.libraries.is_empty());
        assert!(scratch.file().exists());

        system.failing.clear();
        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(
            slot_value(&system, pid::ENDPOINT).as_deref(),
            Some("{vendor efx}")
        );
        assert_eq!(system.registry.contents(), machine.contents());
        assert!(!scratch.file().exists());
    }

    #[test]
    fn an_installation_that_cannot_be_taken_back_stays_whole() {
        let scratch = Scratch::new();
        let machine = vendor_machine();
        // The slot does not load, and when it is to be taken back the
        // registry has stopped taking values.
        let mut system = FakeSystem::new(machine.clone(), &[]);
        let microphone = microphone();
        let mut request = request(&microphone);
        request.slot = Some(Slot::Endpoint);
        system.locks_after_test = true;
        assert!(!installed(&mut system, &scratch.file(), &request));
        assert!(system.said("The installation failed"));
        assert!(system.said("Could not put back"));
        assert!(system.said("backup was kept"));
        assert!(!system.said("as it was before"));
        assert_eq!(slot_value(&system, pid::ENDPOINT).as_deref(), Some(OURS));
        assert!(
            !system.libraries.is_empty(),
            "the library stays with its registration"
        );
        assert!(system.key_exists(&names::class_key()).unwrap());
        assert!(system.key_exists(&names::apo_key()).unwrap());
        assert!(scratch.file().exists());
        assert!(system.audio_running);

        system.registry.refuse.clear();
        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), machine.contents());
        assert!(system.libraries.is_empty());
    }

    #[test]
    fn a_slot_can_be_forced_and_left_untested() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        let mut request = request(&microphone);
        request.slot = Some(Slot::Mode);
        request.verify = false;
        request.mode = Some(Mode::Chain);
        assert!(installed(&mut system, &scratch.file(), &request));
        assert_eq!(system.tests, 0);
        assert_eq!(slot_value(&system, pid::MODE).as_deref(), Some(OURS));
        assert_eq!(system.mode(), Some(Mode::Chain));
        assert!(system.said("Not tested, as asked."));
        assert!(system.said("voice chain"));

        // Forced and tested: no falling back to a slot that would work.
        assert!(removed(&mut system, &scratch.file()));
        request.verify = true;
        system.fresh();
        assert!(!installed(&mut system, &scratch.file(), &request));
        assert_eq!(system.tests, 1);
        assert_eq!(system.registry.contents(), bare_machine().contents());
    }

    #[test]
    fn an_object_that_is_busy_counts_as_loaded() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[]);
        system.busy = true;
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.said("already running for another program"));
        assert_eq!(slot_value(&system, pid::ENDPOINT).as_deref(), Some(OURS));
    }

    #[test]
    fn leftovers_without_a_backup_are_swept_away() {
        let scratch = Scratch::new();
        let other = "{6b4e9d1c-0002-4a5b-8c7d-112233445566}";
        let clean = bare_machine().with(
            &names::fx_key(other),
            &[(&names::fx(pid::STREAM), Value::string("{vendor}"))],
        );
        // An installation whose backup was lost: the object in a slot of
        // two microphones, in whatever case, and both registrations.
        let dirty = clean
            .clone()
            .with(
                &names::fx_key(GUID),
                &[(&names::fx(pid::STREAM), Value::string(&OURS.to_lowercase()))],
            )
            .with(
                &names::fx_key(other),
                &[
                    (&names::fx(pid::STREAM), Value::string("{vendor}")),
                    (&names::fx(pid::ENDPOINT), Value::string(OURS)),
                ],
            )
            .with(&names::server_key(), &[("", Value::string("somewhere"))])
            .with(&names::apo_key(), &[("Flags", Value::dword(15))]);

        let mut system = FakeSystem::new(dirty, &[]);
        assert!(removed(&mut system, &scratch.file()));
        assert!(system.said("There is no backup"));
        let leftovers = system
            .said
            .iter()
            .filter(|line| line.contains("leftover"))
            .count();
        assert_eq!(leftovers, 4);
        // On the disk too, before the library went.
        system.registry.lose_power();
        // The key the object's value was in stays, empty.
        let expected = clean.with(&names::fx_key(GUID), &[]);
        assert_eq!(system.registry.contents(), expected.contents());

        // Installing sweeps as well, so that the object never ends up in
        // two slots.
        let stale = bare_machine().with(
            &names::fx_key(GUID),
            &[(&names::fx(pid::STREAM), Value::string(OURS))],
        );
        let mut system = FakeSystem::new(stale, &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert_eq!(slot_value(&system, pid::STREAM), None);
        assert!(system.said("leftover"));
    }

    #[test]
    fn a_backup_that_cannot_be_read_stops_the_uninstall() {
        let scratch = Scratch::new();
        std::fs::write(scratch.file(), "version = 99\n").unwrap();
        let mut system = FakeSystem::new(bare_machine(), &[]);
        assert!(!removed(&mut system, &scratch.file()));
        assert!(system.steps.is_empty());
        assert!(system.said("The backup cannot be read"));

        // And installing over it is refused as well.
        let microphone = microphone();
        assert!(!installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.steps.is_empty());
    }

    #[test]
    fn a_backup_somebody_has_open_stops_the_installation_and_says_what_to_do() {
        let refused = |error| found(Err(error)).err().unwrap();
        let (outcome, reason) = refused(io::ErrorKind::ResourceBusy.into());
        assert_eq!(outcome, Outcome::Unreadable);
        assert!(reason.contains(text::IN_USE), "{reason}");
        // An interrupted run may be behind it, which cannot be seen.
        assert!(reason.ends_with(text::WITHOUT_SOUND), "{reason}");
        let (outcome, reason) = refused(io::Error::other("broken"));
        assert_eq!(outcome, Outcome::Unreadable);
        assert!(reason.contains("cannot be read: broken. If"), "{reason}");
    }

    #[test]
    fn a_backup_that_cannot_be_written_stops_the_installation() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[]);
        let microphone = microphone();
        let nowhere = scratch.0.join("missing").join("backup.toml");
        assert!(!installed(&mut system, &nowhere, &request(&microphone)));
        assert!(system.steps.is_empty());
        assert!(system.said("Cannot write the backup"));
    }

    #[test]
    fn steps_that_fail_while_uninstalling_are_reported_and_passed() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));

        system.fresh();
        system.failing = vec!["stop audio", "remove libraries", "remove blocks"];
        assert!(removed(&mut system, &scratch.file()));
        assert!(system.said("Stopping the audio services failed: stop audio went wrong"));
        assert!(system.said("Removing the library failed"));
        assert!(system.said("Removing the shared block failed"));
        assert_eq!(system.registry.contents(), bare_machine().contents());

        // A registry that cannot even be searched is not "removed", and
        // what a microphone might still name stays.
        system.fresh();
        system.libraries.insert(LIBRARY.to_owned());
        system.failing = vec!["list keys"];
        assert!(!removed(&mut system, &scratch.file()));
        assert!(system.said("Looking for leftovers failed: cannot list keys"));
        assert!(!system.libraries.is_empty());
        assert!(system.audio_running);
        assert!(!system.said("is removed"));
    }

    /// Asserts that an installation is refused with `outcome` before it
    /// changed anything, the sound included; returns what was said.
    fn assert_refused(mut system: FakeSystem, wanted: &str, outcome: Outcome) -> String {
        let scratch = Scratch::new();
        let machine = system.registry.contents();
        let request = Request {
            microphone: Some(wanted),
            ..request(&microphone())
        };
        assert_eq!(install(&mut system, &scratch.file(), &request), outcome);
        assert_eq!(system.changes, 0);
        assert!(system.others_tried.is_empty());
        assert!(system.registry.writes.is_empty());
        assert_eq!(system.registry.contents(), machine);
        assert!(system.audio_running);
        for file in journal::files(&scratch.file()) {
            assert!(!file.exists());
        }
        let said = system.said.join("\n");
        assert!(said.ends_with("Nothing was changed."), "{said}");
        said
    }

    #[test]
    fn what_can_be_known_before_the_first_change_is_checked_before_it() {
        let machine = || FakeSystem::new(vendor_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);

        let mut system = machine();
        system.library_missing = true;
        let said = assert_refused(system, GUID, Outcome::PartMissing);
        assert!(said.contains("without the effect inside"));

        let said = assert_refused(machine(), "webcam", Outcome::NoSuchMicrophone);
        assert!(said.contains("No microphone matches"));

        let mut system = machine();
        system.endpoints[0].presence = Presence::Unplugged;
        let said = assert_refused(system, GUID, Outcome::MicrophoneUnavailable);
        assert!(said.contains("is unplugged"));

        let mut system = machine();
        system.microphone_fault = Some(StreamFault::Unavailable("it is silent".to_owned()));
        let said = assert_refused(system, GUID, Outcome::MicrophoneUnavailable);
        assert!(said.contains("cannot be tested: it is silent."));

        let mut system = machine();
        system.microphone_fault = Some(StreamFault::Denied("privacy".to_owned()));
        let said = assert_refused(system, GUID, Outcome::MicrophoneDenied);
        assert!(said.contains("cannot be recorded from: privacy."));

        // An effect that is not Deinklang's, and so not repaired by it.
        let mut system = machine();
        system.microphone_fault = Some(stream_fault(0x8007_00C1, "no library".to_owned()));
        let said = assert_refused(system, GUID, Outcome::MicrophoneUnavailable);
        assert!(said.contains("cannot be tested: no library."));
        assert!(said.contains(text::SHUT_BY_ANOTHER));

        let mut system = machine();
        system.microphone_fault = Some(stream_fault(0x8000_4005, "unspecified".to_owned()));
        let said = assert_refused(system, GUID, Outcome::MicrophoneUnavailable);
        assert!(said.contains("cannot be tested: unspecified."));
        assert!(!said.contains(text::SHUT_BY_ANOTHER));

        let mut system = machine();
        system.failing.push("list microphones");
        let said = assert_refused(system, GUID, Outcome::Failed);
        assert!(said.contains("`start-audio`"));
    }

    #[test]
    fn without_the_test_the_microphone_is_not_tried_either() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[]);
        system.microphone_fault = Some(StreamFault::Unavailable("it is silent".to_owned()));
        let microphone = microphone();
        let mut request = request(&microphone);
        request.slot = Some(Slot::Endpoint);
        request.verify = false;
        assert_eq!(
            install(&mut system, &scratch.file(), &request),
            Outcome::Done {
                reach: Reach::NotEvery,
                tested: false
            }
        );
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(journal.backup.reaches, None);
    }

    #[test]
    fn a_microphone_that_goes_away_or_stalls_is_not_taken_for_an_effect_that_does_not_load() {
        let gone = Verdict::Unavailable("it is gone".to_owned());
        for (from, verdict) in [
            (1, gone.clone()),
            (2, gone),
            (1, Verdict::NoAudio),
            (2, Verdict::NoAudio),
        ] {
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(vendor_machine(), &[]);
            system.unheard_from_test = Some((from, verdict));
            let microphone = microphone();
            assert_eq!(
                install(&mut system, &scratch.file(), &request(&microphone)),
                Outcome::MicrophoneUnavailable
            );
            assert_eq!(system.tests, from, "no further slot was tried");
            assert!(system.said("Not enough audio arrived"));
            assert_eq!(system.stages.last(), Some(&Stage::PuttingBack));
            assert_eq!(system.registry.contents(), vendor_machine().contents());
            assert!(system.audio_running);
            assert!(!system.said("The likely reason"));
            assert!(!scratch.file().exists());
        }
    }

    /// A machine whose audio engine cannot load the library in any slot.
    fn unloadable(verdict: &Verdict) -> FakeSystem {
        let mut system = FakeSystem::new(vendor_machine(), &[]);
        system.broken.push(BUILD);
        for slot in Slot::ALL {
            system.refused.push((slot, EVERY_STREAM, verdict.clone()));
        }
        system
    }

    #[test]
    fn a_library_that_cannot_be_loaded_is_not_taken_for_a_silent_microphone() {
        for consent in [false, true] {
            let scratch = Scratch::new();
            let mut system = unloadable(&no_library());
            let microphone = microphone();
            let mut request = request(&microphone);
            request.allow_unsigned = consent;
            assert_eq!(
                install(&mut system, &scratch.file(), &request),
                Outcome::NothingLoaded { consent }
            );
            assert_eq!(system.tests, 4, "every slot was tried");
            assert!(system.said("did NOT open, Windows could not load or start an effect"));
            assert!(system.said("Its reason: %1 is not a valid Win32 application."));
            assert!(system.said(text::nothing_loaded(consent)));
            assert!(!system.said("Not enough audio arrived"));
            assert_eq!(system.registry.contents(), vendor_machine().contents());
            assert!(!scratch.file().exists());
        }
    }

    #[test]
    fn a_microphone_taken_away_after_a_library_that_does_not_load_is_still_told() {
        let scratch = Scratch::new();
        let mut system = unloadable(&no_library());
        let gone = not_opened(0x8889_0004, "it is gone".to_owned());
        system.unheard_from_test = Some((2, gone));
        let microphone = microphone();
        assert_eq!(
            install(&mut system, &scratch.file(), &request(&microphone)),
            Outcome::MicrophoneUnavailable
        );
        assert_eq!(system.tests, 2);
        assert!(system.said(text::UNTESTABLE));
        assert!(!system.said(text::nothing_loaded(false)));
    }

    #[test]
    fn an_error_that_fits_the_effect_and_the_microphone_is_said_to_do_so() {
        for consent in [false, true] {
            let scratch = Scratch::new();
            let denied = not_opened(0x8007_0005, "Access is denied.".to_owned());
            let mut system = unloadable(&denied);
            let microphone = microphone();
            let mut request = request(&microphone);
            request.allow_unsigned = consent;
            assert_eq!(
                install(&mut system, &scratch.file(), &request),
                Outcome::MicrophoneUnavailable
            );
            assert_eq!(system.tests, 1, "no further slot was tried");
            assert!(system.said(&text::unclear(consent, true, false)));
            assert!(!system.said(text::UNTESTABLE));
            assert_eq!(system.registry.contents(), vendor_machine().contents());
            assert!(!scratch.file().exists());
        }
    }

    /// `docs/windows-trial.md`, by its paragraphs and points, each on one
    /// line.
    fn sheet() -> Vec<String> {
        let sheet = include_str!("../../../docs/windows-trial.md").replace("\r\n", "\n");
        sheet
            .replace("\n* ", "\n\n* ")
            .split("\n\n")
            .map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    }

    #[test]
    fn the_trial_sheet_tells_what_follows_from_each_answer_of_an_ordinary_recording() {
        let sheet = sheet();
        let about = |quotes: [&str; 2]| {
            let mut parts = sheet
                .iter()
                .filter(|part| quotes.iter().all(|quote| part.contains(quote)));
            let part = parts.next();
            assert!(part.is_some() && parts.next().is_none(), "{quotes:?}");
            part.unwrap()
        };
        let not_enough = "Not enough audio arrived from the microphone";
        let opened = "An ordinary recording opened before the installation and does not open";
        let refused = "With the effect in this slot an ordinary recording does not open";
        for (verdict, answer, says, tests) in [
            (
                no_library(),
                "did NOT open, Windows could not load or start an effect",
                refused,
                4,
            ),
            (
                Verdict::NoAudio,
                "hardly any audio arrived from the microphone",
                not_enough,
                1,
            ),
            (
                not_opened(0x8889_0004, "it is gone".to_owned()),
                "could not be tested",
                not_enough,
                1,
            ),
            (
                not_opened(0x8007_0005, "Access is denied.".to_owned()),
                "could not be tested",
                opened,
                1,
            ),
        ] {
            let scratch = Scratch::new();
            let mut system = unloadable(&verdict);
            install(&mut system, &scratch.file(), &request(&microphone()));
            assert_eq!(system.tests, tests, "{says}");
            for wanted in [refused, not_enough, opened] {
                assert_eq!(system.said(wanted), wanted == says, "{verdict:?}: {wanted}");
            }
            let line = system.said.iter().find(|line| line.contains(answer));
            assert!(line.unwrap().trim_start().starts_with("default"));
            let part = about([answer, says]);
            assert_eq!(part.contains("tries the next place"), tests > 1, "{part}");
        }
        let stops = about(["The first kind, `default`,", "no further place is tried"]);
        assert!(stops.contains("whatever the other kinds showed"), "{stops}");
    }

    const ORDINARY: &[StreamMode] = &[StreamMode::Default, StreamMode::Communications];

    /// The driver's own effect is broken, for which Windows had switched the
    /// microphone's effects off; with Deinklang's in the endpoint slot it
    /// comes back.
    #[test]
    fn a_slot_in_which_recordings_no_longer_open_is_not_kept_though_the_effect_runs() {
        for streams in [ORDINARY, &ORDINARY[1..]] {
            let scratch = Scratch::new();
            let working = [(Slot::Endpoint, EVERY_STREAM), (Slot::Mode, ORDINARY)];
            let mut system = FakeSystem::new(vendor_machine(), &working);
            system.shut.push((Slot::Endpoint, streams, no_library()));
            let microphone = microphone();
            assert_eq!(
                install(&mut system, &scratch.file(), &request(&microphone)),
                Outcome::Done {
                    reach: Reach::NotEvery,
                    tested: true
                }
            );
            assert_eq!(system.attached(&microphone.id), [Slot::Mode]);
            assert!(!system.said("Installed as endpoint effect"));
            let words = "%1 is not a valid Win32 application. (0x800700C1)";
            let ordinary = streams == ORDINARY;
            let other = text::locked_out("communications", Earlier::Opened, words);
            assert_eq!(system.said(&text::refused(words)), ordinary);
            assert_eq!(system.said(&other), !ordinary);
        }
    }

    #[test]
    fn if_recordings_are_locked_out_in_every_slot_nothing_stays() {
        for consent in [false, true] {
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
            system.shut.push((Slot::Endpoint, ORDINARY, no_library()));
            let microphone = microphone();
            let mut request = request(&microphone);
            request.allow_unsigned = consent;
            assert_eq!(
                install(&mut system, &scratch.file(), &request),
                Outcome::NothingLoaded { consent }
            );
            assert_eq!(system.tests, 4, "every slot was tried");
            assert!(system.said(text::ONLY_LOCKS_OUT));
            // It ran, so its signature is not what is in the way.
            assert!(!system.said("did not run the effect in any slot"));
            assert!(!system.said(text::nothing_loaded(consent)));
            assert_eq!(system.registry.contents(), vendor_machine().contents());
            assert!(!scratch.file().exists());
        }
    }

    #[test]
    fn if_only_one_slot_was_to_be_tried_nothing_is_said_of_the_others() {
        for locks_out in [false, true] {
            let scratch = Scratch::new();
            // Another slot would do.
            let working = [(Slot::Endpoint, EVERY_STREAM), (Slot::Mode, EVERY_STREAM)];
            let mut system = FakeSystem::new(vendor_machine(), &working[1 - locks_out as usize..]);
            let chats = &[StreamMode::Communications];
            system.shut.push((Slot::Endpoint, chats, no_library()));
            if !locks_out {
                system.shut.clear();
            }
            let microphone = microphone();
            let mut asked = request(&microphone);
            asked.slot = Some(Slot::Endpoint);
            assert_eq!(
                install(&mut system, &scratch.file(), &asked),
                Outcome::NothingLoaded { consent: false }
            );
            assert_eq!(system.tests, 1);
            assert!(system.said(text::no_slot(locks_out, true)));
            // The effects were off, which matters only if it ran at all.
            assert_eq!(system.said(text::MEASURED_WHILE_OFF), locks_out);
            assert!(!system.said(text::NO_SLOT_RUNS) && !system.said(text::ONLY_LOCKS_OUT));
            // And what is suggested works.
            asked.slot = None;
            asked.replace = true;
            assert!(installed(&mut system, &scratch.file(), &asked));
        }
    }

    const CHATS: &[StreamMode] = &[StreamMode::Communications];

    /// A machine whose driver has a broken effect in the mode slot, with
    /// which voice chats do not open, and with the effects switched on.
    /// Deinklang's runs in every slot.
    fn with_a_broken_driver(verdict: Verdict) -> FakeSystem {
        let mut machine = vendor_machine();
        let on = Value::dword(0);
        machine
            .set(&names::fx_key(GUID), names::DISABLE_EFFECTS, &on)
            .unwrap();
        machine.flush().unwrap();
        let mut system = FakeSystem::new(machine, &Slot::ALL.map(|slot| (slot, EVERY_STREAM)));
        system.broken_driver = Some((Slot::Mode, CHATS, verdict));
        system
    }

    fn kept_reaches(backup: &Path) -> Reaches {
        let journal = Journal::load(backup).unwrap().unwrap();
        journal.backup.reaches.unwrap()
    }

    #[test]
    fn what_did_not_open_before_the_installation_does_not_keep_it_out() {
        let unclear = not_opened(0x8000_4005, "Unspecified error".to_owned());
        for (before, slot) in [
            (no_library(), None),
            (no_library(), Some(Slot::Endpoint)),
            (unclear, None),
        ] {
            let scratch = Scratch::new();
            let mut system = with_a_broken_driver(before);
            let original = system.registry.contents();
            system.shut.push((Slot::Endpoint, CHATS, no_library()));
            let microphone = microphone();
            let mut asked = request(&microphone);
            asked.slot = slot;
            assert_eq!(
                install(&mut system, &scratch.file(), &asked),
                Outcome::Done {
                    reach: Reach::NotEvery,
                    tested: true
                }
            );
            assert_eq!(system.attached(&microphone.id), [Slot::Endpoint]);
            assert_eq!(system.tests, 1, "one pause of the sound");
            assert_eq!(system.others_tried, EVERY_STREAM[1..]);
            // Before the sound stops.
            let before = text::shut_from_the_start(CHATS, false);
            let at = |line: &str| system.said.iter().position(|said| said == line);
            assert!(at(&before) < at(&text::keep_open(false)));
            assert!(at(&before).is_some());
            // By Windows' reason it is not the microphone.
            assert!(!system.said(&text::unheard_from_the_start(CHATS)));
            assert!(system.said(&text::still_shut(CHATS)));
            assert!(system.said(&text::kept_though_shut(CHATS, OtherSlots::Untried)));
            assert!(!system.said(text::LOOKING_ON));
            let reaches = kept_reaches(&scratch.file());
            assert_eq!(reaches.communications, Reached::StillShut);

            // Nothing to repair, and the sound stays.
            system.fresh();
            let plain = Request {
                microphone: None,
                ..request(&microphone)
            };
            assert_eq!(
                install(&mut system, &scratch.file(), &plain),
                Outcome::AlreadyThere
            );
            assert!(!system.steps.contains(&"stop audio".to_owned()));
            assert!(system.others_tried.is_empty(), "nothing is tried twice");
            assert!(system.said(&text::kept_though_shut(CHATS, OtherSlots::Untried)));
            assert!(removed(&mut system, &scratch.file()));
            assert_eq!(system.registry.contents(), original);
        }
    }

    fn switch_effects(system: &mut FakeSystem, off: u32) {
        let key = names::fx_key(GUID);
        let value = Value::dword(off);
        let registry = &mut system.registry;
        registry.set(&key, names::DISABLE_EFFECTS, &value).unwrap();
        registry.flush().unwrap();
    }

    #[test]
    fn a_kind_that_fails_for_no_telling_reason_before_and_after_is_not_passed_over_in_silence() {
        let unclear = not_opened(0x8000_4005, "Unspecified error".to_owned());
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(unclear);
        let microphone = microphone();
        let mut asked = request(&microphone);
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
        assert!(system.said(&text::kept_though_shut(CHATS, OtherSlots::LeftAlone)));
        assert!(!system.said(&text::maybe_locked_out(CHATS)));
        let reaches = kept_reaches(&scratch.file());
        assert_eq!(reaches.communications, Reached::StillShut);
        // Nor does the next run advise what does not help.
        system.fresh();
        assert_eq!(
            install(&mut system, &scratch.file(), &asked),
            Outcome::AlreadyThere
        );
        assert!(system.said(&text::kept_though_shut(CHATS, OtherSlots::LeftAlone)));
        // It was noted, so a clearer answer is nothing to repair.
        system.broken_driver = Some((Slot::Mode, CHATS, no_library()));
        assert_eq!(
            install(&mut system, &scratch.file(), &asked),
            Outcome::AlreadyThere
        );
        // Who wants every kind to open is not given a slot by trial and error,
        // and hears why.
        let unclear = not_opened(0x8000_4005, "Unspecified error".to_owned());
        system.broken_driver = Some((Slot::Mode, CHATS, unclear));
        asked.replace = true;
        system.fresh();
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
        assert_eq!(system.attached(&microphone.id), [Slot::Endpoint]);
        assert_eq!(system.tests, 1);
        let kept = text::kept_though_shut(CHATS, OtherSlots::LeftAlone);
        assert!(system.said(&kept), "{:?}", system.said);
    }

    /// As seen on Windows 11 26H2, with every slot but that of the broken effect.
    #[test]
    fn a_search_does_not_cost_the_microphone_that_works() {
        let unclear = || not_opened(0x8000_4005, "Unspecified error".to_owned());
        let gone = || not_opened(0x8889_000F, "words".to_owned());
        for (verdict, slot, tests) in [
            (unclear(), Slot::Endpoint, 1),
            (gone(), Slot::Endpoint, 1),
            // Every kind is refused on the way, but behind that is the slot in
            // which the broken effect makes room.
            (no_library(), Slot::Mode, 3),
        ] {
            let scratch = Scratch::new();
            let mut system = with_a_broken_driver(verdict.clone());
            system.drops_formats = Some(Slot::Stream);
            let microphone = microphone();
            let mut asked = request(&microphone);
            assert!(installed(&mut system, &scratch.file(), &asked));
            asked.replace = true;
            system.fresh();
            assert!(installed(&mut system, &scratch.file(), &asked));
            assert_eq!(system.attached(&microphone.id), [slot], "{verdict:?}");
            assert_eq!(system.tests, tests, "{verdict:?}");
            assert!(!system.formats_dropped, "{verdict:?}");
            let ordinary = system.try_microphone(&microphone.id, StreamMode::Default);
            assert_eq!(ordinary, Ok(()), "{verdict:?}");
        }
    }

    /// The fault that is played above has to be the one that was seen.
    #[test]
    fn once_the_formats_are_dropped_the_way_back_opens_nothing() {
        let unclear = not_opened(0x8000_4005, "Unspecified error".to_owned());
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(unclear);
        system.drops_formats = Some(Slot::Stream);
        let microphone = microphone();
        let mut asked = request(&microphone);
        assert!(installed(&mut system, &scratch.file(), &asked));
        (asked.replace, asked.slot) = (true, Some(Slot::Stream));
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        assert_eq!(system.attached(&microphone.id), [Slot::Endpoint]);
        let opens = |system: &mut FakeSystem| {
            system
                .try_microphone(&microphone.id, StreamMode::Default)
                .is_ok()
        };
        assert!(system.said(text::BACK_UNCLEAR) && !opens(&mut system));
        assert!(removed(&mut system, &scratch.file()));
        system.wait_for_microphone(&microphone.id).unwrap();
        assert!(!opens(&mut system), "not even without Deinklang");
    }

    #[test]
    fn a_search_turns_back_at_a_slot_in_which_a_kind_fails_for_no_telling_reason() {
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(no_library());
        let unclear = not_opened(0x8000_4005, "Unspecified error".to_owned());
        system.shut.push((Slot::Stream, CHATS, unclear));
        let microphone = microphone();
        let mut asked = request(&microphone);
        asked.replace = true;
        assert!(installed(&mut system, &scratch.file(), &asked));
        assert!(system.said(text::SEARCH_ENDED));
        assert_eq!(
            system.tests, 3,
            "the first, the second, and the first again"
        );
        assert_eq!(system.attached(&microphone.id), [Slot::Endpoint]);
    }

    #[test]
    fn that_a_kind_opens_while_the_effects_are_off_does_not_strike_it_from_the_note() {
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(no_library());
        let microphone = microphone();
        let asked = request(&microphone);
        for (off, reached) in [
            (0, Reached::StillShut),
            (1, Reached::StillShut),
            (0, Reached::Ran),
        ] {
            switch_effects(&mut system, off);
            if reached == Reached::Ran {
                system.broken_driver = None;
            }
            system.fresh();
            let outcome = install(&mut system, &scratch.file(), &asked);
            // The endpoint slot runs in spite of the switch.
            let last = system.said.last().unwrap();
            assert!(system.tests == 1, "{last}");
            assert_eq!(system.said(text::ENHANCEMENTS_OFF_BUT_RUNS), off == 1);
            assert!(outcome == Outcome::AlreadyThere || reached == Reached::StillShut);
            assert_eq!(kept_reaches(&scratch.file()).communications, reached);
        }

        // Something new to repair there is still a reason to look for a slot
        // in which every kind opens.
        system.shut.push((Slot::Endpoint, CHATS, no_library()));
        switch_effects(&mut system, 1);
        assert_eq!(
            install(&mut system, &scratch.file(), &asked),
            Outcome::FINISHED
        );
        assert!(system.said(text::LOOKING_ON));
        assert_ne!(system.attached(&microphone.id), [Slot::Endpoint]);
    }

    #[test]
    fn a_kind_that_opens_now_is_not_excused_by_a_note_because_the_effects_are_off() {
        const NEXT: u64 = 0xAC;
        let microphone = microphone();
        let asked = request(&microphone);
        for (build, there_is_one) in [(NEXT, true), (BUILD, true), (NEXT, false)] {
            let scratch = Scratch::new();
            let mut system = with_a_broken_driver(no_library());
            if !there_is_one {
                for slot in [Slot::Mode, Slot::PreMix] {
                    system.shut.push((slot, CHATS, no_library()));
                }
            }
            install(&mut system, &scratch.file(), &asked);
            assert_eq!(system.attached(&microphone.id), [Slot::Endpoint]);
            let reaches = kept_reaches(&scratch.file());
            assert_eq!(reaches.communications, Reached::StillShut);

            // As the setup advises, to see whether an effect is to blame.
            switch_effects(&mut system, 1);
            system.carries = build;
            system.endpoint_obeys = true;
            system.fresh();
            let outcome = install(&mut system, &scratch.file(), &asked);
            let when = format!("{build}, {there_is_one}: {outcome:?}");
            assert!(system.seen_open.contains(&CHATS[0]), "{when}");
            for untrue in ["did not before", "not before it either", "as before"] {
                assert!(!system.said(untrue), "{when}: {untrue}");
            }
            assert!(system.said("It opened before the installation."), "{when}");
            let reached = kept_reaches(&scratch.file()).communications;
            if there_is_one {
                // As without a note, and as with --replace.
                assert_eq!(outcome, Outcome::FINISHED, "{when}");
                assert_eq!(system.attached(&microphone.id), [Slot::Mode]);
                assert_eq!(system.registered(), Some(library_of(build)));
                assert_eq!(reached, Reached::Ran, "{when}");
                continue;
            }
            assert_eq!(outcome, Outcome::WentBack, "{when}");
            assert!(system.said(text::MEASURED_WHILE_OFF), "{when}");
            assert_eq!(system.tests, 5, "every slot, and the one before");
            assert_eq!(system.registered(), Some(library_of(BUILD)), "{when}");
            assert_eq!(system.attached(&microphone.id), [Slot::Endpoint]);
            assert_eq!(reached, Reached::StillShut, "it was so before that one");
            // Now the effects are on, and the next run sees it shut itself.
            system.fresh();
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
            assert_eq!(system.registered(), Some(library_of(NEXT)));
            let reached = kept_reaches(&scratch.file()).communications;
            assert_eq!(reached, Reached::StillShut);
        }
    }

    #[test]
    fn who_has_the_effects_switched_off_hears_what_lets_deinklang_stay() {
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(no_library());
        for slot in [Slot::Mode, Slot::PreMix] {
            system.shut.push((slot, CHATS, no_library()));
        }
        let microphone = microphone();
        let asked = request(&microphone);
        // The driver's effect does no harm before.
        switch_effects(&mut system, 1);
        for _ in 0..2 {
            system.fresh();
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert_eq!(outcome, Outcome::NothingLoaded { consent: false });
            assert!(system.said(text::MEASURED_WHILE_OFF));
        }
        // As that says.
        switch_effects(&mut system, 0);
        system.fresh();
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
        assert!(removed(&mut system, &scratch.file()));
        // With the effects on, that is not what is in the way.
        system.broken_driver = None;
        system.shut = Slot::ALL.map(|slot| (slot, CHATS, no_library())).into();
        system.fresh();
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert_eq!(outcome, Outcome::NothingLoaded { consent: false });
        assert!(!system.said(text::MEASURED_WHILE_OFF));
    }

    #[test]
    fn no_slot_is_looked_for_where_the_effect_only_did_not_run_because_the_effects_are_off() {
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(no_library());
        // Whatever the switch says, and the setup has said so.
        system.shut.push((Slot::Endpoint, CHATS, no_library()));
        let microphone = microphone();
        let asked = request(&microphone);
        install(&mut system, &scratch.file(), &asked);
        switch_effects(&mut system, 1);
        system.endpoint_obeys = true;
        system.fresh();
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
        assert!(system.said("because audio enhancements are switched off"));
        assert!(!system.said(text::LOOKING_ON));
        assert_eq!(system.attached(&microphone.id), [Slot::Endpoint]);
        assert_eq!(system.tests, 2, "before, and in the one slot");
    }

    #[test]
    fn where_the_effect_was_not_seen_to_run_a_slot_is_looked_for_in_which_every_kind_opens() {
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(no_library());
        let microphone = microphone();
        let mut asked = request(&microphone);
        asked.slot = Some(Slot::Stream);
        install(&mut system, &scratch.file(), &asked);
        assert_eq!(system.attached(&microphone.id), [Slot::Stream]);
        // The audio engine passes it by, with the effects switched on.
        system.working.retain(|(slot, _)| *slot != Slot::Stream);
        asked.slot = None;
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert!(system.said("because the audio engine does not run it"));
        // Not the endpoint slot, which would do for an update.
        assert!(system.said(text::LOOKING_ON));
        assert_eq!(outcome, Outcome::FINISHED);
        assert_eq!(system.attached(&microphone.id), [Slot::Mode]);
    }

    /// Numbers that look random and are the same every time (xorshift).
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, end: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 32) as usize % end
        }

        fn one_in(&mut self, n: usize) -> bool {
            self.below(n) == 0
        }

        fn fault(&mut self) -> (Slot, &'static [StreamMode], Verdict) {
            let kinds = [1..2, 2..3, 3..4, 1..3, 1..4, 0..1];
            // Ordinary recordings now and then: where they are refused, the
            // others hardly matter.
            let kinds = kinds[self.below(kinds.len())].clone();
            let verdict = match self.below(10) {
                0 | 1 => not_opened(0x8000_4005, "Unspecified error".to_owned()),
                2 => not_opened(0x8889_000F, "No endpoint".to_owned()),
                3 => Verdict::NoAudio,
                // Only raw mode can be missing.
                4 if kinds.start > 1 => Verdict::NotOffered,
                _ => no_library(),
            };
            (Slot::ALL[self.below(4)], &EVERY_STREAM[kinds], verdict)
        }
    }

    /// The same machine, whose installation has no note of a kind that did not
    /// open before it.
    fn without_the_note(system: &FakeSystem, backup: &Path) -> (FakeSystem, Scratch) {
        let scratch = Scratch::new();
        if let Some(mut journal) = Journal::load(backup).unwrap() {
            journal.save().unwrap();
            for (from, to) in journal::files(backup)
                .iter()
                .zip(journal::files(&scratch.file()))
            {
                if from.exists() {
                    std::fs::copy(from, to).unwrap();
                }
            }
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            let there = &mut journal.backup;
            let previous = there.previous.as_mut();
            let noted = previous.and_then(|previous| previous.reaches.as_mut());
            for reaches in noted.into_iter().chain(there.reaches.as_mut()) {
                for reached in [
                    &mut reaches.communications,
                    &mut reaches.raw,
                    &mut reaches.communications_raw,
                ] {
                    if *reached == Reached::StillShut {
                        *reached = Reached::Unknown;
                    }
                }
            }
            journal.save().unwrap();
        }
        (system.clone(), scratch)
    }

    /// What the driver, the builds, the user and the power do to one machine
    /// after another. Whatever a file remembers and however the switch for
    /// audio enhancements stands: no slot is kept that refuses a kind this run
    /// saw open before its first change, none that takes it away otherwise is
    /// kept without a word, and the search is the one of a machine without any
    /// note.
    #[test]
    fn no_slot_is_kept_that_shuts_what_the_same_run_saw_open() {
        // How often it came to that, with the effects on and off, for a kind
        // that was noted as shut.
        let mut tempted = [0; 2];
        for seed in 1..=600 {
            let mut dice = Dice(0x9E37_79B9_7F4A_7C15 ^ seed);
            let scratch = Scratch::new();
            let mut system = with_a_broken_driver(no_library());
            let microphone = microphone();
            for run in 0..5 {
                system.broken_driver = (!dice.one_in(4)).then(|| dice.fault());
                system.shut.clear();
                while dice.one_in(2) {
                    system.shut.push(dice.fault());
                }
                // One build has faults of its own.
                system.broken = vec![BUILD + 2];
                system.refused = Slot::ALL
                    .map(|slot| (slot, EVERY_STREAM, Verdict::Ran))
                    .to_vec();
                while dice.one_in(2) {
                    system.refused.push(dice.fault());
                }
                system.carries = BUILD + dice.below(3) as u64;
                system.endpoint_obeys = dice.one_in(2);
                let off = dice.below(2);
                switch_effects(&mut system, off as u32);
                system.fresh();
                let mut asked = request(&microphone);
                asked.replace = dice.one_in(4);
                asked.slot = dice.one_in(8).then(|| Slot::ALL[dice.below(4)]);
                if dice.one_in(5) {
                    ended(&mut system, 1 + dice.below(60), |system| {
                        install(system, &scratch.file(), &asked);
                    });
                    system.end_at = None;
                    continue;
                }

                let there = Journal::load(&scratch.file()).unwrap();
                let noted = there.map_or(Vec::new(), |journal| {
                    let there = journal.backup;
                    let previous = there.previous.and_then(|previous| previous.reaches);
                    let reaches = there.reaches.filter(|_| there.slot.is_some());
                    reaches.or(previous).unwrap_or_default().still_shut()
                });
                let (mut other, other_scratch) = without_the_note(&system, &scratch.file());
                let outcome = install(&mut system, &scratch.file(), &asked);
                let when = format!("seed {seed}, run {run}, off {off}: {outcome:?}");
                let open = &system.seen_open;
                if noted.iter().all(|kind| open.contains(kind)) {
                    let came_to = install(&mut other, &other_scratch.file(), &asked);
                    assert_eq!(came_to, outcome, "{when}");
                    assert_eq!(other.steps, system.steps, "{when}");
                    let slots = system.attached(&microphone.id);
                    assert_eq!(other.attached(&microphone.id), slots, "{when}");
                }
                let tried = |system: &FakeSystem| {
                    let end = system
                        .said
                        .iter()
                        .position(|line| line == text::NO_SLOT_RUNS);
                    let said = &system.said[..end.unwrap_or(system.said.len())];
                    let from = said.iter().position(|line| line.starts_with("Trying the "));
                    let said = said[from.unwrap_or(0)..].to_vec();
                    let slots = Slot::ALL.map(|slot| format!("Trying the {}.", slot.title()));
                    let all = slots.iter().all(|slot| said.contains(slot));
                    (all, said.iter().any(|line| line.contains("the effect ran")))
                };
                if system.said(text::NO_SLOT_RUNS) {
                    assert_eq!(tried(&system), (true, false), "{when}: {:#?}", system.said);
                }
                if !matches!(outcome, Outcome::Done { .. }) {
                    continue;
                }
                // Every search says how it ended, and only one thing.
                let ends = [
                    OtherSlots::AllTried,
                    OtherSlots::CutShort,
                    OtherSlots::LeftAlone,
                    OtherSlots::NotNeeded,
                    OtherSlots::Untried,
                ];
                let said = ends.map(|end| system.said(text::other_slots(end)));
                if asked.replace && asked.slot.is_none() {
                    assert_eq!(said.iter().filter(|said| **said).count(), 1, "{when}");
                    assert!(!said[4], "{when}");
                }
                assert!(!said[0] || tried(&system).0, "{when}");
                let kept = kept_reaches(&scratch.file()).still_shut();
                for kind in open {
                    tempted[off] += noted.contains(kind) as usize;
                    let now = system.shut_by_an_effect(&microphone.id, *kind);
                    assert!(!matches!(now, Some(Verdict::Refused(_))), "{when}");
                    let named = system.said("opened before the first change and, with")
                        || system.said("does not offer recordings of the kind");
                    assert!(now.is_none_or(|now| now == Verdict::Ran) || named, "{when}");
                    assert!(!kept.contains(kind), "{when}: {kind:?}");
                }
            }
        }
        assert!(tempted.into_iter().all(|times| times > 20), "{tempted:?}");
    }

    #[test]
    fn a_note_that_cannot_be_brought_up_to_date_does_not_cost_the_answer() {
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(no_library());
        let microphone = microphone();
        let asked = request(&microphone);
        install(&mut system, &scratch.file(), &asked);
        system.broken_driver = None;
        let [_, _, next] = journal::files(&scratch.file());
        std::fs::create_dir(&next).unwrap();
        assert_eq!(
            install(&mut system, &scratch.file(), &asked),
            Outcome::AlreadyThere
        );
        assert!(system.said("What opens now could not be noted"));
        let reaches = kept_reaches(&scratch.file());
        assert_eq!(reaches.communications, Reached::StillShut);
    }

    #[test]
    fn what_opened_before_because_the_effects_were_off_counts() {
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(no_library());
        // Windows, or the user, has switched off what is broken.
        system.registry = vendor_machine();
        let microphone = microphone();
        assert_eq!(
            install(&mut system, &scratch.file(), &request(&microphone)),
            Outcome::FINISHED
        );
        let words = "%1 is not a valid Win32 application. (0x800700C1)";
        let worse = text::locked_out("communications", Earlier::Opened, words);
        assert!(system.said(&worse), "{:?}", system.said);
        assert!(!system.said("Nothing was changed yet, and"));
        // The slot in which it takes the place of the broken one.
        assert_eq!(system.attached(&microphone.id), [Slot::Mode]);
        assert_eq!(system.tests, 3);
    }

    #[test]
    fn a_kind_of_which_nothing_was_known_before_counts() {
        for (before, named) in [
            (Verdict::NoAudio, true),
            (Verdict::NotOffered, false),
            (not_opened(0x8889_0004, "gone".to_owned()), true),
        ] {
            let scratch = Scratch::new();
            let mut system = with_a_broken_driver(before);
            let original = system.registry.contents();
            for slot in Slot::ALL {
                system.shut.push((slot, CHATS, no_library()));
            }
            let microphone = microphone();
            assert_eq!(
                install(&mut system, &scratch.file(), &request(&microphone)),
                Outcome::NothingLoaded { consent: false }
            );
            assert!(system.said("Whether it opened before is not known"));
            // Before the first change, unless there is no such kind.
            let first = &system.said[0];
            assert_eq!(first.starts_with("Installing on"), !named, "{first}");
            assert_eq!(first.starts_with("  communications "), named, "{first}");
            let unheard = text::unheard_from_the_start(CHATS);
            assert_eq!(system.said[1] == unheard, named, "{:?}", system.said);
            assert!(system.said(text::ONLY_LOCKS_OUT));
            assert!(!system.said(text::NOT_MEASURED));
            assert_eq!(system.registry.contents(), original);
        }
    }

    #[test]
    fn who_asks_for_it_gets_the_slot_in_which_everything_opens_if_there_is_one() {
        for there_is_one in [true, false] {
            let scratch = Scratch::new();
            let mut system = with_a_broken_driver(no_library());
            if !there_is_one {
                system.shut.push((Slot::Mode, CHATS, no_library()));
                system.shut.push((Slot::PreMix, CHATS, no_library()));
            }
            let microphone = microphone();
            let mut asked = request(&microphone);
            asked.replace = true;
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
            assert!(system.said(text::LOOKING_ON));
            let kept = text::kept_though_shut(CHATS, OtherSlots::AllTried);
            assert_eq!(system.said(&kept), !there_is_one);
            let (slot, tests) = if there_is_one {
                (Slot::Mode, 3)
            } else {
                // The first one once more, after all four.
                (Slot::Endpoint, 5)
            };
            assert_eq!(system.attached(&microphone.id), [slot]);
            assert_eq!(system.tests, tests);
            let count = tests as u32;
            let last = Stage::Trying { n: count, of: 5 };
            assert!(system.stages.contains(&last), "{:?}", system.stages);
            let every = kept_reaches(&scratch.file()).reach() == Reach::Every;
            assert_eq!(every, there_is_one);
        }

        // With --slot there is nothing to look for, and nothing was.
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(no_library());
        let microphone = microphone();
        let mut asked = request(&microphone);
        (asked.replace, asked.slot) = (true, Some(Slot::Endpoint));
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
        assert_eq!(system.tests, 1);
        assert!(system.said(&text::kept_though_shut(CHATS, OtherSlots::Untried)));
    }

    /// On a microphone whose driver has only a legacy effect, which is broken:
    /// then the legacy slot comes second.
    #[test]
    fn whatever_ends_the_search_the_setup_says_what_happened() {
        use OtherSlots::{AllTried, CutShort, LeftAlone, NotNeeded, Untried};
        use Slot::{Endpoint, Mode, PreMix, Stream};
        let unclear = || not_opened(0x8000_4005, "Unspecified error".to_owned());
        let every = &[Endpoint, PreMix, Stream, Mode][..];
        let shut = || Some(no_library());
        let vague = || Some(unclear());
        let opens = |slot| vec![(slot, Verdict::Ran)];
        let but_the_legacy_one = || [Endpoint, Stream, Mode].map(|slot| (slot, no_library()));
        let (all, cut) = (Some(text::SEARCH_COMPLETE), Some(text::SEARCH_ENDED));
        // What voice chats run into because of the driver, the slots in which
        // the effect runs, what else comes of voice chats in some, and whether
        // it is asked for with --replace. Then the slot that is kept, the
        // tests, whether it was one search to its end or one cut short, and
        // what is said of the other slots.
        for (driver, runs, others, replace, slot, tests, ends, what) in [
            // Nothing is wrong.
            (
                None,
                every,
                vec![],
                true,
                Endpoint,
                1,
                None,
                Some(NotNeeded),
            ),
            (None, every, vec![], false, Endpoint, 1, None, None),
            // That raw mode is lost in the legacy slot ends no search.
            (
                shut(),
                every,
                opens(Stream),
                true,
                Stream,
                3,
                None,
                Some(NotNeeded),
            ),
            (
                shut(),
                every,
                vec![],
                true,
                Endpoint,
                5,
                all,
                Some(AllTried),
            ),
            // A slot that loses nothing goes before it, whatever came first.
            (
                shut(),
                &every[1..],
                vec![],
                true,
                Stream,
                5,
                all,
                Some(AllTried),
            ),
            (
                shut(),
                &[PreMix, Mode],
                vec![],
                true,
                Mode,
                4,
                None,
                Some(AllTried),
            ),
            // Also one of which not everything is known.
            (
                None,
                &every[1..],
                vec![(Stream, Verdict::NoAudio)],
                true,
                Stream,
                3,
                None,
                Some(LeftAlone),
            ),
            (
                None,
                &[PreMix, Mode],
                vec![(Mode, unclear())],
                true,
                Mode,
                4,
                None,
                Some(AllTried),
            ),
            // But it is better than none.
            (
                shut(),
                &[PreMix],
                vec![],
                true,
                PreMix,
                5,
                all,
                Some(AllTried),
            ),
            (
                shut(),
                &[PreMix],
                vec![],
                false,
                PreMix,
                2,
                None,
                Some(Untried),
            ),
            (
                None,
                every,
                but_the_legacy_one().into(),
                true,
                PreMix,
                5,
                all,
                Some(AllTried),
            ),
            // Nothing certain, in the last slot and in one before it.
            (
                shut(),
                every,
                vec![(Mode, unclear())],
                true,
                Endpoint,
                5,
                all,
                Some(AllTried),
            ),
            (
                shut(),
                every,
                vec![(Stream, unclear())],
                true,
                Endpoint,
                4,
                cut,
                Some(CutShort),
            ),
            // Slots are left alone, whether or not some were tried in vain.
            (
                vague(),
                every,
                vec![],
                true,
                Endpoint,
                1,
                None,
                Some(LeftAlone),
            ),
            (
                vague(),
                &[Stream],
                vec![],
                true,
                Stream,
                3,
                None,
                Some(LeftAlone),
            ),
            (
                None,
                every,
                vec![(Endpoint, Verdict::NoAudio)],
                true,
                Endpoint,
                1,
                None,
                Some(LeftAlone),
            ),
            (
                shut(),
                every,
                vec![],
                false,
                Endpoint,
                1,
                None,
                Some(Untried),
            ),
            // None is left.
            (
                vague(),
                &[Mode],
                vec![],
                true,
                Mode,
                4,
                None,
                Some(AllTried),
            ),
            (
                shut(),
                &[Mode],
                vec![],
                false,
                Mode,
                4,
                None,
                Some(AllTried),
            ),
        ] {
            let scratch = Scratch::new();
            let legacy = (&*names::fx(pid::PRE_MIX), Value::string("{vendor lfx}"));
            let machine = bare_machine().with(&names::fx_key(GUID), &[legacy]);
            let runs: Vec<_> = runs.iter().map(|slot| (*slot, EVERY_STREAM)).collect();
            let mut system = FakeSystem::new(machine, &runs);
            system.broken_driver = driver.map(|verdict| (PreMix, CHATS, verdict));
            let others = others.into_iter();
            system.shut = others
                .map(|(slot, verdict)| (slot, CHATS, verdict))
                .collect();
            let microphone = microphone();
            let mut asked = request(&microphone);
            asked.replace = replace;
            assert!(installed(&mut system, &scratch.file(), &asked));
            let when = format!("{:#?}", system.said);
            assert_eq!(system.attached(&microphone.id), [slot], "{when}");
            assert_eq!(system.tests, tests, "{when}");
            for end in [text::SEARCH_COMPLETE, text::SEARCH_ENDED] {
                assert_eq!(system.said(end), ends == Some(end), "{when}");
            }
            for other in [AllTried, CutShort, LeftAlone, NotNeeded, Untried] {
                let said = system.said(text::other_slots(other));
                assert_eq!(said, what == Some(other), "{other:?}: {when}");
            }
            // Not where a search does that, or has just done it.
            let unknown = !kept_reaches(&scratch.file()).unknown().is_empty();
            let by_hand = unknown && matches!(what, Some(LeftAlone | CutShort));
            assert_eq!(system.said(text::ANOTHER_SLOT_BY_HAND), by_hand, "{when}");
            if ends.is_some() {
                let n = tests as u32;
                assert!(
                    system.stages.contains(&Stage::Trying { n, of: n }),
                    "{when}"
                );
            }
            // Only where that is so.
            let next = system
                .said
                .windows(2)
                .filter(|pair| pair[0] == text::LOOKING_ON);
            for pair in next {
                assert!(pair[1].starts_with("Trying the "), "{when}");
            }
            let lost = text::not_offered_now(&EVERY_STREAM[2..]);
            let was_there = runs.iter().any(|(slot, _)| *slot == PreMix) && tests > 1;
            assert_eq!(system.said(&lost), was_there, "{when}");
            assert!(!system.said(&text::maybe_locked_out(&EVERY_STREAM[2..])));
        }
    }

    #[test]
    fn a_search_that_ends_at_a_slot_that_tells_nothing_takes_the_one_that_waits() {
        let unclear = || not_opened(0x8000_4005, "Unspecified error".to_owned());
        for tells_nothing in [unclear(), Verdict::NoAudio] {
            for gone in [false, true] {
                let scratch = Scratch::new();
                let mut system = with_a_broken_driver(no_library());
                let original = system.registry.contents();
                let ordinary = &EVERY_STREAM[..1];
                let slot = Slot::Stream;
                system.shut.push((slot, ordinary, tells_nothing.clone()));
                if gone {
                    system.unheard_from_test = Some((2, tells_nothing.clone()));
                }
                let microphone = microphone();
                let mut asked = request(&microphone);
                asked.replace = true;
                let outcome = install(&mut system, &scratch.file(), &asked);
                assert_eq!(system.tests, 3, "{outcome:?}");
                let last = system
                    .stages
                    .iter()
                    .rfind(|stage| matches!(stage, Stage::Trying { .. }));
                assert_eq!(last, Some(&Stage::Trying { n: 3, of: 3 }));
                let ended = |line: &&String| *line == text::SEARCH_ENDED;
                assert_eq!(system.said.iter().filter(ended).count(), 1);
                if gone {
                    assert_eq!(outcome, Outcome::MicrophoneUnavailable);
                    assert_eq!(system.registry.contents(), original);
                    // It ran, so its signature is not what is in the way.
                    let ran = system.said(&text::unclear(false, true, true));
                    assert_eq!(ran, tells_nothing == unclear());
                    assert!(!system.said("Windows may refuse it because it is not signed"));
                } else {
                    assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
                    assert_eq!(system.attached(&microphone.id), [Slot::Endpoint]);
                    // The mode slot, which was not tried, would have done.
                    let kept = text::kept_though_shut(CHATS, OtherSlots::CutShort);
                    assert!(system.said(&kept), "{:?}", system.said);
                }
            }
        }
    }

    #[test]
    fn an_effect_that_ran_in_an_earlier_slot_is_not_suspected_for_its_signature() {
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(Verdict::Ran);
        let unclear = not_opened(0x8000_4005, "Unspecified error".to_owned());
        system.shut = vec![
            (Slot::Endpoint, CHATS, no_library()),
            (Slot::Stream, &EVERY_STREAM[..1], unclear),
        ];
        let outcome = install(&mut system, &scratch.file(), &request(&microphone()));
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        assert!(system.said(&text::unclear(false, true, true)));
    }

    #[test]
    fn a_slot_that_was_good_enough_and_is_not_any_more_is_not_called_one_that_never_ran() {
        for cut_short in [false, true] {
            let scratch = Scratch::new();
            let legacy = (&*names::fx(pid::PRE_MIX), Value::string("{vendor lfx}"));
            let machine = bare_machine().with(&names::fx_key(GUID), &[legacy]);
            let mut system = FakeSystem::new(machine, &Slot::ALL.map(|slot| (slot, EVERY_STREAM)));
            system.broken_driver = Some((Slot::PreMix, CHATS, no_library()));
            // In the slots after that of the broken effect, so nothing puts it
            // right again.
            system.drops_formats = Some(Slot::Stream);
            if cut_short {
                // The microphone is away for a moment there.
                system.unheard_from_test = Some((3, Verdict::NoAudio));
                system.heard_from_test = Some(4);
            }
            let microphone = microphone();
            let mut asked = request(&microphone);
            asked.replace = true;
            let outcome = install(&mut system, &scratch.file(), &asked);
            let when = format!("{outcome:?}: {:#?}", system.said);
            assert_eq!(outcome, Outcome::NothingLoaded { consent: false }, "{when}");
            assert_eq!(system.tests, if cut_short { 4 } else { 5 }, "{when}");
            assert_eq!(system.said(text::SEARCH_ENDED), cut_short, "{when}");
            assert_eq!(system.said(text::SEARCH_COMPLETE), !cut_short, "{when}");
            assert!(system.said(text::NOT_ANY_MORE), "{when}");
            assert!(!system.said("in any slot"), "{when}");
            assert!(!system.said(text::nothing_loaded(false)), "{when}");
        }
    }

    #[test]
    fn the_legacy_slot_ends_no_search_where_nobody_knows_whether_raw_mode_was_there() {
        // The driver's broken effect is in the legacy slot, and in the stream
        // slot everything opens or nothing is better.
        let raw = &EVERY_STREAM[2..];
        for there_is_one in [true, false] {
            let mut attached = 0;
            for at in 1.. {
                let scratch = Scratch::new();
                let legacy = (&*names::fx(pid::PRE_MIX), Value::string("{vendor lfx}"));
                let machine = bare_machine().with(&names::fx_key(GUID), &[legacy]);
                let mut system =
                    FakeSystem::new(machine, &Slot::ALL.map(|slot| (slot, EVERY_STREAM)));
                system.broken_driver = Some((Slot::PreMix, CHATS, no_library()));
                if there_is_one {
                    system.shut.push((Slot::Stream, CHATS, Verdict::Ran));
                }
                system.registry.flush().unwrap();
                let microphone = microphone();
                let mut asked = request(&microphone);
                asked.replace = true;
                if !ended(&mut system, at, |system| {
                    install(system, &scratch.file(), &asked);
                }) {
                    break;
                }
                system.end_at = None;
                let left_behind = !system.attached(&microphone.id).is_empty();
                system.fresh();
                let outcome = install(&mut system, &scratch.file(), &asked);
                assert!(matches!(outcome, Outcome::Done { .. }), "{at}: {outcome:?}");
                let slots = system.attached(&microphone.id);
                if there_is_one {
                    assert_eq!(slots, [Slot::Stream], "{at}");
                } else if slots == [Slot::PreMix] {
                    attached += 1;
                    assert!(left_behind, "{at}");
                    assert!(system.said(&text::not_offered_now(raw)), "{at}");
                    assert!(system.said(text::other_slots(OtherSlots::AllTried)), "{at}");
                    assert_eq!(kept_reaches(&scratch.file()).unknown(), raw, "{at}");
                }
            }
            assert!(there_is_one || attached > 0);
        }
    }

    #[test]
    fn a_search_leaves_the_legacy_slot_unless_the_microphone_never_offered_raw_mode() {
        let raw = &EVERY_STREAM[2..];
        for never in [false, true] {
            let scratch = Scratch::new();
            let mut system = with_a_broken_driver(no_library());
            let without = (Slot::Mode, raw, Verdict::NotOffered);
            system.broken_driver = never.then_some(without);
            let microphone = microphone();
            let mut asked = request(&microphone);
            (asked.replace, asked.slot) = (true, Some(Slot::PreMix));
            install(&mut system, &scratch.file(), &asked);
            assert_eq!(system.attached(&microphone.id), [Slot::PreMix]);
            assert_eq!(system.said(&text::not_offered_now(raw)), !never);
            assert!(!system.said(text::other_slots(OtherSlots::NotNeeded)));
            asked.slot = None;
            // An update that does not stay makes the note no more certain.
            let noted = kept_reaches(&scratch.file());
            (system.carries, system.broken) = (BUILD + 1, vec![BUILD + 1]);
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert_eq!(outcome, Outcome::WentBack);
            assert_eq!(kept_reaches(&scratch.file()), noted);
            system.carries = BUILD;
            system.fresh();
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert_eq!(outcome, Outcome::FINISHED);
            let (slot, tests) = if never {
                (Slot::PreMix, 1)
            } else {
                // There, and in the first of the others.
                (Slot::Endpoint, 2)
            };
            assert_eq!(system.attached(&microphone.id), [slot]);
            assert_eq!(system.tests, tests);
            assert!(system.said(text::other_slots(OtherSlots::NotNeeded)));
        }
    }

    /// All four slots are tried and then the first once more, which is the
    /// longest way there is.
    #[test]
    fn whatever_happens_while_a_better_slot_is_looked_for_can_be_put_right() {
        for ends in [false, true] {
            for at in 1.. {
                let scratch = Scratch::new();
                let mut system = with_a_broken_driver(no_library());
                for slot in [Slot::Mode, Slot::PreMix] {
                    system.shut.push((slot, CHATS, no_library()));
                }
                let original = system.registry.contents();
                let microphone = microphone();
                let mut asked = request(&microphone);
                asked.replace = true;
                if ends {
                    system.end_at = Some(at);
                } else {
                    system.fail_at = Some(at);
                }
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    install(&mut system, &scratch.file(), &asked)
                }));
                if system.changes < at {
                    assert!(at > 60, "{at}");
                    break;
                }
                let when = format!("change {at}: {outcome:?}");
                system.assert_no_dangling_effect(&when);
                if let Ok(outcome) = outcome {
                    let silent = outcome == Outcome::SoundNotStarted;
                    assert!(system.audio_running || silent, "{when}");
                    let stays = matches!(outcome, Outcome::Done { .. });
                    let back = system.registry.contents() == original;
                    let recorded = outcome == Outcome::UndoIncomplete;
                    assert!(stays || back || recorded, "{when}");
                }
                (system.end_at, system.fail_at) = (None, None);
                assert!(removed(&mut system, &scratch.file()), "{when}");
                assert_eq!(system.registry.contents(), original, "{when}");
                assert!(system.audio_running, "{when}");
            }
        }
    }

    #[test]
    fn without_the_test_nothing_is_measured_and_nothing_excused_later() {
        let scratch = Scratch::new();
        let mut system = with_a_broken_driver(no_library());
        let microphone = microphone();
        let mut asked = request(&microphone);
        asked.verify = false;
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert!(matches!(outcome, Outcome::Done { tested: false, .. }));
        assert!(system.others_tried.is_empty());
        assert!(!system.said("Recordings of the kind"));
        // Nor does a search end where nothing is tested.
        asked.replace = true;
        install(&mut system, &scratch.file(), &asked);
        assert!(!system.said(text::other_slots(OtherSlots::NotNeeded)));
        asked.replace = false;
        // Nobody knows whose fault it is, so a better slot is looked for.
        asked.verify = true;
        assert_eq!(
            install(&mut system, &scratch.file(), &asked),
            Outcome::FINISHED
        );
        assert!(system.said("because with it some recordings do not open"));
        assert_eq!(system.attached(&microphone.id), [Slot::Mode]);
    }

    #[test]
    fn after_an_interruption_nothing_is_excused_while_something_of_it_is_on_the_microphone() {
        let (mut attached, mut clean) = (0, 0);
        for at in 1.. {
            let scratch = Scratch::new();
            let mut system = with_a_broken_driver(no_library());
            let original = system.registry.contents();
            for slot in [Slot::Mode, Slot::PreMix] {
                system.shut.push((slot, CHATS, no_library()));
            }
            let microphone = microphone();
            let mut asked = request(&microphone);
            asked.replace = true;
            let was_ended = ended(&mut system, at, |system| {
                install(system, &scratch.file(), &asked);
            });
            if !was_ended {
                break;
            }
            system.end_at = None;
            let unfinished = Journal::load(&scratch.file())
                .unwrap()
                .is_some_and(|journal| journal.backup.slot.is_none());
            let ours = !system.attached(&microphone.id).is_empty();
            // All four slots were to be tried, one after the other.
            asked.replace = false;
            system.fresh();
            let mut outcome = install(&mut system, &scratch.file(), &asked);
            let when = format!("change {at}");
            if unfinished && !ours {
                // The driver's effect alone is to blame, as anyone can see.
                clean += 1;
                assert_eq!(system.others_tried, EVERY_STREAM[1..], "{when}");
                assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
                assert!(system.said(&text::shut_from_the_start(CHATS, false)));
            } else if unfinished {
                attached += 1;
                assert_eq!(outcome, Outcome::NothingLoaded { consent: false }, "{when}");
                assert!(system.others_tried.is_empty(), "{when}");
                assert!(system.said(text::NOT_MEASURED), "{when}");
                assert_eq!(system.registry.contents(), original, "{when}");
                // As that says.
                outcome = install(&mut system, &scratch.file(), &asked);
            }
            assert!(matches!(
                outcome,
                Outcome::Done { tested: true, .. } | Outcome::AlreadyThere
            ));
        }
        assert!(attached > 0 && clean > 0);
    }

    #[test]
    fn an_ordinary_recording_that_does_not_open_is_not_passed_over_because_others_do() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let unknown = not_opened(0x8000_4005, "Unspecified error".to_owned());
        system.shut.push((Slot::Endpoint, &ORDINARY[..1], unknown));
        let microphone = microphone();
        assert_eq!(
            install(&mut system, &scratch.file(), &request(&microphone)),
            Outcome::MicrophoneUnavailable
        );
        assert!(system.said(&text::unclear(false, true, false)));
        assert_eq!(system.registry.contents(), vendor_machine().contents());
    }

    #[test]
    fn what_every_self_test_found_is_put_on_the_disk_at_once() {
        let scratch = Scratch::new();
        let working: &[StreamMode] = &[StreamMode::Default];
        let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Stream, working)]);
        let microphone = microphone();
        let _ = install(&mut system, &scratch.file(), &request(&microphone));
        assert_eq!(system.tests, 2);
        // The last lines of the two tables, and not what comes after them.
        let line = "  communications+raw  the effect did NOT run";
        assert_eq!(system.kept, [line, line]);
    }

    #[test]
    fn a_test_that_cannot_be_watched_is_a_failure_and_not_the_microphone_s() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        system.failing.push("self-test");
        let microphone = microphone();
        assert_eq!(
            install(&mut system, &scratch.file(), &request(&microphone)),
            Outcome::Failed
        );
        assert!(system.said("the shared block cannot be opened"));
        assert_eq!(system.registry.contents(), bare_machine().contents());
    }

    #[test]
    fn every_end_has_its_outcome() {
        let microphone = microphone();
        let run = |working: &[(Slot, &[StreamMode])], consent: bool, lost_sound: bool| {
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(bare_machine(), working);
            if lost_sound {
                system.failing.push("start audio");
            }
            let mut request = request(&microphone);
            request.allow_unsigned = consent;
            install(&mut system, &scratch.file(), &request)
        };
        let every: &[(Slot, &[StreamMode])] = &[(Slot::Endpoint, EVERY_STREAM)];
        let some: &[(Slot, &[StreamMode])] = &[(Slot::Stream, &[StreamMode::Default])];
        for (working, reach) in [(every, Reach::Every), (some, Reach::NotEvery)] {
            let done = Outcome::Done {
                reach,
                tested: true,
            };
            assert_eq!(run(working, false, false), done);
        }
        for consent in [false, true] {
            let nothing = Outcome::NothingLoaded { consent };
            assert_eq!(run(&[], consent, false), nothing);
        }
        assert_eq!(run(every, false, true), Outcome::SoundNotStarted);
    }

    /// What a power failure in the moment the installation was done has left
    /// behind: the file as it was before the last change, its copy with the
    /// change, and an empty next version.
    #[test]
    fn an_installation_whose_last_word_was_lost_is_called_unfinished_and_can_be_removed() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        let request = request(&microphone);
        assert!(installed(&mut system, &scratch.file(), &request));
        let [file, copy, next] = journal::files(&scratch.file());
        let finished = std::fs::read(&copy).unwrap();
        let mut journal = Journal::load(&file).unwrap().unwrap();
        journal.abandon().unwrap();
        std::fs::write(&copy, finished).unwrap();
        std::fs::write(&next, "").unwrap();

        system.fresh();
        let loaded = Journal::load(&file);
        assert_eq!(Installation::of(&loaded), Installation::Unfinished);
        assert!(removed(&mut system, &file));
        assert_eq!(system.registry.contents(), vendor_machine().contents());
        assert!([file, copy, next].iter().all(|file| !file.exists()));
        assert!(installed(&mut system, &scratch.file(), &request));
    }

    #[test]
    fn a_removal_that_cannot_be_recorded_does_not_begin() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        assert!(install_all(&mut system, &scratch.file(), None) == Outcome::FINISHED);
        let there = system.registry.contents();
        let in_the_way = journal::files(&scratch.file())[2].clone();
        std::fs::create_dir(&in_the_way).unwrap();
        system.fresh();
        assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Failed);
        assert!(system.said("Nothing was changed."));
        assert!(system.steps.is_empty());
        assert_eq!(system.registry.contents(), there);
        // It is whole, and said to be.
        assert_eq!(
            install_all(&mut system, &scratch.file(), None),
            Outcome::AlreadyThere
        );
        std::fs::remove_dir(in_the_way).unwrap();
        assert!(removed(&mut system, &scratch.file()));
    }

    #[test]
    fn a_copy_that_was_left_alone_goes_with_the_leftovers() {
        let scratch = Scratch::new();
        let [_, copy, _] = journal::files(&scratch.file());
        std::fs::write(&copy, "of an earlier installation").unwrap();
        let mut system = FakeSystem::new(bare_machine(), &[]);
        assert!(removed(&mut system, &scratch.file()));
        assert!(!copy.exists());
    }

    #[test]
    fn everything_the_setup_changes_is_in_the_part_that_is_flushed() {
        let hive = format!(r"{}\", names::HIVE);
        let registered = registration(LIBRARY).into_iter().map(|(key, _, _)| key);
        for key in registered.chain([names::fx_key(GUID), names::AUDIO.to_owned()]) {
            assert!(key.starts_with(&hive), "{key}");
        }
    }

    #[test]
    fn a_backup_nobody_can_follow_changes_nothing_and_says_what_to_do() {
        for (text, way_out) in [
            ("", "by hand"),
            ("version = 1\nclosed = true\nendp", "by hand"),
            ("version = 2\n", "newer version of this program"),
        ] {
            let scratch = Scratch::new();
            std::fs::write(scratch.file(), text).unwrap();
            let mut system = FakeSystem::new(bare_machine(), &[]);
            let microphone = microphone();
            assert_eq!(
                install(&mut system, &scratch.file(), &request(&microphone)),
                Outcome::Unreadable
            );
            assert_eq!(uninstall(&mut system, &scratch.file()), Outcome::Unreadable);
            assert_eq!(system.changes, 0);
            assert!(system.said(way_out), "{text}");
            assert!(system.said("`start-audio`"));
            assert_eq!(std::fs::read_to_string(scratch.file()).unwrap(), text);
        }
    }

    #[test]
    fn a_damaged_backup_is_made_good_by_its_copy() {
        for damage in ["", "version = 1\nclosed = true\nendp"] {
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
            let microphone = microphone();
            assert!(installed(
                &mut system,
                &scratch.file(),
                &request(&microphone)
            ));
            std::fs::write(scratch.file(), damage).unwrap();
            assert!(removed(&mut system, &scratch.file()));
            assert!(system.said("The backup file is damaged."));
            assert_eq!(system.registry.contents(), vendor_machine().contents());
            for file in journal::files(&scratch.file()) {
                assert!(!file.exists());
            }
        }
    }

    #[test]
    fn a_machine_that_was_left_without_sound_gets_it_back() {
        let mut system = FakeSystem::new(bare_machine(), &[]);
        system.audio_running = false;
        assert_eq!(start_sound(&mut system), Outcome::FINISHED);
        assert!(system.audio_running);
        assert_eq!(system.steps, ["start audio"]);

        system.failing.push("start audio");
        assert_eq!(start_sound(&mut system), Outcome::SoundNotStarted);
        assert!(system.said("net start audiosrv"));
    }

    #[test]
    fn removing_says_so_if_the_sound_does_not_come_back() {
        for refused in [false, true] {
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
            let microphone = microphone();
            assert!(installed(
                &mut system,
                &scratch.file(),
                &request(&microphone)
            ));
            if refused {
                system.registry.refuse.push("FxProperties".to_owned());
            }
            system.failing.push("start audio");
            assert_eq!(
                uninstall(&mut system, &scratch.file()),
                Outcome::SoundNotStarted
            );
            assert!(system.said("start-audio"));
        }
    }

    /// The installations to break, all on a microphone with effects of its
    /// driver: the second slot works, and the only one asked for does not.
    const TO_BREAK: [(Slot, Option<Slot>); 2] =
        [(Slot::Stream, None), (Slot::Stream, Some(Slot::PreMix))];

    /// Installs with every change an installation can make.
    fn install_all(system: &mut FakeSystem, backup: &Path, slot: Option<Slot>) -> Outcome {
        let microphone = microphone();
        let mut request = request(&microphone);
        request.allow_unsigned = true;
        request.slot = slot;
        install(system, backup, &request)
    }

    /// How many changes that is.
    fn changes_of(working: Slot, slot: Option<Slot>) -> usize {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(vendor_machine(), &[(working, EVERY_STREAM)]);
        install_all(&mut system, &scratch.file(), slot);
        assert!(system.changes > 20, "{}", system.changes);
        system.changes
    }

    #[test]
    fn whichever_change_fails_the_sound_runs_and_the_effect_is_whole_or_gone() {
        for (working, slot) in TO_BREAK {
            let count = changes_of(working, slot);
            for at in 1..=count {
                let scratch = Scratch::new();
                let mut system = FakeSystem::new(vendor_machine(), &[(working, EVERY_STREAM)]);
                system.fail_at = Some(at);
                let outcome = install_all(&mut system, &scratch.file(), slot);
                let when = format!("change {at} of {count} failed, {outcome:?}");
                assert!(
                    system.audio_running || outcome == Outcome::SoundNotStarted,
                    "{when}"
                );
                system.assert_no_dangling_effect(&when);
                // Either everything is back, or what is left is on record.
                // What fails after that is only the tidying.
                let back = system.registry.contents() == vendor_machine().contents();
                let recorded = scratch.file().exists()
                    && matches!(outcome, Outcome::UndoIncomplete | Outcome::Done { .. });
                assert!(back || recorded, "{when}");

                // Whatever it was, a removal afterwards puts it right.
                system.audio_running |= system.start_audio().is_ok();
                assert!(removed(&mut system, &scratch.file()), "{when}");
                assert_eq!(
                    system.registry.contents(),
                    vendor_machine().contents(),
                    "{when}"
                );
            }
        }
    }

    #[test]
    fn wherever_the_program_is_ended_a_removal_puts_everything_right() {
        for (working, slot) in TO_BREAK {
            for at in 1..=changes_of(working, slot) {
                let scratch = Scratch::new();
                let mut system = FakeSystem::new(vendor_machine(), &[(working, EVERY_STREAM)]);
                system.end_at = Some(at);
                let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    install_all(&mut system, &scratch.file(), slot)
                }));
                assert_eq!(ended.unwrap_err().downcast_ref(), Some(&Ended));
                let when = format!("ended before change {at}");
                system.assert_no_dangling_effect(&when);

                assert!(removed(&mut system, &scratch.file()), "{when}");
                assert!(system.audio_running, "{when}");
                assert!(system.libraries.is_empty(), "{when}");
                assert_eq!(
                    system.registry.contents(),
                    vendor_machine().contents(),
                    "{when}"
                );
            }
        }
    }

    /// Runs `act` until the program is ended before the change that is `at`
    /// changes away, or to its end if it makes fewer. Returns whether it was
    /// ended.
    pub fn ended(system: &mut FakeSystem, at: usize, act: impl FnOnce(&mut FakeSystem)) -> bool {
        system.end_at = Some(system.changes + at);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| act(system))).is_err()
    }

    /// Machines to do one thing to over and over: untouched, or with the
    /// effect installed, which is done once and copied.
    struct Machines(FakeSystem, Scratch);

    impl Machines {
        fn new(installed: bool) -> Self {
            let scratch = Scratch::new();
            let working: &[(Slot, &[StreamMode])] = &[(Slot::Stream, EVERY_STREAM)];
            let mut system = FakeSystem::new(vendor_machine(), working);
            system.registry.flush().unwrap();
            if installed {
                let outcome = install_all(&mut system, &scratch.file(), None);
                assert_eq!(outcome, Outcome::FINISHED);
            }
            Self(system, scratch)
        }

        fn another(&self) -> (FakeSystem, Scratch) {
            let scratch = Scratch::new();
            let (from, to) = (self.1.file(), scratch.file());
            for (from, to) in journal::files(&from).iter().zip(journal::files(&to)) {
                if from.exists() {
                    std::fs::copy(from, to).unwrap();
                }
            }
            (self.0.clone(), scratch)
        }
    }

    /// Installs, or removes what is installed, on a machine that is ended
    /// on the way; calls `check` with it for every change before which that
    /// can be.
    fn wherever_it_ends(removing: bool, check: impl Fn(FakeSystem, &Path, &str)) {
        let machines = Machines::new(removing);
        for at in 1.. {
            let (mut system, scratch) = machines.another();
            let ended = ended(&mut system, at, |system| {
                if removing {
                    uninstall(system, &scratch.file());
                } else {
                    install_all(system, &scratch.file(), Some(Slot::Stream));
                }
            });
            if !ended {
                assert!(at > 8, "{at}");
                return;
            }
            let when = format!("removing: {removing}, ended before change {at}");
            check(system, &scratch.file(), &when);
        }
    }

    /// Asserts that a removal succeeds and leaves nothing of Deinklang.
    fn assert_put_right(system: &mut FakeSystem, backup: &Path, when: &str) {
        assert_eq!(uninstall(system, backup), Outcome::FINISHED, "{when}");
        assert!(system.audio_running, "{when}");
        let original = vendor_machine();
        assert_eq!(system.registry.contents(), original.contents(), "{when}");
        for file in journal::files(backup) {
            assert!(!file.exists(), "{when}: {}", file.display());
        }
    }

    #[test]
    fn what_was_interrupted_is_never_called_installed_and_the_sound_is_mentioned() {
        for removing in [false, true] {
            wherever_it_ends(removing, |mut system, backup, when| {
                let journal = Journal::load(backup).unwrap().expect(when);
                if journal.backup.slot.is_some() {
                    // Ended while it tidied up, when all else was done.
                    assert!(!removing && !system.attached(&microphone().id).is_empty());
                    return;
                }
                let snapshot = Snapshot {
                    backup: Ok(Some(&journal)),
                    carried: None,
                    library_present: false,
                    block: Err(String::new()),
                };
                let shown = status(&system, &snapshot).unwrap();
                assert!(
                    shown[0].contains(&text::unfinished(false)),
                    "{when}: {}",
                    shown[0]
                );

                system.fresh();
                assert_put_right(&mut system, backup, when);
            });
        }
    }

    #[test]
    fn wherever_the_power_fails_the_originals_are_on_record_until_they_are_back() {
        for removing in [false, true] {
            wherever_it_ends(removing, |mut system, backup, when| {
                // The files were waited for, the registry only where it was
                // asked for. The sound comes back with the machine.
                system.registry.lose_power();
                system.audio_running = true;
                assert_put_right(&mut system, backup, when);
            });
        }
    }

    #[test]
    fn the_power_can_fail_right_after_a_success() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        assert_eq!(
            install_all(&mut system, &scratch.file(), None),
            Outcome::FINISHED
        );
        let there = system.registry.contents();
        system.registry.lose_power();
        assert_eq!(system.registry.contents(), there);
        assert!(removed(&mut system, &scratch.file()));
        system.registry.lose_power();
        assert_eq!(system.registry.contents(), vendor_machine().contents());
    }

    #[test]
    fn a_backup_damaged_at_the_worst_moment_loses_nothing() {
        for removing in [false, true] {
            wherever_it_ends(removing, |mut system, backup, when| {
                std::fs::write(backup, "").unwrap();
                assert_put_right(&mut system, backup, when);
                // The switch for the whole machine is among what was put
                // back; the comparison above has it.
                assert!(system.said("The backup file is damaged."), "{when}");
            });
        }
    }

    #[test]
    fn a_backup_that_cannot_be_written_any_more_does_not_contradict_the_machine() {
        for removing in [false, true] {
            let machines = Machines::new(removing);
            for at in 1.. {
                let (mut system, scratch) = machines.another();
                let backup = scratch.file();
                let in_the_way = journal::files(&backup)[2].clone();
                let next = system.changes + at;
                system.obstacle = Some((next, in_the_way.clone()));
                let outcome = if removing {
                    uninstall(&mut system, &backup)
                } else {
                    install_all(&mut system, &backup, Some(Slot::Stream))
                };
                if system.changes < next {
                    break;
                }
                let when = format!("removing: {removing}, from change {at}: {outcome:?}");
                assert!(system.audio_running, "{when}");
                let back = system.registry.contents() == vendor_machine().contents();
                let whole = matches!(outcome, Outcome::Done { .. }) && !removing;
                assert_eq!(back, !whole, "{when}");
                assert_eq!(!system.libraries.is_empty(), whole, "{when}");
                assert_ne!(outcome, Outcome::UndoIncomplete, "{when}");
                assert!(!system.said("stays registered"), "{when}");

                let _ = std::fs::remove_dir(in_the_way);
                assert_put_right(&mut system, &backup, &when);
            }
        }
    }

    #[test]
    fn a_removal_can_be_broken_off_at_any_change_and_done_again() {
        let machines = Machines::new(true);
        for ends in [false, true] {
            // Until a removal is done before its turn comes.
            for at in 1.. {
                let (mut system, scratch) = machines.another();
                let next = system.changes + at;
                if ends {
                    system.end_at = Some(next);
                } else {
                    system.fail_at = Some(next);
                }
                let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    uninstall(&mut system, &scratch.file())
                }));
                let when = format!("change {at}: {first:?}");
                if system.changes < next {
                    assert!(at > 8, "{when}");
                    break;
                }
                system.assert_no_dangling_effect(&when);
                if let Ok(outcome) = first {
                    assert!(
                        system.audio_running || outcome == Outcome::SoundNotStarted,
                        "{when}"
                    );
                }
                assert!(removed(&mut system, &scratch.file()), "{when}");
                assert!(system.audio_running, "{when}");
                assert_eq!(
                    system.registry.contents(),
                    vendor_machine().contents(),
                    "{when}"
                );
            }
        }
    }
}
