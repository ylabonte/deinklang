//! What the Windows audio processing object (APO) and the tools around it
//! have in common: what the object is called, and the block of memory
//! through which they talk to each other.
//!
//! On Windows the voice chain runs inside the audio engine's own process
//! (`audiodg.exe`), attached to the microphone as an effect. That process
//! belongs to the system, so settings go in and meters come out through a
//! small file that both sides map into memory: [`block`], and [`instance`]
//! for what the effect does with it.
//!
//! Everything here but `mapping` and `security` is plain logic and builds on every
//! platform.

pub mod block;
pub mod identity;
pub mod instance;
#[cfg(windows)]
pub mod mapping;
pub mod older;
#[cfg(windows)]
pub mod security;
pub mod trust;
pub mod wire;

pub use block::{Block, Control, Mode, State, Status};
pub use instance::Instance;
