//! The block of memory the audio processing object shares with the tools:
//! settings go in, proof of life, meters and measured frames come out.
//!
//! The object runs inside the audio engine, on a realtime thread of a
//! process that belongs to the system. It may not wait for anybody, so the
//! block is nothing but 32-bit words that all sides read and write
//! atomically, and it lives in a file they all map (see `crate::mapping`).
//! The file is the block: [`BYTES`] bytes, the words in little-endian order
//! as on every Windows target. Whoever runs the program for the user is "the
//! service" here; the setup takes its place where it writes settings.
//!
//! | Words | Written by | Contents |
//! | --- | --- | --- |
//! | 0..3 | whoever creates the file | [`MAGIC`], [`VERSION`], [`WORDS`] |
//! | 8 | the service | sequence number of the settings |
//! | 9 | the service | its beat |
//! | 16..64, 64..112 | the service | two sets of settings: [`Mode`], original, 2 free, the 44 words of [`crate::wire`] |
//! | 128..134 | the reporter | process, rate, channels, largest block, [`State`]; and by any instance the last error |
//! | 136..145 | every instance | the counters ([`Counter`]) |
//! | 148 | every instance | the number given to the last one |
//! | 149, 150 | the reporter | its number (0 for none), its beat |
//! | 152..162 | the reporter | the meters ([`Levels`]) |
//! | 168 | the reporter | number of frames measured, wrapping |
//! | 256..384 | each instance its own | 16 entries of 8 words: number, process, [`State`], beat, rate, 3 free |
//! | 512..768 | the reporter | the last 128 frames measured: power, peak |
//!
//! Every other word is 0 and is left alone.
//!
//! **Settings.** They are many words that belong together, handed over
//! without a lock: the set in force is the one the sequence number names by
//! its lowest bit. A writer fills the other set and then raises the number,
//! so one that dies at any word leaves the older set in force and whole. A
//! reader looks at the number, copies the set, and looks again: if the number
//! is the same, nobody has touched the set meanwhile. There is one writer at
//! a time; two at once could mix their settings, which decoding would still
//! turn into valid ones.
//!
//! **Instances.** Windows may make one object for each stream, and all of
//! them work with one block: see [`crate::instance`].
//!
//! Every local user can write the file. Nothing read from it is trusted:
//! see [`crate::wire`], `Mode::from_word` and `measured`.

use std::sync::atomic::{AtomicU32, Ordering, fence};
use std::{fmt, io};

use deinklang_dsp::Settings;
use deinklang_dsp::calibration::Frame;

use crate::wire;

/// First word of every block: the letters `DKLG`.
pub const MAGIC: u32 = u32::from_le_bytes(*b"DKLG");

/// Version of the layout described in this module. A block with another
/// version is not used at all ([`crate::older`] reads the settings out of
/// earlier ones).
///
/// Version 2 added the leveller. Version 3 has two sets of settings, room for
/// several instances, and the measured frames.
pub const VERSION: u32 = 3;

/// Length of the block in words.
pub const WORDS: usize = 1024;

/// Length of the block, and of its file, in bytes.
pub const BYTES: usize = WORDS * 4;

/// The memory of a block.
pub type Words = [AtomicU32; WORDS];

pub(crate) const AT_MAGIC: usize = 0;
pub(crate) const AT_VERSION: usize = 1;
const AT_WORDS: usize = 2;

const AT_SEQUENCE: usize = 8;
const AT_SERVICE_BEAT: usize = 9;

/// The two sets of settings, and where things are within one.
const AT_SETS: [usize; 2] = [16, 64];
const SET: usize = 48;
const SET_MODE: usize = 0;
const SET_ORIGINAL: usize = 1;
const SET_SETTINGS: usize = 4;

pub(crate) const AT_PROCESS: usize = 128;
pub(crate) const AT_RATE: usize = 129;
pub(crate) const AT_CHANNELS: usize = 130;
pub(crate) const AT_MAX_FRAMES: usize = 131;
pub(crate) const AT_STATE: usize = 132;
const AT_ERROR: usize = 133;
pub(crate) const AT_COUNTERS: usize = 136;

pub(crate) const AT_LAST_NUMBER: usize = 148;
pub(crate) const AT_REPORTER: usize = 149;
pub(crate) const AT_REPORTER_BEAT: usize = 150;

const AT_LEVELS: usize = 152;
pub(crate) const AT_INPUT_PEAK: usize = AT_LEVELS;
pub(crate) const AT_OUTPUT_PEAK: usize = AT_LEVELS + 1;
pub(crate) const AT_GATE: usize = AT_LEVELS + 2;
pub(crate) const AT_COMPRESSOR: usize = AT_LEVELS + 3;
pub(crate) const AT_DEESSER: usize = AT_LEVELS + 4;
pub(crate) const AT_LIMITER: usize = AT_LEVELS + 5;
pub(crate) const AT_VOICE: usize = AT_LEVELS + 6;
pub(crate) const AT_LEVELLER: usize = AT_LEVELS + 7;
pub(crate) const AT_INPUT_POWER: usize = AT_LEVELS + 8;
pub(crate) const AT_OUTPUT_POWER: usize = AT_LEVELS + 9;

pub(crate) const AT_FRAMES: usize = 168;

/// The entries of the instances, and where things are within one.
const AT_ENTRIES: usize = 256;
const ENTRY: usize = 8;
pub(crate) const ENTRY_NUMBER: usize = 0;
pub(crate) const ENTRY_PROCESS: usize = 1;
pub(crate) const ENTRY_STATE: usize = 2;
pub(crate) const ENTRY_BEAT: usize = 3;
pub(crate) const ENTRY_RATE: usize = 4;

/// How many instances can have an entry at a time.
pub const ENTRIES: usize = 16;

const AT_RING: usize = 512;

/// How many of the frames measured last the block holds: 2.56 seconds.
pub const RING: u32 = 128;

const _: () = assert!(SET_SETTINGS + wire::WORDS == SET);
const _: () = assert!(AT_SETS[0] + SET <= AT_SETS[1] && AT_SETS[1] + SET <= AT_PROCESS);
const _: () = assert!(AT_COUNTERS + Counter::ALL.len() <= AT_LAST_NUMBER);
const _: () = assert!(AT_OUTPUT_POWER < AT_FRAMES);
const _: () = assert!(AT_ENTRIES + ENTRIES * ENTRY <= AT_RING);
const _: () = assert!(AT_RING + 2 * RING as usize <= WORDS);
// The number of frames wraps around, and the ring has to go on evenly then.
const _: () = assert!(RING.is_power_of_two());

/// How often a reader tries to get a consistent set of settings before it
/// gives up for this time. It runs on the realtime thread and must not
/// wait for a writer.
const READ_ATTEMPTS: usize = 3;

/// The place of word `word` of entry `index`.
pub(crate) fn entry(index: usize, word: usize) -> usize {
    AT_ENTRIES + (index % ENTRIES) * ENTRY + word
}

/// The place of the power in the ring for the frame with this number; the
/// peak follows. Within the ring whatever the number is.
pub(crate) fn in_ring(number: u32) -> usize {
    AT_RING + 2 * (number % RING) as usize
}

/// A level or a power as somebody has written it: one that no audio can have
/// (negative, or not a number) counts as none.
pub(crate) fn measured(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// What the object does with the audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Passes the audio through untouched.
    Bypass,
    /// Turns the signal down by a fixed [`PROBE_GAIN_DB`] and does nothing
    /// else: the first thing to try on a new machine, because it can be
    /// heard and measured and cannot go wrong.
    Probe,
    /// The voice chain with the settings from the block.
    Chain,
}

/// What the probe mode does to the level, in dB.
pub const PROBE_GAIN_DB: f32 = -12.0;

/// The same as the factor every sample is multiplied with.
pub const PROBE_GAIN: f32 = 0.251_188_64;

impl Mode {
    pub const ALL: [Self; 3] = [Self::Bypass, Self::Probe, Self::Chain];

    pub(crate) fn word(self) -> u32 {
        match self {
            Self::Bypass => 0,
            Self::Probe => 1,
            Self::Chain => 2,
        }
    }

    /// A word nobody defined leaves the audio alone.
    pub(crate) fn from_word(word: u32) -> Self {
        match word {
            1 => Self::Probe,
            2 => Self::Chain,
            _ => Self::Bypass,
        }
    }

    /// The name on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Self::Bypass => "bypass",
            Self::Probe => "probe",
            Self::Chain => "chain",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

/// What the tools tell the object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Control {
    pub mode: Mode,
    /// Whether the user wants to hear the microphone as it is for a moment,
    /// with the chain running on unheard. It is meant to count only while
    /// the service's beat moves ([`Block::service_beat`]). The object does
    /// not act on it yet, and nothing sets it.
    pub original: bool,
    pub settings: Settings,
}

/// What the object did with the most recent block of audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing was processed yet.
    Idle,
    /// The audio passed untouched because the mode says so, or because
    /// there are no settings to go by.
    Bypassed,
    Probe,
    Chain,
    /// The mode asks for the chain, but the microphone runs at a sample
    /// rate the chain does not work at (see
    /// [`deinklang_dsp::SAMPLE_RATES`]): the audio passed untouched.
    WrongRate,
    /// The processing failed earlier in this stream: the audio passes
    /// untouched until the stream starts again.
    Faulted,
}

impl State {
    pub(crate) fn word(self) -> u32 {
        match self {
            Self::Idle => 0,
            Self::Bypassed => 1,
            Self::Probe => 2,
            Self::Chain => 3,
            Self::WrongRate => 4,
            Self::Faulted => 5,
        }
    }

    fn from_word(word: u32) -> Self {
        match word {
            1 => Self::Bypassed,
            2 => Self::Probe,
            3 => Self::Chain,
            4 => Self::WrongRate,
            5 => Self::Faulted,
            _ => Self::Idle,
        }
    }
}

/// Things the object counts. They only ever go up and wrap around; what
/// matters to a reader is whether and how far one moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    /// Objects created.
    Created,
    /// Objects created as part of another object (COM aggregation), which
    /// is how the audio engine is expected to do it.
    Aggregated,
    /// Calls of `Initialize`.
    Initialized,
    /// Streams started (`LockForProcess`).
    Locked,
    /// Streams ended (`UnlockForProcess`).
    Unlocked,
    /// Blocks of audio processed (`APOProcess`): the heartbeat.
    Calls,
    /// Frames of audio processed.
    Frames,
    /// Formats the object refused. Windows switches an endpoint's effects
    /// off after ten failures in a row, and these count.
    Rejected,
    /// Failures caught inside the processing.
    Faults,
}

impl Counter {
    pub const ALL: [Self; 9] = [
        Self::Created,
        Self::Aggregated,
        Self::Initialized,
        Self::Locked,
        Self::Unlocked,
        Self::Calls,
        Self::Frames,
        Self::Rejected,
        Self::Faults,
    ];

    pub(crate) fn at(self) -> usize {
        AT_COUNTERS
            + match self {
                Self::Created => 0,
                Self::Aggregated => 1,
                Self::Initialized => 2,
                Self::Locked => 3,
                Self::Unlocked => 4,
                Self::Calls => 5,
                Self::Frames => 6,
                Self::Rejected => 7,
                Self::Faults => 8,
            }
    }
}

/// What one of the instances says about itself in its entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its number, never 0.
    pub number: u32,
    /// The process it runs in, never 0.
    pub process: u32,
    pub state: State,
    /// Goes up with every block of audio.
    pub beat: u32,
    /// Frames per second of its stream.
    pub rate: u32,
}

/// What the object reports about itself: the counters from all instances
/// together, the stream's format and the state from the one that reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// The process of the reporter (the audio engine).
    pub process: u32,
    /// Format of its stream: frames per second, channels and the largest
    /// number of frames in one block.
    pub rate: u32,
    pub channels: u32,
    pub max_frames: u32,
    pub state: State,
    /// The most recent error of any instance as an `HRESULT`, 0 if there
    /// was none.
    pub error: u32,
    /// The instances with a stream. One whose process was ended stays until
    /// its place is needed; see [`Self::running_since`].
    pub entries: [Option<Entry>; ENTRIES],
    counters: [u32; Counter::ALL.len()],
}

impl Status {
    pub fn counter(&self, counter: Counter) -> u32 {
        self.counters[counter.at() - AT_COUNTERS]
    }

    /// How many blocks of audio were processed between `earlier` and this.
    pub fn calls_since(&self, earlier: &Self) -> u32 {
        self.counter(Counter::Calls)
            .wrapping_sub(earlier.counter(Counter::Calls))
    }

    /// The instances that processed audio between `earlier` and this.
    pub fn running_since(&self, earlier: &Self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .zip(&earlier.entries)
            .filter_map(|(now, before)| {
                let now = now.as_ref()?;
                let beat = |entry: &Entry| (entry.number, entry.beat);
                (before.as_ref().map(beat) != Some(beat(now))).then_some(now)
            })
    }
}

/// The meters since they were last read: the extremes for everything but
/// `voice`, which is the latest value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    /// Highest absolute sample before and after the processing.
    pub input_peak: f32,
    pub output_peak: f32,
    /// Largest reduction of each dynamics stage in dB.
    pub gate_db: f32,
    pub compressor_db: f32,
    pub deesser_db: f32,
    pub limiter_db: f32,
    /// Probability (0..1) that speech is present.
    pub voice: f32,
    /// Largest gain of the leveller in dB.
    pub leveller_db: f32,
    /// Highest mean square of a block of audio before and after the
    /// processing.
    pub input_power: f32,
    pub output_power: f32,
}

/// Why a piece of memory is not a block this version can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mismatch {
    /// It does not start with [`MAGIC`].
    NotABlock,
    /// Written by a program with another layout.
    Version(u32),
    /// The right version with the wrong length: damaged.
    Length(u32),
    /// A file that is shorter than a block: so many bytes.
    Short(u64),
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotABlock => write!(f, "not a Deinklang shared block"),
            Self::Version(found) => write!(
                f,
                "shared block has layout version {found}, this program uses {VERSION}"
            ),
            Self::Length(found) => write!(
                f,
                "shared block says it is {found} words long instead of {WORDS}"
            ),
            Self::Short(found) => {
                write!(f, "shared block is {found} bytes long instead of {BYTES}")
            }
        }
    }
}

impl std::error::Error for Mismatch {}

/// What keeps a block's file from being used, by what can be done about
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// There is no file.
    Missing,
    /// There is one, and what it holds is no block: a power failure may
    /// leave zeros in place of what was written last. Nobody can be using
    /// it, so it can be made anew where it is.
    Damaged,
    /// It is the block of another version, whose effect may be using it.
    OtherVersion,
    /// The file could not be looked into.
    Unreachable,
}

impl Trouble {
    /// What an error of `mapping::open` stands for.
    pub fn of(error: &io::Error) -> Self {
        let mismatch = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Mismatch>());
        match mismatch {
            Some(Mismatch::Version(_)) => Self::OtherVersion,
            Some(Mismatch::NotABlock | Mismatch::Length(_) | Mismatch::Short(_)) => Self::Damaged,
            None if error.kind() == io::ErrorKind::NotFound => Self::Missing,
            None => Self::Unreachable,
        }
    }
}

/// A view of a shared block. Copies refer to the same memory, which is
/// borrowed: a tool gives it back when it is done (`mapping::Mapped`), the
/// object keeps it for the rest of the process, since it can be called at any
/// time.
#[derive(Clone, Copy)]
pub struct Block<'m> {
    words: &'m Words,
}

impl<'m> Block<'m> {
    /// Makes `words` a block that holds `control` and reports nothing yet.
    pub fn format(words: &'m Words, control: &Control) -> Self {
        // First, so that nobody takes a half-written block for a whole one.
        words[AT_MAGIC].store(0, Ordering::SeqCst);
        let block = Self { words };
        // The sequence number goes on from whatever is there: somebody who
        // has the memory mapped still notices that the settings are new. So
        // does the last number given out, which must not come up twice.
        block.write_control(control);
        let in_force = set_of(block.sequence());
        // Whoever still copies the set from before sees the new number.
        fence(Ordering::Release);
        for (at, word) in words.iter().enumerate() {
            if ![AT_SEQUENCE, AT_LAST_NUMBER].contains(&at)
                && !(in_force..in_force + SET).contains(&at)
            {
                word.store(0, Ordering::Relaxed);
            }
        }
        words[AT_WORDS].store(WORDS as u32, Ordering::Relaxed);
        words[AT_VERSION].store(VERSION, Ordering::Relaxed);
        words[AT_MAGIC].store(MAGIC, Ordering::SeqCst);
        block
    }

    /// Whether somebody formatted `words` as a block with this layout.
    pub fn check(words: &Words) -> Result<(), Mismatch> {
        if words[AT_MAGIC].load(Ordering::SeqCst) != MAGIC {
            return Err(Mismatch::NotABlock);
        }
        let version = words[AT_VERSION].load(Ordering::Relaxed);
        if version != VERSION {
            return Err(Mismatch::Version(version));
        }
        let length = words[AT_WORDS].load(Ordering::Relaxed);
        if length != WORDS as u32 {
            return Err(Mismatch::Length(length));
        }
        Ok(())
    }

    /// Uses `words` as a block if they pass [`Self::check`].
    pub fn attach(words: &'m Words) -> Result<Self, Mismatch> {
        Self::check(words).map(|()| Self { words })
    }

    /// Uses `words`, which have passed [`Self::check`] before. Whatever has
    /// become of them since, a block copes with it.
    #[cfg(windows)]
    pub(crate) fn checked(words: &'m Words) -> Self {
        Self { words }
    }

    pub(crate) fn word(&self, at: usize) -> &'m AtomicU32 {
        &self.words[at]
    }

    fn load(&self, at: usize) -> u32 {
        self.words[at].load(Ordering::Relaxed)
    }

    // The tools' side.

    /// Hands new settings to the object. One writer at a time.
    pub fn write_control(&self, control: &Control) {
        self.write_words(control, usize::MAX);
    }

    /// The first `limit` steps of [`Self::write_control`], each of which
    /// stores one word.
    fn write_words(&self, control: &Control, limit: usize) {
        let next = self.sequence().wrapping_add(1);
        let set = set_of(next);
        // A reader that sees any of the words below then also sees the
        // number that put this set out of force (the other half is the
        // fence in `read_control`).
        fence(Ordering::Release);
        let settings = wire::encode(&control.settings);
        let steps = [
            (set + SET_MODE, control.mode.word()),
            (set + SET_ORIGINAL, u32::from(control.original)),
        ]
        .into_iter()
        .chain((set + SET_SETTINGS..).zip(settings))
        .chain([(AT_SEQUENCE, next)]);
        for (at, value) in steps.take(limit) {
            // None before the one before it: the number comes last.
            self.words[at].store(value, Ordering::Release);
        }
    }

    /// Says that the service is there. To be called at least once a second.
    pub fn beat_as_service(&self) {
        self.words[AT_SERVICE_BEAT].fetch_add(1, Ordering::Relaxed);
    }

    pub fn status(&self) -> Status {
        Status {
            process: self.load(AT_PROCESS),
            rate: self.load(AT_RATE),
            channels: self.load(AT_CHANNELS),
            max_frames: self.load(AT_MAX_FRAMES),
            state: State::from_word(self.load(AT_STATE)),
            error: self.load(AT_ERROR),
            entries: std::array::from_fn(|index| self.entry(index)),
            counters: Counter::ALL.map(|counter| self.load(counter.at())),
        }
    }

    fn entry(&self, index: usize) -> Option<Entry> {
        let load = |word: usize| self.load(entry(index, word));
        let found = Entry {
            number: load(ENTRY_NUMBER),
            process: load(ENTRY_PROCESS),
            state: State::from_word(load(ENTRY_STATE)),
            beat: load(ENTRY_BEAT),
            rate: load(ENTRY_RATE),
        };
        (found.number != 0 && found.process != 0).then_some(found)
    }

    /// Reads the meters and starts them afresh.
    pub fn take_levels(&self) -> Levels {
        self.levels(|at| {
            if at == AT_VOICE {
                self.load(at)
            } else {
                self.words[at].swap(0, Ordering::Relaxed)
            }
        })
    }

    /// Reads the meters and leaves them as they are, for somebody who only
    /// looks: starting them afresh would take the peaks away from whoever
    /// shows them.
    pub fn peek_levels(&self) -> Levels {
        self.levels(|at| self.load(at))
    }

    fn levels(&self, read: impl Fn(usize) -> u32) -> Levels {
        let level = |at: usize| measured(f32::from_bits(read(at)));
        Levels {
            input_peak: level(AT_INPUT_PEAK),
            output_peak: level(AT_OUTPUT_PEAK),
            gate_db: level(AT_GATE),
            compressor_db: level(AT_COMPRESSOR),
            deesser_db: level(AT_DEESSER),
            limiter_db: level(AT_LIMITER),
            voice: level(AT_VOICE).min(1.0),
            leveller_db: level(AT_LEVELLER),
            input_power: level(AT_INPUT_POWER),
            output_power: level(AT_OUTPUT_POWER),
        }
    }

    // The object's side. Everything below is safe on the realtime thread.

    /// Number that changes whenever the settings were written.
    pub fn sequence(&self) -> u32 {
        self.words[AT_SEQUENCE].load(Ordering::Acquire)
    }

    /// The settings together with their [`Self::sequence`], or `None` if
    /// they were written faster than they could be read: ask again with the
    /// next block of audio.
    pub fn read_control(&self) -> Option<(u32, Control)> {
        for _ in 0..READ_ATTEMPTS {
            let before = self.sequence();
            let set = &self.words[set_of(before)..][..SET];
            let word = |at: usize| set[at].load(Ordering::Relaxed);
            let mode = word(SET_MODE);
            let original = word(SET_ORIGINAL);
            let settings = std::array::from_fn(|index| word(SET_SETTINGS + index));
            // See `write_words`.
            fence(Ordering::Acquire);
            if self.load(AT_SEQUENCE) == before {
                let control = Control {
                    mode: Mode::from_word(mode),
                    original: original != 0,
                    settings: wire::decode(&settings),
                };
                return Some((before, control));
            }
        }
        None
    }

    /// Moves while a service is there that looks after the settings.
    pub fn service_beat(&self) -> u32 {
        self.load(AT_SERVICE_BEAT)
    }

    pub fn count(&self, counter: Counter) {
        self.words[counter.at()].fetch_add(1, Ordering::Relaxed);
    }

    /// Remembers the most recent error (an `HRESULT`).
    pub fn set_error(&self, error: u32) {
        self.words[AT_ERROR].store(error, Ordering::Relaxed);
    }
}

impl Block<'static> {
    /// A block in ordinary memory, for one process alone. The memory is
    /// never given back.
    pub fn in_memory(control: &Control) -> Self {
        Self::format(Box::leak(zeroed()), control)
    }
}

/// Memory for a block.
pub fn zeroed() -> Box<Words> {
    Box::new([const { AtomicU32::new(0) }; WORDS])
}

/// Where the set of settings begins that this sequence number puts in force.
fn set_of(sequence: u32) -> usize {
    AT_SETS[(sequence & 1) as usize]
}

/// Follows the frames the effect measures ([`deinklang_dsp::calibration`]).
/// Every reader has one of its own, and none disturbs another.
#[derive(Clone, Copy, Debug)]
pub struct FrameReader {
    /// The number of frames that had been measured when it last looked.
    seen: u32,
}

impl FrameReader {
    /// Begins with the next frame that is measured.
    pub fn new(block: Block) -> Self {
        Self {
            seen: block.words[AT_FRAMES].load(Ordering::Acquire),
        }
    }

    /// Adds the frames measured since the last time to `into`. Whoever looks
    /// less often than every two seconds misses the oldest.
    pub fn read(&mut self, block: Block, into: &mut Vec<Frame>) {
        let count = block.words[AT_FRAMES].load(Ordering::Acquire);
        let new = count.wrapping_sub(self.seen);
        self.seen = count;
        // It went backwards: the block was made anew. What is in the ring
        // then is not known, so this begins from here.
        if new > u32::MAX / 2 {
            return;
        }
        let first = into.len();
        // The place of the frame before these may be the one that is being
        // written now.
        let held = new.min(RING - 1);
        for back in (1..=held).rev() {
            let at = in_ring(count.wrapping_sub(back));
            into.push(Frame {
                power: measured(f32::from_bits(block.load(at))),
                peak: measured(f32::from_bits(block.load(at + 1))),
            });
        }
        // What has been overwritten while it was copied is not what it was
        // taken for (the other half is the fence in `Instance::measured`).
        fence(Ordering::Acquire);
        let meanwhile = block.load(AT_FRAMES).wrapping_sub(count);
        let spoilt = spoilt(held, meanwhile);
        into.drain(first..first + spoilt as usize);
    }
}

/// How many of the last `held` frames, the oldest first, can no longer be
/// relied on after `meanwhile` more were measured. One more than were
/// finished may have been begun.
fn spoilt(held: u32, meanwhile: u32) -> u32 {
    held.saturating_sub((RING - 1).saturating_sub(meanwhile))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::{Instance, tests::stream};
    use deinklang_dsp::{Calibration, Macros, Meters};

    fn control(mode: Mode) -> Control {
        Control {
            mode,
            original: false,
            settings: Macros::default().to_settings(&Calibration::default()),
        }
    }

    #[test]
    fn what_is_wrong_with_a_file_is_told_by_what_can_be_done_about_it() {
        let holds = |mismatch: Mismatch| io::Error::new(io::ErrorKind::InvalidData, mismatch);
        let after_a_power_failure = Block::check(&zeroed()).unwrap_err();
        for (error, trouble) in [
            (holds(after_a_power_failure), Trouble::Damaged),
            (holds(Mismatch::Length(3)), Trouble::Damaged),
            (holds(Mismatch::Short(0)), Trouble::Damaged),
            (holds(Mismatch::Version(1)), Trouble::OtherVersion),
            (io::ErrorKind::NotFound.into(), Trouble::Missing),
            (io::ErrorKind::PermissionDenied.into(), Trouble::Unreachable),
            (io::Error::other("something else"), Trouble::Unreachable),
        ] {
            assert_eq!(Trouble::of(&error), trouble, "{error}");
        }
        assert_eq!(
            Mismatch::Short(100).to_string(),
            "shared block is 100 bytes long instead of 4096"
        );
    }

    #[test]
    fn new_settings_arrive_with_a_new_sequence() {
        let block = Block::in_memory(&control(Mode::Probe));
        let (first, _) = block.read_control().unwrap();

        let mut changed = control(Mode::Chain);
        changed.settings.output_gain_db = 3.0;
        block.write_control(&changed);

        let (second, read) = block.read_control().unwrap();
        assert_ne!(first, second);
        assert_eq!(read, changed);
        // Nothing written, nothing new.
        assert_eq!(block.sequence(), second);

        // As often as anybody likes, also past the end of the numbers.
        block
            .word(AT_SEQUENCE)
            .store(u32::MAX - 1, Ordering::Relaxed);
        for gain in [1.0, 2.0, 3.0, 4.0] {
            let before = block.sequence();
            changed.settings.output_gain_db = gain;
            changed.original = !changed.original;
            block.write_control(&changed);
            assert_eq!(
                block.read_control(),
                Some((before.wrapping_add(1), changed))
            );
        }
        assert_eq!(block.sequence(), 2);
    }

    #[test]
    fn readers_only_ever_see_settings_that_were_written() {
        let block = Block::in_memory(&control(Mode::Probe));
        // Two sets that differ in every number the writer touches.
        let quiet = Control {
            mode: Mode::Chain,
            original: false,
            settings: Settings {
                input_gain_db: -20.0,
                output_gain_db: -20.0,
                ..Settings::default()
            },
        };
        let loud = Control {
            mode: Mode::Probe,
            original: false,
            settings: Settings {
                input_gain_db: 20.0,
                output_gain_db: 20.0,
                ..Settings::default()
            },
        };

        std::thread::scope(|scope| {
            scope.spawn(|| {
                for round in 0..20_000 {
                    block.write_control(if round % 2 == 0 { &quiet } else { &loud });
                }
            });
            let mut seen = 0;
            for _ in 0..20_000 {
                if let Some((_, read)) = block.read_control() {
                    assert!(
                        read == quiet || read == loud || read == control(Mode::Probe),
                        "{read:?}"
                    );
                    seen += 1;
                }
            }
            assert!(seen > 0);
        });
    }

    #[test]
    fn memory_that_is_something_else_is_refused() {
        let words = &*zeroed();
        assert_eq!(Block::attach(words).err(), Some(Mismatch::NotABlock));

        Block::format(words, &control(Mode::Probe));
        assert!(Block::attach(words).is_ok());

        // The block of an earlier version, or of one to come.
        for other in [2, 4] {
            words[AT_VERSION].store(other, Ordering::Relaxed);
            assert_eq!(Block::attach(words).err(), Some(Mismatch::Version(other)));
        }
        words[AT_VERSION].store(VERSION, Ordering::Relaxed);
        words[AT_WORDS].store(64, Ordering::Relaxed);
        assert_eq!(Block::attach(words).err(), Some(Mismatch::Length(64)));

        for (mismatch, text) in [
            (Mismatch::NotABlock, "not a Deinklang shared block"),
            (Mismatch::Version(1), "layout version 1"),
            (Mismatch::Length(64), "64 words"),
        ] {
            assert!(mismatch.to_string().contains(text), "{mismatch}");
        }
    }

    #[test]
    fn the_probe_gain_is_twelve_decibels() {
        let exact = 10.0_f64.powf(f64::from(PROBE_GAIN_DB) / 20.0);
        assert!((f64::from(PROBE_GAIN) - exact).abs() < 1e-8);
    }

    #[test]
    fn modes_have_names() {
        for mode in Mode::ALL {
            assert_eq!(Mode::from_name(mode.name()), Some(mode));
            assert_eq!(Mode::from_word(mode.word()), mode);
        }
        assert_eq!(Mode::from_name("Probe"), None);
        assert_eq!(Mode::from_name(""), None);
    }

    #[test]
    fn a_new_block_holds_its_settings_and_reports_nothing() {
        let words = zeroed();
        // Whatever was there before.
        for (at, word) in words.iter().enumerate() {
            word.store((at as u32).wrapping_mul(0x0101_0101), Ordering::Relaxed);
        }
        let before = words[AT_SEQUENCE].load(Ordering::Relaxed);
        let block = Block::format(&words, &control(Mode::Probe));
        assert_eq!(
            block.read_control(),
            Some((before.wrapping_add(1), control(Mode::Probe))),
            "a reader from before notices"
        );

        let status = block.status();
        assert_eq!(status.state, State::Idle);
        assert_eq!((status.process, status.rate, status.error), (0, 0, 0));
        assert_eq!(status.entries, [None; ENTRIES]);
        for counter in Counter::ALL {
            assert_eq!(status.counter(counter), 0, "{counter:?}");
        }
        let levels = block.take_levels();
        assert_eq!((levels.input_peak, levels.output_power), (0.0, 0.0));
        assert_eq!(block.service_beat(), 0);
        let used = |at: usize| {
            at < 3
                || [AT_SEQUENCE, AT_LAST_NUMBER].contains(&at)
                || (set_of(block.sequence())..)
                    .take(SET)
                    .any(|word| word == at)
        };
        for (at, word) in words.iter().enumerate() {
            assert!(used(at) || word.load(Ordering::Relaxed) == 0, "word {at}");
        }
    }

    #[test]
    fn the_layout_is_the_documented_one() {
        // Read the raw words: this is the file format.
        let words = zeroed();
        let word = |at: usize| words[at].load(Ordering::Relaxed);
        let first = control(Mode::Chain);
        let block = Block::format(&words, &first);
        assert_eq!(word(0).to_le_bytes(), *b"DKLG");
        assert_eq!((word(1), word(2)), (3, 1024));
        assert_eq!(BYTES, 4096);

        // The first settings are in the second set, the next in the first.
        let second = Control {
            mode: Mode::Probe,
            original: true,
            settings: Settings {
                input_gain_db: 5.5,
                ..first.settings
            },
        };
        assert_eq!(word(8), 1, "the sequence number");
        assert_eq!((word(64), word(65)), (2, 0), "mode and original");
        assert_eq!(word(68), first.settings.input_gain_db.to_bits());
        assert_eq!(word(111), first.settings.leveller.bass_db.to_bits());
        assert_eq!(word(16), 0);
        block.write_control(&second);
        assert_eq!(word(8), 2);
        assert_eq!((word(16), word(17)), (1, 1));
        assert_eq!(word(20), 5.5_f32.to_bits());
        assert_eq!(word(63), second.settings.leveller.bass_db.to_bits());
        assert_eq!(word(64), 2, "the other set is left alone");

        block.beat_as_service();
        assert_eq!(word(9), 1);
        assert_eq!(block.service_beat(), 1);

        let mut instance = Instance::join(block, stream(4711));
        instance.begin(480);
        instance.measured(&Frame {
            power: 0.25,
            peak: 0.75,
        });
        instance.publish(&Meters {
            input_peak: 1.0,
            output_peak: 2.0,
            gate_db: 3.0,
            compressor_db: 4.0,
            deesser_db: 5.0,
            limiter_db: 6.0,
            voice: 0.5,
            leveller_db: 8.0,
            input_power: 9.0,
            output_power: 10.0,
        });
        instance.finish(480, State::Chain);
        block.set_error(0x887D_0003);
        assert_eq!(
            [
                word(128),
                word(129),
                word(130),
                word(131),
                word(132),
                word(133)
            ],
            [4711, 48_000, 2, 480, 3, 0x887D_0003]
        );
        assert_eq!([word(148), word(149), word(150)], [1, 1, 1]);
        let levels = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 0.5, 8.0, 9.0, 10.0_f32];
        for (at, level) in (152..).zip(levels) {
            assert_eq!(word(at), level.to_bits(), "word {at}");
        }
        assert_eq!(word(168), 1);
        assert_eq!(
            [word(256), word(257), word(258), word(259), word(260)],
            [1, 4711, 3, 1, 48_000]
        );
        assert_eq!(
            (word(512), word(513)),
            (0.25_f32.to_bits(), 0.75_f32.to_bits())
        );
        let mut second = Instance::join(block, stream(4711));
        second.begin(480);
        second.finish(480, State::Faulted);
        assert_eq!([word(264), word(265), word(266)], [2, 4711, 5]);

        assert_eq!(word(136 + 5), 2, "calls");
        assert_eq!(word(136 + 6), 960, "frames");
        for (at, counter) in (136..).zip(Counter::ALL) {
            let before = word(at);
            block.count(counter);
            assert_eq!(word(at), before + 1, "{counter:?}");
        }
    }

    #[test]
    fn a_writer_that_dies_at_any_word_leaves_the_older_settings_whole() {
        let words = zeroed();
        let first = control(Mode::Chain);
        let mut second = control(Mode::Probe);
        second.original = true;
        second.settings.input_gain_db = -7.0;
        second.settings.leveller.bass_db = 5.0;
        let mut third = first;
        third.settings.output_gain_db = 2.5;
        let steps = 2 + wire::WORDS + 1;
        for (older, newer) in [(first, second), (second, first)] {
            for died_after in 0..=steps {
                let block = Block::format(&words, &older);
                block.write_words(&newer, died_after);
                let in_force = if died_after < steps { older } else { newer };
                let when = format!("after {died_after} words");
                assert_eq!(block.read_control().unwrap().1, in_force, "{when}");
                // What it left behind does not get into the next set.
                block.write_control(&third);
                assert_eq!(block.read_control().unwrap().1, third, "{when}");
            }
        }
    }

    #[test]
    fn words_nobody_defined_mean_the_harmless_thing() {
        let block = Block::in_memory(&control(Mode::Chain));
        block
            .word(set_of(block.sequence()) + SET_MODE)
            .store(77, Ordering::Relaxed);
        assert_eq!(block.read_control().unwrap().1.mode, Mode::Bypass);
        block.word(AT_STATE).store(77, Ordering::Relaxed);
        assert_eq!(block.status().state, State::Idle);
        for state in [
            State::Idle,
            State::Bypassed,
            State::Probe,
            State::Chain,
            State::WrongRate,
            State::Faulted,
        ] {
            assert_eq!(State::from_word(state.word()), state);
        }

        // Levels no audio has.
        for level in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, -0.0] {
            for at in (AT_LEVELS..).take(10).chain([in_ring(0), in_ring(0) + 1]) {
                block.word(at).store(level.to_bits(), Ordering::Relaxed);
            }
            let levels = block.peek_levels();
            let none = Block::in_memory(&control(Mode::Chain)).peek_levels();
            assert_eq!(levels, none, "{level}");
            assert_eq!(block.take_levels(), none, "{level}");

            let mut reader = FrameReader::new(block);
            block.word(AT_FRAMES).store(1, Ordering::Relaxed);
            let mut frames = Vec::new();
            reader.read(block, &mut frames);
            assert_eq!(frames, [Frame::default()], "{level}");
            block.word(AT_FRAMES).store(0, Ordering::Relaxed);
        }
        block
            .word(AT_VOICE)
            .store(7.0_f32.to_bits(), Ordering::Relaxed);
        assert_eq!(block.peek_levels().voice, 1.0);
    }

    /// The frame that is measured as number `number`.
    fn frame(number: u32) -> Frame {
        Frame {
            power: (number + 1) as f32,
            peak: (2 * number + 1) as f32,
        }
    }

    #[test]
    fn a_reader_gets_every_frame_once_and_of_too_many_the_last() {
        let block = Block::in_memory(&control(Mode::Chain));
        // The number of frames wraps around within this test.
        block
            .word(AT_FRAMES)
            .store(u32::MAX - 99, Ordering::Relaxed);
        let mut instance = Instance::join(block, stream(1));
        instance.begin(480);
        instance.measured(&frame(0));
        let mut reader = FrameReader::new(block);
        let mut other = reader;
        let mut frames = Vec::new();
        reader.read(block, &mut frames);
        assert_eq!(frames, [], "what was measured before is not for this one");

        let mut number = 1;
        let mut measure = |many: u32| {
            for _ in 0..many {
                instance.measured(&frame(number));
                number += 1;
            }
        };
        let mut first = 1;
        for many in [1, 2, 0, 50, 127] {
            frames.clear();
            measure(many);
            reader.read(block, &mut frames);
            let expected: Vec<Frame> = (first..first + many).map(frame).collect();
            assert_eq!(frames, expected, "{many}");
            first += many;
        }
        // More than fit: the oldest are gone, and what comes is in order. It
        // is added to what the caller has.
        measure(300);
        reader.read(block, &mut frames);
        let expected: Vec<Frame> = (54..181).chain(354..481).map(frame).collect();
        assert_eq!(frames, expected);
        // A second reader is not disturbed by the first.
        frames.clear();
        other.read(block, &mut frames);
        assert_eq!(frames, expected[127..]);

        // The block was made anew: nothing until the next one is measured.
        block.word(AT_FRAMES).store(3, Ordering::Relaxed);
        frames.clear();
        reader.read(block, &mut frames);
        assert_eq!(frames, []);
        measure(1);
        reader.read(block, &mut frames);
        assert_eq!(frames, [frame(481)]);
    }

    #[test]
    fn frames_that_were_overwritten_while_they_were_copied_are_dropped() {
        for (held, meanwhile, dropped) in [
            (127, 0, 0),
            (127, 1, 1),
            (127, 126, 126),
            (127, 127, 127),
            (127, u32::MAX, 127),
            (1, 126, 0),
            (1, 127, 1),
            (0, 500, 0),
        ] {
            assert_eq!(spoilt(held, meanwhile), dropped, "{held}, {meanwhile}");
        }
    }

    #[test]
    fn a_reader_that_is_overtaken_only_gets_frames_that_were_measured() {
        let block = Block::in_memory(&control(Mode::Chain));
        let mut reader = FrameReader::new(block);
        const MANY: u32 = 200_000;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut instance = Instance::join(block, stream(1));
                instance.begin(480);
                for number in 0..MANY {
                    instance.measured(&frame(number));
                }
            });
            let mut last = 0.0;
            let mut frames = Vec::new();
            while last < MANY as f32 {
                frames.clear();
                reader.read(block, &mut frames);
                for frame in &frames {
                    assert_eq!(frame.peak, 2.0 * frame.power - 1.0, "of one piece");
                    assert!(frame.power > last, "in order");
                    last = frame.power;
                }
            }
        });
    }
}
