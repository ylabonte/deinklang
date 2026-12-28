//! Everything that needs a sound system: the engine, the audio side of the
//! service, the commands `devices` and `headless`, and the service as a
//! program, against a PipeWire server that the tests start for themselves.
//! `session` says how.
//!
//! Not called `pipewire`: the measurement of the test coverage goes by
//! names, and would take the bindings of that name for a part of this
//! program.
#![cfg(target_os = "linux")]

mod background;
mod commands;
mod engine;
mod service;
mod session;
mod signal;
