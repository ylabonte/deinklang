//! The audio side on Windows, where the voice chain runs inside the audio
//! engine as an effect on the real microphone: what the service has there in
//! place of an engine of its own.
//!
//! Nothing here processes audio. The effect does, whether this program runs or
//! not, and [`Effect`] looks after it: it keeps the user's settings in the
//! shared block, tells from the block, the registry and the microphones
//! whether the voice is processed, and hands out what the effect measures.
//!
//! Everything asked of Windows goes through [`Senses`], so that every decision
//! is made in plain code and tested everywhere:
//!
//! | File | Decides |
//! | --- | --- |
//! | [`installation`] | What the setup's backup says is installed |
//! | [`recording`] | How this program records by itself, and what a refusal means |
//! | `motion` | What moves, and for how long something has been so |
//! | `state` | How it all is, as one table |
//! | `effect` | What is held, written and asked for |
//!
//! There is no implementation for the real Windows yet, so no program uses
//! this crate.

mod effect;
pub mod installation;
mod motion;
pub mod recording;
#[cfg(test)]
mod scripted;
pub mod senses;
mod state;

pub use effect::Effect;
pub use senses::Senses;
