//! The object's side of the block while a stream runs.
//!
//! Windows may make one object for each program that records, and all of them
//! work with one block. So each instance has an entry of its own, where it
//! says what it does: a failure behind one program is seen although the
//! streams of the others are fine. But only one of them, the reporter, writes
//! the meters and the measured frames. Mixed, they would describe a sound
//! nobody made, and spoil a calibration.
//!
//! Nobody hands these roles out. An instance takes them with one atomic
//! exchange, gives them back when its stream ends, and takes them from
//! another one that has stopped: audio that does not move for a while has no
//! instance behind it, for the engine may have been ended in the middle of a
//! block. If one that was only held up comes back, it finds that the role is
//! taken and leaves it; until it looks, a frame may be written by both.
//!
//! Everything here but [`Instance::join`] runs on the realtime thread. The
//! number of its steps has a bound, whatever is in the block and however
//! often others write to it, and nothing the block says can keep an instance
//! from processing audio. At worst it is not reported.

use std::sync::atomic::{Ordering, fence};

use deinklang_dsp::Meters;
use deinklang_dsp::calibration::Frame;

use crate::block::{
    AT_CHANNELS, AT_COMPRESSOR, AT_DEESSER, AT_FRAMES, AT_GATE, AT_INPUT_PEAK, AT_INPUT_POWER,
    AT_LAST_NUMBER, AT_LAST_STREAM, AT_LEVELLER, AT_LIMITER, AT_MAX_FRAMES, AT_OUTPUT_PEAK,
    AT_OUTPUT_POWER, AT_PROCESS, AT_RATE, AT_REPORTER, AT_REPORTER_BEAT, AT_STATE, AT_VOICE, Block,
    Counter, ENTRIES, ENTRY_BEAT, ENTRY_NUMBER, ENTRY_PROCESS, ENTRY_RATE, ENTRY_STATE, State,
    entry, in_ring, measured,
};

/// How long the reporter's beat may stand still before another instance
/// takes over, as a part of a second. It is counted in the audio of the one
/// that waits, which is the only clock there is on the realtime thread.
const PATIENCE: u32 = 5;

/// How often the reporter tries to raise a meter that somebody else changes at
/// the same moment. Whoever reads the meters changes each once, which takes a
/// second try. Only a program that keeps writing to them takes more, and then
/// what they show is not worth waiting for.
const TRIES: usize = 3;

/// The stream an instance processes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stream {
    /// The process this runs in, which is not 0 on any system.
    pub process: u32,
    /// Frames per second, channels, and the largest number of frames in one
    /// block of audio.
    pub rate: u32,
    pub channels: u32,
    pub max_frames: u32,
}

/// One instance, from the start of its stream until it is dropped.
pub struct Instance<'m> {
    block: Block<'m>,
    stream: Stream,
    /// Never 0.
    number: u32,
    /// Its place among the entries. None if all are taken: then it reports
    /// nothing.
    entry: Option<usize>,
    beat: u32,
    reporting: bool,
    /// Number and beat of the reporter when it was last seen to move, and
    /// how many frames went through here since.
    other: (u32, u32),
    waited: u32,
}

impl<'m> Instance<'m> {
    /// A stream starts.
    pub fn join(block: Block<'m>, stream: Stream) -> Self {
        let next = || {
            let last = block.word(AT_LAST_NUMBER).fetch_add(1, Ordering::Relaxed);
            last.wrapping_add(1)
        };
        // 0 stands for nobody, and comes up once in four billion streams.
        let number = match next() {
            0 => next().max(1),
            number => number,
        };
        let mut instance = Self {
            block,
            stream,
            number,
            entry: None,
            beat: 0,
            reporting: false,
            other: (0, 0),
            waited: 0,
        };
        // One that belongs to another process is what is left of an engine
        // that was ended. An empty one is preferred all the same: should
        // the other one be alive, it keeps its place that way.
        instance.entry = instance
            .find_entry(|process| process == 0)
            .or_else(|| instance.find_entry(|process| process != stream.process));
        // Now and not with the first block of audio: that Windows started a
        // stream and never sent any through it is worth knowing.
        for (at, value) in (AT_LAST_STREAM..).zip([
            stream.process,
            stream.rate,
            stream.channels,
            stream.max_frames,
        ]) {
            instance.store(at, value);
        }
        block.count(Counter::Locked);
        instance
    }

    /// Takes the first entry whose process passes `free`.
    fn find_entry(&self, free: impl Fn(u32) -> bool) -> Option<usize> {
        let index = (0..ENTRIES).find(|&index| {
            let process = self.load(entry(index, ENTRY_PROCESS));
            free(process) && self.claim(index, process)
        })?;
        for (word, value) in [
            (ENTRY_STATE, State::Idle.word()),
            (ENTRY_BEAT, self.beat),
            (ENTRY_RATE, self.stream.rate),
            (ENTRY_NUMBER, self.number),
        ] {
            self.store(entry(index, word), value);
        }
        Some(index)
    }

    /// Takes the entry at `index` if its process is still `seen`: of several
    /// that saw it free, one gets it.
    fn claim(&self, index: usize, seen: u32) -> bool {
        // If somebody gave it back, what they did with it was before this
        // (the other half is in `drop`).
        self.block
            .word(entry(index, ENTRY_PROCESS))
            .compare_exchange(
                seen,
                self.stream.process,
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .is_ok()
    }

    fn load(&self, at: usize) -> u32 {
        self.block.word(at).load(Ordering::Relaxed)
    }

    fn store(&self, at: usize, value: u32) {
        self.block.word(at).store(value, Ordering::Relaxed);
    }

    /// Whether the entry at `index` is still this one's. It is not if the
    /// block was made anew, or if somebody wrote over it.
    fn holds(&self, index: usize) -> bool {
        self.load(entry(index, ENTRY_PROCESS)) == self.stream.process
            && self.load(entry(index, ENTRY_NUMBER)) == self.number
    }

    /// Puts the reporter's role down, if it is this one's.
    fn step_down(&mut self) {
        self.reporting = false;
        // Somebody else may have taken it already, and keeps it.
        let _ = self.block.word(AT_REPORTER).compare_exchange(
            self.number,
            0,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }

    /// A block of `frames` frames is about to be processed: settles whether
    /// this instance reports it.
    pub fn begin(&mut self, frames: u32) {
        if !self.entry.is_some_and(|index| self.holds(index)) {
            // Only an empty one here: two instances of two processes would
            // take one from each other for ever.
            self.entry = self.find_entry(|process| process == 0);
        }
        if self.entry.is_none() {
            self.step_down();
            return;
        }
        let reporter = self.load(AT_REPORTER);
        if reporter == self.number {
            if !self.reporting {
                self.take_over();
            }
            return;
        }
        self.reporting = false;
        let seen = (reporter, self.load(AT_REPORTER_BEAT));
        if seen == self.other {
            self.waited = self.waited.saturating_add(frames);
        } else {
            self.other = seen;
            self.waited = 0;
        }
        if reporter != 0 && self.waited < self.stream.rate / PATIENCE {
            return;
        }
        let taken = self.block.word(AT_REPORTER).compare_exchange(
            reporter,
            self.number,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
        if taken.is_ok() {
            self.take_over();
        }
    }

    /// This instance reports from now on. The meters begin anew with it: what
    /// another stream left in them says nothing about this one.
    fn take_over(&mut self) {
        self.reporting = true;
        self.waited = 0;
        self.store(AT_REPORTER_BEAT, self.beat);
        self.store(AT_PROCESS, self.stream.process);
        self.store(AT_RATE, self.stream.rate);
        self.store(AT_CHANNELS, self.stream.channels);
        self.store(AT_MAX_FRAMES, self.stream.max_frames);
        self.block.take_levels();
        self.store(AT_VOICE, 0);
    }

    /// Whether this is the instance that writes the meters and the frames.
    pub fn is_reporting(&self) -> bool {
        self.reporting
    }

    /// Hands out a frame that was measured in front of the chain, if this
    /// is the reporter.
    pub fn measured(&self, frame: &Frame) {
        if !self.reporting {
            return;
        }
        let count = self.load(AT_FRAMES);
        let at = in_ring(count);
        // Whoever sees one of the two words below, in the place of the frame
        // that was there, also sees the number of frames before this one, and
        // from that knows that the older frame is gone (`FrameReader::read`).
        fence(Ordering::Release);
        self.store(at, measured(frame.power).to_bits());
        self.store(at + 1, measured(frame.peak).to_bits());
        self.block
            .word(AT_FRAMES)
            .store(count.wrapping_add(1), Ordering::Release);
    }

    /// Raises the meters to what one block of audio showed, if this is the
    /// reporter. A meter that others keep changing meanwhile is left as it is.
    pub fn publish(&self, meters: &Meters) {
        self.publish_beside(meters, |_| {});
    }

    /// `before` is called with the place of a meter before each try to raise
    /// it: the tests let others write there.
    fn publish_beside(&self, meters: &Meters, mut before: impl FnMut(usize)) {
        if !self.reporting {
            return;
        }
        for (at, value) in [
            (AT_INPUT_PEAK, meters.input_peak),
            (AT_OUTPUT_PEAK, meters.output_peak),
            (AT_GATE, meters.gate_db),
            (AT_COMPRESSOR, meters.compressor_db),
            (AT_DEESSER, meters.deesser_db),
            (AT_LIMITER, meters.limiter_db),
            (AT_LEVELLER, meters.leveller_db),
            (AT_INPUT_POWER, meters.input_power),
            (AT_OUTPUT_POWER, meters.output_power),
        ] {
            // The bit patterns of non-negative floats sort like the floats
            // themselves. Not `fetch_max`: that tries until it gets through,
            // and any program could keep it from that.
            let (word, value) = (self.block.word(at), measured(value).to_bits());
            let mut held = word.load(Ordering::Relaxed);
            for _ in 0..TRIES {
                if held >= value {
                    break;
                }
                before(at);
                match word.compare_exchange(held, value, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => break,
                    Err(now) => held = now,
                }
            }
        }
        self.store(AT_VOICE, measured(meters.voice).min(1.0).to_bits());
    }

    /// The heartbeat: a block of `frames` frames went through, and `state`
    /// is what happened to it.
    pub fn finish(&mut self, frames: u32, state: State) {
        self.beat = self.beat.wrapping_add(1);
        if let Some(index) = self.entry {
            self.store(entry(index, ENTRY_STATE), state.word());
            self.store(entry(index, ENTRY_BEAT), self.beat);
        }
        if self.reporting {
            self.store(AT_STATE, state.word());
            self.store(AT_REPORTER_BEAT, self.beat);
        }
        self.block
            .word(Counter::Frames.at())
            .fetch_add(frames, Ordering::Relaxed);
        self.block.count(Counter::Calls);
    }
}

impl Drop for Instance<'_> {
    /// The stream ends: the next one can have what this one held.
    fn drop(&mut self) {
        self.step_down();
        if let Some(index) = self.entry
            && self.holds(index)
        {
            self.store(entry(index, ENTRY_NUMBER), 0);
            // Last: from here on the entry is anybody's.
            self.block
                .word(entry(index, ENTRY_PROCESS))
                .store(0, Ordering::Release);
        }
        self.block.count(Counter::Unlocked);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::block::{Control, FrameReader, Mode, Status, zeroed};
    use deinklang_dsp::Settings;

    pub(crate) fn stream(process: u32) -> Stream {
        Stream {
            process,
            rate: 48_000,
            channels: 2,
            max_frames: 480,
        }
    }

    fn block() -> Block<'static> {
        Block::in_memory(&Control {
            mode: Mode::Chain,
            original: false,
            settings: Settings::default(),
        })
    }

    /// Ten milliseconds of audio go through, with this peak.
    fn run(instance: &mut Instance, state: State, peak: f32) {
        instance.begin(480);
        instance.measured(&Frame { power: peak, peak });
        instance.publish(&Meters {
            input_peak: peak,
            ..Meters::default()
        });
        instance.finish(480, state);
    }

    /// The state of every instance that has an entry.
    fn states(status: &Status) -> Vec<(u32, State)> {
        let entries = status.entries.iter().flatten();
        entries.map(|entry| (entry.number, entry.state)).collect()
    }

    #[test]
    fn a_stream_is_counted_and_its_format_and_heartbeat_are_seen() {
        let block = block();
        let before = block.status();
        let mut instance = Instance::join(block, stream(42));
        // The number of calls wraps around within this test.
        let calls = block.word(Counter::Calls.at());
        calls.store(u32::MAX, Ordering::Relaxed);
        let joined = block.status();
        assert_eq!(joined.running_since(&before).count(), 1, "it is new");
        run(&mut instance, State::Probe, 0.5);
        run(&mut instance, State::Probe, 0.5);
        let after = block.status();
        assert_eq!(after.calls_since(&joined), 2);
        assert_eq!(after.counter(Counter::Frames), 960);
        assert_eq!(after.counter(Counter::Locked), 1);
        assert_eq!(after.counter(Counter::Unlocked), 0);
        assert_eq!(after.state, State::Probe);
        assert_eq!(
            (after.process, after.rate, after.channels, after.max_frames),
            (42, 48_000, 2, 480)
        );
        let entry = after.entries[0].unwrap();
        assert_eq!((entry.process, entry.rate, entry.beat), (42, 48_000, 2));
        assert_eq!(after.running_since(&joined).collect::<Vec<_>>(), [&entry]);
        assert_eq!(after.running_since(&after).count(), 0);

        drop(instance);
        let ended = block.status();
        assert_eq!(ended.counter(Counter::Unlocked), 1);
        assert_eq!(ended.entries.iter().flatten().count(), 0);
        assert_eq!(ended.running_since(&after).count(), 0);
    }

    #[test]
    fn a_failure_in_the_instance_that_does_not_report_is_seen() {
        let block = block();
        let mut first = Instance::join(block, stream(1));
        let mut second = Instance::join(block, stream(1));
        let before = block.status();
        let mut frames = FrameReader::new(block);
        for _ in 0..100 {
            run(&mut first, State::Chain, 0.25);
            run(&mut second, State::Faulted, 0.75);
        }
        assert!(first.is_reporting() && !second.is_reporting());
        let status = block.status();
        assert_eq!(states(&status), [(1, State::Chain), (2, State::Faulted)]);
        assert_eq!(status.running_since(&before).count(), 2);
        assert_eq!(status.state, State::Chain);
        assert_eq!(status.calls_since(&before), 200, "both count");
        // Meters and frames are those of one stream.
        assert_eq!(block.take_levels().input_peak, 0.25);
        let mut measured = Vec::new();
        frames.read(block, &mut measured);
        assert_eq!(measured.len(), 100);
        assert!(measured.iter().all(|frame| frame.peak == 0.25));
    }

    #[test]
    fn the_next_instance_reports_as_soon_as_the_reporter_has_ended() {
        let block = block();
        let mut first = Instance::join(block, stream(1));
        run(&mut first, State::Chain, 0.75);
        let other = Stream {
            rate: 44_100,
            ..stream(1)
        };
        let mut second = Instance::join(block, other);
        run(&mut second, State::Bypassed, 0.25);
        assert!(!second.is_reporting());
        drop(first);
        run(&mut second, State::Bypassed, 0.25);
        assert!(second.is_reporting());
        let status = block.status();
        assert_eq!((status.rate, status.state), (44_100, State::Bypassed));
        // The meters begin anew with it.
        assert_eq!(block.peek_levels().input_peak, 0.25);
        // One that does not report takes nothing away when it ends.
        let mut third = Instance::join(block, stream(1));
        run(&mut third, State::Chain, 1.0);
        drop(third);
        run(&mut second, State::Bypassed, 0.25);
        assert!(second.is_reporting());
    }

    #[test]
    fn a_reporter_that_died_is_followed_by_another_after_a_fifth_of_a_second() {
        let block = block();
        let mut dead = Instance::join(block, stream(1));
        run(&mut dead, State::Chain, 0.75);
        // The engine is started anew, with another process.
        let mut next = Instance::join(block, stream(2));
        let mut waited = 0;
        while !next.is_reporting() {
            run(&mut next, State::Chain, 0.25);
            waited += 1;
            assert!(waited < 100);
        }
        // It looks once and then waits for 9600 frames.
        assert_eq!(waited, 21);
        assert_eq!(block.status().process, 2);

        // It was only held up: it finds the role taken and leaves it, for as
        // long as the other one goes on.
        for _ in 0..100 {
            run(&mut dead, State::Chain, 0.75);
            run(&mut next, State::Chain, 0.25);
        }
        assert!(next.is_reporting() && !dead.is_reporting());
        assert_eq!(block.status().process, 2);
        drop(dead);
        run(&mut next, State::Chain, 0.25);
        assert!(next.is_reporting());
    }

    #[test]
    fn entries_of_an_engine_that_was_ended_are_used_again() {
        let block = block();
        let old: Vec<_> = (0..ENTRIES)
            .map(|_| Instance::join(block, stream(1)))
            .collect();
        std::mem::forget(old);
        // All are taken, and belong to a process that is gone.
        let mut new: Vec<_> = (0..ENTRIES)
            .map(|_| Instance::join(block, stream(2)))
            .collect();
        assert!(
            block
                .status()
                .entries
                .iter()
                .flatten()
                .all(|entry| entry.process == 2)
        );

        // One more than there is room for: it processes and is not reported.
        let mut late = Instance::join(block, stream(2));
        run(&mut late, State::Faulted, 1.0);
        assert!(!late.is_reporting());
        assert!(
            states(&block.status())
                .iter()
                .all(|(_, state)| *state == State::Idle)
        );
        assert_eq!(block.status().counter(Counter::Calls), 1);
        // Until there is room.
        new.pop();
        run(&mut late, State::Faulted, 1.0);
        let state = states(&block.status())[ENTRIES - 1];
        assert_eq!(state, (late.number, State::Faulted));
    }

    #[test]
    fn an_empty_entry_goes_before_that_of_another_process() {
        let block = block();
        let mut others: Vec<_> = (0..ENTRIES)
            .map(|_| Instance::join(block, stream(1)))
            .collect();
        // Behind entries of the other process, which may be alive.
        drop(others.remove(5));
        let new = Instance::join(block, stream(2));
        assert_eq!(new.entry, Some(5));
        assert!(others.iter().all(|it| it.holds(it.entry.unwrap())));
    }

    #[test]
    fn a_running_stream_takes_no_entry_from_another_process() {
        let block = block();
        let mut late = Instance::join(block, stream(2));
        // Its entry goes to somebody else, as all the others do.
        block
            .word(entry(late.entry.unwrap(), ENTRY_PROCESS))
            .store(0, Ordering::Relaxed);
        let others: Vec<_> = (0..ENTRIES)
            .map(|_| Instance::join(block, stream(1)))
            .collect();
        for _ in 0..3 {
            run(&mut late, State::Chain, 0.5);
            assert_eq!(late.entry, None);
        }
        assert!(others.iter().all(|it| it.holds(it.entry.unwrap())));
    }

    #[test]
    fn a_stream_that_ends_gives_only_its_own_entry_back() {
        let block = block();
        let old = Instance::join(block, stream(1));
        let index = old.entry.unwrap();
        block
            .word(entry(index, ENTRY_PROCESS))
            .store(0, Ordering::Relaxed);
        // The same process, so that only the number tells them apart.
        let new = Instance::join(block, stream(1));
        assert_eq!(new.entry, Some(index));
        drop(old);
        assert!(new.holds(index));
        assert_eq!(states(&block.status()), [(new.number, State::Idle)]);
    }

    #[test]
    fn of_two_instances_that_see_the_same_free_entry_one_gets_it() {
        let block = block();
        let instances = [1, 2].map(|process| Instance::join(block, stream(process)));
        // An empty one, and one that a process has left behind.
        for free in [0, 9] {
            let holder = block.word(entry(7, ENTRY_PROCESS));
            holder.store(free, Ordering::Relaxed);
            // Both have looked, and then both take it.
            let taken = instances.each_ref().map(|it| it.claim(7, free));
            assert_eq!(taken, [true, false], "{free}");
            assert_eq!(holder.load(Ordering::Relaxed), 1);
        }
    }

    #[test]
    fn a_stream_is_known_before_any_audio_goes_through_it() {
        let block = block();
        let mut first = Instance::join(block, stream(1));
        assert_eq!(block.status().last_stream, stream(1));
        run(&mut first, State::Chain, 0.5);
        let other = Stream {
            process: 2,
            rate: 44_100,
            channels: 1,
            max_frames: 441,
        };
        let _second = Instance::join(block, other);
        run(&mut first, State::Chain, 0.5);
        let status = block.status();
        assert_eq!(status.last_stream, other);
        assert_eq!((status.process, status.rate), (1, 48_000), "the reporter");
    }

    #[test]
    fn instances_that_start_at_once_get_a_place_each() {
        for _ in 0..200 {
            let block = block();
            std::mem::forget(
                (0..ENTRIES)
                    .map(|_| Instance::join(block, stream(1)))
                    .collect::<Vec<_>>(),
            );
            let joined: Vec<Instance> = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..4)
                    .map(|_| scope.spawn(|| [(); 4].map(|()| Instance::join(block, stream(2)))))
                    .collect();
                let joined = threads
                    .into_iter()
                    .flat_map(|thread| thread.join().unwrap());
                joined.collect()
            });
            let mut entries: Vec<_> = joined.iter().map(|it| it.entry.unwrap()).collect();
            let mut numbers: Vec<_> = joined.iter().map(|it| it.number).collect();
            numbers.sort_unstable();
            numbers.dedup();
            assert_eq!(numbers.len(), ENTRIES);
            entries.sort_unstable();
            assert_eq!(entries, (0..ENTRIES).collect::<Vec<_>>());
            assert!(joined.iter().all(|it| it.holds(it.entry.unwrap())));
        }
    }

    #[test]
    fn no_instance_has_the_number_that_stands_for_nobody() {
        let block = block();
        block
            .word(AT_LAST_NUMBER)
            .store(u32::MAX, Ordering::Relaxed);
        assert_eq!(Instance::join(block, stream(1)).number, 1);
    }

    #[test]
    fn a_block_that_is_made_anew_under_a_stream_is_reported_to_again() {
        let words = zeroed();
        let control = Control {
            mode: Mode::Chain,
            original: false,
            settings: Settings::default(),
        };
        let block = Block::format(&words, &control);
        let mut instance = Instance::join(block, stream(7));
        run(&mut instance, State::Chain, 0.5);
        Block::format(&words, &control);
        assert_eq!(states(&block.status()), []);
        run(&mut instance, State::Chain, 0.5);
        assert_eq!(states(&block.status()), [(instance.number, State::Chain)]);
        assert!(instance.is_reporting());
        assert_eq!(block.status().process, 7);
        // Another one is not given its number.
        assert_ne!(Instance::join(block, stream(7)).number, instance.number);
    }

    #[test]
    fn a_reporter_whose_number_somebody_wrote_over_gets_back_to_it() {
        let block = block();
        let mut instance = Instance::join(block, stream(1));
        run(&mut instance, State::Chain, 0.5);
        block.word(AT_REPORTER).store(4711, Ordering::Relaxed);
        run(&mut instance, State::Chain, 0.5);
        assert!(!instance.is_reporting());
        for _ in 0..20 {
            run(&mut instance, State::Chain, 0.5);
        }
        assert!(instance.is_reporting());
        // Somebody gives it the role it does not have.
        let mut other = Instance::join(block, stream(1));
        block
            .word(AT_REPORTER)
            .store(other.number, Ordering::Relaxed);
        run(&mut other, State::Chain, 0.5);
        run(&mut instance, State::Chain, 0.5);
        assert!(other.is_reporting() && !instance.is_reporting());
    }

    #[test]
    fn whoever_writes_to_the_meters_all_the_time_does_not_hold_the_audio_up() {
        let block = block();
        let mut instance = Instance::join(block, stream(1));
        instance.begin(480);
        let meters = Meters {
            input_peak: 0.5,
            output_peak: 0.5,
            gate_db: 0.5,
            compressor_db: 0.5,
            deesser_db: 0.5,
            limiter_db: 0.5,
            leveller_db: 0.5,
            input_power: 0.5,
            output_power: 0.5,
            voice: 0.5,
        };
        // Somebody reads them right before they are raised: that costs one
        // more try and no value.
        let mut tries = 0;
        block.word(AT_INPUT_PEAK).store(1, Ordering::Relaxed);
        instance.publish_beside(&meters, |at| {
            tries += 1;
            if at == AT_INPUT_PEAK {
                block.word(at).store(0, Ordering::Relaxed);
            }
        });
        assert_eq!(tries, 9 + 1);
        let levels = block.take_levels();
        assert_eq!((levels.input_peak, levels.output_power), (0.5, 0.5));

        // Somebody writes to each of them before every try.
        let mut tries = 0;
        instance.publish_beside(&meters, |at| {
            tries += 1;
            assert!(tries <= 9 * TRIES, "it goes on trying");
            block.word(at).fetch_xor(1, Ordering::Relaxed);
        });
        assert_eq!(tries, 9 * TRIES);
        // Theirs stay, and what nobody disturbs is said all the same.
        let levels = block.take_levels();
        assert!(levels.input_peak < 0.5 && levels.output_power < 0.5);
        assert_eq!(levels.voice, 0.5);
    }

    #[test]
    fn meters_hold_the_extremes_until_they_are_read() {
        let block = block();
        let mut instance = Instance::join(block, stream(1));
        instance.begin(480);
        for (peak, reduction, voice) in [(0.1, 2.0, 0.9), (0.5, 6.0, 0.2), (0.2, 1.0, 0.7)] {
            instance.publish(&Meters {
                input_peak: peak,
                output_peak: peak / 2.0,
                compressor_db: reduction,
                limiter_db: reduction / 2.0,
                leveller_db: 2.0 * reduction,
                input_power: peak * peak,
                output_power: peak * peak / 4.0,
                voice,
                ..Meters::default()
            });
        }
        // Looking changes nothing.
        let seen = block.peek_levels();
        let levels = block.take_levels();
        assert_eq!(seen, levels);
        assert_eq!((levels.input_peak, levels.output_peak), (0.5, 0.25));
        assert_eq!((levels.input_power, levels.output_power), (0.25, 0.0625));
        assert_eq!((levels.compressor_db, levels.limiter_db), (6.0, 3.0));
        assert_eq!((levels.gate_db, levels.leveller_db), (0.0, 12.0));
        assert_eq!(levels.voice, 0.7);

        let idle = block.take_levels();
        assert_eq!((idle.input_peak, idle.input_power), (0.0, 0.0));
        assert_eq!((idle.compressor_db, idle.leveller_db), (0.0, 0.0));

        // A broken value does not stick.
        instance.publish(&Meters {
            input_peak: f32::NAN,
            input_power: f32::INFINITY,
            deesser_db: -0.0,
            voice: 7.0,
            ..Meters::default()
        });
        instance.publish(&Meters {
            input_power: 0.5,
            voice: 7.0,
            ..Meters::default()
        });
        let levels = block.take_levels();
        assert_eq!((levels.input_peak, levels.input_power), (0.0, 0.5));
        assert_eq!((levels.deesser_db, levels.voice), (0.0, 1.0));
    }
}
