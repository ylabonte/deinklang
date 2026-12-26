//! Everything that needs a sound system: the engine, the audio side of the
//! service, and the commands `devices` and `headless`, against a PipeWire
//! server that the tests start for themselves. `session` says how.
//!
//! Not called `pipewire`: the measurement of the test coverage goes by
//! names, and would take the bindings of that name for a part of this
//! program.
#![cfg(target_os = "linux")]

mod commands;
mod engine;
mod service;
mod session;
mod signal;
