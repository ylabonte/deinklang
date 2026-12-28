//! Installing and uninstalling, as a sequence of steps against the registry
//! and the rest of the system. Both are behind traits, so that the
//! sequence, with its fallbacks and its way back, runs in tests on any
//! platform.
//!
//! Before the first change, installing checks what can be known without
//! one: nothing is installed yet, the library is at hand, the microphone is
//! there and this program may record from it. Whatever is wrong with that
//! ends it with everything as it was, the sound included. Then:
//!
//! 1. Stop the audio services, so that the audio engine lets go of the
//!    library and does not see half an installation.
//! 2. Copy the library, register its COM class and the processing object,
//!    create the shared block.
//! 3. Set the switch for unsigned effects if the user asked for it.
//! 4. Attach the object to one slot of the microphone, start the audio
//!    services, and run the self-test. If the audio engine did not run the
//!    object, take the slot back and try the next
//!    ([`crate::plan::order`]). If the microphone does not open any more, or
//!    delivers too little to tell by, that says nothing about the slot, and
//!    no other one is tried.
//! 5. If no slot works, or anything fails on the way, take everything
//!    back.
//!
//! Every registry change goes through the [`Journal`], which writes it to
//! the backup file first. The file is there before the sound stops for the
//! first time and goes after everything else is done, and it says that an
//! installation is whole only while nothing is being done to it. So
//! whatever ends the program half-way, the next one knows that it did.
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

use std::io;
use std::path::Path;

use deinklang_service::attach::{Outcome, Reach, Stage};
use deinklang_windows::Mode;
use deinklang_windows::identity::{
    APO_FLAGS, COPYRIGHT, FRIENDLY_NAME, IID_AUDIO_PROCESSING_OBJECT, MAJOR_VERSION, MINOR_VERSION,
    guid_string,
};

use crate::endpoint::{self, Endpoint, FxState, Unselected, is_ours, is_registered};
use crate::journal::{self, Journal, Undo, Undone};
use crate::names;
use crate::plan::{self, Slot};
use crate::registry::{Registry, Value};
use crate::selftest::{self, Judgement, ModeResult, Reaches, StreamFault};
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

    /// Records from the microphone for a moment, the way an ordinary
    /// program does, to see whether it can be tested on at all.
    fn try_microphone(&mut self, endpoint: &str) -> Result<(), StreamFault>;

    /// The build of the library there is to install, or why there is none.
    fn library(&self) -> Result<u64, String>;

    /// Copies the library to where the audio engine can load it and
    /// returns that path.
    fn install_library(&mut self) -> io::Result<String>;

    /// Removes the copies of every build; a missing one is not an error.
    fn remove_library(&mut self) -> io::Result<()>;

    /// Creates the shared block if there is none and sets the mode.
    fn prepare_block(&mut self, mode: Mode) -> io::Result<()>;

    /// Removes the shared block; a missing one is not an error.
    fn remove_block(&mut self) -> io::Result<()>;

    /// Opens the microphone in every kind of stream and reports whether the
    /// object ran. Fails if that cannot be watched.
    fn self_test(&mut self, endpoint: &str) -> io::Result<Vec<ModeResult>>;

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
    /// The microphone, as the user put it ([`endpoint::select`]).
    pub microphone: &'a str,
    /// Set the switch that lets the audio engine load unsigned effects.
    pub allow_unsigned: bool,
    /// The mode the object starts in.
    pub mode: Mode,
    /// Use this slot and no other.
    pub slot: Option<Slot>,
    /// Run the self-test and act on it. Without it the first slot stays
    /// whatever happens, for machines that want a reboot in between.
    pub verify: bool,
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
    let mut notes = Vec::new();
    for endpoint in registry.subkeys(names::CAPTURE)? {
        let key = names::fx_key(&endpoint);
        for (name, value) in registry.values(&key)? {
            if value.as_string().is_some_and(|class| is_ours(&class)) {
                registry.delete_value(&key, &name)?;
                notes.push(format!(r"Removed a leftover of Deinklang: {key}\{name}"));
            }
        }
    }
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

/// Everything the checks before the first change found.
struct Ready {
    endpoint: Endpoint,
    /// What the microphone's key holds before anything is touched.
    original: FxState,
    journal: Journal,
}

/// Why the installation did not begin: the outcome, and the reason in
/// words.
type Refusal = (Outcome, String);

/// Refuses if the backup, which was looked for at `path`, tells of an
/// installation, or may do so.
fn nothing_installed(backup: &io::Result<Option<Journal>>, path: &Path) -> Result<(), Refusal> {
    match backup {
        Ok(None) => Ok(()),
        // Replacing an installation would begin here.
        Ok(Some(journal)) if journal.backup.slot.is_some() => Err((
            Outcome::AlreadyThere,
            format!(
                "Deinklang is installed already (there is a backup at {}). Run `uninstall` first.",
                path.display()
            ),
        )),
        Ok(Some(_)) => Err((Outcome::Failed, text::UNFINISHED.to_owned())),
        Err(error) => Err((
            Outcome::Unreadable,
            format!(
                "There is a backup of an earlier installation that cannot be read: {}",
                text::reason(error)
            ),
        )),
    }
}

/// Checks everything that can be known without a change to the machine,
/// and starts the backup. The sound runs all the while.
fn prepare(system: &mut dyn System, backup: &Path, request: &Request) -> Result<Ready, Refusal> {
    let failed = |reason: String| (Outcome::Failed, reason);
    nothing_installed(&Journal::load(backup), backup)?;
    system
        .library()
        .map_err(|reason| (Outcome::PartMissing, reason))?;

    let endpoints = system.endpoints().map_err(|error| {
        failed(format!(
            "Cannot list the microphones: {error}. {}",
            text::WITHOUT_SOUND
        ))
    })?;
    let endpoint =
        endpoint::select(&endpoints, request.microphone).map_err(|refused| match refused {
            Unselected::Unknown(reason) => (Outcome::NoSuchMicrophone, reason),
            Unselected::NotActive(reason) => (Outcome::MicrophoneUnavailable, reason),
        })?;
    let unreadable = |error: io::Error| failed(format!("Cannot read the registry: {error}."));
    if !is_registered(system, endpoint.guid()).map_err(unreadable)? {
        return Err(failed(format!(
            r"The registry has no key for {} where Windows keeps its microphones ({}\{}). \
              Without it there is nothing to attach the effect to.",
            endpoint.name,
            names::CAPTURE,
            endpoint.guid()
        )));
    }
    let original = FxState::read(system, endpoint.guid()).map_err(unreadable)?;
    if request.verify {
        system
            .try_microphone(&endpoint.id)
            .map_err(|fault| match fault {
                StreamFault::Denied(reason) => (
                    Outcome::MicrophoneDenied,
                    format!("{} cannot be recorded from: {reason}.", endpoint.name),
                ),
                StreamFault::Unavailable(reason) => (
                    Outcome::MicrophoneUnavailable,
                    format!("{} cannot be tested: {reason}.", endpoint.name),
                ),
            })?;
    }

    let enhancements = original.get(names::DISABLE_EFFECTS);
    let journal =
        Journal::create(backup, &endpoint.id, &endpoint.name, enhancements).map_err(|error| {
            failed(format!(
                "Cannot write the backup to {}: {error}.",
                backup.display()
            ))
        })?;
    Ok(Ready {
        endpoint: endpoint.clone(),
        original,
        journal,
    })
}

/// Attaches the object to the microphone. Unless it is installed in the
/// end, everything is as it was before, or the outcome says that it is
/// not.
pub fn install(system: &mut dyn System, backup: &Path, request: &Request) -> Outcome {
    system.stage(Stage::Preparing);
    let ready = match prepare(system, backup, request) {
        Ok(ready) => ready,
        Err((outcome, reason)) => {
            system.say(&format!("{reason} Nothing was changed."));
            return outcome;
        }
    };
    let Ready {
        endpoint,
        original,
        mut journal,
    } = ready;
    system.say(&format!(
        "Installing on {} {}.",
        endpoint.name,
        endpoint.guid()
    ));
    system.say(text::KEEP_OPEN);

    let ended = match attach(system, &mut journal, request, &endpoint, &original) {
        Ok(Attempt::Installed(slot)) => {
            system.say(&format!("Installed as {}.", slot.title()));
            system.say(slot.limits());
            system.say(text::after_install(request.mode));
            let reaches = journal.backup.reaches;
            return Outcome::Done {
                reach: reaches.map_or(Reach::NotEvery, |reaches| reaches.reach()),
                tested: request.verify,
            };
        }
        Ok(Attempt::NotLoaded) => {
            system.say("The audio engine did not run the effect in any slot.");
            Outcome::NothingLoaded {
                consent: switch_is_set(system),
            }
        }
        Ok(Attempt::Untestable) => {
            system.say(text::UNTESTABLE);
            Outcome::MicrophoneUnavailable
        }
        Err(error) => {
            system.say(&format!("The installation failed: {error}"));
            Outcome::Failed
        }
    };
    let back = roll_back(system, journal, &original);
    if let Outcome::NothingLoaded { consent } = ended {
        system.say(text::nothing_loaded(consent));
    }
    back.unwrap_or(ended)
}

/// Whether the audio engine is let load effects that are not signed.
fn switch_is_set(system: &dyn System) -> bool {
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
    Installed(Slot),
    /// No slot works. The audio services are stopped.
    NotLoaded,
    /// The microphone did not open for the test, or hardly delivered.
    Untestable,
}

/// Steps 1 to 4. `original` is what the microphone's key held before the
/// installation.
fn attach(
    system: &mut dyn System,
    journal: &mut Journal,
    request: &Request,
    endpoint: &Endpoint,
    original: &FxState,
) -> io::Result<Attempt> {
    system.stop_audio()?;
    for note in sweep(system)? {
        system.say(&note);
    }

    let build = system.library().map_err(io::Error::other)?;
    let library = system.install_library()?;
    journal.backup.build = Some(format!("{build:016x}"));
    journal.backup.library = Some(library.clone());
    journal.save()?;
    journal.create_key(system, &names::class_key(), true)?;
    journal.create_key(system, &names::apo_key(), true)?;
    system.create_key(&names::server_key())?;
    for (key, name, value) in registration(&library) {
        system.set(&key, name, &value)?;
    }
    system.say(&format!("Registered {library}."));
    system.prepare_block(request.mode)?;

    if switch_is_set(system) {
        system.say(text::SWITCH_ALREADY_SET);
    } else if request.allow_unsigned {
        journal.create_key(system, names::AUDIO, false)?;
        journal.set(system, names::AUDIO, names::SWITCH, Some(&Value::dword(1)))?;
        system.say(text::SWITCH_SET);
    } else {
        system.say(text::SWITCH_EXPLAINED);
    }

    let fx_key = names::fx_key(endpoint.guid());
    let slots = match request.slot {
        Some(slot) => vec![slot],
        None => plan::order(original).to_vec(),
    };
    let of = slots.len() as u32;
    for (n, slot) in (1..).zip(slots) {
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

        let judgement = if request.verify {
            system.stage(Stage::Testing);
            let results = system.self_test(&endpoint.id)?;
            for line in selftest::table(&results) {
                system.say(&line);
            }
            // The one thing that cannot be found out again afterwards.
            system.keep_log();
            journal.backup.reaches = Some(Reaches::of(&results));
            selftest::judge(&results)
        } else {
            system.say("Not tested, as asked. Run `selftest` to see whether it works.");
            Judgement::Loaded
        };
        match judgement {
            Judgement::Loaded => {
                journal.finish(system, slot.name())?;
                return Ok(Attempt::Installed(slot));
            }
            Judgement::Untestable => return Ok(Attempt::Untestable),
            Judgement::NotLoaded => {}
        }
        system.stop_audio()?;
        restore_enhancements(system, &fx_key, original.get(names::DISABLE_EFFECTS))?;
        journal.undo_to(system, mark)?;
    }
    Ok(Attempt::NotLoaded)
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

/// Step 5: puts everything back, whatever state the installation is in.
/// `original` is what the microphone's key held before. Returns what is
/// worse than what led here, if anything is: no sound, or something that
/// could not be put back.
fn roll_back(system: &mut dyn System, mut journal: Journal, original: &FxState) -> Option<Outcome> {
    system.stage(Stage::PuttingBack);
    system.say("Taking everything back.");
    let stopped = system.stop_audio();
    report(system, "Stopping the audio services", stopped);
    if !take_back(system, &mut journal, Undo::Everything) {
        return Some(left_incomplete(system));
    }
    let library = system.remove_library();
    report(system, "Removing the library", library);
    let block = system.remove_block();
    report(system, "Removing the shared block", block);
    let started = start_audio(system);

    let guid = journal.backup.endpoint_guid().to_owned();
    discard(system, journal);
    // Windows may have written to the key while the effect was tried.
    let differences = match FxState::read(system, &guid) {
        Ok(now) => original.differences(&now),
        Err(error) => vec![format!("it cannot be read: {error}")],
    };
    if !differences.is_empty() {
        system.say(&format!(
            "The installation's own changes are taken back, but the microphone's effect \
             settings are not what they were before: {}.",
            differences.join("; ")
        ));
    } else if started {
        system.say("Everything is as it was before.");
    } else {
        system.say("The registry is as it was before.");
    }
    (!started).then_some(Outcome::SoundNotStarted)
}

/// What is left if a value could not be put back: the effect stays whole,
/// and the sound comes back.
fn left_incomplete(system: &mut dyn System) -> Outcome {
    let started = start_audio(system);
    system.say(text::UNDO_INCOMPLETE);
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
    if let Some(journal) = &mut journal
        && let Err(error) = journal.reopen()
    {
        system.say(&text::not_updated(&error));
        return Outcome::Failed;
    }
    system.say(text::KEEP_OPEN);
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
                return left_incomplete(system);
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
            let library = system.remove_library();
            report(system, "Removing the library", library);
            let block = system.remove_block();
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
    use crate::selftest::tests::results;
    use crate::selftest::{StreamMode, Verdict};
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
        pub library: bool,
        pub block: Option<Mode>,
        /// How often the self-test ran.
        pub tests: usize,
        /// What Windows itself writes into the microphone's effects key
        /// while the self-test of the given number (from 1) runs.
        pub windows_writes: Vec<(usize, &'static str, Value)>,
        /// From the first self-test on, the microphone's effects key takes
        /// no more writes.
        pub locks_after_test: bool,
        /// How many changes to the machine were asked for so far.
        pub changes: usize,
        /// The one of them that fails, and the one before which the
        /// program is ended, counted from 1.
        pub fail_at: Option<usize>,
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
            if self.fail_at == Some(self.changes) {
                return Err(io::Error::other("went wrong"));
            }
            Ok(())
        }

        /// What has to hold whatever happened: if the microphone names the
        /// effect, Windows finds it.
        fn assert_no_dangling_effect(&self, when: &str) {
            if self.attached(&microphone().id).is_empty() {
                return;
            }
            assert!(self.library, "{when}: no library");
            for (key, name, value) in registration(LIBRARY) {
                assert_eq!(
                    self.registry.get(&key, name).unwrap(),
                    Some(value),
                    "{when}: {key} {name}"
                );
            }
        }

        /// Forgets what happened so far, for the next act.
        pub fn fresh(&mut self) {
            self.steps.clear();
            self.said.clear();
            self.stages.clear();
            self.tests = 0;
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
        fn attached(&self, endpoint: &str) -> Vec<Slot> {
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
            self.audio_running = true;
            Ok(())
        }

        fn endpoints(&mut self) -> io::Result<Vec<Endpoint>> {
            if self.failing.contains(&"list microphones") {
                return Err(io::Error::other("the audio service does not run"));
            }
            Ok(self.endpoints.clone())
        }

        fn try_microphone(&mut self, endpoint: &str) -> Result<(), StreamFault> {
            assert!(self.audio_running, "nothing to record without audio");
            assert_eq!(endpoint, microphone().id);
            self.microphone_fault.clone().map_or(Ok(()), Err)
        }

        fn library(&self) -> Result<u64, String> {
            if self.library_missing {
                Err(text::NO_LIBRARY.to_owned())
            } else {
                Ok(BUILD)
            }
        }

        fn install_library(&mut self) -> io::Result<String> {
            assert!(!self.audio_running, "the engine may hold the library");
            self.step("install library")?;
            self.library = true;
            Ok(LIBRARY.to_owned())
        }

        fn remove_library(&mut self) -> io::Result<()> {
            self.step("remove library")?;
            self.library = false;
            Ok(())
        }

        fn prepare_block(&mut self, mode: Mode) -> io::Result<()> {
            self.step("prepare block")?;
            self.block = Some(mode);
            Ok(())
        }

        fn remove_block(&mut self) -> io::Result<()> {
            self.step("remove block")?;
            self.block = None;
            Ok(())
        }

        fn self_test(&mut self, endpoint: &str) -> io::Result<Vec<ModeResult>> {
            assert!(self.audio_running, "nothing to test without audio");
            if self.failing.contains(&"self-test") {
                return Err(io::Error::other("the shared block cannot be opened"));
            }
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
            let mut results = results(&ran);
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
            for (test, name, value) in self.windows_writes.clone() {
                if test == self.tests {
                    let guid = endpoint.rsplit('.').next().unwrap();
                    self.registry
                        .set(&names::fx_key(guid), name, &value)
                        .unwrap();
                }
            }
            if self.locks_after_test {
                self.registry.refuse.push("FxProperties".to_owned());
            }
            Ok(results)
        }

        fn stage(&mut self, stage: Stage) {
            self.stages.push(stage);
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

    const BUILD: u64 = 0xAB;
    const LIBRARY: &str = r"C:\Program Files\Deinklang\deinklang_apo-00000000000000ab.dll";

    pub fn installed(system: &mut FakeSystem, backup: &Path, request: &Request) -> bool {
        matches!(install(system, backup, request), Outcome::Done { .. })
    }

    fn removed(system: &mut FakeSystem, backup: &Path) -> bool {
        uninstall(system, backup) == Outcome::FINISHED
    }

    fn request(microphone: &Endpoint) -> Request<'_> {
        Request {
            microphone: microphone.guid(),
            allow_unsigned: false,
            mode: Mode::Probe,
            slot: None,
            verify: true,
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
    fn vendor_machine() -> MemoryRegistry {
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

    fn slot_value(system: &FakeSystem, pid: u32) -> Option<String> {
        system
            .get(&names::fx_key(GUID), &names::fx(pid))
            .unwrap()
            .and_then(|value| value.as_string())
    }

    const OURS: &str = "{00FC2DDE-A6EB-4EA6-AD32-98820846177C}";
    const EVERY_STREAM: &[StreamMode] = &StreamMode::ALL;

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
                "install library",
                "prepare block",
                "start audio",
                "self-test"
            ]
        );
        assert!(system.audio_running);
        assert_eq!(system.block, Some(Mode::Probe));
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
                "install library",
                "prepare block",
                "start audio",
                "self-test",
                "stop audio",
                "start audio",
                "self-test"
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
            assert!(!system.library);
            assert_eq!(system.block, None);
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
                "remove library",
                "remove block",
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
    fn a_second_installation_is_refused_without_touching_anything() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        let there = system.registry.contents();

        system.fresh();
        assert!(!installed(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.steps.is_empty());
        assert!(system.said("installed already"));
        assert_eq!(system.registry.contents(), there);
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
            assert!(!system.library);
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
        request.microphone = "1";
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
        assert!(system.library);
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
        assert!(system.library);
        assert_eq!(system.block, Some(Mode::Probe));
        assert_eq!(system.steps, ["stop audio", "start audio"]);

        system.registry.refuse.clear();
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), bare_machine().contents());
        assert!(!system.library);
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
        assert!(system.library);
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
        assert!(system.library, "the library stays with its registration");
        assert!(system.key_exists(&names::class_key()).unwrap());
        assert!(system.key_exists(&names::apo_key()).unwrap());
        assert!(scratch.file().exists());
        assert!(system.audio_running);

        system.registry.refuse.clear();
        system.fresh();
        assert!(removed(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), machine.contents());
        assert!(!system.library);
    }

    #[test]
    fn a_slot_can_be_forced_and_left_untested() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        let mut request = request(&microphone);
        request.slot = Some(Slot::Mode);
        request.verify = false;
        request.mode = Mode::Chain;
        assert!(installed(&mut system, &scratch.file(), &request));
        assert_eq!(system.tests, 0);
        assert_eq!(slot_value(&system, pid::MODE).as_deref(), Some(OURS));
        assert_eq!(system.block, Some(Mode::Chain));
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
        let refused = |error| nothing_installed(&Err(error), Path::new("backup.toml"));
        let (outcome, reason) = refused(io::ErrorKind::ResourceBusy.into()).unwrap_err();
        assert_eq!(outcome, Outcome::Unreadable);
        assert!(reason.ends_with(text::IN_USE), "{reason}");
        let (outcome, reason) = refused(io::Error::other("broken")).unwrap_err();
        assert_eq!(outcome, Outcome::Unreadable);
        assert!(reason.ends_with("cannot be read: broken."), "{reason}");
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
        system.failing = vec!["stop audio", "remove library", "remove block"];
        assert!(removed(&mut system, &scratch.file()));
        assert!(system.said("Stopping the audio services failed: stop audio went wrong"));
        assert!(system.said("Removing the library failed"));
        assert!(system.said("Removing the shared block failed"));
        assert_eq!(system.registry.contents(), bare_machine().contents());

        // A registry that cannot even be searched is not "removed", and
        // what a microphone might still name stays.
        system.fresh();
        system.library = true;
        system.failing = vec!["list keys"];
        assert!(!removed(&mut system, &scratch.file()));
        assert!(system.said("Looking for leftovers failed: cannot list keys"));
        assert!(system.library);
        assert!(system.audio_running);
        assert!(!system.said("is removed"));
    }

    /// Asserts that an installation is refused with `outcome` before it
    /// changed anything, the sound included; returns what was said.
    fn assert_refused(mut system: FakeSystem, wanted: &str, outcome: Outcome) -> String {
        let scratch = Scratch::new();
        let machine = system.registry.contents();
        let request = Request {
            microphone: wanted,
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

    #[test]
    fn an_installation_that_is_there_is_told_from_one_that_was_interrupted() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        let request = request(&microphone);
        assert!(installed(&mut system, &scratch.file(), &request));
        assert_eq!(
            install(&mut system, &scratch.file(), &request),
            Outcome::AlreadyThere
        );

        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.backup.slot = None;
        journal.save().unwrap();
        assert_eq!(
            install(&mut system, &scratch.file(), &request),
            Outcome::Failed
        );
        assert!(system.said(text::UNFINISHED));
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
        journal.reopen().unwrap();
        std::fs::write(&copy, finished).unwrap();
        std::fs::write(&next, "").unwrap();

        system.fresh();
        assert_eq!(install(&mut system, &file, &request), Outcome::Failed);
        assert!(system.said(text::UNFINISHED));
        assert!(system.steps.is_empty());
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
                let back = system.registry.contents() == vendor_machine().contents();
                let recorded = outcome == Outcome::UndoIncomplete && scratch.file().exists();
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
                assert!(!system.library, "{when}");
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
    fn ended(system: &mut FakeSystem, at: usize, act: impl FnOnce(&mut FakeSystem)) -> bool {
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
                let snapshot = Snapshot {
                    backup: Ok(Some(&journal)),
                    carried: None,
                    library_present: false,
                    block: Err(String::new()),
                };
                let shown = status(&system, &snapshot).unwrap();
                assert!(shown[0].contains(text::UNFINISHED), "{when}: {}", shown[0]);

                system.fresh();
                let outcome = install_all(&mut system, backup, None);
                assert_eq!(outcome, Outcome::Failed, "{when}");
                assert!(system.said(text::UNFINISHED), "{when}");
                assert!(system.steps.is_empty(), "{when}");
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
                assert_eq!(system.library, whole, "{when}");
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
