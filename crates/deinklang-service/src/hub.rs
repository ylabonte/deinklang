//! Who is connected to the service, and what each of them is told.
//!
//! The [`Core`] knows the state and nothing of who asks. The hub around it
//! knows the clients: who watches the displays, who runs the calibration,
//! how many changes each has made, and how long a service that a window
//! started for itself goes on. Like the core it has no threads, no sockets
//! and no clock of its own, so that all of this is tested without any of
//! them. A window in the same process talks to it directly
//! ([`crate::link::Local`]); the service puts it behind a socket
//! ([`crate::server`]).

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use deinklang_engine::Error as AudioError;

use crate::audio::{Audio, Leaving};
use crate::config::Config;
use crate::core::{Core, Report};
use crate::link::NOTHING_DUE;
use crate::proto::{
    AudioState, Event, Everything, HandOver, Lifetime, Notice, Request, Role, ServiceInfo, Trouble,
    Welcome,
};
use crate::wizard::Phase;

/// How often the displays are measured while somebody looks.
const DISPLAY_INTERVAL: Duration = Duration::from_millis(33);
/// How often it is looked what has become of the microphone, and whoever
/// looks at the displays hears something while there is nothing to
/// measure: a window takes a service that says nothing at all for stuck
/// ([`crate::client::Patience::silence`]).
const SIGN_OF_LIFE: Duration = Duration::from_secs(1);

/// How long a service that a window started stays after its last window
/// has gone, in seconds: closing the window and opening it again, or one
/// window taking the place of another, keeps the virtual microphone and
/// with it the choice other programs made of it.
pub const LINGER_S: f64 = 3.0;
/// How long such a service waits for its first window, in seconds. A
/// window that died while starting leaves nothing behind.
pub const ARRIVAL_PATIENCE_S: f64 = 15.0;

/// Names one client of a hub.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ClientId(u64);

/// Why the service is to end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// Somebody asked for it.
    Asked,
    /// A window started it for itself, and no window is left.
    Unused,
}

struct Client {
    role: Role,
    watching: bool,
    /// How many changes of the configuration it has made.
    changes: u64,
}

/// The calibration that was started last.
struct Measurement {
    owner: ClientId,
    id: u64,
    /// Whether it is still recording. Once it has a result, nobody is
    /// interrupted when somebody else starts one.
    running: bool,
}

pub struct Hub<A: Audio> {
    core: Core<A>,
    config_file: Option<String>,
    lifetime: Lifetime,
    clients: BTreeMap<ClientId, Client>,
    next_client: u64,
    measurement: Option<Measurement>,
    /// Whether anybody has changed anything since the start.
    touched: bool,
    ending: Option<Ending>,
    /// The time of the last tick.
    now: f64,
    /// Whether a window has ever been connected, and the first tick that
    /// found none.
    had_a_window: bool,
    unused_since: Option<f64>,
    events: VecDeque<(ClientId, Event)>,
}

impl<A: Audio> Hub<A> {
    /// A hub around `core`. `config_file` is where the core keeps the
    /// configuration, for telling clients.
    pub fn new(core: Core<A>, config_file: Option<String>, lifetime: Lifetime) -> Self {
        Self {
            core,
            config_file,
            lifetime,
            clients: BTreeMap::new(),
            next_client: 0,
            measurement: None,
            touched: false,
            ending: None,
            now: 0.0,
            had_a_window: false,
            unused_since: None,
            events: VecDeque::new(),
        }
    }

    /// Takes in a new client, which is told everything it needs to know
    /// before anything else ([`Event::Welcome`]).
    pub fn connect(&mut self, role: Role) -> ClientId {
        let id = ClientId(self.next_client);
        self.next_client += 1;
        self.clients.insert(
            id,
            Client {
                role,
                watching: false,
                changes: 0,
            },
        );
        if role == Role::Window {
            self.had_a_window = true;
            self.unused_since = None;
        }
        let welcome = Welcome {
            config: Box::new(self.core.config().clone()),
            status: self.core.status(),
            notice: self.core.notice().cloned(),
            delivery: self.core.delivery(),
            service: ServiceInfo {
                process: std::process::id(),
                program: crate::wire::PROGRAM.to_owned(),
                lifetime: self.lifetime,
                windows: self.windows(),
                config_file: self.config_file.clone(),
                untouched: !self.touched,
            },
        };
        self.events
            .push_back((id, Event::Welcome(Box::new(welcome))));
        id
    }

    /// Does what `client` asks for. A client that has gone asks for
    /// nothing any more.
    pub fn handle(&mut self, client: ClientId, request: Request) {
        let Some(entry) = self.clients.get_mut(&client) else {
            return;
        };
        match request {
            Request::SetConfig(config) => {
                entry.changes += 1;
                self.set_config(client, *config);
            }
            Request::HandOver(offer) => {
                entry.changes += 1;
                let answered = entry.changes;
                self.take_over(client, *offer);
                // What came of it is said in any case. The status goes
                // first: a client that has the configuration has heard
                // the status that belongs to it, or is about to hear a
                // newer one.
                self.pass_on();
                let config = Box::new(self.core.config().clone());
                let status = Event::Status(self.core.status());
                self.events.push_back((client, status));
                self.events
                    .push_back((client, Event::Config { config, answered }));
            }
            Request::SetBypass(bypass) => {
                self.touched = true;
                self.core.set_bypass(bypass);
            }
            Request::Watch(watch) => {
                entry.watching = watch;
                self.watch_if_anybody_does();
            }
            Request::RestartAudio => self.core.restart_audio(),
            Request::ListInputs => {
                // If they cannot be listed, the status already says what is
                // wrong, and the client keeps the list it has.
                if let Some(inputs) = self.core.inputs() {
                    self.events.push_back((client, Event::Inputs(inputs)));
                }
            }
            Request::StartCalibration { id } => {
                // There is one microphone to measure. Whoever starts takes
                // it; somebody else who was recording is back at the start.
                if let Some(measurement) = &self.measurement
                    && measurement.owner != client
                    && measurement.running
                {
                    let interrupted = Event::Calibration {
                        id: measurement.id,
                        phase: Phase::Intro,
                        progress: 0.0,
                    };
                    self.events.push_back((measurement.owner, interrupted));
                }
                self.measurement = Some(Measurement {
                    owner: client,
                    id,
                    running: true,
                });
                self.core.start_calibration();
            }
            Request::EndCalibration { id } => {
                let in_force = self
                    .measurement
                    .as_ref()
                    .is_some_and(|measurement| measurement.owner == client && measurement.id == id);
                if in_force {
                    self.measurement = None;
                    self.core.end_calibration();
                }
            }
            Request::Quit => self.quit(),
        }
        self.pass_on();
    }

    /// Puts `config` in force on behalf of `client`.
    fn set_config(&mut self, client: ClientId, config: Config) {
        if config == *self.core.config() {
            return;
        }
        self.touched = true;
        self.core.set_config(config);
        // Everybody else learns of it, each with the count of its own
        // changes: what is older than a change of its own it ignores.
        for (&other, entry) in &self.clients {
            if other != client {
                let config = Box::new(self.core.config().clone());
                let answered = entry.changes;
                self.events
                    .push_back((other, Event::Config { config, answered }));
            }
        }
    }

    /// Takes everything `client` shows, if it is the first to say
    /// anything. If somebody was before it, what the service has is newer
    /// than what `client` had agreed on with another one: then only what
    /// was set in it since is taken.
    fn take_over(&mut self, client: ClientId, offer: HandOver) {
        let HandOver { shown, agreed } = offer;
        let wanted = if self.touched {
            let bypass = if shown.bypass == agreed.bypass {
                self.core.status().bypass
            } else {
                shown.bypass
            };
            let own = self.core.config();
            let config = own.with_changes(&agreed.config, &shown.config);
            Everything { config, bypass }
        } else {
            shown
        };
        // Also if it had all of it already: whoever offers something
        // else after this comes second.
        self.touched = true;
        self.set_config(client, wanted.config);
        self.core.set_bypass(wanted.bypass);
    }

    /// Lets go of a client that has gone, and of what was kept for it.
    pub fn disconnect(&mut self, client: ClientId) {
        if self.clients.remove(&client).is_none() {
            return;
        }
        if self
            .measurement
            .as_ref()
            .is_some_and(|measurement| measurement.owner == client)
        {
            self.measurement = None;
            self.core.end_calibration();
        }
        self.watch_if_anybody_does();
        self.events.retain(|(to, _)| *to != client);
        self.pass_on();
    }

    /// Does what is due at `now` (seconds on any steady clock). Call it
    /// again after [`Self::due_in`].
    pub fn tick(&mut self, now: f64) {
        self.now = now;
        self.core.tick(now);
        self.pass_on();

        if self.lifetime == Lifetime::WithWindows && self.windows() == 0 {
            // Counted from the first tick that finds no window: that is
            // never earlier than the moment the last one went.
            let since = *self.unused_since.get_or_insert(now);
            let patience = if self.had_a_window {
                LINGER_S
            } else {
                ARRIVAL_PATIENCE_S
            };
            if now - since >= patience {
                self.ending.get_or_insert(Ending::Unused);
            }
        }
    }

    /// How long the next tick can wait: the rate of the displays while
    /// somebody looks or a measurement records, and until a change has
    /// waited long enough to be written; a little longer than that rate
    /// while something is about to happen without anybody asking; a second
    /// otherwise, also for displays that a failed microphone, or none that
    /// was set up, leaves with nothing to show. Where the system has no
    /// sound for this program and nobody looks, nothing is due.
    pub fn due_in(&self) -> Duration {
        let waiting_to_end = self.lifetime == Lifetime::WithWindows && self.windows() == 0;
        let watched = self.clients.values().any(|client| client.watching);
        let audio = self.audio();
        if watched && audio.has_sound() || self.core.measuring() {
            return DISPLAY_INTERVAL;
        }
        let otherwise = if waiting_to_end || self.core.retrying() {
            Duration::from_millis(100)
        } else if !watched && audio == no_sound_here() {
            NOTHING_DUE
        } else {
            SIGN_OF_LIFE
        };
        let saving = self.core.save_due_in().map(Duration::from_secs_f64);
        saving.map_or(otherwise, |saving| {
            saving.clamp(DISPLAY_INTERVAL, otherwise)
        })
    }

    /// How the audio side is doing.
    pub fn audio(&self) -> AudioState {
        self.core.status().audio
    }

    /// Whether there are reports nobody has fetched yet.
    pub fn has_reports(&self) -> bool {
        !self.events.is_empty()
    }

    /// The next report and who it is for, oldest first.
    pub fn next_event(&mut self) -> Option<(ClientId, Event)> {
        self.events.pop_front()
    }

    /// Whether the service is to end, and why.
    pub fn ending(&self) -> Option<Ending> {
        self.ending
    }

    /// Ends the service on behalf of somebody who is no client: one that
    /// speaks another protocol can still ask for this.
    pub fn quit(&mut self) {
        self.ending = Some(Ending::Asked);
    }

    /// How long this service goes on.
    pub fn lifetime(&self) -> Lifetime {
        self.lifetime
    }

    /// Where the configuration is kept, for telling clients.
    pub fn config_file(&self) -> Option<&str> {
        self.config_file.as_deref()
    }

    /// The problem with saving that is still there, if there is one.
    pub fn notice(&self) -> Option<&Notice> {
        self.core.notice()
    }

    /// The service is about to end, or the window that ran it is: writes
    /// what is still to be written, and tells the audio side `why` it goes.
    pub fn close(&mut self, why: Leaving) {
        self.core.leave(why);
        self.pass_on();
    }

    fn windows(&self) -> u32 {
        let windows = self.clients.values().filter(|c| c.role == Role::Window);
        windows.count() as u32
    }

    fn watch_if_anybody_does(&mut self) {
        let anybody = self.clients.values().any(|client| client.watching);
        self.core.watch(anybody);
    }

    /// Hands what the core reports to whom it concerns. Called after
    /// everything that can make the core report, so that a report is
    /// handed on while it is still true who it is for.
    fn pass_on(&mut self) {
        while let Some(report) = self.core.next_report() {
            match report {
                Report::Status(status) => {
                    for &client in self.clients.keys() {
                        self.events
                            .push_back((client, Event::Status(status.clone())));
                    }
                }
                Report::Notice(notice) => {
                    for &client in self.clients.keys() {
                        self.events
                            .push_back((client, Event::Notice(notice.clone())));
                    }
                }
                Report::Live(live) => {
                    for (&client, entry) in &self.clients {
                        if entry.watching {
                            self.events.push_back((client, Event::Live(live.clone())));
                        }
                    }
                }
                Report::Calibration { phase, progress } => {
                    if let Some(measurement) = &mut self.measurement {
                        measurement.running = !matches!(phase, Phase::Finished(_));
                        let event = Event::Calibration {
                            id: measurement.id,
                            phase,
                            progress,
                        };
                        self.events.push_back((measurement.owner, event));
                    }
                }
            }
        }
    }
}

/// How the audio side is doing where the system has no sound for this
/// program.
const fn no_sound_here() -> AudioState {
    AudioState::Failed(Trouble::Engine(AudioError::Unsupported))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use deinklang_dsp::calibration::Error as CalibrationError;
    use deinklang_engine::{InputDevice, MeterSnapshot, SAMPLE_RATE};

    use super::*;
    use crate::attach::Reach;
    use crate::audio::Scripted;
    use crate::config::Config;
    use crate::core::{SAVE_DELAY_S, SIGNAL_PATIENCE_S};
    use crate::proto::{AudioState, Delivery, Live, ProcessorTrouble, Status};
    use crate::server::testing::{only, welcome_in};

    fn hub_on(config: Config, lifetime: Lifetime) -> (Hub<Scripted>, Scripted) {
        let audio = Scripted::new(AudioState::Running);
        let core = Core::new(audio.clone(), config, None);
        let hub = Hub::new(core, None, lifetime);
        (hub, audio)
    }

    fn hub() -> (Hub<Scripted>, Scripted) {
        hub_on(Config::default(), Lifetime::Stays)
    }

    fn events(hub: &mut Hub<Scripted>) -> Vec<(ClientId, Event)> {
        std::iter::from_fn(|| hub.next_event()).collect()
    }

    /// What `client` is told, with everything else thrown away.
    fn told(hub: &mut Hub<Scripted>, client: ClientId) -> Vec<Event> {
        let all = events(hub);
        let own = all.into_iter().filter(|(to, _)| *to == client);
        own.map(|(_, event)| event).collect()
    }

    /// A client that has been welcomed and has heard it.
    fn arrived(hub: &mut Hub<Scripted>, role: Role) -> ClientId {
        let client = hub.connect(role);
        events(hub);
        client
    }

    fn warmer(warmth: f32) -> Config {
        let mut config = Config::default();
        config.macros.warmth = warmth;
        config
    }

    fn set(config: &Config) -> Request {
        Request::SetConfig(Box::new(config.clone()))
    }

    fn running(bypass: bool) -> Status {
        Status {
            audio: AudioState::Running,
            bypass,
            rate: SAMPLE_RATE,
            processed: None,
            reach: Reach::Every,
        }
    }

    fn speaking() -> MeterSnapshot {
        MeterSnapshot {
            input_peak_db: -12.0,
            input_rms_db: -24.0,
            output_peak_db: -6.0,
            output_rms_db: -18.0,
            gate_db: 0.0,
            compressor_db: 3.0,
            deesser_db: 0.0,
            limiter_db: 0.0,
            leveller_db: 0.0,
            voice: 0.9,
            active: true,
        }
    }

    /// Enough of nothing for the room, or of a tone for the voice.
    fn sound(amplitude: f32, seconds: usize) -> Vec<f32> {
        (0..seconds * SAMPLE_RATE as usize)
            .map(|n| amplitude * (n as f32 * 0.03).sin())
            .collect()
    }

    fn calibration(id: u64, phase: Phase, progress: f32) -> Event {
        Event::Calibration {
            id,
            phase,
            progress,
        }
    }

    #[test]
    fn a_client_that_arrives_learns_the_whole_state_first() {
        let (mut hub, _audio) = hub_on(warmer(0.4), Lifetime::WithWindows);
        let first = hub.connect(Role::Window);
        hub.handle(first, Request::SetBypass(true));
        events(&mut hub);

        let second = hub.connect(Role::Tool);
        assert_ne!(first, second);
        let welcome = Welcome {
            config: Box::new(warmer(0.4)),
            status: running(true),
            notice: None,
            delivery: Delivery::Virtual {
                name: Scripted::MICROPHONE.into(),
            },
            service: ServiceInfo {
                process: std::process::id(),
                program: env!("CARGO_PKG_VERSION").into(),
                lifetime: Lifetime::WithWindows,
                // The tool is not a window.
                windows: 1,
                config_file: None,
                untouched: false,
            },
        };
        assert_eq!(
            events(&mut hub),
            [(second, Event::Welcome(Box::new(welcome)))]
        );
        // Nothing is repeated while nothing changes.
        hub.tick(1.0);
        assert_eq!(events(&mut hub), []);
    }

    #[test]
    fn the_welcome_says_whether_anybody_has_changed_anything() {
        let untouched = |hub: &mut Hub<Scripted>| {
            let tool = hub.connect(Role::Tool);
            let told = told(hub, tool);
            hub.disconnect(tool);
            welcome_in(only(&told)).service.untouched
        };
        let (mut hub, _audio) = hub();
        let window = arrived(&mut hub, Role::Window);
        // Looking and listing change nothing, and neither does a
        // configuration that is the one in force.
        hub.handle(window, Request::Watch(true));
        hub.handle(window, Request::ListInputs);
        hub.handle(window, set(&Config::default()));
        assert!(untouched(&mut hub));
        hub.handle(window, set(&warmer(0.2)));
        assert!(!untouched(&mut hub));

        let (mut hub, _audio) = self::hub();
        let window = arrived(&mut hub, Role::Window);
        hub.handle(window, Request::SetBypass(true));
        assert!(!untouched(&mut hub));
    }

    #[test]
    fn a_change_in_one_window_reaches_the_other_with_its_own_count() {
        let (mut hub, audio) = hub();
        let one = arrived(&mut hub, Role::Window);
        let other = arrived(&mut hub, Role::Window);

        hub.handle(one, set(&warmer(0.2)));
        assert_eq!(audio.script().settings, warmer(0.2).effective_settings());
        // Whoever made the change is not told of it.
        assert_eq!(
            events(&mut hub),
            [(
                other,
                Event::Config {
                    config: Box::new(warmer(0.2)),
                    answered: 0
                }
            )]
        );

        // The count is the one of the changes the receiver has made.
        hub.handle(other, set(&warmer(0.5)));
        hub.handle(other, set(&warmer(0.6)));
        hub.handle(one, set(&warmer(0.7)));
        let told = told(&mut hub, other);
        assert_eq!(
            told,
            [Event::Config {
                config: Box::new(warmer(0.7)),
                answered: 2
            }]
        );

        // The same once more changes nothing and tells nobody, but it
        // counts: the client has counted it too.
        hub.handle(other, set(&warmer(0.7)));
        assert_eq!(events(&mut hub), []);
        hub.handle(one, set(&warmer(0.8)));
        let told = self::told(&mut hub, other);
        assert!(matches!(
            told.as_slice(),
            [Event::Config { answered: 3, .. }]
        ));
    }

    fn offer(shown: (&Config, bool), agreed: (&Config, bool)) -> Request {
        let everything = |(config, bypass): (&Config, bool)| Everything {
            config: config.clone(),
            bypass,
        };
        Request::HandOver(Box::new(HandOver {
            shown: everything(shown),
            agreed: everything(agreed),
        }))
    }

    /// The configuration in force, as it is told to somebody who has made
    /// `answered` changes.
    fn in_force(config: &Config, answered: u64) -> Event {
        Event::Config {
            config: Box::new(config.clone()),
            answered,
        }
    }

    #[test]
    fn the_first_of_two_windows_that_offer_everything_is_heard_and_the_second_told_what_there_is() {
        let (mut hub, audio) = hub();
        let first = arrived(&mut hub, Role::Window);
        let second = arrived(&mut hub, Role::Window);
        let shown = (&warmer(0.5), true);
        hub.handle(first, offer(shown, shown));
        assert_eq!(audio.script().settings, warmer(0.5).effective_settings());
        assert!(audio.script().bypass);
        let all = events(&mut hub);
        let to = |client| {
            let own = all.iter().filter(|(to, _)| *to == client);
            own.map(|(_, event)| event.clone()).collect::<Vec<_>>()
        };
        // Whoever offers is answered: the status before the settings.
        let status = Event::Status(running(true));
        assert_eq!(to(first).last(), Some(&in_force(&warmer(0.5), 1)));
        assert_eq!(to(first).iter().rev().nth(1), Some(&status));
        assert_eq!(to(second), [in_force(&warmer(0.5), 0), status.clone()]);

        // The second has shown something older all the while.
        let older = (&warmer(0.2), false);
        hub.handle(second, offer(older, older));
        assert_eq!(
            events(&mut hub),
            [(second, status), (second, in_force(&warmer(0.5), 1))]
        );
        assert_eq!(audio.script().settings_changes, 1);
        assert!(audio.script().bypass);
    }

    #[test]
    fn an_offer_that_comes_second_changes_only_what_nobody_was_told_yet() {
        // Whatever it was that somebody was told first: a setting, the
        // original, or an offer of what was there already.
        let there = (&Config::default(), false);
        for first in [
            set(&warmer(0.9)),
            Request::SetBypass(true),
            offer(there, there),
        ] {
            let (mut hub, _audio) = hub();
            let one = arrived(&mut hub, Role::Window);
            let other = arrived(&mut hub, Role::Window);
            hub.handle(one, first.clone());
            events(&mut hub);
            let (mut wanted, bypass) = (hub.core.config().clone(), hub.core.status().bypass);

            let agreed = warmer(0.5);
            let mut shown = agreed.clone();
            shown.macros.air = 0.7;
            hub.handle(other, offer((&shown, !bypass), (&agreed, !bypass)));
            wanted.macros.air = 0.7;
            assert_eq!(told(&mut hub, other).last(), Some(&in_force(&wanted, 1)));
            assert_eq!(hub.core.status(), running(bypass), "{first:?}");
            // The original is switched if that is what is new.
            hub.handle(other, offer((&shown, !bypass), (&shown, bypass)));
            assert_eq!(told(&mut hub, other).last(), Some(&in_force(&wanted, 2)));
            assert_eq!(hub.core.status(), running(!bypass), "{first:?}");
        }
    }

    #[test]
    fn bypass_and_the_state_of_the_audio_reach_everybody() {
        let (mut hub, audio) = hub();
        let window = arrived(&mut hub, Role::Window);
        let tool = arrived(&mut hub, Role::Tool);
        hub.handle(window, Request::SetBypass(true));
        assert!(audio.script().bypass);
        let status = Event::Status(running(true));
        assert_eq!(events(&mut hub), [(window, status.clone()), (tool, status)]);

        let gone = deinklang_engine::Error::Backend("gone".into());
        audio.script().state = AudioState::Failed(gone.clone().into());
        hub.tick(1.0);
        let failed = Event::Status(Status {
            audio: AudioState::Failed(gone.into()),
            bypass: true,
            rate: 48_000,
            processed: None,
            reach: Reach::Every,
        });
        assert_eq!(events(&mut hub), [(window, failed.clone()), (tool, failed)]);

        // Anybody can have the microphone opened again.
        audio.script().state = AudioState::Running;
        hub.handle(tool, Request::RestartAudio);
        assert_eq!(audio.script().starts.len(), 2);
        assert_eq!(events(&mut hub).len(), 2);
    }

    #[test]
    fn the_microphones_are_listed_for_whoever_asks() {
        let (mut hub, audio) = hub();
        let one = arrived(&mut hub, Role::Window);
        let _other = arrived(&mut hub, Role::Window);
        let devices = vec![InputDevice {
            id: "usb-mic".into(),
            name: "USB microphone".into(),
        }];
        audio.script().inputs = Some(devices.clone());
        hub.handle(one, Request::ListInputs);
        assert_eq!(events(&mut hub), [(one, Event::Inputs(devices))]);
        // If they cannot be listed, nothing is said: the list stays.
        audio.script().inputs = None;
        hub.handle(one, Request::ListInputs);
        assert_eq!(events(&mut hub), []);
    }

    #[test]
    fn only_those_who_watch_get_the_displays_and_nothing_is_read_for_nobody() {
        let (mut hub, audio) = hub();
        let watcher = arrived(&mut hub, Role::Window);
        let other = arrived(&mut hub, Role::Window);
        audio.script().meters = Some(speaking());
        hub.tick(0.0);
        assert_eq!(events(&mut hub), []);
        assert_eq!(audio.script().meter_readings, 0);
        assert_eq!(hub.due_in(), Duration::from_secs(1));

        hub.handle(watcher, Request::Watch(true));
        assert_eq!(hub.due_in(), Duration::from_millis(33));
        audio.script().meters = Some(speaking());
        hub.tick(0.033);
        let live = Event::Live(Live {
            meters: Some(speaking()),
            bands: None,
        });
        assert_eq!(events(&mut hub), [(watcher, live.clone())]);

        // A second one who looks gets the same, and the spectrum that
        // the first one is watching does not start over for it.
        audio.script().output = sound(0.5, 1);
        hub.tick(0.066);
        let had_bands = |events: &[(ClientId, Event)]| {
            events
                .iter()
                .any(|(_, event)| matches!(event, Event::Live(live) if live.bands.is_some()))
        };
        assert!(had_bands(&events(&mut hub)));
        let readings = audio.script().meter_readings;
        hub.handle(other, Request::Watch(true));
        // Starting to look reads the meters once to forget what piled up:
        // not for one who joins.
        assert_eq!(audio.script().meter_readings, readings);
        audio.script().meters = Some(speaking());
        hub.tick(0.1);
        assert_eq!(
            events(&mut hub),
            [(watcher, live.clone()), (other, live.clone())]
        );

        // While one of them looks, the audio side is read; when the last
        // has stopped or gone, it is not.
        hub.handle(watcher, Request::Watch(false));
        hub.tick(0.133);
        assert_eq!(told(&mut hub, watcher), []);
        hub.disconnect(other);
        let readings = audio.script().meter_readings;
        hub.tick(0.166);
        assert_eq!(events(&mut hub), []);
        assert_eq!(audio.script().meter_readings, readings);
        assert_eq!(hub.due_in(), Duration::from_secs(1));
    }

    #[test]
    fn reports_of_a_calibration_carry_its_id_and_go_to_whoever_started_it() {
        let (mut hub, audio) = hub();
        let owner = arrived(&mut hub, Role::Window);
        let other = arrived(&mut hub, Role::Window);
        hub.handle(owner, Request::StartCalibration { id: 7 });
        assert_eq!(
            events(&mut hub),
            [(owner, calibration(7, Phase::Silence, 0.0))]
        );
        // A measurement is ticked at the rate of the displays, also when
        // nobody watches them.
        assert_eq!(hub.due_in(), Duration::from_millis(33));

        audio.script().input = sound(0.0005, 3);
        hub.tick(1.0);
        assert_eq!(
            events(&mut hub),
            [(owner, calibration(7, Phase::Speech, 0.0))]
        );
        audio.script().input = sound(0.05, 8);
        hub.tick(2.0);
        let (to, it) = only(&events(&mut hub));
        assert_eq!(to, owner);
        let finished = matches!(
            it,
            Event::Calibration {
                id: 7,
                phase: Phase::Finished(Ok(_)),
                ..
            }
        );
        assert!(finished, "{it:?}");
        assert_eq!(hub.due_in(), Duration::from_secs(1));

        // The result stays until the owner lets go of it. Nobody else can.
        hub.handle(other, Request::EndCalibration { id: 7 });
        hub.handle(owner, Request::EndCalibration { id: 6 });
        hub.handle(owner, Request::StartCalibration { id: 8 });
        assert_eq!(
            events(&mut hub),
            [(owner, calibration(8, Phase::Silence, 0.0))]
        );
    }

    #[test]
    fn a_late_end_does_not_end_the_measurement_that_followed() {
        let (mut hub, audio) = hub();
        let window = arrived(&mut hub, Role::Window);
        hub.handle(window, Request::StartCalibration { id: 1 });
        hub.handle(window, Request::StartCalibration { id: 2 });
        events(&mut hub);
        // Still on its way when the second was started.
        hub.handle(window, Request::EndCalibration { id: 1 });
        audio.script().input = sound(0.0005, 1);
        hub.tick(1.0);
        let reported = events(&mut hub);
        assert!(
            matches!(
                reported.as_slice(),
                [(_, Event::Calibration { id: 2, phase: Phase::Silence, progress })]
                    if *progress > 0.3
            ),
            "{reported:?}"
        );
        // The one in force is ended by its own id.
        hub.handle(window, Request::EndCalibration { id: 2 });
        audio.script().input = sound(0.0005, 1);
        hub.tick(2.0);
        assert_eq!(events(&mut hub), []);
    }

    #[test]
    fn whoever_starts_a_measurement_takes_the_microphone_from_one_that_is_recording() {
        let (mut hub, audio) = hub();
        let first = arrived(&mut hub, Role::Window);
        let second = arrived(&mut hub, Role::Window);
        hub.handle(first, Request::StartCalibration { id: 3 });
        audio.script().input = sound(0.0005, 1);
        hub.tick(1.0);
        events(&mut hub);

        hub.handle(second, Request::StartCalibration { id: 1 });
        assert_eq!(
            events(&mut hub),
            [
                // The first is back at the start of its assistant ...
                (first, calibration(3, Phase::Intro, 0.0)),
                // ... and the second records from the beginning.
                (second, calibration(1, Phase::Silence, 0.0)),
            ]
        );
        // What the first does about its own from now on changes nothing.
        hub.handle(first, Request::EndCalibration { id: 3 });
        audio.script().input = sound(0.0005, 1);
        hub.tick(2.0);
        let reported = events(&mut hub);
        assert!(
            matches!(reported.as_slice(), [(to, Event::Calibration { id: 1, .. })] if *to == second),
            "{reported:?}"
        );
    }

    #[test]
    fn a_result_that_is_on_display_is_not_taken_away_by_another_measurement() {
        let (mut hub, audio) = hub();
        let first = arrived(&mut hub, Role::Window);
        let second = arrived(&mut hub, Role::Window);
        hub.handle(first, Request::StartCalibration { id: 1 });
        audio.script().input = sound(0.0005, 3);
        hub.tick(1.0);
        audio.script().input = sound(0.05, 8);
        hub.tick(2.0);
        let reported = told(&mut hub, first);
        assert!(
            matches!(
                reported.last(),
                Some(Event::Calibration {
                    phase: Phase::Finished(_),
                    ..
                })
            ),
            "{reported:?}"
        );

        // The first has its result and is about to apply it. The second
        // starts measuring: nothing is recording that it could interrupt.
        hub.handle(second, Request::StartCalibration { id: 1 });
        assert_eq!(
            events(&mut hub),
            [(second, calibration(1, Phase::Silence, 0.0))]
        );
        // Closing the first one's assistant does not end the second's.
        hub.handle(first, Request::EndCalibration { id: 1 });
        audio.script().input = sound(0.0005, 1);
        hub.tick(3.0);
        assert_eq!(told(&mut hub, second).len(), 1);
    }

    #[test]
    fn a_measurement_ends_with_the_client_that_runs_it() {
        let (mut hub, audio) = hub();
        let owner = arrived(&mut hub, Role::Window);
        let other = arrived(&mut hub, Role::Window);
        hub.handle(owner, Request::StartCalibration { id: 1 });
        // On its way to a client that is gone before it is handed over.
        hub.disconnect(owner);
        assert_eq!(events(&mut hub), []);
        let readings = audio.script().signal_readings;
        audio.script().input = sound(0.0005, 1);
        hub.tick(1.0);
        // Nothing is recorded for nobody.
        assert_eq!(audio.script().signal_readings, readings);
        assert_eq!(events(&mut hub), []);
        assert_eq!(hub.due_in(), Duration::from_secs(1));

        // Whatever arrives from the client that has gone is nothing.
        hub.handle(owner, Request::Quit);
        hub.disconnect(owner);
        assert_eq!(hub.ending(), None);
        // The other one is still served.
        hub.handle(other, Request::SetBypass(true));
        assert_eq!(events(&mut hub), [(other, Event::Status(running(true)))]);
    }

    #[test]
    fn anybody_can_ask_the_service_to_end() {
        let (mut hub, _audio) = hub();
        let tool = arrived(&mut hub, Role::Tool);
        assert_eq!(hub.ending(), None);
        hub.handle(tool, Request::Quit);
        assert_eq!(hub.ending(), Some(Ending::Asked));
        assert_eq!(hub.lifetime(), Lifetime::Stays);
    }

    #[test]
    fn a_service_that_stays_never_ends_by_itself() {
        let (mut hub, _audio) = hub();
        hub.tick(0.0);
        hub.tick(1_000.0);
        let window = arrived(&mut hub, Role::Window);
        hub.disconnect(window);
        hub.tick(2_000.0);
        assert_eq!(hub.ending(), None);
        assert_eq!(hub.due_in(), Duration::from_secs(1));
    }

    #[test]
    fn a_service_of_a_window_ends_a_moment_after_its_last_window() {
        let (mut hub, _audio) = hub_on(Config::default(), Lifetime::WithWindows);
        hub.tick(100.0);
        // Waiting for something that happens without anybody asking.
        assert_eq!(hub.due_in(), Duration::from_millis(100));
        let one = hub.connect(Role::Window);
        let other = hub.connect(Role::Window);
        assert_eq!(hub.due_in(), Duration::from_secs(1));
        hub.tick(200.0);
        hub.disconnect(one);
        hub.tick(300.0);
        assert_eq!(hub.ending(), None);

        // The last one goes. For a moment a window may still come back ...
        hub.disconnect(other);
        hub.tick(400.0);
        hub.tick(400.0 + LINGER_S - 0.1);
        assert_eq!(hub.ending(), None);
        let back = hub.connect(Role::Window);
        hub.tick(400.0 + 2.0 * LINGER_S);
        assert_eq!(hub.ending(), None);

        // ... and a command that looks in does not count as one, neither
        // when it comes nor when it goes.
        hub.disconnect(back);
        hub.tick(410.0);
        let tool = hub.connect(Role::Tool);
        hub.tick(410.0 + LINGER_S - 0.1);
        hub.disconnect(tool);
        assert_eq!(hub.ending(), None);
        hub.tick(410.0 + LINGER_S);
        assert_eq!(hub.ending(), Some(Ending::Unused));
    }

    #[test]
    fn a_service_whose_window_never_arrives_gives_up() {
        let (mut hub, _audio) = hub_on(Config::default(), Lifetime::WithWindows);
        hub.tick(50.0);
        let tool = hub.connect(Role::Tool);
        hub.tick(50.0 + ARRIVAL_PATIENCE_S - 0.1);
        hub.disconnect(tool);
        assert_eq!(hub.ending(), None);
        hub.tick(50.0 + ARRIVAL_PATIENCE_S);
        assert_eq!(hub.ending(), Some(Ending::Unused));

        // Asked to end at the same time, it was asked.
        let (mut hub, _audio) = hub_on(Config::default(), Lifetime::WithWindows);
        let tool = hub.connect(Role::Tool);
        hub.handle(tool, Request::Quit);
        hub.tick(0.0);
        hub.tick(ARRIVAL_PATIENCE_S);
        assert_eq!(hub.ending(), Some(Ending::Asked));
    }

    fn temporary_file(name: &str) -> PathBuf {
        let id = deinklang_engine::identity::ID;
        let path = std::env::temp_dir().join(format!("{id}-hub-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn changes_are_written_also_when_nobody_is_connected_any_more() {
        let path = temporary_file("saved.toml");
        let audio = Scripted::new(AudioState::Running);
        let core = Core::new(audio.clone(), Config::default(), Some(path.clone()));
        let file = Some(path.display().to_string());
        let mut hub = Hub::new(core, file.clone(), Lifetime::Stays);
        let window = hub.connect(Role::Window);
        let welcome = welcome_in(only(&told(&mut hub, window)));
        assert_eq!(welcome.service.config_file, file);

        hub.handle(window, set(&warmer(0.3)));
        hub.disconnect(window);
        // The change wants its tick in time, whoever is there.
        assert_eq!(hub.due_in(), Duration::from_millis(33));
        hub.tick(10.0);
        // And then the one with which it is written, and none in between.
        assert_eq!(hub.due_in(), Duration::from_secs_f64(SAVE_DELAY_S));
        hub.tick(10.0 + SAVE_DELAY_S - 0.01);
        assert_eq!(hub.due_in(), Duration::from_millis(33));
        assert!(!path.exists());
        hub.tick(10.0 + SAVE_DELAY_S);
        assert_eq!(Config::load(&path).unwrap(), warmer(0.3));
        assert_eq!(hub.due_in(), Duration::from_secs(1));

        // What is still waiting at the end is written at the end.
        let window = hub.connect(Role::Window);
        hub.handle(window, set(&warmer(0.6)));
        audio.script().watched_file = Some(path.clone());
        hub.close(Leaving::Asked);
        assert_eq!(Config::load(&path).unwrap(), warmer(0.6));
        // By the time the audio side hears of the end, it is on the disk.
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(audio.script().leavings, [Leaving::Asked]);
        assert_eq!(audio.script().file_at_leaving, Some(written));
        assert_eq!(hub.notice(), None);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_problem_with_saving_is_told_to_everybody_and_to_whoever_arrives() {
        // A file where the directory should be.
        let blocker = temporary_file("not-a-directory");
        std::fs::write(&blocker, "").unwrap();
        let audio = Scripted::new(AudioState::Running);
        let path = blocker.join("config.toml");
        let core = Core::new(audio, Config::default(), Some(path));
        let mut hub = Hub::new(core, None, Lifetime::Stays);
        let one = arrived(&mut hub, Role::Window);
        let other = arrived(&mut hub, Role::Tool);
        hub.handle(one, set(&warmer(0.3)));
        events(&mut hub);
        hub.tick(0.0);
        hub.tick(SAVE_DELAY_S);
        let reported = events(&mut hub);
        let notice = hub.notice().cloned().expect("a problem with saving");
        let told_of_it = Event::Notice(Some(notice.clone()));
        assert_eq!(reported, [(one, told_of_it.clone()), (other, told_of_it)]);

        let late = hub.connect(Role::Window);
        let welcome = welcome_in(only(&told(&mut hub, late)));
        assert_eq!(welcome.notice, Some(notice));
        drop(hub);
        std::fs::remove_file(&blocker).unwrap();
    }

    #[test]
    fn where_there_is_no_sound_only_a_change_wants_a_tick() {
        let audio = Scripted::new(AudioState::Failed(AudioError::Unsupported.into()));
        let core = Core::new(audio, Config::default(), None);
        let mut hub = Hub::new(core, None, Lifetime::Stays);
        let window = arrived(&mut hub, Role::Window);
        hub.tick(0.0);
        assert_eq!(hub.due_in(), NOTHING_DUE);
        hub.handle(window, set(&warmer(0.3)));
        assert_eq!(hub.due_in(), Duration::from_millis(33));
        hub.tick(1.0);
        hub.tick(1.0 + SAVE_DELAY_S);
        assert_eq!(hub.due_in(), NOTHING_DUE);
    }

    #[test]
    fn whoever_looks_hears_once_a_second_from_a_service_whose_microphone_failed() {
        for error in [AudioError::Backend("gone".into()), AudioError::Unsupported] {
            let audio = Scripted::new(AudioState::Failed(error.into()));
            let core = Core::new(audio.clone(), Config::default(), None);
            let mut hub = Hub::new(core, None, Lifetime::Stays);
            let window = arrived(&mut hub, Role::Window);
            hub.handle(window, Request::Watch(true));
            assert_eq!(hub.due_in(), SIGN_OF_LIFE);
            assert!(2 * SIGN_OF_LIFE < crate::client::Patience::default().silence);
            let _ = events(&mut hub);
            hub.tick(1.0);
            let heard = events(&mut hub);
            assert!(matches!(&heard[..], [(_, Event::Live(_))]), "{heard:?}");
            // With the microphone back the displays move again.
            audio.script().state = AudioState::Running;
            assert_eq!(hub.due_in(), DISPLAY_INTERVAL);
        }
    }

    #[test]
    fn the_displays_are_measured_wherever_there_can_be_sound() {
        let states = [
            (AudioState::Connecting, true),
            (AudioState::Running, true),
            (AudioState::Ready, true),
            // One program goes without the processing, the others do not.
            (AudioState::Failed(ProcessorTrouble::Faulted.into()), true),
            (AudioState::Failed(ProcessorTrouble::Outdated.into()), false),
            (AudioState::NotAttached, false),
        ];
        for (state, measured) in states {
            let audio = Scripted::new(state.clone());
            let core = Core::new(audio, Config::default(), None);
            let mut hub = Hub::new(core, None, Lifetime::Stays);
            let window = arrived(&mut hub, Role::Window);
            assert_eq!(hub.due_in(), SIGN_OF_LIFE, "{state:?}");
            hub.handle(window, Request::Watch(true));
            let expected = if measured {
                DISPLAY_INTERVAL
            } else {
                SIGN_OF_LIFE
            };
            assert_eq!(hub.due_in(), expected, "{state:?}");
        }
    }

    #[test]
    fn a_calibration_on_a_microphone_that_failed_gets_its_ticks_until_it_has_ended() {
        for error in [AudioError::Backend("gone".into()), AudioError::Unsupported] {
            let audio = Scripted::new(AudioState::Failed(error.into()));
            let core = Core::new(audio, Config::default(), None);
            let mut hub = Hub::new(core, None, Lifetime::Stays);
            let window = arrived(&mut hub, Role::Window);
            hub.tick(0.0);
            let resting = hub.due_in();
            assert!(resting >= SIGN_OF_LIFE);

            hub.handle(window, Request::StartCalibration { id: 1 });
            let _ = events(&mut hub);
            assert_eq!(hub.due_in(), DISPLAY_INTERVAL);
            hub.tick(1.0);
            assert_eq!(hub.due_in(), DISPLAY_INTERVAL);
            hub.tick(1.0 + SIGNAL_PATIENCE_S);
            let ended = Event::Calibration {
                id: 1,
                phase: Phase::Finished(Err(CalibrationError::NoSignal)),
                progress: 1.0,
            };
            assert_eq!(events(&mut hub), [(window, ended)]);
            assert_eq!(hub.due_in(), resting);
        }
    }

    #[test]
    fn a_predecessor_in_the_way_of_the_microphone_wants_quick_ticks() {
        let audio = Scripted::new(AudioState::Failed(
            deinklang_engine::Error::AlreadyRunning.into(),
        ));
        let core = Core::new(audio, Config::default(), None).expecting_a_predecessor();
        let mut hub = Hub::new(core, None, Lifetime::Stays);
        assert_eq!(hub.due_in(), Duration::from_millis(100));
        hub.tick(0.0);
        hub.tick(crate::core::PREDECESSOR_PATIENCE_S);
        assert_eq!(hub.due_in(), Duration::from_secs(1));
    }
}
