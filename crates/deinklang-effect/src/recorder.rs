//! Keeps our own recording going: opens what is wanted, takes what arrives,
//! and begins anew when Windows ends it. On a thread of its own, so that no
//! slow question to Windows makes a gap.
//!
//! What it delivers is for the spectrum and for telling whether the microphone
//! delivers at all. Nothing that is heard goes anywhere else.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use deinklang_service::still::Ear;

use crate::recording::{Hearing, Recording, Refusal};

/// How long after the end of a stream, or after the first try that failed, it
/// is tried again, and how long after every further one.
const SOON: Duration = Duration::from_millis(500);
const LATER: Duration = Duration::from_secs(2);

/// How often what has arrived is taken. Windows keeps a tenth of a second.
const EVERY: Duration = Duration::from_millis(20);

/// How much is kept for whoever comes for it, in seconds.
const KEPT_S: usize = 2;

/// How many packets are taken in a row before it is looked whether something
/// else is wanted.
const IN_A_ROW: usize = 100;

/// The formats Windows calls by a number (`mmreg.h`): samples as floating
/// point numbers, and a format that is named by an identifier instead.
const FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;

/// The identifier of the former (`KSDATAFORMAT_SUBTYPE_IEEE_FLOAT`).
const FLOAT_ID: u128 = 0x00000003_0000_0010_8000_00aa00389b71;

/// How the samples of a stream lie, in the terms of Windows' `WAVEFORMATEX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub tag: u16,
    /// What names the format if the tag does not.
    pub identifier: Option<u128>,
    pub bits: u16,
    pub channels: u16,
    /// The bytes of one moment, over all channels.
    pub frame: u16,
    pub rate: u32,
}

impl Format {
    /// Whether it is what the Windows audio engine works with. Any other is
    /// taken for silence: there is no spectrum, but it is known that the
    /// microphone delivers.
    fn is_known(&self) -> bool {
        let float =
            self.tag == FLOAT || self.tag == EXTENSIBLE && self.identifier == Some(FLOAT_ID);
        float
            && self.bits == 32
            && self.channels > 0
            && usize::from(self.frame) == 4 * usize::from(self.channels)
    }

    /// Adds the first channel of what lies in `bytes` to `into`: that is the
    /// one the effect processes, and the others are copies of it. What is no
    /// number is silence.
    fn first_channel(&self, bytes: &[u8], into: &mut Vec<f32>) {
        let first = |frame: &[u8]| f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
        let samples = bytes.chunks_exact(self.frame.into()).map(first);
        into.extend(samples.map(|sample| if sample.is_finite() { sample } else { 0.0 }));
    }
}

/// Something that arrived from the microphone.
pub enum Packet<'a> {
    Audio(&'a [u8]),
    /// Silence of so many frames, which Windows does not write down.
    Silence(usize),
}

/// A recording that is running.
pub trait Stream {
    fn format(&self) -> Format;

    /// Hands out the oldest packet that nobody has taken yet, if there is one,
    /// and says whether there was. An error is the end of the stream.
    fn next(&mut self, take: &mut dyn FnMut(Packet<'_>)) -> Result<bool, Refusal>;
}

/// What opens recordings.
pub trait Microphones {
    type Stream: Stream;

    fn open(&mut self, wanted: &Recording) -> Result<Self::Stream, Refusal>;
}

/// What the recorder and whoever wants something of it tell each other.
pub struct Heard {
    /// Goes up with everything that is wanted, so that nothing of what was
    /// wanted before is taken for it.
    number: u32,
    wanted: Option<Recording>,
    hearing: Hearing,
    samples: Vec<f32>,
    rate: u32,
}

impl Default for Heard {
    fn default() -> Self {
        Self {
            number: 0,
            wanted: None,
            hearing: Hearing::Closed,
            samples: Vec::new(),
            rate: 0,
        }
    }
}

impl Heard {
    pub fn want(&mut self, wanted: Option<&Recording>) {
        self.number = self.number.wrapping_add(1);
        self.wanted = wanted.cloned();
        self.hearing = Hearing::Closed;
        self.samples.clear();
    }

    pub fn hearing(&self) -> &Hearing {
        &self.hearing
    }

    pub fn take(&mut self, into: &mut Vec<f32>) {
        into.append(&mut self.samples);
    }

    /// Which wish this is.
    pub fn number(&self) -> u32 {
        self.number
    }

    fn keep(&mut self, samples: &[f32]) {
        self.samples.extend_from_slice(samples);
        let excess = self
            .samples
            .len()
            .saturating_sub(KEPT_S * self.rate as usize);
        self.samples.drain(..excess);
    }
}

/// What a thread that crashed leaves here is still in order.
pub fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Recorder<M: Microphones> {
    microphones: M,
    /// The wish that is being fulfilled.
    number: u32,
    wanted: Option<Recording>,
    stream: Option<M::Stream>,
    /// When it is to be opened, and whether that has failed before.
    open_at: Duration,
    failed: bool,
    /// What was taken in this turn.
    taken: Vec<f32>,
    ear: Ear,
    /// Whether that sounded different from what was before.
    noticed: bool,
}

impl<M: Microphones> Recorder<M> {
    pub fn new(microphones: M) -> Self {
        Self {
            microphones,
            number: 0,
            wanted: None,
            stream: None,
            open_at: Duration::ZERO,
            failed: false,
            taken: Vec::new(),
            ear: Ear::default(),
            noticed: false,
        }
    }

    /// Whether what the last turn has brought became louder or quieter.
    pub fn noticed(&self) -> bool {
        self.noticed
    }

    /// The wish this goes by. If there is another by now, the next turn is due
    /// at once.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// Does what is due. Returns how long after it to come again if nothing
    /// else is wanted meanwhile; never, if nothing is wanted now.
    ///
    /// `heard` is not locked while Windows is asked: whoever draws the window
    /// waits for it.
    pub fn turn(&mut self, heard: &Mutex<Heard>, now: impl Fn() -> Duration) -> Option<Duration> {
        self.noticed = false;
        let (number, wanted) = {
            let heard = locked(heard);
            (heard.number, heard.wanted.clone())
        };
        if number != self.number {
            // Closed before anything else is opened: the setup's self-test
            // needs the microphone to itself, and it is what the user sees in
            // the taskbar.
            let running = self.stream.take().is_some();
            self.number = number;
            // The same once more is asked for so that the effect joins in as
            // for a new stream. Windows gets a moment to let go of the old one.
            let anew = running && wanted.is_some() && wanted == self.wanted;
            self.open_at = if anew { now() + SOON } else { Duration::ZERO };
            self.wanted.clone_from(&wanted);
            self.failed = false;
        }
        let wanted = wanted?;
        if self.stream.is_none() {
            let wait = self.open_at.saturating_sub(now());
            if !wait.is_zero() {
                return Some(wait);
            }
            match self.microphones.open(&wanted) {
                Ok(stream) => {
                    let rate = stream.format().rate;
                    self.stream = Some(stream);
                    self.failed = false;
                    self.tell(heard, |heard| {
                        if heard.rate != rate {
                            heard.samples.clear();
                            heard.rate = rate;
                        }
                        heard.hearing = Hearing::Open { rate };
                    });
                }
                Err(refusal) => {
                    self.tell(heard, |heard| heard.hearing = Hearing::Failed(refusal));
                    return Some(self.again(now()));
                }
            }
        }
        let taken = &mut self.taken;
        if self.stream.as_mut().is_some_and(|it| listen(it, taken)) {
            let taken = std::mem::take(&mut self.taken);
            self.noticed = self.ear.notices(&taken);
            self.tell(heard, |heard| heard.keep(&taken));
            self.taken = taken;
            return Some(EVERY);
        }
        // Unplugged, or the sound of the machine was started anew. Why, the
        // next try will show.
        self.stream = None;
        self.tell(heard, |heard| heard.hearing = Hearing::Closed);
        Some(self.again(now()))
    }

    /// How long to wait for the next try, counted from `now`.
    fn again(&mut self, now: Duration) -> Duration {
        let wait = if self.failed { LATER } else { SOON };
        self.failed = true;
        self.open_at = now + wait;
        wait
    }

    /// Tells what came of the wish, unless there is another one by now.
    fn tell(&self, heard: &Mutex<Heard>, what: impl FnOnce(&mut Heard)) {
        let mut heard = locked(heard);
        if heard.number == self.number {
            what(&mut heard);
        }
    }
}

/// Takes what has arrived, in place of what is in `taken`. Whether the stream
/// goes on.
fn listen(stream: &mut impl Stream, taken: &mut Vec<f32>) -> bool {
    taken.clear();
    let format = stream.format();
    let known = format.is_known();
    let mut take = |packet: Packet<'_>| match packet {
        Packet::Audio(bytes) if !known => {
            let frames = bytes.len().checked_div(format.frame.into());
            taken.resize(taken.len() + frames.unwrap_or(0), 0.0);
        }
        Packet::Audio(bytes) => format.first_channel(bytes, taken),
        Packet::Silence(frames) => taken.resize(taken.len() + frames, 0.0),
    };
    for _ in 0..IN_A_ROW {
        match stream.next(&mut take) {
            Ok(true) => {}
            Ok(false) => break,
            Err(_) => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    use deinklang_apo_setup::selftest::StreamMode;

    use super::*;

    const STEREO: Format = Format {
        tag: EXTENSIBLE,
        identifier: Some(FLOAT_ID),
        bits: 32,
        channels: 2,
        frame: 8,
        rate: 48_000,
    };

    /// What a microphone of the tests does.
    struct Script {
        now: Cell<Duration>,
        /// None if it cannot be opened.
        format: Cell<Option<Format>>,
        /// What has arrived; `None` is the end of the stream, and an empty
        /// packet silence of ten frames.
        packets: RefCell<VecDeque<Option<Vec<u8>>>>,
        /// When it was opened or tried, and how many streams there are now.
        opened: RefCell<Vec<(Duration, Recording)>>,
        streams: Cell<usize>,
    }

    #[derive(Clone)]
    struct Scripted(Rc<Script>);

    struct Open(Rc<Script>, Format);

    impl Drop for Open {
        fn drop(&mut self) {
            self.0.streams.set(self.0.streams.get() - 1);
        }
    }

    impl Microphones for Scripted {
        type Stream = Open;

        fn open(&mut self, wanted: &Recording) -> Result<Open, Refusal> {
            assert_eq!(self.0.streams.get(), 0, "one at a time");
            let now = self.0.now.get();
            self.0.opened.borrow_mut().push((now, wanted.clone()));
            let format = self.0.format.get().ok_or(Refusal::InUse)?;
            self.0.streams.set(1);
            Ok(Open(self.0.clone(), format))
        }
    }

    impl Stream for Open {
        fn format(&self) -> Format {
            self.1
        }

        fn next(&mut self, take: &mut dyn FnMut(Packet<'_>)) -> Result<bool, Refusal> {
            let Some(packet) = self.0.packets.borrow_mut().pop_front() else {
                return Ok(false);
            };
            let bytes = packet.ok_or(Refusal::Other("unplugged".into()))?;
            take(if bytes.is_empty() {
                Packet::Silence(10)
            } else {
                Packet::Audio(&bytes)
            });
            Ok(true)
        }
    }

    struct Bench {
        script: Rc<Script>,
        recorder: Recorder<Scripted>,
        heard: Mutex<Heard>,
    }

    impl Bench {
        fn new() -> Self {
            let script = Rc::new(Script {
                now: Cell::new(Duration::from_secs(100)),
                format: Cell::new(Some(STEREO)),
                packets: RefCell::default(),
                opened: RefCell::default(),
                streams: Cell::new(0),
            });
            Self {
                recorder: Recorder::new(Scripted(script.clone())),
                script,
                heard: Mutex::default(),
            }
        }

        fn want(&self, installation: u32) {
            locked(&self.heard).want(Some(&recording(installation)));
        }

        fn turn(&mut self) -> Option<Duration> {
            let now = || self.script.now.get();
            self.recorder.turn(&self.heard, now)
        }

        /// Turns whenever one is due, for so long.
        fn pass(&mut self, time: Duration) {
            let until = self.script.now.get() + time;
            while let Some(pause) = self.turn() {
                let next = self.script.now.get() + pause;
                if next > until {
                    break;
                }
                self.script.now.set(next);
            }
            self.script.now.set(until);
        }

        fn arrives(&self, frames: &[[f32; 2]]) {
            let bytes = frames.iter().flatten().flat_map(|x| x.to_le_bytes());
            let packet = Some(bytes.collect());
            self.script.packets.borrow_mut().push_back(packet);
        }

        fn hearing(&self) -> Hearing {
            locked(&self.heard).hearing().clone()
        }

        fn taken(&self) -> Vec<f32> {
            let mut taken = Vec::new();
            locked(&self.heard).take(&mut taken);
            taken
        }

        /// When it was tried to open one, in milliseconds since the start.
        fn tries(&self) -> Vec<u128> {
            let opened = self.script.opened.borrow();
            let since = |at: &Duration| (*at - Duration::from_secs(100)).as_millis();
            opened.iter().map(|(at, _)| since(at)).collect()
        }
    }

    fn recording(installation: u32) -> Recording {
        Recording {
            installation,
            endpoint: "a microphone".to_owned(),
            mode: StreamMode::Raw,
        }
    }

    #[test]
    fn the_same_recording_asked_for_once_more_is_begun_anew_after_a_moment() {
        let mut bench = Bench::new();
        let start = bench.script.now.get();
        bench.want(1);
        bench.turn();
        bench.want(1);
        assert_eq!(bench.turn(), Some(SOON));
        assert_eq!(bench.script.streams.get(), 0, "Windows can let go of it");
        assert_eq!(*locked(&bench.heard).hearing(), Hearing::Closed);
        bench.pass(SOON);
        assert_eq!(bench.script.streams.get(), 1);
        // Another one waits for nothing.
        bench.want(2);
        bench.turn();
        let opened = bench.script.opened.borrow();
        let times: Vec<_> = opened.iter().map(|(at, _)| *at - start).collect();
        assert_eq!(times, [Duration::ZERO, SOON, SOON]);
    }

    #[test]
    fn nothing_is_opened_until_something_is_wanted() {
        let mut bench = Bench::new();
        assert_eq!(bench.turn(), None);
        assert!(bench.tries().is_empty());
        bench.want(1);
        assert_eq!(bench.turn(), Some(EVERY));
        assert_eq!(bench.script.opened.borrow()[0].1, recording(1));
        assert_eq!(bench.hearing(), Hearing::Open { rate: 48_000 });
        // And it is closed as soon as nothing is.
        locked(&bench.heard).want(None);
        assert_eq!(bench.hearing(), Hearing::Closed);
        assert_eq!(bench.turn(), None);
        assert_eq!(bench.script.streams.get(), 0);
    }

    #[test]
    fn the_first_channel_is_handed_on_and_what_is_no_number_is_silence() {
        let mut bench = Bench::new();
        bench.want(1);
        bench.arrives(&[[0.1, 9.0], [f32::NAN, 9.0], [0.3, 9.0]]);
        bench.script.packets.borrow_mut().push_back(Some(vec![]));
        bench.arrives(&[[f32::INFINITY, 9.0], [0.5, 9.0]]);
        bench.turn();
        let mut expected = vec![0.1, 0.0, 0.3];
        expected.extend([0.0; 11]);
        expected.push(0.5);
        assert_eq!(bench.taken(), expected);
        assert_eq!(bench.taken(), [0.0; 0], "once");
    }

    #[test]
    fn a_format_that_is_not_the_audio_engine_s_is_silence_that_arrives() {
        let plain = Format {
            tag: FLOAT,
            identifier: None,
            ..STEREO
        };
        assert!(plain.is_known());
        for format in [
            Format { tag: 1, ..plain },
            Format {
                identifier: None,
                ..STEREO
            },
            Format {
                identifier: Some(1),
                ..STEREO
            },
            Format { bits: 64, ..STEREO },
            Format { frame: 0, ..STEREO },
            Format { frame: 6, ..STEREO },
            Format {
                channels: 0,
                frame: 0,
                ..STEREO
            },
        ] {
            let mut bench = Bench::new();
            bench.script.format.set(Some(format));
            bench.want(1);
            bench.arrives(&[[0.1, 0.1]]);
            bench.script.packets.borrow_mut().push_back(Some(vec![]));
            assert_eq!(bench.turn(), Some(EVERY));
            // One frame, if it says how long that is, and ten of silence.
            let frames = if format.frame == 0 { 10 } else { 11 };
            assert_eq!(bench.taken(), vec![0.0; frames], "{format:?}");
            assert_eq!(bench.hearing(), Hearing::Open { rate: 48_000 });
            assert!(bench.script.packets.borrow().is_empty(), "it is taken");
        }
    }

    #[test]
    fn a_stream_that_ends_is_opened_again_soon_and_then_every_two_seconds() {
        let mut bench = Bench::new();
        bench.want(1);
        bench.turn();
        bench.arrives(&[[0.5, 0.0]]);
        bench.script.packets.borrow_mut().push_back(None);
        bench.script.format.set(None);
        assert_eq!(bench.turn(), Some(SOON));
        assert_eq!(bench.hearing(), Hearing::Closed);
        assert_eq!(bench.script.streams.get(), 0);
        bench.pass(Duration::from_secs(5));
        assert_eq!(bench.tries(), [0, 500, 2_500, 4_500]);
        // The failure stands while it is tried again.
        assert_eq!(bench.hearing(), Hearing::Failed(Refusal::InUse));
        bench.script.format.set(Some(STEREO));
        bench.pass(Duration::from_secs(2));
        assert_eq!(bench.tries().last(), Some(&6_500));
        assert_eq!(bench.hearing(), Hearing::Open { rate: 48_000 });
        // It was opened, so the next time it is tried soon again.
        bench.script.packets.borrow_mut().push_back(None);
        assert_eq!(bench.turn(), Some(SOON));
    }

    #[test]
    fn one_that_cannot_be_opened_is_tried_the_same_way() {
        let mut bench = Bench::new();
        bench.script.format.set(None);
        bench.want(1);
        bench.pass(Duration::from_secs(5));
        assert_eq!(bench.tries(), [0, 500, 2_500, 4_500]);
        // Something else is wanted: that does not wait for its turn.
        bench.want(2);
        assert_eq!(bench.turn(), Some(SOON));
        assert_eq!(bench.tries().last(), Some(&5_000));
        // Asked before the time, it says how much is left.
        bench.script.now.set(Duration::from_millis(105_200));
        assert_eq!(bench.turn(), Some(Duration::from_millis(300)));
    }

    #[test]
    fn nothing_of_one_wish_is_taken_for_the_next() {
        let mut bench = Bench::new();
        bench.want(1);
        bench.arrives(&[[0.5, 0.0]]);
        bench.turn();
        bench.want(2);
        assert_eq!(bench.hearing(), Hearing::Closed);
        assert_eq!(bench.taken(), [0.0; 0]);
        assert_ne!(locked(&bench.heard).number(), bench.recorder.number());
        // What a turn still brings that began before is dropped.
        let old = Recorder::new(Scripted(bench.script.clone()));
        let late = |heard: &mut Heard| heard.samples.push(0.5);
        old.tell(&bench.heard, late);
        assert_eq!(bench.taken(), [0.0; 0]);
        bench.arrives(&[[0.7, 0.0]]);
        bench.turn();
        assert_eq!(bench.taken(), [0.7]);
        // Of the wish that stands it is kept.
        bench.recorder.tell(&bench.heard, late);
        assert_eq!(bench.taken(), [0.5]);
        assert_eq!(bench.script.streams.get(), 1);
    }

    #[test]
    fn two_seconds_are_kept_and_nothing_of_another_rate() {
        let slow = Format {
            rate: 100,
            ..STEREO
        };
        let mut bench = Bench::new();
        bench.script.format.set(Some(slow));
        bench.want(1);
        for number in 0..250 {
            bench.arrives(&[[number as f32, 0.0]]);
        }
        // More than a hundred packets take more than one turn.
        bench.turn();
        assert_eq!(bench.script.packets.borrow().len(), 150);
        bench.turn();
        bench.turn();
        let newest: Vec<f32> = (50..250).map(|number| number as f32).collect();
        assert_eq!(bench.taken(), newest);

        bench.arrives(&[[0.5, 0.0]]);
        bench.script.packets.borrow_mut().push_back(None);
        bench.turn();
        bench.arrives(&[[0.6, 0.0]]);
        bench.turn();
        bench.arrives(&[[0.7, 0.0]]);
        bench.script.packets.borrow_mut().push_back(None);
        bench.pass(SOON);
        bench.script.format.set(Some(STEREO));
        bench.arrives(&[[0.8, 0.0]]);
        bench.pass(SOON);
        assert_eq!(bench.taken(), [0.8]);
    }
}
