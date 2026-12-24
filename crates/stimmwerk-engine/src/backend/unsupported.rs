//! Placeholder for platforms without an audio layer, so that everything
//! else (signal processing, user interface) still builds and runs there.

use super::{AudioCallback, Error, InputDevice, StreamConfig, StreamState};

pub struct Stream;

impl Stream {
    pub fn state(&self) -> StreamState {
        StreamState::Failed(Error::Unsupported.to_string())
    }
}

pub fn inputs() -> Result<Vec<InputDevice>, Error> {
    Err(Error::Unsupported)
}

pub fn open(_config: StreamConfig, _callback: Box<dyn AudioCallback>) -> Result<Stream, Error> {
    Err(Error::Unsupported)
}
