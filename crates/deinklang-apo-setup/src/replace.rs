//! What is installed already, compared with what is to be installed:
//! whether there is anything to do, and whether it may be done.

use std::io;

use deinklang_windows::Control;
use deinklang_windows::identity::BLOCK_FILE;

use crate::endpoint::{Endpoint, FxState};
use crate::install::{Request, System, registration, switch_is_set};
use crate::journal::Backup;
use crate::plan::Slot;
use crate::registry::same_name;

/// The version of this program, as the backup names it.
pub const PROGRAM: &str = env!("CARGO_PKG_VERSION");

/// The build of a library the way the backup and the library's file name
/// spell it.
pub fn build_name(build: u64) -> String {
    format!("{build:016x}")
}

/// Whether an installation that `program` made is of a newer version than
/// `ours`. Only the numbers count. A version that is none was not written by
/// any version up to this one.
pub fn is_newer(program: &str, ours: &str) -> bool {
    let numbers = |version: &str| {
        let release = version.split(['-', '+']).next().unwrap_or_default();
        release
            .split('.')
            .map(|number| number.parse::<u64>().ok())
            .collect::<Option<Vec<u64>>>()
    };
    numbers(program).is_none_or(|installed| Some(installed) > numbers(ours))
}

/// An installation in a few words.
pub fn described(program: Option<&str>, build: Option<&str>) -> String {
    let unknown = "unknown";
    format!(
        "version {}, build {}",
        program.unwrap_or(unknown),
        build.unwrap_or(unknown)
    )
}

/// Why the installation that is there does not do for what was asked; none
/// if everything about it that can be seen without a test is in place.
/// `block` is what its shared block holds, if it can be read.
pub fn why_replace(
    system: &dyn System,
    there: &Backup,
    request: &Request,
    endpoint: &Endpoint,
    build: u64,
    block: Option<&Control>,
) -> io::Result<Option<String>> {
    let Some(slot) = &there.slot else {
        return Ok(Some("it is not whole".to_owned()));
    };
    let library = there.library.as_deref().unwrap_or_default();
    // What was asked for, from the cheapest question on.
    let other = if request.replace {
        Some("that was asked for with --replace")
    } else if !same_name(&there.endpoint, &endpoint.id) {
        Some("it is on another microphone")
    } else if there.build != Some(build_name(build)) || there.block_file() != BLOCK_FILE {
        Some("it is another build")
    } else if request
        .slot
        .map(Slot::name)
        .is_some_and(|name| name != slot)
    {
        Some("it is in another slot than --slot names")
    } else if request.allow_unsigned && !switch_is_set(system) {
        Some("the switch for unsigned effects is not set")
    } else if !system.has_library(library) {
        Some("its library is missing")
    } else {
        match block {
            None => Some("its settings cannot be read"),
            Some(control) if request.mode.is_some_and(|mode| mode != control.mode) => {
                Some("it is in another mode than --mode names")
            }
            Some(_) => None,
        }
    };
    if let Some(reason) = other {
        return Ok(Some(reason.to_owned()));
    }
    for (key, name, value) in registration(library) {
        if system.get(&key, name)?.as_ref() != Some(&value) {
            return Ok(Some("its registration is not complete".to_owned()));
        }
    }
    if FxState::read(system, endpoint.guid())?.effects_disabled() {
        return Ok(Some(
            "audio enhancements are switched off for the microphone".to_owned(),
        ));
    }
    Ok(there
        .changed_since(system)?
        .map(|value| format!("something else has changed {value}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::Presence;
    use crate::endpoint::tests::{GUID, endpoint};
    use crate::install::tests::{
        BUILD, EVERY_STREAM, FakeSystem, ended, library_of, microphone, removed, request,
        vendor_machine,
    };
    use crate::install::{install, uninstall};
    use crate::journal::{self, Journal, tests::Scratch};
    use crate::names;
    use crate::registry::{Registry, Value};
    use crate::selftest::{StreamFault, Verdict};
    use crate::text;
    use deinklang_dsp::Settings;
    use deinklang_service::attach::{Outcome, Reach, Stage};
    use deinklang_windows::Mode;
    use deinklang_windows::identity::UNNUMBERED_BLOCK_FILE;

    const OLDER: u64 = 0x0D;

    /// Where the older installation has its shared block.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum BlockOf {
        /// In a file without a version in its name, with a layout this
        /// program knows.
        Before,
        /// In the very file this program uses.
        This,
        /// One this program cannot read.
        Another,
    }

    const BLOCKS: [BlockOf; 3] = [BlockOf::Before, BlockOf::This, BlockOf::Another];

    /// A machine with an effect that was installed by an older setup, with
    /// the switch for unsigned effects, in the second slot that is tried,
    /// and that was used since.
    struct Older {
        system: FakeSystem,
        backup: Vec<u8>,
    }

    fn settings() -> Settings {
        Settings {
            input_gain_db: 7.5,
            ..Settings::default()
        }
    }

    impl Older {
        fn new(block: BlockOf) -> Self {
            let scratch = Scratch::new();
            let working = [(Slot::Stream, EVERY_STREAM), (Slot::Mode, EVERY_STREAM)];
            let mut system = FakeSystem::new(vendor_machine(), &working);
            system.registry.flush().unwrap();
            system.endpoints.push(second_microphone());
            system
                .registry
                .create_key(&format!(
                    r"{}\{}\Properties",
                    names::CAPTURE,
                    second_microphone().guid()
                ))
                .unwrap();
            system.registry.flush().unwrap();
            system.carries = OLDER;
            let microphone = microphone();
            let asked = Request {
                allow_unsigned: true,
                ..request(&microphone)
            };
            assert_eq!(
                install(&mut system, &scratch.file(), &asked),
                Outcome::FINISHED
            );
            let used = Control {
                mode: Mode::Chain,
                settings: settings(),
            };
            let (file, holds) = match block {
                BlockOf::Before => (UNNUMBERED_BLOCK_FILE, Some(used)),
                BlockOf::This => (BLOCK_FILE, Some(used)),
                BlockOf::Another => (UNNUMBERED_BLOCK_FILE, None),
            };
            system.blocks = [(file.to_owned(), holds)].into();
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            journal.backup.program = None;
            journal.backup.block = (block == BlockOf::This).then(|| BLOCK_FILE.to_owned());
            journal.save().unwrap();
            system.carries = BUILD;
            system.changes = 0;
            system.fresh();
            Self {
                system,
                backup: std::fs::read(scratch.file()).unwrap(),
            }
        }

        /// The same machine once more.
        fn another(&self) -> (FakeSystem, Scratch) {
            let scratch = Scratch::new();
            let [file, copy, _] = journal::files(&scratch.file());
            std::fs::write(file, &self.backup).unwrap();
            std::fs::write(copy, &self.backup).unwrap();
            (self.system.clone(), scratch)
        }
    }

    fn second_microphone() -> Endpoint {
        endpoint(2, "Headset (A50)", Presence::Active)
    }

    /// What `install` is without any option.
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

    /// Everything as before Deinklang was ever there.
    fn assert_original(system: &FakeSystem, when: &str) {
        let machine = vendor_machine().with(
            &format!(
                r"{}\{}\Properties",
                names::CAPTURE,
                second_microphone().guid()
            ),
            &[],
        );
        assert_eq!(system.registry.contents(), machine.contents(), "{when}");
    }

    /// The build named is installed, whole, and nothing of another is left.
    fn assert_installed(system: &FakeSystem, backup: &std::path::Path, build: u64, when: &str) {
        let journal = Journal::load(backup).unwrap().expect(when);
        assert_eq!(journal.backup.slot.as_deref(), Some("sfx"), "{when}");
        assert_eq!(journal.backup.previous, None, "{when}");
        assert_eq!(journal.backup.build, Some(build_name(build)), "{when}");
        assert_eq!(journal.backup.changed_since(system).unwrap(), None);
        assert_eq!(system.registered(), Some(library_of(build)), "{when}");
        assert!(system.has_library(&library_of(build)), "{when}");
        assert!(system.blocks.contains_key(journal.backup.block_file()));
        assert_eq!(system.attached(&journal.backup.endpoint), [Slot::Stream]);
        assert!(switch_is_set(system), "{when}");
    }

    #[test]
    fn versions_are_compared_by_their_numbers() {
        for newer in ["0.1.1", "0.2.0", "0.10.0", "1.0.0", "1.0.0-beta", "?", ""] {
            assert!(is_newer(newer, "0.1.0"), "{newer}");
        }
        for not in ["0.1.0", "0.0.9", "0.1.0-beta", "0.1.0+local"] {
            assert!(!is_newer(not, "0.1.0"), "{not}");
        }
        assert!(!is_newer(PROGRAM, PROGRAM));
    }

    #[test]
    fn an_installation_that_does_not_say_what_it_is_is_described_as_that() {
        assert_eq!(
            described(Some("0.1.0"), Some("00ab")),
            "version 0.1.0, build 00ab"
        );
        assert_eq!(described(None, None), "version unknown, build unknown");
    }

    #[test]
    fn an_older_build_is_replaced_and_what_the_user_chose_stays() {
        for block in BLOCKS {
            let when = format!("{block:?}");
            let (mut system, scratch) = Older::new(block).another();
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::FINISHED, "{when}");
            assert_installed(&system, &scratch.file(), BUILD, &when);
            // One pause of the sound: the slot that worked is tried first.
            assert_eq!(
                system.steps,
                [
                    "stop audio",
                    "install library",
                    "prepare block",
                    "start audio",
                    "self-test",
                    "remove libraries",
                    "remove blocks"
                ],
                "{when}"
            );
            assert_eq!(system.libraries, [library_of(BUILD)].into());
            assert_eq!(system.blocks.len(), 1);
            assert!(system.said("version unknown, build 000000000000000d. In its place comes"));

            // The settings are kept where they can be read.
            let control = system.read_block(BLOCK_FILE).unwrap();
            let lost = block == BlockOf::Another;
            assert_eq!(control.mode == Mode::Chain, !lost, "{when}");
            assert_eq!(control.settings == settings(), !lost, "{when}");
            assert_eq!(system.said(text::SETTINGS_LOST), lost, "{when}");

            // What counts as the original is the driver's, and not what
            // the older installation had written.
            system.registry.lose_power();
            assert!(removed(&mut system, &scratch.file()));
            assert_original(&system, &when);
        }
    }

    #[test]
    fn what_is_asked_for_goes_before_what_was_there() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let asked = Request {
            mode: Some(Mode::Bypass),
            slot: Some(Slot::Mode),
            ..plain()
        };
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert_eq!(outcome, Outcome::FINISHED);
        assert_eq!(system.mode(), Some(Mode::Bypass));
        assert_eq!(system.read_block(BLOCK_FILE).unwrap().settings, settings());
        assert_eq!(system.attached(&microphone().id), [Slot::Mode]);
    }

    /// A machine with the build this program carries, installed over an
    /// older one.
    fn up_to_date() -> (FakeSystem, Scratch) {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::FINISHED);
        system.changes = 0;
        system.fresh();
        (system, scratch)
    }

    #[test]
    fn the_same_build_once_more_is_only_tested() {
        let (mut system, scratch) = up_to_date();
        let there = system.registry.contents();
        let microphone = microphone();
        let same = Request {
            allow_unsigned: true,
            mode: Some(Mode::Chain),
            slot: Some(Slot::Stream),
            ..request(&microphone)
        };
        for asked in [plain(), same.clone()] {
            system.fresh();
            assert_eq!(
                install(&mut system, &scratch.file(), &asked),
                Outcome::AlreadyThere
            );
            assert_eq!(system.steps, ["self-test"]);
            assert_eq!(system.stages, [Stage::Preparing, Stage::Testing]);
            assert!(
                system
                    .said
                    .last()
                    .unwrap()
                    .ends_with("Nothing was changed.")
            );
        }
        let untested = Request {
            verify: false,
            ..same
        };
        system.fresh();
        assert_eq!(
            install(&mut system, &scratch.file(), &untested),
            Outcome::AlreadyThere
        );
        assert!(system.steps.is_empty());
        assert_eq!(system.changes, 0);
        assert_eq!(system.registry.contents(), there);
        assert_installed(&system, &scratch.file(), BUILD, "once more");
    }

    #[test]
    fn an_installation_that_is_not_in_order_is_never_called_already_there() {
        type Spoil = fn(&mut FakeSystem);
        let effects = |system: &mut FakeSystem, name: &str, value: &Value| {
            let key = names::fx_key(GUID);
            system.registry.set(&key, name, value).unwrap();
        };
        let spoilt: [(&str, Spoil); 6] = [
            ("its library is missing", |system| system.libraries.clear()),
            ("its settings cannot be read", |system| {
                system.blocks.clear()
            }),
            ("its registration is not complete", |system| {
                let key = names::apo_key();
                system.registry.delete_value(&key, "Flags").unwrap();
            }),
            ("enhancements are switched off", |_| {}),
            ("something else has changed", |_| {}),
            ("does not run it", |system| system.working.clear()),
        ];
        for (reason, spoil) in spoilt {
            let (mut system, scratch) = up_to_date();
            spoil(&mut system);
            match reason {
                "enhancements are switched off" => {
                    effects(&mut system, names::DISABLE_EFFECTS, &Value::dword(1));
                }
                "something else has changed" => {
                    let modes = names::modes(names::pid::STREAM);
                    effects(&mut system, &modes, &Value::strings(&["{else}"]));
                    let name = names::fx(names::pid::STREAM);
                    effects(&mut system, &name, &Value::string("{a new driver}"));
                }
                _ => {}
            }
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert!(system.said(reason), "{reason}: {:?}", system.said);
            let runs = !system.working.is_empty();
            let wanted = if runs {
                Outcome::FINISHED
            } else {
                Outcome::NothingLoaded { consent: true }
            };
            assert_eq!(outcome, wanted, "{reason}");
            if runs {
                assert_installed(&system, &scratch.file(), BUILD, reason);
            }
        }
    }

    #[test]
    fn anything_else_that_is_asked_for_is_a_reason_to_replace() {
        let second = second_microphone();
        for (asked, reason) in [
            (
                Request {
                    replace: true,
                    ..plain()
                },
                "with --replace",
            ),
            (request(&second), "on another microphone"),
            (
                Request {
                    slot: Some(Slot::Mode),
                    ..plain()
                },
                "in another slot",
            ),
            (
                Request {
                    mode: Some(Mode::Probe),
                    ..plain()
                },
                "in another mode",
            ),
        ] {
            let (mut system, scratch) = up_to_date();
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert_eq!(outcome, Outcome::FINISHED, "{reason}");
            assert!(system.said(reason), "{reason}");
        }

        // The switch, which an installation without it is asked to set.
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Stream, EVERY_STREAM)]);
        let microphone = microphone();
        let mut asked = request(&microphone);
        assert_eq!(
            install(&mut system, &scratch.file(), &asked),
            Outcome::FINISHED
        );
        asked.allow_unsigned = true;
        assert_eq!(
            install(&mut system, &scratch.file(), &asked),
            Outcome::FINISHED
        );
        assert!(system.said("the switch for unsigned effects is not set"));
        assert_installed(&system, &scratch.file(), BUILD, "with the switch");
    }

    #[test]
    fn an_installation_that_cannot_be_watched_is_replaced_and_one_that_cannot_be_tested_is_not() {
        let (mut system, scratch) = up_to_date();
        system.failing.push("self-test");
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            // Neither can the new one, and the one before gets the benefit
            // of the doubt.
            Outcome::WentBack
        );
        assert!(system.said("because it cannot be tested"));
        assert!(system.said(text::BACK_UNTESTED));
        system.failing.clear();
        assert_installed(&system, &scratch.file(), BUILD, "back");

        let (mut system, scratch) = up_to_date();
        system.unheard_from_test = Some((1, Verdict::NoAudio));
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::MicrophoneUnavailable
        );
        assert_eq!(system.steps, ["self-test"]);
        assert!(system.said("not known whether the effect runs. Nothing was changed."));
    }

    #[test]
    fn a_newer_version_is_only_replaced_when_that_is_asked_for() {
        let older = Older::new(BlockOf::This);
        for interrupted in [false, true] {
            let (mut system, scratch) = older.another();
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            journal.backup.program = Some("99.0.0".to_owned());
            journal.save().unwrap();
            if interrupted {
                journal.supersede(None).unwrap();
                journal.backup.program = Some(PROGRAM.to_owned());
                journal.save().unwrap();
            }
            let mut asked = Request {
                replace: true,
                ..plain()
            };
            assert_eq!(
                install(&mut system, &scratch.file(), &asked),
                Outcome::NewerInstalled
            );
            assert_eq!(system.changes, 0);
            assert!(system.said("version 99.0.0"));
            assert!(system.said("--downgrade"));
            asked.downgrade = true;
            assert_eq!(
                install(&mut system, &scratch.file(), &asked),
                Outcome::FINISHED
            );
            assert_installed(&system, &scratch.file(), BUILD, "downgraded");
        }
    }

    #[test]
    fn the_effect_moves_to_another_microphone_and_the_first_gets_its_own_back() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let second = second_microphone();
        let outcome = install(&mut system, &scratch.file(), &request(&second));
        assert_eq!(outcome, Outcome::FINISHED);
        assert!(system.attached(&microphone().id).is_empty());
        let there = system.registry.values(&names::fx_key(GUID)).unwrap();
        assert_eq!(
            there,
            vendor_machine().values(&names::fx_key(GUID)).unwrap()
        );
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(journal.backup.endpoint, second.id);
        // The slot was that of the other microphone's driver.
        assert_eq!(system.stages[1], Stage::Trying { n: 1, of: 4 });
        assert!(system.said("Trying the endpoint effect"));

        assert!(removed(&mut system, &scratch.file()));
        assert_original(&system, "removed");
    }

    #[test]
    fn if_the_new_one_does_not_run_the_one_before_is_back() {
        for block in BLOCKS {
            for moving in [false, true] {
                let when = format!("{block:?}, moving: {moving}");
                let (mut system, scratch) = Older::new(block).another();
                let there = system.registry.contents();
                let blocks = system.blocks.clone();
                system.broken.push(BUILD);
                let second = second_microphone();
                let asked = Request {
                    mode: Some(Mode::Bypass),
                    microphone: moving.then(|| second.guid()),
                    ..plain()
                };
                let outcome = install(&mut system, &scratch.file(), &asked);
                assert_eq!(outcome, Outcome::WentBack, "{when}");
                assert_eq!(system.registry.contents(), there, "{when}");
                assert_eq!(system.blocks, blocks, "{when}");
                assert_eq!(system.libraries, [library_of(OLDER)].into(), "{when}");
                assert_installed(&system, &scratch.file(), OLDER, &when);
                assert!(system.audio_running);
                assert!(system.stages.contains(&Stage::PuttingBack));
                // It is still an older one, and what it reaches is known.
                let journal = Journal::load(&scratch.file()).unwrap().unwrap();
                assert_eq!(journal.backup.program, None);
                assert_eq!(journal.backup.reaches.unwrap().reach(), Reach::Every);
                let unseen = block == BlockOf::Another;
                assert_eq!(system.said(text::BACK_UNTESTED), unseen, "{when}");

                assert!(removed(&mut system, &scratch.file()));
                assert_original(&system, &when);
            }
        }
    }

    #[test]
    fn if_neither_runs_the_microphone_is_as_without_either() {
        for gone in [false, true] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            system.broken.push(BUILD);
            if gone {
                // Nothing to go back to: somebody has removed the file.
                system.libraries.clear();
            } else {
                system.broken.push(OLDER);
            }
            assert_eq!(
                install(&mut system, &scratch.file(), &plain()),
                Outcome::NothingLoaded { consent: true }
            );
            assert_eq!(system.said(text::NO_WAY_BACK), gone);
            assert_eq!(system.said("does not run any more either"), !gone);
            assert!(system.said(text::NONE_LEFT));
            assert_original(&system, "neither");
            assert!(system.audio_running);
            assert!(system.libraries.is_empty() && system.blocks.is_empty());
            assert!(!scratch.file().exists());
        }
    }

    #[test]
    fn a_microphone_that_goes_away_meanwhile_does_not_cost_the_installation() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.unheard_from_test = Some((1, Verdict::NoAudio));
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::MicrophoneUnavailable
        );
        assert_installed(&system, &scratch.file(), OLDER, "back");
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(journal.backup.reaches.unwrap().reach(), Reach::Every);
    }

    #[test]
    fn what_can_be_known_before_is_checked_before_an_installation_is_touched() {
        let refused = |spoil: fn(&mut FakeSystem), microphone: Option<&str>| {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            spoil(&mut system);
            let there = system.registry.contents();
            let asked = Request {
                microphone,
                ..plain()
            };
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert_eq!(system.changes, 0, "{outcome:?}");
            assert_eq!(system.registry.contents(), there);
            assert!(system.audio_running);
            assert_installed(&system, &scratch.file(), OLDER, "refused");
            (outcome, system.said.last().unwrap().clone())
        };
        let (outcome, said) = refused(
            |system| {
                let silent = StreamFault::Unavailable("it is silent".to_owned());
                system.microphone_fault = Some(silent);
            },
            None,
        );
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        assert!(said.contains("`uninstall` removes it"), "{said}");
        let (outcome, said) = refused(|system| drop(system.endpoints.remove(0)), None);
        assert_eq!(outcome, Outcome::NoSuchMicrophone);
        assert!(said.contains("Scarlett"), "{said}");
        let (outcome, said) = refused(|_| {}, Some("webcam"));
        assert_eq!(outcome, Outcome::NoSuchMicrophone);
        assert!(said.contains("\"webcam\""), "{said}");
        let (outcome, _) = refused(|system| system.library_missing = true, None);
        assert_eq!(outcome, Outcome::PartMissing);
    }

    #[test]
    fn without_an_installation_the_microphone_has_to_be_named() {
        let scratch = Scratch::new();
        let mut system = FakeSystem::new(vendor_machine(), &[]);
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::NoSuchMicrophone
        );
        assert!(system.said("needs --endpoint"));
        assert_eq!(system.changes, 0);
    }

    #[test]
    fn a_replacement_that_cannot_be_recorded_does_not_begin() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let in_the_way = journal::files(&scratch.file())[2].clone();
        std::fs::create_dir(&in_the_way).unwrap();
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::Failed
        );
        assert!(system.said("The backup cannot be updated"));
        assert_eq!(system.changes, 0);
        assert_installed(&system, &scratch.file(), OLDER, "refused");
    }

    #[test]
    fn if_the_sound_cannot_be_stopped_the_installation_is_left_as_it_is() {
        for (block, silent) in [(BlockOf::This, false), (BlockOf::Another, true)] {
            let (mut system, scratch) = Older::new(block).another();
            let there = system.registry.contents();
            system.failing.push("stop audio");
            if silent {
                system.failing.push("start audio");
            }
            let wanted = if silent {
                Outcome::SoundNotStarted
            } else {
                Outcome::Failed
            };
            assert_eq!(install(&mut system, &scratch.file(), &plain()), wanted);
            assert!(system.said("Nothing was changed."));
            assert_eq!(system.registry.contents(), there);
            assert_installed(&system, &scratch.file(), OLDER, "not stopped");
        }

        // One that was interrupted before stays what it is.
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.supersede(None).unwrap();
        system.failing.push("stop audio");
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::Failed
        );
        assert!(system.said(text::UNFINISHED));
        let journal = Journal::load(&scratch.file()).unwrap().unwrap();
        assert_eq!(journal.backup.slot, None);
        // Without sound no microphone can be tried.
        system.failing.push("start audio");
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::SoundNotStarted
        );
    }

    /// Whether the new build runs, and then the block of the older one: the
    /// ways a replacement can go.
    const WAYS: [(bool, BlockOf); 4] = [
        (true, BlockOf::Before),
        (true, BlockOf::This),
        (false, BlockOf::This),
        (false, BlockOf::Another),
    ];

    /// Lets something happen at every single change of a replacement.
    /// `disturb` sets it up for the change with this number, `check` looks
    /// at what came of it (none if the program was ended).
    fn at_every_change(
        disturb: impl Fn(&mut FakeSystem, &std::path::Path, usize),
        check: impl Fn(FakeSystem, &std::path::Path, Option<Outcome>, &str),
    ) {
        for (runs, block) in WAYS {
            let older = Older::new(block);
            for at in 1.. {
                let (mut system, scratch) = older.another();
                if !runs {
                    system.broken.push(BUILD);
                }
                disturb(&mut system, &scratch.file(), at);
                let mut outcome = None;
                let again = std::panic::AssertUnwindSafe(|| {
                    outcome = Some(install(&mut system, &scratch.file(), &plain()));
                });
                let _ = std::panic::catch_unwind(again);
                if system.changes < at {
                    assert!(at > 30, "{at}");
                    break;
                }
                let when = format!("runs: {runs}, {block:?}, change {at}: {outcome:?}");
                system.assert_no_dangling_effect(&when);
                (system.end_at, system.fail_at) = (None, None);
                check(system, &scratch.file(), outcome, &when);
            }
        }
    }

    /// One of the two builds is installed whole, or the backup says that
    /// something is unfinished.
    fn assert_plain_words(system: &FakeSystem, backup: &std::path::Path, when: &str) {
        let journal = Journal::load(backup).unwrap().expect(when);
        if journal.backup.slot.is_some() {
            let registered = system.registered();
            let new = registered == Some(library_of(BUILD));
            assert_installed(system, backup, if new { BUILD } else { OLDER }, when);
        }
    }

    #[test]
    fn wherever_a_replacement_is_ended_the_next_run_completes_it() {
        for power in [false, true] {
            at_every_change(
                |system, _, at| system.end_at = Some(at),
                |mut system, backup, outcome, when| {
                    assert_eq!(outcome, None);
                    if power {
                        system.registry.lose_power();
                        system.audio_running = true;
                    }
                    assert_plain_words(&system, backup, when);
                    system.assert_no_dangling_effect(when);
                    let runs = system.broken.is_empty();
                    let settings_known = system.blocks.values().any(Option::is_some);
                    system.fresh();
                    let outcome = install(&mut system, backup, &plain());
                    // It may have been complete already, but for the tidying.
                    let fine = if runs {
                        matches!(outcome, Outcome::FINISHED | Outcome::AlreadyThere)
                    } else {
                        outcome == Outcome::WentBack
                    };
                    assert!(fine, "{when}: {outcome:?}");
                    let build = if runs { BUILD } else { OLDER };
                    assert_installed(&system, backup, build, when);
                    if runs && settings_known {
                        let control = system.read_block(BLOCK_FILE).unwrap();
                        assert_eq!(control.settings, settings(), "{when}");
                        assert_eq!(control.mode, Mode::Chain, "{when}");
                    }
                    assert!(system.audio_running, "{when}");
                    assert!(removed(&mut system, backup), "{when}");
                    assert_original(&system, when);
                },
            );
        }
    }

    #[test]
    fn wherever_a_replacement_is_ended_a_removal_puts_everything_right() {
        for (power, damaged) in [(false, false), (true, false), (true, true)] {
            at_every_change(
                |system, _, at| system.end_at = Some(at),
                |mut system, backup, _, when| {
                    if power {
                        system.registry.lose_power();
                    }
                    if damaged {
                        std::fs::write(backup, "").unwrap();
                    }
                    assert_eq!(uninstall(&mut system, backup), Outcome::FINISHED, "{when}");
                    assert_original(&system, when);
                    assert!(system.audio_running, "{when}");
                    assert!(system.libraries.is_empty(), "{when}");
                    assert!(system.blocks.is_empty(), "{when}");
                    assert!(!backup.exists(), "{when}");
                },
            );
        }
    }

    /// Asserts that the outcome of a replacement in which something failed
    /// is what the machine is like.
    fn assert_told(system: &FakeSystem, backup: &std::path::Path, outcome: Outcome, when: &str) {
        assert!(
            system.audio_running || outcome == Outcome::SoundNotStarted,
            "{when}"
        );
        match outcome {
            Outcome::Done { .. } => assert_installed(system, backup, BUILD, when),
            Outcome::WentBack => assert_installed(system, backup, OLDER, when),
            Outcome::UndoIncomplete => {
                assert!(system.said(text::UNDO_INCOMPLETE), "{when}");
                assert_eq!(Journal::load(backup).unwrap().unwrap().backup.slot, None);
            }
            _ if system.said(text::NONE_LEFT) => assert_original(system, when),
            _ => {
                assert!(system.said("Nothing was changed."), "{when}");
                assert_installed(system, backup, OLDER, when);
            }
        }
    }

    #[test]
    fn whichever_change_fails_the_outcome_says_what_the_machine_is_like() {
        at_every_change(
            |system, _, at| system.fail_at = Some(at),
            |mut system, backup, outcome, when| {
                assert_told(&system, backup, outcome.unwrap(), when);
                assert!(removed(&mut system, backup), "{when}");
                assert_original(&system, when);
            },
        );
    }

    #[test]
    fn a_backup_that_cannot_be_written_any_more_does_not_contradict_the_machine() {
        at_every_change(
            |system, backup, at| {
                system.obstacle = Some((at, journal::files(backup)[2].clone()));
            },
            |mut system, backup, outcome, when| {
                assert_told(&system, backup, outcome.unwrap(), when);
                let _ = std::fs::remove_dir(&journal::files(backup)[2]);
                assert!(removed(&mut system, backup), "{when}");
                assert_original(&system, when);
            },
        );
    }

    #[test]
    fn a_fresh_installation_that_was_interrupted_is_completed_by_the_next() {
        for at in 1.. {
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(vendor_machine(), &[(Slot::Stream, EVERY_STREAM)]);
            let microphone = microphone();
            let asked = Request {
                allow_unsigned: true,
                ..request(&microphone)
            };
            let was_ended = ended(&mut system, at, |system| {
                install(system, &scratch.file(), &asked);
            });
            if !was_ended {
                break;
            }
            system.end_at = None;
            // The microphone does not have to be named again.
            let again = Request {
                microphone: None,
                ..asked
            };
            let outcome = install(&mut system, &scratch.file(), &again);
            let when = format!("ended before change {at}: {outcome:?}");
            assert!(
                matches!(outcome, Outcome::FINISHED | Outcome::AlreadyThere),
                "{when}"
            );
            assert_installed(&system, &scratch.file(), BUILD, &when);
            assert!(removed(&mut system, &scratch.file()), "{when}");
            assert_eq!(system.registry.contents(), vendor_machine().contents());
        }
    }
}
