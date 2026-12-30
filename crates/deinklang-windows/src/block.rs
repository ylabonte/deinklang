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
//! | 10 | the service | the number given to the last settings that were begun |
//! | 128..134 | the reporter | process, rate, channels, largest block, [`State`]; and by any instance the last error |
//! | 136..145 | every instance | the counters ([`Counter`]) |
//! | 148 | every instance | the number given to the last one |
//! | 149, 150 | the reporter | its number (0 for none), its beat |
//! | 152..162 | the reporter | the meters ([`Levels`]) |
//! | 168 | the reporter | number of frames measured, wrapping |
//! | 172..176 | every instance | the stream that began last: process, rate, channels, largest block |
//! | 256..384 | each instance its own | 16 entries of 8 words: number, process, [`State`], beat, rate, 3 free |
//! | 512..768 | the reporter | the last 128 frames measured: power, peak |
//! | 768..960 | the service | four sets of settings of 48 words: [`Mode`], original, seal, 1 free, the 44 words of [`crate::wire`] |
//!
//! Every other word is 0 and is left alone.
//!
//! **Settings.** They are many words that belong together, handed over
//! without a lock: the set in force is the one the sequence number names by
//! its two lowest bits. There can be several writers, a setup next to the
//! service or two setups, and none waits for another:
//!
//! * Each takes a number of its own (word 10). It says which set to fill, and
//!   one that would fill the set in force is passed over. So writers at the
//!   same time fill different sets, and no two settings have one number.
//! * The words are followed by the number, which becomes the sequence number.
//!   Of several writers the one that ends last is in force.
//! * The seal is a checksum of the set and its number. A reader copies the set
//!   and takes it only if the seal fits: then it is what one writer wrote, and
//!   all of it.
//! * A writer that dies leaves a number nobody uses. There is nothing to take
//!   away from it, and no question whether it is still alive. That is why
//!   there is no lock: every local user could hold one for ever, and one that
//!   is taken from a writer that was only held up protects nothing.
//! * A writer that is held up while several others begin may come back to a
//!   set that is somebody else's by now. It looks after every word, so it spoils
//!   one word at most, which the seal gives away, and begins anew with another
//!   number.
//! * That has a price: writers can keep one another from ending. Two or three
//!   that write once do not, but from four on each can be overtaken by the
//!   others again and again. So a writer gives up after a while, and says so
//!   ([`Block::write_control`]).
//! * The set in force can stay spoilt. A writer that was held up may have
//!   spoilt a word of it and then die or give up before it has written its own
//!   anew. Or it puts its set in force so late that another writer has already
//!   chosen the same one, which writes over it and then dies or gives up.
//!   Or somebody makes the block anew at the same time ([`Block::format`]):
//!   that wipes a set that comes in force meanwhile, puts one of its own there
//!   when it sees that, and may die or give up before.
//!   Running streams keep the settings they have meanwhile, new ones pass the
//!   audio on as it came, and the next writer that gets through mends it.
//!
//! **Instances.** Windows may make one object for each stream, and all of
//! them work with one block: see [`crate::instance`].
//!
//! Every local user can write the file. Nothing read from it is trusted:
//! see [`crate::wire`], `Mode::from_word` and `measured`. The seal is no
//! protection against anybody: it only tells what is whole.

use std::sync::atomic::{AtomicU32, Ordering, fence};
use std::{fmt, io};

use deinklang_dsp::Settings;
use deinklang_dsp::calibration::Frame;

use crate::instance::Stream;
use crate::wire;

/// First word of every block: the letters `DKLG`.
pub const MAGIC: u32 = u32::from_le_bytes(*b"DKLG");

/// Version of the layout described in this module. A block with another
/// version is not used at all ([`crate::older`] reads the settings out of
/// earlier ones).
///
/// Version 2 added the leveller. Version 3 has several sets of settings, room
/// for several instances, and the measured frames.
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
const AT_LAST_SETTINGS: usize = 10;

/// The sets of settings, and where things are within one.
const AT_SETS: usize = 768;
const SETS: u32 = 4;
const SET: usize = 48;
const SET_MODE: usize = 0;
const SET_ORIGINAL: usize = 1;
const SET_SEAL: usize = 2;
const SET_SETTINGS: usize = 4;

/// The words of one set.
type Set = [u32; SET];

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

/// Process, rate, channels and largest block of the stream that began last.
pub(crate) const AT_LAST_STREAM: usize = 172;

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
const _: () = assert!(AT_COUNTERS + Counter::ALL.len() <= AT_LAST_NUMBER);
const _: () = assert!(AT_OUTPUT_POWER < AT_FRAMES);
const _: () = assert!(AT_LAST_STREAM + 4 <= AT_ENTRIES);
const _: () = assert!(AT_ENTRIES + ENTRIES * ENTRY <= AT_RING);
const _: () = assert!(AT_RING + 2 * RING as usize <= AT_SETS);
const _: () = assert!(AT_SETS + SETS as usize * SET <= WORDS);
// The number of frames and that of the settings wrap around, and the ring and
// the sets have to go on evenly then.
const _: () = assert!(RING.is_power_of_two() && SETS.is_power_of_two());

/// How often a reader tries to get a consistent set of settings before it
/// gives up for this time. It runs on the realtime thread and must not
/// wait for a writer.
const READ_ATTEMPTS: usize = 3;

/// How many steps a writer takes before it gives up: enough to write a set a
/// hundred times. One or two others that write once cannot keep it busy for
/// that long. Three or more can if all of them advance at nearly the same pace,
/// and so can somebody who writes without a pause.
const WRITE_STEPS: usize = 100 * (SET + 4);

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

/// For how many seconds the service's beat ([`Block::beat_as_service`]) may
/// stand still before nobody is there any more who would switch the original
/// off again. The service beats at least once a second; this leaves room for a
/// computer that is busy.
pub const SERVICE_PATIENCE_S: u32 = 5;

impl Mode {
    pub const ALL: [Self; 3] = [Self::Bypass, Self::Probe, Self::Chain];

    pub(crate) fn word(self) -> u32 {
        match self {
            Self::Bypass => 0,
            Self::Probe => 1,
            Self::Chain => 2,
        }
    }

    /// The mode a word stands for, if it stands for one.
    pub(crate) fn known(word: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.word() == word)
    }

    /// A word nobody defined leaves the audio alone.
    pub(crate) fn from_word(word: u32) -> Self {
        Self::known(word).unwrap_or(Self::Bypass)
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
    /// with the chain running on unheard: the first channel, on all of them.
    /// It matters only in [`Mode::Chain`], and counts only while the
    /// service's beat moves ([`Block::beat_as_service`]). Only the service's
    /// audio side for Windows sets it, which the window uses.
    pub original: bool,
    pub settings: Settings,
}

impl Control {
    /// This as [`Block::read_control`] returns it once it is in force: with
    /// every number brought into its range.
    pub fn as_read(&self) -> Self {
        Self {
            settings: wire::decode(&wire::encode(&self.settings)),
            ..*self
        }
    }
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
/// together, the format and the state from the one that reports.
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
    /// The stream that began last, whether any audio went through it or not.
    pub last_stream: Stream,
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
    ///
    /// Somebody who has the memory mapped may write settings meanwhile. One of
    /// the two is in force in the end, unless this one does not get through.
    pub fn format(words: &'m Words, control: &Control) -> Self {
        Self::format_beside(words, control, |_| {})
    }

    /// The same. `before` is called before each word is looked at to be wiped:
    /// the tests let others write there.
    fn format_beside(words: &'m Words, control: &Control, mut before: impl FnMut(usize)) -> Self {
        // First, so that nobody takes a half-written block for a whole one.
        words[AT_MAGIC].store(0, Ordering::SeqCst);
        let block = Self { words };
        // The sequence number goes on from whatever is there: somebody who
        // has the memory mapped still notices that the settings are new. So
        // do the last numbers given out, which must not come up twice. If the
        // numbers themselves were wiped they begin anew, and may come to the
        // one a stream has: that is why the object forgets its number when it
        // finds nothing whole. Whether this got through does not matter yet:
        // what is in force is looked at below.
        let _ = block.write_control(control);
        let in_force = set_of(block.sequence());
        for (at, word) in words.iter().enumerate() {
            before(at);
            if ![AT_SEQUENCE, AT_LAST_SETTINGS, AT_LAST_NUMBER].contains(&at)
                && !(in_force..in_force + SET).contains(&at)
            {
                word.store(0, Ordering::Relaxed);
            }
        }
        // Somebody else may have put another set in force since, and been told
        // so, which is wiped by now.
        if !block.in_force_is_whole() {
            // If others do not let this through either, the block has no
            // settings yet, or theirs.
            let _ = block.write_control(control);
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

    /// Whether this is still a block. Any program can write over its head, and
    /// then nobody can open it any more, although it goes on working for those
    /// who have it.
    pub fn is_sound(&self) -> bool {
        Self::check(self.words).is_ok()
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

    /// Hands new settings to the object. Returns whether they got through:
    /// they were put in force, and what was in force right after that was
    /// whole. If somebody else wrote at the same time, that may be theirs
    /// already, and so it may if somebody makes the block anew.
    ///
    /// If not, others kept writing until this one gave up. Nothing is known
    /// then about what is in force, not even that it is whole.
    #[must_use = "whoever set something has to hear that it is not in force"]
    pub fn write_control(&self, control: &Control) -> bool {
        self.write_words(
            control.mode.word(),
            u32::from(control.original),
            &wire::encode(&control.settings),
        )
    }

    /// The same for words that need not make sense, as any program may write
    /// them: the object has to cope with those.
    #[must_use = "whoever set something has to hear that it is not in force"]
    pub fn write_words(&self, mode: u32, original: u32, settings: &[u32; wire::WORDS]) -> bool {
        Writer::new(*self, mode, original, settings).run(|| {})
    }

    /// The last number given to settings, and the one to take next.
    fn next_number(&self) -> (u32, u32) {
        let last = self.load(AT_LAST_SETTINGS);
        let mut number = last.wrapping_add(1);
        // That is not the one in force either, whatever is in the block.
        if set_of(number) == set_of(self.sequence()) {
            number = number.wrapping_add(1);
        }
        (last, number)
    }

    /// Takes the number that comes after `last`. Of several that have seen the
    /// same one, one gets it.
    fn take_number(&self, last: u32, number: u32) -> bool {
        let taken = self.words[AT_LAST_SETTINGS]
            .compare_exchange(last, number, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok();
        // The other half of the fence in `overtaken`: nobody sees a word of
        // this writer before the number. On x86 the exchange alone sees to that,
        // so no test there misses this one.
        fence(Ordering::SeqCst);
        taken
    }

    /// Whether so many numbers were given since this one that its set may be
    /// somebody else's by now. To be asked after every word: if one was put
    /// over the word of a later writer, this says so. Without the fence the
    /// processor could look at the number before others can see the word, and
    /// a second one would go out.
    fn overtaken(&self, number: u32) -> bool {
        fence(Ordering::SeqCst);
        let last = self.words[AT_LAST_SETTINGS].load(Ordering::Acquire);
        last.wrapping_sub(number) >= SETS
    }

    /// Whether the settings in force are whole. To be asked by whoever has just
    /// put a number in force or changed a word of a set: of two that do this at
    /// the same time, one at least sees what the other did. Without the fence
    /// each could look before the other's word is there, and both would leave a
    /// set in force that is not whole.
    fn in_force_is_whole(&self) -> bool {
        fence(Ordering::SeqCst);
        self.read_control().is_some()
    }

    /// Says that the service is there. To be called about once a second (behind
    /// a locked screen the window takes a quarter of a second longer): if it
    /// stops for [`SERVICE_PATIENCE_S`], streams go back from the original
    /// ([`Control::original`]) to the chain.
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
            last_stream: Stream {
                process: self.load(AT_LAST_STREAM),
                rate: self.load(AT_LAST_STREAM + 1),
                channels: self.load(AT_LAST_STREAM + 2),
                max_frames: self.load(AT_LAST_STREAM + 3),
            },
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
    /// there are none that belong together: they were written faster than they
    /// could be read, or are damaged. Ask again with the next block of audio.
    pub fn read_control(&self) -> Option<(u32, Control)> {
        let (number, set) = self.read_set(|_| {})?;
        let [mode, original, _, _, settings @ ..] = &set;
        let control = Control {
            mode: Mode::from_word(*mode),
            original: *original != 0,
            settings: wire::decode(settings),
        };
        Some((number, control))
    }

    /// The mode in those settings, if its word stands for one.
    pub(crate) fn read_mode(&self) -> Option<Mode> {
        let (_, set) = self.read_set(|_| {})?;
        Mode::known(set[SET_MODE])
    }

    /// The set in force and its number. `before` is called before each word
    /// of it is copied: the tests let others write there.
    fn read_set(&self, mut before: impl FnMut(usize)) -> Option<(u32, Set)> {
        for _ in 0..READ_ATTEMPTS {
            let number = self.sequence();
            let words = &self.words[set_of(number)..][..SET];
            let set: Set = std::array::from_fn(|at| {
                before(at);
                words[at].load(Ordering::Relaxed)
            });
            if set[SET_SEAL] == seal(number, &set) {
                return Some((number, set));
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

/// Where the set of settings with this number begins.
fn set_of(number: u32) -> usize {
    AT_SETS + (number % SETS) as usize * SET
}

/// What tells that the words of a set belong together and to this number: a
/// checksum. It takes in one word after the other, each in two steps that can
/// be undone, so if a single word is another one, or the number, it always
/// comes out different. If more are, all but once in four billion times or so:
/// for that the second step brings the upper bits down, because the numbers
/// people set differ in nothing but those.
fn seal(number: u32, set: &Set) -> u32 {
    let sealed = set.iter().enumerate().filter(|(at, _)| *at != SET_SEAL);
    [number]
        .iter()
        .chain(sealed.map(|(_, word)| word))
        .fold(0x811C_9DC5, |sum, word| {
            let sum = (sum ^ word).wrapping_mul(0x9E37_79B1);
            sum ^ (sum >> 15)
        })
}

/// Settings on their way into the block, step by step: whatever others do
/// happens between two of them.
struct Writer<'m> {
    block: Block<'m>,
    set: Set,
    /// What it is about to take: [`Block::next_number`].
    next: Option<(u32, u32)>,
    /// None before it has one.
    number: Option<u32>,
    /// How many steps were done with this number.
    done: usize,
}

impl<'m> Writer<'m> {
    fn new(block: Block<'m>, mode: u32, original: u32, settings: &[u32; wire::WORDS]) -> Self {
        let mut set = [0; SET];
        set[SET_MODE] = mode;
        set[SET_ORIGINAL] = original;
        set[SET_SETTINGS..].copy_from_slice(settings);
        Self {
            block,
            set,
            next: None,
            number: None,
            done: 0,
        }
    }

    /// Takes steps until it is done, or gives up. Returns whether it is done.
    /// `before` is called before each step: the tests let others write there.
    fn run(&mut self, mut before: impl FnMut()) -> bool {
        (0..WRITE_STEPS).any(|_| {
            before();
            self.step()
        })
    }

    /// Changes at most one word of the block. Returns whether that was all.
    fn step(&mut self) -> bool {
        let Some(number) = self.number else {
            let Some((last, number)) = self.next.take() else {
                self.next = Some(self.block.next_number());
                return false;
            };
            if self.block.take_number(last, number) {
                self.number = Some(number);
                self.set[SET_SEAL] = seal(number, &self.set);
                self.done = 0;
            }
            return false;
        };
        if self.done > SET {
            // Whoever was held up right before that may have put a set in
            // force that is being written over.
            let whole = self.block.in_force_is_whole();
            if !whole {
                self.number = None;
            }
            return whole;
        }
        if let Some(word) = self.set.get(self.done) {
            self.block.words[set_of(number) + self.done].store(*word, Ordering::Relaxed);
            if self.block.overtaken(number) {
                self.number = None;
            }
        } else {
            // Whoever sees the number also sees the words.
            self.block.words[AT_SEQUENCE].store(number, Ordering::Release);
        }
        self.done += 1;
        false
    }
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
    use std::time::{Duration, Instant};

    fn control(mode: Mode) -> Control {
        Control {
            mode,
            original: false,
            settings: Macros::default().to_settings(&Calibration::default()),
        }
    }

    #[test]
    fn a_block_whose_head_somebody_wrote_over_is_none_any_more() {
        let control = Control {
            mode: Mode::Chain,
            original: false,
            settings: Settings::default(),
        };
        let words = Box::leak(zeroed());
        let block = Block::format(words, &control);
        assert!(block.is_sound());
        words[0].store(0, Ordering::Relaxed);
        assert!(!block.is_sound());
        assert!(Block::attach(words).is_err());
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
        assert!(block.write_control(&changed));

        let (second, read) = block.read_control().unwrap();
        assert_ne!(first, second);
        assert_eq!(read, changed);
        // Nothing written, nothing new.
        assert_eq!(block.sequence(), second);

        // As often as anybody likes, also past the end of the numbers.
        for at in [AT_SEQUENCE, AT_LAST_SETTINGS] {
            block.word(at).store(u32::MAX - 1, Ordering::Relaxed);
        }
        for gain in [1.0, 2.0, 3.0, 4.0] {
            let before = block.sequence();
            changed.settings.output_gain_db = gain;
            changed.original = !changed.original;
            assert!(block.write_control(&changed));
            assert_eq!(
                block.read_control(),
                Some((before.wrapping_add(1), changed))
            );
        }
        assert_eq!(block.sequence(), 2);
    }

    /// Settings that differ from those with another number in every word the
    /// checks below look at, from the first to the last.
    fn numbered(number: u32) -> Control {
        let mut settings = Settings {
            input_gain_db: number as f32 / 8.0,
            output_gain_db: number as f32 / -8.0,
            ..Settings::default()
        };
        settings.leveller.bass_db = (number % 32) as f32 / 8.0;
        Control {
            mode: Mode::ALL[number as usize % 3],
            original: number % 2 == 1,
            settings,
        }
    }

    fn writer(block: Block<'_>, number: u32) -> Writer<'_> {
        let Control {
            mode,
            original,
            settings,
        } = numbered(number);
        let settings = wire::encode(&settings);
        Writer::new(block, mode.word(), u32::from(original), &settings)
    }

    /// How many steps a writer takes until it has a number, and altogether, if
    /// nobody disturbs it: the words follow, the number once more, and a look
    /// at the result.
    const NUMBERED: usize = 2;
    const STEPS: usize = NUMBERED + SET + 2;

    /// Numbers below the one asked for, the same ones in every run.
    fn random() -> impl FnMut(u32) -> u32 {
        let mut seed = 0x00C0_FFEE_u32;
        move |below| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % below
        }
    }

    /// Takes steps until the writer is done.
    fn finish(writer: &mut Writer) {
        let done = (0..3 * STEPS).any(|_| writer.step());
        assert!(done, "the writer does not get through");
    }

    /// The effect, as far as settings go: it looks at the number with every
    /// block of audio, and reads the settings if that is another one.
    #[derive(Default)]
    struct Effect {
        has: Option<(u32, Control)>,
        /// Everything it ever had.
        had: Vec<(u32, Control)>,
    }

    impl Effect {
        fn look(&mut self, block: Block) {
            if self.has.map(|(number, _)| number) != Some(block.sequence())
                && let Some(read) = block.read_control()
            {
                self.has = Some(read);
                self.had.push(read);
            }
        }

        /// What has to hold at all times: it has settings somebody wrote, as
        /// they were written, and never two under one number.
        fn check(&self, written: std::ops::Range<u32>, when: &str) {
            for (at, (number, control)) in self.had.iter().enumerate() {
                let whole = written.clone().any(|one| numbered(one) == *control);
                assert!(whole, "{when}: {control:?}");
                for (other, others) in &self.had[..at] {
                    assert!(number != other || control == others, "{when}: {number}");
                }
            }
        }
    }

    #[test]
    fn of_two_writers_at_once_one_is_in_force_and_the_effect_has_it() {
        // One comes to any word, another one to any word, then the one ends
        // and then the other. With `second` at the end this is how two that
        // shared a set and a number left the effect with a mixture.
        let words = zeroed();
        for first in 0..=STEPS {
            for second in 0..=STEPS {
                let when = format!("{first} and {second} steps");
                let block = Block::format(&words, &numbered(0));
                let mut effect = Effect::default();
                let mut writers = [writer(block, 1), writer(block, 2)];
                for (writer, steps) in writers.iter_mut().zip([first, second]) {
                    // One that is done takes no more steps.
                    let _ = (0..steps).any(|_| writer.step());
                    effect.look(block);
                    assert!(block.read_control().is_some(), "{when}");
                }
                for writer in &mut writers {
                    finish(writer);
                    effect.look(block);
                    // The effect goes by what everybody else finds there.
                    assert_eq!(effect.has, block.read_control(), "{when}");
                }
                effect.check(0..3, &when);
                let (_, control) = effect.has.unwrap();
                assert_ne!(control, numbered(0), "{when}");
            }
        }
    }

    #[test]
    fn writers_that_die_keep_nobody_from_writing() {
        let words = zeroed();
        // Many more than there are sets, at any word, and one of them right
        // before its number would have been the one in force.
        for died_after in 0..STEPS - 1 {
            let when = format!("after {died_after} steps");
            let block = Block::format(&words, &numbered(0));
            let mut effect = Effect::default();
            effect.look(block);
            let before = effect.has;
            for number in 1..20 {
                let mut dead = writer(block, number);
                for _ in 0..died_after {
                    assert!(!dead.step(), "{when}");
                }
                assert_eq!(block.read_control(), before, "{when}: {number}");
            }
            let mut next = writer(block, 20);
            let steps = (1..3 * STEPS).find(|_| next.step());
            assert_eq!(steps, Some(STEPS), "{when}: it waits for nobody");
            effect.look(block);
            assert_eq!(effect.has.unwrap().1, numbered(20), "{when}");
        }
    }

    #[test]
    fn a_writer_that_was_held_up_does_not_mix_its_settings_into_others() {
        let words = zeroed();
        for held_after in 0..STEPS {
            for others in 1..=2 * SETS {
                let when = format!("after {held_after} steps, by {others} others");
                let block = Block::format(&words, &numbered(0));
                let mut effect = Effect::default();
                let mut held = writer(block, 1);
                for _ in 0..held_after {
                    held.step();
                }
                for number in 2..2 + others {
                    assert!(block.write_control(&numbered(number)));
                    effect.look(block);
                }
                let mut done = false;
                for steps in 0.. {
                    assert!(steps < 3 * STEPS, "{when}: it gets through");
                    if done {
                        break;
                    }
                    done = held.step();
                    effect.look(block);
                    // Somebody who asks at this very moment. The set may be
                    // spoilt, and is then not taken for one that is whole.
                    let mut other = Effect::default();
                    other.look(block);
                    other.check(0..2 + others, &when);
                }
                assert_eq!(effect.has, block.read_control(), "{when}");
                effect.check(0..2 + others, &when);
            }
        }
    }

    #[test]
    fn a_writer_that_was_held_up_spoils_one_word_of_somebody_else_at_most() {
        let words = zeroed();
        let now = || -> Vec<u32> {
            let words = words.iter();
            words.map(|word| word.load(Ordering::Relaxed)).collect()
        };
        for held_after in NUMBERED..NUMBERED + SET {
            let block = Block::format(&words, &numbered(0));
            let mut held = writer(block, 1);
            for _ in 0..held_after {
                assert!(!held.step());
            }
            let set = held.number.map(set_of);
            // Until its set is in force with the settings of somebody else.
            for number in 2..2 + 2 * SETS {
                assert!(block.write_control(&numbered(number)));
                if Some(set_of(block.sequence())) == set {
                    break;
                }
            }
            let before = now();
            assert!(!held.step());
            assert_eq!(held.number, None, "after {held_after} steps");
            let after = now();
            let spoilt = before.iter().zip(&after).filter(|(a, b)| a != b);
            assert!(spoilt.count() <= 1, "after {held_after} steps");
            finish(&mut held);
            assert_eq!(block.read_control().unwrap().1, numbered(1));
        }
    }

    #[test]
    fn a_set_that_is_written_over_while_it_is_put_in_force_is_noticed() {
        let block = Block::in_memory(&numbered(0));
        let mut effect = Effect::default();
        // Everything but its number is written when it is held up.
        let mut held = writer(block, 1);
        for _ in 0..NUMBERED + SET {
            assert!(!held.step());
        }
        let number = held.number.unwrap();
        // Others die, until one is given the same set.
        let mut others = (0..2 * SETS).map(|_| {
            let mut other = writer(block, 2);
            for _ in 0..NUMBERED {
                other.step();
            }
            other
        });
        let mut other = others
            .find(|it| it.number.map(set_of) == Some(set_of(number)))
            .unwrap();
        for _ in 0..10 {
            assert!(!other.step());
        }
        // And dies as well. The one held up puts what is left of its set in
        // force, sees it, and does it again.
        assert!(!held.step());
        assert_eq!(block.sequence(), number);
        assert_eq!(block.read_control(), None);
        finish(&mut held);
        effect.look(block);
        assert_eq!(effect.has.unwrap().1, numbered(1));
        assert_ne!(block.sequence(), number);
    }

    #[test]
    fn settings_written_while_the_block_is_made_anew_leave_it_with_whole_ones() {
        let words = zeroed();
        let sets = AT_SETS..AT_SETS + SETS as usize * SET;
        for at in sets.start - 1..=sets.end {
            for others in 1..=SETS {
                let when = format!("{others} times before word {at}");
                let block = Block::format_beside(&words, &numbered(0), |word| {
                    if word == at {
                        let block = Block { words: &words };
                        for number in 1..=others {
                            assert!(block.write_control(&numbered(number)), "{when}");
                        }
                    }
                });
                let (_, control) = block.read_control().expect(&when);
                let one_of_them = control == numbered(0) || control == numbered(others);
                assert!(one_of_them, "{when}: {control:?}");
            }
        }
    }

    /// Lets two do something at the same moment, over and over. Returns in how
    /// many rounds `wrong` says so of what the two returned.
    ///
    /// This is how a missing fence shows: one looks before the other can see
    /// its word. That takes two processors that work at once, and a word that
    /// is on its way for a while. So right before its turn each writes a few
    /// words that the opposite side had last: its own word has to wait until
    /// those were fetched. Who starts first, and by how much, changes from round
    /// to round.
    ///
    /// One round that goes wrong proves a mistake, on any machine. That none
    /// does proves nothing: it is a matter of chance whether the two meet
    /// closely enough. Without the fence each of 40 runs on a desktop
    /// (x86-64, 16 cores) had such rounds, mostly thousands. Held to two busy
    /// processors a few runs had none. With a single processor the two never
    /// work at once: nothing is found, and the time runs out.
    fn at_once(
        prepare: impl Fn(),
        one: impl Fn() -> bool,
        other: impl Fn() -> bool + Sync,
        wrong: impl Fn(bool, bool) -> bool,
    ) -> usize {
        /// So many rounds in which each began before the other had ended.
        const ENOUGH: u32 = 1_000_000;
        const TIME: Duration = Duration::from_secs(3);
        const APART: u32 = 64;
        const END: u32 = u32::MAX;
        let wait = |word: &AtomicU32, past: u32| {
            let mut looked = 0_u32;
            loop {
                let value = word.load(Ordering::Acquire);
                if value != past {
                    return value;
                }
                looked += 1;
                if looked.is_multiple_of(1_000) {
                    std::thread::yield_now();
                }
                std::hint::spin_loop();
            }
        };
        let pause = |steps: u32| {
            for step in 0..steps {
                std::hint::black_box(step);
            }
        };
        /// Alone in what processors hand one another at a time.
        #[repr(align(128))]
        struct Apart(AtomicU32);
        let lend = |words: &[Apart; 8]| {
            for word in words {
                word.0.store(1, Ordering::Relaxed);
            }
        };
        let [ones, others] = [const { [const { Apart(AtomicU32::new(0)) }; 8] }; 2];
        let [begun, there, done, said] = [const { AtomicU32::new(0) }; 4];
        // The last round each has started with, and whether `other` ended
        // after `one` had started.
        let [one_in, other_in] = [const { Apart(AtomicU32::new(0)) }; 2];
        let met = AtomicU32::new(0);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut round = 0;
                loop {
                    round = wait(&begun, round);
                    if round == END {
                        break;
                    }
                    lend(&ones);
                    there.store(round, Ordering::Release);
                    pause((round % (2 * APART)).saturating_sub(APART));
                    lend(&others);
                    other_in.0.store(round, Ordering::Relaxed);
                    said.store(u32::from(other()), Ordering::Relaxed);
                    let one_was_in = one_in.0.load(Ordering::Relaxed) == round;
                    met.store(u32::from(one_was_in), Ordering::Relaxed);
                    done.store(round, Ordering::Release);
                }
            });
            let start = Instant::now();
            let (mut round, mut overlapped, mut found) = (0, 0, 0);
            while overlapped < ENOUGH && start.elapsed() < TIME {
                prepare();
                lend(&others);
                begun.store(round + 1, Ordering::Release);
                wait(&there, round);
                pause(APART.saturating_sub((round + 1) % (2 * APART)));
                lend(&ones);
                one_in.0.store(round + 1, Ordering::Relaxed);
                let first = one();
                let other_was_in = other_in.0.load(Ordering::Relaxed) == round + 1;
                wait(&done, round);
                round += 1;
                if other_was_in && met.load(Ordering::Relaxed) != 0 {
                    overlapped += 1;
                }
                found += usize::from(wrong(first, said.load(Ordering::Relaxed) != 0));
            }
            begun.store(END, Ordering::Release);
            found
        })
    }

    #[test]
    fn a_word_put_over_that_of_a_later_writer_is_always_noticed() {
        let block = Block::in_memory(&numbered(0));
        let (last, word) = (block.word(AT_LAST_SETTINGS), block.word(AT_SETS));
        // As many numbers after its own as there are sets, but for one.
        let (number, before) = (8, 8 + SETS - 1);
        let unnoticed = at_once(
            || {
                word.store(0, Ordering::Relaxed);
                last.store(before, Ordering::Relaxed);
            },
            || {
                word.store(1, Ordering::Relaxed);
                block.overtaken(number)
            },
            || {
                let taken = block.take_number(before, before + 1);
                word.store(2, Ordering::Relaxed);
                taken
            },
            |noticed, taken| taken && !noticed && word.load(Ordering::Relaxed) == 1,
        );
        assert_eq!(unnoticed, 0);
    }

    #[test]
    fn of_a_writer_that_ends_and_one_that_spoils_its_set_one_always_notices() {
        let block = Block::in_memory(&numbered(0));
        let (sequence, word) = (block.word(AT_SEQUENCE), block.word(AT_SETS + SET_MODE));
        // Two sets that are whole. The number of the second is in force, and
        // that of the first is about to be.
        while set_of(block.sequence()) != AT_SETS {
            assert!(block.write_control(&numbered(1)));
        }
        let (first, mode) = (block.sequence(), word.load(Ordering::Relaxed));
        assert!(block.write_control(&numbered(2)));
        let second = block.sequence();
        let unnoticed = at_once(
            || {
                sequence.store(second, Ordering::Relaxed);
                word.store(mode, Ordering::Relaxed);
            },
            || {
                sequence.store(first, Ordering::Release);
                block.in_force_is_whole()
            },
            || {
                word.store(!mode, Ordering::Relaxed);
                block.in_force_is_whole()
            },
            |one, other| one && other,
        );
        assert_eq!(unnoticed, 0);
    }

    #[test]
    fn whatever_the_order_of_many_writers_nothing_is_ever_mixed() {
        let words = zeroed();
        let mut random = random();
        for round in 0..2_000 {
            let when = format!("round {round}");
            let block = Block::format(&words, &numbered(0));
            let mut effect = Effect::default();
            let mut writers: Vec<_> = (1..=8).map(|it| writer(block, it)).collect();
            while !writers.is_empty() {
                // One after the other goes on for a while, ends or dies.
                let chosen = random(writers.len() as u32) as usize;
                let mut gone = random(40) == 0;
                for _ in 0..random(2 * STEPS as u32) {
                    if gone {
                        break;
                    }
                    gone = writers[chosen].step();
                    if random(8) == 0 {
                        effect.look(block);
                    }
                }
                if gone {
                    writers.swap_remove(chosen);
                }
            }
            // Whatever they left behind, the next one gets through.
            assert!(block.write_control(&numbered(9)));
            effect.look(block);
            assert_eq!(effect.has.unwrap().1, numbered(9), "{when}");
            effect.check(0..10, &when);
        }
    }

    #[test]
    fn no_number_in_the_block_keeps_a_writer_out() {
        let block = Block::in_memory(&numbered(0));
        let odd = [
            0,
            1,
            2,
            3,
            4,
            5,
            u32::MAX / 2,
            u32::MAX / 2 + 1,
            u32::MAX / 2 + 2,
            u32::MAX - 1,
            u32::MAX,
        ];
        for in_force in odd {
            for last in odd {
                block.word(AT_SEQUENCE).store(in_force, Ordering::Relaxed);
                block.word(AT_LAST_SETTINGS).store(last, Ordering::Relaxed);
                // Nobody waits for anything here, or takes a set for whole
                // that is not.
                let mut effect = Effect::default();
                effect.look(block);
                effect.check(0..3, "before");
                for number in [1, 2] {
                    let mut writer = writer(block, number);
                    finish(&mut writer);
                    let read = block.read_control().map(|(_, control)| control);
                    assert_eq!(read, Some(numbered(number)), "{in_force}, {last}");
                }
            }
        }
    }

    #[test]
    fn a_writer_gives_up_if_others_never_let_it_through() {
        let block = Block::in_memory(&numbered(0));
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            // Takes numbers as fast as it can and never writes anything.
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    block
                        .word(AT_LAST_SETTINGS)
                        .fetch_add(SETS, Ordering::Relaxed);
                }
            });
            // That this comes back is one half of the test. The other: as
            // nobody else writes settings, those are in force of which it says
            // that they got through. It goes on until some did not, which takes
            // a moment if the other thread has not begun yet.
            let mut lost = 0;
            let mut wrong = false;
            for number in 1..200_000 {
                // Settings within their limits, which come out as they went in.
                let control = numbered(number % 100);
                let through = block.write_control(&control);
                let read = block.read_control().map(|(_, control)| control);
                if read != Some(control) {
                    lost += 1;
                    wrong |= through;
                }
                if lost == 20 {
                    break;
                }
            }
            done.store(true, Ordering::Relaxed);
            assert!(!wrong);
        });
        assert!(block.write_control(&numbered(7)));
        assert_eq!(block.read_control().unwrap().1, numbered(7));
    }

    #[test]
    fn a_writer_that_gives_up_says_so() {
        let block = Block::in_memory(&numbered(0));
        let mut steps = 0;
        let through = writer(block, 1).run(|| {
            // Before each of its steps as many others begin as there are sets.
            steps += 1;
            block
                .word(AT_LAST_SETTINGS)
                .fetch_add(SETS, Ordering::Relaxed);
        });
        assert!(!through);
        assert_eq!(steps, WRITE_STEPS, "bounded");
        assert_eq!(block.read_control().unwrap().1, numbered(0));

        // One that nobody disturbs is done long before.
        steps = 0;
        assert!(writer(block, 2).run(|| steps += 1));
        assert_eq!(steps, STEPS);
        assert_eq!(block.read_control().unwrap().1, numbered(2));
    }

    #[test]
    fn two_or_three_writers_never_keep_one_another_from_ending() {
        let words = zeroed();
        let mut random = random();
        for round in 0..2_000 {
            let when = format!("round {round}");
            let block = Block::format(&words, &numbered(0));
            let mut writers: Vec<_> = (1..=2 + round % 2)
                .map(|it| (writer(block, it), 0))
                .collect();
            // Step by step, in any order, and nobody dies.
            while !writers.is_empty() {
                let chosen = random(writers.len() as u32) as usize;
                let (writer, steps) = &mut writers[chosen];
                *steps += 1;
                assert!(*steps <= WRITE_STEPS, "{when}");
                if writer.step() {
                    writers.swap_remove(chosen);
                }
            }
            let (_, control) = block.read_control().unwrap();
            assert!((1..=3).any(|it| control == numbered(it)), "{when}");
        }
    }

    #[test]
    fn a_set_put_in_force_late_may_be_written_over_until_somebody_writes_again() {
        let block = Block::in_memory(&numbered(0));
        // Everything but its number is written when it is held up.
        let mut held = writer(block, 1);
        for _ in 0..NUMBERED + SET {
            assert!(!held.step());
        }
        assert!(block.write_control(&numbered(2)));
        // Two die with a number, and the next one has chosen the same set.
        for _ in 0..2 {
            let mut dead = writer(block, 3);
            for _ in 0..NUMBERED {
                dead.step();
            }
        }
        let mut other = writer(block, 4);
        other.step();
        assert_eq!(
            other.next.map(|(_, it)| set_of(it)),
            held.number.map(set_of)
        );
        finish(&mut held);
        let mut effect = Effect::default();
        effect.look(block);
        assert_eq!(effect.has.unwrap().1, numbered(1));
        // It writes over what is in force now, and dies.
        for _ in 0..10 {
            assert!(!other.step());
        }
        assert_eq!(block.read_control(), None);
        effect.look(block);
        assert_eq!(effect.has.unwrap().1, numbered(1), "a stream that runs");
        // Whoever writes next mends it.
        assert!(block.write_control(&numbered(5)));
        effect.look(block);
        assert_eq!(effect.has.unwrap().1, numbered(5));
    }

    #[test]
    fn settings_that_change_while_they_are_copied_are_not_taken() {
        let words = zeroed();
        for at in 0..SET {
            let block = Block::format(&words, &numbered(0));
            // Before the word `at` is copied, others write until the very set
            // is in force again, with other settings.
            let first = set_of(block.sequence());
            let mut changes = 1;
            let mut number = 0;
            let mut write = |copied: usize, changes: &mut u32| {
                if copied == at && *changes > 0 {
                    *changes -= 1;
                    for _ in 0..SETS {
                        number += 1;
                        assert!(block.write_control(&numbered(number)));
                    }
                    assert_eq!(set_of(block.sequence()), first);
                }
            };
            // Once: the second attempt gets the settings of now, whole.
            let (read, set) = block
                .read_set(|copied| write(copied, &mut changes))
                .unwrap();
            assert_eq!(read, block.sequence(), "word {at}");
            assert_eq!(set[SET_SETTINGS], (SETS as f32 / 8.0).to_bits());
            let last = numbered(SETS).settings.leveller.bass_db;
            assert_eq!(set[SET - 1], last.to_bits(), "word {at}");
            // Again and again: none, rather than a mixture.
            changes = u32::MAX;
            let read = block.read_set(|copied| write(copied, &mut changes));
            assert!(read.is_none(), "word {at}");
            assert_eq!(u32::MAX - changes, READ_ATTEMPTS as u32, "bounded");
        }
    }

    #[test]
    fn a_word_that_was_changed_in_the_set_in_force_breaks_the_seal() {
        let block = Block::in_memory(&numbered(1));
        let begin = set_of(block.sequence());
        for at in begin..begin + SET {
            let word = block.word(at);
            let before = word.fetch_xor(1, Ordering::Relaxed);
            assert_eq!(block.read_control(), None, "word {at}");
            word.store(before, Ordering::Relaxed);
            assert!(block.read_control().is_some(), "word {at}");
        }
        // Two of the numbers people set, whose lower bits are all 0. Among
        // this many pairs a weak checksum has the same seal many times.
        let sealed: std::collections::HashSet<u32> = (0..100 * 100)
            .map(|pair| {
                let mut set = [0; SET];
                set[SET - 2] = ((pair % 100) as f32 / 8.0).to_bits();
                set[SET - 1] = ((pair / 100) as f32 / 8.0).to_bits();
                seal(1, &set)
            })
            .collect();
        assert!(sealed.len() >= 100 * 100 - 1, "{}", sealed.len());
        // Nor does nothing at all count as settings.
        for all in [0, 1, u32::MAX] {
            for number in 0..100 {
                assert_ne!(seal(number, &[all; SET]), all, "{number}");
            }
        }
    }

    #[test]
    fn readers_only_ever_see_settings_that_were_written() {
        let block = Block::in_memory(&numbered(0));
        std::thread::scope(|scope| {
            for first in [1, 2] {
                scope.spawn(move || {
                    for round in 0..20_000 {
                        let _ = block.write_control(&numbered(first + 2 * (round % 50)));
                    }
                });
            }
            let mut seen = 0;
            for _ in 0..20_000 {
                if let Some((_, read)) = block.read_control() {
                    assert!((0..=100).any(|it| read == numbered(it)), "{read:?}");
                    seen += 1;
                }
            }
            assert!(seen > 0);
        });
        assert!(block.read_control().is_some());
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
        let (number, read) = block.read_control().unwrap();
        assert_ne!(number, before, "a reader from before notices");
        assert_eq!(read, control(Mode::Probe));

        let status = block.status();
        assert_eq!(status.state, State::Idle);
        assert_eq!((status.process, status.rate, status.error), (0, 0, 0));
        assert_eq!(status.last_stream.process, 0);
        assert_eq!(status.entries, [None; ENTRIES]);
        for counter in Counter::ALL {
            assert_eq!(status.counter(counter), 0, "{counter:?}");
        }
        let levels = block.take_levels();
        assert_eq!((levels.input_peak, levels.output_power), (0.0, 0.0));
        assert_eq!(block.service_beat(), 0);
        let used = |at: usize| {
            at < 3
                || [AT_SEQUENCE, AT_LAST_SETTINGS, AT_LAST_NUMBER].contains(&at)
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

        // The first settings are in the second set, the next in the third.
        let second = Control {
            mode: Mode::Probe,
            original: true,
            settings: Settings {
                input_gain_db: 5.5,
                ..first.settings
            },
        };
        assert_eq!(
            (word(8), word(10)),
            (1, 1),
            "the number, given and in force"
        );
        assert_eq!((word(816), word(817)), (2, 0), "mode and original");
        assert_eq!(word(820), first.settings.input_gain_db.to_bits());
        assert_eq!(word(863), first.settings.leveller.bass_db.to_bits());
        // The number, and then every word but the seal and in their order.
        let seal = |number: u32, set: usize| {
            let sealed = (set..set + 2).chain(set + 3..set + 48);
            let mut sum = 0x811C_9DC5;
            for word in [number].into_iter().chain(sealed.map(word)) {
                sum = (sum ^ word).wrapping_mul(0x9E37_79B1);
                sum ^= sum >> 15;
            }
            sum
        };
        assert_eq!((word(818), word(819)), (seal(1, 816), 0));
        assert_eq!(word(864), 0);
        assert!(block.write_control(&second));
        assert_eq!((word(8), word(10)), (2, 2));
        assert_eq!((word(864), word(865)), (1, 1));
        assert_eq!((word(866), word(867)), (seal(2, 864), 0));
        assert_eq!(word(868), 5.5_f32.to_bits());
        assert_eq!(word(911), second.settings.leveller.bass_db.to_bits());
        assert_eq!(word(816), 2, "the other sets are left alone");
        assert!(block.write_control(&first));
        assert!(block.write_control(&second));
        assert_eq!((word(912), word(768)), (2, 1), "the fourth, the first");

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
        assert_eq!(
            [word(172), word(173), word(174), word(175)],
            [4711, 48_000, 2, 480]
        );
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
    fn words_nobody_defined_mean_the_harmless_thing() {
        let block = Block::in_memory(&control(Mode::Chain));
        assert!(block.write_words(77, 0, &wire::encode(&Settings::default())));
        assert_eq!(block.read_control().unwrap().1.mode, Mode::Bypass);
        assert_eq!(block.read_mode(), None);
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
