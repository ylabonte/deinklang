//! What the setup does not begin any more once its console window is closed or
//! the session ends.
//!
//! Windows was seen to leave a program about one second then. Another thread
//! uses it for the one thing that matters, the sound
//! ([`crate::services::Work::rescue`]). The thread that installs or removes
//! stays where it is at the next change it is about to make: a removal that is
//! cut off after half of its files is no better than one that has not begun,
//! and the backup, which is always written before the change it is about, lets
//! `uninstall` and `install` go on from anywhere. Starting the sound is the one
//! thing it may still begin. It ends the program if Windows does not, but not
//! while the other thread is still at the sound.

use std::io;

use deinklang_service::attach::Stage;
use deinklang_windows::{Control, Mode};

use crate::endpoint::Endpoint;
use crate::install::System;
use crate::registry::{Registry, Value};
use crate::selftest::{ModeResult, StreamFault, StreamMode};
use crate::services::Work;
use crate::shared_block::NotPrepared;
use crate::text;

/// The machine, for as long as the program is not about to be ended.
pub struct UntilTheEnd<'a> {
    machine: &'a mut dyn System,
    work: &'a Work,
    /// Waits for the end of the program.
    wait: fn() -> !,
}

impl<'a> UntilTheEnd<'a> {
    pub fn new(machine: &'a mut dyn System, work: &'a Work, wait: fn() -> !) -> Self {
        Self {
            machine,
            work,
            wait,
        }
    }

    /// The machine to change it, or to record from it. Does not return once
    /// the end has begun.
    fn unless_ending(&mut self) -> &mut dyn System {
        if self.work.closing() {
            self.machine.say(text::NOTHING_MORE_IS_BEGUN);
            self.machine.keep_log();
            self.work.wait_for_the_rescue(std::thread::sleep);
            (self.wait)();
        }
        self.machine
    }
}

impl Registry for UntilTheEnd<'_> {
    fn key_exists(&self, key: &str) -> io::Result<bool> {
        self.machine.key_exists(key)
    }

    fn subkeys(&self, key: &str) -> io::Result<Vec<String>> {
        self.machine.subkeys(key)
    }

    fn values(&self, key: &str) -> io::Result<Vec<(String, Value)>> {
        self.machine.values(key)
    }

    fn get(&self, key: &str, name: &str) -> io::Result<Option<Value>> {
        self.machine.get(key, name)
    }

    fn set(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()> {
        self.unless_ending().set(key, name, value)
    }

    fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
        self.unless_ending().delete_value(key, name)
    }

    fn create_key(&mut self, key: &str) -> io::Result<()> {
        self.unless_ending().create_key(key)
    }

    fn delete_key(&mut self, key: &str) -> io::Result<()> {
        self.unless_ending().delete_key(key)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.unless_ending().flush()
    }
}

impl System for UntilTheEnd<'_> {
    fn stop_audio(&mut self) -> io::Result<()> {
        let stopped = self.unless_ending().stop_audio();
        // If the end began meanwhile, the stop was given up, or the services
        // are down. The other thread starts them. This one would only wait for
        // that, and Windows would end the program before the log says so.
        self.unless_ending();
        stopped
    }

    fn start_audio(&mut self) -> io::Result<()> {
        self.machine.start_audio()
    }

    fn audio_runs(&mut self) -> bool {
        self.machine.audio_runs()
    }

    fn audio_is_down(&mut self) -> bool {
        self.machine.audio_is_down()
    }

    fn endpoints(&mut self) -> io::Result<Vec<Endpoint>> {
        self.machine.endpoints()
    }

    fn wait_for_microphone(&mut self, endpoint: &str) -> Result<(), String> {
        self.unless_ending().wait_for_microphone(endpoint)
    }

    fn try_microphone(&mut self, endpoint: &str, mode: StreamMode) -> Result<(), StreamFault> {
        self.unless_ending().try_microphone(endpoint, mode)
    }

    fn wait_a_moment(&mut self) {
        self.unless_ending().wait_a_moment();
    }

    fn library(&self) -> Result<u64, String> {
        self.machine.library()
    }

    fn install_library(&mut self) -> io::Result<String> {
        self.unless_ending().install_library()
    }

    fn has_library(&self, path: &str) -> io::Result<bool> {
        self.machine.has_library(path)
    }

    fn remove_libraries(&mut self, keep: Option<&str>) -> io::Result<()> {
        self.unless_ending().remove_libraries(keep)
    }

    fn read_block(&self, file: &str) -> Option<Control> {
        self.machine.read_block(file)
    }

    fn read_mode(&self, file: &str) -> Option<Mode> {
        self.machine.read_mode(file)
    }

    fn prepare_block(&mut self, control: &Control) -> Result<(), NotPrepared> {
        self.unless_ending().prepare_block(control)
    }

    fn remove_blocks(&mut self, keep: Option<&str>) -> io::Result<()> {
        self.unless_ending().remove_blocks(keep)
    }

    fn self_test(&mut self, endpoint: &str, block: &str) -> io::Result<Vec<ModeResult>> {
        self.unless_ending().self_test(endpoint, block)
    }

    fn stage(&mut self, stage: Stage) {
        self.machine.stage(stage);
    }

    fn time_is_up(&self) -> bool {
        self.machine.time_is_up()
    }

    fn is_watched(&self) -> bool {
        self.machine.is_watched()
    }

    fn say(&mut self, line: &str) {
        self.machine.say(line);
    }

    fn keep_log(&mut self) {
        self.machine.keep_log();
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::path::Path;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;
    use crate::chain_settings;
    use crate::install::tests::{
        EVERY_STREAM, FakeSystem, installed, microphone, removed, request, vendor_machine,
    };
    use crate::install::{install, uninstall};
    use crate::journal::tests::Scratch;
    use crate::plan::Slot;
    use crate::services::{AUDIO, ConsoleEvent};

    /// What the thread that works leaves when the program ends while it
    /// waits.
    struct Ended;

    fn end() -> ! {
        resume_unwind(Box::new(Ended));
    }

    /// Lets the session end at the change of this number while `act` is at
    /// work. Returns false if it never came to that many.
    fn act_until(
        system: &mut FakeSystem,
        at: usize,
        act: impl Fn(&mut dyn System, &Path),
        backup: &Path,
    ) -> bool {
        system.changes = 0;
        system.closes_at = Some(at);
        system.work = Rc::default();
        let work = system.work.clone();
        let ended = catch_unwind(AssertUnwindSafe(|| {
            act(&mut UntilTheEnd::new(system, &work, end), backup);
        }));
        if let Err(reason) = &ended {
            assert!(reason.is::<Ended>(), "change {at}: a test of the machine");
            assert!(system.said(text::NOTHING_MORE_IS_BEGUN));
            assert_eq!(system.kept.last(), system.said.last(), "in the log");
        }
        work.closing()
    }

    #[test]
    fn once_the_end_has_begun_only_the_sound_is_started() {
        let microphone = microphone();
        // On a machine without Deinklang, over an older one that comes back,
        // over one that stays, and a removal.
        for (there, broken, removes) in [
            (false, false, false),
            (false, true, false),
            (true, true, false),
            (true, false, false),
            (true, false, true),
        ] {
            for at in 1.. {
                let when = format!("there: {there}, broken: {broken}, {removes}, change {at}");
                let scratch = Scratch::new();
                let backup = scratch.file();
                let working = [(Slot::PreMix, EVERY_STREAM)];
                let mut system = FakeSystem::new(vendor_machine(), &working);
                let original = system.registry.contents();
                if there {
                    assert!(installed(&mut system, &backup, &request(&microphone)));
                    system.carries += 1;
                }
                if broken {
                    system.broken.push(system.carries);
                }
                system.fresh();
                let act = |system: &mut dyn System, backup: &Path| {
                    if removes {
                        uninstall(system, backup);
                    } else {
                        install(system, backup, &request(&microphone));
                    }
                };
                if !act_until(&mut system, at, act, &backup) {
                    assert!(at > 10, "{when}: too few changes to have tried much");
                    break;
                }
                assert_eq!(system.after_the_end, Vec::<String>::new(), "{when}");
                assert!(system.audio_running, "{when}");
                system.assert_no_dangling_effect(&when);

                // And the next setup puts it right.
                system.closes_at = None;
                system.work = Rc::default();
                assert!(removed(&mut system, &backup), "{when}");
                assert_eq!(system.registry.contents(), original, "{when}");
                assert!(system.libraries.is_empty(), "{when}");
                assert!(system.blocks.is_empty(), "{when}");
                assert!(!backup.exists(), "{when}");
            }
        }
    }

    /// A machine on which the session is ending, still without sound.
    fn ending() -> FakeSystem {
        let mut system = FakeSystem::new(vendor_machine(), &[]);
        system.let_the_end_begin();
        system.audio_running = false;
        system
    }

    /// Whether `act` came back, and did not wait for the end of the program.
    fn comes_back(system: &mut FakeSystem, act: fn(&mut dyn System)) -> bool {
        let work = system.work.clone();
        let ended = catch_unwind(AssertUnwindSafe(|| {
            act(&mut UntilTheEnd::new(system, &work, end));
        }));
        ended
            .map_err(|reason| assert!(reason.is::<Ended>()))
            .is_ok()
    }

    #[test]
    fn whether_the_sound_runs_is_asked_of_the_machine() {
        let mut system = FakeSystem::new(vendor_machine(), &[]);
        for runs in [true, false] {
            system.audio_running = runs;
            let work = system.work.clone();
            let mut until = UntilTheEnd::new(&mut system, &work, end);
            assert_eq!((until.audio_runs(), until.audio_is_down()), (runs, !runs));
        }
    }

    #[test]
    fn once_the_end_has_begun_no_change_and_no_recording_reaches_the_machine() {
        type Act = fn(&mut dyn System);
        let acts: [(&str, Act); 14] = [
            ("set", |system| {
                let _ = system.set("key", "name", &Value::dword(1));
            }),
            ("delete value", |system| {
                let _ = system.delete_value("key", "name");
            }),
            ("create key", |system| {
                let _ = system.create_key("key");
            }),
            ("delete key", |system| {
                let _ = system.delete_key("key");
            }),
            ("flush", |system| {
                let _ = system.flush();
            }),
            ("stop audio", |system| {
                let _ = system.stop_audio();
            }),
            ("wait a moment", |system| system.wait_a_moment()),
            ("install library", |system| {
                let _ = system.install_library();
            }),
            ("remove libraries", |system| {
                let _ = system.remove_libraries(None);
            }),
            ("prepare block", |system| {
                let control = Control {
                    mode: Mode::Probe,
                    original: false,
                    settings: chain_settings(None).unwrap(),
                };
                let _ = system.prepare_block(&control);
            }),
            ("remove blocks", |system| {
                let _ = system.remove_blocks(None);
            }),
            ("wait for the microphone", |system| {
                let _ = system.wait_for_microphone(&microphone().id);
            }),
            ("record", |system| {
                let _ = system.try_microphone(&microphone().id, StreamMode::Default);
            }),
            ("self-test", |system| {
                let _ = system.self_test(&microphone().id, "block");
            }),
        ];
        for (what, act) in acts {
            let mut system = ending();
            assert!(!comes_back(&mut system, act), "{what} came back");
            assert_eq!(system.after_the_end, Vec::<String>::new(), "{what}");
            assert_eq!(system.said, [text::NOTHING_MORE_IS_BEGUN], "{what}");
        }
    }

    #[test]
    fn once_the_end_has_begun_the_sound_may_still_be_started() {
        let mut system = ending();
        assert!(comes_back(&mut system, |system| {
            system.start_audio().unwrap();
        }));
        assert!(system.audio_running);
        assert!(system.said.is_empty());
    }

    #[test]
    fn a_stop_during_which_the_end_begins_is_the_last_step() {
        let mut system = FakeSystem::new(vendor_machine(), &[]);
        system.closes_at = Some(1);
        assert!(!comes_back(&mut system, |system| {
            let _ = system.stop_audio();
        }));
        assert_eq!(system.steps, ["stop audio"]);
        assert_eq!(system.kept, [text::NOTHING_MORE_IS_BEGUN]);
    }

    #[test]
    fn the_program_does_not_end_itself_while_the_sound_is_on_its_way() {
        let work = Work::new();
        work.begin_stop(AUDIO).unwrap();
        let sound = AtomicBool::new(false);
        let (tell, begun) = channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                work.answer(ConsoleEvent::Closing, || {
                    tell.send(()).unwrap();
                    // The service takes its time to stop.
                    std::thread::sleep(Duration::from_millis(200));
                    sound.store(true, Ordering::SeqCst);
                })
            });
            begun.recv().unwrap();
            let mut system = FakeSystem::new(vendor_machine(), &[]);
            let ended = catch_unwind(AssertUnwindSafe(|| {
                let _ = UntilTheEnd::new(&mut system, &work, end).flush();
            }));
            assert!(ended.unwrap_err().is::<Ended>());
            assert!(sound.load(Ordering::SeqCst), "ended too early");
        });
    }

    #[test]
    fn until_the_end_begins_nothing_is_different() {
        let microphone = microphone();
        let mut machines = [(); 2].map(|()| {
            let working = [(Slot::PreMix, EVERY_STREAM)];
            FakeSystem::new(vendor_machine(), &working)
        });
        let backups = [Scratch::new(), Scratch::new()];
        let [plain, guarded] = &mut machines;
        plain.unseen = true;
        guarded.unseen = true;
        let work = Work::new();
        for asked in ["install", "again", "uninstall"] {
            let act = |system: &mut dyn System, scratch: &Scratch| match asked {
                "uninstall" => uninstall(system, &scratch.file()),
                _ => install(system, &scratch.file(), &request(&microphone)),
            };
            let expected = act(plain, &backups[0]);
            let outcome = act(&mut UntilTheEnd::new(guarded, &work, end), &backups[1]);
            assert_eq!(outcome, expected);
            assert_eq!(guarded.steps, plain.steps);
            assert_eq!(guarded.said, plain.said);
            assert_eq!(guarded.stages, plain.stages);
            assert_eq!(guarded.registry.contents(), plain.registry.contents());
        }
    }
}
