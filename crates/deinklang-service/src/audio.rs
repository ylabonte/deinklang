//! The audio side as the service sees it, so that everything above it can
//! run without a sound system.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use deinklang_dsp::Settings;
use deinklang_dsp::calibration::{Frame, FrameMeter};
use deinklang_engine::{
    Engine, EngineConfig, InputDevice, MeterSnapshot, Names, SAMPLE_RATE, StreamState,
};

use crate::proto::AudioState;

pub trait Audio {
    /// Opens the microphone and the virtual microphone, closing what was
    /// open. A failure shows in [`Self::state`].
    fn start(&mut self, input: Option<&str>, settings: &Settings);
    fn state(&self) -> AudioState;
    /// The rate the voice is processed at, which is also that of what
    /// [`Self::read_output`] hands out. It can change while audio runs.
    fn rate(&self) -> u32;
    /// Says whether anybody wants what the readings below hand out: the
    /// displays are watched, or a calibration records. Called when that
    /// changes, for an audio side that has to do something for it.
    fn listen(&mut self, wanted: bool);
    /// Applies new parameters at the start of the next audio block.
    fn set_settings(&mut self, settings: &Settings);
    /// Switches between the processed signal and the untouched original.
    fn set_bypass(&mut self, bypass: bool);
    /// Call regularly: delivers settings that had to wait.
    fn poll(&mut self);
    /// The extremes of all meters since the previous call.
    fn meters(&mut self) -> Option<MeterSnapshot>;
    /// Adds the frames measured of the untouched microphone since the last
    /// call to the end of `into`.
    fn read_frames(&mut self, into: &mut Vec<Frame>);
    /// Moves the processed signal captured since the last call to the end
    /// of `into`.
    fn read_output(&mut self, into: &mut Vec<f32>);
    /// The microphones that can be used, if they can be listed right now.
    fn inputs(&self) -> Option<Vec<InputDevice>>;
}

/// The real thing: the engine on the platform's audio system.
pub struct System {
    /// What other programs are to call the virtual microphone and the
    /// stream behind it.
    names: Names,
    engine: Option<Engine>,
    /// Why the engine could not be started.
    error: Option<deinklang_engine::Error>,
    /// Measures what the microphone delivers.
    meter: FrameMeter,
    scratch: Vec<f32>,
}

impl System {
    pub fn new(names: Names) -> Self {
        Self {
            names,
            engine: None,
            error: None,
            meter: FrameMeter::new(SAMPLE_RATE as f32),
            scratch: Vec::new(),
        }
    }

    /// Moves the raw microphone signal captured since the last call to the
    /// end of `into`. What is taken here is missing from the frames.
    pub fn read_input(&mut self, into: &mut Vec<f32>) {
        if let Some(engine) = &mut self.engine {
            engine.read_input(into);
        }
    }
}

impl Audio for System {
    fn start(&mut self, input: Option<&str>, settings: &Settings) {
        // The old stream has to be gone before the new one claims the name
        // of the virtual microphone.
        self.engine = None;
        self.error = None;
        // Nothing of one microphone goes into a frame of the next.
        self.meter = FrameMeter::new(SAMPLE_RATE as f32);
        match Engine::start(EngineConfig {
            input: input.map(str::to_owned),
            names: self.names.clone(),
            settings: *settings,
        }) {
            Ok(engine) => self.engine = Some(engine),
            Err(error) => self.error = Some(error),
        }
    }

    fn state(&self) -> AudioState {
        if let Some(error) = &self.error {
            return AudioState::Failed(error.clone());
        }
        match self.engine.as_ref().map(Engine::state) {
            Some(StreamState::Running) => AudioState::Running,
            Some(StreamState::Failed(error)) => AudioState::Failed(error),
            Some(StreamState::Connecting) | None => AudioState::Connecting,
        }
    }

    fn rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn listen(&mut self, _wanted: bool) {
        // The engine hears everything as it is, and drops what nobody
        // reads.
    }

    fn set_settings(&mut self, settings: &Settings) {
        if let Some(engine) = &mut self.engine {
            engine.set_settings(settings);
        }
    }

    fn set_bypass(&mut self, bypass: bool) {
        if let Some(engine) = &self.engine {
            engine.set_bypass(bypass);
        }
    }

    fn poll(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.poll();
        }
    }

    fn meters(&mut self) -> Option<MeterSnapshot> {
        self.engine.as_ref().map(Engine::meters)
    }

    fn read_frames(&mut self, into: &mut Vec<Frame>) {
        let mut signal = std::mem::take(&mut self.scratch);
        signal.clear();
        self.read_input(&mut signal);
        into.extend(self.meter.frames(&signal));
        self.scratch = signal;
    }

    fn read_output(&mut self, into: &mut Vec<f32>) {
        if let Some(engine) = &mut self.engine {
            engine.read_output(into);
        }
    }

    fn inputs(&self) -> Option<Vec<InputDevice>> {
        deinklang_engine::inputs().ok()
    }
}

/// What a [`Scripted`] audio side reports, and what was asked of it.
#[derive(Debug)]
pub struct Script {
    pub state: AudioState,
    pub rate: u32,
    /// Handed out at the next reading of the meters.
    pub meters: Option<MeterSnapshot>,
    /// Signal waiting to be read: the raw microphone, which is read in
    /// frames, and the processed one.
    pub input: Vec<f32>,
    pub output: Vec<f32>,
    pub inputs: Option<Vec<InputDevice>>,
    /// The device asked for at every opening of the microphone.
    pub starts: Vec<Option<String>>,
    /// The parameters in force, and how often they were changed while the
    /// microphone was open.
    pub settings: Settings,
    pub settings_changes: usize,
    pub bypass: bool,
    pub meter_readings: usize,
    pub signal_readings: usize,
    /// Everything that was said about whether anybody listens.
    pub listens: Vec<bool>,
    /// Measures `input`, and the rate it does that at.
    meter: FrameMeter,
    metered_rate: u32,
    /// Taken by the next opening of the microphone, which then waits
    /// until the other end says something or is let go of: a sound
    /// system that is slow to answer, for exactly as long as a test
    /// needs it to be. That it was taken says that the opening has begun.
    pub start_waits_for: Option<Receiver<()>>,
}

/// Stands in for the sound system where there is none: in tests, and for
/// looking at the interface with canned content. Copies share one script,
/// also across threads: a test keeps one while a service on a thread of
/// its own runs on the other.
#[derive(Clone)]
pub struct Scripted(Arc<Mutex<Script>>);

impl Scripted {
    /// How many copies share the script. A test that holds one tells
    /// from this whether whoever it gave another has let go of it.
    pub fn shared_by(&self) -> usize {
        Arc::strong_count(&self.0)
    }

    pub fn new(state: AudioState) -> Self {
        Self(Arc::new(Mutex::new(Script {
            state,
            rate: SAMPLE_RATE,
            meters: None,
            input: Vec::new(),
            output: Vec::new(),
            inputs: None,
            starts: Vec::new(),
            settings: Settings::default(),
            settings_changes: 0,
            bypass: false,
            meter_readings: 0,
            signal_readings: 0,
            listens: Vec::new(),
            meter: FrameMeter::new(SAMPLE_RATE as f32),
            metered_rate: SAMPLE_RATE,
            start_waits_for: None,
        })))
    }

    /// For setting up what is reported and for looking at what was asked.
    /// Let go of it before the service is asked for anything: it waits
    /// for the script.
    pub fn script(&self) -> MutexGuard<'_, Script> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Audio for Scripted {
    fn start(&mut self, input: Option<&str>, settings: &Settings) {
        // Not waited for with the script in hand: whoever lets it go on
        // may want to look at the script first.
        let held = self.script().start_waits_for.take();
        if let Some(held) = held {
            let _ = held.recv();
        }
        let mut script = self.script();
        script.starts.push(input.map(str::to_owned));
        script.settings = *settings;
    }

    fn state(&self) -> AudioState {
        self.script().state.clone()
    }

    fn rate(&self) -> u32 {
        self.script().rate
    }

    fn listen(&mut self, wanted: bool) {
        self.script().listens.push(wanted);
    }

    fn set_settings(&mut self, settings: &Settings) {
        let mut script = self.script();
        script.settings = *settings;
        script.settings_changes += 1;
    }

    fn set_bypass(&mut self, bypass: bool) {
        self.script().bypass = bypass;
    }

    fn poll(&mut self) {}

    fn meters(&mut self) -> Option<MeterSnapshot> {
        let mut script = self.script();
        script.meter_readings += 1;
        script.meters.take()
    }

    fn read_frames(&mut self, into: &mut Vec<Frame>) {
        let mut script = self.script();
        script.signal_readings += 1;
        if script.metered_rate != script.rate {
            script.metered_rate = script.rate;
            script.meter = FrameMeter::new(script.rate as f32);
        }
        let signal = std::mem::take(&mut script.input);
        into.extend(script.meter.frames(&signal));
    }

    fn read_output(&mut self, into: &mut Vec<f32>) {
        let mut script = self.script();
        script.signal_readings += 1;
        into.append(&mut script.output);
    }

    fn inputs(&self) -> Option<Vec<InputDevice>> {
        self.script().inputs.clone()
    }
}
