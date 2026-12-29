//! What moves in the shared block, and for how long something has been so.
//! Nobody tells the service when the effect stops; it can only be seen not to
//! go on.

use std::time::Duration;

use deinklang_windows::block::{Counter, ENTRIES, Entry, Status};

/// What was seen to move within this time moves.
pub const LIVE: Duration = Duration::from_secs(1);

/// For how long the effect has to stand still while it should run before that
/// is a fault: a stream takes a moment to begin.
pub const STANDSTILL: Duration = Duration::from_secs(2);

/// Since when something holds, without a break.
#[derive(Clone, Copy, Debug, Default)]
pub struct Since(Option<Duration>);

impl Since {
    pub fn note(&mut self, holds: bool, now: Duration) {
        self.0 = holds.then(|| self.0.unwrap_or(now));
    }

    pub fn lasts(&self, time: Duration, now: Duration) -> bool {
        self.0
            .is_some_and(|since| now.saturating_sub(since) >= time)
    }

    /// Whether it holds and already did before `at`.
    fn began_before(&self, at: Duration) -> bool {
        self.0.is_some_and(|since| since < at)
    }
}

/// An instance as it was last seen.
#[derive(Clone, Copy)]
struct Instance {
    entry: Entry,
    /// When it was new. None if it was there from the beginning.
    came_at: Option<Duration>,
    moved_at: Option<Duration>,
}

impl Instance {
    fn lives(&self, now: Duration) -> bool {
        self.moved_at
            .is_some_and(|at| now.saturating_sub(at) < LIVE)
    }
}

/// Follows the effect through what it reports.
pub struct Motion {
    calls: u32,
    /// When a block of audio was last seen to have been processed.
    moved_at: Option<Duration>,
    still: Since,
    instances: [Option<Instance>; ENTRIES],
}

impl Motion {
    /// Nothing counts as moving that was not seen to: what is in the block may
    /// be left from an engine that was ended.
    pub fn new(status: &Status, now: Duration) -> Self {
        let mut still = Since::default();
        still.note(true, now);
        Self {
            calls: status.counter(Counter::Calls),
            moved_at: None,
            still,
            instances: status.entries.map(|entry| {
                entry.map(|entry| Instance {
                    entry,
                    came_at: None,
                    moved_at: None,
                })
            }),
        }
    }

    pub fn update(&mut self, status: &Status, now: Duration) {
        let calls = status.counter(Counter::Calls);
        if calls != self.calls {
            self.calls = calls;
            self.moved_at = Some(now);
            self.still = Since::default();
        }
        self.still.note(true, now);
        for (known, entry) in self.instances.iter_mut().zip(status.entries) {
            *known = entry.map(|entry| {
                // One that is new has begun since the last look, and begins to
                // count at 0.
                let (before, came_at, moved_at) = match known {
                    Some(known) if known.entry.number == entry.number => {
                        (known.entry.beat, known.came_at, known.moved_at)
                    }
                    _ => (0, Some(now), None),
                };
                let moved = entry.beat != before;
                Instance {
                    entry,
                    came_at,
                    moved_at: if moved { Some(now) } else { moved_at },
                }
            });
        }
    }

    /// Whether any audio is being processed.
    pub fn moves(&self, now: Duration) -> bool {
        self.moved_at
            .is_some_and(|at| now.saturating_sub(at) < LIVE)
    }

    /// Whether none was for so long that it should have been, if anybody
    /// records.
    pub fn stands_still(&self, now: Duration) -> bool {
        self.still.lasts(STANDSTILL, now)
    }

    /// The instances that process audio.
    pub fn live(&self, now: Duration) -> Vec<Entry> {
        let instances = self.instances.iter().flatten();
        instances
            .filter(|instance| instance.lives(now))
            .map(|instance| instance.entry)
            .collect()
    }

    /// Whether an instance processes audio that came while `since` already
    /// held. One that found every entry taken comes when it gets one, which
    /// may be long after it began. To tell that, the numbers given out would
    /// have to be followed too, and it takes more than [`ENTRIES`] streams at
    /// once: it is accepted.
    pub fn has_begun_during(&self, since: &Since, now: Duration) -> bool {
        self.instances.iter().flatten().any(|instance| {
            instance.lives(now) && instance.came_at.is_some_and(|at| since.began_before(at))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use deinklang_windows::Block;
    use deinklang_windows::block::{State, zeroed};
    use deinklang_windows::instance::Instance as Stream;

    use super::*;
    use crate::scripted::{block, stream};

    /// Where the block counts the blocks of audio.
    const CALLS: usize = 141;

    fn at(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    #[test]
    fn something_lasts_only_without_a_break() {
        let mut since = Since::default();
        assert!(!since.lasts(at(0), at(9_000)));
        since.note(true, at(1_000));
        since.note(true, at(2_000));
        assert!(!since.lasts(STANDSTILL, at(2_999)));
        assert!(since.lasts(STANDSTILL, at(3_000)));
        since.note(false, at(3_000));
        since.note(true, at(3_100));
        assert!(!since.lasts(STANDSTILL, at(5_000)));
        assert!(since.lasts(STANDSTILL, at(5_100)));
    }

    #[test]
    fn what_an_ended_engine_left_does_not_live() {
        let block = block();
        let mut left = Stream::join(block, stream(1));
        left.finish(480, State::Faulted);
        let mut motion = Motion::new(&block.status(), at(0));
        motion.update(&block.status(), at(100));
        assert!(!motion.moves(at(100)) && motion.live(at(100)).is_empty());
        assert!(!motion.stands_still(at(1_999)));
        assert!(motion.stands_still(at(2_000)));

        // It was only held up.
        left.finish(480, State::Faulted);
        motion.update(&block.status(), at(2_100));
        assert!(motion.moves(at(2_100)) && !motion.stands_still(at(2_100)));
        assert_eq!(motion.live(at(2_100)).len(), 1);
        // A second later it still is, and then no more.
        motion.update(&block.status(), at(3_099));
        assert!(motion.moves(at(3_099)));
        assert_eq!(motion.live(at(3_099)).len(), 1);
        motion.update(&block.status(), at(3_100));
        assert!(!motion.moves(at(3_100)) && motion.live(at(3_100)).is_empty());
        assert!(!motion.stands_still(at(4_000)));
        assert!(motion.stands_still(at(4_100)));
    }

    #[test]
    fn a_counter_that_goes_back_moves_too() {
        let words = Box::leak(zeroed());
        let block = Block::format(words, &block().read_control().unwrap().1);
        // It wraps, and any program can set it.
        for before in [u32::MAX, 7] {
            let calls = &words[CALLS];
            calls.store(before, Ordering::Relaxed);
            let mut motion = Motion::new(&block.status(), at(0));
            assert_eq!(block.status().counter(Counter::Calls), before);
            calls.store(0, Ordering::Relaxed);
            motion.update(&block.status(), at(3_000));
            assert!(motion.moves(at(3_000)) && !motion.stands_still(at(3_000)));
        }
    }

    #[test]
    fn a_stream_lives_from_its_first_block_of_audio() {
        let block = block();
        let mut motion = Motion::new(&block.status(), at(0));
        let mut first = Stream::join(block, stream(1));
        motion.update(&block.status(), at(100));
        assert!(motion.live(at(100)).is_empty(), "it has begun, no more");
        first.finish(480, State::Chain);
        motion.update(&block.status(), at(200));
        assert_eq!(motion.live(at(200)).len(), 1);
        // The next one gets its place, and is not taken for it.
        drop(first);
        let mut second = Stream::join(block, stream(1));
        motion.update(&block.status(), at(300));
        assert!(motion.live(at(300)).is_empty());
        second.finish(480, State::WrongRate);
        motion.update(&block.status(), at(400));
        assert_eq!(motion.live(at(400))[0].state, State::WrongRate);
        drop(second);
        motion.update(&block.status(), at(500));
        assert!(motion.live(at(500)).is_empty());
    }
}
