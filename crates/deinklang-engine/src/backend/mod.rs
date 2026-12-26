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

use std::fmt;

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

#[derive(Clone, Debug)]
pub struct StreamConfig {
    /// Identifier of the microphone, or `None` for the system default.
    pub input: Option<String>,
    /// Rate of the mono blocks handed to the callback.
    pub sample_rate: u32,
    /// Name of the virtual microphone as shown in other programs.
    pub virtual_mic_name: String,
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
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// There is no platform layer for this operating system yet.
    Unsupported,
    /// The audio system reported a problem.
    Backend(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("audio is not supported on this platform yet"),
            Self::Backend(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_reach_the_user_in_the_words_of_the_audio_system() {
        let error = Error::Backend("PipeWire: connection refused".into());
        assert_eq!(error.to_string(), "PipeWire: connection refused");
        assert_eq!(
            Error::Unsupported.to_string(),
            "audio is not supported on this platform yet"
        );
    }
}
