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
//! Deinklang's effect is on it, may be the cause, and is replaced here. Then:
//!
//! 1. Stop the audio services, so that the audio engine lets go of the
//!    library and does not see half an installation.
//! 2. If the effect is installed already, take back what that installation
//!    changed in the registry. Its library and its shared block stay.
//! 3. Create the shared block, copy the library, register its COM class and
//!    the processing object, and set the switch for unsigned effects if the
//!    user asked for it, now or the last time.
//! 4. Attach the object to one slot of the microphone, stop the audio
//!    services once more if another program has started them meanwhile, start
//!    them, and run the self-test. If the audio engine did not run the
//!    object, take the slot back and try the next
//!    ([`crate::plan::order`]). The same if some kind of recording does not
//!    open because Windows could not load or start an effect, even if the
//!    object ran for the others. If an ordinary one does not open for any
//!    other reason, or delivers too little to tell by, that says nothing
//!    certain about the slot, whatever the others did, and no other one is
//!    tried.
//!    Where nobody sees what the setup does, because it works for the window,
//!    no further slot is begun once [`LIMIT`] has passed: step 6 follows.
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
//! `uninstall` gets everything back. The same goes for a leftover on any
//! microphone that cannot be removed or looked for: an installation that is
//! whole is not touched then, and of one that is not only the values come off.
//! The same goes as well for an effect that is off every microphone while
//! the audio services may still hold it: registration, library and shared block
//! go only after those were seen down since (`let_go`). And nothing is called
//! "as it was before" without a look at what the microphone's values hold.
//!
//! How it ended is an [`Outcome`]. That the sound does not run is said
//! before anything else: it is what the user notices, and what has to be
//! put right first.

use std::io;
use std::path::Path;
use std::time::Duration;

use deinklang_service::attach::{Outcome, Reach, Stage};
use deinklang_windows::identity::{
    APO_FLAGS, BLOCK_FILE, COPYRIGHT, FRIENDLY_NAME, IID_AUDIO_PROCESSING_OBJECT, MAJOR_VERSION,
    MINOR_VERSION, guid_string,
};
use deinklang_windows::{Control, Mode};

use crate::args::Command;
use crate::chain_settings;
use crate::endpoint::{self, Endpoint, FxState, Presence, Unselected, is_ours, is_registered};
use crate::journal::{self, Backup, Change, Journal, Previous, Undo, Undone};
use crate::names;
use crate::plan::{self, Slot};
use crate::registry::{Registry, Value, same_name};
use crate::replace::{self, PROGRAM};
use crate::selftest::{self, Judgement, ModeResult, Reaches, StreamFault, StreamMode};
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

    /// Whether both audio services are down. False if one of them runs or is
    /// on its way, or if that cannot be told.
    fn audio_is_down(&mut self) -> bool;

    /// The microphones Windows knows.
    fn endpoints(&mut self) -> io::Result<Vec<Endpoint>>;

    /// Waits until Windows offers the microphone, which takes a while after
    /// the audio services started; not for ever, and then the reason is for
    /// the user.
    fn wait_for_microphone(&mut self, endpoint: &str) -> Result<(), String>;

    /// Records from the microphone for a moment, the way an ordinary
    /// program does, to see whether it can be tested on at all. It has to
    /// be there already ([`System::wait_for_microphone`]).
    fn try_microphone(&mut self, endpoint: &str) -> Result<(), StreamFault>;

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

    /// Whether the work has taken so long that no further slot is to be
    /// tried. Never where the user sees what is going on.
    fn time_is_up(&self) -> bool;

    /// Whether the user sees what this says, in a window of its own. Not if
    /// the setup works for the window of Deinklang.
    fn is_watched(&self) -> bool;

    /// Tells the user, and the log file, what is going on.
    fn say(&mut self, line: &str);

    /// Puts what the log file has been told on the disk, for when the power
    /// fails.
    fn keep_log(&mut self);
}

/// After how long a setup that works for the window begins no further slot. All
/// four take a minute or two on a machine in order, and the sound is away for
/// a good part of it. It is looked at between two slots only, so the last one
/// and the way back come on top: with a library that took 18 seconds to load,
/// the whole was seen to take five minutes.
pub const LIMIT: Duration = Duration::from_secs(180);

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

impl<'a> Request<'a> {
    /// What `command` asks for, if that is an installation.
    pub fn of(command: &'a Command) -> Option<Self> {
        let Command::Install {
            endpoint,
            allow_unsigned,
            mode,
            slot,
            verify,
            replace,
            downgrade,
            library: _,
        } = command
        else {
            return None;
        };
        Some(Self {
            microphone: endpoint.as_deref(),
            allow_unsigned: *allow_unsigned,
            mode: *mode,
            slot: *slot,
            verify: *verify,
            replace: *replace,
            downgrade: *downgrade,
        })
    }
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
fn sweep(system: &mut dyn System, stays: &mut Stays) -> io::Result<()> {
    sweep_effects(system, stays, &[])?;
    let_go(system, stays)?;
    for key in [names::apo_key(), names::class_key()] {
        if system.key_exists(&key)? {
            system.delete_key(&key)?;
            system.say(&format!("Removed a leftover of Deinklang: {key}"));
        }
    }
    // The library may go next, and nothing on the disk may still name it.
    system.flush()
}

/// The first half of [`sweep`]: the effect values. Those in `recorded` are
/// left alone, because their originals are still to be put back. Whether it got
/// through is in [`Stays::named`].
fn sweep_effects(
    system: &mut dyn System,
    stays: &mut Stays,
    recorded: &[Change],
) -> io::Result<()> {
    stays.named = true;
    for endpoint in system.subkeys(names::CAPTURE)? {
        let key = names::fx_key(&endpoint);
        for (name, value) in system.values(&key)? {
            let known = recorded
                .iter()
                .any(|change| same_name(&change.key, &key) && same_name(&change.name, &name));
            if !known && value.as_string().is_some_and(|class| is_ours(&class)) {
                stays.leftover.get_or_insert_with(|| endpoint.clone());
                system.delete_value(&key, &name).map_err(|error| {
                    io::Error::other(format!(r"cannot remove {key}\{name}: {error}"))
                })?;
                system.say(&format!(r"Removed a leftover of Deinklang: {key}\{name}"));
            }
        }
    }
    stays.named = false;
    Ok(())
}

/// Says that leftovers could not be looked for or removed.
fn leftover_stays(system: &mut dyn System, error: &io::Error) {
    system.say(&format!("Looking for leftovers failed: {error}."));
}

/// Why the registration, the library and the shared block have to stay although
/// the effect is to go.
#[derive(Default)]
struct Stays {
    /// The effect is off every microphone, but the audio services were not seen
    /// down since, so they may still hold it ([`let_go`]).
    held: bool,
    /// A microphone may still name the effect in a value that no backup lists,
    /// because that could not be removed or looked for ([`sweep_effects`]).
    named: bool,
    /// The GUID of the microphone the first such value was on.
    leftover: Option<String>,
}

/// Whether anything registers the effect, as far as that can be told.
fn registers_ours(registry: &dyn Registry) -> bool {
    let is_there = |key: &String| registry.key_exists(key).unwrap_or(true);
    [names::apo_key(), names::class_key()].iter().any(is_there)
}

/// The one gate before the registration, the library and the shared block, to be
/// asked once the effect is off every microphone: they may go only if the audio
/// services are down at some moment after that. Services that went on, or that
/// another program started before the last value was off, hold the effect as they
/// read it, and in the trials no ordinary recording opened any more once its
/// files were gone. Whoever starts them later finds it on no microphone.
///
/// Services that never stop keep it shut for good: a start of the computer since
/// then is not recognised.
///
/// It asks also if the stop before the values failed: what was in the way may be
/// gone. An error means that they have to stay ([`Stays::held`],
/// [`left_incomplete`]), with a backup, so that the next run finishes.
/// Where nothing is registered, the services can hold nothing.
fn let_go(system: &mut dyn System, stays: &mut Stays) -> io::Result<()> {
    stays.held = false;
    if !registers_ours(system) {
        return Ok(());
    }
    let down = stop_again(system);
    stays.held = down.is_err();
    down.inspect_err(|error| {
        system.say(&format!("Stopping the audio services failed: {error}"));
    })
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
    match replace::newer_than(there, PROGRAM) {
        Some(program) => Err((
            Outcome::NewerInstalled,
            text::newer_installed(program, PROGRAM, there.slot.is_some()),
        )),
        None => Ok(()),
    }
}

fn none_named() -> Refusal {
    (
        Outcome::NoSuchMicrophone,
        text::NO_MICROPHONE_NAMED.to_owned(),
    )
}

fn not_selected(refused: Unselected) -> Refusal {
    match refused {
        Unselected::NotActive(reason) => (Outcome::MicrophoneUnavailable, reason),
        Unselected::Unknown(reason) => (Outcome::NoSuchMicrophone, reason),
    }
}

/// What `install` would be refused for because of the microphone, as far as that
/// shows without administrator rights: nobody is to grant those only to learn
/// that a name was missing. `backup` is what loading it came to. The setup that
/// has the rights checks all of it once more ([`install`]).
///
/// None where it is not certain: if the backup cannot be read, the effect may be
/// on a microphone already; after an interruption the sound may have to be
/// started before any microphone shows; and a list that Windows does not give
/// is for the setup to explain.
pub fn in_vain(
    request: &Request,
    backup: &io::Result<Option<Journal>>,
    endpoints: impl FnOnce() -> io::Result<Vec<Endpoint>>,
) -> Option<(Outcome, String)> {
    let there = backup.as_ref().ok()?.as_ref();
    if there.is_some_and(|journal| journal.backup.slot.is_none()) {
        return None;
    }
    let (outcome, reason) = match (request.microphone, there) {
        (Some(wanted), _) => not_selected(endpoint::select(&endpoints().ok()?, wanted).err()?),
        (None, None) => none_named(),
        (None, Some(_)) => return None,
    };
    Some((outcome, format!("{reason} Nothing was changed.")))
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
        (None, None) => return Err(none_named()),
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
            (Unselected::Unknown(_), Some(there)) if request.microphone.is_none() => (
                Outcome::NoSuchMicrophone,
                text::microphone_gone(&there.endpoint_name),
            ),
            (refused, _) => not_selected(refused),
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
    system.try_microphone(endpoint)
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
        .and_then(|()| system.try_microphone(&endpoint.id));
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
        StreamFault::Unavailable(reason) | StreamFault::Unclear(reason) => (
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
/// `opened` is whether an ordinary recording opens with it.
fn replacing(
    system: &mut dyn System,
    there: &Backup,
    request: &Request,
    endpoint: &Endpoint,
    build: u64,
    block: Option<&Control>,
    opened: bool,
) -> Result<String, Refusal> {
    let reason =
        replace::why_replace(system, there, request, endpoint, build, block).map_err(unreadable)?;
    if let Some(reason) = reason {
        return Ok(reason);
    }
    if !opened {
        return Ok("an ordinary recording does not open with it".to_owned());
    }
    let state = FxState::read(system, endpoint.guid()).map_err(unreadable)?;
    // What a test sees goes before what the switch says: the endpoint slot
    // may run in spite of it, and then there is nothing to repair.
    let off = state.effects_disabled();
    let switched_off = || "audio enhancements are switched off for the microphone".to_owned();
    if off && !request.verify {
        return Ok(switched_off());
    }
    if request.verify {
        system.say(text::testing(off));
        system.stage(Stage::Testing);
        let results = match system.self_test(&endpoint.id, there.block_file()) {
            Ok(results) => results,
            Err(error) => return Ok(format!("it cannot be tested ({error})")),
        };
        for line in selftest::table(&results) {
            system.say(&line);
        }
        match selftest::judge(&results) {
            Judgement::Loaded => {}
            Judgement::LocksOut => {
                return Ok("with it some recordings do not open".to_owned());
            }
            Judgement::NotLoaded if off => return Ok(switched_off()),
            Judgement::NotLoaded => return Ok("the audio engine does not run it".to_owned()),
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
        }
    }
    if off {
        system.say(text::ENHANCEMENTS_OFF_BUT_RUNS);
    }
    tidy(system, there);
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
        control: Some(control),
        previous: None,
    };

    let whole = there_already.and_then(|there| there.slot.clone());
    if let Some(journal) = &mut there {
        let reason = replacing(
            system,
            &journal.backup,
            request,
            &endpoint,
            build,
            before.as_ref(),
            opened,
        )?;
        job.unsigned |= journal.backup.sets_switch();
        journal
            .supersede(known.map(Mode::name))
            .map_err(|error| failed(text::not_updated(&error)))?;
        if let Some(previous) = &journal.backup.previous {
            system.say(&format!(
                "Installed on {} now: {}. In its place comes {}, because {reason}.",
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
    system.say(&text::sound_pauses(system.is_watched(), way_on(&journal)));

    let mut stays = Stays::default();
    let stopped = system.stop_audio();
    if found {
        if let Err(error) = stopped {
            system.say(&format!("Stopping the audio services failed: {error}"));
            return leave_as_it_is(system, journal, whole, "Nothing was changed.");
        }
        // Before anything is taken back. A leftover that stays needs the
        // registration, and the new one could not be attached beside it either.
        if let Err(error) = sweep_effects(system, &mut stays, &journal.backup.changes) {
            leftover_stays(system, &error);
            if whole.is_some() {
                return leave_as_it_is(system, journal, whole, text::INSTALLATION_KEPT);
            }
            stays.named = registers_ours(system);
        }
        system.say(&format!(
            "Taking back what the installation on {} changed.",
            journal.backup.endpoint_name
        ));
        if !take_back(system, &mut journal, &mut stays, Undo::Untouched) {
            return left_incomplete(system, way_on(&journal), &journal, &stays);
        }
    }

    let mut original = None;
    let attempt =
        stopped.and_then(|()| attach(system, &mut journal, &mut stays, &job, &mut original));
    let mut ended = match attempt {
        Ok(Attempt::Installed { slot, .. }) => {
            tidy(system, &journal.backup);
            system.say(&format!("Installed as {}.", slot.title()));
            system.say(slot.limits());
            if let Some(control) = job.control {
                system.say(text::after_install(control.mode));
            }
            let reaches = journal.backup.reaches;
            return Outcome::Done {
                reach: reaches.map_or(Reach::NotEvery, |reaches| reaches.reach()),
                tested: request.verify,
            };
        }
        Ok(Attempt::NotLoaded {
            locks_out,
            out_of_time,
        }) => {
            system.say(text::no_slot(locks_out, job.only.is_some()));
            let consent = switch_is_set(system);
            match (locks_out, out_of_time) {
                (true, _) => Outcome::ShutsOut,
                (false, true) => Outcome::OutOfTime { consent },
                (false, false) => Outcome::NothingLoaded { consent },
            }
        }
        Ok(Attempt::Untestable) => {
            system.say(text::UNTESTABLE);
            Outcome::MicrophoneUnavailable
        }
        Ok(Attempt::Unclear) => {
            system.say(&text::unclear(switch_is_set(system), opened));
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
            &mut stays,
            before,
            &mut original,
            ended,
        ) {
            Ok(outcome) => return outcome,
            // Windows runs an effect of ours here: that is not what is in the
            // way.
            Err(older_ran) => {
                if older_ran
                    && let Outcome::NothingLoaded { .. } | Outcome::OutOfTime { .. } = ended
                {
                    ended = Outcome::ShutsOut;
                }
            }
        }
    }
    let back = roll_back(system, journal, &mut stays, original.as_ref(), replaced);
    if let Outcome::NothingLoaded { consent } | Outcome::OutOfTime { consent } = ended {
        system.say(text::nothing_loaded(consent));
    }
    back.unwrap_or(ended)
}

/// The audio services did not stop, or a leftover stays, so nothing of the
/// installation that is there was touched: it is whole, if it was before, and
/// `kept` says so.
///
/// It is not noted as whole if they did not stop because the program is being
/// ended ([`crate::ending`]). `status` then says that something did not finish,
/// although nothing was changed. That is accepted: the note is made before the
/// first stop because the sound may be away from there on, and taking it back
/// would mean to write the backup while Windows ends the program. The next
/// `install` or `uninstall` goes on from there like from anywhere else.
fn leave_as_it_is(
    system: &mut dyn System,
    mut journal: Journal,
    whole: Option<String>,
    kept: &str,
) -> Outcome {
    let older_kept = journal.backup.keeps_older();
    let started = start_audio(system);
    match whole.map(|slot| journal.finish(system, &slot)) {
        Some(Ok(())) => system.say(kept),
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
    /// Something of the new one could not be taken back first, or the audio
    /// services may still hold it.
    Incomplete,
}

/// Puts back the installation that was to be replaced, whose library and
/// block are still there. `ended` is what came of the new one. An error if
/// the one before is not to be had either; then there is only taking
/// everything back, and it says whether that one was seen to run.
fn go_back(
    system: &mut dyn System,
    journal: &mut Journal,
    stays: &mut Stays,
    before: Option<Control>,
    original: &mut Option<FxState>,
    ended: Outcome,
) -> Result<Outcome, bool> {
    let mut back = put_back(system, journal, stays, before, original);
    if let Err(error) = &back {
        // A file that is in use for a moment must not cost an installation.
        system.say(&format!(
            "Putting it back failed: {error}. This is tried once more."
        ));
        back = put_back(system, journal, stays, before, original);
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
        Ok(Back::Incomplete) => Ok(left_incomplete(system, way_on(journal), journal, stays)),
        Err(error) => {
            system.say(&format!("Putting it back failed again: {error}."));
            Ok(leave_unfinished(system, journal, stays))
        }
    }
}

/// One try of [`go_back`]. After an error the next one, or
/// [`leave_unfinished`], begins with taking back what this one did.
fn put_back(
    system: &mut dyn System,
    journal: &mut Journal,
    stays: &mut Stays,
    before: Option<Control>,
    original: &mut Option<FxState>,
) -> io::Result<Back> {
    system.stage(Stage::PuttingBack);
    let Some(job) = way_back(system, journal, before)? else {
        return Ok(Back::Nowhere);
    };
    system.say(&format!(
        "Putting the effect that was there before back on {}.",
        job.endpoint_name
    ));
    system.stop_audio()?;
    // A leftover that stays needs the registration, also that of an earlier try.
    // Where there is none yet, it finds that of the one that is put back.
    stays.named &= registers_ours(system);
    if !take_back(system, journal, stays, Undo::Everything) {
        return Ok(Back::Incomplete);
    }
    Ok(match attach(system, journal, stays, &job, original)? {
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
fn leave_unfinished(system: &mut dyn System, journal: &mut Journal, stays: &mut Stays) -> Outcome {
    if !detach(system, journal, stays) {
        return left_incomplete(system, way_on(journal), journal, stays);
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
    Ok(Some(Job {
        endpoint: previous.endpoint.clone(),
        endpoint_name: previous.endpoint_name.clone(),
        only: Some(slot),
        first: None,
        unsigned: previous.unsigned,
        verify: true,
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
    Installed {
        slot: Slot,
        settings: Result<(), NotPrepared>,
    },
    /// No slot works. The audio services are stopped. `locks_out` is whether
    /// the object ran in one, but some kind of recording did not open there,
    /// and `out_of_time` whether some were left out because it took too long.
    NotLoaded { locks_out: bool, out_of_time: bool },
    /// The microphone did not open for the test, or hardly delivered.
    Untestable,
    /// It did not open, and that may be the effect's fault or its own.
    Unclear,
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
    stays: &mut Stays,
    job: &Job,
    original: &mut Option<FxState>,
) -> io::Result<Attempt> {
    match sweep(system, stays) {
        Ok(()) => {}
        // The installation that is put back gives a leftover its library
        // again, which without it would be missing.
        Err(error) if job.previous.is_some() => leftover_stays(system, &error),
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
    let slots = slots(job, original);
    let of = slots.len() as u32;
    let (mut locks_out, mut out_of_time) = (false, false);
    for (n, slot) in (1..).zip(slots) {
        // The one that is put back is not tried: until it is there again, the
        // work goes back.
        if job.previous.is_none() {
            system.stage(Stage::Trying { n, of });
        }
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
        stop_again(system)?;
        system.start_audio()?;

        match test(system, journal, job)? {
            Judgement::Loaded => {
                journal.finish(system, slot.name())?;
                return Ok(Attempt::Installed { slot, settings });
            }
            Judgement::Untestable => return Ok(Attempt::Untestable),
            Judgement::Unclear => return Ok(Attempt::Unclear),
            Judgement::LocksOut => locks_out = true,
            Judgement::NotLoaded => {}
        }
        system.stop_audio()?;
        restore_enhancements(system, &fx_key, enhancements)?;
        journal.undo_to(system, mark)?;
        if n < of && system.time_is_up() {
            system.say(text::TIME_IS_UP);
            out_of_time = true;
            break;
        }
    }
    Ok(Attempt::NotLoaded {
        locks_out,
        out_of_time,
    })
}

/// Runs the self-test, if the job asks for it, and notes down what it saw.
fn test(system: &mut dyn System, journal: &mut Journal, job: &Job) -> io::Result<Judgement> {
    if !job.verify {
        system.say("Not tested, as asked. Run `selftest` to see whether it works.");
        return Ok(Judgement::Loaded);
    }
    if job.previous.is_none() {
        system.stage(Stage::Testing);
    }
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
    let judged = selftest::judge(&results);
    let refusal = selftest::refusal(&results);
    let shut = matches!(refusal, Some((StreamMode::Default, _)));
    match refusal {
        Some((StreamMode::Default, reason)) => system.say(&text::refused(reason)),
        Some((mode, reason)) if judged == Judgement::LocksOut => {
            system.say(&text::locked_out(mode.label(), reason));
        }
        _ => {}
    }
    // The one thing that cannot be found out again afterwards.
    system.keep_log();
    journal.backup.reaches = Some(Reaches::of(&results));
    let Some(previous) = &job.previous else {
        return Ok(judged);
    };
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
            Judgement::Loaded | Judgement::LocksOut => return Ok(Judgement::Loaded),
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
        Err(StreamFault::Unclear(reason) | StreamFault::Denied(reason)) => {
            system.say(&text::does_not_open(&reason));
            text::BACK_UNCLEAR
        }
    };
    system.say(back);
    Judgement::Loaded
}

/// Puts the registry back to what the backup recorded. Returns whether
/// nothing is left to put back; if something is, if a leftover may still name the
/// effect ([`Stays::named`]), or if the audio services may still hold it
/// ([`let_go`]), the keys that register it are still there.
fn take_back(system: &mut dyn System, journal: &mut Journal, stays: &mut Stays, how: Undo) -> bool {
    stays.held = false;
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
    let undone = journal.undo_values(system, how);
    if undone.failures.is_empty() && !stays.named {
        // What it says goes by `held`.
        let _ = let_go(system, stays);
    }
    let undone = journal.undo_keys(system, undone, !stays.held && !stays.named);
    tell(system, &undone) && !stays.held && !stays.named
}

/// The registry's part of step 6, with the audio services stopped if they
/// let themselves be stopped. Returns whether nothing is left to put back.
fn detach(system: &mut dyn System, journal: &mut Journal, stays: &mut Stays) -> bool {
    system.stage(Stage::PuttingBack);
    system.say("Taking everything back.");
    let stopped = system.stop_audio();
    report(system, "Stopping the audio services", stopped);
    // A microphone that goes on naming the effect needs its registration and
    // its library, so this is found out before either goes.
    if let Err(error) = sweep_effects(system, stays, &journal.backup.changes) {
        leftover_stays(system, &error);
        return false;
    }
    if !take_back(system, journal, stays, Undo::Everything) {
        return false;
    }
    // A registration that was there before is not in the backup.
    let swept = sweep(system, stays);
    let complete = swept.is_ok();
    report(system, "Removing leftovers", swept);
    complete
}

/// Step 6: puts everything back, whatever state the installation is in.
/// `original` is what the microphone's key held before, if it came to that;
/// `replaced` is whether there was an installation before this one, which is
/// gone too then. Returns what is worse than what led here, if anything is:
/// no sound, or something that could not be put back.
fn roll_back(
    system: &mut dyn System,
    mut journal: Journal,
    stays: &mut Stays,
    original: Option<&FxState>,
    replaced: bool,
) -> Option<Outcome> {
    if !detach(system, &mut journal, stays) {
        return Some(left_incomplete(system, way_on(&journal), &journal, stays));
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

/// What helps if `install` does not get through, by what the backup says.
fn way_on(journal: &Journal) -> &'static str {
    text::finish(journal.backup.keeps_older())
}

/// What is left if a value could not be put back, or a leftover stays: the effect
/// stays registered, and the sound comes back. `way_on` is what to do about it.
/// The same if the audio services may still hold the effect, but then no value
/// names it.
fn left_incomplete(
    system: &mut dyn System,
    way_on: &str,
    journal: &Journal,
    stays: &Stays,
) -> Outcome {
    let started = start_audio(system);
    // With only a leftover in the way, too, the effect is off the microphone it
    // was installed on, and the window may not say that it stays there.
    let off = stays.held || stays.named && journal.backup.changes.is_empty();
    system.say(&if stays.held {
        text::still_held(journal.backup.keeps_older())
    } else {
        text::undo_incomplete(way_on)
    });
    match (started, off) {
        (false, _) => Outcome::SoundNotStarted,
        (true, true) => Outcome::Failed,
        (true, false) => Outcome::UndoIncomplete,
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

/// Stops the audio services once more if they are not down any more, to be
/// asked between the last change to the effects and the start. Another program
/// can start them while this run is at work, and then Windows has read the
/// effects as they were at that moment: starting what runs would change nothing,
/// and a microphone that opens would prove nothing. If somebody starts them
/// after this, that is as good as this program doing it.
fn stop_again(system: &mut dyn System) -> io::Result<()> {
    if system.audio_is_down() {
        return Ok(());
    }
    system.stop_audio()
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

/// Begins a backup where there was none, for a removal that has to be done once
/// more: without it `status` and the window would say that nothing is installed.
/// It has to name a microphone, which is the one a leftover was on, or any.
fn begin_for_the_next(
    system: &mut dyn System,
    backup: &Path,
    leftover: Option<&str>,
) -> io::Result<()> {
    let listed = system.endpoints().unwrap_or_default();
    let guid = match (leftover, listed.first()) {
        (Some(guid), _) => guid.to_owned(),
        (None, Some(first)) => first.guid().to_owned(),
        // Windows gives no list while its sound is in trouble.
        (None, None) => (system.subkeys(names::CAPTURE)?.into_iter().next())
            .ok_or_else(|| io::Error::other("Windows knows no microphone"))?,
    };
    let (endpoint, name) = match listed.iter().find(|it| same_name(it.guid(), &guid)) {
        Some(known) => (&*known.id, &*known.name),
        // Windows does not list it, but its key is there.
        None => (&*guid, endpoint::NO_NAME),
    };
    // As it is now: the next run is not to switch on what the user has off.
    let state = FxState::read(system, journal::guid_of(endpoint))?;
    let enhancements = state.get(names::DISABLE_EFFECTS);
    Journal::create(backup, endpoint, name, enhancements).map(|_| ())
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
    system.say(&text::sound_pauses(system.is_watched(), text::PUT_BACK));
    system.stage(Stage::PuttingBack);
    let mut stays = Stays::default();
    let stopped = system.stop_audio();
    let went_down = stopped.is_ok();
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
            // Before the registration goes. What is on record comes off in any
            // case.
            if let Err(error) = sweep_effects(system, &mut stays, &journal.backup.changes) {
                leftover_stays(system, &error);
            }
            if !take_back(system, journal, &mut stays, Undo::Untouched) {
                // The effect stays registered: no sweeping, no removing.
                return left_incomplete(system, text::PUT_BACK, journal, &stays);
            }
            if switch_restored {
                system.say(text::SWITCH_RESTORED);
            }
        }
        None => system.say("There is no backup: nothing is recorded as changed."),
    }

    let mut left_over = false;
    let complete = match sweep(system, &mut stays) {
        Ok(()) => {
            let library = system.remove_libraries(None);
            left_over |= library.is_err();
            report(system, "Removing the library", library);
            let block = system.remove_blocks(None);
            left_over |= block.is_err();
            report(system, "Removing the shared block", block);
            true
        }
        // Said already.
        Err(_) if stays.held => false,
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
    // What was taken back from a backup went through `let_go`. A leftover that
    // nothing registered did not, and Windows may have read it since.
    if journal.is_none() && !stays.held && (went_down || stays.leftover.is_some()) {
        let again = stop_again(system);
        report(system, "Stopping the audio services", again);
    }
    let started = start_audio(system);
    if !complete && journal.is_none() && registers_ours(system) {
        let begun = begin_for_the_next(system, backup, stays.leftover.as_deref());
        report(system, "Writing a backup for the next `uninstall`", begun);
    }
    if stays.held {
        system.say(&text::still_held(false));
    }
    if complete {
        match journal {
            Some(journal) => discard(system, journal),
            None => {
                let removed = journal::remove_spares(backup);
                report(system, "Removing an old backup file", removed);
            }
        }
        system.say("Deinklang's effect is removed.");
        if left_over {
            system.say(text::FILE_LEFT_OVER);
        }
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
    use crate::selftest::{Verdict, not_opened, stream_fault};
    use crate::services::tests::stop_while_starting;
    use crate::services::{ConsoleEvent, Work};
    use crate::shared_block::Installation;
    use deinklang_windows::identity::library_name;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;
    use std::rc::Rc;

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
        /// From the end of the self-test of this number (from 1) on, the
        /// work has taken too long.
        pub slow_from_test: Option<usize>,
        /// Another program starts the audio services before the change of this
        /// number (from 1), if they are down then. With the flag before every
        /// one after it too.
        pub comes_at: Option<(usize, Comes, bool)>,
        /// One of the two audio services runs, and has read the effects.
        pub one_runs: bool,
        /// The other one is on its way, so that Windows refuses it a stop.
        pub starting: bool,
        /// The library of the effect the audio services have read when they came
        /// up: they hold it until they stop, whatever the registry says by then.
        pub held: Option<String>,
        /// From this one on, no stop works while they run; and how many there
        /// were.
        pub no_stop_from: Option<usize>,
        pub stops: usize,
        /// The effects were changed since Windows read them.
        pub unread: bool,
        /// The times the audio services started while a microphone named the
        /// effect and nothing registered it, by the last step before.
        pub dangling_starts: Vec<String>,
        /// The session ends while this change is made, counted from 1.
        pub closes_at: Option<usize>,
        pub work: Rc<Work>,
        /// What was begun after that, but for starting the sound.
        pub after_the_end: Vec<String>,
        /// The setup works for the window.
        pub unseen: bool,
        /// Before this change a directory comes to be at this path, where
        /// the setup wants to write a file.
        pub obstacle: Option<(usize, PathBuf)>,
    }

    /// How far the audio services have come when another program has just asked
    /// for sound.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Comes {
        Both,
        /// The builder alone: nobody has asked for the other one.
        One,
        /// The builder runs, and the audio service is starting.
        Starting,
    }

    impl Comes {
        pub const ALL: [Self; 3] = [Self::Both, Self::One, Self::Starting];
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

        /// The session ends. The other thread has started the sound then;
        /// `services` has the tests of that.
        pub fn let_the_end_begin(&mut self) {
            self.work.answer(ConsoleEvent::Closing, Default::default);
            self.services_come();
        }

        /// The audio services run, whoever started them.
        fn services_come(&mut self) {
            if self.is_down() {
                self.first_service_comes();
            }
            self.one_runs = false;
            self.starting = false;
            self.audio_running = true;
        }

        fn is_down(&self) -> bool {
            !self.audio_running && !self.one_runs
        }

        /// The first of them reads what is on the microphones.
        fn first_service_comes(&mut self) {
            self.coming_back = true;
            self.unread = false;
            let there = self.is_registered();
            if self.names_ours() {
                self.held = self.registered().filter(|_| there);
                if !there {
                    self.dangling_starts
                        .push(format!("after {:?}", self.steps.last()));
                }
            }
        }

        /// What has to hold after every removal: while the audio services hold
        /// the effect, it stays registered and its library stays. Without them no
        /// program could record any more, as one of the trials showed. Nothing that
        /// fails and nobody who starts the services is an excuse, so the machine
        /// looks itself, in every test.
        fn assert_nothing_held_is_gone(&self) {
            let Some(library) = self.held.as_ref().filter(|_| !self.is_down()) else {
                return;
            };
            let registered = self.registered().as_ref() == Some(library)
                && self.registry.key_exists(&names::apo_key()).unwrap();
            let there = self.libraries.contains(library);
            assert!(
                registered && there,
                "held, and gone: registered {registered}, library {there}: {:#?}",
                self.said
            );
        }

        /// Another program starts the audio services, if they are down.
        fn somebody_starts_them(&mut self, comes: Comes) {
            if !self.is_down() {
                return;
            }
            if comes == Comes::Both {
                return self.services_come();
            }
            self.first_service_comes();
            self.one_runs = true;
            self.starting = comes == Comes::Starting;
        }

        fn names_ours(&self) -> bool {
            let mut all = self.endpoints.iter();
            all.any(|microphone| !self.attached(&microphone.id).is_empty())
        }

        /// Whether Windows finds the effect, whole and with its library.
        fn is_registered(&self) -> bool {
            self.registered().is_some_and(|library| {
                let there = |(key, name, value): (String, _, _)| {
                    self.registry.get(&key, name).unwrap() == Some(value)
                };
                self.libraries.contains(&library) && registration(&library).into_iter().all(there)
            })
        }

        /// What the setup does to a key of the registry, before it does. What
        /// Windows notes about a microphone is none of its business: a note
        /// that fits no more can keep the microphone shut.
        fn touches(&mut self, key: &str) {
            let key = key.to_ascii_lowercase();
            let of_a_microphone = key.strip_prefix(&names::CAPTURE.to_ascii_lowercase());
            if let Some(rest) = of_a_microphone {
                let what = rest.split('\\').nth(2);
                assert_eq!(what, Some("fxproperties"), "{key} is Windows' own");
                self.unread = true;
            }
        }

        /// Notes what is begun although the end has.
        fn begin(&mut self, what: &str) {
            if self.work.closing() {
                let what = format!("{what}, after {:?}", self.steps.last());
                self.after_the_end.push(what);
            }
        }

        /// Counts a change to the machine, and lets it fail or ends the
        /// program if it is its turn.
        fn change(&mut self) -> io::Result<()> {
            self.changes += 1;
            if let Some((_, path)) = self.obstacle.take_if(|(at, _)| *at == self.changes) {
                std::fs::create_dir(path).unwrap();
            }
            self.begin(&format!("change {}", self.changes));
            if let Some((at, comes, again)) = self.comes_at
                && (at == self.changes || again && at < self.changes)
            {
                self.somebody_starts_them(comes);
            }
            if self.closes_at == Some(self.changes) {
                self.let_the_end_begin();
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
            self.stops = 0;
            self.recordings = 0;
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

        /// The slots that hold the object right now.
        pub fn attached(&self, endpoint: &str) -> Vec<Slot> {
            let guid = endpoint.rsplit('.').next().unwrap();
            let state = FxState::read(&self.registry, guid).unwrap();
            Slot::ALL
                .into_iter()
                .filter(|slot| {
                    let name = names::fx(match slot {
                        Slot::Endpoint => pid::ENDPOINT,
                        Slot::PreMix => pid::PRE_MIX,
                        Slot::Stream => pid::STREAM,
                        Slot::Mode => pid::MODE,
                    });
                    state
                        .get(&name)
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
            // A removal goes on if they cannot be stopped, and says so. Nor does
            // the setup look at every change whether somebody started them.
            let goes_on = self.fail_at.is_some()
                || self.comes_at.is_some()
                || self.no_stop_from.is_some()
                || self.failing.contains(&"stop audio");
            assert!(
                !self.audio_running || goes_on,
                "the engine may see half a change"
            );
            self.change()?;
            self.touches(key);
            if self.failing.contains(&"registry set") {
                return Err(io::Error::other(format!("set {key}: went wrong")));
            }
            self.registry.set(key, name, value)
        }

        fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
            self.change()?;
            self.touches(key);
            self.registry.delete_value(key, name)
        }

        fn create_key(&mut self, key: &str) -> io::Result<()> {
            self.change()?;
            self.touches(key);
            self.registry.create_key(key)
        }

        fn delete_key(&mut self, key: &str) -> io::Result<()> {
            self.change()?;
            self.touches(key);
            self.registry.delete_key(key)?;
            self.assert_nothing_held_is_gone();
            Ok(())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.change()?;
            self.registry.flush()
        }
    }

    impl System for FakeSystem {
        fn stop_audio(&mut self) -> io::Result<()> {
            self.stops += 1;
            if !self.is_down() && self.no_stop_from.is_some_and(|from| self.stops >= from) {
                return Err(io::Error::other("it takes no stop"));
            }
            if self.starting {
                // What Windows refuses then, the real sequence has to get by.
                stop_while_starting(3)?;
            }
            self.step("stop audio")?;
            if self.work.closing() {
                return Err(io::Error::other("the program is being closed"));
            }
            self.audio_running = false;
            self.one_runs = false;
            self.starting = false;
            self.held = None;
            Ok(())
        }

        fn start_audio(&mut self) -> io::Result<()> {
            let before = self.after_the_end.len();
            let started = self.step("start audio");
            self.after_the_end.truncate(before);
            started?;
            self.services_come();
            Ok(())
        }

        fn audio_is_down(&mut self) -> bool {
            self.is_down()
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
            self.begin("waiting for the microphone");
            let known = self.endpoints.iter().find(|known| known.id == endpoint);
            let gone = known.unwrap().presence != Presence::Active;
            let away = |after| self.recordings >= after;
            if gone || self.away_after.is_some_and(away) {
                return Err("the microphone is not active".to_owned());
            }
            self.coming_back = false;
            Ok(())
        }

        fn try_microphone(&mut self, endpoint: &str) -> Result<(), StreamFault> {
            self.begin("a recording");
            assert!(self.audio_running, "nothing to record without audio");
            assert!(self.endpoints.iter().any(|known| known.id == endpoint));
            // The answer would be that the audio service does not run.
            assert!(!self.coming_back, "nobody waited for the microphone");
            self.recordings += 1;
            if self.recordings <= self.recordings_that_open {
                return Ok(());
            }
            self.microphone_fault.clone().map_or(Ok(()), Err)
        }

        fn library(&self) -> Result<u64, String> {
            if self.library_missing {
                Err(text::NO_LIBRARY.to_owned())
            } else {
                Ok(self.carries)
            }
        }

        fn install_library(&mut self) -> io::Result<String> {
            let free = !self.audio_running || self.comes_at.is_some();
            assert!(free, "the engine may hold the library");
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
            self.assert_nothing_held_is_gone();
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
            let held = keep.is_none() && self.held.is_some() && !self.is_down();
            assert!(!held, "held, and its shared block goes");
            self.blocks.retain(|file, _| Some(file.as_str()) == keep);
            Ok(())
        }

        fn self_test(&mut self, endpoint: &str, block: &str) -> io::Result<Vec<ModeResult>> {
            self.begin("a self-test");
            assert!(self.audio_running, "nothing to test without audio");
            assert!(!self.unread, "the test would judge what was there before");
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
            let refused = self.refused.iter().filter(|_| broken);
            for (slot, modes, verdict) in refused.chain(&self.shut) {
                if attached == [*slot] {
                    for result in &mut results {
                        if modes.contains(&result.mode) {
                            result.verdict = verdict.clone();
                        }
                    }
                }
            }
            if self.busy {
                results[0].verdict = Verdict::Busy;
            }
            if let Some((first, verdict)) = &self.unheard_from_test
                && self.tests >= *first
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

        fn time_is_up(&self) -> bool {
            self.slow_from_test.is_some_and(|test| self.tests >= test)
        }

        fn is_watched(&self) -> bool {
            !self.unseen
        }

        fn say(&mut self, line: &str) {
            self.said.push(line.to_owned());
        }

        fn keep_log(&mut self) {
            self.kept.extend(self.said.last().cloned());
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
        // Each with the advice that `status` and the window give if it is
        // closed all the same; only who removes is sent back to that.
        assert!(system.said(&text::sound_pauses(true, text::FINISH)));
        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert!(system.said(&text::sound_pauses(true, text::PUT_BACK)));
    }

    #[test]
    fn a_setup_nobody_sees_speaks_of_no_window_to_keep_open() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        system.unseen = true;
        let microphone = microphone();
        let request = request(&microphone);
        assert!(installed(&mut system, &scratch.file(), &request));
        // An update that does not stay, and then the removal.
        system.carries += 1;
        system.broken.push(system.carries);
        let outcome = install(&mut system, &scratch.file(), &request);
        assert_eq!(outcome, Outcome::WentBack);
        assert!(removed(&mut system, &scratch.file()));
        let pauses = |line: &&String| line.contains("sound pauses for a moment");
        assert_eq!(system.said.iter().filter(pauses).count(), 3);
        for line in &system.said {
            assert!(!line.contains("window"), "{line}");
        }
    }

    #[test]
    fn a_removal_says_at_the_end_that_a_file_is_left() {
        for left in ["", "remove libraries", "remove blocks"] {
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
            let microphone = microphone();
            let request = request(&microphone);
            assert!(installed(&mut system, &scratch.file(), &request));
            system.failing = vec![left];
            assert!(removed(&mut system, &scratch.file()), "{left}");
            let last = system.said.last().unwrap();
            assert_eq!(last == text::FILE_LEFT_OVER, !left.is_empty(), "{left}");
            // What it says about the next one is true.
            system.failing.clear();
            system.fresh();
            assert!(removed(&mut system, &scratch.file()));
            assert!(system.libraries.is_empty() && system.blocks.is_empty());
            assert!(!system.said(text::FILE_LEFT_OVER));
        }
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
        assert!(system.said(&text::undo_incomplete(text::PUT_BACK)));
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
        assert!(system.said(&text::undo_incomplete(text::FINISH)));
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

        // Who follows that advice while it still cannot be put back is told
        // the same again, before the sound stops and at the end.
        system.fresh();
        assert!(!installed(&mut system, &scratch.file(), &request));
        assert!(system.said(&text::sound_pauses(true, text::FINISH)));
        assert!(system.said(&text::undo_incomplete(text::FINISH)));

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
    fn steps_that_fail_while_uninstalling_are_reported_and_told_apart() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));

        system.fresh();
        // While the audio services may hold the effect, all but its values stays.
        system.failing = vec!["stop audio"];
        let outcome = uninstall(&mut system, &scratch.file());
        assert_eq!(outcome, Outcome::Failed);
        assert!(system.said("Stopping the audio services failed: stop audio went wrong"));
        assert!(system.said(&text::still_held(false)) && !system.said("is removed"));
        assert!(system.attached(&microphone.id).is_empty());
        assert_eq!(system.registered().as_deref(), Some(LIBRARY));
        assert!(system.libraries.contains(LIBRARY) && !system.blocks.is_empty());

        // A file that is left does no harm.
        system.fresh();
        system.failing = vec!["remove libraries", "remove blocks"];
        assert!(removed(&mut system, &scratch.file()));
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

    /// Runs `act` on a copy of a machine, over and over: another program starts
    /// the audio services, one or both, once or again and again, before one
    /// change after the other. `check` looks at what came of it.
    fn started_by_another(
        machine: impl Fn() -> (FakeSystem, Scratch),
        act: impl Fn(&mut FakeSystem, &Path) -> Outcome,
        check: impl Fn(FakeSystem, &Path, Outcome, &str),
    ) {
        for comes in Comes::ALL {
            for again in [false, true] {
                for at in 1.. {
                    let (mut system, scratch) = machine();
                    let last = system.changes + at;
                    system.comes_at = Some((last, comes, again));
                    let outcome = act(&mut system, &scratch.file());
                    if system.changes < last {
                        assert!(at > 2, "{at}");
                        break;
                    }
                    system.comes_at = None;
                    let when = format!("{comes:?}, again: {again}, before change {at}");
                    let when = format!("{when}: {outcome:?}, {:#?}", system.said);
                    check(system, &scratch.file(), outcome, &when);
                }
            }
        }
    }

    #[test]
    fn a_start_by_another_program_meanwhile_does_not_change_what_the_test_judges() {
        // The machine itself holds that the self-test sees what was changed.
        // The second slot works, so there is a start after a slot is taken back.
        started_by_another(
            || Machines::new(false).another(),
            |system, backup| install_all(system, backup, None),
            |mut system, backup, outcome, when| {
                assert_eq!(outcome, Outcome::FINISHED, "{when}");
                assert_eq!(system.attached(&microphone().id), [Slot::Stream], "{when}");
                assert!(!system.unread && system.audio_running, "{when}");
                assert!(system.dangling_starts.is_empty(), "{when}");
                assert_put_right(&mut system, backup, when);
            },
        );
    }

    #[test]
    fn the_registration_stays_while_a_leftover_on_another_microphone_does() {
        type Spoil = fn(&mut FakeSystem, &str);
        let refused: Spoil = |system, key| system.registry.refuse.push(key.to_owned());
        let unlisted: Spoil = |system, _| system.failing.push("list keys");
        // Over unfinished work that leaves nothing to go back to.
        let installs: Act = |system, backup| {
            let mut journal = Journal::load(backup).unwrap().unwrap();
            journal.abandon().unwrap();
            install(system, backup, &request(&microphone()))
        };
        for (act, way_on) in [(REMOVES, text::PUT_BACK), (installs, text::FINISH)] {
            for spoil in [refused, unlisted] {
                let scratch = Scratch::new();
                let backup = &scratch.file();
                let mut system = two_microphones();
                older(&mut system, backup);
                stray(&mut system);
                spoil(&mut system, &names::fx_key(other().guid()));

                let outcome = act(&mut system, backup);
                let said = system.said.clone();
                assert_eq!(outcome, Outcome::Failed, "{said:#?}");
                assert!(system.said("Looking for leftovers failed"), "{said:#?}");
                assert!(system.said(&text::undo_incomplete(way_on)), "{said:#?}");
                // It is off the one on record, and the other finds what it names.
                assert!(system.attached(&microphone().id).is_empty());
                assert_eq!(system.attached(&other().id), [Slot::Endpoint]);
                system.assert_no_dangling_effect("a leftover stays");
                assert!(system.audio_running && system.dangling_starts.is_empty());
                let state = Installation::of(&Journal::load(backup));
                assert_eq!(state, Installation::Unfinished);

                // Once it can be removed, the next run finishes.
                finished_by_the_next(&system, backup, "a leftover stays");
            }
        }
    }

    #[test]
    fn a_leftover_does_not_hide_that_the_effect_stays_on_its_own_microphone() {
        let scratch = Scratch::new();
        let mut system = two_microphones();
        older(&mut system, &scratch.file());
        system.failing.push("list keys");
        system.registry.refuse.push(names::fx_key(GUID));
        let outcome = uninstall(&mut system, &scratch.file());
        assert_eq!(outcome, Outcome::UndoIncomplete, "{:#?}", system.said);
        assert_eq!(system.attached(&microphone().id), [Slot::Stream]);
        system.assert_no_dangling_effect("both stay");
    }

    #[test]
    fn a_leftover_goes_with_an_installation_that_is_taken_back_if_the_sound_stops_later() {
        let scratch = Scratch::new();
        let mut system = two_microphones();
        older(&mut system, &scratch.file());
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

    type Prepare = fn(&mut FakeSystem, &Path);
    type Act = fn(&mut FakeSystem, &Path) -> Outcome;

    const OLDER: u64 = 0x0D;
    const SETS_UP: Act = |system, backup| install(system, backup, &request(&microphone()));
    const REPLACES: Act = |system, backup| {
        let asked = Request {
            microphone: None,
            ..request(&microphone())
        };
        install(system, backup, &asked)
    };
    const MOVES: Act = |system, backup| install(system, backup, &request(&other()));
    const REMOVES: Act = |system, backup| uninstall(system, backup);

    fn other() -> Endpoint {
        endpoint(2, "Headset (A50)", Presence::Active)
    }

    /// The first with effects of its driver, the second with none.
    fn two_microphones() -> FakeSystem {
        let second = format!(r"{}\{}\Properties", names::CAPTURE, other().guid());
        let working = [(Slot::Stream, EVERY_STREAM)];
        let mut system = FakeSystem::new(vendor_machine().with(&second, &[]), &working);
        system.endpoints.push(other());
        system
    }

    /// An older build is installed.
    fn older(system: &mut FakeSystem, backup: &Path) {
        system.carries = OLDER;
        let outcome = install(system, backup, &request(&microphone()));
        assert_eq!(outcome, Outcome::FINISHED, "{:#?}", system.said);
        system.carries = BUILD;
        system.fresh();
    }

    /// An entry of the effect that is in no backup, on the second microphone. The
    /// audio services have read it.
    fn stray(system: &mut FakeSystem) {
        let key = names::fx_key(other().guid());
        let name = names::fx(pid::ENDPOINT);
        system.registry.create_key(&key).unwrap();
        let ours = Value::string(OURS);
        system.registry.set(&key, &name, &ours).unwrap();
        system.stop_audio().unwrap();
        system.start_audio().unwrap();
        system.fresh();
    }

    fn forget(backup: &Path) {
        for file in journal::files(backup) {
            let _ = std::fs::remove_file(file);
        }
    }

    /// What the setup is asked for on which machine.
    const ERRANDS: [(&str, Prepare, Act); 13] = [
        ("first", |_, _| {}, SETS_UP),
        ("replace", older, REPLACES),
        ("move", older, MOVES),
        ("remove", older, REMOVES),
        (
            "remove, no backup",
            |system, backup| {
                older(system, backup);
                forget(backup);
            },
            REMOVES,
        ),
        (
            "first, over a leftover without a backup",
            |system, backup| {
                older(system, backup);
                forget(backup);
            },
            SETS_UP,
        ),
        (
            "first, over one on another microphone",
            |system, backup| {
                older(system, backup);
                forget(backup);
            },
            MOVES,
        ),
        (
            "remove, with a leftover on another microphone",
            |system, backup| {
                older(system, backup);
                stray(system);
            },
            REMOVES,
        ),
        (
            "replace, with a leftover on another microphone",
            |system, backup| {
                older(system, backup);
                stray(system);
            },
            REPLACES,
        ),
        (
            "replace, with a leftover that stays",
            |system, backup| {
                older(system, backup);
                stray(system);
                system.registry.refuse.push(names::fx_key(other().guid()));
            },
            REPLACES,
        ),
        (
            "remove, with a leftover that stays",
            |system, backup| {
                older(system, backup);
                stray(system);
                system.registry.refuse.push(names::fx_key(other().guid()));
            },
            REMOVES,
        ),
        (
            "remove, no backup, with a leftover that stays",
            |system, backup| {
                older(system, backup);
                forget(backup);
                stray(system);
                system.registry.refuse.push(names::fx_key(other().guid()));
            },
            REMOVES,
        ),
        (
            "first, over a leftover that stays",
            |system, backup| {
                older(system, backup);
                forget(backup);
                stray(system);
                system.registry.refuse.push(names::fx_key(other().guid()));
            },
            SETS_UP,
        ),
    ];

    /// Every errand with a build that runs and one that does not, done by `act`.
    fn every_errand(act: impl Fn(&str, &dyn Fn() -> (FakeSystem, Scratch), Act)) {
        for (case, prepare, errand) in ERRANDS {
            let (system, scratch) = (two_microphones(), Scratch::new());
            let mut system = system;
            system.registry.flush().unwrap();
            prepare(&mut system, &scratch.file());
            for runs in [true, false] {
                let machine = || {
                    let another = Scratch::new();
                    let (from, to) = (scratch.file(), another.file());
                    for (from, to) in journal::files(&from).iter().zip(journal::files(&to)) {
                        if from.exists() {
                            std::fs::copy(from, to).unwrap();
                        }
                    }
                    let mut system = system.clone();
                    system.broken = if runs { vec![] } else { vec![BUILD] };
                    (system, another)
                };
                act(&format!("{case}, runs: {runs}"), &machine, errand);
            }
        }
    }

    #[test]
    fn a_start_by_another_program_changes_nothing_about_how_anything_ends() {
        every_errand(|case, machine, act| {
            let (mut undisturbed, scratch) = machine();
            let expected = act(&mut undisturbed, &scratch.file());
            let state = Installation::of(&Journal::load(&scratch.file()));
            started_by_another(machine, act, |system, backup, outcome, when| {
                let when = format!("{case}, {when}");
                assert_eq!(outcome, expected, "{when}");
                assert_eq!(
                    system.registry.contents(),
                    undisturbed.registry.contents(),
                    "{when}"
                );
                assert_eq!(system.libraries, undisturbed.libraries, "{when}");
                assert_eq!(system.blocks, undisturbed.blocks, "{when}");
                assert_eq!(Installation::of(&Journal::load(backup)), state, "{when}");
                assert!(system.audio_running, "{when}");
                // Whoever started the sound: no microphone named in vain what
                // Windows then did not find.
                assert_eq!(system.dangling_starts, [""; 0], "{when}");
                system.assert_no_dangling_effect(&when);
            });
        });
    }

    #[test]
    fn nothing_goes_while_the_audio_services_hold_the_effect_and_the_next_run_finishes() {
        every_errand(|case, machine, act| {
            let kept = std::cell::Cell::new(0);
            // What the next run finds is often the same.
            let finished = std::cell::RefCell::new(BTreeSet::new());
            for no_stop_from in 1..=4 {
                let refusing = || {
                    let (mut system, scratch) = machine();
                    system.no_stop_from = Some(no_stop_from);
                    (system, scratch)
                };
                let check = |mut system: FakeSystem, backup: &Path, outcome, when: &str| {
                    let when = format!("{case}, no stop from {no_stop_from}, {when}");
                    // The machine looks itself whether something is gone.
                    assert_eq!(system.dangling_starts, [""; 0], "{when}");
                    system.assert_no_dangling_effect(&when);
                    assert!(system.audio_running, "{when}");
                    if system.held.is_some() && !system.names_ours() {
                        kept.set(kept.get() + 1);
                        assert_eq!(outcome, Outcome::Failed, "{when}");
                        // What helps is what the backup is good for now.
                        let kept = Journal::load(backup).unwrap().unwrap();
                        let older = kept.backup.keeps_older();
                        assert!(system.said(&text::still_held(older)), "{when}");
                        assert!(!system.said(&text::still_held(!older)), "{when}");
                        assert!(!system.said("effect is removed"), "{when}");
                        assert!(!system.said("is as it was before"), "{when}");
                        assert!(!system.blocks.is_empty(), "{when}");
                    }
                    let state = Installation::of(&Journal::load(backup));
                    if outcome == Outcome::FINISHED && case.starts_with("remove") {
                        assert_eq!(system.held, None, "{when}");
                        assert_eq!(system.registered(), None, "{when}");
                        assert!(system.libraries.is_empty(), "{when}");
                    } else if state != Installation::Whole && system.registered().is_some() {
                        // Nothing that is left goes untold, unless no change was
                        // made to what had no backup before.
                        assert_eq!(state, Installation::Unfinished, "{when}");
                        system.comes_at = None;
                        let there = std::fs::read_to_string(backup).unwrap();
                        let registry = system.registry.contents();
                        let found = format!("{there} {registry:?} {:?}", system.libraries);
                        if finished.borrow_mut().insert(found) {
                            finished_by_the_next(&system, backup, &when);
                        }
                    }
                };
                let (mut system, scratch) = refusing();
                let outcome = act(&mut system, &scratch.file());
                let when = format!("alone: {outcome:?}, {:#?}", system.said);
                check(system, &scratch.file(), outcome, &when);
                started_by_another(refusing, act, check);
            }
            let named = case.contains("that stays");
            assert!(kept.get() > 0 || named, "{case}");
        });
    }

    /// The computer is started anew, what was in the way is gone, and either run
    /// puts in order what was kept: the removal, and an installation of any build.
    fn finished_by_the_next(system: &FakeSystem, backup: &Path, when: &str) {
        for build in [None, Some(OLDER), Some(BUILD)] {
            let scratch = Scratch::new();
            std::fs::copy(backup, scratch.file()).unwrap();
            let mut system = system.clone();
            system.no_stop_from = None;
            system.broken.clear();
            system.failing.clear();
            system.registry.refuse.clear();
            system.stop_audio().unwrap();
            system.start_audio().unwrap();
            system.fresh();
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
            let when = format!("{:#?}, after {when}", system.said);
            assert_eq!(outcome, Outcome::FINISHED, "{when}");
            assert!(!scratch.file().exists(), "{when}");
            assert!(system.libraries.is_empty(), "{when}");
            assert!(system.blocks.is_empty(), "{when}");
            assert_eq!(system.registered(), None, "{when}");
            assert!(!system.names_ours(), "{when}");
            assert_eq!(system.dangling_starts, [""; 0], "{when}");
        }
    }

    #[test]
    fn a_removal_without_a_backup_has_windows_read_what_it_took_away() {
        // Nothing registers the effect, so nothing of it can be held, but a
        // microphone names it, and without it loses the effects it has.
        started_by_another(
            || {
                let mut system = two_microphones();
                let key = names::fx_key(other().guid());
                let name = names::fx(pid::ENDPOINT);
                system.registry.create_key(&key).unwrap();
                let ours = Value::string(OURS);
                system.registry.set(&key, &name, &ours).unwrap();
                system.libraries.insert(LIBRARY.to_owned());
                (system, Scratch::new())
            },
            REMOVES,
            |system, _, outcome, when| {
                assert_eq!(outcome, Outcome::FINISHED, "{when}");
                assert!(!system.names_ours() && !system.unread, "{when}");
                assert!(system.audio_running && system.libraries.is_empty());
            },
        );
    }

    #[test]
    fn a_backup_that_is_begun_for_the_next_removal_names_where_it_was() {
        let off = Value::dword(1);
        for (listed, name) in [(true, &*other().name), (false, endpoint::NO_NAME)] {
            let scratch = Scratch::new();
            let mut system = two_microphones();
            older(&mut system, &scratch.file());
            assert!(removed(&mut system, &scratch.file()));
            assert_eq!(MOVES(&mut system, &scratch.file()), Outcome::FINISHED);
            forget(&scratch.file());
            // Switched off by the user since.
            let key = names::fx_key(other().guid());
            let switch = names::DISABLE_EFFECTS;
            system.registry.set(&key, switch, &off).unwrap();
            if !listed {
                system.endpoints.pop();
            }
            system.fresh();
            system.no_stop_from = Some(1);
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
            let backup = Journal::load(&scratch.file()).unwrap().unwrap().backup;
            assert_eq!(backup.endpoint_guid(), other().guid());
            assert_eq!(backup.endpoint_name, name);
            // What the user switched off stays off.
            system.no_stop_from = None;
            assert!(removed(&mut system, &scratch.file()));
            assert_eq!(system.get(&key, switch).unwrap(), Some(off.clone()));
        }
    }

    #[test]
    fn a_registration_alone_that_stays_is_on_record_with_any_microphone_there_is() {
        for (listed, there) in [(true, true), (false, true), (false, false)] {
            let scratch = Scratch::new();
            let mut system = two_microphones();
            let key = names::class_key();
            system.registry.create_key(&key).unwrap();
            if !listed {
                system.failing.push("list microphones");
            }
            if !there {
                for guid in system.registry.subkeys(names::CAPTURE).unwrap() {
                    let gone = format!(r"{}\{guid}", names::CAPTURE);
                    system.registry.delete_key(&gone).unwrap();
                }
            }
            system.no_stop_from = Some(1);
            let outcome = uninstall(&mut system, &scratch.file());
            assert_eq!(outcome, Outcome::Failed, "{:#?}", system.said);
            assert!(system.registry.key_exists(&key).unwrap());
            let journal = Journal::load(&scratch.file()).unwrap();
            let named = journal.map(|it| (it.backup.endpoint_guid().to_owned(), it.backup.slot));
            // A backup has to name one.
            assert_eq!(named, there.then(|| (GUID.to_owned(), None)));
            assert_eq!(system.said("Windows knows no microphone"), !there);
            assert!(!system.said("backup was kept"), "{:#?}", system.said);
            system.no_stop_from = None;
            assert!(removed(&mut system, &scratch.file()));
            assert!(!system.registry.key_exists(&key).unwrap());
            assert!(!scratch.file().exists());
        }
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
    fn a_microphone_that_cannot_be_meant_is_told_before_rights_are_asked_for() {
        let scratch = Scratch::new();
        let machine = || {
            let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
            let more = [(2, Presence::Active), (3, Presence::Unplugged)];
            let more = more.map(|(number, presence)| endpoint(number, "Headset", presence));
            system.endpoints.extend(more);
            system
        };
        let any = microphone();
        let asked = |microphone| Request {
            microphone,
            ..request(&any)
        };
        let list = || Ok(machine().endpoints);
        for (wanted, outcome, part) in [
            (None, Outcome::NoSuchMicrophone, text::NO_MICROPHONE_NAMED),
            (Some("webcam"), Outcome::NoSuchMicrophone, "No microphone"),
            (Some("headset"), Outcome::NoSuchMicrophone, "more than one"),
            (Some("3"), Outcome::MicrophoneUnavailable, "is unplugged"),
        ] {
            let (early, reason) = in_vain(&asked(wanted), &Ok(None), list).unwrap();
            assert_eq!(early, outcome, "{reason}");
            assert!(reason.contains(part), "{reason}");
            // The setup with the rights says the same, in the same words.
            let mut system = machine();
            let late = install(&mut system, &scratch.file(), &asked(wanted));
            assert_eq!((late, system.said), (early, vec![reason]));
        }
        assert_eq!(in_vain(&asked(Some("1")), &Ok(None), list), None);
        // Why there is no list is for the setup to say.
        let no_list = || Err(io::Error::other("no audio service"));
        assert_eq!(in_vain(&asked(Some("webcam")), &Ok(None), no_list), None);
    }

    #[test]
    fn what_is_installed_or_cannot_be_read_is_left_to_the_setup_with_the_rights() {
        let scratch = Scratch::new();
        let list = || Ok(vec![endpoint(1, "Mic", Presence::Active)]);
        let any = microphone();
        let named = |microphone| Request {
            microphone,
            ..request(&any)
        };
        // Nobody knows whether the effect is on a microphone already.
        for kind in [
            io::ErrorKind::InvalidData,
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::ResourceBusy,
        ] {
            for wanted in [None, Some("webcam")] {
                assert_eq!(in_vain(&named(wanted), &Err(kind.into()), list), None);
            }
        }
        // Interrupted: the sound may have to be started first.
        let mut journal = Journal::create(&scratch.file(), &any.id, "Mic", None).unwrap();
        let load = || Journal::load(&scratch.file());
        for wanted in [None, Some("webcam")] {
            assert_eq!(in_vain(&named(wanted), &load(), list), None);
        }
        // Whole: it stays where it is, unless another one is named.
        journal.backup.slot = Some("efx".to_owned());
        journal.save().unwrap();
        assert_eq!(in_vain(&named(None), &load(), list), None);
        let (outcome, _) = in_vain(&named(Some("webcam")), &load(), list).unwrap();
        assert_eq!(outcome, Outcome::NoSuchMicrophone);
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
            assert!(system.said(&text::unclear(consent, true)));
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
            let other = text::locked_out("communications", words);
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
                Outcome::ShutsOut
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
                match locks_out {
                    true => Outcome::ShutsOut,
                    false => Outcome::NothingLoaded { consent: false },
                }
            );
            assert_eq!(system.tests, 1);
            assert!(system.said(text::no_slot(locks_out, true)));
            assert!(!system.said(text::NO_SLOT_RUNS) && !system.said(text::ONLY_LOCKS_OUT));
            // And what is suggested works.
            asked.slot = None;
            asked.replace = true;
            assert!(installed(&mut system, &scratch.file(), &asked));
        }
    }

    #[test]
    fn once_the_time_is_up_no_further_slot_is_begun_and_all_is_put_back() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(vendor_machine(), &[(Slot::PreMix, EVERY_STREAM)]);
        let original = system.registry.contents();
        system.slow_from_test = Some(2);
        let microphone = microphone();
        let outcome = install(&mut system, &scratch.file(), &request(&microphone));
        assert_eq!(outcome, Outcome::OutOfTime { consent: false });
        assert_eq!(system.tests, 2);
        assert!(system.said(text::TIME_IS_UP));
        assert_eq!(system.registry.contents(), original);
        assert!(system.audio_running);

        // After the last slot there is nothing left out to speak of.
        let mut system = FakeSystem::new(vendor_machine(), &[]);
        system.slow_from_test = Some(4);
        let outcome = install(&mut system, &scratch.file(), &request(&microphone));
        assert_eq!(outcome, Outcome::NothingLoaded { consent: false });
        assert_eq!(system.tests, 4);
        assert!(!system.said(text::TIME_IS_UP));
    }

    #[test]
    fn a_slot_that_keeps_recordings_shut_does_not_stay_because_the_time_is_up() {
        let scratch = Scratch::new();
        let working = [(Slot::Endpoint, EVERY_STREAM), (Slot::Mode, ORDINARY)];
        let mut system = FakeSystem::new(vendor_machine(), &working);
        let chats = &ORDINARY[1..];
        system.shut.push((Slot::Endpoint, chats, no_library()));
        system.slow_from_test = Some(1);
        let microphone = microphone();
        let outcome = install(&mut system, &scratch.file(), &request(&microphone));
        assert_eq!(outcome, Outcome::ShutsOut);
        assert_eq!(system.tests, 1);
        let said = |text| system.said.iter().position(|line| line == text);
        assert!(said(text::TIME_IS_UP).unwrap() < said(text::ONLY_LOCKS_OUT).unwrap());
        assert_eq!(system.registry.contents(), vendor_machine().contents());
        assert!(system.audio_running && !scratch.file().exists());
    }

    #[test]
    fn a_first_slot_that_takes_too_long_is_kept_if_it_works() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        system.slow_from_test = Some(0);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(!system.said(text::TIME_IS_UP));
    }

    #[test]
    fn the_older_installation_comes_back_even_if_the_time_is_up() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        system.fresh();
        system.carries = BUILD + 1;
        system.broken = vec![BUILD + 1];
        system.slow_from_test = Some(1);
        let outcome = install(&mut system, &scratch.file(), &request(&microphone));
        assert_eq!(outcome, Outcome::WentBack);
        assert!(system.said(text::TIME_IS_UP));
        assert_eq!(system.registered().as_deref(), Some(LIBRARY));
        assert_eq!(system.attached(&microphone.id), [Slot::Endpoint]);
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
        assert!(system.said(&text::unclear(false, true)));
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
            let mut slow = FakeSystem::new(bare_machine(), &[]);
            slow.slow_from_test = Some(1);
            let mut asked = request(&microphone);
            asked.allow_unsigned = consent;
            let outcome = install(&mut slow, &Scratch::new().file(), &asked);
            assert_eq!(outcome, Outcome::OutOfTime { consent });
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
