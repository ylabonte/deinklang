//! Placeholder for platforms without a layer for the background service,
//! so that everything else still builds there. A window then runs the
//! audio in its own process. Windows is one of them until its layer is
//! complete.

use std::process::Command;

use super::Stream;
use super::{
    Closed, Dial, Dialer, Fault, Halves, Host, Launched, Launcher, Listener, NoPlace, Order,
};

const UNSUPPORTED: Fault = Fault::NoPlace(NoPlace::Unsupported);

/// The host of a platform that has none.
pub struct Native(());

impl Native {
    pub fn for_this_user() -> Result<Self, Fault> {
        Err(UNSUPPORTED)
    }
}

/// What is never there.
pub enum Never {}

impl Stream for Never {
    fn split(self) -> std::io::Result<Halves> {
        match self {}
    }
}

impl Listener for Never {
    type Stream = Self;

    fn accept(&self) -> Result<Self, Closed> {
        match *self {}
    }

    fn closer(&self) -> Box<dyn Fn() + Send + Sync> {
        match *self {}
    }
}

impl Dialer for Never {
    type Stream = Self;

    fn dial(&self) -> Result<Self, Dial> {
        match *self {}
    }
}

impl Host for Native {
    type Claim = Never;
    type Listener = Never;
    type Dialer = Never;

    fn claim(&self) -> Result<Never, Fault> {
        Err(UNSUPPORTED)
    }

    fn listen(&self, claim: &Never) -> Result<Never, Fault> {
        match *claim {}
    }

    fn dialer(&self) -> Result<Never, Fault> {
        Err(UNSUPPORTED)
    }

    fn on_stop(&self, _tell: Box<dyn Fn() + Send + Sync>) -> Result<(), Fault> {
        Err(UNSUPPORTED)
    }
}

/// Starts nothing.
pub struct NativeLauncher(());

impl NativeLauncher {
    pub fn new(_command: impl Fn(&Order) -> Command + Send + 'static) -> Self {
        Self(())
    }
}

impl Launcher for NativeLauncher {
    fn launch(&self, _order: &Order) -> Result<Box<dyn Launched>, String> {
        Err(String::new())
    }
}

/// The program that is running, for starting it once more.
pub fn this_program() -> std::path::PathBuf {
    std::env::current_exe().unwrap_or_default()
}
