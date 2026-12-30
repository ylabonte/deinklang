//! The audio side itself: what is held, written and asked for.
//!
//! It holds the shared block and makes its own recording only while the
//! installation is whole, this process has the claim and its user is the one
//! in front of the machine. Whoever is not that one stops writing with the next
//! look, about a second later at the most. While a setup works it holds
//! neither, so that the files can be removed and the self-test finds an effect
//! at rest.

use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use deinklang_apo_setup::endpoint::{Endpoint, Presence};
use deinklang_dsp::calibration::Frame;
use deinklang_dsp::{Meters, Settings, supports};
use deinklang_engine::{InputDevice, MeterSnapshot, SAMPLE_RATE};
use deinklang_service::attach::Reach;
use deinklang_service::audio::{Audio, Leaving};
use deinklang_service::client::Notify;
use deinklang_service::proto::{AudioState, Delivery, ProcessorTrouble};
use deinklang_windows::block::{Counter, FrameReader, Levels, Trouble, VERSION};
use deinklang_windows::{Block, Control, Mode};

use crate::installation::{Installation, Whole};
use crate::motion::{LIVE, Motion, STANDSTILL, Since};
use crate::recording::{Hearing, Recording, kind};
use crate::senses::{Mapped, Seen, Senses};
use crate::state::{Facts, Way, microphone, state};

/// How often it is looked whether the block still holds what was written, and
/// how long after a failure it is opened again.
const AGAIN: Duration = Duration::from_secs(1);

/// After a pause this long nothing is concluded from what did not move
/// meanwhile: the computer slept, and everything stood still.
const PAUSE: Duration = STANDSTILL;

/// How often in a row the last word is tried. Every try can fail if others
/// write without a pause.
const LAST_TRIES: usize = 10;

/// How long the last word is waited with for the block. Another program can
/// hold the opening up for some ten seconds, and longer than that as well, but
/// the program has to come to an end.
const LAST_PATIENCE: Duration = Duration::from_secs(15);

/// How often it is looked meanwhile.
const LAST_PAUSE: Duration = Duration::from_millis(20);

/// How long after our own recording was begun anew that is done again if the
/// effect still does not run in it, at first and at most: the time doubles.
/// Each time Windows shows that the microphone is let go and taken again.
const RENEW_FIRST: Duration = Duration::from_secs(10);
const RENEW_LONGEST: Duration = Duration::from_secs(300);

/// For how long the recording that is begun anew may bring nothing before it
/// counts as over. The recorder waits half a second before it opens it, and
/// a wireless microphone can take a second and more. If that was taken for the
/// end, what is said about the effect would go away and come back each time.
const RENEWING: Duration = Duration::from_secs(3);

/// How much of its own recording is kept for the spectrum, in seconds.
const KEPT_S: usize = 2;

/// The shared block of the installation, while it is open.
struct Held<M> {
    mapped: M,
    /// Of the block's own frames, for a calibration.
    frames: FrameReader,
    motion: Motion,
    /// The number of blocks of audio when the meters were last read.
    metered: u32,
    /// When it is to be looked whether it holds what it should.
    look_at: Duration,
}

impl<M: Mapped> Held<M> {
    fn new(mapped: M, now: Duration) -> Self {
        let block = mapped.block();
        let status = block.status();
        Self {
            frames: FrameReader::new(block),
            motion: Motion::new(&status, now),
            metered: status.counter(Counter::Calls),
            look_at: now,
            mapped,
        }
    }

    fn block(&self) -> Block<'_> {
        self.mapped.block()
    }

    /// Sees to it that the block holds `control`. If others keep this from
    /// getting through, the next look tries again.
    fn keep(&mut self, control: &Control, now: Duration) {
        self.keep_with(control, now, |block| block.write_control(control));
    }

    /// Writes what is to stay when nobody looks after the block any more.
    /// Whether it got through.
    fn write_last(&self, mut write: impl FnMut(Block) -> bool) -> bool {
        (0..LAST_TRIES).any(|_| write(self.block()))
    }

    fn keep_with(&mut self, control: &Control, now: Duration, write: impl Fn(Block) -> bool) {
        let there = self.block().read_control().map(|(_, there)| there);
        if there == Some(control.as_read()) || write(self.block()) {
            self.look_at = now + AGAIN;
        }
    }
}

/// The voice chain in the Windows audio engine, as the service sees it.
pub struct Effect<S: Senses> {
    senses: S,
    /// The build of the effect that came with this program.
    build: Option<u64>,
    settings: Settings,
    original: bool,
    listening: bool,
    /// The last word was said: nothing is written any more.
    left: bool,

    seen: Option<Arc<Seen>>,
    looked_at: Duration,
    held: Option<Held<S::Mapped>>,
    way: Way,
    /// When the block is to be opened again after a failure.
    open_at: Duration,
    /// The recording that was asked for last.
    recording: Option<Recording>,
    /// When it is to be begun anew if the effect does not run in it, and how
    /// long after that once more.
    renew_at: Duration,
    renew_after: Duration,
    /// When that was done last, until it brings something.
    renewed_at: Option<Duration>,
    /// What it brought, for the spectrum, and the rate of that.
    samples: Vec<f32>,
    samples_rate: u32,
    heard_at: Option<Duration>,
    /// Since when it brings something, or was begun anew a moment ago.
    hears: Since,
    others_record: Since,
    /// Since when Windows has the effects of the microphone switched off.
    off: Since,
    /// Whether the effect was seen to run all the same.
    in_spite: bool,
    state: AudioState,
}

impl<S: Senses> Effect<S> {
    /// `build` is the one this program came with
    /// ([`deinklang_apo_setup::library::BUILD`]).
    pub fn new(senses: S, build: Option<u64>) -> Self {
        Self {
            senses,
            build,
            settings: Settings::default(),
            original: false,
            listening: false,
            left: false,
            seen: None,
            looked_at: Duration::ZERO,
            held: None,
            way: Way::Opening,
            open_at: Duration::ZERO,
            recording: None,
            renew_at: Duration::ZERO,
            renew_after: RENEW_FIRST,
            renewed_at: None,
            samples: Vec::new(),
            samples_rate: 0,
            heard_at: None,
            hears: Since::default(),
            others_record: Since::default(),
            off: Since::default(),
            in_spite: false,
            state: AudioState::Connecting,
        }
    }

    fn control(&self, mode: Mode) -> Control {
        Control {
            mode,
            original: self.original && mode == Mode::Chain,
            settings: self.settings,
        }
    }

    fn whole(&self) -> Option<&Whole> {
        match &self.seen.as_ref()?.installation {
            Installation::Whole(whole) => Some(whole),
            _ => None,
        }
    }

    /// Takes in how things are now, and does what follows from it.
    fn look(&mut self) {
        let now = self.senses.now();
        if let Some(seen) = self.senses.seen() {
            if self.seen.as_ref().map(|before| before.changes) != Some(seen.changes) {
                self.begin_anew(now);
            }
            self.seen = Some(seen);
        }
        let Some(seen) = self.seen.clone() else {
            return;
        };
        if now.saturating_sub(self.looked_at) >= PAUSE
            && let Some(held) = &mut self.held
        {
            held.motion = Motion::new(&held.mapped.block().status(), now);
        }
        self.looked_at = now;

        let ours = in_our_care(&seen).filter(|_| !self.left);
        self.look_after_the_block(ours.is_some(), seen.changes, now);
        self.record(ours, &seen);
        self.hear(&seen, now);
        self.others_record
            .note(seen.others_recording == Some(true), now);
        self.conclude(&seen, now);
    }

    /// Nothing that was open belongs to what is installed now.
    fn begin_anew(&mut self, now: Duration) {
        self.held = None;
        self.way = Way::Opening;
        self.open_at = now;
        self.off = Since::default();
        self.in_spite = false;
    }

    fn look_after_the_block(&mut self, ours: bool, installation: u32, now: Duration) {
        if !ours {
            self.held = None;
            self.way = Way::Opening;
            return;
        }
        let control = self.control(Mode::Chain);
        if self.held.is_none() && now >= self.open_at {
            match self.senses.map_block(installation, &control) {
                // Until it is known, a failure is what was found last.
                Poll::Pending => {}
                Poll::Ready(Ok(mapped)) => {
                    self.held = Some(Held::new(mapped, now));
                    self.way = Way::Open;
                }
                Poll::Ready(Err(error)) => {
                    self.way = Way::Blocked(Trouble::of(&error), error.to_string());
                    self.open_at = now + AGAIN;
                }
            }
        }
        let Some(held) = &mut self.held else {
            return;
        };
        if now >= held.look_at {
            if !held.block().is_sound() {
                // Whoever comes next could not open it: it is made anew the
                // way a damaged one is.
                self.held = None;
                self.way = Way::Opening;
                return;
            }
            held.keep(&control, now);
        }
        held.block().beat_as_service();
        let status = held.block().status();
        held.motion.update(&status, now);
    }

    /// Asks for the recording that is needed now, if that is another one.
    fn record(&mut self, ours: Option<&Whole>, seen: &Seen) {
        let microphone = ours
            .filter(|_| self.listening)
            .zip(seen.endpoints.as_ref().ok())
            .and_then(|(whole, endpoints)| Some((whole, microphone(endpoints, &whole.endpoint)?)))
            .filter(|(_, microphone)| microphone.presence == Presence::Active);
        let wanted = microphone.map(|(whole, microphone)| Recording {
            installation: seen.changes,
            endpoint: microphone.id.clone(),
            mode: kind(whole.reaches.as_ref()),
        });
        if wanted != self.recording {
            self.senses.record(wanted.as_ref());
            self.recording = wanted;
            self.renewed_at = None;
        }
    }

    fn hear(&mut self, seen: &Seen, now: Duration) {
        if let Hearing::Open { rate } = seen.recording
            && rate != self.samples_rate
        {
            self.samples.clear();
            self.samples_rate = rate;
        }
        let before = self.samples.len();
        self.senses.take_samples(&mut self.samples);
        if self.samples.len() > before {
            self.heard_at = Some(now);
            self.renewed_at = None;
        }
        // Nobody reads them during a calibration that nobody watches.
        let most = KEPT_S * self.rate() as usize;
        let excess = self.samples.len().saturating_sub(most);
        self.samples.drain(..excess);
        let anew = |at: Duration| now.saturating_sub(at) < RENEWING;
        let hears = self.heard_lately(now) || self.renewed_at.is_some_and(anew);
        self.hears.note(hears, now);
    }

    /// Whether our own recording brings something.
    fn heard_lately(&self, now: Duration) -> bool {
        self.heard_at
            .is_some_and(|at| now.saturating_sub(at) < LIVE)
    }

    fn conclude(&mut self, seen: &Seen, now: Duration) {
        let motion = self.held.as_ref().map(|held| &held.motion);
        let moves = motion.is_some_and(|motion| motion.moves(now));
        let still = motion.is_some_and(|motion| motion.stands_still(now));
        let live = motion.map(|motion| motion.live(now)).unwrap_or_default();
        let still_while_we_hear = still && self.hears.lasts(STANDSTILL, now);
        let still_while_others_record = still && self.others_record.lasts(STANDSTILL, now);
        // While that cannot be read, what was read last holds.
        if let Some(effects) = &seen.effects {
            self.off.note(effects.effects_disabled(), now);
        }
        let off = self.off.lasts(Duration::ZERO, now);
        // Windows may let a stream that began before the switch keep the effect
        // until it ends, so only one that began later is proof. The price: if
        // this program starts, or the switch comes, during a recording that the
        // effect goes on serving, the effects are called switched off until
        // Windows makes a new instance. Where streams share one, as in the
        // endpoint slot, our own recording keeps the old one: it can stay so
        // for as long as a window is open, whatever other programs begin.
        let runs = motion.is_some_and(|motion| motion.has_begun_during(&self.off, now));
        let left_out = still_while_we_hear || still_while_others_record;
        self.in_spite = off && !left_out && (self.in_spite || runs);
        self.state = state(&Facts {
            seen,
            build: self.build,
            way: &self.way,
            moves,
            live: &live,
            in_spite: self.in_spite,
            still_while_we_hear,
            still_while_others_record,
        });
        if moves {
            self.renew_at = now;
            self.renew_after = RENEW_FIRST;
        } else if still_while_we_hear && now >= self.renew_at {
            self.renew(now);
        }
    }

    /// Begins our own recording anew if the effect should run in it and does
    /// not. It opens the block only when a stream begins. If another program
    /// had that to itself just then, the effect passes the microphone on
    /// untouched for as long as the stream goes on, and the window would
    /// complain until it is minimised.
    ///
    /// This is no help where Windows leaves the effect out for good, or keeps
    /// the instance for another program's stream. So it is done less and less
    /// often.
    fn renew(&mut self, now: Duration) {
        let not_running = AudioState::Failed(ProcessorTrouble::NotRunning.into());
        if self.recording.is_some() && self.state == not_running {
            self.senses.record(self.recording.as_ref());
            self.renewed_at = Some(now);
            self.renew_at = now + self.renew_after;
            self.renew_after = (2 * self.renew_after).min(RENEW_LONGEST);
        }
    }

    /// Gives other programs the microphone as it is, and waits for the block
    /// if need be. Whether that was done, or is nothing for this process to do.
    fn give_back(&mut self) -> bool {
        let last = self.control(Mode::Bypass);
        let give_up = self.senses.now() + LAST_PATIENCE;
        loop {
            // Somebody else may be in front of the machine by now. And what is
            // still being opened, or could not be, is tried further.
            self.look();
            let done = match &self.held {
                Some(held) => held.write_last(|block| block.write_control(&last)),
                None => self.nothing_to_give_back(),
            };
            if done {
                return true;
            }
            if self.senses.now() >= give_up {
                return false;
            }
            self.senses.wait(LAST_PAUSE);
        }
    }

    /// What keeps this process from telling the effect anything, for the log.
    fn in_the_way(&self) -> &str {
        match &self.way {
            Way::Opening => "it did not open",
            Way::Open => "others kept writing to it",
            Way::Blocked(_, words) => words,
        }
    }

    /// Whether no block will come that this process could write to. Before
    /// anything was seen that is not known.
    fn nothing_to_give_back(&self) -> bool {
        // An effect that finds no block leaves the voice alone.
        let missing = matches!(self.way, Way::Blocked(Trouble::Missing, _));
        self.seen
            .as_ref()
            .is_some_and(|seen| missing || in_our_care(seen).is_none())
    }

    /// Whether an effect may be at work that it would be for this process to
    /// tell, but that it cannot: no whole installation says how.
    fn out_of_reach(&self) -> bool {
        self.seen.as_ref().is_some_and(|seen| {
            let there = match &seen.installation {
                Installation::Nothing => false,
                // A setup at work keeps the mode there was. And one that was
                // left unfinished counts as at work in the first seconds.
                Installation::Changing
                | Installation::Unfinished { .. }
                | Installation::Unreadable(_) => true,
                Installation::Whole(whole) => whole.block != Some(VERSION),
            };
            there && seen.claimed && seen.session_active
        })
    }

    /// Puts what was just set into the block without waiting for the next
    /// look.
    fn write(&mut self) {
        let control = self.control(Mode::Chain);
        let now = self.senses.now();
        if let Some(held) = &mut self.held {
            held.look_at = now;
            held.keep(&control, now);
        }
    }
}

/// The installation, if it is this process that has to tell it what to do.
///
/// Another build of the effect is no reason against it: the block has the same
/// layout, and until it is replaced it is to do what is set.
fn in_our_care(seen: &Seen) -> Option<&Whole> {
    match &seen.installation {
        Installation::Whole(whole) => {
            (whole.block == Some(VERSION) && seen.claimed && seen.session_active).then_some(whole)
        }
        _ => None,
    }
}

/// The name of a microphone as it can be put on display. The user can call one
/// anything, and a program can too: what breaks a line or turns the direction of
/// the text around would spoil the sentences the name stands in.
fn readable(name: &str) -> String {
    /// More than any window has room for.
    const LONGEST: usize = 200;
    let disturbs = |c: char| {
        let turns = matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        c.is_control() || turns || matches!(c, '\u{2028}' | '\u{2029}')
    };
    let plain = name.chars().take(LONGEST);
    plain.map(|c| if disturbs(c) { ' ' } else { c }).collect()
}

/// The microphones a program can record from.
pub fn usable(endpoints: &[Endpoint]) -> Vec<InputDevice> {
    let usable = endpoints
        .iter()
        .filter(|endpoint| endpoint.presence == Presence::Active);
    let device = usable.map(|endpoint| InputDevice {
        id: endpoint.id.clone(),
        name: readable(&endpoint.name),
    });
    device.collect()
}

/// The meters as the chain has them.
fn extremes(levels: &Levels) -> Meters {
    let Levels {
        input_peak,
        output_peak,
        gate_db,
        compressor_db,
        deesser_db,
        limiter_db,
        voice,
        leveller_db,
        input_power,
        output_power,
    } = *levels;
    Meters {
        input_peak,
        input_power,
        output_peak,
        output_power,
        gate_db,
        compressor_db,
        deesser_db,
        limiter_db,
        voice,
        leveller_db,
    }
}

impl<S: Senses> Audio for Effect<S> {
    /// Attaches nothing: that is the setup's work, which takes administrator
    /// rights and the user's consent. Nor does `input` choose anything: which
    /// microphone has the effect is a fact of the whole machine.
    fn start(&mut self, _input: Option<&str>, settings: &Settings) {
        self.settings = *settings;
        self.write();
        self.look();
    }

    fn state(&self) -> AudioState {
        self.state.clone()
    }

    fn rate(&self) -> u32 {
        let recording = match self.seen.as_ref().map(|seen| &seen.recording) {
            Some(Hearing::Open { rate }) if *rate > 0 => Some(*rate),
            _ => None,
        };
        // Any program can write to the block.
        let reported = || {
            let rate = self.held.as_ref()?.block().status().rate;
            supports(rate as f32).then_some(rate)
        };
        recording.or_else(reported).unwrap_or(SAMPLE_RATE)
    }

    fn listen(&mut self, wanted: bool) {
        self.listening = wanted;
        self.look();
    }

    fn set_settings(&mut self, settings: &Settings) {
        self.settings = *settings;
        self.write();
    }

    fn set_bypass(&mut self, bypass: bool) {
        self.original = bypass;
        self.write();
    }

    fn poll(&mut self) {
        self.look();
    }

    fn meters(&mut self) -> Option<MeterSnapshot> {
        let held = self.held.as_mut()?;
        let block = held.mapped.block();
        let calls = block.status().counter(Counter::Calls);
        let active = calls != held.metered;
        held.metered = calls;
        Some(MeterSnapshot::of(&extremes(&block.take_levels()), active))
    }

    fn read_frames(&mut self, into: &mut Vec<Frame>) {
        if let Some(held) = &mut self.held {
            held.frames.read(held.mapped.block(), into);
        }
    }

    fn read_output(&mut self, into: &mut Vec<f32>) {
        into.append(&mut self.samples);
    }

    fn inputs(&self) -> Option<Vec<InputDevice>> {
        let endpoints = self.seen.as_ref()?.endpoints.as_ref().ok()?;
        Some(usable(endpoints))
    }

    fn default_input(&self) -> Option<String> {
        self.seen.as_ref()?.default_input.clone()
    }

    fn delivery(&self) -> Delivery {
        Delivery::Direct
    }

    fn processed(&self) -> Option<InputDevice> {
        let seen = self.seen.as_ref()?;
        let recorded = match seen.installation {
            Installation::Whole(_) | Installation::Unfinished { .. } => seen.recorded.as_ref()?,
            // While a setup is at work it can become another at any moment.
            Installation::Nothing | Installation::Changing | Installation::Unreadable(_) => {
                return None;
            }
        };
        let endpoints = seen.endpoints.as_ref().ok();
        // By the name it has now, if it is there: the user can change it.
        let name = endpoints
            .and_then(|endpoints| microphone(endpoints, &recorded.id))
            .map_or(&recorded.name, |endpoint| &endpoint.name);
        Some(InputDevice {
            id: recorded.id.clone(),
            name: readable(name),
        })
    }

    fn reach(&self) -> Reach {
        self.whole().map_or(Reach::Every, Whole::reach)
    }

    fn wake_with(&mut self, wake: Notify) {
        self.senses.wake_with(wake);
    }

    /// It is the recording that is listened to, which has what comes out of the
    /// effect. What the effect holds back shows on the meter of the microphone
    /// with the next look, and so does everything if the recording is in a
    /// format that is not known, which is taken for silence.
    fn wakes(&self) -> bool {
        self.heard_lately(self.looked_at)
    }

    /// Asked to end, it gives other programs the microphone as it is. If only
    /// the session ends the voice stays processed, also after the next start of
    /// the computer, before this program runs. So nothing is written then, unless
    /// the original was to be heard: the effect would pass that on until it has
    /// missed the beat of this program for seconds. A block that was not open by
    /// then holds what it held before, and the log says so. A window that is
    /// closed with `on_close = "background"` comes through here. Logging off does
    /// not: Windows ends the process, and the original ends with the beat.
    ///
    /// Only a block that is open can be told. While it is still being opened,
    /// or if that failed or it is found spoilt, this waits and tries again, for
    /// `LAST_PATIENCE` at the most. If the block cannot be told by then the
    /// voice stays processed, and the log says so, as it does at once for an
    /// installation that is not whole or has another block. That includes one a
    /// setup is at work on: it keeps the mode there was.
    fn leave(&mut self, why: Leaving) {
        // Nobody looks any more, and the microphone is not to be opened now.
        self.listening = false;
        if why == Leaving::Asked && !self.give_back() {
            let (time, reason) = (LAST_PATIENCE.as_secs(), self.in_the_way());
            let words = format!(
                "Other programs still get the processed voice: the block shared with the effect \
                 could not be written to within {time} seconds ({reason})."
            );
            log::warn!("{words}");
        } else if why == Leaving::Asked && self.out_of_reach() {
            log::warn!(
                "Other programs may still get the processed voice: the installation of the effect \
                 is being changed, damaged, unfinished or of another version, so it could not be \
                 told to stop."
            );
        } else if why == Leaving::SessionEnds && self.held.is_none() && !self.nothing_to_give_back()
        {
            log::warn!(
                "The program ended before it had opened the block shared with the effect: an \
                 effect that is there goes on as it was told before."
            );
        }
        if why == Leaving::SessionEnds && self.original {
            self.original = false;
            let chain = self.control(Mode::Chain);
            if let Some(held) = &self.held {
                held.write_last(|block| block.write_control(&chain));
            }
        }
        self.left = true;
        self.held = None;
        if self.recording.take().is_some() {
            self.senses.record(None);
        }
    }
}

#[cfg(test)]
mod tests;
