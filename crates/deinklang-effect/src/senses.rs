//! Everything the audio side asks of Windows. What is behind it runs on
//! threads of its own, because Windows can take its time with any of this, and
//! the caller draws a window; so nothing here may wait, but for the one that is
//! there to wait.

use std::io;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use deinklang_apo_setup::endpoint::{Endpoint, FxState};
use deinklang_engine::InputDevice;
use deinklang_service::attach::Stage;
use deinklang_service::client::Notify;
use deinklang_windows::{Block, Control};

use crate::installation::Installation;
use crate::recording::{Hearing, Recording};

/// The shared block for as long as this is held. The setup has to be able to
/// remove its file, which Windows does not do while somebody has it open.
pub trait Mapped {
    fn block(&self) -> Block<'_>;
}

pub trait Senses {
    type Mapped: Mapped;

    /// The newest picture of the machine; none before the first is complete.
    fn seen(&mut self) -> Option<Arc<Seen>>;

    /// The recording this program is to make from now on, in place of the one
    /// it makes. One that ends by itself or cannot be opened is tried again
    /// until something else is wanted.
    fn record(&mut self, wanted: Option<&Recording>);

    /// Moves the samples of the recording's first channel that have arrived to
    /// the end of `into`. What nobody takes is dropped after two seconds, and
    /// what came at another rate as soon as the rate changes.
    fn take_samples(&mut self, into: &mut Vec<f32>);

    /// What to call when the recording becomes louder or quieter by enough to
    /// be seen, from whichever thread notices.
    fn wake_with(&mut self, wake: Notify);

    /// The block of the installation with this number
    /// ([`Seen::changes`]). A damaged one is made anew and then holds
    /// `control` (`deinklang_windows::mapping::mend`).
    ///
    /// Pending until it is open or has failed, which is handed out once; asked
    /// again after that, it begins anew. Any program can hold up the opening
    /// of the file for many seconds.
    fn map_block(&mut self, installation: u32, control: &Control)
    -> Poll<io::Result<Self::Mapped>>;

    /// The time since some moment, on a clock that never goes back.
    fn now(&self) -> Duration;

    /// Lets this much time pass, while the threads behind this go on. Only for
    /// the end, when no window has to be drawn any more.
    fn wait(&mut self, time: Duration);
}

/// Whether the sound of Windows is off, for every program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silence {
    /// It runs, or that is not known.
    No,
    /// It is off, and that may be over in a moment: a setup stops it for its
    /// work, and services are started anew now and then.
    Brief,
    /// It has been off for a while, and no setup is at work.
    Lasting,
}

/// The machine as it was a moment ago.
#[derive(Clone, Debug)]
pub struct Seen {
    /// Whether this process is the one that looks after the effect for its
    /// user. No other may write to the block or to the configuration.
    pub claimed: bool,
    /// Whether this user is the one in front of the machine.
    pub session_active: bool,
    pub installation: Installation,
    /// The microphone the record of it names
    /// ([`crate::installation::Records::microphone`]).
    pub recorded: Option<InputDevice>,
    /// Which one that is: [`crate::installation::Records::changes`].
    pub changes: u32,
    /// How far a setup is that is at work, whatever it does.
    pub at_work: Option<Stage>,
    pub silence: Silence,
    /// All microphones, also those that cannot be used; or why they cannot be
    /// listed, in Windows' words.
    pub endpoints: Result<Vec<Endpoint>, String>,
    /// The microphone a voice chat gets that names none, if there is one.
    pub default_input: Option<String>,
    /// What the registry says about the effects of the installation's
    /// microphone. None if it could not be read or nothing is installed.
    pub effects: Option<FxState>,
    /// Whether another program records from that microphone. None if Windows
    /// does not say.
    pub others_recording: Option<bool>,
    pub recording: Hearing,
}
