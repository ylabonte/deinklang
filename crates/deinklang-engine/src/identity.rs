//! What the program is called. Everything that carries the name outside the
//! source (directories, the virtual microphone, the window) is derived from
//! here, so that a new name is a change in one place.

/// The name in lower case: the command, the directories, the window's
/// application id and the virtual microphone's node name.
pub const ID: &str = "deinklang";

/// The name as people read it.
pub const NAME: &str = "Deinklang";

/// The virtual microphone as other programs list it.
pub const VIRTUAL_MIC_NAME: &str = "Deinklang Mikrofon";
