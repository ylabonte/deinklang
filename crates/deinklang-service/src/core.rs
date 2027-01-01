//! What the service knows and what it can do. No threads, no sockets, no
//! clock of its own and no notion of who is asking: whoever runs it says
//! what time it is, and [`crate::hub`] knows who is connected.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use deinklang_dsp::Settings;
use deinklang_dsp::calibration::{Error as CalibrationError, Frame};
use deinklang_engine::{Error as AudioError, InputDevice};

use crate::analysis::Analyzer;
use crate::audio::{Audio, Leaving};
use crate::client::Notify;
use crate::config::{Config, Error};
use crate::proto::{AudioState, Delivery, Live, Notice, Status, Trouble};
use crate::wizard::{Phase, Wizard};

/// A change is on disk no later than this long after it was made.
pub const SAVE_DELAY_S: f64 = 0.8;

/// How long a calibration waits for a microphone that delivers nothing,
/// before or in the middle of it.
pub const SIGNAL_PATIENCE_S: f64 = 3.0;

/// How long a core that expects a predecessor goes on trying when the
/// virtual microphone seems to belong to another instance, and how long
/// it waits between two tries. A service that has just ended, or was
/// killed, is still listed by the sound system for a moment.
pub const PREDECESSOR_PATIENCE_S: f64 = 2.0;
const PREDECESSOR_RETRY_S: f64 = 0.15;

/// Something that has changed, for whoever it concerns.
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    Status(Status),
    /// A problem that came up, or the news that it is gone.
    Notice(Option<Notice>),
    /// One moment of the displays, at every tick while watched.
    Live(Live),
    /// Where the calibration stands.
    Calibration {
        phase: Phase,
        progress: f32,
    },
}

/// Writes a configuration to its file, as [`Config::save`] does.
pub type Save = Box<dyn Fn(&Config, &Path) -> Result<(), Error> + Send>;

pub struct Core<A: Audio> {
    audio: A,
    config: Config,
    /// Where the configuration is kept; nowhere means it is never written.
    path: Option<PathBuf>,
    write: Save,
    /// What is on disk, to notice changes.
    saved: Config,
    changed_at: Option<f64>,
    notice: Option<Notice>,
    /// The parameters the audio side currently runs with.
    applied: Settings,
    bypass: bool,
    /// Whether an icon in the tray stands for this program.
    tray: bool,
    /// Whether somebody is looking at the displays.
    watched: bool,
    analyzer: Analyzer,
    wizard: Option<Wizard>,
    /// Since when a calibration has been recording without getting
    /// anything: counted from the first tick that brought it nothing.
    without_signal_since: Option<f64>,
    /// Whether the audio side was told that somebody listens.
    listening: bool,
    /// Whether another instance in the way of the virtual microphone is
    /// taken for one that is on its way out, and until when: set at the
    /// first tick after the microphone was opened.
    patient: bool,
    patient_until: Option<f64>,
    tried_at: f64,
    /// The time of the last tick.
    now: f64,
    /// What was reported last, to report changes only.
    reported_status: Option<Status>,
    reported_calibration: Option<(Phase, f32)>,
    scratch: Vec<f32>,
    frames: Vec<Frame>,
    reports: VecDeque<Report>,
}

impl<A: Audio> Core<A> {
    /// Opens the microphone with `config`.
    pub fn new(audio: A, config: Config, path: Option<PathBuf>) -> Self {
        let mut core = Self {
            analyzer: Analyzer::new(audio.rate() as f32),
            audio,
            saved: config.clone(),
            applied: config.effective_settings(),
            config,
            path,
            write: Box::new(Config::save),
            changed_at: None,
            notice: None,
            bypass: false,
            tray: false,
            watched: false,
            wizard: None,
            without_signal_since: None,
            listening: false,
            patient: false,
            patient_until: None,
            tried_at: 0.0,
            now: 0.0,
            reported_status: None,
            reported_calibration: None,
            scratch: Vec::new(),
            frames: Vec::new(),
            reports: VecDeque::new(),
        };
        core.start_audio();
        // Nobody is there to be told yet: whoever arrives asks how things
        // stand, and is told of what changes from then on.
        core.reported_status = Some(core.status());
        core
    }

    /// For the one instance that may run: if the virtual microphone seems
    /// to belong to another one, that is a predecessor the sound system
    /// has not forgotten yet. Such a core keeps trying for
    /// [`PREDECESSOR_PATIENCE_S`] before it reports the failure, and says
    /// that it is connecting meanwhile.
    #[must_use]
    pub fn expecting_a_predecessor(mut self) -> Self {
        self.patient = true;
        self.reported_status = Some(self.status());
        self
    }

    /// Has `write` do the writing: what the host of a service has for it
    /// ([`crate::host::Host::saving`]).
    #[must_use]
    pub fn saving_with(mut self, write: Save) -> Self {
        self.write = write;
        self
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// How the audio side is doing, and whether the original is passed on.
    pub fn status(&self) -> Status {
        let audio = match self.audio.state() {
            state if state == in_the_way() && self.still_patient() => AudioState::Connecting,
            state => state,
        };
        Status {
            audio,
            bypass: self.bypass,
            rate: self.audio.rate(),
            processed: self.audio.processed(),
            reach: self.audio.reach(),
            tray: self.tray,
        }
    }

    /// How other programs get the processed voice.
    pub fn delivery(&self) -> Delivery {
        self.audio.delivery()
    }

    /// The problem with saving that is still there, if there is one.
    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    /// Whether a change is waiting to be written.
    pub fn unsaved(&self) -> bool {
        self.config != self.saved
    }

    /// How many seconds after the last tick a change that is waiting to be
    /// written is due, if there is one. The first tick after it was made
    /// starts the clock, so that one is due at once.
    pub fn save_due_in(&self) -> Option<f64> {
        self.unsaved().then(|| {
            self.changed_at
                .map_or(0.0, |at| (at + SAVE_DELAY_S - self.now).max(0.0))
        })
    }

    /// Hands the audio side what wakes whoever looks ([`Audio::wake_with`]).
    pub fn wake_with(&mut self, wake: Notify) {
        self.audio.wake_with(wake);
    }

    /// Whether the audio side says so by itself when sound begins.
    pub fn wakes(&self) -> bool {
        self.audio.wakes()
    }

    /// Whether a calibration is recording.
    pub fn measuring(&self) -> bool {
        self.wizard.as_ref().is_some_and(Wizard::measuring)
    }

    /// Whether the microphone is being tried again and again, which wants
    /// ticks in quick succession.
    pub fn retrying(&self) -> bool {
        self.still_patient() && self.audio.state() == in_the_way()
    }

    /// Uses this configuration from now on, and remembers it.
    pub fn set_config(&mut self, config: Config) {
        let other_microphone = config.input != self.config.input;
        self.config = config;
        if other_microphone {
            self.start_audio();
        } else {
            self.apply_settings();
        }
        self.report();
    }

    /// Passes the microphone on untouched, or processes it again.
    pub fn set_bypass(&mut self, bypass: bool) {
        self.bypass = bypass;
        self.audio.set_bypass(bypass);
        self.report();
    }

    /// Takes note of whether an icon in the tray stands for this program.
    pub fn set_tray(&mut self, there: bool) {
        self.tray = there;
        self.report();
    }

    /// Starts or stops reporting what the displays show.
    pub fn watch(&mut self, watch: bool) {
        let begins = watch && !self.watched;
        self.watched = watch;
        self.listen_if_anybody_does();
        if begins {
            // A measurement that runs meanwhile has kept reading
            // the microphone and must not lose a piece of it.
            self.forget_what_piled_up(!self.measuring());
            self.analyzer = Analyzer::new(self.audio.rate() as f32);
        }
    }

    /// Opens the microphone again.
    pub fn restart_audio(&mut self) {
        self.start_audio();
        self.report();
    }

    /// The microphones that can be used, if they can be listed right now.
    /// If not, the status already says what is wrong.
    pub fn inputs(&self) -> Option<Vec<InputDevice>> {
        self.audio.inputs()
    }

    /// Which of them a program gets that names none, if the system says so.
    pub fn default_input(&self) -> Option<String> {
        self.audio.default_input()
    }

    /// Records the room and then the voice, and works out the calibration.
    pub fn start_calibration(&mut self) {
        let mut wizard = Wizard::new();
        wizard.start();
        self.wizard = Some(wizard);
        self.without_signal_since = None;
        self.listen_if_anybody_does();
        if !self.watched {
            self.forget_what_piled_up(true);
        }
        // Also if the one before stood exactly where this one starts:
        // whoever started it is told that it runs.
        self.reported_calibration = None;
        self.report();
    }

    /// Drops the calibration, running or finished.
    pub fn end_calibration(&mut self) {
        self.wizard = None;
        self.listen_if_anybody_does();
        self.report();
    }

    /// Does what is due at `now` (seconds on any steady clock). Call it at
    /// the rate of the displays while watched; once a second is enough
    /// otherwise.
    pub fn tick(&mut self, now: f64) {
        self.now = now;
        self.audio.poll();
        self.try_again_after_a_predecessor();
        // First, so that whoever listens learns that audio has stopped
        // before it gets displays without audio.
        self.report();

        if self.watched {
            let meters = self.audio.meters().filter(|meters| meters.active);
            self.scratch.clear();
            self.audio.read_output(&mut self.scratch);
            let rate = self.audio.rate() as f32;
            if self.analyzer.sample_rate() != rate {
                self.analyzer = Analyzer::new(rate);
            }
            self.analyzer.push(&self.scratch);
            let bands = self.analyzer.bands().map(Box::new);
            self.reports.push_back(Report::Live(Live { meters, bands }));
        }
        if self.watched || self.measuring() {
            self.frames.clear();
            self.audio.read_frames(&mut self.frames);
            self.measure();
        }

        if self.config != self.saved {
            let changed_at = *self.changed_at.get_or_insert(now);
            if now - changed_at >= SAVE_DELAY_S {
                self.save();
            }
        }
        self.report();
    }

    /// Gives the calibration that is recording what has been read, and
    /// ends it if there has been nothing for too long: whoever started it
    /// waits for a bar that would never move.
    fn measure(&mut self) {
        let Some(wizard) = self.wizard.as_mut().filter(|wizard| wizard.measuring()) else {
            return;
        };
        if self.frames.is_empty() {
            let since = *self.without_signal_since.get_or_insert(self.now);
            if self.now - since >= SIGNAL_PATIENCE_S {
                wizard.fail(CalibrationError::NoSignal);
            }
        } else {
            self.without_signal_since = None;
            wizard.feed(&self.frames);
        }
        self.listen_if_anybody_does();
    }

    /// Tells the audio side when somebody begins to need what it hears,
    /// and when nobody does any more.
    fn listen_if_anybody_does(&mut self) {
        let wanted = self.watched || self.measuring();
        if wanted != self.listening {
            self.listening = wanted;
            self.audio.listen(wanted);
        }
    }

    /// The next report, oldest first.
    pub fn next_report(&mut self) -> Option<Report> {
        self.reports.pop_front()
    }

    /// Writes the configuration to disk if it has changed, or if the last
    /// attempt to write it failed.
    pub fn save(&mut self) {
        self.changed_at = None;
        if self.config == self.saved && self.notice.is_none() {
            return;
        }
        self.saved = self.config.clone();
        if let Some(path) = &self.path {
            let notice = (self.write)(&self.config, path).err().map(Notice::NotSaved);
            // Every failure is reported, also one like the last: whoever
            // put the message away has to learn that it still holds.
            if notice.is_some() || self.notice.is_some() {
                self.reports.push_back(Report::Notice(notice.clone()));
            }
            self.notice = notice;
        }
    }

    /// The end of everything, in order: writes what is still to be
    /// written, and tells the audio side why it goes.
    pub fn leave(&mut self, why: Leaving) {
        self.save();
        self.audio.leave(why);
    }

    fn start_audio(&mut self) {
        let settings = self.config.effective_settings();
        self.audio.start(self.config.input.as_deref(), &settings);
        self.audio.set_bypass(self.bypass);
        self.applied = settings;
        // Patience starts over with every opening that was asked for.
        self.patient_until = None;
        self.tried_at = self.now;
        // A measurement must not mix what two streams delivered.
        if let Some(wizard) = &mut self.wizard
            && wizard.measuring()
        {
            wizard.start();
            self.without_signal_since = None;
        }
    }

    /// Whether another instance in the way would still be taken for a
    /// predecessor on its way out.
    fn still_patient(&self) -> bool {
        self.patient && self.patient_until.is_none_or(|until| self.now < until)
    }

    /// Opens the microphone once more if the last try found a predecessor
    /// in the way and the time for that is not over.
    fn try_again_after_a_predecessor(&mut self) {
        if !self.patient || self.audio.state() != in_the_way() {
            return;
        }
        let until = *self
            .patient_until
            .get_or_insert(self.now + PREDECESSOR_PATIENCE_S);
        if self.now < until && self.now - self.tried_at >= PREDECESSOR_RETRY_S {
            let settings = self.applied;
            self.audio.start(self.config.input.as_deref(), &settings);
            self.audio.set_bypass(self.bypass);
            self.tried_at = self.now;
        }
    }

    fn apply_settings(&mut self) {
        let settings = self.config.effective_settings();
        if settings != self.applied {
            self.audio.set_settings(&settings);
            self.applied = settings;
        }
    }

    /// While nobody reads, the meters keep collecting extremes and the
    /// signal taps hold on to the oldest two seconds. Neither is what
    /// somebody who starts looking now should see.
    fn forget_what_piled_up(&mut self, input_too: bool) {
        let _ = self.audio.meters();
        if input_too {
            self.frames.clear();
            self.audio.read_frames(&mut self.frames);
        }
        self.scratch.clear();
        self.audio.read_output(&mut self.scratch);
    }

    /// Reports what has changed since the last report.
    fn report(&mut self) {
        let status = self.status();
        if self.reported_status.as_ref() != Some(&status) {
            self.reports.push_back(Report::Status(status.clone()));
            self.reported_status = Some(status);
        }

        let calibration = self
            .wizard
            .as_ref()
            .map(|wizard| (wizard.phase().clone(), wizard.progress()));
        if calibration != self.reported_calibration {
            if let Some((phase, progress)) = calibration.clone() {
                self.reports
                    .push_back(Report::Calibration { phase, progress });
            }
            self.reported_calibration = calibration;
        }
    }
}

/// How the audio side is doing while another instance has what it needs.
const fn in_the_way() -> AudioState {
    AudioState::Failed(Trouble::Engine(AudioError::AlreadyRunning))
}

impl<A: Audio> Drop for Core<A> {
    fn drop(&mut self) {
        // Whatever ends the service: the last changes get one more try.
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use deinklang_dsp::calibration;
    use deinklang_engine::{InputDevice, MeterSnapshot, SAMPLE_RATE};

    use super::*;
    use crate::analysis::{POINTS, frequency};
    use crate::attach::Reach;
    use crate::audio::Scripted;
    use crate::config::Fault;
    use crate::proto::AudioState;

    /// What the tests below call a report.
    use Report as Event;

    const FS: f32 = SAMPLE_RATE as f32;

    fn core(config: Config, path: Option<PathBuf>) -> (Core<Scripted>, Scripted) {
        let audio = Scripted::new(AudioState::Running);
        (Core::new(audio.clone(), config, path), audio)
    }

    fn events(core: &mut Core<Scripted>) -> Vec<Event> {
        std::iter::from_fn(|| core.next_report()).collect()
    }

    fn tone(hz: f32, amplitude: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| amplitude * (std::f32::consts::TAU * hz * n as f32 / FS).sin())
            .collect()
    }

    fn noise(amplitude: f32, len: usize) -> Vec<f32> {
        let mut state = 7_u32;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                amplitude * ((state as f32 / u32::MAX as f32) * 2.0 - 1.0)
            })
            .collect()
    }

    /// Checks a result against what evaluating the two recordings one by
    /// one gives. The low cut runs on from the room into the voice here,
    /// so the first frame of the voice is not to the last bit the same.
    #[track_caller]
    fn assert_same(phase: &Phase, expected: &calibration::Report) {
        let Phase::Finished(Ok(report)) = phase else {
            panic!("{phase:?}");
        };
        for (measured, expected) in [
            (report.noise_floor_db, expected.noise_floor_db),
            (report.speech_level_db, expected.speech_level_db),
            (report.speech_peak_db, expected.speech_peak_db),
            (
                report.calibration.input_gain_db,
                expected.calibration.input_gain_db,
            ),
            (
                report.calibration.noise_floor_db,
                expected.calibration.noise_floor_db,
            ),
        ] {
            assert!(
                (measured - expected).abs() < 0.001,
                "{measured} instead of {expected}"
            );
        }
        assert_eq!(report.hints, expected.hints);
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

    /// The reason of a stream that the audio system has ended.
    fn gone() -> deinklang_engine::Error {
        deinklang_engine::Error::Backend("gone".into())
    }

    fn temporary_file(name: &str) -> PathBuf {
        let id = deinklang_engine::identity::ID;
        let path = std::env::temp_dir().join(format!("{id}-core-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn the_microphone_is_opened_with_the_configuration() {
        let mut config = Config {
            input: Some("alsa_input.test".into()),
            ..Config::default()
        };
        config.macros.density = 0.9;
        let (_core, audio) = core(config.clone(), None);
        let script = audio.script();
        assert_eq!(script.starts, [Some("alsa_input.test".to_owned())]);
        assert_eq!(script.settings, config.effective_settings());
    }

    #[test]
    fn what_is_in_force_can_be_asked_for_and_is_reported_when_it_changes() {
        let mut config = Config::default();
        config.macros.warmth = 0.4;
        let (mut core, _audio) = core(config.clone(), None);
        core.set_bypass(true);
        let status = Status {
            audio: AudioState::Running,
            bypass: true,
            rate: SAMPLE_RATE,
            processed: None,
            reach: Reach::Every,
            tray: false,
        };
        assert_eq!(events(&mut core), [Event::Status(status.clone())]);
        assert_eq!(*core.config(), config);
        assert_eq!(core.status(), status);
        assert_eq!(core.notice(), None);
        assert!(!core.unsaved() && !core.measuring() && !core.retrying());
        // Nothing is repeated while nothing changes.
        core.tick(1.0);
        assert_eq!(events(&mut core), []);
    }

    #[test]
    fn a_change_to_the_microphone_that_is_processed_in_place_is_reported() {
        let (mut core, audio) = core(Config::default(), None);
        let microphone = InputDevice {
            id: "{0.0.1}".into(),
            name: "Scarlett 2i2".into(),
        };
        let mut expected = core.status();
        audio.script().state = AudioState::Ready;
        audio.script().processed = Some(microphone.clone());
        core.tick(0.0);
        expected.audio = AudioState::Ready;
        expected.processed = Some(microphone);
        assert_eq!(events(&mut core), [Event::Status(expected.clone())]);

        audio.script().reach = Reach::NotEvery;
        core.tick(1.0);
        expected.reach = Reach::NotEvery;
        assert_eq!(events(&mut core), [Event::Status(expected)]);
        core.tick(2.0);
        assert_eq!(events(&mut core), []);
    }

    #[test]
    fn new_parameters_reach_the_audio_side_once() {
        let (mut core, audio) = core(Config::default(), None);
        let mut config = Config::default();
        config.macros.density = 0.9;
        core.set_config(config.clone());
        assert_eq!(audio.script().settings, config.effective_settings());
        assert_eq!(audio.script().settings_changes, 1);

        // The same again, and a change that leaves the parameters alone
        // (the expert parameters are not in charge), cost nothing.
        core.set_config(config.clone());
        config.settings.compressor.ratio = 9.0;
        core.set_config(config.clone());
        assert_eq!(audio.script().settings_changes, 1);
        assert_eq!(audio.script().starts.len(), 1);
        assert_eq!(*core.config(), config);
    }

    #[test]
    fn another_microphone_opens_the_audio_side_again() {
        let (mut core, audio) = core(Config::default(), None);
        core.set_bypass(true);
        audio.script().bypass = false;

        let mut config = Config {
            input: Some("usb-mic".into()),
            ..Config::default()
        };
        config.macros.density = 0.2;
        core.set_config(config.clone());
        let script = audio.script();
        assert_eq!(script.starts, [None, Some("usb-mic".to_owned())]);
        // The new stream starts with the new parameters, and still passes
        // the original on.
        assert_eq!(script.settings, config.effective_settings());
        assert_eq!(script.settings_changes, 0);
        assert!(script.bypass);
    }

    #[test]
    fn a_failure_is_reported_once_and_the_microphone_can_be_opened_again() {
        let (mut core, audio) = core(Config::default(), None);
        core.tick(0.0);
        events(&mut core);

        audio.script().state = AudioState::Failed(gone().into());
        core.tick(1.0);
        assert_eq!(
            events(&mut core),
            [Event::Status(Status {
                audio: AudioState::Failed(gone().into()),
                bypass: false,
                rate: SAMPLE_RATE,
                processed: None,
                reach: Reach::Every,
                tray: false,
            })]
        );
        core.tick(2.0);
        assert_eq!(events(&mut core), []);

        audio.script().state = AudioState::Running;
        core.restart_audio();
        assert_eq!(audio.script().starts.len(), 2);
        assert_eq!(
            events(&mut core),
            [Event::Status(Status {
                audio: AudioState::Running,
                bypass: false,
                rate: SAMPLE_RATE,
                processed: None,
                reach: Reach::Every,
                tray: false,
            })]
        );
    }

    #[test]
    fn the_microphones_are_listed_on_request() {
        let (core, audio) = core(Config::default(), None);
        let devices = vec![InputDevice {
            id: "usb-mic".into(),
            name: "USB microphone".into(),
        }];
        audio.script().inputs = Some(devices.clone());
        assert_eq!(core.inputs(), Some(devices));
        // If they cannot be listed, there is no list.
        audio.script().inputs = None;
        assert_eq!(core.inputs(), None);
    }

    #[test]
    fn nothing_is_read_while_nobody_looks() {
        let (mut core, audio) = core(Config::default(), None);
        audio.script().meters = Some(speaking());
        for second in 0..10 {
            core.tick(f64::from(second));
        }
        let script = audio.script();
        assert_eq!(script.meter_readings, 0);
        assert_eq!(script.signal_readings, 0);
    }

    #[test]
    fn the_displays_get_what_happens_from_now_on() {
        let (mut core, audio) = core(Config::default(), None);
        // What piled up before anybody looked ...
        audio.script().meters = Some(MeterSnapshot {
            input_peak_db: 0.0,
            ..speaking()
        });
        audio.script().output = tone(5_000.0, 0.9, 8_192);
        core.watch(true);
        events(&mut core);

        // ... is not shown: with nothing new, the displays get nothing.
        core.tick(0.0);
        assert_eq!(
            events(&mut core),
            [Event::Live(Live {
                meters: None,
                bands: None
            })]
        );

        audio.script().meters = Some(speaking());
        audio.script().output = tone(1_000.0, 0.5, 8_192);
        core.tick(0.033);
        let reported = events(&mut core);
        let [Event::Live(live)] = reported.as_slice() else {
            panic!("{reported:?}");
        };
        assert_eq!(live.meters, Some(speaking()));
        let bands = live.bands.as_deref().unwrap();
        let loudest = (0..POINTS)
            .max_by(|&a, &b| bands[a].total_cmp(&bands[b]))
            .unwrap();
        assert!((frequency(loudest) / 1_000.0).log2().abs() < 0.08);

        // Meters from a moment without audio are no meters.
        audio.script().meters = Some(MeterSnapshot {
            active: false,
            ..speaking()
        });
        core.tick(0.066);
        assert_eq!(
            events(&mut core),
            [Event::Live(Live {
                meters: None,
                bands: None
            })]
        );

        core.watch(false);
        let readings = audio.script().signal_readings;
        core.tick(0.1);
        assert_eq!(events(&mut core), []);
        assert_eq!(audio.script().signal_readings, readings);
    }

    #[test]
    fn calibration_measures_what_the_microphone_delivers() {
        let (mut core, audio) = core(Config::default(), None);
        core.watch(true);
        events(&mut core);
        let silence = noise(0.001, 3 * 48_000);
        let speech = tone(220.0, 0.05, 8 * 48_000);
        let expected = calibration::analyze(FS, &silence, &speech).unwrap();

        // Sound from before the start does not count.
        audio.script().input = tone(220.0, 0.9, 48_000);
        core.tick(0.0);
        core.start_calibration();
        let mut seen = Vec::new();
        let mut now = 0.0;
        for block in silence.chunks(1_600).chain(speech.chunks(1_600)) {
            audio.script().input = block.to_vec();
            now += 1.0 / 30.0;
            core.tick(now);
            seen.extend(
                events(&mut core)
                    .into_iter()
                    .filter_map(|event| match event {
                        Event::Calibration { phase, progress } => Some((phase, progress)),
                        _ => None,
                    }),
            );
        }
        assert_eq!(seen.first(), Some(&(Phase::Silence, 0.0)));
        let halfway = seen
            .iter()
            .find(|(phase, progress)| *phase == Phase::Speech && *progress >= 0.5)
            .unwrap();
        assert!(halfway.1 < 0.51);
        let (result, progress) = seen.last().unwrap();
        assert_same(result, &expected);
        assert_eq!(*progress, 1.0);
        // Progress never goes back within a phase, and every step is new.
        assert!(seen.windows(2).all(|pair| pair[0] != pair[1]));

        // The result stays until the window lets go of it.
        core.tick(now + 1.0);
        assert!(
            !events(&mut core)
                .iter()
                .any(|event| matches!(event, Event::Calibration { .. }))
        );
        core.end_calibration();
        core.start_calibration();
        assert!(events(&mut core).contains(&Event::Calibration {
            phase: Phase::Silence,
            progress: 0.0
        }));
    }

    #[test]
    fn changes_are_written_after_a_moment_and_at_the_end() {
        let path = temporary_file("saved.toml");
        let (mut core, _audio) = core(Config::default(), Some(path.clone()));
        core.tick(0.0);
        events(&mut core);
        let mut config = Config::default();
        config.macros.presence = 0.5;
        core.set_config(config.clone());
        assert!(core.unsaved());

        core.tick(10.0);
        core.tick(10.0 + SAVE_DELAY_S - 0.01);
        assert!(!path.exists());
        core.tick(10.0 + SAVE_DELAY_S);
        assert_eq!(Config::load(&path).unwrap(), config);
        // Nothing went wrong, so there is nothing to say.
        assert_eq!(events(&mut core), []);

        // A change that is still waiting when the service ends is kept.
        config.macros.presence = -0.5;
        core.set_config(config.clone());
        core.tick(20.0);
        drop(core);
        assert_eq!(Config::load(&path).unwrap(), config);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn every_write_that_fails_is_reported() {
        // A file where the directory should be.
        let blocker = temporary_file("not-a-directory");
        std::fs::write(&blocker, "").unwrap();
        let (mut core, _audio) = core(Config::default(), Some(blocker.join("config.toml")));
        events(&mut core);

        let mut config = Config::default();
        for (step, warmth) in [0.1, 0.2].into_iter().enumerate() {
            config.macros.warmth = warmth;
            core.set_config(config.clone());
            core.tick(step as f64 * 10.0);
            core.tick(step as f64 * 10.0 + SAVE_DELAY_S);
        }
        let notices: Vec<_> = events(&mut core)
            .into_iter()
            .filter(|event| matches!(event, Event::Notice(_)))
            .collect();
        // Once per failed write, so that a message put away comes back.
        let [
            Event::Notice(Some(Notice::NotSaved(reason))),
            Event::Notice(Some(Notice::NotSaved(again))),
        ] = notices.as_slice()
        else {
            panic!("{notices:?}");
        };
        // The reason names what is in the way, in the words of the system.
        assert_eq!(reason.path, blocker);
        assert!(matches!(reason.fault, Fault::System(_)), "{reason:?}");
        assert_eq!(reason, again);

        // Whoever arrives later can ask.
        assert_eq!(core.notice(), Some(&Notice::NotSaved(reason.clone())));
        drop(core);
        std::fs::remove_file(&blocker).unwrap();
    }
    #[test]
    fn a_write_that_failed_is_tried_again_at_the_end() {
        let directory = temporary_file("appears-later");
        let path = directory.join("config.toml");
        let (mut core, _audio) = core(Config::default(), Some(path.clone()));
        let mut config = Config::default();
        config.macros.air = 0.9;
        core.set_config(config.clone());
        // In the way at first: a file where the directory belongs.
        std::fs::write(&directory, "").unwrap();
        core.tick(0.0);
        core.tick(SAVE_DELAY_S);
        assert!(
            events(&mut core)
                .iter()
                .any(|e| matches!(e, Event::Notice(Some(_))))
        );

        std::fs::remove_file(&directory).unwrap();
        core.save();
        assert_eq!(Config::load(&path).unwrap(), config);
        assert_eq!(events(&mut core), [Event::Notice(None)]);
        // And once it is written, it is not written again.
        std::fs::remove_dir_all(&directory).unwrap();
        drop(core);
        assert!(!directory.exists());
    }

    #[test]
    fn a_measurement_survives_a_pause_of_the_displays_in_one_piece() {
        let (mut core, audio) = core(Config::default(), None);
        core.watch(true);
        core.start_calibration();
        // On display before the pause: a high tone.
        audio.script().output = tone(5_000.0, 0.9, 8_192);
        core.tick(0.0);
        core.watch(false);
        let silence = noise(0.001, 3 * 48_000);
        let speech = tone(220.0, 0.05, 8 * 48_000);
        let expected = calibration::analyze(FS, &silence, &speech).unwrap();
        let recording: Vec<f32> = silence.iter().chain(&speech).copied().collect();
        let (first, rest) = recording.split_at(100_000);

        audio.script().input = first.to_vec();
        core.tick(1.0);
        // What arrives before the displays come back belongs to it too.
        audio.script().input = rest[..20_000].to_vec();
        core.watch(true);
        audio.script().input.extend_from_slice(&rest[20_000..]);
        audio.script().output = tone(1_000.0, 0.5, 1_024);
        events(&mut core);
        core.tick(2.0);
        let reported = events(&mut core);
        let result = reported.iter().find_map(|event| match event {
            Event::Calibration { phase, .. } => Some(phase),
            _ => None,
        });
        assert_same(result.unwrap(), &expected);
        // The spectrum starts afresh: nothing of the high tone is left.
        let bands = reported
            .iter()
            .find_map(|event| match event {
                Event::Live(live) => live.bands.as_deref(),
                _ => None,
            })
            .unwrap();
        let near = |hz: f32| {
            let off = |i: usize| (frequency(i) / hz).log2().abs();
            (0..POINTS)
                .min_by(|&a, &b| off(a).total_cmp(&off(b)))
                .unwrap()
        };
        assert!(bands[near(5_000.0)] < bands[near(1_000.0)] - 20.0);
    }

    #[test]
    fn a_measurement_starts_over_with_another_microphone() {
        let (mut core, audio) = core(Config::default(), None);
        core.watch(true);
        core.start_calibration();
        audio.script().input = tone(220.0, 0.5, 2 * 48_000);
        core.tick(0.0);
        events(&mut core);

        core.set_config(Config {
            input: Some("usb-mic".into()),
            ..Config::default()
        });
        assert_eq!(
            events(&mut core),
            [Event::Calibration {
                phase: Phase::Silence,
                progress: 0.0
            }]
        );
    }

    #[test]
    fn a_stream_that_ends_is_reported_before_the_displays() {
        let (mut core, audio) = core(Config::default(), None);
        core.watch(true);
        events(&mut core);
        audio.script().state = AudioState::Failed(gone().into());
        core.tick(1.0);
        assert!(matches!(events(&mut core).first(), Some(Event::Status(_))));
    }

    #[test]
    fn a_measurement_nobody_watches_starts_with_fresh_sound_too() {
        let (mut core, audio) = core(Config::default(), None);
        // Piled up while nobody was reading.
        audio.script().input = tone(220.0, 0.9, 48_000);
        core.start_calibration();
        assert!(audio.script().input.is_empty());
        events(&mut core);
        core.tick(0.0);
        assert_eq!(events(&mut core), []);

        // What comes from now on counts: a third of the three seconds.
        audio.script().input = noise(0.001, 48_000);
        core.tick(1.0);
        let reported = events(&mut core);
        assert!(
            matches!(
                reported.as_slice(),
                [Event::Calibration { phase: Phase::Silence, progress }]
                    if (progress - 1.0 / 3.0).abs() < 1e-3
            ),
            "{reported:?}"
        );
    }

    /// What was reported of a calibration.
    fn calibrations(core: &mut Core<Scripted>) -> Vec<Phase> {
        let reported = events(core).into_iter();
        let phases = reported.filter_map(|event| match event {
            Event::Calibration { phase, .. } => Some(phase),
            _ => None,
        });
        phases.collect()
    }

    #[test]
    fn a_calibration_that_hears_nothing_ends_and_says_so() {
        let failed = [Phase::Finished(Err(calibration::Error::NoSignal))];
        for watched in [true, false] {
            let (mut core, audio) = core(Config::default(), None);
            // The last tick was long ago: the wait is counted from the
            // first one after the start.
            core.tick(10.0);
            core.watch(watched);
            core.start_calibration();
            core.tick(100.0);
            core.tick(100.0 + SIGNAL_PATIENCE_S - 0.1);
            assert_eq!(calibrations(&mut core), [Phase::Silence]);
            assert!(core.measuring());
            // Something at last: the patience starts over. Less than a
            // frame is not something, however often it comes.
            audio.script().input = noise(0.001, 48_000);
            core.tick(103.0);
            assert_eq!(calibrations(&mut core), [Phase::Silence]);
            core.tick(103.1);
            audio.script().input = noise(0.001, 100);
            core.tick(103.1 + SIGNAL_PATIENCE_S - 0.1);
            assert!(core.measuring());
            core.tick(103.1 + SIGNAL_PATIENCE_S);
            assert_eq!(calibrations(&mut core), failed);
            assert!(!core.measuring());

            // It has ended: nothing that comes now changes that, until
            // it is started again.
            audio.script().input = noise(0.001, 48_000);
            core.tick(120.0);
            assert_eq!(calibrations(&mut core), []);
            core.start_calibration();
            core.tick(130.0);
            assert_eq!(calibrations(&mut core), [Phase::Silence]);
        }
    }

    #[test]
    fn a_microphone_that_goes_silent_while_the_voice_is_recorded_ends_the_calibration() {
        let (mut core, audio) = core(Config::default(), None);
        core.start_calibration();
        audio.script().input = noise(0.001, 4 * 48_000);
        core.tick(1.0);
        core.tick(2.0);
        assert_eq!(calibrations(&mut core), [Phase::Silence, Phase::Speech]);
        core.tick(2.0 + SIGNAL_PATIENCE_S);
        let failed = Phase::Finished(Err(calibration::Error::NoSignal));
        assert_eq!(calibrations(&mut core), [failed]);
    }

    #[test]
    fn another_microphone_gets_the_whole_patience() {
        let (mut core, _audio) = core(Config::default(), None);
        core.start_calibration();
        core.tick(1.0);
        core.tick(3.0);
        core.restart_audio();
        core.tick(1.0 + SIGNAL_PATIENCE_S);
        assert!(core.measuring());
        core.tick(1.0 + 2.0 * SIGNAL_PATIENCE_S);
        assert!(!core.measuring());
    }

    #[test]
    fn the_audio_side_is_told_when_somebody_listens_and_when_nobody_does() {
        let (mut core, audio) = core(Config::default(), None);
        let told = || std::mem::take(&mut audio.script().listens);
        core.tick(0.0);
        assert!(told().is_empty());
        core.watch(true);
        core.watch(true);
        assert_eq!(told(), [true]);
        // The displays go, the calibration still records.
        core.start_calibration();
        core.watch(false);
        assert!(told().is_empty());
        core.end_calibration();
        assert_eq!(told(), [false]);
        // It also ends by itself, with a result or without.
        core.start_calibration();
        assert_eq!(told(), [true]);
        audio.script().input = noise(0.001, 11 * 48_000);
        core.tick(1.0);
        assert_eq!(told(), [false]);
        core.start_calibration();
        core.tick(2.0);
        core.tick(2.0 + SIGNAL_PATIENCE_S);
        assert_eq!(told(), [true, false]);
        // With the result on display, nothing is read for nobody.
        let readings = audio.script().signal_readings;
        core.tick(9.0);
        assert_eq!(audio.script().signal_readings, readings);
    }

    #[test]
    fn everything_goes_by_the_rate_the_audio_side_runs_at() {
        let at = |rate: f32, hz: f32, len: usize| -> Vec<f32> {
            (0..len)
                .map(|n| 0.5 * (std::f32::consts::TAU * hz * n as f32 / rate).sin())
                .collect()
        };
        let (mut core, audio) = core(Config::default(), None);
        assert_eq!(core.status().rate, SAMPLE_RATE);
        core.watch(true);
        core.start_calibration();
        events(&mut core);

        // It changes while the displays are watched.
        audio.script().rate = 44_100;
        audio.script().output = at(44_100.0, 1_000.0, 8_192);
        audio.script().input = noise(0.001, 44_100);
        core.tick(1.0);
        let reported = events(&mut core);
        let status = Status {
            audio: AudioState::Running,
            bypass: false,
            rate: 44_100,
            processed: None,
            reach: Reach::Every,
            tray: false,
        };
        assert_eq!(reported.first(), Some(&Event::Status(status)));
        let bands = reported.iter().find_map(|event| match event {
            Event::Live(live) => live.bands.as_deref(),
            _ => None,
        });
        let expected = {
            let mut analyzer = Analyzer::new(44_100.0);
            analyzer.push(&at(44_100.0, 1_000.0, 8_192));
            analyzer.bands().unwrap()
        };
        assert_eq!(bands, Some(&expected));
        // One second of three is one second at this rate too.
        let second = Event::Calibration {
            phase: Phase::Silence,
            progress: 1.0 / 3.0,
        };
        assert_eq!(reported.last(), Some(&second));
    }

    #[test]
    fn a_calibration_that_starts_where_the_last_one_stood_is_reported_too() {
        let (mut core, _audio) = core(Config::default(), None);
        core.start_calibration();
        assert!(core.measuring());
        events(&mut core);
        core.start_calibration();
        assert_eq!(
            events(&mut core),
            [Event::Calibration {
                phase: Phase::Silence,
                progress: 0.0
            }]
        );
        core.end_calibration();
        assert!(!core.measuring());
        assert_eq!(events(&mut core), []);
    }

    /// The one instance that may run takes another one in the way of the
    /// virtual microphone for its predecessor, which the sound system
    /// forgets within moments.
    #[test]
    fn a_predecessor_in_the_way_is_waited_for_before_it_counts_as_a_failure() {
        let another = AudioState::Failed(AudioError::AlreadyRunning.into());
        let failed = |bypass| Status {
            audio: another.clone(),
            bypass,
            rate: SAMPLE_RATE,
            processed: None,
            reach: Reach::Every,
            tray: false,
        };
        let connecting = Status {
            audio: AudioState::Connecting,
            bypass: false,
            rate: SAMPLE_RATE,
            processed: None,
            reach: Reach::Every,
            tray: false,
        };
        assert_ne!(connecting, failed(false));

        // Without a predecessor to expect, it is what it looks like.
        let audio = Scripted::new(another.clone());
        let mut core = Core::new(audio.clone(), Config::default(), None);
        assert_eq!(core.status(), failed(false));
        assert!(!core.retrying());
        core.tick(0.0);
        core.tick(1.0);
        assert_eq!(audio.script().starts.len(), 1);
        assert_eq!(events(&mut core), []);

        // With one, the microphone is tried again and again, and the
        // status says that it is on its way.
        let audio = Scripted::new(another.clone());
        let core = Core::new(audio.clone(), Config::default(), None);
        let mut core = core.expecting_a_predecessor();
        assert_eq!(core.status(), connecting);
        assert!(core.retrying());
        core.tick(10.0);
        assert_eq!(audio.script().starts.len(), 2);
        // Not at every tick ...
        core.tick(10.05);
        assert_eq!(audio.script().starts.len(), 2);
        core.tick(10.2);
        assert_eq!(audio.script().starts.len(), 3);
        assert_eq!(events(&mut core), []);

        // ... and when the predecessor has gone, it is as if it had
        // never been there.
        audio.script().state = AudioState::Running;
        core.tick(10.4);
        assert!(!core.retrying());
        let running = Status {
            audio: AudioState::Running,
            bypass: false,
            rate: SAMPLE_RATE,
            processed: None,
            reach: Reach::Every,
            tray: false,
        };
        assert_eq!(events(&mut core), [Event::Status(running)]);
        assert_eq!(audio.script().starts.len(), 3);

        // One that stays is another instance after all, and reported.
        let audio = Scripted::new(another.clone());
        let core = Core::new(audio.clone(), Config::default(), None);
        let mut core = core.expecting_a_predecessor();
        core.set_bypass(true);
        events(&mut core);
        core.tick(0.0);
        core.tick(PREDECESSOR_PATIENCE_S - 0.1);
        assert_eq!(events(&mut core), []);
        let tries = audio.script().starts.len();
        core.tick(PREDECESSOR_PATIENCE_S);
        assert_eq!(events(&mut core), [Event::Status(failed(true))]);
        assert!(!core.retrying());
        core.tick(PREDECESSOR_PATIENCE_S + 1.0);
        assert_eq!(audio.script().starts.len(), tries);
        // Every try passed the original on, as was asked.
        assert!(audio.script().bypass);

        // Asking for the microphone again starts the patience over.
        core.restart_audio();
        assert_eq!(core.status().audio, AudioState::Connecting);
        assert!(core.retrying());
    }
}
