//! What the service knows and what it does with a request. No threads, no
//! sockets and no clock of its own: whoever runs it says what time it is.

use std::collections::VecDeque;
use std::path::PathBuf;

use deinklang_dsp::Settings;
use deinklang_engine::SAMPLE_RATE;

use crate::analysis::Analyzer;
use crate::audio::Audio;
use crate::config::Config;
use crate::proto::{Event, Live, Notice, Request, Status};
use crate::wizard::{Phase, Wizard};

/// A change is on disk no later than this long after it was made.
pub const SAVE_DELAY_S: f64 = 0.8;

pub struct Core<A: Audio> {
    audio: A,
    config: Config,
    /// Where the configuration is kept; nowhere means it is never written.
    path: Option<PathBuf>,
    /// What is on disk, to notice changes.
    saved: Config,
    changed_at: Option<f64>,
    notice: Option<Notice>,
    /// How many changes the window that is attached has made.
    answered: u64,
    /// The parameters the audio side currently runs with.
    applied: Settings,
    bypass: bool,
    /// Whether somebody is looking at the displays.
    watched: bool,
    analyzer: Analyzer,
    wizard: Option<Wizard>,
    /// What was reported last, to report changes only.
    reported_status: Option<Status>,
    reported_calibration: Option<(Phase, f32)>,
    scratch: Vec<f32>,
    events: VecDeque<Event>,
}

impl<A: Audio> Core<A> {
    /// Opens the microphone with `config`.
    pub fn new(audio: A, config: Config, path: Option<PathBuf>) -> Self {
        let mut core = Self {
            audio,
            saved: config.clone(),
            applied: config.effective_settings(),
            config,
            path,
            changed_at: None,
            notice: None,
            answered: 0,
            bypass: false,
            watched: false,
            analyzer: Analyzer::new(SAMPLE_RATE as f32),
            wizard: None,
            reported_status: None,
            reported_calibration: None,
            scratch: Vec::new(),
            events: VecDeque::new(),
        };
        core.start_audio();
        core
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Reports everything a window that has just arrived needs to know.
    pub fn attach(&mut self) {
        self.answered = 0;
        self.events.push_back(Event::Config {
            config: Box::new(self.config.clone()),
            answered: 0,
        });
        self.reported_status = None;
        self.reported_calibration = None;
        if self.notice.is_some() {
            self.events.push_back(Event::Notice(self.notice.clone()));
        }
        self.report();
    }

    pub fn handle(&mut self, request: Request) {
        match request {
            Request::SetConfig(config) => {
                let other_microphone = config.input != self.config.input;
                self.config = *config;
                self.answered += 1;
                if other_microphone {
                    self.start_audio();
                } else {
                    self.apply_settings();
                }
            }
            Request::SetBypass(bypass) => {
                self.bypass = bypass;
                self.audio.set_bypass(bypass);
            }
            Request::Watch(watch) => {
                if watch && !self.watched {
                    // A measurement that runs meanwhile has kept reading
                    // the microphone and must not lose a piece of it.
                    let measuring = self.wizard.is_some();
                    self.forget_what_piled_up(!measuring);
                    self.analyzer = Analyzer::new(SAMPLE_RATE as f32);
                }
                self.watched = watch;
            }
            Request::RestartAudio => self.start_audio(),
            Request::ListInputs => {
                // If they cannot be listed, the status already says what is
                // wrong, and the window keeps the list it has.
                if let Some(inputs) = self.audio.inputs() {
                    self.events.push_back(Event::Inputs(inputs));
                }
            }
            Request::StartCalibration => {
                if !self.watched {
                    self.forget_what_piled_up(true);
                }
                let mut wizard = Wizard::new(SAMPLE_RATE as f32);
                wizard.start();
                self.wizard = Some(wizard);
            }
            Request::EndCalibration => self.wizard = None,
        }
        self.report();
    }

    /// Does what is due at `now` (seconds on any steady clock). Call it at
    /// the rate of the displays while watched; once a second is enough
    /// otherwise.
    pub fn tick(&mut self, now: f64) {
        self.audio.poll();
        // First, so that whoever listens learns that audio has stopped
        // before it gets displays without audio.
        self.report();

        if self.watched {
            let meters = self.audio.meters().filter(|meters| meters.active);
            self.scratch.clear();
            self.audio.read_output(&mut self.scratch);
            self.analyzer.push(&self.scratch);
            let bands = self.analyzer.bands().map(Box::new);
            self.events.push_back(Event::Live(Live { meters, bands }));
        }
        if self.watched || self.wizard.is_some() {
            self.scratch.clear();
            self.audio.read_input(&mut self.scratch);
            if let Some(wizard) = &mut self.wizard {
                wizard.feed(&self.scratch);
            }
        }

        if self.config != self.saved {
            let changed_at = *self.changed_at.get_or_insert(now);
            if now - changed_at >= SAVE_DELAY_S {
                self.save();
            }
        }
        self.report();
    }

    /// The next report, oldest first.
    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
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
            let notice = self.config.save(path).err().map(Notice::NotSaved);
            // Every failure is reported, also one like the last: whoever
            // put the message away has to learn that it still holds.
            if notice.is_some() || self.notice.is_some() {
                self.events.push_back(Event::Notice(notice.clone()));
            }
            self.notice = notice;
        }
    }

    fn start_audio(&mut self) {
        let settings = self.config.effective_settings();
        self.audio.start(self.config.input.as_deref(), &settings);
        self.audio.set_bypass(self.bypass);
        self.applied = settings;
        // A measurement must not mix what two streams delivered.
        if let Some(wizard) = &mut self.wizard
            && matches!(wizard.phase(), Phase::Silence | Phase::Speech)
        {
            wizard.start();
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
        self.scratch.clear();
        if input_too {
            self.audio.read_input(&mut self.scratch);
        }
        self.audio.read_output(&mut self.scratch);
        self.scratch.clear();
    }

    /// Reports what has changed since the last report.
    fn report(&mut self) {
        let status = Status {
            audio: self.audio.state(),
            bypass: self.bypass,
        };
        if self.reported_status.as_ref() != Some(&status) {
            self.events.push_back(Event::Status(status.clone()));
            self.reported_status = Some(status);
        }

        let calibration = self
            .wizard
            .as_ref()
            .map(|wizard| (wizard.phase().clone(), wizard.progress()));
        if calibration != self.reported_calibration {
            if let Some((phase, progress)) = calibration.clone() {
                self.events
                    .push_back(Event::Calibration { phase, progress });
            }
            self.reported_calibration = calibration;
        }
    }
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
    use deinklang_engine::{InputDevice, MeterSnapshot};

    use super::*;
    use crate::analysis::{POINTS, frequency};
    use crate::audio::Scripted;
    use crate::config::Fault;
    use crate::proto::AudioState;

    const FS: f32 = SAMPLE_RATE as f32;

    fn core(config: Config, path: Option<PathBuf>) -> (Core<Scripted>, Scripted) {
        let audio = Scripted::new(AudioState::Running);
        (Core::new(audio.clone(), config, path), audio)
    }

    fn events(core: &mut Core<Scripted>) -> Vec<Event> {
        std::iter::from_fn(|| core.next_event()).collect()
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
    fn a_window_that_arrives_learns_what_is_in_force() {
        let mut config = Config::default();
        config.macros.warmth = 0.4;
        let (mut core, _audio) = core(config.clone(), None);
        core.handle(Request::SetBypass(true));
        events(&mut core);

        core.attach();
        assert_eq!(
            events(&mut core),
            [
                Event::Config {
                    config: Box::new(config),
                    answered: 0
                },
                Event::Status(Status {
                    audio: AudioState::Running,
                    bypass: true
                }),
            ]
        );
        // Nothing is repeated while nothing changes.
        core.tick(1.0);
        assert_eq!(events(&mut core), []);
    }

    #[test]
    fn new_parameters_reach_the_audio_side_once() {
        let (mut core, audio) = core(Config::default(), None);
        let mut config = Config::default();
        config.macros.density = 0.9;
        core.handle(Request::SetConfig(Box::new(config.clone())));
        assert_eq!(audio.script().settings, config.effective_settings());
        assert_eq!(audio.script().settings_changes, 1);

        // The same again, and a change that leaves the parameters alone
        // (the expert parameters are not in charge), cost nothing.
        core.handle(Request::SetConfig(Box::new(config.clone())));
        config.settings.compressor.ratio = 9.0;
        core.handle(Request::SetConfig(Box::new(config.clone())));
        assert_eq!(audio.script().settings_changes, 1);
        assert_eq!(audio.script().starts.len(), 1);
        assert_eq!(*core.config(), config);
    }

    #[test]
    fn another_microphone_opens_the_audio_side_again() {
        let (mut core, audio) = core(Config::default(), None);
        core.handle(Request::SetBypass(true));
        audio.script().bypass = false;

        let mut config = Config {
            input: Some("usb-mic".into()),
            ..Config::default()
        };
        config.macros.density = 0.2;
        core.handle(Request::SetConfig(Box::new(config.clone())));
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
        core.attach();
        events(&mut core);

        audio.script().state = AudioState::Failed(gone());
        core.tick(1.0);
        assert_eq!(
            events(&mut core),
            [Event::Status(Status {
                audio: AudioState::Failed(gone()),
                bypass: false
            })]
        );
        core.tick(2.0);
        assert_eq!(events(&mut core), []);

        audio.script().state = AudioState::Running;
        core.handle(Request::RestartAudio);
        assert_eq!(audio.script().starts.len(), 2);
        assert_eq!(
            events(&mut core),
            [Event::Status(Status {
                audio: AudioState::Running,
                bypass: false
            })]
        );
    }

    #[test]
    fn the_microphones_are_listed_on_request() {
        let (mut core, audio) = core(Config::default(), None);
        core.attach();
        events(&mut core);
        let devices = vec![InputDevice {
            id: "usb-mic".into(),
            name: "USB microphone".into(),
        }];
        audio.script().inputs = Some(devices.clone());
        core.handle(Request::ListInputs);
        assert_eq!(events(&mut core), [Event::Inputs(devices)]);

        // If they cannot be listed, nothing is said: the list stays.
        audio.script().inputs = None;
        core.handle(Request::ListInputs);
        assert_eq!(events(&mut core), []);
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
        core.handle(Request::Watch(true));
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

        core.handle(Request::Watch(false));
        let readings = audio.script().signal_readings;
        core.tick(0.1);
        assert_eq!(events(&mut core), []);
        assert_eq!(audio.script().signal_readings, readings);
    }

    #[test]
    fn calibration_measures_what_the_microphone_delivers() {
        let (mut core, audio) = core(Config::default(), None);
        core.handle(Request::Watch(true));
        events(&mut core);
        let silence = noise(0.001, 3 * 48_000);
        let speech = tone(220.0, 0.05, 8 * 48_000);
        let expected = calibration::analyze(FS, &silence, &speech).unwrap();

        // Sound from before the start does not count.
        audio.script().input = tone(220.0, 0.9, 48_000);
        core.tick(0.0);
        core.handle(Request::StartCalibration);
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
        assert_eq!(seen.last(), Some(&(Phase::Finished(Ok(expected)), 1.0)));
        // Progress never goes back within a phase, and every step is new.
        assert!(seen.windows(2).all(|pair| pair[0] != pair[1]));

        // The result stays until the window lets go of it.
        core.tick(now + 1.0);
        assert!(
            !events(&mut core)
                .iter()
                .any(|event| matches!(event, Event::Calibration { .. }))
        );
        core.handle(Request::EndCalibration);
        core.handle(Request::StartCalibration);
        assert!(events(&mut core).contains(&Event::Calibration {
            phase: Phase::Silence,
            progress: 0.0
        }));
    }

    #[test]
    fn changes_are_written_after_a_moment_and_at_the_end() {
        let path = temporary_file("saved.toml");
        let (mut core, _audio) = core(Config::default(), Some(path.clone()));
        core.attach();
        events(&mut core);
        let mut config = Config::default();
        config.macros.presence = 0.5;
        core.handle(Request::SetConfig(Box::new(config.clone())));

        core.tick(10.0);
        core.tick(10.0 + SAVE_DELAY_S - 0.01);
        assert!(!path.exists());
        core.tick(10.0 + SAVE_DELAY_S);
        assert_eq!(Config::load(&path).unwrap(), config);
        // Nothing went wrong, so there is nothing to say.
        assert_eq!(events(&mut core), []);

        // A change that is still waiting when the service ends is kept.
        config.macros.presence = -0.5;
        core.handle(Request::SetConfig(Box::new(config.clone())));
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
            core.handle(Request::SetConfig(Box::new(config.clone())));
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

        // A window that arrives later is told as well.
        core.attach();
        assert!(events(&mut core).contains(&Event::Notice(Some(Notice::NotSaved(reason.clone())))));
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
        core.handle(Request::SetConfig(Box::new(config.clone())));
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
        core.handle(Request::Watch(true));
        core.handle(Request::StartCalibration);
        // On display before the pause: a high tone.
        audio.script().output = tone(5_000.0, 0.9, 8_192);
        core.tick(0.0);
        core.handle(Request::Watch(false));
        let silence = noise(0.001, 3 * 48_000);
        let speech = tone(220.0, 0.05, 8 * 48_000);
        let expected = calibration::analyze(FS, &silence, &speech).unwrap();
        let recording: Vec<f32> = silence.iter().chain(&speech).copied().collect();
        let (first, rest) = recording.split_at(100_000);

        audio.script().input = first.to_vec();
        core.tick(1.0);
        // What arrives before the displays come back belongs to it too.
        audio.script().input = rest[..20_000].to_vec();
        core.handle(Request::Watch(true));
        audio.script().input.extend_from_slice(&rest[20_000..]);
        audio.script().output = tone(1_000.0, 0.5, 1_024);
        events(&mut core);
        core.tick(2.0);
        let reported = events(&mut core);
        assert!(reported.contains(&Event::Calibration {
            phase: Phase::Finished(Ok(expected)),
            progress: 1.0
        }));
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
        core.handle(Request::Watch(true));
        core.handle(Request::StartCalibration);
        audio.script().input = tone(220.0, 0.5, 2 * 48_000);
        core.tick(0.0);
        events(&mut core);

        core.handle(Request::SetConfig(Box::new(Config {
            input: Some("usb-mic".into()),
            ..Config::default()
        })));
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
        core.handle(Request::Watch(true));
        events(&mut core);
        audio.script().state = AudioState::Failed(gone());
        core.tick(1.0);
        assert!(matches!(events(&mut core).first(), Some(Event::Status(_))));
    }

    #[test]
    fn a_measurement_nobody_watches_starts_with_fresh_sound_too() {
        let (mut core, audio) = core(Config::default(), None);
        // Piled up while nobody was reading.
        audio.script().input = tone(220.0, 0.9, 48_000);
        core.handle(Request::StartCalibration);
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
}
