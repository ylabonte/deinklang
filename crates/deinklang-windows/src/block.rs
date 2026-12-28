//! The block of memory the audio processing object shares with the tools:
//! settings go in, proof of life and meters come out.
//!
//! The object runs inside the audio engine, on a realtime thread of a
//! process that belongs to the system. It may not wait for anybody, so the
//! block is nothing but 32-bit words that both sides read and write
//! atomically, and it lives in a file both sides map (see
//! `crate::mapping`). The file is the block: [`BYTES`] bytes, the words in
//! little-endian order as on every Windows target.
//!
//! | Words | Written by | Contents |
//! | --- | --- | --- |
//! | 0..8 | whoever creates the file | [`MAGIC`], [`VERSION`], [`WORDS`] |
//! | 8..64 | the tools | sequence counter, [`Mode`], the settings ([`crate::wire`]) |
//! | 64..96 | the object | counters, the stream's format, [`State`], last error |
//! | 96..128 | the object | meters |
//!
//! The settings are many words that belong together. A sequence counter
//! hands them over without a lock: the writer makes it odd, writes, and
//! makes it even again; a reader that saw the same even number before and
//! after copying has a consistent set, and otherwise keeps what it had.
//! There is one writer at a time (a tool the user started); two at once
//! could mix their settings, which decoding would still turn into valid
//! ones.
//!
//! Every local user can write the file. Nothing read from it is trusted:
//! see [`crate::wire`] and `Mode::from_word`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::{fmt, io};

use deinklang_dsp::{Meters, Settings};

use crate::wire;

/// First word of every block: the letters `DKLG`.
pub const MAGIC: u32 = u32::from_le_bytes(*b"DKLG");

/// Version of the layout described in this module. A block with another
/// version is not used at all.
///
/// Version 2 added the leveller: three words at the end of the settings
/// and one meter after those of version 1 (see [`crate::wire`] for what
/// happens while the two versions meet).
pub const VERSION: u32 = 2;

/// Length of the block in words.
pub const WORDS: usize = 128;

/// Length of the block, and of its file, in bytes.
pub const BYTES: usize = WORDS * 4;

/// The memory of a block.
pub type Words = [AtomicU32; WORDS];

const AT_MAGIC: usize = 0;
const AT_VERSION: usize = 1;
const AT_WORDS: usize = 2;

const AT_SEQUENCE: usize = 8;
const AT_MODE: usize = 9;
const AT_SETTINGS: usize = 10;

const AT_PROCESS: usize = 64;
const AT_RATE: usize = 65;
const AT_CHANNELS: usize = 66;
const AT_MAX_FRAMES: usize = 67;
const AT_STATE: usize = 68;
const AT_ERROR: usize = 69;
const AT_COUNTERS: usize = 72;

const AT_INPUT_PEAK: usize = 96;
const AT_OUTPUT_PEAK: usize = 97;
const AT_GATE: usize = 98;
const AT_COMPRESSOR: usize = 99;
const AT_DEESSER: usize = 100;
const AT_LIMITER: usize = 101;
const AT_VOICE: usize = 102;
const AT_LEVELLER: usize = 103;

const _: () = assert!(AT_SETTINGS + wire::WORDS <= AT_PROCESS);
const _: () = assert!(AT_COUNTERS + Counter::ALL.len() <= AT_INPUT_PEAK);

/// How often a reader tries to get a consistent set of settings before it
/// gives up for this time. It runs on the realtime thread and must not
/// wait for a writer.
const READ_ATTEMPTS: usize = 3;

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

    fn word(self) -> u32 {
        match self {
            Self::Bypass => 0,
            Self::Probe => 1,
            Self::Chain => 2,
        }
    }

    /// A word nobody defined leaves the audio alone.
    fn from_word(word: u32) -> Self {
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
    pub settings: Settings,
}

/// What the object did with the most recent block of audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing was processed yet.
    Idle,
    /// The audio passed untouched because the mode says so.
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
    fn word(self) -> u32 {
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

    fn at(self) -> usize {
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

/// What the object reports about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// The process the object last started a stream in (the audio engine).
    pub process: u32,
    /// Format of the stream started last: frames per second, channels and
    /// the largest number of frames in one block.
    pub rate: u32,
    pub channels: u32,
    pub max_frames: u32,
    pub state: State,
    /// The most recent error as an `HRESULT`, 0 if there was none.
    pub error: u32,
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

/// A view of a shared block. Copies refer to the same memory.
///
/// The memory is borrowed for the rest of the program: a mapping stays
/// until the process ends, since the object can be called at any time.
#[derive(Clone, Copy)]
pub struct Block {
    words: &'static Words,
}

impl Block {
    /// Makes `words` a block that holds `control` and reports nothing yet.
    pub fn format(words: &'static Words, control: &Control) -> Self {
        for word in words {
            word.store(0, Ordering::Relaxed);
        }
        let block = Self { words };
        block.write_control(control);
        words[AT_WORDS].store(WORDS as u32, Ordering::Relaxed);
        words[AT_VERSION].store(VERSION, Ordering::Relaxed);
        // Last, so that nobody takes a half-written block for a whole one.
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
    pub fn attach(words: &'static Words) -> Result<Self, Mismatch> {
        Self::check(words).map(|()| Self { words })
    }

    /// A block in ordinary memory, for one process alone. The memory is
    /// never given back.
    pub fn in_memory(control: &Control) -> Self {
        Self::format(Self::zeroed(), control)
    }

    /// Memory for a block, never given back.
    pub fn zeroed() -> &'static Words {
        Box::leak(Box::new(std::array::from_fn(|_| AtomicU32::new(0))))
    }

    /// What the file of a block tells the object. For looking into a file
    /// that is to be removed soon, which Windows refuses while it is mapped.
    pub fn stored_control(bytes: &[u8]) -> Result<Control, Mismatch> {
        let (stored, _) = bytes.as_chunks::<4>();
        if stored.len() < WORDS {
            return Err(Mismatch::Short(bytes.len() as u64));
        }
        let words = Self::zeroed();
        for (word, bytes) in words.iter().zip(stored) {
            word.store(u32::from_le_bytes(*bytes), Ordering::Relaxed);
        }
        let block = Self::attach(words)?;
        // Caught while somebody was writing, it holds no set of settings
        // that belong together.
        let control = block.read_control().ok_or(Mismatch::NotABlock)?;
        Ok(control.1)
    }

    /// The mode in the file of a block, also of one whose settings cannot be
    /// used: versions 1 and 2 have it in the same place. A new version of
    /// the effect takes it over from there. None if the word stands for no
    /// mode.
    pub fn stored_mode(bytes: &[u8]) -> Option<Mode> {
        let (stored, _) = bytes.as_chunks::<4>();
        let word = |at: usize| stored.get(at).map(|bytes| u32::from_le_bytes(*bytes));
        if word(AT_MAGIC)? != MAGIC || !(1..=2).contains(&word(AT_VERSION)?) {
            return None;
        }
        let mode = word(AT_MODE)?;
        Mode::ALL.into_iter().find(|known| known.word() == mode)
    }

    /// Where the block is in this process's memory.
    #[cfg(windows)]
    pub(crate) fn address(&self) -> *const std::ffi::c_void {
        self.words.as_ptr().cast()
    }

    // The tools' side.

    /// Hands new settings to the object. One writer at a time.
    pub fn write_control(&self, control: &Control) {
        let sequence = &self.words[AT_SEQUENCE];
        // Odd from here on, also if a writer died half-way and left it odd.
        let writing = sequence.load(Ordering::SeqCst).wrapping_add(1) | 1;
        sequence.store(writing, Ordering::SeqCst);
        self.words[AT_MODE].store(control.mode.word(), Ordering::Relaxed);
        for (word, value) in self.words[AT_SETTINGS..]
            .iter()
            .zip(wire::encode(&control.settings))
        {
            word.store(value, Ordering::Relaxed);
        }
        sequence.store(writing.wrapping_add(1), Ordering::SeqCst);
    }

    pub fn status(&self) -> Status {
        let load = |at: usize| self.words[at].load(Ordering::Relaxed);
        Status {
            process: load(AT_PROCESS),
            rate: load(AT_RATE),
            channels: load(AT_CHANNELS),
            max_frames: load(AT_MAX_FRAMES),
            state: State::from_word(load(AT_STATE)),
            error: load(AT_ERROR),
            counters: Counter::ALL.map(|counter| load(counter.at())),
        }
    }

    /// Reads the meters and starts them afresh.
    pub fn take_levels(&self) -> Levels {
        let take = |at: usize| f32::from_bits(self.words[at].swap(0, Ordering::Relaxed));
        Levels {
            input_peak: take(AT_INPUT_PEAK),
            output_peak: take(AT_OUTPUT_PEAK),
            gate_db: take(AT_GATE),
            compressor_db: take(AT_COMPRESSOR),
            deesser_db: take(AT_DEESSER),
            limiter_db: take(AT_LIMITER),
            voice: f32::from_bits(self.words[AT_VOICE].load(Ordering::Relaxed)),
            leveller_db: take(AT_LEVELLER),
        }
    }

    /// Reads the meters and leaves them as they are, for somebody who only
    /// looks: starting them afresh would take the peaks away from whoever
    /// shows them.
    pub fn peek_levels(&self) -> Levels {
        let look = |at: usize| f32::from_bits(self.words[at].load(Ordering::Relaxed));
        Levels {
            input_peak: look(AT_INPUT_PEAK),
            output_peak: look(AT_OUTPUT_PEAK),
            gate_db: look(AT_GATE),
            compressor_db: look(AT_COMPRESSOR),
            deesser_db: look(AT_DEESSER),
            limiter_db: look(AT_LIMITER),
            voice: look(AT_VOICE),
            leveller_db: look(AT_LEVELLER),
        }
    }

    // The object's side. Everything below is safe on the realtime thread.

    /// Number that changes whenever the settings were written.
    pub fn sequence(&self) -> u32 {
        self.words[AT_SEQUENCE].load(Ordering::SeqCst)
    }

    /// The settings together with their [`Self::sequence`], or `None` while
    /// a writer is at work: ask again with the next block of audio.
    pub fn read_control(&self) -> Option<(u32, Control)> {
        for _ in 0..READ_ATTEMPTS {
            let before = self.sequence();
            if before & 1 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let mode = self.words[AT_MODE].load(Ordering::Relaxed);
            let mut settings = [0; wire::WORDS];
            for (value, word) in settings.iter_mut().zip(&self.words[AT_SETTINGS..]) {
                *value = word.load(Ordering::Relaxed);
            }
            if self.sequence() == before {
                let control = Control {
                    mode: Mode::from_word(mode),
                    settings: wire::decode(&settings),
                };
                return Some((before, control));
            }
        }
        None
    }

    pub fn count(&self, counter: Counter) {
        self.words[counter.at()].fetch_add(1, Ordering::Relaxed);
    }

    /// A stream started in `process` with this format. The meters begin
    /// anew with it: what an earlier recording left in them says nothing
    /// about this one.
    pub fn stream_started(&self, process: u32, rate: u32, channels: u32, max_frames: u32) {
        self.words[AT_PROCESS].store(process, Ordering::Relaxed);
        self.words[AT_RATE].store(rate, Ordering::Relaxed);
        self.words[AT_CHANNELS].store(channels, Ordering::Relaxed);
        self.words[AT_MAX_FRAMES].store(max_frames, Ordering::Relaxed);
        self.take_levels();
        self.count(Counter::Locked);
    }

    /// The heartbeat: one block of `frames` frames went through, and
    /// `state` is what happened to it.
    pub fn beat(&self, frames: u32, state: State) {
        self.words[AT_STATE].store(state.word(), Ordering::Relaxed);
        self.words[Counter::Frames.at()].fetch_add(frames, Ordering::Relaxed);
        self.count(Counter::Calls);
    }

    /// Remembers the most recent error (an `HRESULT`).
    pub fn set_error(&self, error: u32) {
        self.words[AT_ERROR].store(error, Ordering::Relaxed);
    }

    /// Raises the meters to what one block of audio showed.
    pub fn publish(&self, meters: &Meters) {
        // The bit patterns of non-negative floats sort like the floats
        // themselves, so an atomic integer maximum does the job; `max`
        // also turns a NaN into zero.
        let raise = |at: usize, value: f32| {
            self.words[at].fetch_max(value.max(0.0).to_bits(), Ordering::Relaxed);
        };
        raise(AT_INPUT_PEAK, meters.input_peak);
        raise(AT_OUTPUT_PEAK, meters.output_peak);
        raise(AT_GATE, meters.gate_db);
        raise(AT_COMPRESSOR, meters.compressor_db);
        raise(AT_DEESSER, meters.deesser_db);
        raise(AT_LIMITER, meters.limiter_db);
        raise(AT_LEVELLER, meters.leveller_db);
        self.words[AT_VOICE].store(meters.voice.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deinklang_dsp::{Calibration, Macros};

    fn control(mode: Mode) -> Control {
        Control {
            mode,
            settings: Macros::default().to_settings(&Calibration::default()),
        }
    }

    #[test]
    fn what_is_wrong_with_a_file_is_told_by_what_can_be_done_about_it() {
        let holds = |mismatch: Mismatch| io::Error::new(io::ErrorKind::InvalidData, mismatch);
        let after_a_power_failure = Block::check(Block::zeroed()).unwrap_err();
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
            "shared block is 100 bytes long instead of 512"
        );
    }

    #[test]
    fn the_settings_can_be_read_from_the_bytes_of_the_file() {
        let block = Block::in_memory(&control(Mode::Chain));
        let bytes = |block: &Block| -> Vec<u8> {
            let words = block.words.iter();
            words
                .flat_map(|word| word.load(Ordering::Relaxed).to_le_bytes())
                .collect()
        };
        let stored = bytes(&block);
        assert_eq!(Block::stored_control(&stored), Ok(control(Mode::Chain)));
        assert_eq!(
            Block::stored_control(&stored[1..]),
            Err(Mismatch::Short(511))
        );
        assert_eq!(Block::stored_control(&[0; BYTES]), Err(Mismatch::NotABlock));
        // A writer is half-way.
        block.words[AT_SEQUENCE].fetch_add(1, Ordering::Relaxed);
        assert_eq!(
            Block::stored_control(&bytes(&block)),
            Err(Mismatch::NotABlock)
        );
        block.words[AT_VERSION].store(1, Ordering::Relaxed);
        assert_eq!(
            Block::stored_control(&bytes(&block)),
            Err(Mismatch::Version(1))
        );
    }

    #[test]
    fn the_mode_is_known_for_some_blocks_whose_settings_are_not() {
        for mode in Mode::ALL {
            let block = Block::in_memory(&control(mode));
            let stored = |block: &Block| -> Option<Mode> {
                let bytes: Vec<u8> = block
                    .words
                    .iter()
                    .flat_map(|word| word.load(Ordering::Relaxed).to_le_bytes())
                    .collect();
                assert_eq!(Block::stored_mode(&bytes[..AT_MODE * 4]), None);
                Block::stored_mode(&bytes)
            };
            assert_eq!(stored(&block), Some(mode));
            block.words[AT_VERSION].store(1, Ordering::Relaxed);
            assert_eq!(stored(&block), Some(mode));
            block.words[AT_MODE].store(9, Ordering::Relaxed);
            assert_eq!(stored(&block), None, "no mode this program knows");
            block.words[AT_MODE].store(mode.word(), Ordering::Relaxed);
            for (at, other) in [(AT_VERSION, 3), (AT_VERSION, 0), (AT_MAGIC, 0)] {
                block.words[AT_VERSION].store(2, Ordering::Relaxed);
                block.words[at].store(other, Ordering::Relaxed);
                assert_eq!(stored(&block), None);
            }
        }
    }

    #[test]
    fn a_new_block_holds_its_settings_and_reports_nothing() {
        let block = Block::in_memory(&control(Mode::Probe));
        let (sequence, read) = block.read_control().unwrap();
        assert_eq!(read, control(Mode::Probe));
        assert_eq!(sequence, block.sequence());
        assert_eq!(sequence & 1, 0);

        let status = block.status();
        assert_eq!(status.state, State::Idle);
        assert_eq!((status.process, status.rate, status.error), (0, 0, 0));
        for counter in Counter::ALL {
            assert_eq!(status.counter(counter), 0, "{counter:?}");
        }
        assert_eq!(block.take_levels().input_peak, 0.0);
    }

    #[test]
    fn the_layout_is_the_documented_one() {
        // Read the raw words: this is the file format.
        let words = Block::zeroed();
        let block = Block::format(words, &control(Mode::Chain));
        let word = |at: usize| words[at].load(Ordering::Relaxed);
        assert_eq!(word(0).to_le_bytes(), *b"DKLG");
        assert_eq!(word(1), 2);
        assert_eq!(word(2), 128);
        assert_eq!(BYTES, 512);
        assert_eq!(word(9), 2, "the mode");
        assert_eq!(
            word(10),
            control(Mode::Chain).settings.input_gain_db.to_bits()
        );

        block.stream_started(4711, 48_000, 2, 480);
        block.beat(480, State::Chain);
        block.set_error(0x887D_0003);
        assert_eq!(
            [word(64), word(65), word(66), word(67), word(68), word(69)],
            [4711, 48_000, 2, 480, 3, 0x887D_0003]
        );
        for (index, counter) in Counter::ALL.into_iter().enumerate() {
            block.count(counter);
            assert!(word(72 + index) >= 1, "{counter:?}");
        }
        assert_eq!(word(72 + 5), 2, "calls: one beat and one count");
        assert_eq!(word(72 + 6), 481, "frames");

        block.publish(&Meters {
            input_peak: 0.5,
            voice: 0.25,
            leveller_db: 9.5,
            ..Meters::default()
        });
        assert_eq!(word(96), 0.5_f32.to_bits());
        assert_eq!(word(102), 0.25_f32.to_bits());
        assert_eq!(word(103), 9.5_f32.to_bits());
        // The settings end where the object's words begin, with room to
        // spare.
        assert_eq!(10 + wire::WORDS, 54);
        assert_eq!(word(51), 0, "the leveller is off as it comes");
        assert_eq!(
            word(52),
            control(Mode::Chain).settings.leveller.max_gain_db.to_bits()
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
    }

    #[test]
    fn a_reader_does_not_take_half_written_settings() {
        let words = Block::zeroed();
        let block = Block::format(words, &control(Mode::Probe));
        // A writer that is at work, or died there.
        words[AT_SEQUENCE].fetch_add(1, Ordering::SeqCst);
        assert_eq!(block.read_control(), None);

        // The next writer takes over and leaves the counter even.
        block.write_control(&control(Mode::Chain));
        let (sequence, read) = block.read_control().unwrap();
        assert_eq!(sequence & 1, 0);
        assert_eq!(read.mode, Mode::Chain);
    }

    #[test]
    fn readers_only_ever_see_settings_that_were_written() {
        let block = Block::in_memory(&control(Mode::Probe));
        // Two sets that differ in every number the writer touches.
        let quiet = Control {
            mode: Mode::Chain,
            settings: Settings {
                input_gain_db: -20.0,
                output_gain_db: -20.0,
                ..Settings::default()
            },
        };
        let loud = Control {
            mode: Mode::Probe,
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
        let words = Block::zeroed();
        assert_eq!(Block::attach(words).err(), Some(Mismatch::NotABlock));

        Block::format(words, &control(Mode::Probe));
        assert!(Block::attach(words).is_ok());

        // A block of the version before the leveller, or of one to come.
        for other in [1, 3] {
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
    fn an_attached_view_sees_what_the_other_side_wrote() {
        let words = Block::zeroed();
        let tool = Block::format(words, &control(Mode::Probe));
        let object = Block::attach(words).unwrap();

        let before = tool.status();
        object.stream_started(42, 44_100, 2, 441);
        object.beat(441, State::Probe);
        object.beat(441, State::Probe);
        let after = tool.status();

        assert_eq!(after.calls_since(&before), 2);
        assert_eq!(after.counter(Counter::Frames), 882);
        assert_eq!(after.counter(Counter::Locked), 1);
        assert_eq!(after.state, State::Probe);
        assert_eq!(
            (after.process, after.rate, after.channels, after.max_frames),
            (42, 44_100, 2, 441)
        );
    }

    #[test]
    fn the_heartbeat_survives_the_counter_wrapping_around() {
        let words = Block::zeroed();
        let block = Block::format(words, &control(Mode::Probe));
        words[Counter::Calls.at()].store(u32::MAX, Ordering::Relaxed);
        let before = block.status();
        block.beat(480, State::Probe);
        block.beat(480, State::Probe);
        assert_eq!(block.status().calls_since(&before), 2);
    }

    #[test]
    fn meters_hold_the_extremes_until_they_are_read() {
        let block = Block::in_memory(&control(Mode::Chain));
        for (peak, reduction, voice) in [(0.1, 2.0, 0.9), (0.5, 6.0, 0.2), (0.2, 1.0, 0.7)] {
            block.publish(&Meters {
                input_peak: peak,
                output_peak: peak / 2.0,
                compressor_db: reduction,
                limiter_db: reduction / 2.0,
                leveller_db: 2.0 * reduction,
                voice,
                ..Meters::default()
            });
        }
        // Looking changes nothing.
        let seen = block.peek_levels();
        let levels = block.take_levels();
        assert_eq!(seen, levels);
        assert_eq!(levels.input_peak, 0.5);
        assert_eq!(levels.output_peak, 0.25);
        assert_eq!(levels.compressor_db, 6.0);
        assert_eq!(levels.limiter_db, 3.0);
        assert_eq!(levels.gate_db, 0.0);
        assert_eq!(levels.leveller_db, 12.0);
        assert_eq!(levels.voice, 0.7);

        let idle = block.take_levels();
        assert_eq!(idle.input_peak, 0.0);
        assert_eq!(idle.compressor_db, 0.0);
        assert_eq!(idle.leveller_db, 0.0);

        // A new recording starts with its own.
        block.publish(&Meters {
            input_peak: 1.0,
            ..Meters::default()
        });
        block.stream_started(42, 48_000, 2, 480);
        assert_eq!(block.peek_levels().input_peak, 0.0);

        // A broken value does not stick.
        block.publish(&Meters {
            input_peak: f32::NAN,
            deesser_db: -0.0,
            voice: 7.0,
            ..Meters::default()
        });
        let levels = block.take_levels();
        assert_eq!(levels.input_peak, 0.0);
        assert_eq!(levels.deesser_db, 0.0);
        assert_eq!(levels.voice, 1.0);
    }

    #[test]
    fn words_nobody_defined_mean_the_harmless_thing() {
        let words = Block::zeroed();
        let block = Block::format(words, &control(Mode::Chain));
        words[AT_MODE].store(77, Ordering::Relaxed);
        assert_eq!(block.read_control().unwrap().1.mode, Mode::Bypass);
        words[AT_STATE].store(77, Ordering::Relaxed);
        assert_eq!(block.status().state, State::Idle);

        for state in [
            State::Idle,
            State::Bypassed,
            State::Probe,
            State::Chain,
            State::WrongRate,
            State::Faulted,
        ] {
            block.beat(0, state);
            assert_eq!(block.status().state, state);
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
}
