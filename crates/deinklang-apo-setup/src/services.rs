//! Stopping and starting the Windows audio services: the order of things,
//! which runs and is tested everywhere. Talking to the service manager is
//! `crate::win::services`.
//!
//! The audio engine reads a microphone's effects when it builds the
//! endpoint, so changes take effect when the two services behind it start
//! anew: `AudioEndpointBuilder` and `Audiosrv`, which depends on it (the
//! names are those of `sc query`). A service only stops once everything
//! that depends on it has stopped, which on some machines includes
//! services of the sound card's maker; those are stopped as well and
//! started again afterwards.
//!
//! Without the two audio services the machine has no sound, so getting
//! them back comes before everything else: a service of the sound card's
//! maker that does not start again is reported, not treated as a failure,
//! and a console window that is closed half-way still starts them
//! ([`Work::answer`]).

use std::io;
use std::sync::atomic::{AtomicU16, Ordering};

/// The service that builds the endpoints, and the audio service proper.
pub const BUILDER: &str = "AudioEndpointBuilder";
pub const AUDIO: &str = "Audiosrv";

/// Whether the machine has sound, by its two audio services.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Runs,
    Stopped,
    /// At least one of them is about to start or to stop.
    Changing,
}

impl Sound {
    /// What follows from the two services, each of which runs, or does not,
    /// or is on its way to either (none).
    pub fn of(services: [Option<bool>; 2]) -> Self {
        match services {
            [Some(true), Some(true)] => Self::Runs,
            [Some(_), Some(_)] => Self::Stopped,
            _ => Self::Changing,
        }
    }
}

/// The service manager, as far as stopping and starting needs it.
pub trait Manager {
    fn is_stopped(&mut self, name: &str) -> io::Result<bool>;

    /// The running services that depend on this one.
    fn active_dependents(&mut self, name: &str) -> io::Result<Vec<String>>;

    /// Stops a service that nothing running depends on, and waits for it.
    fn stop(&mut self, name: &str) -> io::Result<()>;

    /// Starts a service and waits for it; one that runs is not an error.
    fn start(&mut self, name: &str) -> io::Result<()>;
}

fn stop(manager: &mut dyn Manager, name: &str, stopped: &mut Vec<String>) -> io::Result<()> {
    if manager.is_stopped(name)? {
        return Ok(());
    }
    for dependent in manager.active_dependents(name)? {
        stop(manager, &dependent, stopped)?;
    }
    manager.stop(name)?;
    if !stopped.iter().any(|known| known == name) {
        stopped.push(name.to_owned());
    }
    Ok(())
}

/// The audio services, and what was stopped along with them.
#[derive(Debug, Default)]
pub struct AudioServices {
    /// The services this stopped and has not started again, in the order
    /// they stopped.
    stopped: Vec<String>,
    down: bool,
}

impl AudioServices {
    /// Stops both services and what depends on them. Returns the names of
    /// the services that were running and are stopped now.
    pub fn stop(&mut self, manager: &mut dyn Manager) -> io::Result<Vec<String>> {
        self.down = true;
        let before = self.stopped.len();
        stop(manager, BUILDER, &mut self.stopped)?;
        // Stops with the builder as one of its dependents, unless the
        // dependency is not there for some reason.
        stop(manager, AUDIO, &mut self.stopped)?;
        Ok(self.stopped[before..].to_vec())
    }

    /// Whether the audio services were to be stopped and have not been
    /// started since, so that the machine may be without sound.
    pub fn down(&self) -> bool {
        self.down
    }

    /// Starts both services, and then whatever `stop` stopped with them.
    ///
    /// Fails only if one of the two audio services does not start; what
    /// was stopped is remembered then, for the next try. Any other
    /// service that does not start is returned by name with the reason,
    /// and stays remembered as well.
    pub fn start(&mut self, manager: &mut dyn Manager) -> io::Result<Vec<String>> {
        manager.start(BUILDER)?;
        manager.start(AUDIO)?;
        self.down = false;
        let mut failures = Vec::new();
        let mut waiting = Vec::new();
        // The other way round: what stopped last was depended on.
        for name in std::mem::take(&mut self.stopped).into_iter().rev() {
            if name == BUILDER || name == AUDIO {
                continue;
            }
            if let Err(error) = manager.start(&name) {
                failures.push(format!("{name}: {error}"));
                waiting.push(name);
            }
        }
        waiting.reverse();
        self.stopped = waiting;
        Ok(failures)
    }
}

/// What can happen to the console window the setup runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleEvent {
    /// Ctrl-C or Ctrl-Break: somebody wants the program to stop.
    Interrupt,
    /// The window is closed, the user logs off or the machine shuts down:
    /// the program is ended within seconds, whatever it is doing. A setup
    /// that works for the window learns of the last two in another way
    /// (`crate::win::session`), and treats them the same.
    Closing,
}

/// Reads the number Windows passes to a console control handler
/// (`CTRL_C_EVENT` 0, `CTRL_BREAK_EVENT` 1, `CTRL_CLOSE_EVENT` 2,
/// `CTRL_LOGOFF_EVENT` 5, `CTRL_SHUTDOWN_EVENT` 6; Learn, "HandlerRoutine
/// callback function").
pub fn console_event(code: u32) -> Option<ConsoleEvent> {
    match code {
        0 | 1 => Some(ConsoleEvent::Interrupt),
        2 | 5 | 6 => Some(ConsoleEvent::Closing),
        _ => None,
    }
}

/// What the program does about a [`ConsoleEvent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Go on working and tell the user why.
    GoOn,
    /// End now, with this exit code.
    End(u8),
    /// Let Windows end the program, with a code of Windows' own.
    LetGo,
}

/// Whether the work is done, and with which exit code. The console's events
/// arrive on a thread of their own and are answered by this.
///
/// It matters beyond this program: when Windows ends one because its window
/// was closed, the exit code is Windows' own, and whoever waits for the
/// setup would read "ended before it was done". That is true while the
/// setup works, and wrong once it only waits for somebody to close the
/// window, whichever way they do it.
#[derive(Debug)]
pub struct Work(AtomicU16);

impl Work {
    /// No exit code, which has eight bits.
    const NOT_DONE: u16 = u16::MAX;

    pub const fn new() -> Self {
        Self(AtomicU16::new(Self::NOT_DONE))
    }

    /// The machine is not touched any more; `code` says what came of it.
    pub fn done(&self, code: u8) {
        self.0.store(code.into(), Ordering::SeqCst);
    }

    fn code(&self) -> Option<u8> {
        u8::try_from(self.0.load(Ordering::SeqCst)).ok()
    }

    /// Whether the user may log off without waiting for this program.
    pub fn may_go(&self) -> bool {
        self.code().is_some()
    }

    /// While the machine is being changed, an interrupt is not obeyed: the
    /// audio services may be stopped and the registry half-way, and the
    /// work ends by itself within a minute or two. Closing cannot be
    /// refused; `rescue` starts the audio services before the program goes,
    /// and the backup lets `uninstall` put the rest back. Afterwards there
    /// is nothing left to protect but the exit code.
    pub fn answer(&self, event: ConsoleEvent, rescue: impl FnOnce()) -> Answer {
        if let Some(code) = self.code() {
            return Answer::End(code);
        }
        match event {
            ConsoleEvent::Interrupt => Answer::GoOn,
            ConsoleEvent::Closing => {
                rescue();
                // That takes seconds, in which the work may have ended.
                self.code().map_or(Answer::LetGo, Answer::End)
            }
        }
    }
}

impl Default for Work {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A service manager in memory: which services run, what depends on
    /// what, and which refuse to start.
    #[derive(Default)]
    struct Fake {
        running: Vec<&'static str>,
        /// A service and the services that depend on it.
        dependents: Vec<(&'static str, Vec<&'static str>)>,
        stubborn: Vec<&'static str>,
        /// What was asked for, in order.
        log: Vec<String>,
    }

    impl Fake {
        /// The two audio services, a service of the sound card's maker
        /// that depends on the audio service, and one that depends on
        /// that.
        fn typical() -> Self {
            Self {
                running: vec![BUILDER, AUDIO, "VendorAudio", "VendorPanel", "Unrelated"],
                dependents: vec![
                    (BUILDER, vec![AUDIO]),
                    (AUDIO, vec!["VendorAudio"]),
                    ("VendorAudio", vec!["VendorPanel"]),
                ],
                ..Self::default()
            }
        }
    }

    impl Manager for Fake {
        fn is_stopped(&mut self, name: &str) -> io::Result<bool> {
            Ok(!self.running.contains(&name))
        }

        fn active_dependents(&mut self, name: &str) -> io::Result<Vec<String>> {
            Ok(self
                .dependents
                .iter()
                .filter(|(service, _)| *service == name)
                .flat_map(|(_, dependents)| dependents)
                .filter(|dependent| self.running.contains(dependent))
                .map(|dependent| (*dependent).to_owned())
                .collect())
        }

        fn stop(&mut self, name: &str) -> io::Result<()> {
            assert!(
                self.active_dependents(name)?.is_empty(),
                "{name} is still depended on"
            );
            self.running.retain(|running| *running != name);
            self.log.push(format!("stop {name}"));
            Ok(())
        }

        fn start(&mut self, name: &str) -> io::Result<()> {
            if self.stubborn.contains(&name) {
                self.log.push(format!("start {name} (fails)"));
                return Err(io::Error::other("did not start within 30s"));
            }
            // Windows would try to start what the service depends on, and
            // fail the same way if that does not start.
            let needs = self
                .dependents
                .iter()
                .find(|(_, dependents)| dependents.contains(&name));
            if let Some((service, _)) = needs
                && !self.running.contains(service)
            {
                self.log.push(format!("start {name} (fails)"));
                return Err(io::Error::other(format!("{service} does not run")));
            }
            if !self.running.contains(&name) {
                let known = [BUILDER, AUDIO, "VendorAudio", "VendorPanel", "Mixer"];
                self.running
                    .push(known.into_iter().find(|known| *known == name).unwrap());
            }
            self.log.push(format!("start {name}"));
            Ok(())
        }
    }

    #[test]
    fn services_stop_dependents_first_and_start_in_reverse() {
        let mut manager = Fake::typical();
        let mut services = AudioServices::default();
        assert_eq!(
            services.stop(&mut manager).unwrap(),
            ["VendorPanel", "VendorAudio", AUDIO, BUILDER]
        );
        assert_eq!(manager.running, ["Unrelated"]);

        assert_eq!(services.start(&mut manager).unwrap(), Vec::<String>::new());
        assert_eq!(
            manager.log[4..],
            [
                format!("start {BUILDER}"),
                format!("start {AUDIO}"),
                "start VendorAudio".to_owned(),
                "start VendorPanel".to_owned(),
            ]
        );
        let mut running = manager.running.clone();
        running.sort_unstable();
        let mut expected = Fake::typical().running;
        expected.sort_unstable();
        assert_eq!(running, expected);

        // Nothing is remembered: a second start only looks after the two.
        manager.log.clear();
        services.start(&mut manager).unwrap();
        assert_eq!(manager.log.len(), 2);
    }

    #[test]
    fn what_is_stopped_already_is_neither_stopped_nor_started() {
        let mut manager = Fake::typical();
        manager.running = vec![BUILDER, AUDIO];
        let mut services = AudioServices::default();
        assert_eq!(services.stop(&mut manager).unwrap(), [AUDIO, BUILDER]);
        // Stopping twice in a row (a slot that did not load, then the
        // next) finds nothing to do and forgets nothing.
        assert_eq!(services.stop(&mut manager).unwrap(), Vec::<String>::new());
        services.start(&mut manager).unwrap();
        assert_eq!(
            manager.log,
            [
                format!("stop {AUDIO}"),
                format!("stop {BUILDER}"),
                format!("start {BUILDER}"),
                format!("start {AUDIO}"),
            ]
        );
    }

    #[test]
    fn a_service_that_came_back_by_itself_is_remembered_once() {
        let mut manager = Fake::typical();
        let mut services = AudioServices::default();
        services.stop(&mut manager).unwrap();
        // Something asked for sound in between, and Windows started the
        // services for it.
        manager.running.extend([BUILDER, AUDIO, "VendorAudio"]);
        assert_eq!(
            services.stop(&mut manager).unwrap(),
            Vec::<String>::new(),
            "nothing that was not known as stopped already"
        );
        assert_eq!(manager.running, ["Unrelated"]);

        manager.log.clear();
        assert!(services.start(&mut manager).unwrap().is_empty());
        assert_eq!(
            manager.log,
            [
                format!("start {BUILDER}"),
                format!("start {AUDIO}"),
                "start VendorAudio".to_owned(),
                "start VendorPanel".to_owned(),
            ]
        );
    }

    #[test]
    fn a_dependent_that_does_not_come_back_does_not_keep_the_others_down() {
        let mut manager = Fake::typical();
        let mut services = AudioServices::default();
        services.stop(&mut manager).unwrap();

        manager.stubborn = vec!["VendorAudio"];
        let failures = services.start(&mut manager).unwrap();
        assert_eq!(
            failures,
            [
                "VendorAudio: did not start within 30s",
                "VendorPanel: VendorAudio does not run",
            ]
        );
        // The audio services run, and the one after the failure was tried.
        assert!(manager.running.contains(&BUILDER));
        assert!(manager.running.contains(&AUDIO));

        // Both are remembered, and started with the next try, in order.
        manager.stubborn.clear();
        manager.log.clear();
        assert!(services.start(&mut manager).unwrap().is_empty());
        assert_eq!(
            manager.log,
            [
                format!("start {BUILDER}"),
                format!("start {AUDIO}"),
                "start VendorAudio".to_owned(),
                "start VendorPanel".to_owned(),
            ]
        );
    }

    #[test]
    fn a_dependent_that_starts_does_not_wait_for_one_that_does_not() {
        let mut manager = Fake::typical();
        manager.running.push("Mixer");
        manager.dependents[1].1.push("Mixer");
        let mut services = AudioServices::default();
        services.stop(&mut manager).unwrap();

        manager.stubborn = vec!["Mixer"];
        let failures = services.start(&mut manager).unwrap();
        assert_eq!(failures, ["Mixer: did not start within 30s"]);
        assert!(manager.running.contains(&"VendorAudio"));
        assert!(manager.running.contains(&"VendorPanel"));
    }

    #[test]
    fn an_audio_service_that_does_not_start_is_an_error_and_nothing_is_forgotten() {
        for stubborn in [BUILDER, AUDIO] {
            let mut manager = Fake::typical();
            let mut services = AudioServices::default();
            services.stop(&mut manager).unwrap();
            assert!(services.down());
            manager.stubborn = vec![stubborn];
            assert!(services.start(&mut manager).is_err());
            assert!(services.down());
            assert!(!manager.running.contains(&"VendorAudio"));

            manager.stubborn.clear();
            assert!(services.start(&mut manager).unwrap().is_empty());
            assert!(!services.down());
            assert!(manager.running.contains(&"VendorAudio"));
            assert!(manager.running.contains(&"VendorPanel"));
        }
    }

    #[test]
    fn a_closing_window_is_told_from_an_interrupt() {
        assert_eq!(console_event(0), Some(ConsoleEvent::Interrupt));
        assert_eq!(console_event(1), Some(ConsoleEvent::Interrupt));
        for closing in [2, 5, 6] {
            assert_eq!(console_event(closing), Some(ConsoleEvent::Closing));
        }
        for unknown in [3, 4, 7, u32::MAX] {
            assert_eq!(console_event(unknown), None);
        }
    }

    /// What is done about an event, and whether the sound was started.
    fn answered(work: &Work, event: ConsoleEvent) -> (Answer, bool) {
        let mut rescued = false;
        let answer = work.answer(event, || rescued = true);
        (answer, rescued)
    }

    #[test]
    fn a_window_closed_while_the_setup_works_starts_the_sound_and_leaves_no_result() {
        let work = Work::default();
        let interrupted = answered(&work, ConsoleEvent::Interrupt);
        assert_eq!(interrupted, (Answer::GoOn, false));
        let closed = answered(&work, ConsoleEvent::Closing);
        assert_eq!(closed, (Answer::LetGo, true));
    }

    #[test]
    fn logging_off_waits_for_the_work_and_not_for_a_setup_that_is_done() {
        let work = Work::new();
        assert!(!work.may_go());
        work.done(0);
        assert!(work.may_go());
    }

    #[test]
    fn there_is_sound_only_if_both_services_run() {
        let (up, down, on_its_way) = (Some(true), Some(false), None);
        assert_eq!(Sound::of([up, up]), Sound::Runs);
        for services in [[up, down], [down, up], [down, down]] {
            assert_eq!(Sound::of(services), Sound::Stopped);
        }
        for services in [[on_its_way, down], [up, on_its_way]] {
            assert_eq!(Sound::of(services), Sound::Changing);
        }
    }

    #[test]
    fn a_finished_window_can_be_closed_in_any_way_and_the_result_stays() {
        for code in [0, 3, 20, u8::MAX] {
            let work = Work::new();
            work.done(code);
            for event in [ConsoleEvent::Interrupt, ConsoleEvent::Closing] {
                assert_eq!(answered(&work, event), (Answer::End(code), false));
            }
        }
    }

    #[test]
    fn work_that_ends_while_the_window_closes_still_says_what_came_of_it() {
        let work = Work::new();
        let answer = work.answer(ConsoleEvent::Closing, || work.done(7));
        assert_eq!(answer, Answer::End(7));
    }
}
