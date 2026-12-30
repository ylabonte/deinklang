//! The audio side as the service sees it, so that everything above it can
//! run without a sound system.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use deinklang_dsp::Settings;
use deinklang_dsp::calibration::{Frame, FrameMeter};
use deinklang_engine::{
    Engine, EngineConfig, InputDevice, MeterSnapshot, Names, SAMPLE_RATE, StreamState,
};

use crate::attach::Reach;
use crate::client::Notify;
use crate::proto::{AudioState, Delivery};

/// Why an audio side is let go of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaving {
    /// Somebody has asked for the program to end: other programs get the
    /// microphone as it is again.
    Asked,
    /// Nobody has: the session ends, or the last window was closed. Where
    /// the system runs the processing, it goes on without this program: the
    /// chain does, never the original that somebody was listening to.
    SessionEnds,
}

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
    /// Which of these a program gets that names none, if the system says so.
    fn default_input(&self) -> Option<String> {
        None
    }
    /// How other programs get the processed voice. The same for as long as
    /// this audio side is there.
    fn delivery(&self) -> Delivery;
    /// The microphone that is processed in place, if one is.
    fn processed(&self) -> Option<InputDevice>;
    /// Whether every program gets the processed voice.
    fn reach(&self) -> Reach;
    /// Hands over what wakes whoever looks at the displays, for an audio side
    /// that notices by itself when sound begins.
    fn wake_with(&mut self, _wake: Notify) {}
    /// Whether it would notice that now, and say so. If so it need not be
    /// asked again and again while the displays are at rest.
    fn wakes(&self) -> bool {
        false
    }
    /// Called once, before this audio side goes, unless the program is ended
    /// by force. One whose processing goes with it has nothing to do for
    /// that.
    fn leave(&mut self, _why: Leaving) {}
}

/// Signal in, frames out, for one opening of the microphone. Whoever opens
/// it anew makes a new one of these: nothing of one microphone goes into a
/// frame of the next.
#[derive(Debug)]
struct Framer {
    meter: FrameMeter,
    /// Holds a block while it is measured; kept for its memory.
    signal: Vec<f32>,
}

impl Framer {
    fn new(rate: u32) -> Self {
        Self {
            meter: FrameMeter::new(rate as f32),
            signal: Vec::new(),
        }
    }

    /// Has `take` add what has arrived since the last call to the end of
    /// an empty block, and adds the frames that end in it to the end of
    /// `into`.
    fn read(&mut self, take: impl FnOnce(&mut Vec<f32>), into: &mut Vec<Frame>) {
        self.signal.clear();
        take(&mut self.signal);
        into.extend(self.meter.frames(&self.signal));
    }
}

/// An engine that was started, and what measures its microphone: they come
/// and go together.
struct Open {
    engine: Engine,
    framer: Framer,
}

/// The real thing: the engine on the platform's audio system.
pub struct System {
    /// What other programs are to call the virtual microphone and the
    /// stream behind it.
    names: Names,
    open: Option<Open>,
    /// Why the engine could not be started.
    error: Option<deinklang_engine::Error>,
}

impl System {
    pub fn new(names: Names) -> Self {
        Self {
            names,
            open: None,
            error: None,
        }
    }

    /// Moves the raw microphone signal captured since the last call to the
    /// end of `into`. What is taken here is missing from the frames.
    pub fn read_input(&mut self, into: &mut Vec<f32>) {
        if let Some(open) = &mut self.open {
            open.engine.read_input(into);
        }
    }
}

impl Audio for System {
    fn start(&mut self, input: Option<&str>, settings: &Settings) {
        // The old stream has to be gone before the new one claims the name
        // of the virtual microphone.
        self.open = None;
        self.error = None;
        match Engine::start(EngineConfig {
            input: input.map(str::to_owned),
            names: self.names.clone(),
            settings: *settings,
        }) {
            Ok(engine) => {
                let framer = Framer::new(SAMPLE_RATE);
                self.open = Some(Open { engine, framer });
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn state(&self) -> AudioState {
        if let Some(error) = &self.error {
            return AudioState::Failed(error.clone().into());
        }
        match self.open.as_ref().map(|open| open.engine.state()) {
            Some(StreamState::Running) => AudioState::Running,
            Some(StreamState::Failed(error)) => AudioState::Failed(error.into()),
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
        if let Some(open) = &mut self.open {
            open.engine.set_settings(settings);
        }
    }

    fn set_bypass(&mut self, bypass: bool) {
        if let Some(open) = &self.open {
            open.engine.set_bypass(bypass);
        }
    }

    fn poll(&mut self) {
        if let Some(open) = &mut self.open {
            open.engine.poll();
        }
    }

    fn meters(&mut self) -> Option<MeterSnapshot> {
        self.open.as_ref().map(|open| open.engine.meters())
    }

    fn read_frames(&mut self, into: &mut Vec<Frame>) {
        if let Some(Open { engine, framer }) = &mut self.open {
            framer.read(|signal| engine.read_input(signal), into);
        }
    }

    fn read_output(&mut self, into: &mut Vec<f32>) {
        if let Some(open) = &mut self.open {
            open.engine.read_output(into);
        }
    }

    fn inputs(&self) -> Option<Vec<InputDevice>> {
        deinklang_engine::inputs().ok()
    }

    fn delivery(&self) -> Delivery {
        Delivery::Virtual {
            name: self.names.microphone.clone(),
        }
    }

    fn processed(&self) -> Option<InputDevice> {
        None
    }

    fn reach(&self) -> Reach {
        // Whoever has chosen the virtual microphone gets what it delivers.
        Reach::Every
    }
}

/// What a [`Scripted`] audio side reports, and what was asked of it.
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
    pub default_input: Option<String>,
    pub delivery: Delivery,
    pub processed: Option<InputDevice>,
    pub reach: Reach,
    /// Everything that was said about why this audio side goes.
    pub leavings: Vec<Leaving>,
    /// Whether the original was passed on when the last of these was said.
    pub bypass_at_leaving: Option<bool>,
    /// A file that somebody else writes, and what was in it when the last
    /// of these was said: shows which of the two came first.
    pub watched_file: Option<PathBuf>,
    pub file_at_leaving: Option<String>,
    /// The device asked for at every opening of the microphone.
    pub starts: Vec<Option<String>>,
    /// The parameters in force, and how often they were changed while the
    /// microphone was open.
    pub settings: Settings,
    pub settings_changes: usize,
    pub bypass: bool,
    pub meter_readings: usize,
    pub signal_readings: usize,
    /// What it was given to say that sound has begun, and whether it would.
    pub wake: Option<Notify>,
    pub wakes: bool,
    /// Everything that was said about whether anybody listens.
    pub listens: Vec<bool>,
    /// Measures `input`, and the rate it does that at.
    framer: Framer,
    framed_rate: u32,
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
    /// What other programs call the virtual microphone, unless the script
    /// says otherwise.
    pub const MICROPHONE: &str = "Microphone of a test";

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
            default_input: None,
            delivery: Delivery::Virtual {
                name: Self::MICROPHONE.to_owned(),
            },
            processed: None,
            reach: Reach::Every,
            leavings: Vec::new(),
            bypass_at_leaving: None,
            watched_file: None,
            file_at_leaving: None,
            starts: Vec::new(),
            settings: Settings::default(),
            settings_changes: 0,
            bypass: false,
            meter_readings: 0,
            signal_readings: 0,
            wake: None,
            wakes: false,
            listens: Vec::new(),
            framer: Framer::new(SAMPLE_RATE),
            framed_rate: SAMPLE_RATE,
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
        script.framer = Framer::new(script.framed_rate);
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
        let script = &mut *self.script();
        script.signal_readings += 1;
        if script.framed_rate != script.rate {
            script.framed_rate = script.rate;
            script.framer = Framer::new(script.rate);
        }
        let input = &mut script.input;
        script.framer.read(|signal| signal.append(input), into);
    }

    fn read_output(&mut self, into: &mut Vec<f32>) {
        let mut script = self.script();
        script.signal_readings += 1;
        into.append(&mut script.output);
    }

    fn inputs(&self) -> Option<Vec<InputDevice>> {
        self.script().inputs.clone()
    }

    fn default_input(&self) -> Option<String> {
        self.script().default_input.clone()
    }

    fn delivery(&self) -> Delivery {
        self.script().delivery.clone()
    }

    fn processed(&self) -> Option<InputDevice> {
        self.script().processed.clone()
    }

    fn reach(&self) -> Reach {
        self.script().reach
    }

    fn wake_with(&mut self, wake: Notify) {
        self.script().wake = Some(wake);
    }

    fn wakes(&self) -> bool {
        self.script().wakes
    }

    fn leave(&mut self, why: Leaving) {
        let mut script = self.script();
        script.leavings.push(why);
        script.bypass_at_leaving = Some(script.bypass);
        let file = script.watched_file.as_ref();
        script.file_at_leaving = file.and_then(|file| std::fs::read_to_string(file).ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tone that grows louder, so that no two of its frames are alike.
    fn swell(len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| {
                let t = n as f32 / SAMPLE_RATE as f32;
                t * (std::f32::consts::TAU * 440.0 * t).sin()
            })
            .collect()
    }

    /// What one meter makes of the whole signal.
    fn frames_of(signal: &[f32]) -> Vec<Frame> {
        FrameMeter::new(SAMPLE_RATE as f32).frames(signal).collect()
    }

    #[test]
    fn every_sample_goes_into_the_frames_once_however_the_signal_arrives() {
        // Within a frame, across several, nothing at all, and to the end
        // of one.
        let blocks = [1, 700, 0, 5_000, 256, 959, 960, 2_000, 0, 1_644];
        let signal = swell(blocks.iter().sum());
        assert_eq!(signal.len(), 12 * 960);

        let mut framer = Framer::new(SAMPLE_RATE);
        let mut rest = &signal[..];
        // What is there already stays.
        let mut frames = vec![Frame::default()];
        for len in blocks {
            let (block, later) = rest.split_at(len);
            framer.read(|into| into.extend_from_slice(block), &mut frames);
            rest = later;
            // A frame is handed out as soon as its last sample is there.
            let arrived = signal.len() - rest.len();
            assert_eq!(frames.len(), 1 + arrived / 960);
        }
        assert_eq!(frames[0], Frame::default());
        assert_eq!(frames[1..], frames_of(&signal));
    }

    #[test]
    fn the_engine_offers_a_microphone_of_its_own_to_whoever_wants_it() {
        let mut audio = System::new(Names {
            microphone: "Deinklang Mikrofon".into(),
            capture: "Deinklang Mikrofon (Eingang)".into(),
        });
        let name = "Deinklang Mikrofon".into();
        assert_eq!(audio.delivery(), Delivery::Virtual { name });
        assert_eq!((audio.processed(), audio.reach()), (None, Reach::Every));
        // Which one the system hands out is not asked there.
        assert_eq!(audio.default_input(), None);
        // It takes that microphone along, however it ends.
        audio.leave(Leaving::SessionEnds);
        assert_eq!(audio.state(), AudioState::Connecting);
    }

    #[test]
    fn nothing_of_one_opening_goes_into_the_frames_of_the_next() {
        let mut audio = Scripted::new(AudioState::Running);
        audio.start(None, &Settings::default());
        let mut frames = Vec::new();
        // More than half a frame is left over.
        audio.script().input = vec![0.9; 960 + 600];
        audio.read_frames(&mut frames);
        assert_eq!(frames.len(), 1);

        frames.clear();
        audio.start(None, &Settings::default());
        let signal = swell(3 * 960);
        audio.script().input = signal.clone();
        audio.read_frames(&mut frames);
        assert_eq!(frames, frames_of(&signal));
    }
}
