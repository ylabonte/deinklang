//! Installing and uninstalling, as a sequence of steps against the registry
//! and the rest of the system. Both are behind traits, so that the
//! sequence, with its fallbacks and its way back, runs in tests on any
//! platform.
//!
//! Installing:
//!
//! 1. Stop the audio services, so that the audio engine lets go of the
//!    library and does not see half an installation.
//! 2. Copy the library, register its COM class and the processing object,
//!    create the shared block.
//! 3. Set the switch for unsigned effects if the user asked for it.
//! 4. Attach the object to one slot of the microphone, start the audio
//!    services, and run the self-test. If the audio engine did not run the
//!    object, take the slot back and try the next
//!    ([`crate::plan::order`]).
//! 5. If no slot works, or anything fails on the way, take everything
//!    back.
//!
//! Every registry change goes through the [`Journal`], which writes it to
//! the backup file first.
//!
//! Taking back has one rule above the others: the effect is removed whole
//! or not at all. If a value cannot be put back, the microphone may still
//! name the effect, so its registration and its library stay until a later
//! `uninstall` gets everything back. And nothing is called "as it was
//! before" without a look at what the microphone's values hold.

use std::io;
use std::path::Path;

use deinklang_windows::Mode;
use deinklang_windows::identity::{
    APO_FLAGS, COPYRIGHT, FRIENDLY_NAME, IID_AUDIO_PROCESSING_OBJECT, MAJOR_VERSION, MINOR_VERSION,
    guid_string,
};

use crate::endpoint::{Endpoint, FxState, is_ours, is_registered};
use crate::journal::{Journal, Stored, Undo, Undone};
use crate::names;
use crate::plan::{self, Slot};
use crate::registry::{Registry, Value};
use crate::selftest::{self, ModeResult};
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

    /// Copies the library to where the audio engine can load it and
    /// returns that path.
    fn install_library(&mut self) -> io::Result<String>;

    /// Removes the copy; a missing one is not an error.
    fn remove_library(&mut self) -> io::Result<()>;

    /// Creates the shared block if there is none and sets the mode.
    fn prepare_block(&mut self, mode: Mode) -> io::Result<()>;

    /// Removes the shared block; a missing one is not an error.
    fn remove_block(&mut self) -> io::Result<()>;

    /// Opens the microphone in every kind of stream and reports whether the
    /// object ran.
    fn self_test(&mut self, endpoint: &str) -> Vec<ModeResult>;

    /// Tells the user, and the log file, what is going on.
    fn say(&mut self, line: &str);
}

/// What the user asked for.
#[derive(Clone, Debug)]
pub struct Request<'a> {
    pub endpoint: &'a Endpoint,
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
    Ok(notes)
}

/// Attaches the object to the microphone. Returns whether it is installed
/// now; if not, everything is as it was before.
pub fn install(system: &mut dyn System, backup: &Path, request: &Request) -> bool {
    let endpoint = request.endpoint;
    // What the microphone's key holds before anything is touched.
    let original = match is_registered(system, endpoint.guid()) {
        Ok(true) => FxState::read(system, endpoint.guid()),
        Ok(false) => {
            system.say(&format!(
                r"The registry has no key for {} where Windows keeps its microphones ({}\{}). \
                  Without it there is nothing to attach the effect to. Nothing was changed.",
                endpoint.name,
                names::CAPTURE,
                endpoint.guid()
            ));
            return false;
        }
        Err(error) => Err(error),
    };
    let original = match original {
        Ok(original) => original,
        Err(error) => {
            system.say(&format!(
                "Cannot read the registry: {error}. Nothing was changed."
            ));
            return false;
        }
    };
    let created = Journal::create(backup, &endpoint.id, &endpoint.name).and_then(|mut journal| {
        journal.backup.enhancements = original.get(names::DISABLE_EFFECTS).map(Stored::from);
        journal.save().map(|()| journal)
    });
    let mut journal = match created {
        Ok(journal) => journal,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            system.say(&format!(
                "Deinklang is installed already (there is a backup at {}). Run `uninstall` \
                 first.",
                backup.display()
            ));
            return false;
        }
        Err(error) => {
            system.say(&format!(
                "Cannot write the backup to {}: {error}. Nothing was changed.",
                backup.display()
            ));
            return false;
        }
    };
    system.say(&format!(
        "Installing on {} {}.",
        endpoint.name,
        endpoint.guid()
    ));
    system.say(text::KEEP_OPEN);

    match attach(system, &mut journal, request, &original) {
        Ok(Some(slot)) => {
            system.say(&format!("Installed as {}.", slot.title()));
            system.say(slot.limits());
            system.say(text::after_install(request.mode));
            true
        }
        Ok(None) => {
            system.say("The audio engine did not run the effect in any slot.");
            let switch_set = system
                .get(names::AUDIO, names::SWITCH)
                .ok()
                .flatten()
                .and_then(|value| value.as_dword())
                == Some(1);
            roll_back(system, journal, &original);
            system.say(text::nothing_loaded(switch_set));
            false
        }
        Err(error) => {
            system.say(&format!("The installation failed: {error}"));
            roll_back(system, journal, &original);
            false
        }
    }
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

/// Steps 1 to 4. Returns the slot that works, or `None` with the audio
/// services stopped if none does. `original` is what the microphone's key
/// held before the installation.
fn attach(
    system: &mut dyn System,
    journal: &mut Journal,
    request: &Request,
    original: &FxState,
) -> io::Result<Option<Slot>> {
    system.stop_audio()?;
    for note in sweep(system)? {
        system.say(&note);
    }

    let library = system.install_library()?;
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

    let switch = system
        .get(names::AUDIO, names::SWITCH)?
        .and_then(|value| value.as_dword());
    if switch == Some(1) {
        system.say(text::SWITCH_ALREADY_SET);
    } else if request.allow_unsigned {
        journal.create_key(system, names::AUDIO, false)?;
        journal.set(system, names::AUDIO, names::SWITCH, Some(&Value::dword(1)))?;
        system.say(text::SWITCH_SET);
    } else {
        system.say(text::SWITCH_EXPLAINED);
    }

    let fx_key = names::fx_key(request.endpoint.guid());
    let slots = match request.slot {
        Some(slot) => vec![slot],
        None => plan::order(original).to_vec(),
    };
    for slot in slots {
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

        let loaded = if request.verify {
            let results = system.self_test(&request.endpoint.id);
            for line in selftest::table(&results) {
                system.say(&line);
            }
            selftest::loaded(&results)
        } else {
            system.say("Not tested, as asked. Run `selftest` to see whether it works.");
            true
        };
        if loaded {
            journal.backup.slot = Some(slot.name().to_owned());
            journal.save()?;
            return Ok(Some(slot));
        }
        system.stop_audio()?;
        restore_enhancements(system, &fx_key, original.get(names::DISABLE_EFFECTS))?;
        journal.undo_to(system, mark)?;
    }
    Ok(None)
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
/// `original` is what the microphone's key held before.
fn roll_back(system: &mut dyn System, mut journal: Journal, original: &FxState) {
    system.say("Taking everything back.");
    let stopped = system.stop_audio();
    report(system, "Stopping the audio services", stopped);
    if !take_back(system, &mut journal, Undo::Everything) {
        start_audio(system);
        system.say(text::UNDO_INCOMPLETE);
        return;
    }
    let library = system.remove_library();
    report(system, "Removing the library", library);
    let block = system.remove_block();
    report(system, "Removing the shared block", block);
    let started = start_audio(system);

    let guid = journal.backup.endpoint_guid().to_owned();
    if let Err(error) = journal.discard() {
        system.say(&format!("Could not remove the backup file: {error}"));
    }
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
    undone.failures.is_empty()
}

/// Detaches the object and restores what the backup recorded. Returns
/// whether nothing of the installation is left.
pub fn uninstall(system: &mut dyn System, backup: &Path) -> bool {
    let journal = match Journal::load(backup) {
        Ok(journal) => journal,
        Err(error) => {
            system.say(&format!(
                "The backup cannot be read: {error}. Nothing was changed. The file lists the \
                 original registry values; restore them by hand, delete the file and run \
                 `uninstall` again to remove the rest."
            ));
            return false;
        }
    };
    system.say(text::KEEP_OPEN);
    let stopped = system.stop_audio();
    report(system, "Stopping the audio services", stopped);

    let mut complete = true;
    match journal {
        Some(mut journal) => {
            system.say(&format!(
                "Restoring what the installation on {} changed.",
                journal.backup.endpoint_name
            ));
            let switch_restored = journal
                .backup
                .changes
                .iter()
                .any(|change| change.name == names::SWITCH);
            if !take_back(system, &mut journal, Undo::Untouched) {
                // The effect stays whole: no sweeping, no removing.
                start_audio(system);
                system.say(text::UNDO_INCOMPLETE);
                return false;
            }
            if switch_restored {
                system.say(text::SWITCH_RESTORED);
            }
            let discarded = journal.discard();
            report(system, "Removing the backup file", discarded);
        }
        None => system.say("There is no backup: nothing is recorded as changed."),
    }

    match sweep(system) {
        Ok(notes) => {
            for note in notes {
                system.say(&note);
            }
        }
        Err(error) => {
            system.say(&format!("Looking for leftovers failed: {error}"));
            complete = false;
        }
    }
    let library = system.remove_library();
    report(system, "Removing the library", library);
    let block = system.remove_block();
    report(system, "Removing the shared block", block);
    start_audio(system);
    if complete {
        system.say("Deinklang's effect is removed.");
    }
    complete
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::endpoint::Presence;
    use crate::endpoint::tests::{GUID, endpoint};
    use crate::journal::tests::Scratch;
    use crate::names::pid;
    use crate::registry::memory::MemoryRegistry;
    use crate::selftest::tests::results;
    use crate::selftest::{StreamMode, Verdict};

    /// A machine that records what is done to it, and in which the audio
    /// engine runs the object only in the slots named.
    #[derive(Default)]
    pub struct FakeSystem {
        pub registry: MemoryRegistry,
        /// Slots in which the self-test finds the object running, with the
        /// kinds of stream it runs for.
        pub working: Vec<(Slot, Vec<StreamMode>)>,
        /// Another program keeps the object busy during the self-test.
        pub busy: bool,
        /// Steps that fail, by the name they are recorded under.
        pub failing: Vec<&'static str>,
        /// What happened, in order.
        pub steps: Vec<String>,
        pub said: Vec<String>,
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
    }

    impl FakeSystem {
        pub fn new(registry: MemoryRegistry, working: &[(Slot, &[StreamMode])]) -> Self {
            Self {
                registry,
                working: working
                    .iter()
                    .map(|(slot, modes)| (*slot, modes.to_vec()))
                    .collect(),
                audio_running: true,
                ..Self::default()
            }
        }

        /// Forgets what happened so far, for the next act.
        pub fn fresh(&mut self) {
            self.steps.clear();
            self.said.clear();
            self.tests = 0;
        }

        fn step(&mut self, name: &'static str) -> io::Result<()> {
            if self.failing.contains(&name) {
                self.steps.push(format!("{name} (fails)"));
                return Err(io::Error::other(format!("{name} went wrong")));
            }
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
            assert!(!self.audio_running, "the engine may see half a change");
            if self.failing.contains(&"registry set") {
                return Err(io::Error::other(format!("set {key}: went wrong")));
            }
            self.registry.set(key, name, value)
        }

        fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
            self.registry.delete_value(key, name)
        }

        fn create_key(&mut self, key: &str) -> io::Result<()> {
            self.registry.create_key(key)
        }

        fn delete_key(&mut self, key: &str) -> io::Result<()> {
            self.registry.delete_key(key)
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

        fn install_library(&mut self) -> io::Result<String> {
            assert!(!self.audio_running, "the engine may hold the library");
            self.step("install library")?;
            self.library = true;
            Ok(r"C:\Program Files\Deinklang\deinklang_apo.dll".to_owned())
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

        fn self_test(&mut self, endpoint: &str) -> Vec<ModeResult> {
            assert!(self.audio_running, "nothing to test without audio");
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
            results
        }

        fn say(&mut self, line: &str) {
            self.said.push(line.to_owned());
        }
    }

    pub fn microphone() -> Endpoint {
        endpoint(1, "Microphone (Scarlett 2i2 USB)", Presence::Active)
    }

    fn request(endpoint: &Endpoint) -> Request<'_> {
        Request {
            endpoint,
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
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));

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
        for (key, name, value) in registration(r"C:\Program Files\Deinklang\deinklang_apo.dll") {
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
        assert_eq!(
            journal.backup.library.as_deref(),
            Some(r"C:\Program Files\Deinklang\deinklang_apo.dll")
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
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));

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
            assert!(!install(&mut system, &scratch.file(), &request));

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
        assert!(!install(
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
        assert!(install(&mut system, &scratch.file(), &request));
        assert_eq!(
            system.get(names::AUDIO, names::SWITCH).unwrap(),
            Some(Value::dword(1))
        );
        assert!(system.said("is set now"));

        system.fresh();
        assert!(uninstall(&mut system, &scratch.file()));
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
        assert!(install(&mut system, &scratch.file(), &request));
        assert!(system.said("is set already"));

        system.fresh();
        assert!(uninstall(&mut system, &scratch.file()));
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
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));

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
        assert!(uninstall(&mut system, &scratch.file()));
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
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
        assert_eq!(system.tests, 4, "the legacy slot came last");
        for newer in [pid::STREAM, pid::MODE, pid::ENDPOINT] {
            assert_eq!(slot_value(&system, newer), None);
        }

        assert!(uninstall(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), machine.contents());
    }

    #[test]
    fn a_missing_effects_key_is_created_and_removed_again() {
        let scratch = Scratch::new();
        let machine = bare_machine();
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
        assert!(!system.key_exists(&names::fx_key(GUID)).unwrap());
        let microphone = microphone();
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
        assert!(system.key_exists(&names::fx_key(GUID)).unwrap());
        assert!(uninstall(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), machine.contents());

        // Windows 11 24H2 puts keys of its own below a new FxProperties
        // key; then it has to stay.
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
        let windows_own = format!(r"{}\{{08e54ab7}}\User", names::fx_key(GUID));
        system.registry.create_key(&windows_own).unwrap();
        system.fresh();
        assert!(uninstall(&mut system, &scratch.file()));
        assert!(system.said("in place: it is not empty"));
        assert!(system.values(&names::fx_key(GUID)).unwrap().is_empty());
        assert!(system.key_exists(&windows_own).unwrap());
    }

    #[test]
    fn a_second_installation_is_refused_without_touching_anything() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
        let installed = system.registry.contents();

        system.fresh();
        assert!(!install(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.steps.is_empty());
        assert!(system.said("installed already"));
        assert_eq!(system.registry.contents(), installed);
    }

    #[test]
    fn a_step_that_fails_takes_the_installation_back() {
        for failing in ["install library", "prepare block", "start audio"] {
            let scratch = Scratch::new();
            let machine = vendor_machine();
            let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
            system.failing.push(failing);
            let microphone = microphone();
            assert!(!install(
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
            assert!(!install(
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
        assert!(!install(&mut system, &scratch.file(), &request(&odd)));
        assert!(system.steps.is_empty());
    }

    #[test]
    fn a_registry_that_cannot_be_read_stops_the_installation_before_it_begins() {
        let scratch = Scratch::new();
        let microphone = microphone();
        for failing in ["registry read", "read values"] {
            let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
            system.failing.push(failing);
            assert!(!install(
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
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
        assert!(system.said("Keep this window open"));
        system.fresh();
        assert!(uninstall(&mut system, &scratch.file()));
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
            assert!(!install(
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
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
        assert_eq!(
            system
                .get(&names::fx_key(GUID), names::DISABLE_EFFECTS)
                .unwrap(),
            None
        );
        assert!(uninstall(&mut system, &scratch.file()));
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
            assert!(install(&mut system, &scratch.file(), &request(&microphone)));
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
            assert!(uninstall(&mut system, &scratch.file()));
            assert!(system.said("They are on again, as they were."));
            assert_eq!(system.registry.contents(), machine.contents(), "{before:?}");
        }

        // Off before the installation: off again afterwards, and nothing
        // to say about it.
        let scratch = Scratch::new();
        let machine = vendor_machine();
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
        system
            .registry
            .set(
                &names::fx_key(GUID),
                names::DISABLE_EFFECTS,
                &Value::dword(1),
            )
            .unwrap();
        system.fresh();
        assert!(uninstall(&mut system, &scratch.file()));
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
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
        system
            .registry
            .set(
                &names::fx_key(GUID),
                names::DISABLE_EFFECTS,
                &Value::dword(1),
            )
            .unwrap();
        let installed = system.registry.contents();

        system.failing.push("registry set");
        system.fresh();
        assert!(!uninstall(&mut system, &scratch.file()));
        assert!(system.said(&format!(
            r"Could not put back {}\{}: ",
            names::fx_key(GUID),
            names::DISABLE_EFFECTS
        )));
        assert!(system.said("backup was kept"));
        assert_eq!(system.registry.contents(), installed);
        assert!(system.library);
        assert!(system.audio_running);

        system.failing.clear();
        system.fresh();
        assert!(uninstall(&mut system, &scratch.file()));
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
        assert!(!install(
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
        assert!(!install(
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
        assert!(install(&mut system, &scratch.file(), &request));
        let installed = system.registry.contents();

        system.registry.refuse.push("FxProperties".to_owned());
        system.fresh();
        assert!(!uninstall(&mut system, &scratch.file()));
        assert!(system.said("Could not put back"));
        assert!(system.said("backup was kept"));
        assert!(!system.said("is removed"));
        assert!(!system.said("leftover"));
        assert!(scratch.file().exists());
        assert!(system.audio_running);
        // The microphone still names the effect, and the effect is still
        // there to be found: registered, with its library.
        assert_eq!(slot_value(&system, pid::STREAM).as_deref(), Some(OURS));
        assert_eq!(system.registry.contents(), installed);
        assert!(system.library);
        assert_eq!(system.block, Some(Mode::Probe));
        assert_eq!(system.steps, ["stop audio", "start audio"]);

        system.registry.refuse.clear();
        assert!(uninstall(&mut system, &scratch.file()));
        assert_eq!(system.registry.contents(), bare_machine().contents());
        assert!(!system.library);
    }

    #[test]
    fn a_value_that_cannot_be_written_back_is_not_swept_away_instead() {
        let scratch = Scratch::new();
        let machine = vendor_machine();
        let mut system = FakeSystem::new(machine.clone(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));

        // Values can be deleted but not written: the driver's effect
        // cannot come back into the slot.
        system.failing.push("registry set");
        system.fresh();
        assert!(!uninstall(&mut system, &scratch.file()));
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
        assert!(uninstall(&mut system, &scratch.file()));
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
        assert!(!install(&mut system, &scratch.file(), &request));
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
        assert!(uninstall(&mut system, &scratch.file()));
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
        assert!(install(&mut system, &scratch.file(), &request));
        assert_eq!(system.tests, 0);
        assert_eq!(slot_value(&system, pid::MODE).as_deref(), Some(OURS));
        assert_eq!(system.block, Some(Mode::Chain));
        assert!(system.said("Not tested, as asked."));
        assert!(system.said("voice chain"));

        // Forced and tested: no falling back to a slot that would work.
        assert!(uninstall(&mut system, &scratch.file()));
        request.verify = true;
        system.fresh();
        assert!(!install(&mut system, &scratch.file(), &request));
        assert_eq!(system.tests, 1);
        assert_eq!(system.registry.contents(), bare_machine().contents());
    }

    #[test]
    fn an_object_that_is_busy_counts_as_loaded() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[]);
        system.busy = true;
        let microphone = microphone();
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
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
        assert!(uninstall(&mut system, &scratch.file()));
        assert!(system.said("There is no backup"));
        let leftovers = system
            .said
            .iter()
            .filter(|line| line.contains("leftover"))
            .count();
        assert_eq!(leftovers, 4);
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
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));
        assert_eq!(slot_value(&system, pid::STREAM), None);
        assert!(system.said("leftover"));
    }

    #[test]
    fn a_backup_that_cannot_be_read_stops_the_uninstall() {
        let scratch = Scratch::new();
        std::fs::write(scratch.file(), "version = 99\n").unwrap();
        let mut system = FakeSystem::new(bare_machine(), &[]);
        assert!(!uninstall(&mut system, &scratch.file()));
        assert!(system.steps.is_empty());
        assert!(system.said("The backup cannot be read"));

        // And installing over it is refused as well.
        let microphone = microphone();
        assert!(!install(
            &mut system,
            &scratch.file(),
            &request(&microphone)
        ));
        assert!(system.steps.is_empty());
    }

    #[test]
    fn a_backup_that_cannot_be_written_stops_the_installation() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[]);
        let microphone = microphone();
        let nowhere = scratch.0.join("missing").join("backup.toml");
        assert!(!install(&mut system, &nowhere, &request(&microphone)));
        assert!(system.steps.is_empty());
        assert!(system.said("Cannot write the backup"));
    }

    #[test]
    fn steps_that_fail_while_uninstalling_are_reported_and_passed() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        assert!(install(&mut system, &scratch.file(), &request(&microphone)));

        system.fresh();
        system.failing = vec!["stop audio", "remove library", "remove block"];
        assert!(uninstall(&mut system, &scratch.file()));
        assert!(system.said("Stopping the audio services failed: stop audio went wrong"));
        assert!(system.said("Removing the library failed"));
        assert!(system.said("Removing the shared block failed"));
        assert_eq!(system.registry.contents(), bare_machine().contents());

        // A registry that cannot even be searched is not "removed".
        system.fresh();
        system.failing = vec!["list keys"];
        assert!(!uninstall(&mut system, &scratch.file()));
        assert!(system.said("Looking for leftovers failed: cannot list keys"));
        assert!(!system.said("is removed"));
    }
}
