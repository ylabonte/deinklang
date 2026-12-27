//! What the window and the service say to each other.
//!
//! Nothing here is a sentence for the user. Whoever shows something to the
//! user knows their language and finds the words; the service only says
//! what is the case. That keeps what crosses this line the same whatever
//! language either side speaks.

use deinklang_engine::{InputDevice, MeterSnapshot};

use crate::analysis::POINTS;
use crate::config::{self, Config};
use crate::wizard::Phase;

/// How the audio side is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioState {
    /// Waiting for the audio system or the device.
    Connecting,
    /// Audio is flowing.
    Running,
    /// The microphone could not be opened, or the stream has ended; why.
    Failed(deinklang_engine::Error),
}

/// A problem worth showing that is not about audio.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// The configuration could not be written; why.
    NotSaved(config::Error),
}

/// What the window asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Use this configuration from now on, and remember it.
    SetConfig(Box<Config>),
    /// Pass the microphone on untouched, or process it again.
    SetBypass(bool),
    /// Start or stop reporting what the displays show.
    Watch(bool),
    /// Open the microphone again.
    RestartAudio,
    /// Report the microphones that can be used.
    ListInputs,
    /// Record the room and then the voice, and work out the calibration.
    StartCalibration,
    /// Drop a calibration, running or finished.
    EndCalibration,
}

/// What does not change by itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub audio: AudioState,
    pub bypass: bool,
}

/// One moment of what the displays show.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    /// Nothing while no audio is flowing.
    pub meters: Option<MeterSnapshot>,
    /// The spectrum of the processed signal, if it has moved on.
    pub bands: Option<Box<[f32; POINTS]>>,
}

/// What the service reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The configuration in force. Reported to a window that arrives, not
    /// in answer to its own changes.
    Config {
        config: Box<Config>,
        /// How many of this window's own changes it includes. A report
        /// that includes fewer than the window has made is out of date.
        answered: u64,
    },
    /// Reported on arrival and whenever it changes.
    Status(Status),
    /// A problem that came up, or the news that it is gone.
    Notice(Option<Notice>),
    Inputs(Vec<InputDevice>),
    /// Reported at every tick while watched.
    Live(Live),
    /// Where the calibration stands, whenever that changes.
    Calibration {
        phase: Phase,
        progress: f32,
    },
}
