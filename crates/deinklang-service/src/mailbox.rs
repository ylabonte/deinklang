//! Where reports wait for somebody who may be slow to take them.
//!
//! Every report says how something stands now. So whoever falls behind
//! does not need the history: of each kind of report one waits, and a
//! newer one takes the place of the one that is waiting. That bounds what
//! can pile up for a client that reads slowly or not at all, by
//! construction, and whoever puts something in never waits.
//!
//! The one report that is not just a state is that of the displays: its
//! meters hold the extremes since the report before. Two of those are
//! merged instead ([`Slotted::absorb`]), so that a peak is not lost for
//! having come between two looks.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use crate::proto::Event;
use crate::wire::FromService;

/// Something that has a kind, of which the newest is all that matters.
pub trait Slotted: Sized {
    /// How many kinds there are.
    const SLOTS: usize;
    /// Which kind this is: a number below [`Self::SLOTS`].
    fn slot(&self) -> usize;
    /// Takes the place of one of the same kind that was still waiting,
    /// or takes it in.
    fn absorb(&mut self, newer: Self);
}

impl Slotted for Event {
    const SLOTS: usize = 7;

    fn slot(&self) -> usize {
        match self {
            Self::Welcome(_) => 0,
            Self::Config { .. } => 1,
            Self::Status(_) => 2,
            Self::Notice(_) => 3,
            Self::Inputs { .. } => 4,
            Self::Live(_) => 5,
            Self::Calibration { .. } => 6,
        }
    }

    fn absorb(&mut self, newer: Self) {
        match (self, newer) {
            (Self::Live(waiting), Self::Live(newer)) => waiting.absorb(newer),
            (waiting, newer) => *waiting = newer,
        }
    }
}

impl Slotted for FromService {
    const SLOTS: usize = Event::SLOTS + 2;

    fn slot(&self) -> usize {
        match self {
            Self::Event(event) => event.slot(),
            // The answer to a greeting is the one or the other.
            Self::Refused(_) => 0,
            Self::Closing(_) => Event::SLOTS,
            Self::Unknown => Event::SLOTS + 1,
        }
    }

    fn absorb(&mut self, newer: Self) {
        match (self, newer) {
            (Self::Event(waiting), Self::Event(newer)) => waiting.absorb(newer),
            (waiting, newer) => *waiting = newer,
        }
    }
}

struct State<T> {
    /// What is waiting, by kind.
    slots: Vec<Option<T>>,
    /// The kinds that have something waiting, in the order they got it.
    order: VecDeque<usize>,
    closed: bool,
}

/// A mailbox that keeps the newest of each kind.
pub struct Latest<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

impl<T: Slotted> Default for Latest<T> {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                slots: (0..T::SLOTS).map(|_| None).collect(),
                order: VecDeque::new(),
                closed: false,
            }),
            changed: Condvar::new(),
        }
    }
}

impl<T: Slotted> Latest<T> {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, State<T>> {
        // Nothing in here can leave the state half done.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts `item` in. Never waits. Nothing once the mailbox is closed.
    pub fn put(&self, item: T) {
        let mut state = self.state();
        if state.closed {
            return;
        }
        let slot = item.slot();
        match &mut state.slots[slot] {
            Some(waiting) => waiting.absorb(item),
            empty => {
                *empty = Some(item);
                state.order.push_back(slot);
            }
        }
        drop(state);
        self.changed.notify_all();
    }

    /// What has waited longest, if anything is waiting.
    pub fn try_take(&self) -> Option<T> {
        let mut state = self.state();
        let slot = state.order.pop_front()?;
        state.slots[slot].take()
    }

    /// Waits for something to take, at the longest until `deadline` if
    /// there is one. Nothing once the mailbox is closed and empty, or the
    /// time is over.
    pub fn take(&self, deadline: Option<Instant>) -> Option<T> {
        let mut state = self.state();
        loop {
            if let Some(slot) = state.order.pop_front() {
                return state.slots[slot].take();
            }
            if state.closed {
                return None;
            }
            state = match deadline {
                None => {
                    let waited = self.changed.wait(state);
                    waited.unwrap_or_else(PoisonError::into_inner)
                }
                Some(deadline) => {
                    let left = deadline.checked_duration_since(Instant::now())?;
                    let waited = self.changed.wait_timeout(state, left);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
    }

    /// Nothing more goes in. What is waiting can still be taken.
    pub fn close(&self) {
        self.state().closed = true;
        self.changed.notify_all();
    }

    /// Whether it is closed and everything was taken.
    pub fn finished(&self) -> bool {
        let state = self.state();
        state.closed && state.order.is_empty()
    }

    /// How many are waiting: never more than there are kinds.
    pub fn waiting(&self) -> usize {
        self.state().order.len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use deinklang_engine::MeterSnapshot;

    use super::*;
    use crate::attach::Reach;
    use crate::proto::{AudioState, Lifetime, Live, Status};
    use crate::wire::{Closing, Refusal, Refused};
    use crate::wizard::Phase;

    fn status(bypass: bool) -> Event {
        Event::Status(Status {
            audio: AudioState::Running,
            bypass,
            rate: 48_000,
            processed: None,
            reach: Reach::Every,
            tray: false,
        })
    }

    fn calibration(id: u64) -> Event {
        Event::Calibration {
            id,
            phase: Phase::Silence,
            progress: 0.0,
        }
    }

    fn live(peak: f32, bands: bool) -> Event {
        Event::Live(Live {
            meters: Some(MeterSnapshot {
                input_peak_db: peak,
                input_rms_db: -30.0,
                output_peak_db: peak,
                output_rms_db: -30.0,
                gate_db: 0.0,
                compressor_db: 0.0,
                deesser_db: 0.0,
                limiter_db: 0.0,
                leveller_db: 0.0,
                voice: 0.5,
                active: true,
            }),
            bands: bands.then(|| Box::new([-50.0; crate::analysis::POINTS])),
        })
    }

    fn all(mailbox: &Latest<Event>) -> Vec<Event> {
        std::iter::from_fn(|| mailbox.try_take()).collect()
    }

    #[test]
    fn the_newest_of_a_kind_takes_the_place_of_the_one_that_waits() {
        let mailbox = Latest::new();
        assert_eq!(mailbox.try_take(), None);
        mailbox.put(status(false));
        mailbox.put(calibration(1));
        mailbox.put(status(true));
        mailbox.put(Event::Notice(None));
        mailbox.put(calibration(2));
        assert_eq!(mailbox.waiting(), 3);
        // Each kind keeps the place in the queue it got first.
        assert_eq!(
            all(&mailbox),
            [status(true), calibration(2), Event::Notice(None)]
        );
        // Once taken, a kind queues up at the end again.
        mailbox.put(calibration(3));
        mailbox.put(status(false));
        assert_eq!(all(&mailbox), [calibration(3), status(false)]);
    }

    #[test]
    fn however_much_is_put_in_no_more_waits_than_there_are_kinds() {
        let mailbox = Latest::new();
        for round in 0..1_000_u64 {
            mailbox.put(status(round % 2 == 0));
            mailbox.put(calibration(round));
            mailbox.put(live(-20.0, false));
            mailbox.put(Event::Notice(None));
            mailbox.put(Event::Inputs {
                devices: Vec::new(),
                default: None,
            });
            mailbox.put(Event::Config {
                config: Box::default(),
                answered: round,
            });
        }
        assert_eq!(mailbox.waiting(), 6);
        assert!(mailbox.waiting() <= Event::SLOTS);
        assert!(all(&mailbox).contains(&calibration(999)));
    }

    #[test]
    fn moments_of_the_displays_are_merged_and_not_replaced() {
        let mailbox = Latest::new();
        // A peak, then a quiet moment without a new spectrum.
        mailbox.put(live(-1.0, true));
        mailbox.put(live(-40.0, false));
        let taken = all(&mailbox);
        assert_eq!(taken.len(), 1, "{taken:?}");
        // The higher peak, and the spectrum that only one of them had.
        assert_eq!(taken[0], live(-1.0, true));

        // Whoever waits for what is said gets it, or nothing in time.
        let mailbox: Latest<FromService> = Latest::new();
        let soon = Instant::now() + std::time::Duration::from_millis(20);
        assert_eq!(mailbox.take(Some(soon)), None);
        mailbox.put(FromService::Unknown);
        assert_eq!(mailbox.take(None), Some(FromService::Unknown));
        mailbox.put(FromService::Unknown);
        let soon = Instant::now() + std::time::Duration::from_secs(30);
        assert_eq!(mailbox.take(Some(soon)), Some(FromService::Unknown));
    }

    #[test]
    fn what_the_service_says_besides_reports_has_its_own_kinds() {
        let mailbox = Latest::new();
        let refused = FromService::Refused(Refused {
            reason: Refusal::Full,
            protocol: 1,
            program: "0.1.0".into(),
            process: 1,
            lifetime: Lifetime::Stays,
            config_file: None,
        });
        mailbox.put(FromService::Event(status(false)));
        mailbox.put(FromService::Closing(Closing::Unused));
        mailbox.put(refused.clone());
        mailbox.put(FromService::Event(live(-1.0, false)));
        mailbox.put(FromService::Event(live(-9.0, false)));
        mailbox.put(FromService::Event(status(true)));
        mailbox.put(FromService::Closing(Closing::Asked));
        mailbox.put(FromService::Unknown);
        assert!(mailbox.waiting() <= FromService::SLOTS);
        let taken: Vec<FromService> = std::iter::from_fn(|| mailbox.try_take()).collect();
        assert_eq!(taken.len(), 5, "{taken:?}");
        assert_eq!(taken[0], FromService::Event(status(true)));
        assert_eq!(taken[1], FromService::Closing(Closing::Asked));
        assert_eq!(taken[2], refused);
        // The two moments of the displays as one: the higher peak.
        assert_eq!(taken[3], FromService::Event(live(-1.0, false)));
        assert_eq!(taken[4], FromService::Unknown);
    }

    #[test]
    fn a_closed_mailbox_hands_out_what_it_has_and_takes_nothing_more() {
        let mailbox = Latest::new();
        mailbox.put(status(true));
        assert!(!mailbox.finished());
        mailbox.close();
        mailbox.put(calibration(1));
        assert!(!mailbox.finished());
        assert_eq!(mailbox.take(None), Some(status(true)));
        assert_eq!(mailbox.take(None), None);
        assert!(mailbox.finished());
    }

    #[test]
    fn whoever_waits_is_woken_by_what_arrives_by_the_end_and_by_the_time() {
        let mailbox = Arc::new(Latest::new());
        let waiting = {
            let mailbox = mailbox.clone();
            std::thread::spawn(move || (mailbox.take(None), mailbox.take(None)))
        };
        mailbox.put(status(true));
        mailbox.close();
        assert_eq!(waiting.join().unwrap(), (Some(status(true)), None));

        // With a time to wait until, nothing comes of nothing.
        let mailbox: Latest<Event> = Latest::new();
        let soon = Instant::now() + Duration::from_millis(20);
        assert_eq!(mailbox.take(Some(soon)), None);
        assert!(Instant::now() >= soon);
        assert!(!mailbox.finished());
        // What is there is handed out also after the time.
        mailbox.put(status(false));
        assert_eq!(mailbox.take(Some(soon)), Some(status(false)));
        let later = Instant::now() + Duration::from_secs(30);
        let mailbox = Arc::new(mailbox);
        let waiting = {
            let mailbox = mailbox.clone();
            std::thread::spawn(move || mailbox.take(Some(later)))
        };
        mailbox.put(status(true));
        assert_eq!(waiting.join().unwrap(), Some(status(true)));
    }
}
