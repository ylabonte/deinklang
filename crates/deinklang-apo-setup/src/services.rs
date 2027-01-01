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
//! and a console window that is closed half-way, or the end of the session,
//! still starts them ([`Work::answer`]). That happens on a thread of its own
//! while a stop that was just asked for may not have shown yet: until it has,
//! a service that says it runs is not believed ([`Work::rescue`]).

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::time::Duration;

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

/// What a service says of itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Stopped,
    Starting,
    /// Also for a while after it was asked to stop, until it takes that up.
    Running,
    Stopping,
}

/// What came of asking a service to stop.
#[derive(Debug)]
pub enum Asked {
    /// It stops, or did so already.
    Taken,
    /// Not now, for this reason: look at it again, and ask again if it runs.
    /// Windows says that it is not running, or cannot take the request at the
    /// moment, or that something that depends on it runs.
    NotYet(io::Error),
    /// It takes no stop, for this reason. That is final if it runs, and means
    /// nothing if it was starting.
    Refused(io::Error),
}

/// The service manager, as far as stopping and starting needs it.
pub trait Manager {
    fn state(&mut self, name: &str) -> io::Result<State>;

    /// The running services that depend on this one.
    fn active_dependents(&mut self, name: &str) -> io::Result<Vec<String>>;

    /// Asks a service that nothing running depends on to stop, without
    /// waiting for it.
    fn request_stop(&mut self, name: &str) -> io::Result<Asked>;

    /// Starts a service and waits for it; one that runs is not an error.
    fn start(&mut self, name: &str) -> io::Result<()>;

    /// Asks a service to start, and what it depends on, without waiting for
    /// it. Returns whether it had to be started: false if it was there
    /// already, even if only on its way down.
    fn request_start(&mut self, name: &str) -> io::Result<bool>;

    /// Waits a moment before the next look.
    fn pause(&mut self, time: Duration);

    /// The time on a clock that only goes forward. It counts the requests too,
    /// which can take many seconds.
    fn now(&self) -> Duration;
}

/// How long a service gets to stop or to start.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// How long to wait between two looks at a service that is to stop or to start.
pub const NEXT_LOOK: Duration = Duration::from_millis(100);

fn being_closed() -> io::Error {
    io::Error::other("the program is being closed")
}

/// Stops a service and what depends on it, and waits until it is down. What is
/// to be done is decided anew at each look, because another program can start the
/// service at any moment: before this asks, while it does, and right after the
/// service has stopped, which this then does not get to see.
///
/// Seen on Windows 11, with a program that started the services a few
/// milliseconds after this one had stopped them: `Audiosrv` was starting for
/// about 25 ms and the builder for 12 ms, and the builder ran before `Audiosrv`
/// began to. A stop asked for in that time was answered with
/// `ERROR_INVALID_SERVICE_CONTROL` (1052), and once, in the first millisecond,
/// with `ERROR_SERVICE_NOT_ACTIVE` (1062), although the service went on to run.
/// That Windows answers with `ERROR_SERVICE_CANNOT_ACCEPT_CTRL` (1061) then is
/// only documented (Learn, "ControlService function"), and never came.
///
/// So one that is starting is not asked, one that runs is asked at every look,
/// and only if it refuses twice in a row while it says that it runs, and has not
/// taken a stop before, it is believed.
///
/// Once [`PATIENCE`] is over, the service is given up at the next look. That can
/// be later than that: a request that Windows has not answered is not cut short,
/// and what depends on the service has as long for itself. The time that takes
/// counts for the service too, but for the first time, before it was asked.
///
/// It is not waited for once the last moments of the program have begun: the
/// other thread starts the service again as soon as it is down.
fn stop(
    manager: &mut dyn Manager,
    work: &Work,
    name: &str,
    stopped: &mut Vec<String>,
) -> io::Result<()> {
    let mut since = manager.now();
    let mut first = true;
    let mut taken = false;
    let mut refused_before = false;
    // What Windows said last when it did not take a stop.
    let mut answer = None;
    loop {
        let state = manager.state(name)?;
        let mut refused = false;
        match state {
            State::Stopped => break,
            // Whatever it was asked before is over.
            State::Starting => {
                work.has_stopped(name);
                taken = false;
            }
            State::Stopping => {}
            State::Running => {
                for dependent in manager.active_dependents(name)? {
                    stop(manager, work, &dependent, stopped)?;
                }
                if first {
                    since = manager.now();
                }
                let before = work.begin_stop(name)?;
                // After an error nobody knows whether the service still takes
                // it up, so the note stays.
                match manager.request_stop(name)? {
                    Asked::Taken => {
                        taken = true;
                        answer = None;
                    }
                    Asked::NotYet(error) => {
                        work.was_not_taken(name, before);
                        answer = Some(error);
                    }
                    Asked::Refused(error) => {
                        work.was_not_taken(name, before);
                        // One that took a stop before may say for a while
                        // that it runs, and need not take another.
                        refused = !taken && !before;
                        if refused && refused_before {
                            return Err(error);
                        }
                        answer = Some(error);
                    }
                }
            }
        }
        first = false;
        refused_before = refused;
        // Seen down once is enough: a service that comes back again and again
        // would keep this here for ever. The setup looks again after its last
        // change whether they are down, and a start after that does no harm.
        if manager.state(name)? == State::Stopped {
            break;
        }
        if work.closing() {
            return Err(being_closed());
        }
        if manager.now().saturating_sub(since) >= PATIENCE {
            let what = match state {
                State::Starting => "was still starting after",
                _ if taken => "did not stop within",
                _ => "could not be stopped within",
            };
            let answer = answer.map_or_else(String::new, |it| format!("; the last answer: {it}"));
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("service {name} {what} {PATIENCE:?}{answer}"),
            ));
        }
        manager.pause(NEXT_LOOK);
    }
    // Perhaps only now, after a stop that was given up waiting for.
    work.has_stopped(name);
    // One that was down from the start was not stopped by this.
    if !first && !stopped.iter().any(|known| known == name) {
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
    /// the services that were running and are stopped now. Stops nothing
    /// more once the last moments of the program have begun (`work`).
    pub fn stop(&mut self, manager: &mut dyn Manager, work: &Work) -> io::Result<Vec<String>> {
        self.down = true;
        let mut stopped = Vec::new();
        // The audio service stops with the builder as one of its dependents,
        // unless the dependency is not there for some reason.
        let came_to = [BUILDER, AUDIO]
            .into_iter()
            .try_for_each(|name| stop(manager, work, name, &mut stopped));
        // One that came back by itself is known already.
        for name in &stopped {
            if !self.stopped.contains(name) {
                self.stopped.push(name.clone());
            }
        }
        came_to.map(|()| stopped)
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

/// How long to wait between two looks at the services in the last moments of
/// the program. Windows was seen to leave it one second there, so the sound is
/// asked for as soon as it can come.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// How often to look. That makes thirty seconds, as long as a service gets to
/// stop ([`PATIENCE`]). Windows was seen to leave the program five at most. If
/// the session goes on after all, the program's other thread waits as long
/// before it ends the program ([`Work::wait_for_the_rescue`]).
const LOOKS: u32 = 1500;

/// Whether the work is done, and with which exit code, and what the two
/// threads of the program have to know of each other when it is ended early.
/// The console's events, and the end of the session, arrive on a thread of
/// their own and are answered by this.
///
/// It matters beyond this program: when Windows ends one because its window
/// was closed, the exit code is Windows' own, and whoever waits for the
/// setup would read "ended before it was done". That is true while the
/// setup works, and wrong once it only waits for somebody to close the
/// window, whichever way they do it.
#[derive(Debug)]
pub struct Work {
    code: AtomicU16,
    /// The console window is closing or the session ends.
    closing: AtomicBool,
    /// What there was to do for the sound then is done, or was given up.
    rescue_over: AtomicBool,
    /// This program has asked a service to stop. Before that, services that do
    /// not run are not its doing, and not its business.
    stopped_something: AtomicBool,
    /// Whether the builder, and the audio service, were asked to stop and were
    /// not seen to do so yet.
    stopping: [AtomicBool; 2],
}

impl Work {
    /// No exit code, which has eight bits.
    const NOT_DONE: u16 = u16::MAX;

    pub const fn new() -> Self {
        Self {
            code: AtomicU16::new(Self::NOT_DONE),
            closing: AtomicBool::new(false),
            rescue_over: AtomicBool::new(false),
            stopped_something: AtomicBool::new(false),
            stopping: [AtomicBool::new(false), AtomicBool::new(false)],
        }
    }

    /// The machine is not touched any more; `code` says what came of it.
    /// Returns whether the program may end now. If not, its last moments have
    /// begun: the other thread is getting the sound going, and would be ended
    /// with the program before it is through.
    #[must_use]
    pub fn done(&self, code: u8) -> bool {
        self.code.store(code.into(), Ordering::SeqCst);
        !self.closing()
    }

    pub fn code(&self) -> Option<u8> {
        u8::try_from(self.code.load(Ordering::SeqCst)).ok()
    }

    /// Whether the last moments of the program have begun: nothing is to be
    /// begun any more but starting the sound ([`crate::ending`]).
    pub fn closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    /// The note about one of the two audio services.
    fn stopping(&self, name: &str) -> Option<&AtomicBool> {
        let [builder, audio] = &self.stopping;
        match name {
            BUILDER => Some(builder),
            AUDIO => Some(audio),
            _ => None,
        }
    }

    /// Notes that a service has done what it was asked to.
    fn has_stopped(&self, name: &str) {
        if let Some(stopping) = self.stopping(name) {
            stopping.store(false, Ordering::SeqCst);
        }
    }

    /// Notes that a service is about to be asked to stop, unless the last
    /// moments have begun. The note comes first: so either this sees that they
    /// have, or the thread that starts the sound sees the note. Returns whether
    /// there was one from an earlier stop.
    pub(crate) fn begin_stop(&self, name: &str) -> io::Result<bool> {
        self.stopped_something.store(true, Ordering::SeqCst);
        let stopping = self.stopping(name);
        let before = stopping.map(|stopping| (stopping, stopping.swap(true, Ordering::SeqCst)));
        if self.closing() {
            if let Some((stopping, before)) = before {
                stopping.store(before, Ordering::SeqCst);
            }
            return Err(being_closed());
        }
        Ok(before.is_some_and(|(_, before)| before))
    }

    /// Takes the note back if the service certainly did not take the stop, but
    /// for one that was there `before`.
    fn was_not_taken(&self, name: &str, before: bool) {
        if let Some(stopping) = self.stopping(name) {
            stopping.store(before, Ordering::SeqCst);
        }
    }

    /// Whether this service will run without further ado. One that was asked
    /// to stop goes on saying that it runs until it takes that up. So it is
    /// believed only once it was seen on its way down, or was not asked.
    fn comes(&self, name: &str, state: State) -> bool {
        match state {
            State::Running | State::Starting => self
                .stopping(name)
                .is_none_or(|stopping| !stopping.load(Ordering::SeqCst)),
            State::Stopped | State::Stopping => {
                self.has_stopped(name);
                false
            }
        }
    }

    /// Gets the audio services going again in the last moments of the program:
    /// asks for them, again and again while one is still on its way down, until
    /// both come or Windows ends the program. Returns whether they come.
    ///
    /// A stop that Windows refused is doubted like any other. That can happen
    /// if the end begins between the note and the request, and this has started
    /// the audio service meanwhile, on which the builder then cannot be stopped.
    /// The sound runs, and this looks on until the program ends. That is accepted:
    /// telling such a refusal from a stop that may still come is not worth it
    /// for a gap of microseconds.
    pub fn rescue(&self, manager: &mut dyn Manager) -> bool {
        for _ in 0..LOOKS {
            // The audio service would bring the builder along, but then nobody
            // would hear whether that one had been down.
            let coming = [BUILDER, AUDIO].map(|name| {
                if matches!(manager.request_start(name), Ok(true)) {
                    // It was down, so the stop is over.
                    self.has_stopped(name);
                }
                let state = manager.state(name);
                state.is_ok_and(|state| self.comes(name, state))
            });
            if coming == [true; 2] {
                return true;
            }
            manager.pause(LOOK_AGAIN);
        }
        false
    }

    /// For the thread that works, once the last moments have begun: waits
    /// until the other one is through with [`Work::rescue`], which would end
    /// with the program. Not longer than that looks for, so that the setup's
    /// lock is released whatever holds it up.
    pub fn wait_for_the_rescue(&self, mut pause: impl FnMut(Duration)) {
        for _ in 0..LOOKS {
            if self.rescue_over.load(Ordering::SeqCst) {
                return;
            }
            pause(LOOK_AGAIN);
        }
    }

    /// Whether the user may log off without waiting for this program.
    pub fn may_go(&self) -> bool {
        self.code().is_some()
    }

    /// While the machine is being changed, an interrupt is not obeyed: the
    /// audio services may be stopped and the registry half-way, and the
    /// work ends by itself, usually within a few minutes. Closing cannot be
    /// refused; `rescue` starts the audio services before the program goes
    /// ([`Work::rescue`]), if it was this program that stopped them, and the
    /// backup lets `uninstall` put the rest back. Afterwards there is nothing
    /// left to protect but the exit code.
    pub fn answer(&self, event: ConsoleEvent, rescue: impl FnOnce()) -> Answer {
        if let Some(code) = self.code() {
            return Answer::End(code);
        }
        match event {
            ConsoleEvent::Interrupt => Answer::GoOn,
            ConsoleEvent::Closing => {
                self.closing.store(true, Ordering::SeqCst);
                if self.stopped_something.load(Ordering::SeqCst) {
                    rescue();
                }
                self.rescue_over.store(true, Ordering::SeqCst);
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
pub(crate) mod tests {
    use super::*;
    use std::rc::Rc;

    /// A service manager in memory: which services run, what depends on
    /// what, which refuse to start, and which take their time to stop.
    #[derive(Default)]
    struct Fake {
        running: Vec<&'static str>,
        /// A service and the services that depend on it.
        dependents: Vec<(&'static str, Vec<&'static str>)>,
        stubborn: Vec<&'static str>,
        /// What was asked for, in order.
        log: Vec<String>,
        work: Rc<Work>,
        /// This service takes its time to stop.
        slow: Option<Slow>,
        /// While it does, the program is closed.
        closes: bool,
        /// What came of the sound then.
        rescued: Option<bool>,
        on_its_way: Option<Slow>,
        /// Asking this service to stop fails.
        refuses: Option<&'static str>,
        /// Services on their way up, one after the other, and how many more
        /// looks each says so. Windows refuses them a stop.
        starting: Vec<(&'static str, u32)>,
        meanwhile: Vec<Meanwhile>,
        /// This one begins to start right after it has stopped, for so many
        /// looks. With none it runs again at the next look.
        comes_back: Option<(&'static str, u32)>,
        /// This one runs and answers so to every stop, but for one that `slow`
        /// has it take.
        takes_none: Option<(&'static str, Answers)>,
        /// One that runs has just not taken a stop.
        not_taken: bool,
        /// How often a service was asked to stop that said it was starting.
        asked_in_vain: usize,
        /// How long Windows takes to answer a request to stop.
        request_takes: Duration,
        /// Runs at every other look, and is down at those between: how often
        /// it was looked at.
        flickers: Option<(&'static str, u32)>,
        /// How long was waited so far, for requests too.
        waited: Duration,
    }

    const AUDIO_SERVICES: [&str; 2] = [BUILDER, AUDIO];

    /// A service that was asked to stop: for how many more looks it says
    /// that it runs, and then that it is stopping.
    #[derive(Clone, Copy)]
    struct Slow {
        name: &'static str,
        runs: u32,
        stops: u32,
    }

    /// What Windows was seen to answer to a stop while a service is starting.
    #[derive(Clone, Copy, Debug)]
    enum Answers {
        /// `ERROR_INVALID_SERVICE_CONTROL`.
        Invalid,
        /// `ERROR_SERVICE_NOT_ACTIVE`, which also stands for the one that is
        /// only documented.
        NotActive,
    }

    /// Right when this service is asked to stop, these begin to start, and it
    /// answers so.
    struct Meanwhile {
        name: &'static str,
        answer: Answers,
        starting: Vec<(&'static str, u32)>,
    }

    fn invalid(name: &str) -> Asked {
        Asked::Refused(io::Error::other(format!(
            "stopping {name}: the control is not valid"
        )))
    }

    impl Answers {
        const ALL: [Self; 2] = [Self::Invalid, Self::NotActive];

        fn about(self, name: &str) -> Asked {
            match self {
                Self::Invalid => invalid(name),
                Self::NotActive => {
                    Asked::NotYet(io::Error::other(format!("stopping {name}: not active")))
                }
            }
        }
    }

    /// What comes of a stop right after another program asked for sound: the
    /// builder runs, and the audio service says for so many looks that it is
    /// starting. For the machine in memory of `install`.
    pub(crate) fn stop_while_starting(looks: u32) -> io::Result<()> {
        let mut manager = Fake::typical();
        manager.running = vec![BUILDER];
        manager.starting = vec![(AUDIO, looks)];
        manager.stop_all(&mut AudioServices::default())?;
        // Or it begins to only when it is asked.
        for answer in Answers::ALL {
            let mut manager = Fake::typical();
            manager.meanwhile = vec![Meanwhile {
                name: AUDIO,
                answer,
                starting: vec![(AUDIO, looks)],
            }];
            manager.stop_all(&mut AudioServices::default())?;
        }
        Ok(())
    }

    impl Fake {
        /// The service has come to rest, and what depends on it with it.
        fn rest(&mut self, name: &str) {
            let dependents = self.active_dependents(name).unwrap();
            self.running.retain(|running| *running != name);
            for dependent in dependents {
                self.rest(&dependent);
            }
        }

        fn is_starting(&self, name: &str) -> bool {
            self.starting
                .first()
                .is_some_and(|(first, _)| *first == name)
        }

        fn stop_all(&mut self, services: &mut AudioServices) -> io::Result<Vec<String>> {
            let work = self.work.clone();
            services.stop(self, &work)
        }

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
        fn state(&mut self, name: &str) -> io::Result<State> {
            if let Some((_, looks)) = self.flickers.as_mut().filter(|it| it.0 == name) {
                *looks += 1;
                assert!(*looks < 100, "{name} is looked at for ever");
                let down = looks.is_multiple_of(2);
                return Ok(if down { State::Stopped } else { State::Running });
            }
            Ok(match self.on_its_way {
                Some(slow) if slow.name == name && slow.runs == 0 => State::Stopping,
                _ if self.is_starting(name) => State::Starting,
                _ if self.running.contains(&name) => State::Running,
                _ => State::Stopped,
            })
        }

        fn active_dependents(&mut self, name: &str) -> io::Result<Vec<String>> {
            Ok(self
                .dependents
                .iter()
                .filter(|(service, _)| *service == name)
                .flat_map(|(_, dependents)| dependents)
                .filter(|it| self.running.contains(it) || self.is_starting(it))
                .map(|dependent| (*dependent).to_owned())
                .collect())
        }

        fn request_stop(&mut self, name: &str) -> io::Result<Asked> {
            self.waited += self.request_takes;
            if self.meanwhile.first().is_some_and(|it| it.name == name) {
                let now = self.meanwhile.remove(0);
                let starting = now.starting;
                let begins = |known: &str| starting.iter().any(|(it, _)| *it == known);
                self.running.retain(|known| !begins(known));
                self.starting = starting;
                self.not_taken = true;
                return Ok(now.answer.about(name));
            }
            if self.is_starting(name) {
                self.asked_in_vain += 1;
                return Ok(invalid(name));
            }
            // Nobody saw what Windows answers then; this is the worse answer.
            if self.on_its_way.is_some_and(|slow| slow.name == name) {
                return Ok(invalid(name));
            }
            assert!(
                self.active_dependents(name)?.is_empty(),
                "{name} is still depended on"
            );
            if self.refuses == Some(name) {
                return Err(io::Error::other("the request timed out"));
            }
            if let Some(slow) = self.slow.take_if(|slow| slow.name == name) {
                self.on_its_way = Some(slow);
                if self.closes {
                    // Windows tells another thread while this one waits.
                    let work = self.work.clone();
                    let mut rescued = None;
                    work.answer(ConsoleEvent::Closing, || rescued = Some(work.rescue(self)));
                    self.rescued = rescued;
                    self.waited = Duration::ZERO;
                }
                return Ok(Asked::Taken);
            }
            if let Some((_, answer)) = self.takes_none.filter(|(known, _)| *known == name) {
                self.not_taken = true;
                return Ok(answer.about(name));
            }
            self.running.retain(|running| *running != name);
            self.log.push(format!("stop {name}"));
            Ok(Asked::Taken)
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

        fn request_start(&mut self, name: &str) -> io::Result<bool> {
            if self.running.contains(&name) {
                return Ok(false);
            }
            if name == AUDIO {
                self.request_start(BUILDER)?;
                if self.state(BUILDER)? != State::Running {
                    return Err(io::Error::other("the builder is stopping"));
                }
            }
            let two = [BUILDER, AUDIO].into_iter();
            self.running.extend(two.filter(|known| *known == name));
            Ok(true)
        }

        fn now(&self) -> Duration {
            self.waited
        }

        fn pause(&mut self, time: Duration) {
            self.waited += time;
            if let Some((name, looks)) = self.starting.first_mut() {
                self.not_taken = false;
                *looks = looks.saturating_sub(1);
                if *looks == 0 {
                    self.running.push(name);
                    self.starting.remove(0);
                }
                return;
            }
            if std::mem::take(&mut self.not_taken) && self.on_its_way.is_none() {
                return;
            }
            let slow = self.on_its_way.as_mut().expect("nothing to wait for");
            let left = if slow.runs > 0 {
                &mut slow.runs
            } else {
                &mut slow.stops
            };
            *left = left.saturating_sub(1);
            if (slow.runs, slow.stops) == (0, 0) {
                let name = slow.name;
                self.on_its_way = None;
                self.rest(name);
                let back = self.comes_back.take_if(|(known, _)| *known == name);
                match back {
                    Some((name, 0)) => self.running.push(name),
                    back => self.starting.extend(back),
                }
            }
        }
    }

    #[test]
    fn services_stop_dependents_first_and_start_in_reverse() {
        let mut manager = Fake::typical();
        let mut services = AudioServices::default();
        assert_eq!(
            manager.stop_all(&mut services).unwrap(),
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
        assert_eq!(manager.stop_all(&mut services).unwrap(), [AUDIO, BUILDER]);
        // Stopping twice in a row (a slot that did not load, then the
        // next) finds nothing to do and forgets nothing.
        assert_eq!(
            manager.stop_all(&mut services).unwrap(),
            Vec::<String>::new()
        );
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
        manager.stop_all(&mut services).unwrap();
        // Something asked for sound in between, and Windows started the
        // services for it.
        manager.running.extend([BUILDER, AUDIO, "VendorAudio"]);
        assert_eq!(
            manager.stop_all(&mut services).unwrap(),
            ["VendorAudio", AUDIO, BUILDER],
            "the log says what was stopped this time"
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
        manager.stop_all(&mut services).unwrap();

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
        manager.stop_all(&mut services).unwrap();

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
            manager.stop_all(&mut services).unwrap();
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

    #[test]
    fn a_service_that_was_asked_to_stop_is_not_believed_that_it_runs() {
        for name in [AUDIO, BUILDER] {
            // It takes the stop up at once, or late, and stops at once, or
            // slowly, the last one after seven seconds.
            let slow = [(0, 1), (1, 0), (3, 0), (3, 3), (0, 40), (40, 5), (0, 350)];
            for (runs, stops) in slow {
                let when = format!("{name} runs for {runs} looks and stops for {stops}");
                let mut manager = Fake::typical();
                manager.slow = Some(Slow { name, runs, stops });
                manager.closes = true;
                let given_up = manager.stop_all(&mut AudioServices::default());
                // The service runs again, so nobody would see it stopped.
                assert_eq!(
                    given_up.unwrap_err().to_string(),
                    being_closed().to_string()
                );
                assert_eq!(manager.waited, Duration::ZERO, "{when}");
                assert_eq!(manager.rescued, Some(true), "{when}");
                assert!(manager.on_its_way.is_none(), "{when}: gone too early");
                for service in [BUILDER, AUDIO] {
                    assert!(manager.running.contains(&service), "{when}: {service}");
                }
            }
        }
    }

    #[test]
    fn a_service_that_does_not_stop_in_time_is_waited_for_until_windows_ends_the_program() {
        let looks_end = LOOK_AGAIN * LOOKS;
        assert!(looks_end >= PATIENCE, "{looks_end:?}");
        // And several times within a small part of the one second that is
        // left after "Sign out anyway".
        assert!(LOOK_AGAIN * 5 <= Duration::from_millis(100));
        for (runs, stops) in [(u32::MAX, 0), (0, u32::MAX)] {
            let mut manager = Fake::typical();
            let name = AUDIO;
            manager.slow = Some(Slow { name, runs, stops });
            manager.closes = true;
            assert!(manager.stop_all(&mut AudioServices::default()).is_err());
            assert_eq!(manager.rescued, Some(false));
            // The thread that asked for the stop does not wait any longer.
            assert_eq!(manager.waited, Duration::ZERO);
        }
    }

    #[test]
    fn a_service_gets_its_time_to_stop_and_not_forever() {
        let name = AUDIO;
        let (runs, stops) = (2, 100);
        let mut manager = Fake::typical();
        manager.slow = Some(Slow { name, runs, stops });
        manager.stop_all(&mut AudioServices::default()).unwrap();
        assert_eq!(manager.running, ["Unrelated"]);
        assert_eq!(manager.waited, NEXT_LOOK * (runs + stops));

        let mut manager = Fake::typical();
        let stops = u32::MAX;
        manager.slow = Some(Slow { name, runs, stops });
        let error = manager.stop_all(&mut AudioServices::default());
        assert_eq!(error.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert_eq!(manager.waited, PATIENCE);
    }

    #[test]
    fn a_service_that_is_starting_is_stopped_once_it_takes_a_stop() {
        // As when another program asks for sound: the builder comes first. Or
        // only the audio service is not there yet.
        for (running, starting, looks) in [
            (vec![], vec![(BUILDER, 3), (AUDIO, 4)], 7),
            (vec![BUILDER], vec![(AUDIO, 4)], 4),
            (vec![], vec![(BUILDER, 300)], 300),
        ] {
            let mut manager = Fake::typical();
            manager.running = running;
            manager.starting = starting;
            let stopped = manager.stop_all(&mut AudioServices::default());
            assert!(stopped.is_ok(), "{stopped:?}");
            assert!(manager.running.is_empty() && manager.starting.is_empty());
            assert_eq!(manager.waited, NEXT_LOOK * looks);
            assert_eq!(manager.asked_in_vain, 0);
        }
    }

    #[test]
    fn a_service_that_begins_to_start_when_it_is_asked_is_asked_again() {
        for answer in Answers::ALL {
            for (asked, starting, looks) in [
                (AUDIO, vec![(AUDIO, 4)], 4),
                // It says that it is starting for less than it takes to look.
                (AUDIO, vec![], 1),
                (BUILDER, vec![], 1),
                // What depends on it came to run, so it cannot stop.
                (BUILDER, vec![(AUDIO, 4)], 5),
                (BUILDER, vec![(BUILDER, 2), (AUDIO, 2)], 4),
            ] {
                let when = format!("{asked}, {answer:?}, {starting:?}");
                let mut manager = Fake::typical();
                manager.running = vec![BUILDER, AUDIO];
                manager.meanwhile = vec![Meanwhile {
                    name: asked,
                    answer,
                    starting,
                }];
                let stopped = manager.stop_all(&mut AudioServices::default());
                let mut stopped = stopped.unwrap_or_else(|error| panic!("{when}: {error}"));
                stopped.sort_unstable();
                assert_eq!(stopped, [BUILDER, AUDIO], "{when}");
                assert!(manager.running.is_empty() && manager.starting.is_empty());
                assert!(manager.waited <= NEXT_LOOK * looks, "{when}");
            }
        }
    }

    #[test]
    fn a_service_that_comes_back_before_it_was_seen_to_be_down_is_asked_again() {
        for name in AUDIO_SERVICES {
            for looks in [0, 1, 4] {
                let mut manager = Fake::typical();
                let (runs, stops) = (1, 2);
                manager.slow = Some(Slow { name, runs, stops });
                manager.comes_back = Some((name, looks));
                manager.stop_all(&mut AudioServices::default()).unwrap();
                assert_eq!(manager.running, ["Unrelated"]);
                assert!(manager.comes_back.is_none() && manager.starting.is_empty());
                assert_eq!(manager.waited, NEXT_LOOK * (runs + stops + looks));
            }
        }
    }

    #[test]
    fn a_service_that_runs_and_takes_no_stop_is_an_error_at_once() {
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            manager.takes_none = Some((name, Answers::Invalid));
            let mut services = AudioServices::default();
            let error = manager.stop_all(&mut services).unwrap_err();
            assert!(error.to_string().contains("not valid"), "{error}");
            assert_eq!(manager.waited, NEXT_LOOK);
            assert!(manager.running.contains(&name));
            assert!(manager.work.comes(name, State::Running), "it was not taken");
            // What had stopped by then is not forgotten.
            services.start(&mut manager).unwrap();
            assert!(manager.running.contains(&"VendorAudio"));
        }
    }

    #[test]
    fn a_service_that_took_a_stop_and_still_runs_is_waited_for_though_it_takes_no_other() {
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            let (runs, stops) = (350, 2);
            manager.slow = Some(Slow { name, runs, stops });
            let mut services = AudioServices::default();
            let error = manager.stop_all(&mut services).unwrap_err();
            assert!(error.to_string().contains("did not stop"), "{error}");
            assert_eq!(manager.waited, PATIENCE);
            // The next one still waits for what the first has asked for.
            manager.stop_all(&mut services).unwrap();
            assert_eq!(manager.waited, NEXT_LOOK * (runs + stops));
        }
    }

    #[test]
    fn a_service_that_came_back_and_takes_no_stop_is_an_error_at_once() {
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            let (runs, stops, looks) = (1, 1, 3);
            manager.slow = Some(Slow { name, runs, stops });
            manager.comes_back = Some((name, looks));
            manager.takes_none = Some((name, Answers::Invalid));
            let error = manager.stop_all(&mut AudioServices::default()).unwrap_err();
            assert!(error.to_string().contains("not valid"), "{error}");
            assert_eq!(manager.waited, NEXT_LOOK * (runs + stops + looks + 1));
            assert!(manager.work.comes(name, State::Running), "the stop is over");
        }
    }

    #[test]
    fn a_service_that_is_never_ready_for_a_stop_is_not_asked_forever() {
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            manager.takes_none = Some((name, Answers::NotActive));
            let error = manager.stop_all(&mut AudioServices::default()).unwrap_err();
            let error = error.to_string();
            assert!(error.contains("could not be stopped within 30s"), "{error}");
            assert!(error.ends_with("not active"), "the last answer: {error}");
            assert_eq!(manager.waited, PATIENCE);
            assert!(manager.work.comes(name, State::Running), "it was not taken");
        }
    }

    #[test]
    fn the_time_that_requests_take_counts() {
        let second = Duration::from_secs(1);
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            // What depends on it is down, so that all requests are its own.
            manager.running = vec![name];
            manager.request_takes = second;
            manager.takes_none = Some((name, Answers::NotActive));
            manager.stop_all(&mut AudioServices::default()).unwrap_err();
            let latest = PATIENCE + second + NEXT_LOOK;
            assert!((PATIENCE..latest).contains(&manager.waited));
        }
    }

    #[test]
    fn the_first_stop_of_what_depends_on_a_service_does_not_shorten_its_time() {
        let mut manager = Fake::typical();
        manager.running = vec![BUILDER];
        manager.starting = vec![(AUDIO, 250)];
        let (name, runs, stops) = (BUILDER, 0, 100);
        manager.slow = Some(Slow { name, runs, stops });
        manager.stop_all(&mut AudioServices::default()).unwrap();
        assert_eq!(manager.waited, NEXT_LOOK * 350);
    }

    #[test]
    fn a_service_that_refuses_now_and_again_is_still_asked() {
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            let answers = [Answers::Invalid, Answers::NotActive, Answers::Invalid];
            let meanwhile = answers.map(|answer| Meanwhile {
                name,
                answer,
                starting: vec![],
            });
            manager.meanwhile = meanwhile.into();
            manager.stop_all(&mut AudioServices::default()).unwrap();
            assert_eq!(manager.running, ["Unrelated"]);
        }
    }

    #[test]
    fn a_service_that_was_seen_to_be_down_is_not_looked_at_for_ever() {
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            manager.flickers = Some((name, 0));
            let stopped = manager.stop_all(&mut AudioServices::default()).unwrap();
            assert!(stopped.iter().any(|known| known == name), "{stopped:?}");
            assert_eq!(manager.waited, Duration::ZERO);
        }
    }

    #[test]
    fn what_comes_back_has_no_time_of_its_own_to_stop() {
        let mut manager = Fake::typical();
        manager.meanwhile = vec![Meanwhile {
            name: BUILDER,
            answer: Answers::NotActive,
            starting: vec![(AUDIO, 200)],
        }];
        manager.takes_none = Some((BUILDER, Answers::NotActive));
        manager.stop_all(&mut AudioServices::default()).unwrap_err();
        assert_eq!(manager.waited, PATIENCE);
    }

    #[test]
    fn a_service_that_never_gets_to_run_is_not_waited_for_forever() {
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            manager.running.clear();
            manager.starting = vec![(name, u32::MAX)];
            let error = manager.stop_all(&mut AudioServices::default()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            assert!(error.to_string().contains("still starting"), "{error}");
            assert_eq!(manager.waited, PATIENCE);
            // It never took a stop, so it is believed that it comes.
            assert!(manager.work.comes(name, State::Starting));
        }
        // Nor if it was asked right when it began to.
        for answer in Answers::ALL {
            let mut manager = Fake::typical();
            manager.meanwhile = vec![Meanwhile {
                name: AUDIO,
                answer,
                starting: vec![(AUDIO, u32::MAX)],
            }];
            let error = manager.stop_all(&mut AudioServices::default()).unwrap_err();
            assert!(error.to_string().contains("still starting"), "{error}");
            assert!(manager.work.comes(AUDIO, State::Starting));
        }
    }

    #[test]
    fn a_stop_that_was_not_taken_leaves_no_doubt_but_that_of_an_earlier_one() {
        for before in [false, true] {
            let work = Work::new();
            if before {
                work.begin_stop(AUDIO).unwrap();
            }
            let noted = work.begin_stop(AUDIO).unwrap();
            work.was_not_taken(AUDIO, noted);
            assert_eq!(work.comes(AUDIO, State::Running), !before);
        }
    }

    #[test]
    fn a_program_that_is_closed_does_not_wait_for_a_service_to_start() {
        let mut manager = Fake::typical();
        manager.starting = vec![(AUDIO, 50)];
        manager.running = vec![BUILDER];
        answered(&manager.work.clone(), ConsoleEvent::Closing);
        let error = manager.stop_all(&mut AudioServices::default()).unwrap_err();
        assert_eq!(error.to_string(), being_closed().to_string());
        assert_eq!(manager.waited, Duration::ZERO);
    }

    /// Whether the services are believed at the first look when the program is
    /// closed now.
    fn believed_at_once(manager: &mut Fake) -> bool {
        let work = manager.work.clone();
        AUDIO_SERVICES.map(|name| {
            let state = manager.state(name).unwrap();
            work.comes(name, state)
        }) == [true; 2]
    }

    #[test]
    fn services_that_stopped_and_were_started_again_are_believed() {
        let mut manager = Fake::typical();
        let mut services = AudioServices::default();
        for _ in 0..2 {
            manager.stop_all(&mut services).unwrap();
            services.start(&mut manager).unwrap();
            assert!(believed_at_once(&mut manager));
        }
    }

    #[test]
    fn a_service_that_stopped_after_all_and_was_started_again_is_believed() {
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            let (runs, stops) = (0, 400);
            manager.slow = Some(Slow { name, runs, stops });
            let mut services = AudioServices::default();
            let error = manager.stop_all(&mut services).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            while manager.on_its_way.is_some() {
                manager.pause(NEXT_LOOK);
            }
            manager.stop_all(&mut services).unwrap();
            services.start(&mut manager).unwrap();
            assert!(believed_at_once(&mut manager), "{name}");
        }
    }

    #[test]
    fn after_a_stop_that_failed_a_service_that_runs_is_not_believed() {
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            manager.refuses = Some(name);
            assert!(manager.stop_all(&mut AudioServices::default()).is_err());
            assert!(manager.running.contains(&name));
            let work = manager.work.clone();
            assert!(!work.comes(name, State::Running), "{name}: refused");
        }
        let mut manager = Fake::typical();
        let (name, runs, stops) = (AUDIO, u32::MAX, 0);
        manager.slow = Some(Slow { name, runs, stops });
        assert!(manager.stop_all(&mut AudioServices::default()).is_err());
        assert!(!manager.work.comes(AUDIO, State::Running), "timed out");
    }

    #[test]
    fn a_stop_that_was_not_begun_any_more_leaves_no_doubt() {
        // Nothing depends on the service, so it is the first to be stopped.
        for name in AUDIO_SERVICES {
            let mut manager = Fake::typical();
            manager.running = vec![name];
            let work = manager.work.clone();
            answered(&work, ConsoleEvent::Closing);
            assert!(manager.stop_all(&mut AudioServices::default()).is_err());
            assert_eq!(manager.running, [name]);
            assert!(work.comes(name, State::Running), "{name}");
        }
    }

    #[test]
    fn nothing_is_stopped_once_the_last_moments_have_begun() {
        let mut manager = Fake::typical();
        let work = manager.work.clone();
        assert_eq!(answered(&work, ConsoleEvent::Closing).0, Answer::LetGo);
        assert!(manager.stop_all(&mut AudioServices::default()).is_err());
        assert_eq!(manager.running, Fake::typical().running);
        assert!(manager.log.is_empty());
        // And what was not stopped is believed at once.
        assert!(work.rescue(&mut manager));
        assert!(manager.log.is_empty());
    }

    #[test]
    fn a_stop_that_nobody_saw_the_end_of_stays_in_doubt() {
        let mut manager = Fake::typical();
        let work = manager.work.clone();
        work.begin_stop(AUDIO).unwrap();
        // It timed out, and a later one was not begun any more.
        answered(&work, ConsoleEvent::Closing);
        work.begin_stop(AUDIO).unwrap_err();
        assert!(!work.comes(AUDIO, State::Running));
        assert!(!work.comes(AUDIO, State::Stopping));
        assert!(work.comes(AUDIO, State::Running), "it is a new one");
        assert!(work.rescue(&mut manager));
    }

    #[test]
    fn the_program_does_not_end_before_its_last_moments_are_over() {
        let work = Work::new();
        assert!(work.done(0));
        let work = Work::new();
        work.begin_stop(AUDIO).unwrap();
        let answer = work.answer(ConsoleEvent::Closing, || {
            // The thread that works is through, and the sound is not.
            assert!(!work.done(20));
        });
        assert_eq!(answer, Answer::End(20));
    }

    #[test]
    fn the_rescue_is_waited_for_as_long_as_it_looks_and_no_longer() {
        let work = Work::new();
        work.begin_stop(AUDIO).unwrap();
        let waited = || {
            let mut waited = Duration::ZERO;
            work.wait_for_the_rescue(|time| waited += time);
            waited
        };
        work.answer(ConsoleEvent::Closing, || {
            assert_eq!(waited(), LOOK_AGAIN * LOOKS);
        });
        assert_eq!(waited(), Duration::ZERO);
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
        assert!(!work.closing());
        // Whatever does not run then is not this program's doing.
        let closed = answered(&work, ConsoleEvent::Closing);
        assert_eq!(closed, (Answer::LetGo, false));
        assert!(work.closing());

        let work = Work::default();
        work.begin_stop("VendorAudio").unwrap();
        let closed = answered(&work, ConsoleEvent::Closing);
        assert_eq!(closed, (Answer::LetGo, true));
    }

    #[test]
    fn logging_off_waits_for_the_work_and_not_for_a_setup_that_is_done() {
        let work = Work::new();
        assert!(!work.may_go());
        assert!(work.done(0));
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
            assert!(work.done(code));
            for event in [ConsoleEvent::Interrupt, ConsoleEvent::Closing] {
                assert_eq!(answered(&work, event), (Answer::End(code), false));
            }
        }
    }

    #[test]
    fn work_that_ends_while_the_window_closes_still_says_what_came_of_it() {
        let work = Work::new();
        work.begin_stop(AUDIO).unwrap();
        let answer = work.answer(ConsoleEvent::Closing, || {
            let _ = work.done(7);
        });
        assert_eq!(answer, Answer::End(7));
    }
}
