//! The platform layer: everything that talks to the operating system's audio
//! stack lives behind this module, and nothing else in the workspace does.
//!
//! A platform has two jobs. It delivers the microphone signal, and it offers
//! the processed signal to other programs as a microphone of its own (the
//! "virtual microphone" a voice chat can select).
//!
//! # Porting
//!
//! Add a module for the platform next to `linux.rs` and export the same three
//! items from it:
//!
//! * `fn inputs() -> Result<Vec<InputDevice>, Error>`: the microphones that
//!   can be selected, without the virtual microphone itself.
//! * `fn open(config: StreamConfig, callback: Box<dyn AudioCallback>) ->
//!   Result<Stream, Error>`: starts capturing from `config.input` and calls
//!   `callback` on the realtime thread with mono blocks at
//!   `config.sample_rate`. Whatever the callback writes is what the virtual
//!   microphone delivers; other programs find it under
//!   [`crate::VIRTUAL_MIC_ID`]. Fails if another instance already offers it.
//! * `struct Stream`: keeps the audio running until it is dropped, and
//!   reports with `fn state(&self) -> StreamState` how it is doing.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{Stream, inputs, open};

#[cfg(not(target_os = "linux"))]
mod unsupported;
#[cfg(not(target_os = "linux"))]
pub use unsupported::{Stream, inputs, open};

/// A microphone (or other source) that can be processed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDevice {
    /// Stable identifier, suitable for storing in a configuration file.
    pub id: String,
    /// What to show to the user.
    pub name: String,
}

/// What the sound system is told to call the two ends of the stream. Other
/// programs show these names, so whoever starts the stream gives them, in
/// the language of the system. The identifier of each end is fixed, and
/// programs that go by it keep their choice when a name changes; some,
/// Firefox among them, go by the name they show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names {
    /// The virtual microphone, as voice chats list it.
    pub microphone: String,
    /// The stream that records from the real microphone, as sound tools
    /// list it.
    pub capture: String,
}

#[derive(Clone, Debug)]
pub struct StreamConfig {
    /// Identifier of the microphone, or `None` for the system default.
    pub input: Option<String>,
    /// Rate of the mono blocks handed to the callback.
    pub sample_rate: u32,
    pub names: Names,
}

/// Runs on the realtime audio thread: must not block, allocate or take locks.
pub trait AudioCallback: Send + 'static {
    /// `input` and `output` have the same length; `output` must be filled.
    fn process(&mut self, input: &[f32], output: &mut [f32]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamState {
    /// Waiting for the audio system or the device.
    Connecting,
    /// Audio is flowing.
    Running,
    /// The stream ended with an error and will not recover.
    Failed(Error),
}

/// Why there is no audio.
///
/// This is a reason, not a sentence: what the user reads is put into
/// words where the user's language is known, which is not here. Only what
/// the audio system or the operating system said itself is carried along
/// as text, in their words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// There is no platform layer for this operating system yet.
    Unsupported,
    /// Another instance already offers the virtual microphone.
    AlreadyRunning,
    /// The audio system did not answer in time.
    NoAnswer,
    /// The thread that runs the audio could not be started; what the
    /// operating system said.
    ThreadNotStarted(String),
    /// That thread ended without saying why.
    ThreadEnded,
    /// The audio format could not be put into the form the audio system
    /// wants it in.
    Format,
    /// The audio system reported a problem; in its words, with its name in
    /// front ("PipeWire: ...").
    Backend(String),
}
