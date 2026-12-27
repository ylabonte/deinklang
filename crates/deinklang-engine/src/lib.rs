//! The running side of Deinklang: the voice chain on a realtime thread, fed
//! by the platform's audio system and delivered as a virtual microphone.
//!
//! All operating-system specifics are confined to [`backend`].

pub mod backend;
mod engine;
pub mod identity;
mod shared;

pub use backend::{Error, InputDevice, Names, StreamState, inputs};
pub use engine::{Engine, EngineConfig};
pub use shared::MeterSnapshot;

/// The engine always runs at this rate; it is the one the noise suppression
/// was trained for. The platform layer converts if the hardware differs.
pub const SAMPLE_RATE: u32 = 48_000;

/// Identifier of the virtual microphone as other programs see it.
pub const VIRTUAL_MIC_ID: &str = identity::ID;
