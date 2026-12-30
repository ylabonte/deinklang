//! Everything Deinklang does that needs no window: what is remembered
//! between runs, the analysis behind the displays, the calibration, the
//! core that ties them to the audio side, and the background service
//! around that core, with the line between it and its windows.

pub mod analysis;
pub mod attach;
pub mod audio;
pub mod client;
pub mod config;
pub mod core;
pub mod host;
pub mod hub;
pub mod link;
pub mod mailbox;
pub mod paths;
pub mod proto;
pub mod server;
pub mod still;
pub mod wire;
pub mod wizard;
