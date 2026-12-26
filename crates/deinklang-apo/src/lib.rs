//! Deinklang as a Windows audio processing object (APO): the library the
//! audio engine loads into its own process to run the voice chain on a
//! microphone's signal, before any program gets to see it.
//!
//! [`processing`] is what happens to the audio and builds everywhere. `com`,
//! which exists on Windows only, wraps it in the COM object the audio
//! engine expects and exports the two functions a COM library has.

pub mod processing;

#[cfg(windows)]
pub mod com;
