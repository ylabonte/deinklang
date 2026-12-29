//! The platform layer of the background service: everything about it that
//! an operating system does in its own way lives behind this module, and
//! nothing else in the crate does.
//!
//! What is the same everywhere is written once and knows nothing of this:
//! the requests and reports ([`crate::proto`]), how they look on the line
//! ([`crate::wire`]), who is connected ([`crate::hub`]), the service's
//! loop ([`crate::server`]) and the client's side ([`crate::client`]). They
//! are tested on [`memory`], a host that exists in memory only, which is
//! what shows that they need no particular system.
//!
//! # Porting
//!
//! Add a module for the platform next to `linux.rs` with a type that
//! implements [`Host`], and a [`Launcher`]. Four things are asked of it:
//!
//! * **One service per user.** [`Host::claim`] hands out a claim that only
//!   one process of a user can hold at a time, and that the system takes
//!   back when the process dies, however it dies. (Linux and Windows: a
//!   lock on a file.)
//! * **A place only the user can reach.** [`Host::listen`] opens it for
//!   whoever holds the claim, [`Host::dialer`] finds it. Both ends make
//!   sure that the other belongs to the same user: a [`Listener`] hands
//!   out no stream of anybody else, and a [`Dialer`] answers
//!   [`Dial::Stranger`] if somebody else listens. (Linux: a Unix socket
//!   in a directory of the user's own. Windows: a named pipe with an
//!   access list for the user, at which both ends look.) Waiting
//!   for a client can be ended from another thread without a way to that
//!   place, which may be gone by then. (Linux: `poll` on the socket and on
//!   a line of the listener's own, which works on every Unix. Windows: an
//!   event next to the overlapped wait for a client.)
//! * **Streams of bytes** in both directions ([`Stream`]) whose two halves
//!   can be used from two threads, where a write to a peer that does not
//!   read fails after a while instead of waiting for ever, and where
//!   hanging up wakes whoever waits on either half. A stream that is not
//!   taken apart can be told one line and closed without any waiting
//!   ([`Stream::turn_away`]): a service says so to whoever it has no room
//!   for. (Linux: a write that does not block. Windows: a write to the
//!   pipe that is not waited for.)
//! * **Being told to end.** [`Host::on_stop`] calls back when the system
//!   or the user asks the process to end. (Linux: SIGTERM, SIGINT and
//!   SIGHUP. Windows: nothing yet; it will be the end of the session.)
//!
//! A [`Launcher`] starts the program once more as a service, cut loose
//! from the window that asks for it.
//!
//! What of this can be tested without knowing the system is in
//! `contract.rs`, which the tests of every layer run on their own.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use crate::config::Config;
use crate::core::Save;
use crate::proto::Lifetime;

#[cfg(test)]
mod contract;
pub mod memory;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub use linux::{Linux as Native, this_program};
#[cfg(target_os = "linux")]
pub use program::ProgramLauncher as NativeLauncher;

#[cfg(any(target_os = "linux", windows))]
pub mod program;

/// Complete but for being told to end, and so not yet the program's service on
/// Windows. A window that does without one uses its lock.
#[cfg(windows)]
pub mod windows;

#[cfg(not(target_os = "linux"))]
pub mod unsupported;
#[cfg(not(target_os = "linux"))]
pub use unsupported::{Native, NativeLauncher, this_program};

/// How long a claim waits for a service that is just ending.
const CLAIM_PATIENCE: Duration = Duration::from_secs(1);
/// How long a write may make no progress before the peer is given up on.
const STALL: Duration = Duration::from_secs(10);

/// What a platform has to provide for the service and its clients.
pub trait Host {
    /// The right to be the one service of this user. Given back when it
    /// is dropped, and by the system when the process dies.
    type Claim: Send + 'static;
    type Listener: Listener;
    type Dialer: Dialer;

    /// Claims the right to be the service. [`Fault::Taken`] if somebody
    /// holds it, also after waiting a moment for a service that is just
    /// ending.
    fn claim(&self) -> Result<Self::Claim, Fault>;
    /// Opens the place where clients find the service. It takes the claim
    /// because only its holder may clear away what a service that crashed
    /// has left there.
    fn listen(&self, claim: &Self::Claim) -> Result<Self::Listener, Fault>;
    /// What a client connects with.
    fn dialer(&self) -> Result<Self::Dialer, Fault>;
    /// Calls `tell` from an ordinary thread whenever the process is asked
    /// to end. From then on such a request does not end the process by
    /// itself any more, but for one that is repeated because the end takes
    /// too long.
    fn on_stop(&self, tell: Box<dyn Fn() + Send + Sync>) -> Result<(), Fault>;
    /// What the service that holds `claim` writes its configuration with.
    /// A process that has died writes nothing, so there is nothing to see
    /// to on a real system. It is asked for because of [`memory`], where
    /// the "process" is a thread and goes on after its crash.
    fn saving(&self, _claim: &Self::Claim) -> Save {
        Box::new(Config::save)
    }
    /// Cuts the process loose from whoever started it, so that it does not
    /// end with them. Nothing where that is not needed.
    fn detach(&self) {}
}

/// The service's end of the place where clients find it. Dropping it
/// removes what it put there.
pub trait Listener: Send + 'static {
    type Stream: Stream;
    /// Waits for the next client. Only clients of the same user come out
    /// of it; anybody else is turned away without a word. A failure that
    /// may pass is waited out in here. [`Closed`] once [`Self::closer`]
    /// was called.
    fn accept(&self) -> Result<Self::Stream, Closed>;
    /// A way to end a waiting [`Self::accept`] from another thread. It
    /// works whatever has become of the place meanwhile, and never
    /// waits: the place may be gone when a service ends (a session that
    /// the service outlived takes its directory along), or lead to
    /// another service. So it does not go through the place.
    fn closer(&self) -> Box<dyn Fn() + Send + Sync>;
}

/// The listener was closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Closed;

pub trait Dialer: Send + 'static {
    type Stream: Stream;
    fn dial(&self) -> Result<Self::Stream, Dial>;
}

/// Why dialing gave no stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dial {
    /// No service is listening. What a service that crashed has left
    /// behind counts as nobody.
    Nobody,
    /// What listens does not belong to this user.
    Stranger,
    Fault(Fault),
}

/// A connection between a client and the service.
pub trait Stream: Send + 'static {
    /// Takes it apart for two threads.
    fn split(self) -> std::io::Result<Halves>;
    /// Says `last_words` to the other end and hangs up, without reading
    /// anything and without ever waiting: for a connection that nobody
    /// has the room to attend to. A connection that was only just made
    /// takes a line at once. What it does not take at once is not said:
    /// the other end then finds the end of the stream, after no line or
    /// half of one. What the other end has said meanwhile is not read,
    /// and does not keep it from reading this.
    ///
    /// A stream that has no way of saying something without waiting
    /// leaves this as it is, and goes without a word: whoever asks then
    /// cannot tell a service that is full from one that has just gone,
    /// and looks again.
    fn turn_away(self, _last_words: &[u8])
    where
        Self: Sized,
    {
    }
}

/// The two directions of a [`Stream`]. Neither waits for the other.
pub struct Halves {
    /// Reading gives nothing more (zero bytes or an error) once either
    /// side has hung up.
    pub reader: Box<dyn Read + Send>,
    /// A write that makes no progress for the transport's stall time
    /// fails.
    pub writer: Box<dyn Write + Send>,
    /// Ends both directions and wakes whoever waits on them. What was
    /// written before is still delivered.
    pub hang_up: Box<dyn Fn() + Send + Sync>,
}

/// What a service is started as, if one has to be started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    /// How long it goes on.
    pub lifetime: Lifetime,
    /// Where it keeps its configuration; where it chooses to, if no file
    /// is named.
    pub config_file: Option<String>,
}

impl Order {
    /// A service that keeps its configuration where it chooses to.
    pub const fn lasting(lifetime: Lifetime) -> Self {
        Self {
            lifetime,
            config_file: None,
        }
    }
}

/// Starts a service for a window.
pub trait Launcher: Send + 'static {
    /// Starts one as `order` says. What the system said if it could not
    /// be started.
    fn launch(&self, order: &Order) -> Result<Box<dyn Launched>, String>;
}

/// A service that was started.
pub trait Launched: Send {
    /// Whether it has ended already: it may have found another service in
    /// its place, or it may not have got anywhere.
    fn ended(&mut self) -> bool;
}

/// Why the platform's part did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Another service of this user is running.
    Taken,
    /// There is no place for the service.
    NoPlace(NoPlace),
    /// The operating system refused; what it was about and what it said.
    System { path: PathBuf, words: String },
}

/// Why there is no place for the service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoPlace {
    /// There is no platform layer for this operating system yet.
    Unsupported,
    /// The environment variable that names the place is not set, or does
    /// not name a full path.
    NotSet(&'static str),
    /// The place is not the user's alone.
    NotPrivate(PathBuf),
    /// The name of the place is common to all users, and something holds it
    /// that is not a service of this user's alone.
    NameTaken(PathBuf),
}
