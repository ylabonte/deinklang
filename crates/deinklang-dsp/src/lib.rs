//! Platform-independent signal processing for speech.
//!
//! Everything in this crate is plain arithmetic on `f32` samples: no audio
//! devices, no threads, no operating system. [`chain::VoiceChain`] is the
//! entry point.

pub mod biquad;
pub mod calibration;
pub mod chain;
pub mod compressor;
pub mod deesser;
pub mod denoise;
pub mod eq;
pub mod expander;
pub mod leveller;
#[cfg(test)]
mod leveller_in_chain;
pub mod limiter;
pub mod resample;
pub mod settings;
pub mod util;

pub use chain::{Meters, SAMPLE_RATES, VoiceChain, supports};
pub use settings::{Calibration, Macros, Settings, Stage, Switches};
