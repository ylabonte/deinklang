//! The line between a window and the service.

use crate::audio::Audio;
use crate::core::Core;
use crate::proto::{Event, Request};

pub trait Link {
    /// Hands a request to the service.
    fn send(&mut self, request: Request);
    /// Tells the service what time it is: seconds on a steady clock. Call
    /// once per frame.
    fn advance(&mut self, now: f64);
    /// What the service has reported, oldest first.
    fn next_event(&mut self) -> Option<Event>;
    /// The window is going away and will ask nothing more.
    fn close(&mut self);
}

/// The service's core in the same process, run by the caller's own thread.
pub struct Local<A: Audio> {
    core: Core<A>,
}

impl<A: Audio> Local<A> {
    pub fn new(mut core: Core<A>) -> Self {
        core.attach();
        Self { core }
    }
}

impl<A: Audio> Link for Local<A> {
    fn send(&mut self, request: Request) {
        self.core.handle(request);
    }

    fn advance(&mut self, now: f64) {
        self.core.tick(now);
    }

    fn next_event(&mut self) -> Option<Event> {
        self.core.next_event()
    }

    fn close(&mut self) {
        self.core.save();
    }
}
