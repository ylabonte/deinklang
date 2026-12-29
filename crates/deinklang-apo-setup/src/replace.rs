//! What is installed already, compared with what is to be installed:
//! whether there is anything to do, and whether it may be done.

use std::io;

use deinklang_windows::Control;
use deinklang_windows::identity::BLOCK_FILE;

use crate::endpoint::Endpoint;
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
/// if everything about it that can be seen without a test is in place. That
/// the microphone's effects are switched off is not among the reasons: only
/// a test can tell whether this one runs all the same.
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
    } else if !system.has_library(library)? {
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
    Ok(there
        .changed_since(system)?
        .map(|value| format!("something else has changed {value}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Command;
    use crate::endpoint::tests::{GUID, endpoint};
    use crate::endpoint::{FxState, Presence};
    use crate::install::tests::{
        BUILD, EVERY_STREAM, FakeSystem, OURS, bare_machine, ended, library_of, microphone,
        removed, request, vendor_machine,
    };
    use crate::install::{OtherSlots, install, uninstall};
    use crate::journal::{self, Journal, tests::Scratch};
    use crate::names;
    use crate::registry::{Registry, Value};
    use crate::report::{Snapshot, in_the_first_terminal, status};
    use crate::selftest::tests::no_library;
    use crate::selftest::{
        ModeResult, Reached, StreamFault, StreamMode, Verdict, not_opened, stream_fault, table,
    };
    use crate::shared_block::Installation;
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
                original: false,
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
        assert!(system.libraries.contains(&library_of(build)), "{when}");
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
                    "prepare block",
                    "install library",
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

            // The settings are kept where they can be read. Where they
            // cannot, the microphone gets no quieter all the same.
            let control = system.read_block(BLOCK_FILE).unwrap();
            let lost = block == BlockOf::Another;
            assert_eq!(control.mode, Mode::Chain, "{when}");
            assert_eq!(control.settings == settings(), !lost, "{when}");
            assert_eq!(system.said(text::SETTINGS_LOST), lost, "{when}");
            assert_eq!(system.said(text::MODE_LOST), lost, "{when}");

            // What counts as the original is the driver's, and not what
            // the older installation had written.
            system.registry.lose_power();
            assert!(removed(&mut system, &scratch.file()));
            assert_original(&system, &when);
        }
    }

    #[test]
    fn the_mode_is_kept_if_that_much_is_known_of_a_block_that_cannot_be_read() {
        for (known, asked, wanted) in [
            (Some(Mode::Bypass), None, Mode::Bypass),
            (Some(Mode::Probe), None, Mode::Probe),
            (Some(Mode::Bypass), Some(Mode::Chain), Mode::Chain),
            (None, Some(Mode::Probe), Mode::Probe),
        ] {
            let when = format!("{known:?}, asked for {asked:?}");
            let (mut system, scratch) = Older::new(BlockOf::Another).another();
            system.foreign_mode = known;
            let asked = Request {
                mode: asked,
                ..plain()
            };
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert_eq!(outcome, Outcome::FINISHED, "{when}");
            assert_eq!(system.mode(), Some(wanted), "{when}");
            assert!(system.said(text::SETTINGS_LOST), "{when}");
            assert!(!system.said(text::MODE_LOST), "{when}");
            assert!(system.said(text::after_install(wanted)), "{when}");
        }

        // Interrupted, and the block is gone since: it was noted down.
        let (mut system, scratch) = Older::new(BlockOf::Before).another();
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.supersede(Some("bypass")).unwrap();
        system.blocks.clear();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::FINISHED);
        assert_eq!(system.mode(), Some(Mode::Bypass));
    }

    #[test]
    fn a_block_left_behind_by_an_earlier_way_back_brings_no_old_settings_back() {
        let older = Older::new(BlockOf::Before);
        for at in 1.. {
            let (mut system, scratch) = older.another();
            let stale = Control {
                mode: Mode::Bypass,
                original: false,
                settings: Settings::default(),
            };
            system.blocks.insert(BLOCK_FILE.to_owned(), Some(stale));
            let was_ended = ended(&mut system, at, |system| {
                install(system, &scratch.file(), &plain());
            });
            system.end_at = None;
            install(&mut system, &scratch.file(), &plain());
            let when = format!("ended before change {at}");
            assert_installed(&system, &scratch.file(), BUILD, &when);
            let control = system.read_block(BLOCK_FILE).unwrap();
            assert_eq!(control.mode, Mode::Chain, "{when}");
            assert_eq!(control.settings, settings(), "{when}");
            if !was_ended {
                break;
            }
        }
    }

    #[test]
    fn what_a_driver_wrote_since_is_its_own_after_a_replacement_too() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let effects = names::fx_key(GUID);
        let stream = names::fx(names::pid::STREAM);
        let new = Value::string("{a new driver}");
        system.registry.set(&effects, &stream, &new).unwrap();
        system.registry.flush().unwrap();
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::FINISHED
        );
        assert_installed(&system, &scratch.file(), BUILD, "replaced");
        assert!(removed(&mut system, &scratch.file()));
        let there = system.registry.get(&effects, &stream).unwrap();
        assert_eq!(there, Some(new));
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
            // The sound does not stop.
            let steps = ["self-test", "remove libraries", "remove blocks"];
            assert_eq!(system.steps, steps);
            assert_eq!(system.stages, [Stage::Preparing, Stage::Testing]);
            let last = system.said.last().unwrap();
            assert!(last.ends_with(text::INSTALLATION_KEPT), "{last}");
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
        assert_eq!(system.steps, ["remove libraries", "remove blocks"]);
        assert_eq!(system.registry.contents(), there);
        assert_installed(&system, &scratch.file(), BUILD, "once more");
    }

    /// Nothing but the library and the block of the build that is installed.
    fn assert_tidy(system: &FakeSystem, build: u64, when: &str) {
        assert_eq!(system.libraries, [library_of(build)].into(), "{when}");
        assert_eq!(system.blocks.len(), 1, "{when}");
    }

    #[test]
    fn what_an_older_build_left_behind_goes_with_the_next_run_and_the_sound_stays() {
        for verify in [true, false] {
            // Another program has the older library open meanwhile.
            let (mut system, scratch) = Older::new(BlockOf::Before).another();
            system.failing = vec!["remove libraries", "remove blocks"];
            assert_eq!(
                install(&mut system, &scratch.file(), &plain()),
                Outcome::FINISHED
            );
            assert!(system.said("The library of another build stays for now"));
            assert!(system.said("The shared block of another build stays for now"));
            assert_eq!((system.libraries.len(), system.blocks.len()), (2, 2));

            let asked = Request { verify, ..plain() };
            let there = system.registry.contents();
            system.fresh();
            // Still open: said again, and no reason to install anew.
            assert_eq!(
                install(&mut system, &scratch.file(), &asked),
                Outcome::AlreadyThere
            );
            assert!(system.said("The library of another build stays for now"));

            system.failing.clear();
            system.fresh();
            assert_eq!(
                install(&mut system, &scratch.file(), &asked),
                Outcome::AlreadyThere
            );
            assert_tidy(&system, BUILD, "tidied");
            assert!(!system.steps.contains(&"stop audio".to_owned()));
            assert!(!system.said("stays for now"));
            assert!(!system.said("Nothing was changed"));
            assert_eq!(system.registry.contents(), there);
            assert_installed(&system, &scratch.file(), BUILD, "tidied");
        }
    }

    #[test]
    fn an_effect_that_runs_though_effects_are_switched_off_is_left_alone() {
        for obeys in [false, true] {
            // Once with a driver whose effects were off before, so that the
            // backup has the switch among what was changed.
            for machine in [bare_machine(), vendor_machine()] {
                let scratch = Scratch::new();
                let mut system = FakeSystem::new(machine, &[(Slot::Endpoint, EVERY_STREAM)]);
                let microphone = microphone();
                let asked = request(&microphone);
                assert_eq!(
                    install(&mut system, &scratch.file(), &asked),
                    Outcome::FINISHED
                );
                let off = Value::dword(1);
                let effects = names::fx_key(GUID);
                system
                    .registry
                    .set(&effects, names::DISABLE_EFFECTS, &off)
                    .unwrap();
                system.endpoint_obeys = obeys;
                system.fresh();
                let outcome = install(&mut system, &scratch.file(), &plain());
                let stopped = system.steps.contains(&"stop audio".to_owned());
                let state = FxState::read(&system, GUID).unwrap();
                assert!(system.said(text::testing(true)));
                assert_eq!(system.said(text::ENHANCEMENTS_OFF_BUT_RUNS), !obeys);
                assert_eq!(stopped, obeys);
                assert_eq!(state.effects_disabled(), !obeys);
                if obeys {
                    assert_eq!(outcome, Outcome::FINISHED);
                    assert!(system.said("because audio enhancements are switched off"));
                } else {
                    assert_eq!(outcome, Outcome::AlreadyThere);
                }
            }
        }
    }

    #[test]
    fn whatever_is_installed_anew_switches_the_effects_on_without_a_test_before() {
        let replace = Request {
            replace: true,
            ..plain()
        };
        for (asked, carries) in [(replace, BUILD), (plain(), BUILD + 1)] {
            let scratch = Scratch::new();
            let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
            let microphone = microphone();
            let first = request(&microphone);
            let _ = install(&mut system, &scratch.file(), &first);
            let off = Value::dword(1);
            let effects = names::fx_key(GUID);
            system
                .registry
                .set(&effects, names::DISABLE_EFFECTS, &off)
                .unwrap();
            system.carries = carries;
            system.fresh();
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert_eq!(outcome, Outcome::FINISHED);
            assert!(!system.said(text::testing(true)));
            assert_eq!(system.tests, 1, "only the new one");
            assert!(!FxState::read(&system, GUID).unwrap().effects_disabled());
        }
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
            (
                "because audio enhancements are switched off for the microphone",
                |_| {},
            ),
            ("something else has changed", |_| {}),
            ("does not run it", |system| system.working.clear()),
        ];
        for (reason, spoil) in spoilt {
            let (mut system, scratch) = up_to_date();
            spoil(&mut system);
            match reason {
                "because audio enhancements are switched off for the microphone" => {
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
            // One that runs in no slot is no worse than before.
            let wanted = if system.working.is_empty() {
                Outcome::WentBack
            } else {
                Outcome::FINISHED
            };
            assert_eq!(outcome, wanted, "{reason}");
            assert_installed(&system, &scratch.file(), BUILD, reason);
        }
    }

    #[test]
    fn with_effects_switched_off_nothing_is_called_in_place_without_a_test_either() {
        let scratch = Scratch::new();
        // Its driver has no effects, so nothing recorded tells of the switch.
        let mut system = FakeSystem::new(bare_machine(), &[(Slot::Endpoint, EVERY_STREAM)]);
        let microphone = microphone();
        let asked = Request {
            verify: false,
            ..request(&microphone)
        };
        let mut again = || install(&mut system, &scratch.file(), &asked);
        assert!(matches!(again(), Outcome::Done { tested: false, .. }));
        assert_eq!(again(), Outcome::AlreadyThere);
        let off = Value::dword(1);
        let effects = names::fx_key(GUID);
        system
            .registry
            .set(&effects, names::DISABLE_EFFECTS, &off)
            .unwrap();
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert!(matches!(outcome, Outcome::Done { .. }), "{outcome:?}");
        let state = FxState::read(&system, GUID).unwrap();
        assert!(!state.effects_disabled());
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
        assert!(system.said("not known whether the effect works. Nothing was changed."));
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
            // The sound of the interrupted one is started, and no more.
            assert_eq!(system.changes, usize::from(interrupted));
            assert!(system.said("version 99.0.0"));
            assert_eq!(system.said("is installed (version"), !interrupted);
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
                assert!(system.said(&text::keep_open(true)), "{when}");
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
    fn a_new_library_that_cannot_be_loaded_brings_the_one_before_back() {
        let some: &[StreamMode] = &[StreamMode::Default, StreamMode::Communications];
        // As it was seen: in the last slot only, and in the first.
        for (slot, streams) in [(Slot::PreMix, some), (Slot::Stream, EVERY_STREAM)] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            system.broken.push(BUILD);
            system.refused.push((slot, streams, no_library()));
            assert_eq!(
                install(&mut system, &scratch.file(), &plain()),
                Outcome::WentBack
            );
            assert_eq!(system.tests, 5, "every slot, and the one before");
            assert!(system.said("Its reason: %1 is not a valid Win32 application."));
            assert!(!system.said(text::UNTESTABLE));
            assert_installed(&system, &scratch.file(), OLDER, "back");
            assert_tidy(&system, OLDER, "back");
        }
    }

    #[test]
    fn an_error_that_fits_effect_and_microphone_brings_the_one_before_back_and_blames_neither() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.broken.push(BUILD);
        let denied = not_opened(0x8007_0005, "Access is denied.".to_owned());
        system.refused.push((Slot::Stream, EVERY_STREAM, denied));
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::MicrophoneUnavailable
        );
        assert!(system.said(&text::unclear(true, true, false)));
        assert!(!system.said(text::UNTESTABLE));
        assert_installed(&system, &scratch.file(), OLDER, "back");
        assert_no_verdict(&system);
    }

    /// The error of a library that cannot be loaded, and one that tells
    /// nothing.
    const SHUT: [(u32, bool); 2] = [(0x8007_00C1, true), (0x8000_4005, false)];

    #[test]
    fn an_effect_that_keeps_the_microphone_from_opening_is_repaired() {
        for (code, certain) in SHUT {
            let fault = || Some(stream_fault(code, "Windows' words".to_owned()));
            let said = text::shut_before(&microphone().name, certain, "Windows' words");
            let replace = Request {
                replace: true,
                ..plain()
            };
            let unsigned = Request {
                allow_unsigned: true,
                ..plain()
            };
            for (asked, reason) in [
                (plain(), "an ordinary recording does not open with it"),
                (unsigned, "an ordinary recording does not open with it"),
                (replace, "with --replace"),
            ] {
                let (mut system, scratch) = up_to_date();
                system.microphone_fault = fault();
                let outcome = install(&mut system, &scratch.file(), &asked);
                assert_eq!(outcome, Outcome::FINISHED, "{reason}");
                assert!(system.said(&said), "{:?}", system.said);
                assert!(system.said(reason), "{reason}");
                assert_eq!(system.tests, 1, "only the new one");
                assert_installed(&system, &scratch.file(), BUILD, reason);
            }
            // The same for a new build.
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            system.microphone_fault = fault();
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::FINISHED);
            assert!(system.said("because it is another build"));
            assert_installed(&system, &scratch.file(), BUILD, "updated");

            // On another microphone Deinklang's effect is not to blame.
            let (mut system, scratch) = up_to_date();
            system.microphone_fault = fault();
            let second = second_microphone();
            let outcome = install(&mut system, &scratch.file(), &request(&second));
            assert_eq!(outcome, Outcome::MicrophoneUnavailable);
            assert_eq!(system.changes, 0);
        }
    }

    #[test]
    fn an_effect_that_kept_the_microphone_from_opening_does_not_come_back() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.broken = vec![OLDER, BUILD];
        for slot in Slot::ALL {
            system.refused.push((slot, EVERY_STREAM, no_library()));
        }
        let words = "no library".to_owned();
        system.microphone_fault = Some(stream_fault(0x8007_00C1, words));
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::NothingLoaded { consent: true }
        );
        assert!(system.said(text::NONE_LEFT));
        assert_original(&system, "neither");
    }

    #[test]
    fn if_the_error_tells_nothing_the_one_before_is_back_and_its_removal_is_named() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let (code, _) = SHUT[1];
        system.microphone_fault = Some(stream_fault(code, "unspecified".to_owned()));
        let unspecified = not_opened(code, "unspecified".to_owned());
        system.unheard_from_test = Some((1, unspecified));
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::MicrophoneUnavailable
        );
        assert!(system.said(&text::unclear(true, false, false)));
        assert!(!system.said("opened before the installation"));
        assert!(system.said(text::BACK_UNCLEAR));
        assert!(!system.said(text::BACK_UNTESTED));
        assert_installed(&system, &scratch.file(), OLDER, "back");
    }

    #[test]
    fn an_error_that_tells_nothing_never_costs_the_one_before() {
        let (code, _) = SHUT[1];
        let unspecified = || not_opened(code, "unspecified".to_owned());
        // The new one runs in no slot, but the microphone opens with it.
        // With the older one it does not, now and perhaps at the beginning.
        for shut_at_first in [false, true] {
            for (n, (mut system, scratch)) in [up_to_date(), Older::new(BlockOf::This).another()]
                .into_iter()
                .enumerate()
            {
                let when = format!("{n}, shut at first: {shut_at_first}");
                let there = Journal::load(&scratch.file())
                    .unwrap()
                    .unwrap()
                    .backup
                    .build;
                let fault = stream_fault(code, "unspecified".to_owned());
                system.microphone_fault = shut_at_first.then_some(fault);
                system.unheard_from_test = Some((5, unspecified()));
                system.broken.push(BUILD);
                let asked = Request {
                    replace: true,
                    ..plain()
                };
                let outcome = install(&mut system, &scratch.file(), &asked);
                assert_eq!(outcome, Outcome::WentBack, "{when}");
                assert!(system.said(text::BACK_UNCLEAR), "{when}");
                assert!(!system.said(text::NONE_LEFT), "{when}");
                let journal = Journal::load(&scratch.file()).unwrap().unwrap();
                assert_eq!(journal.backup.build, there, "{when}");
                assert_eq!(system.attached(&microphone().id), [Slot::Stream], "{when}");
            }
        }
    }

    #[test]
    fn what_was_seen_with_a_build_that_was_interrupted_is_not_held_against_the_one_before() {
        let (code, _) = SHUT[1];
        for block in [BlockOf::This, BlockOf::Another] {
            let older = Older::new(block);
            let mut attached = 0;
            for at in 1.. {
                let (mut system, scratch) = older.another();
                let was_ended = ended(&mut system, at, |system| {
                    install(system, &scratch.file(), &plain());
                });
                if !was_ended {
                    break;
                }
                system.end_at = None;
                let new = system.registered() == Some(library_of(BUILD));
                let journal = Journal::load(&scratch.file()).unwrap().unwrap();
                if !new
                    || system.attached(&microphone().id).is_empty()
                    || journal.backup.previous.is_none()
                {
                    continue;
                }
                attached += 1;
                // The new build is on the microphone and keeps it shut. In
                // the end the older one gives an error that tells nothing.
                system.fresh();
                let fault = stream_fault(code, "unspecified".to_owned());
                system.microphone_fault = Some(fault);
                let unspecified = not_opened(code, "unspecified".to_owned());
                system.unheard_from_test = Some((5, unspecified));
                system.broken.push(BUILD);
                let outcome = install(&mut system, &scratch.file(), &plain());
                let when = format!("{block:?}, change {at}");
                assert_eq!(outcome, Outcome::WentBack, "{when}");
                assert!(system.said(text::BACK_UNCLEAR), "{when}");
                assert!(!system.said(text::NONE_LEFT), "{when}");
                assert_installed(&system, &scratch.file(), OLDER, &when);
            }
            assert!(attached > 0, "{block:?}");
        }
    }

    #[test]
    fn an_effect_that_cannot_be_watched_comes_back_unless_windows_refuses_it() {
        let fault = |code| stream_fault(code, "Windows' words".to_owned());
        let does_not_open = text::does_not_open("Windows' words");
        let not_recorded = text::not_recorded("Windows' words");
        for (fault, reason, back) in [
            (None, None, text::BACK_UNTESTED),
            (
                Some(fault(0x8007_00C1)),
                Some(&does_not_open),
                text::BACK_SHUT,
            ),
            (
                Some(fault(0x8000_4005)),
                Some(&does_not_open),
                text::BACK_UNCLEAR,
            ),
            (
                Some(fault(0x8007_0005)),
                Some(&does_not_open),
                text::BACK_UNCLEAR,
            ),
            (
                Some(fault(0x8889_0004)),
                Some(&not_recorded),
                text::BACK_UNTESTED,
            ),
        ] {
            let (mut system, scratch) = Older::new(BlockOf::Another).another();
            system.broken.push(BUILD);
            // It opened at the beginning.
            system.recordings_that_open = 1;
            system.microphone_fault = fault.clone();
            let outcome = install(&mut system, &scratch.file(), &plain());
            for text in [text::BACK_UNTESTED, text::BACK_SHUT, text::BACK_UNCLEAR] {
                assert_eq!(system.said(text), text == back, "{fault:?}: {text}");
            }
            assert!(reason.is_none_or(|reason| system.said(reason)), "{fault:?}");
            // The same as for one that can be watched.
            if back == text::BACK_SHUT {
                assert_eq!(outcome, Outcome::NothingLoaded { consent: true });
                assert!(system.said(text::NONE_LEFT));
                assert_original(&system, "shut");
            } else {
                assert_eq!(outcome, Outcome::WentBack, "{fault:?}");
                assert_installed(&system, &scratch.file(), OLDER, "back");
            }
        }
    }

    #[test]
    fn a_microphone_that_is_still_coming_back_is_waited_for() {
        // Right after the way back started the audio services.
        for stays_away in [false, true] {
            let (mut system, scratch) = Older::new(BlockOf::Another).another();
            system.broken.push(BUILD);
            system.away_after = stays_away.then_some(1);
            let outcome = install(&mut system, &scratch.file(), &plain());
            let away = text::not_recorded("the microphone is not active");
            assert_eq!(system.said(&away), stays_away);
            assert!(system.said(text::BACK_UNTESTED));
            assert!(!system.said(text::BACK_UNCLEAR));
            // The new one could not be tested without it either.
            let ended = if stays_away {
                Outcome::MicrophoneUnavailable
            } else {
                Outcome::WentBack
            };
            assert_eq!(outcome, ended);
            assert_installed(&system, &scratch.file(), OLDER, "back");
        }

        // And after an interruption, before one is chosen.
        for named in [None, Some("Scarlett"), Some("1")] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            journal.supersede(None).unwrap();
            system.audio_running = false;
            let asked = Request {
                microphone: named,
                ..plain()
            };
            let outcome = install(&mut system, &scratch.file(), &asked);
            assert_eq!(outcome, Outcome::FINISHED, "{:?}", system.said);
            assert!(!system.said("does not open"), "{:?}", system.said);
        }
    }

    #[test]
    fn that_others_run_does_not_hide_that_ordinary_recordings_do_not_open() {
        // Voice chats are refused in every slot, which alone would not keep
        // the older one from coming back.
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.broken.push(BUILD);
        for slot in Slot::ALL {
            let chats = &[StreamMode::Communications];
            system.shut.push((slot, chats, no_library()));
        }
        let unspecified = not_opened(SHUT[1].0, "unspecified".to_owned());
        let ordinary = &[StreamMode::Default];
        system.shut.push((Slot::Stream, ordinary, unspecified));
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        assert!(system.said(text::BACK_UNCLEAR));
        assert_installed(&system, &scratch.file(), OLDER, "back");
    }

    const CHATS: &[StreamMode] = &[StreamMode::Communications];

    /// These builds run for everything, but in these slots recordings of
    /// these kinds do not open with them.
    fn refuse_with(
        system: &mut FakeSystem,
        builds: &[u64],
        slots: &[Slot],
        streams: &'static [StreamMode],
    ) {
        system.broken = builds.to_vec();
        for slot in slots {
            system.refused.push((*slot, EVERY_STREAM, Verdict::Ran));
            system.refused.push((*slot, streams, no_library()));
        }
    }

    fn kept_reached(backup: &std::path::Path) -> Reached {
        let journal = Journal::load(backup).unwrap().unwrap();
        journal.backup.reaches.unwrap().communications
    }

    /// A machine whose first microphone has the older build in the stream
    /// slot, and whose driver has a broken effect in the mode slot, with
    /// which voice chats do not open.
    fn with_a_broken_driver() -> (FakeSystem, Scratch) {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.broken_driver = Some((Slot::Mode, CHATS, no_library()));
        (system, scratch)
    }

    #[test]
    fn a_new_build_is_measured_by_what_opened_with_the_older_one() {
        for (builds, outcome, tests, reached) in [
            // As bad as before: it stays, without a look at other slots.
            (
                &[OLDER, BUILD] as &[u64],
                Outcome::Done {
                    reach: Reach::NotEvery,
                    tested: true,
                },
                1,
                Reached::StillShut,
            ),
            // Better.
            (&[OLDER], Outcome::FINISHED, 1, Reached::Ran),
            // Worse, in every slot.
            (&[BUILD], Outcome::WentBack, 5, Reached::Ran),
            (&[], Outcome::FINISHED, 1, Reached::Ran),
        ] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            refuse_with(&mut system, builds, &Slot::ALL, CHATS);
            let when = format!("{builds:?}");
            let came_to = install(&mut system, &scratch.file(), &plain());
            assert_eq!(came_to, outcome, "{when}");
            assert_eq!(system.tests, tests, "{when}");
            assert_eq!(system.others_tried, EVERY_STREAM[1..], "{when}");
            let build = if outcome == Outcome::WentBack {
                OLDER
            } else {
                BUILD
            };
            assert_installed(&system, &scratch.file(), build, &when);
            let before = text::shut_from_the_start(CHATS, true);
            assert_eq!(system.said(&before), builds.contains(&OLDER), "{when}");
            assert_eq!(kept_reached(&scratch.file()), reached, "{when}");
            let kept = text::kept_though_shut(CHATS, OtherSlots::Untried);
            assert_eq!(system.said(&kept), reached == Reached::StillShut, "{when}");
        }
    }

    fn command() -> Command {
        Command::Install {
            endpoint: None,
            allow_unsigned: false,
            mode: None,
            slot: None,
            verify: true,
            replace: false,
            downgrade: false,
            library: None,
        }
    }

    #[test]
    fn the_first_terminal_hears_that_an_effect_stayed_although_a_kind_is_shut() {
        let command = command();
        let said = text::was_shut_before(CHATS);
        for shut in [true, false] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            if shut {
                system.shut.push((Slot::Stream, CHATS, no_library()));
            }
            // Installed, and found in place.
            for _ in 0..2 {
                let before = Journal::load(&scratch.file());
                let outcome = install(&mut system, &scratch.file(), &plain());
                let terminal = read_later(&system, &scratch.file(), &command, outcome, &before).0;
                assert_eq!(terminal.contains(&said), shut, "{terminal}");
            }
            // It is about an installation that stayed.
            let now = Journal::load(&scratch.file());
            for (command, outcome) in [
                (&command, Outcome::WentBack),
                (&command, Outcome::MicrophoneUnavailable),
                (&Command::StartAudio, Outcome::FINISHED),
            ] {
                let terminal = in_the_first_terminal(command, outcome, &now, &now);
                assert!(!terminal.contains(&said), "{terminal:?}");
            }
        }
    }

    #[test]
    fn the_first_terminal_hears_which_kinds_go_past_the_effect_and_why_nothing_is_known() {
        let raw = &EVERY_STREAM[2..];
        let past = text::goes_past(raw);
        let busy = text::was_busy(&EVERY_STREAM[..1]);
        for (misses, is_busy) in [(false, false), (true, false), (true, true)] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            if misses {
                system.shut.push((Slot::Stream, raw, Verdict::DidNotRun));
            }
            system.busy = is_busy;
            for outcome in [None, Some(Outcome::AlreadyThere)] {
                let before = Journal::load(&scratch.file());
                let came_to = install(&mut system, &scratch.file(), &plain());
                let terminal = read_later(&system, &scratch.file(), &command(), came_to, &before).0;
                // What is there already is nothing new.
                let new = outcome.is_none_or(|outcome| outcome != came_to);
                assert_eq!(terminal.contains(&past), misses && new, "{terminal}");
                assert_eq!(terminal.contains(&busy), is_busy && new, "{terminal}");
                assert!(!terminal.contains("told nothing certain"), "{terminal}");
            }
        }
    }

    #[test]
    fn the_one_before_comes_back_with_a_word_on_enhancements_only_if_they_were_off() {
        for off in [false, true] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            refuse_with(&mut system, &[BUILD], &Slot::ALL, CHATS);
            let (key, value) = (names::fx_key(GUID), Value::dword(off.into()));
            let name = names::DISABLE_EFFECTS;
            system.registry.set(&key, name, &value).unwrap();
            system.registry.flush().unwrap();
            let before = Journal::load(&scratch.file());
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::WentBack);
            assert_eq!(system.said(text::BACK_WITH_ENHANCEMENTS), off);
            let terminal = read_later(&system, &scratch.file(), &command(), outcome, &before).0;
            assert!(!terminal.contains("enhancements"), "{terminal}");
        }
    }

    #[test]
    fn enhancements_that_an_interrupted_update_switched_on_are_spoken_of_after_the_way_back() {
        let mut switched_on = 0;
        // The second run may fail before it has read what was there.
        for (at, fails) in (1..).flat_map(|at| [(at, false), (at, true)]) {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            refuse_with(&mut system, &[BUILD], &Slot::ALL, CHATS);
            let (key, name) = (names::fx_key(GUID), names::DISABLE_EFFECTS);
            let off = Value::dword(1);
            system.registry.set(&key, name, &off).unwrap();
            system.registry.flush().unwrap();
            let update = |system: &mut FakeSystem| install(system, &scratch.file(), &plain());
            if !ended(&mut system, at, |system| {
                update(system);
            }) {
                break;
            }
            system.end_at = None;
            let there = Journal::load(&scratch.file()).unwrap().unwrap();
            let on = there.backup.slot.is_none()
                && system.registry.get(&key, name).unwrap() != Some(off);
            system.fresh();
            system.failing.extend(fails.then_some("list keys"));
            if update(&mut system) == Outcome::WentBack && on {
                switched_on += 1;
                assert!(system.said(text::BACK_WITH_ENHANCEMENTS), "{at}");
            }
        }
        assert!(switched_on > 0);
    }

    #[test]
    fn what_is_suggested_for_a_kind_that_stays_shut_finds_the_slot_in_which_it_opens() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.shut.push((Slot::Stream, CHATS, no_library()));
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert!(matches!(outcome, Outcome::Done { .. }));
        assert_eq!(system.attached(&microphone().id), [Slot::Stream]);
        assert!(system.said("`install --replace` without --slot tries the slots"));
        system.fresh();
        let suggested = Request {
            replace: true,
            ..plain()
        };
        let outcome = install(&mut system, &scratch.file(), &suggested);
        assert_eq!(outcome, Outcome::FINISHED);
        assert_eq!(system.attached(&microphone().id), [Slot::Mode]);
    }

    #[test]
    fn a_fault_that_is_new_is_repaired_only_once_if_no_slot_is_without_it() {
        let (mut system, scratch) = up_to_date();
        for slot in Slot::ALL {
            system.shut.push((slot, CHATS, no_library()));
        }
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
        assert!(system.said("because with it some recordings do not open"));
        assert!(system.others_tried.is_empty(), "the test has shown it");
        // Before, all four slots, and the first that will do.
        assert_eq!(system.tests, 6);
        assert_installed(&system, &scratch.file(), BUILD, "repaired");
        assert!(system.said(&text::kept_though_shut(CHATS, OtherSlots::AllTried)));
        system.fresh();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::AlreadyThere);
        assert!(!system.steps.contains(&"stop audio".to_owned()));

        // But another kind that is refused since is something to repair.
        for slot in Slot::ALL {
            system.shut.push((slot, &EVERY_STREAM[2..3], no_library()));
        }
        system.fresh();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
        let both = &EVERY_STREAM[1..3];
        assert!(system.said(&text::kept_though_shut(both, OtherSlots::AllTried)));
    }

    #[test]
    fn an_effect_that_shut_everything_is_repaired_where_everything_opens() {
        let (mut system, scratch) = up_to_date();
        system.broken_driver = Some((Slot::Mode, CHATS, no_library()));
        system.microphone_fault = Some(stream_fault(SHUT[0].0, "words".to_owned()));
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::FINISHED);
        assert_eq!(system.attached(&microphone().id), [Slot::Mode]);
        // An ordinary recording is never excused, whatever was before.
        let (mut system, scratch) = up_to_date();
        for slot in Slot::ALL {
            system.shut.push((slot, &EVERY_STREAM[..1], no_library()));
        }
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::NothingLoaded { consent: true });
        assert!(system.said(text::ONLY_LOCKS_OUT));
        assert_original(&system, "neither");
    }

    /// As if voice chats had not opened when the older build was installed,
    /// and not before it either.
    fn note_shut(backup: &std::path::Path) {
        let mut journal = Journal::load(backup).unwrap().unwrap();
        let there = &mut journal.backup;
        let reaches = match &mut there.previous {
            Some(previous) => &mut previous.reaches,
            None => &mut there.reaches,
        };
        reaches.as_mut().unwrap().communications = Reached::StillShut;
        journal.save().unwrap();
    }

    #[test]
    fn what_a_broken_installation_shuts_is_not_taken_for_how_it_was_before() {
        for noted in [false, true] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            refuse_with(&mut system, &[OLDER], &Slot::ALL, &EVERY_STREAM[..1]);
            for slot in Slot::ALL {
                system.shut.push((slot, CHATS, no_library()));
            }
            if noted {
                note_shut(&scratch.file());
            }
            let outcome = install(&mut system, &scratch.file(), &plain());
            // The noted kind, in case that the note is out of date.
            assert_eq!(system.others_tried, if noted { CHATS } else { &[] });
            assert_eq!(system.said(&text::known_to_be_shut(CHATS)), noted);
            assert_eq!(system.said(text::NOT_MEASURED), !noted);
            if noted {
                assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
                assert_eq!(kept_reached(&scratch.file()), Reached::StillShut);
            } else {
                assert_eq!(outcome, Outcome::NothingLoaded { consent: true });
                assert_original(&system, "nothing keeps voice chats out now");
            }
        }
    }

    #[test]
    fn a_kind_that_opens_again_is_struck_from_the_note() {
        let (mut system, scratch) = with_a_broken_driver();
        install(&mut system, &scratch.file(), &plain());
        assert_eq!(kept_reached(&scratch.file()), Reached::StillShut);
        // As with a newer driver.
        system.broken_driver = None;
        let before = Journal::load(&scratch.file());
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::AlreadyThere);
        assert_eq!(kept_reached(&scratch.file()), Reached::Ran);
        let terminal = read_later(&system, &scratch.file(), &command(), outcome, &before).0;
        assert!(!terminal.contains("Recordings of the kind"), "{terminal}");
        assert_installed(&system, &scratch.file(), BUILD, "as it was");
        // So it is something to repair if it does not open any more.
        system.shut.push((Slot::Stream, CHATS, no_library()));
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::FINISHED);
        assert_eq!(system.attached(&microphone().id), [Slot::Mode]);
    }

    #[test]
    fn a_kind_that_opened_before_and_fails_for_no_telling_reason_is_named() {
        let fails = |code| not_opened(code, "words".to_owned());
        // The microphone's fault, by the error, although it can be heard.
        let gone = fails(0x8889_000F);
        let not_offered = Verdict::NotOffered;
        for verdict in [fails(0x8000_4005), gone, Verdict::NoAudio, not_offered] {
            for (builds, replace, only, slot) in [
                (&[BUILD] as &[u64], false, None, Slot::Stream),
                (&[OLDER, BUILD], false, None, Slot::Stream),
                // Nor is this slot, which works, left with --replace.
                (&[BUILD], true, None, Slot::Stream),
                (&[BUILD], true, Some(Slot::Stream), Slot::Stream),
            ] {
                // That is certain, and a search goes on after it.
                if verdict == Verdict::NotOffered && replace && only.is_none() {
                    continue;
                }
                let (mut system, scratch) = Older::new(BlockOf::This).another();
                system.broken = builds.to_vec();
                system.refused = vec![
                    (Slot::Stream, EVERY_STREAM, Verdict::Ran),
                    (Slot::Stream, CHATS, verdict.clone()),
                    (Slot::Mode, EVERY_STREAM, Verdict::Ran),
                ];
                let asked = Request {
                    replace,
                    slot: only,
                    ..plain()
                };
                let before = Journal::load(&scratch.file());
                let outcome = install(&mut system, &scratch.file(), &asked);
                assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
                assert_eq!(system.attached(&microphone().id), [slot], "{verdict:?}");
                let terminal = read_later(&system, &scratch.file(), &command(), outcome, &before).0;
                assert!(!system.said(text::LOOKING_ON));
                let worse = builds == [BUILD];
                let maybe = if verdict == Verdict::NotOffered {
                    text::not_offered_now(CHATS)
                } else {
                    text::maybe_locked_out(CHATS)
                };
                assert_eq!(system.said(&maybe), worse, "{verdict:?}");
                let by_hand = system.said(text::ANOTHER_SLOT_BY_HAND);
                // For what is lost for certain a search helps.
                let lost = verdict == Verdict::NotOffered;
                assert_eq!(by_hand, worse && !lost, "{verdict:?}");
                let search = system.said(text::other_slots(OtherSlots::Untried));
                assert_eq!(search, worse && lost, "{verdict:?}");
                let reached = match &verdict {
                    Verdict::Unclear(_) if !worse => Reached::StillShut,
                    Verdict::NotOffered if !worse => Reached::NotOffered,
                    _ => Reached::Unknown,
                };
                assert_eq!(kept_reached(&scratch.file()), reached);
                // The first terminal does not leave it at "Done." either.
                let told = terminal.contains(&text::not_told(CHATS));
                assert_eq!(told, reached == Reached::Unknown, "{terminal}");
                // Nothing to repair, and no sentence about no kind at all.
                let outcome = install(&mut system, &scratch.file(), &plain());
                assert_eq!(outcome, Outcome::AlreadyThere);
                assert!(!system.said("of the kind  "), "{:?}", system.said);
                // Nothing new of it, nor where nothing was tested.
                let untested = Request {
                    verify: false,
                    replace: true,
                    ..plain()
                };
                for asked in [plain(), untested] {
                    let outcome = install(&mut system, &scratch.file(), &asked);
                    let terminal =
                        read_later(&system, &scratch.file(), &command(), outcome, &before).0;
                    assert!(!terminal.contains("told nothing certain"), "{terminal}");
                }
            }
        }
    }

    /// What is said where such a kind is lost, also if the driver keeps another
    /// one shut wherever the effect is.
    #[test]
    fn another_slot_can_be_tried_by_hand_and_its_test_names_what_opens_there() {
        let fails = |code| not_opened(code, "words".to_owned());
        let (unclear, gone) = (fails(0x8000_4005), fails(0x8889_000F));
        for verdict in [unclear, gone, Verdict::NoAudio] {
            for replace in [false, true] {
                let (mut system, scratch) = Older::new(BlockOf::This).another();
                system.broken = vec![BUILD];
                system.refused = vec![
                    (Slot::Stream, EVERY_STREAM, Verdict::Ran),
                    (Slot::Stream, CHATS, verdict.clone()),
                    (Slot::Mode, EVERY_STREAM, Verdict::Ran),
                ];
                let raw = &EVERY_STREAM[2..3];
                system.shut = Slot::ALL.map(|slot| (slot, raw, no_library())).to_vec();
                let mut comes_to = |replace, slot| {
                    system.fresh();
                    let asked = Request {
                        replace,
                        slot,
                        ..plain()
                    };
                    let outcome = install(&mut system, &scratch.file(), &asked);
                    assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
                    let advised = system.said(text::ANOTHER_SLOT_BY_HAND);
                    (system.attached(&microphone().id), advised)
                };
                let when = format!("{verdict:?}, {replace}");
                let stays = (vec![Slot::Stream], true);
                assert_eq!(comes_to(replace, None), stays, "{when}");
                assert_eq!(comes_to(true, None).0, stays.0, "{when}");
                let by_hand = comes_to(true, Some(Slot::Mode));
                assert_eq!(by_hand, (vec![Slot::Mode], false), "{when}");
                let control = system.read_block(BLOCK_FILE).unwrap();
                assert_eq!(control.mode, Mode::Chain);
                assert_eq!(control.settings, settings());
                let opens = ModeResult {
                    mode: CHATS[0],
                    verdict: Verdict::Ran,
                };
                assert!(system.said(&table(&[opens])[0]), "{when}");
            }
        }
    }

    #[test]
    fn of_a_slot_that_is_not_kept_it_is_not_said_that_nothing_speaks_against_it() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let unclear = not_opened(0x8000_4005, "Unspecified error".to_owned());
        // Both open with the older one.
        system.broken = vec![BUILD];
        system.refused = vec![
            (Slot::Stream, EVERY_STREAM, Verdict::Ran),
            (Slot::Stream, CHATS, unclear),
            (Slot::Stream, &EVERY_STREAM[2..3], no_library()),
            (Slot::Mode, EVERY_STREAM, Verdict::Ran),
        ];
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::FINISHED);
        assert!(system.said("The effect runs in this slot, but a recording of the kind"));
        assert!(!system.said("does not speak against the slot"));
        assert_eq!(system.attached(&microphone().id), [Slot::Mode]);
    }

    #[test]
    fn a_repair_looks_for_a_slot_in_which_a_noted_kind_opens() {
        for searched in [true, false] {
            let (mut system, scratch) = with_a_broken_driver();
            note_shut(&scratch.file());
            // The older one is broken itself.
            let ordinary = &EVERY_STREAM[..1];
            system.broken = vec![OLDER];
            system.refused = vec![(Slot::Stream, ordinary, no_library())];
            if !searched {
                let unclear = not_opened(0x8000_4005, "Unspecified error".to_owned());
                system.shut.push((Slot::Endpoint, ordinary, unclear));
            }
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
            assert!(system.said(text::LOOKING_ON));
            let slot = if searched { Slot::Mode } else { Slot::Stream };
            assert_eq!(system.attached(&microphone().id), [slot]);
            assert_eq!(system.registered(), Some(library_of(BUILD)));
        }
    }

    #[test]
    fn a_noted_kind_is_not_tried_twice() {
        let (mut system, scratch) = with_a_broken_driver();
        note_shut(&scratch.file());
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
        assert_eq!(system.others_tried, EVERY_STREAM[1..]);
    }

    #[test]
    fn a_note_that_is_out_of_date_excuses_nothing_that_can_be_seen_to_open() {
        for off in [false, true] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            note_shut(&scratch.file());
            // Voice chats open with the older one now, unlike the ordinary.
            refuse_with(&mut system, &[BUILD], &Slot::ALL, CHATS);
            system.microphone_fault = Some(stream_fault(SHUT[0].0, "words".to_owned()));
            let (key, value) = (names::fx_key(GUID), Value::dword(off as u32));
            let name = names::DISABLE_EFFECTS;
            system.registry.set(&key, name, &value).unwrap();
            system.registry.flush().unwrap();
            let outcome = install(&mut system, &scratch.file(), &plain());
            // Nor while audio enhancements are off.
            assert_eq!(system.others_tried, CHATS, "{off}");
            assert!(!system.said("did not open when the installation"), "{off}");
            assert_eq!(outcome, Outcome::WentBack, "{off}");
            assert_installed(&system, &scratch.file(), OLDER, "back");
        }
    }

    #[test]
    fn without_the_test_nothing_is_said_of_what_is_held_against_the_effect() {
        let (mut system, scratch) = with_a_broken_driver();
        note_shut(&scratch.file());
        let asked = Request {
            verify: false,
            ..plain()
        };
        let outcome = install(&mut system, &scratch.file(), &asked);
        assert!(matches!(outcome, Outcome::Done { tested: false, .. }));
        assert!(system.others_tried.is_empty());
        assert!(!system.said("held against the new effect"));
    }

    #[test]
    fn what_the_older_one_had_noted_comes_back_with_it() {
        for (mut system, scratch) in interrupted_with_the_new_one_attached() {
            note_shut(&scratch.file());
            system.broken_driver = Some((Slot::Mode, CHATS, no_library()));
            system.broken.push(BUILD);
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::WentBack);
            assert_installed(&system, &scratch.file(), OLDER, "back");
            assert_eq!(kept_reached(&scratch.file()), Reached::StillShut);
            // It ran nowhere, which another run would not change.
            assert!(!system.said(text::NOT_MEASURED));
        }
        // From another microphone, too.
        let (mut system, scratch) = with_a_broken_driver();
        note_shut(&scratch.file());
        let second = second_microphone();
        let effects = names::fx_key(second.guid());
        system.registry.create_key(&effects).unwrap();
        system.broken.push(BUILD);
        let outcome = install(&mut system, &scratch.file(), &request(&second));
        assert_eq!(outcome, Outcome::WentBack);
        assert!(!system.said(&text::known_to_be_shut(CHATS)));
        assert_eq!(kept_reached(&scratch.file()), Reached::StillShut);
    }

    #[test]
    fn what_was_measured_on_one_microphone_is_not_said_of_another() {
        // Nor of the time before the older one: that voice chats did not open
        // right before the new one came says nothing about that.
        let (mut system, scratch) = with_a_broken_driver();
        system.broken.push(BUILD);
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::WentBack);
        assert_eq!(kept_reached(&scratch.file()), Reached::DidNotRun);
        // So its own setup looks for a better slot.
        system.carries = OLDER;
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert!(system.said("because with it some recordings do not open"));
        assert_eq!(outcome, Outcome::FINISHED);

        for runs in [true, false] {
            let (mut system, scratch) = with_a_broken_driver();
            let second = second_microphone();
            let effects = names::fx_key(second.guid());
            system.registry.create_key(&effects).unwrap();
            let name = names::fx(names::pid::MODE);
            let theirs = Value::string("{vendor mfx}");
            system.registry.set(&effects, &name, &theirs).unwrap();
            if !runs {
                system.broken.push(BUILD);
            }
            let outcome = install(&mut system, &scratch.file(), &request(&second));
            assert!(system.said(&text::shut_from_the_start(CHATS, false)));
            if runs {
                assert!(matches!(outcome, Outcome::Done { tested: true, .. }));
                assert_eq!(system.attached(&second.id), [Slot::Stream]);
                assert_eq!(kept_reached(&scratch.file()), Reached::StillShut);
            } else {
                assert_eq!(outcome, Outcome::WentBack);
                assert_installed(&system, &scratch.file(), OLDER, "back");
                assert_eq!(kept_reached(&scratch.file()), Reached::DidNotRun);
            }
        }
    }

    #[test]
    fn what_an_unfinished_new_build_shuts_is_not_taken_for_how_it_was_before() {
        for (mut system, scratch) in interrupted_with_the_new_one_attached() {
            refuse_with(&mut system, &[BUILD], &Slot::ALL, CHATS);
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::WentBack);
            assert!(system.others_tried.is_empty());
            assert!(system.said("Whether it opened before is not known"));
            assert!(system.said(text::NOT_MEASURED));
            assert_installed(&system, &scratch.file(), OLDER, "back");
            assert_eq!(kept_reached(&scratch.file()), Reached::Ran);
        }
    }

    #[test]
    fn a_replacement_that_locks_recordings_out_brings_the_one_before_back() {
        // Voice chats are refused with the new one only; ordinary recordings
        // with the older one too, once it is back.
        for (streams, stays) in [
            (&[StreamMode::Communications] as &[StreamMode], true),
            (&[StreamMode::Default], false),
        ] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            system.recordings_that_open = 1;
            refuse_with(&mut system, &[BUILD], &Slot::ALL, streams);
            if !stays {
                system.shut.push((Slot::Stream, streams, no_library()));
            }
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert!(system.said(text::ONLY_LOCKS_OUT));
            assert_eq!(system.tests, 5, "every slot, and the one before");
            if stays {
                assert_eq!(outcome, Outcome::WentBack);
                assert!(!system.said(text::BACK_UNTESTED));
                assert_installed(&system, &scratch.file(), OLDER, "back");
            } else {
                assert_eq!(outcome, Outcome::NothingLoaded { consent: true });
                assert_original(&system, "locked out");
            }
        }
    }

    #[test]
    fn the_effects_are_switched_on_for_the_one_before_too() {
        // Switched off since; nobody has to guess why it does not run.
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let effects = names::fx_key(GUID);
        let off = Value::dword(1);
        system
            .registry
            .set(&effects, names::DISABLE_EFFECTS, &off)
            .unwrap();
        system.broken.push(BUILD);
        // That costs voice chats the microphone. What helps is in the last
        // words, and another slot is not it: the new build runs in none.
        system.broken_driver = Some((Slot::Mode, CHATS, Verdict::NoAudio));
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::WentBack);
        assert!(system.said(&text::maybe_locked_out(CHATS)));
        assert!(!system.said("--slot"), "{:?}", system.said);
        assert_eq!(system.said.last().unwrap(), text::came_to(outcome));
        let now = system.get(&effects, names::DISABLE_EFFECTS).unwrap();
        assert_ne!(now, Some(off));
        assert_installed(&system, &scratch.file(), OLDER, "back");
    }

    #[test]
    fn what_is_suggested_after_a_slot_that_does_not_work_tries_the_others() {
        // This very build runs in another slot, and comes back there. Then a
        // plain `install` has nothing to do; what is suggested has.
        let (mut system, scratch) = up_to_date();
        let endpoint = Request {
            slot: Some(Slot::Endpoint),
            ..plain()
        };
        let outcome = install(&mut system, &scratch.file(), &endpoint);
        assert_eq!(outcome, Outcome::WentBack);
        assert!(system.said("`install --replace` without --slot tries them in turn"));
        // The slot that was in use does not do any more, the next one does.
        system.working.retain(|(slot, _)| *slot == Slot::Mode);
        system.fresh();
        let suggested = Request {
            replace: true,
            ..plain()
        };
        let outcome = install(&mut system, &scratch.file(), &suggested);
        assert_eq!(outcome, Outcome::FINISHED);
        assert!(system.tests > 1);
        assert_eq!(system.attached(&microphone().id), [Slot::Mode]);
    }

    #[test]
    fn an_installation_with_which_recordings_do_not_open_is_not_called_in_place() {
        let (mut system, scratch) = up_to_date();
        let streams = &[StreamMode::Communications];
        system.shut.push((Slot::Stream, streams, no_library()));
        assert!(matches!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::Done { tested: true, .. }
        ));
        assert!(system.said("because with it some recordings do not open"));
        assert_eq!(system.attached(&microphone().id), [Slot::Mode]);
    }

    #[test]
    fn an_older_effect_that_is_not_seen_to_run_is_back_all_the_same() {
        // Some machines pick it up after a reboot only, and it may have
        // worked until a moment ago.
        for signed_only in [false, true] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            if signed_only {
                // As if it had been installed without the switch.
                assert!(removed(&mut system, &scratch.file()));
                system.carries = OLDER;
                let microphone = microphone();
                let outcome = install(&mut system, &scratch.file(), &request(&microphone));
                assert_eq!(outcome, Outcome::FINISHED);
                system.carries = BUILD;
                system.fresh();
            }
            system.broken = vec![OLDER, BUILD];
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::WentBack);
            assert!(system.said(&text::back_not_run(!signed_only)));
            assert!(!system.said(text::NONE_LEFT));
            assert!(!system.said(text::BACK_SHUT));
            assert!(system.audio_running);
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            assert_eq!(journal.backup.build, Some(build_name(OLDER)));
            assert_eq!(journal.backup.slot.as_deref(), Some("sfx"));
            assert_eq!(system.attached(&microphone().id), [Slot::Stream]);
            // Nobody is told that it reaches every program.
            assert_eq!(journal.backup.reaches.unwrap().reach(), Reach::NotEvery);
        }
    }

    #[test]
    fn a_step_that_fails_once_or_twice_on_the_way_back_does_not_cost_the_one_before() {
        let older = Older::new(BlockOf::This);
        let run = |fail_at, fail_too| {
            let (mut system, scratch) = older.another();
            system.broken.push(BUILD);
            (system.fail_at, system.fail_too) = (fail_at, fail_too);
            let outcome = install(&mut system, &scratch.file(), &plain());
            (system, scratch, outcome)
        };
        let (whole, _, _) = run(None, None);
        let (mut unfinished, mut second_try) = (0, 0);
        // The way back is the last third.
        for first in whole.changes * 2 / 3..=whole.changes {
            let (once, scratch, outcome) = run(Some(first), None);
            let when = format!("change {first}: {outcome:?}");
            assert!(!once.said(text::NONE_LEFT), "{when}");
            assert!(!once.said(text::NOT_PUT_BACK), "{when}");
            if outcome == Outcome::WentBack {
                assert_installed(&once, &scratch.file(), OLDER, &when);
            } else {
                assert_eq!(outcome, Outcome::UndoIncomplete, "{when}");
            }
            second_try += usize::from(once.said("This is tried once more."));
            for second in first + 1..=once.changes {
                let (mut system, scratch, outcome) = run(Some(first), Some(second));
                let when = format!("changes {first} and {second}: {outcome:?}");
                assert!(!system.said(text::NONE_LEFT), "{when}");
                system.assert_no_dangling_effect(&when);
                if system.said(text::NOT_PUT_BACK) {
                    unfinished += 1;
                    assert_eq!(outcome, Outcome::Failed, "{when}");
                    assert!(system.audio_running, "{when}");
                    assert!(system.attached(&microphone().id).is_empty(), "{when}");
                    let now = Journal::load(&scratch.file());
                    assert_eq!(Installation::of(&now), Installation::Unfinished);
                    assert!(now.unwrap().unwrap().backup.previous.is_some(), "{when}");
                }
                // Whatever is left, the next run brings the older one back.
                (system.fail_at, system.fail_too) = (None, None);
                system.fresh();
                let outcome = install(&mut system, &scratch.file(), &plain());
                assert_eq!(outcome, Outcome::WentBack, "{when}");
                assert_installed(&system, &scratch.file(), OLDER, &when);
                assert_tidy(&system, OLDER, &when);
                assert!(removed(&mut system, &scratch.file()), "{when}");
                assert_original(&system, &when);
            }
        }
        assert!(
            second_try > 20 && unfinished > 20,
            "{second_try}, {unfinished}"
        );
    }

    #[test]
    fn that_the_one_before_cannot_be_looked_for_does_not_mean_that_it_is_gone() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.broken.push(BUILD);
        system.failing.push("look for the library");
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::Failed);
        assert!(system.said("cannot list the libraries"));
        assert!(system.said(text::NOT_PUT_BACK));
        assert!(!system.said(text::NO_WAY_BACK));
        assert!(system.libraries.contains(&library_of(OLDER)));
        system.failing.clear();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::WentBack);
        assert_installed(&system, &scratch.file(), OLDER, "back");
    }

    #[test]
    fn if_the_new_one_cannot_be_taken_off_either_everything_stays_for_later() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.broken.push(BUILD);
        // Only one slot is tried, whose undoing fails, and so does the way back.
        system.locks_after_test = true;
        system.failing.push("look for the library");
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::UndoIncomplete);
        assert!(system.said(&text::undo_incomplete(true)));
        assert!(!system.said(text::NOT_PUT_BACK));
        system.assert_no_dangling_effect("locked");
        system.registry.refuse.clear();
        system.locks_after_test = false;
        system.failing.clear();
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::WentBack);
        assert_installed(&system, &scratch.file(), OLDER, "back");
    }

    #[test]
    fn an_older_effect_in_a_slot_nobody_knows_cannot_be_put_back() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.backup.slot = Some("of a later version".to_owned());
        journal.save().unwrap();
        system.broken.push(BUILD);
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::NothingLoaded { consent: true });
        assert!(system.said(text::NO_WAY_BACK));
        assert!(system.said(text::NONE_LEFT));
        assert_original(&system, "unknown slot");
    }

    #[test]
    fn without_sound_the_one_before_is_not_given_up_either() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.failing.push("start audio");
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::SoundNotStarted);
        assert!(system.said(text::NOT_PUT_BACK));
        system.failing.clear();
        system.broken.push(BUILD);
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::WentBack);
        assert_installed(&system, &scratch.file(), OLDER, "back");
    }

    /// Windows refuses an ordinary recording with either build.
    fn refuse_both(system: &mut FakeSystem) {
        system.broken = vec![OLDER, BUILD];
        for slot in Slot::ALL {
            system.refused.push((slot, EVERY_STREAM, no_library()));
        }
    }

    #[test]
    fn if_neither_lets_recordings_open_the_microphone_is_as_without_either() {
        for gone in [false, true] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            if gone {
                // Nothing to go back to: somebody has removed the file.
                system.broken.push(BUILD);
                system.libraries.clear();
            } else {
                refuse_both(&mut system);
            }
            assert_eq!(
                install(&mut system, &scratch.file(), &plain()),
                Outcome::NothingLoaded { consent: true }
            );
            assert_eq!(system.said(text::NO_WAY_BACK), gone);
            assert_eq!(system.said(text::BACK_SHUT), !gone);
            assert!(system.said(text::NONE_LEFT));
            assert_original(&system, "neither");
            assert!(system.audio_running);
            assert!(system.libraries.is_empty() && system.blocks.is_empty());
            assert!(!scratch.file().exists());
        }
    }

    #[test]
    fn that_the_one_before_is_gone_too_is_known_whatever_the_new_one_came_to() {
        // Ended with, by the new one: no slot runs it, the microphone
        // delivers nothing, a step fails. The older one is refused or gone.
        type Spoil = fn(&mut FakeSystem);
        let ends: [(Spoil, Outcome); 3] = [
            (|_| {}, Outcome::NothingLoaded { consent: true }),
            (
                |system| {
                    system.recordings_that_open = 1;
                    system.refused = vec![(Slot::Stream, EVERY_STREAM, Verdict::NoAudio)];
                    system.libraries.clear();
                },
                Outcome::MicrophoneUnavailable,
            ),
            (
                |system| system.failing.push("install library"),
                Outcome::Failed,
            ),
        ];
        for interrupted in [false, true] {
            for (spoil, ended) in ends {
                let (mut system, scratch) = Older::new(BlockOf::This).another();
                if interrupted {
                    let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
                    journal.supersede(None).unwrap();
                }
                refuse_both(&mut system);
                spoil(&mut system);
                let before = Journal::load(&scratch.file());
                let outcome = install(&mut system, &scratch.file(), &plain());
                assert_eq!(outcome, ended);
                assert!(system.said(text::NONE_LEFT), "{ended:?}");
                let now = Journal::load(&scratch.file());
                assert!(journal::none_left(&before, &now), "{ended:?}");
            }
        }

        // Not if there was none, only the rest of a first installation that
        // was interrupted, or if one is there.
        let scratch = Scratch::new();
        let none = || Ok(None);
        assert!(!journal::none_left(&none(), &none()));
        let microphone = microphone();
        let mut journal =
            Journal::create(&scratch.file(), &microphone.id, &microphone.name, None).unwrap();
        let load = || Journal::load(&scratch.file());
        assert!(!journal::none_left(&load(), &none()));
        journal.finish(&mut bare_machine(), "efx").unwrap();
        assert!(!journal::none_left(&load(), &load()));
        assert!(journal::none_left(&load(), &none()));
        // Another program has it open: that says nothing of the kind.
        let in_use = Err(std::io::ErrorKind::ResourceBusy.into());
        assert!(!journal::none_left(&load(), &in_use));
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
        assert!(system.said(text::UNTESTABLE));
        assert_no_verdict(&system);
    }

    /// The way back says that the older one is back, and nothing of a new
    /// one that did not run.
    fn assert_no_verdict(system: &FakeSystem) {
        assert_eq!(
            system.said.last().unwrap(),
            text::came_to(Outcome::WentBack)
        );
        assert!(!system.said("did not run"), "{:?}", system.said);
    }

    #[test]
    fn a_new_effect_that_was_never_tried_is_not_said_not_to_run() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.failing.push("install library");
        assert_eq!(
            install(&mut system, &scratch.file(), &plain()),
            Outcome::WentBack
        );
        assert!(system.said("The installation failed: install library went wrong"));
        assert_no_verdict(&system);
        assert_installed(&system, &scratch.file(), OLDER, "back");
    }

    #[test]
    fn settings_that_do_not_get_into_the_block_do_not_cost_the_installation() {
        let kept_out = text::settings_not_put_back(&io::Error::other("prepare block went wrong"));
        for block in BLOCKS {
            let when = format!("{block:?}");
            let (mut system, scratch) = Older::new(block).another();
            let there = system.registry.contents();
            let blocks = system.blocks.clone();
            // The new one stops at that, and the way back meets it again.
            system.failing.push("prepare block");
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::WentBack, "{when}");
            assert!(system.said("The installation failed: prepare block went wrong"));
            assert_no_verdict(&system);
            assert_installed(&system, &scratch.file(), OLDER, &when);
            assert_eq!(system.registry.contents(), there, "{when}");
            assert_eq!(system.blocks, blocks, "{when}");
            assert!(system.audio_running, "{when}");
            // Only where the two share a block is there something to put back.
            assert_eq!(system.said(&kept_out), block == BlockOf::This, "{when}");

            system.failing.clear();
            assert!(removed(&mut system, &scratch.file()), "{when}");
            assert_original(&system, &when);
        }
    }

    #[test]
    fn settings_that_are_back_but_not_on_the_disk_are_not_called_lost() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let blocks = system.blocks.clone();
        // The new one stops at that, and the way back meets it again.
        system.failing.push("save block");
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::WentBack);
        assert!(system.said("The installation failed: save block went wrong"));
        assert_installed(&system, &scratch.file(), OLDER, "back");
        assert_eq!(system.blocks, blocks, "they are in force");
        let full = io::Error::other("save block went wrong");
        assert!(system.said(&text::settings_not_on_the_disk(&full)));
        assert!(!system.said(&text::settings_not_put_back(&full)));
    }

    /// The beginning of what is said of an older effect that is back without
    /// its settings, and of one whose settings are only not on the disk.
    const NOT_BACK: &str =
        "The mode and the settings that the effect had before could not be put back";
    const NOT_SAFE: &str = "The mode and the settings that the effect had before are back, but";

    /// A replacement that is asked for another mode, and gets as far as a
    /// test: from there on these steps fail.
    fn failing_after_test(steps: &[&'static str]) -> (FakeSystem, Scratch) {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        system.broken.push(BUILD);
        system.failing_after_test = steps.to_vec();
        (system, scratch)
    }

    fn in_another_mode() -> Request<'static> {
        Request {
            mode: Some(Mode::Bypass),
            ..plain()
        }
    }

    #[test]
    fn whatever_the_test_of_the_one_before_shows_its_lost_settings_are_said_once() {
        type Spoil = fn(&mut FakeSystem);
        let shows: [(Spoil, Option<String>); 4] = [
            (|_| {}, None),
            (
                |system| system.broken.push(OLDER),
                Some(text::back_not_run(true)),
            ),
            (
                |system| system.unheard_from_test = Some((5, Verdict::NoAudio)),
                Some(text::BACK_UNTESTED.to_owned()),
            ),
            (
                |system| {
                    let unspecified = not_opened(SHUT[1].0, "unspecified".to_owned());
                    system.unheard_from_test = Some((5, unspecified));
                },
                Some(text::BACK_UNCLEAR.to_owned()),
            ),
        ];
        for (spoil, shown) in shows {
            // What the new one had set is still there, or not.
            for (step, says, not, mode) in [
                ("prepare block", NOT_BACK, NOT_SAFE, Mode::Bypass),
                ("save block", NOT_SAFE, NOT_BACK, Mode::Chain),
            ] {
                let when = format!("{step}, {shown:?}");
                let (mut system, scratch) = failing_after_test(&[step]);
                spoil(&mut system);
                let outcome = install(&mut system, &scratch.file(), &in_another_mode());
                assert_eq!(outcome, Outcome::WentBack, "{when}");
                assert_installed(&system, &scratch.file(), OLDER, &when);
                assert_eq!(system.mode(), Some(mode), "{when}");
                // Not a step that is tried once more with a pause of the sound.
                assert!(!system.said("This is tried once more."), "{when}");
                assert!(!system.said(not), "{when}");
                assert!(!system.said("exactly as it was"), "{when}");
                // After what the test showed, and before the last word.
                let place = |part: &str| {
                    let mut lines = system.said.iter();
                    lines.position(|line| line.starts_with(part))
                };
                let said = system.said.iter().filter(|line| line.starts_with(says));
                assert_eq!(said.count(), 1, "{when}");
                assert_eq!(place(says), Some(system.said.len() - 2), "{when}");
                if let Some(shown) = &shown {
                    assert!(place(shown).unwrap() < place(says).unwrap(), "{when}");
                }
                assert_eq!(
                    system.said.last().unwrap(),
                    text::came_to(Outcome::WentBack)
                );
            }
        }
    }

    #[test]
    fn of_one_that_does_not_come_back_nothing_is_said_about_its_settings() {
        type Spoil = fn(&mut FakeSystem);
        let ends: [(Spoil, Outcome, &str); 3] = [
            (
                refuse_both,
                Outcome::NothingLoaded { consent: true },
                text::BACK_SHUT,
            ),
            (
                |system| system.libraries.clear(),
                Outcome::NothingLoaded { consent: true },
                text::NO_WAY_BACK,
            ),
            (
                |system| system.locks_after_test = true,
                Outcome::UndoIncomplete,
                "Not everything could be put back",
            ),
        ];
        for step in ["prepare block", "save block"] {
            for (spoil, came_to, why) in &ends {
                let when = format!("{step}, {why}");
                let (mut system, scratch) = failing_after_test(&[step]);
                spoil(&mut system);
                let outcome = install(&mut system, &scratch.file(), &in_another_mode());
                assert_eq!(outcome, *came_to, "{when}");
                assert!(system.said(why), "{when}");
                assert!(!system.said(NOT_BACK) && !system.said(NOT_SAFE), "{when}");
                let gone = *came_to != Outcome::UndoIncomplete;
                assert_eq!(system.said(text::NONE_LEFT), gone, "{when}");
                if gone {
                    assert_original(&system, &when);
                }
            }
        }
    }

    #[test]
    fn one_that_is_kept_for_later_gets_its_mode_and_settings_back_then() {
        for still_kept_out in [false, true] {
            let when = format!("still kept out: {still_kept_out}");
            let (mut system, scratch) = failing_after_test(&["prepare block", "start audio"]);
            let outcome = install(&mut system, &scratch.file(), &in_another_mode());
            assert_eq!(outcome, Outcome::SoundNotStarted, "{when}");
            assert!(system.said("This is tried once more."), "{when}");
            assert!(system.said(text::NOT_PUT_BACK), "{when}");
            assert!(!system.said(NOT_BACK), "{when}");
            assert_eq!(system.mode(), Some(Mode::Bypass), "{when}");

            system.failing.clear();
            system.fresh();
            if still_kept_out {
                system.failing_after_test.push("prepare block");
            }
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::WentBack, "{when}");
            assert_installed(&system, &scratch.file(), OLDER, &when);
            assert_eq!(system.said(NOT_BACK), still_kept_out, "{when}");
            // The mode it had is noted down, and not what the block holds.
            let mode = if still_kept_out {
                Mode::Bypass
            } else {
                Mode::Chain
            };
            let holds = system.read_block(BLOCK_FILE).unwrap();
            assert_eq!((holds.mode, holds.settings), (mode, settings()), "{when}");
        }
    }

    #[test]
    fn settings_that_the_second_try_puts_back_are_not_called_lost() {
        let older = Older::new(BlockOf::This);
        let run = |fail_at, fail_too| {
            let (mut system, scratch) = older.another();
            system.broken.push(BUILD);
            (system.fail_at, system.fail_too) = (fail_at, fail_too);
            let outcome = install(&mut system, &scratch.file(), &in_another_mode());
            (system, outcome)
        };
        // The change that puts the settings back.
        let (whole, _) = run(None, None);
        let first = (1..=whole.changes)
            .find(|at| run(Some(*at), None).0.said(NOT_BACK))
            .unwrap();
        let (once, outcome) = run(Some(first), None);
        assert_eq!(outcome, Outcome::WentBack);
        assert_eq!(once.mode(), Some(Mode::Bypass));

        let mut second_try = 0;
        for second in first + 1..=once.changes {
            let (system, outcome) = run(Some(first), Some(second));
            let when = format!("changes {first} and {second}: {outcome:?}");
            let lost = outcome == Outcome::WentBack && system.mode() == Some(Mode::Bypass);
            assert_eq!(system.said(NOT_BACK), lost, "{when}");
            if system.said("This is tried once more.") {
                second_try += 1;
                assert_eq!(outcome, Outcome::WentBack, "{when}");
                assert_eq!(system.mode(), Some(Mode::Chain), "{when}");
            }
        }
        assert!(second_try > 10, "{second_try}");
    }

    #[test]
    fn an_effect_value_that_stays_on_another_microphone_does_not_cost_the_installation() {
        let second = second_microphone();
        let stray = names::fx_key(second.guid());
        for older_runs in [true, false] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            let ours = Value::string(OURS);
            let slot = names::fx(names::pid::ENDPOINT);
            system.registry.create_key(&stray).unwrap();
            system.registry.set(&stray, &slot, &ours).unwrap();
            system.registry.refuse.push(stray.clone());
            if !older_runs {
                refuse_both(&mut system);
            }
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert!(system.said("Looking for leftovers failed"));
            // The other microphone still finds what it names.
            system.assert_no_dangling_effect("refused");
            assert_eq!(system.attached(&second.id), [Slot::Endpoint]);
            assert!(system.audio_running);
            if older_runs {
                assert_eq!(outcome, Outcome::WentBack);
                assert_installed(&system, &scratch.file(), OLDER, "back");
            } else {
                assert_eq!(outcome, Outcome::UndoIncomplete);
                assert!(system.said(&text::undo_incomplete(true)));
                assert!(!system.said("as it was before"));
                system.registry.refuse.clear();
                assert!(removed(&mut system, &scratch.file()));
                assert!(system.attached(&second.id).is_empty());
                assert!(system.libraries.is_empty());
            }
        }
    }

    #[test]
    fn a_microphone_that_is_gone_is_nothing_to_go_back_to() {
        let (mut system, scratch) = Older::new(BlockOf::This).another();
        let second = second_microphone();
        // The move was interrupted, and the first one is taken away since.
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.supersede(None).unwrap();
        let first = format!(r"{}\{GUID}", names::CAPTURE);
        system.registry.delete_key(&first).unwrap();
        system.endpoints.remove(0);
        system.broken.push(BUILD);
        assert_eq!(
            install(&mut system, &scratch.file(), &request(&second)),
            Outcome::NothingLoaded { consent: true }
        );
        assert!(system.said(text::NO_WAY_BACK));
        assert!(!system.said("Putting the effect that was there before back"));
        assert!(!system.key_exists(&first).unwrap());
    }

    #[test]
    fn the_way_back_leads_to_the_mode_before_an_interrupted_change_of_it() {
        let older = Older::new(BlockOf::This);
        for at in 1.. {
            let (mut system, scratch) = older.another();
            system.broken.push(BUILD);
            let asked = Request {
                mode: Some(Mode::Bypass),
                ..plain()
            };
            let was_ended = ended(&mut system, at, |system| {
                install(system, &scratch.file(), &asked);
            });
            if !was_ended {
                break;
            }
            system.end_at = None;
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::WentBack, "change {at}");
            assert_eq!(system.mode(), Some(Mode::Chain), "change {at}");
        }
    }

    #[test]
    fn a_refusal_after_an_interruption_says_what_the_machine_is_like() {
        type Spoil = fn(&mut FakeSystem);
        let refusals: [(Spoil, Option<&str>, Outcome); 7] = [
            (
                |_| {},
                None,
                // Of the older one, which the backup names as newer below.
                Outcome::NewerInstalled,
            ),
            (
                |system| system.library_missing = true,
                None,
                Outcome::PartMissing,
            ),
            (
                |system| drop(system.endpoints.remove(0)),
                None,
                Outcome::NoSuchMicrophone,
            ),
            (|_| {}, Some("webcam"), Outcome::NoSuchMicrophone),
            (
                |system| {
                    let silent = StreamFault::Unavailable("it is silent".to_owned());
                    system.microphone_fault = Some(silent);
                },
                None,
                Outcome::MicrophoneUnavailable,
            ),
            (
                |system| {
                    let denied = StreamFault::Denied("access denied".to_owned());
                    system.microphone_fault = Some(denied);
                },
                None,
                Outcome::MicrophoneDenied,
            ),
            (
                |system| system.failing.push("start audio"),
                None,
                Outcome::SoundNotStarted,
            ),
        ];
        let older = Older::new(BlockOf::Before);
        let mut unfinished = 0;
        let older_is_on = std::cell::Cell::new(0);
        for at in 1.. {
            let (mut system, scratch) = older.another();
            let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
            journal.backup.program = Some("99.0.0".to_owned());
            journal.save().unwrap();
            let downgrade = Request {
                downgrade: true,
                ..plain()
            };
            let was_ended = ended(&mut system, at, |system| {
                install(system, &scratch.file(), &downgrade);
            });
            if !was_ended {
                break;
            }
            system.end_at = None;
            let there = Journal::load(&scratch.file()).unwrap().unwrap().backup;
            if there.slot.is_some() {
                // Complete but for the tidying.
                continue;
            }
            unfinished += 1;
            let attached = !system.attached(&microphone().id).is_empty();
            for (spoil, microphone, wanted) in refusals {
                let mut system = system.clone();
                system.fresh();
                spoil(&mut system);
                let new_is_on = attached && system.registered() == Some(library_of(BUILD));
                if new_is_on && system.microphone_fault.is_some() {
                    // Then it goes on: see the next test.
                    continue;
                }
                if attached && system.microphone_fault.is_some() {
                    older_is_on.set(older_is_on.get() + 1);
                }
                let registry = system.registry.contents();
                let asked = Request {
                    microphone,
                    downgrade: wanted != Outcome::NewerInstalled,
                    ..plain()
                };
                let outcome = install(&mut system, &scratch.file(), &asked);
                let when = format!("ended before change {at}: {:?}", system.said);
                assert_eq!(outcome, wanted, "{when}");
                assert_eq!(system.said[0], text::GOING_ON, "{when}");
                let last = system.said.last().unwrap();
                assert!(last.ends_with(&text::still_unfinished(true)), "{when}");
                assert!(!system.said("Nothing was changed"), "{when}");
                assert!(!system.said("Deinklang is installed"), "{when}");
                let silent = wanted == Outcome::SoundNotStarted;
                assert!(system.audio_running || silent, "{when}");
                assert_eq!(system.registry.contents(), registry, "{when}");
                let now = Journal::load(&scratch.file()).unwrap().unwrap();
                assert_eq!(now.backup, there, "{when}");
            }
        }
        assert!(unfinished > 20, "{unfinished}");
        // A silent microphone and a denied one, with the older one on it.
        assert!(older_is_on.get() >= 2, "{}", older_is_on.get());
    }

    #[test]
    fn the_same_build_in_another_place_is_not_taken_for_the_one_before() {
        let silent = StreamFault::Unavailable("it is silent".to_owned());
        let (mut system, scratch) = up_to_date();
        let moved = Request {
            slot: Some(Slot::Mode),
            ..plain()
        };
        let other = second_microphone();
        let to_another = Request {
            microphone: Some(other.guid()),
            ..plain()
        };
        // Up to the self-test in the new place, which is not judged any more.
        for (asked, on, slot) in [
            (&moved, microphone(), Slot::Mode),
            (&to_another, other.clone(), Slot::Stream),
        ] {
            for at in 1.. {
                let (mut system, scratch) = (system.clone(), copied(&scratch));
                let was_ended = ended(&mut system, at, |system| {
                    install(system, &scratch.file(), asked);
                });
                assert!(was_ended, "never seen in the new place");
                let there = Journal::load(&scratch.file()).unwrap().unwrap().backup;
                if system.attached(&on.id) != [slot] || !there.keeps_older() {
                    continue;
                }
                system.end_at = None;
                system.fresh();
                system.microphone_fault = Some(silent.clone());
                install(&mut system, &scratch.file(), &plain());
                let why = text::blocked_by_the_unfinished(&on.name, "it is silent");
                assert!(system.said(&why), "{:?}", system.said);
                break;
            }
        }
        // In its own slot it is the one before, and nothing is touched.
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.supersede(None).unwrap();
        system.fresh();
        system.microphone_fault = Some(silent);
        let outcome = install(&mut system, &scratch.file(), &moved);
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        assert!(!system.said("may be the cause"), "{:?}", system.said);
        assert!(!system.steps.contains(&"stop audio".to_owned()));
    }

    /// The backup of another machine, for a copy of that.
    fn copied(from: &Scratch) -> Scratch {
        let to = Scratch::new();
        for (from, to) in journal::files(&from.file())
            .iter()
            .zip(journal::files(&to.file()))
        {
            if from.exists() {
                std::fs::copy(from, to).unwrap();
            }
        }
        to
    }

    /// What the user reads once the setup's own window is closed: the first
    /// terminal, and the first line of `status`.
    fn read_later(
        system: &FakeSystem,
        backup: &std::path::Path,
        command: &Command,
        outcome: Outcome,
        before: &std::io::Result<Option<Journal>>,
    ) -> (String, String) {
        let now = Journal::load(backup);
        let terminal = in_the_first_terminal(command, outcome, before, &now).join("\n");
        let snapshot = Snapshot {
            backup: Ok(now.as_ref().unwrap().as_ref()),
            carried: None,
            library_present: false,
            block: Err(String::new()),
        };
        let status = status(system, &snapshot).unwrap().remove(0);
        (terminal, status)
    }

    #[test]
    fn who_removes_everything_is_never_sent_to_install_the_one_before() {
        let later = |system: &FakeSystem,
                     backup: &std::path::Path,
                     outcome,
                     before: &std::io::Result<Option<Journal>>,
                     when: &str| {
            let (terminal, status) =
                read_later(system, backup, &Command::Uninstall, outcome, before);
            let window = system.said.join("\n");
            for said in [&terminal, &status, &window] {
                assert!(!said.contains(text::OLDER_KEPT), "{when}: {said}");
            }
            assert!(!terminal.contains(text::NONE_LEFT), "{when}: {terminal}");
            let left = Journal::load(backup).unwrap();
            if left.is_some() {
                assert!(terminal.contains(text::PUT_BACK), "{when}: {terminal}");
                assert!(status.contains(text::PUT_BACK), "{when}: {status}");
            }
        };
        for (system, scratch) in interrupted_with_the_new_one_attached() {
            for ends in [false, true] {
                for at in 1.. {
                    let (mut system, scratch) = (system.clone(), copied(&scratch));
                    let next = system.changes + at;
                    let before = Journal::load(&scratch.file());
                    let outcome = if ends {
                        ended(&mut system, at, |system| {
                            uninstall(system, &scratch.file());
                        });
                        Outcome::Stopped
                    } else {
                        system.fail_at = Some(next);
                        uninstall(&mut system, &scratch.file())
                    };
                    if system.changes < next {
                        assert!(at > 8, "{at}");
                        break;
                    }
                    (system.end_at, system.fail_at) = (None, None);
                    let when = format!("ends: {ends}, change {at}: {outcome:?}");
                    later(&system, &scratch.file(), outcome, &before, &when);
                    assert!(removed(&mut system, &scratch.file()), "{when}");
                    assert_original(&system, &when);
                }
            }

            // Ended before it could note anything down: the older one is
            // still kept, but `uninstall` is what was asked for.
            let load = || Journal::load(&scratch.file());
            assert!(load().unwrap().unwrap().backup.keeps_older());
            for outcome in [Outcome::Failed, Outcome::Stopped] {
                let command = &Command::Uninstall;
                let (terminal, _) = read_later(&system, &scratch.file(), command, outcome, &load());
                assert!(terminal.contains(text::PUT_BACK), "{terminal}");
                assert!(!terminal.contains(text::OLDER_KEPT), "{terminal}");
            }
        }
    }

    #[test]
    fn a_backup_that_cannot_be_written_does_not_stop_the_removal_of_what_is_unfinished() {
        let older = Older::new(BlockOf::This);
        let (mut silent_before, mut silent_after) = (0, 0);
        for at in 1.. {
            let (mut system, scratch) = older.another();
            let was_ended = ended(&mut system, at, |system| {
                install(system, &scratch.file(), &plain());
            });
            if !was_ended {
                break;
            }
            system.end_at = None;
            system.fresh();
            let there = Journal::load(&scratch.file()).unwrap().unwrap().backup;
            if !there.keeps_older() {
                continue;
            }
            silent_before += usize::from(!system.audio_running);
            // Nothing else goes wrong, or one step after the other does.
            for fails in 0.. {
                let (mut system, scratch) = (system.clone(), copied(&scratch));
                let in_the_way = journal::files(&scratch.file())[2].clone();
                std::fs::create_dir(&in_the_way).unwrap();
                let next = system.changes + fails;
                system.fail_at = (fails > 0).then_some(next);
                let before = Journal::load(&scratch.file());
                let outcome = uninstall(&mut system, &scratch.file());
                if system.changes < next {
                    assert!(fails > 5, "{fails}");
                    break;
                }
                let when = format!("ended before {at}, failed at {fails}: {outcome:?}");
                if fails == 0 {
                    assert_eq!(outcome, Outcome::FINISHED, "{when}");
                    assert_original(&system, &when);
                    assert!(system.libraries.is_empty(), "{when}");
                    assert!(!scratch.file().exists(), "{when}");
                }
                let silent = outcome == Outcome::SoundNotStarted;
                assert_eq!(system.audio_running, !silent, "{when}");
                let command = &Command::Uninstall;
                let (terminal, _) = read_later(&system, &scratch.file(), command, outcome, &before);
                for said in [&terminal, &system.said.join("\n")] {
                    assert_eq!(said.contains(text::AUDIO_NOT_STARTED), silent, "{when}");
                    assert!(!said.contains(text::OLDER_KEPT), "{when}: {said}");
                }
                silent_after += usize::from(silent);
                system.fail_at = None;
                std::fs::remove_dir(in_the_way).unwrap();
                assert!(removed(&mut system, &scratch.file()), "{when}");
                assert_original(&system, &when);
            }
        }
        assert!(silent_before > 20, "{silent_before}");
        assert!(silent_after > 20, "{silent_after}");
    }

    #[test]
    fn the_one_before_is_only_called_kept_while_its_library_is() {
        type Disturb = fn(&mut FakeSystem, &std::path::Path, usize);
        let disturbances: [Disturb; 3] = [
            |system, _, at| system.fail_at = Some(at),
            |system, _, at| system.end_at = Some(at),
            // From this change on the backup cannot be written.
            |system, backup, at| {
                system.obstacle = Some((at, journal::files(backup)[2].clone()));
            },
        ];
        let command = Command::Install {
            endpoint: None,
            allow_unsigned: false,
            mode: None,
            slot: None,
            verify: true,
            replace: false,
            downgrade: false,
            library: None,
        };
        let older = Older::new(BlockOf::This);
        let (mut kept, mut gone, mut files_stay) = (0, 0, 0);
        for disturb in disturbances {
            for at in 1.. {
                let (mut system, scratch) = older.another();
                let backup = scratch.file();
                refuse_both(&mut system);
                disturb(&mut system, &backup, at);
                let before = Journal::load(&backup);
                let mut outcome = Outcome::Stopped;
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    outcome = install(&mut system, &backup, &plain());
                }));
                if system.changes < at {
                    assert!(at > 30, "{at}");
                    break;
                }
                (system.end_at, system.fail_at) = (None, None);
                let when = format!("change {at}: {outcome:?}");
                system.assert_no_dangling_effect(&when);
                let (terminal, status) = read_later(&system, &backup, &command, outcome, &before);
                let there = system.libraries.contains(&library_of(OLDER));
                for said in [&terminal, &status, &system.said.join("\n")] {
                    let first = said.contains(text::OLDER_KEPT);
                    assert!(!first || there, "{when}: {said}");
                    kept += usize::from(first);
                }
                if system.said(text::NONE_LEFT) {
                    assert!(terminal.contains(text::NONE_LEFT), "{when}: {terminal}");
                    assert!(!there || system.said("Removing the library failed"));
                    gone += 1;
                }
                if system.said("The backup cannot be updated") && there {
                    assert_eq!(outcome, Outcome::Failed, "{when}");
                    assert!(system.audio_running, "{when}");
                    assert!(system.attached(&microphone().id).is_empty(), "{when}");
                    assert!(terminal.contains(text::OLDER_KEPT), "{when}: {terminal}");
                    files_stay += 1;
                }

                let _ = std::fs::remove_dir(&journal::files(&backup)[2]);
                assert!(removed(&mut system, &backup), "{when}");
                assert_original(&system, &when);
            }
        }
        assert!(kept > 50 && gone > 50, "{kept} {gone}");
        assert!(files_stay > 0);

        // The same without sound.
        let (mut system, scratch) = older.another();
        refuse_both(&mut system);
        for at in 1.. {
            let (mut system, scratch) = (system.clone(), copied(&scratch));
            let in_the_way = journal::files(&scratch.file())[2].clone();
            system.obstacle = Some((at, in_the_way));
            system.fail_too = Some(at + 1);
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert!(system.changes >= at, "never without sound");
            if system.said("The backup cannot be updated") && outcome == Outcome::SoundNotStarted {
                assert!(system.said(text::AUDIO_NOT_STARTED));
                assert!(system.said(&text::unfinished(true)));
                break;
            }
        }
    }

    #[test]
    fn an_end_with_nothing_open_sends_nobody_to_uninstall() {
        let older = Older::new(BlockOf::This);
        let whole = older.another();
        let done = up_to_date();
        for (system, scratch) in [whole, done] {
            let before = Journal::load(&scratch.file());
            let command = Command::Uninstall;
            for command in [&command, &Command::StartAudio] {
                let (terminal, _) =
                    read_later(&system, &scratch.file(), command, Outcome::Stopped, &before);
                assert!(terminal.ends_with(text::NOTHING_OPEN), "{terminal}");
                assert!(!terminal.contains("`uninstall`"), "{terminal}");
            }
        }
    }

    #[test]
    fn a_silent_microphone_is_not_held_against_the_slot_because_another_kind_is_refused() {
        for (unheard, said) in [
            (Verdict::NoAudio, text::UNTESTABLE.to_owned()),
            (
                not_opened(0x8889_0004, "gone".to_owned()),
                text::UNTESTABLE.to_owned(),
            ),
            (
                not_opened(0x8000_4005, "unspecified".to_owned()),
                text::unclear(true, true, false),
            ),
        ] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            refuse_with(&mut system, &[BUILD], &Slot::ALL, &EVERY_STREAM[2..3]);
            for slot in Slot::ALL {
                let ordinary = &EVERY_STREAM[..1];
                system.refused.push((slot, ordinary, unheard.clone()));
            }
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::MicrophoneUnavailable, "{said}");
            assert!(system.said(&said), "{:?}", system.said);
            assert!(!system.said("The effect runs in this slot"));
            assert_eq!(system.tests, 2, "one slot, and the one before");
            assert_installed(&system, &scratch.file(), OLDER, "back");
        }
    }

    /// The machines and backups at every point of an update at which the new
    /// build is on the microphone and the older one is noted.
    fn interrupted_with_the_new_one_attached() -> Vec<(FakeSystem, Scratch)> {
        let older = Older::new(BlockOf::This);
        let mut found = Vec::new();
        for at in 1.. {
            let (mut system, scratch) = older.another();
            let was_ended = ended(&mut system, at, |system| {
                install(system, &scratch.file(), &plain());
            });
            if !was_ended {
                break;
            }
            system.end_at = None;
            system.fresh();
            let journal = Journal::load(&scratch.file()).unwrap().unwrap();
            if system.registered() == Some(library_of(BUILD))
                && !system.attached(&microphone().id).is_empty()
                && journal.backup.keeps_older()
            {
                found.push((system, scratch));
            }
        }
        assert!(found.len() > 2, "{}", found.len());
        found
    }

    #[test]
    fn whatever_an_unfinished_new_build_does_to_the_microphone_the_one_before_comes_back() {
        let gone = |code| stream_fault(code, "Windows' words".to_owned());
        for (fault, verdict) in [
            (
                gone(0x8007_0005),
                not_opened(0x8007_0005, "Windows' words".to_owned()),
            ),
            (
                gone(0x8889_000F),
                not_opened(0x8889_000F, "Windows' words".to_owned()),
            ),
            (
                StreamFault::Unavailable("Windows' words".to_owned()),
                Verdict::NoAudio,
            ),
        ] {
            for replace in [false, true] {
                for (mut system, scratch) in interrupted_with_the_new_one_attached() {
                    let when = format!("{fault:?}, replace: {replace}");
                    system.microphone_fault = Some(fault.clone());
                    system.broken.push(BUILD);
                    for slot in Slot::ALL {
                        system.refused.push((slot, EVERY_STREAM, verdict.clone()));
                    }
                    let asked = Request { replace, ..plain() };
                    let outcome = install(&mut system, &scratch.file(), &asked);
                    assert_eq!(outcome, Outcome::MicrophoneUnavailable, "{when}");
                    let name = microphone().name;
                    let why = text::blocked_by_the_unfinished(&name, "Windows' words");
                    assert!(system.said(&why), "{when}: {:?}", system.said);
                    assert!(system.audio_running, "{when}");
                    assert_installed(&system, &scratch.file(), OLDER, &when);
                    assert_no_verdict(&system);
                }
            }
        }
    }

    #[test]
    fn a_microphone_that_is_really_away_leaves_the_unfinished_as_it_is() {
        type Spoil = fn(&mut FakeSystem);
        let unplugged: Spoil = |system| system.endpoints[0].presence = Presence::Unplugged;
        let in_vain: Spoil = |system| system.away_after = Some(0);
        for (mut system, scratch) in interrupted_with_the_new_one_attached() {
            let there = Journal::load(&scratch.file()).unwrap().unwrap().backup;
            let registry = system.registry.contents();
            let files = system.libraries.clone();
            for spoil in [unplugged, in_vain] {
                let mut system = system.clone();
                spoil(&mut system);
                let outcome = install(&mut system, &scratch.file(), &plain());
                assert_eq!(outcome, Outcome::MicrophoneUnavailable);
                let last = system.said.last().unwrap();
                assert!(last.contains("active") && !last.contains("may be the cause"));
                assert!(last.ends_with(&text::still_unfinished(true)), "{last}");
                assert!(!last.contains(text::SILENT_SINCE), "{last}");
                assert_eq!(system.registry.contents(), registry);
                assert_eq!(system.libraries, files);
                let now = Journal::load(&scratch.file()).unwrap().unwrap();
                assert_eq!(now.backup, there);
            }
            // Plugged in again.
            system.broken.push(BUILD);
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::WentBack);
            assert_installed(&system, &scratch.file(), OLDER, "back");
        }
    }

    #[test]
    fn without_one_to_go_back_to_a_silent_microphone_is_a_refusal_all_the_same() {
        let (mut system, scratch) = up_to_date();
        let mut journal = Journal::load(&scratch.file()).unwrap().unwrap();
        journal.abandon().unwrap();
        system.microphone_fault = Some(StreamFault::Unavailable("it is silent".to_owned()));
        let outcome = install(&mut system, &scratch.file(), &plain());
        assert_eq!(outcome, Outcome::MicrophoneUnavailable);
        let last = system.said.last().unwrap();
        assert!(last.contains(text::SILENT_SINCE), "{last}");
        assert!(last.ends_with(&text::still_unfinished(false)), "{last}");
        assert!(!system.steps.contains(&"stop audio".to_owned()));
    }

    #[test]
    fn a_new_build_without_ordinary_recordings_is_not_kept_though_others_run() {
        let others = &EVERY_STREAM[1..];
        for (unheard, said) in [
            (
                not_opened(0x8889_000F, "gone".to_owned()),
                text::UNTESTABLE.to_owned(),
            ),
            (
                not_opened(0x8889_000A, "in use".to_owned()),
                text::UNTESTABLE.to_owned(),
            ),
            (Verdict::NoAudio, text::UNTESTABLE.to_owned()),
            (
                not_opened(0x8000_4005, "unspecified".to_owned()),
                text::unclear(true, true, false),
            ),
        ] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            system.broken.push(BUILD);
            system.refused = vec![
                (Slot::Stream, &EVERY_STREAM[..1], unheard),
                (Slot::Stream, others, Verdict::Ran),
            ];
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::MicrophoneUnavailable, "{said}");
            assert!(system.said(&said), "{said}");
            assert_eq!(system.tests, 2, "the new one, and the one before");
            assert_installed(&system, &scratch.file(), OLDER, "back");
            assert_tidy(&system, OLDER, "back");
        }
    }

    #[test]
    fn nothing_loaded_is_not_said_if_the_one_before_was_seen_to_run() {
        for some_run in [false, true] {
            let (mut system, scratch) = Older::new(BlockOf::This).another();
            if some_run {
                system.broken.push(BUILD);
                let ordinary = &EVERY_STREAM[..1];
                system.shut.push((Slot::Stream, ordinary, no_library()));
            } else {
                refuse_both(&mut system);
            }
            let outcome = install(&mut system, &scratch.file(), &plain());
            assert_eq!(outcome, Outcome::NothingLoaded { consent: true });
            assert!(system.said(text::BACK_SHUT) && system.said(text::NONE_LEFT));
            assert_eq!(system.said(text::nothing_loaded(true)), !some_run);
            assert_original(&system, "neither");
        }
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
        assert!(system.said(&text::unfinished(true)));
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
                    assert_tidy(&system, build, when);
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
                assert!(system.said(&text::undo_incomplete(true)), "{when}");
                assert_eq!(Journal::load(backup).unwrap().unwrap().backup.slot, None);
            }
            _ if system.said(text::NOT_PUT_BACK) => {
                assert!(system.attached(&microphone().id).is_empty(), "{when}");
                let backup = Journal::load(backup).unwrap().unwrap().backup;
                assert!(backup.previous.is_some(), "{when}");
                assert!(system.libraries.contains(&library_of(OLDER)), "{when}");
            }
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
                // One failure costs nobody the installation.
                assert!(!system.said(text::NONE_LEFT), "{when}");
                assert!(!system.said(text::NOT_PUT_BACK), "{when}");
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
            // The microphone does not have to be named again, nor the
            // switch once it was noted down.
            let noted = Journal::load(&scratch.file()).unwrap().unwrap();
            let again = Request {
                microphone: None,
                allow_unsigned: !noted.backup.sets_switch(),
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
