//! Everything Deinklang does that needs no window: what is remembered
//! between runs, the analysis behind the displays, the calibration, and
//! the core that ties them to the audio side.

pub mod analysis;
pub mod audio;
pub mod config;
pub mod core;
pub mod link;
pub mod paths;
pub mod proto;
pub mod wizard;
