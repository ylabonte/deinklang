//! What the processing object does with the audio, free of COM: the part
//! that can be built and tested on any platform.
//!
//! The audio engine hands over blocks of interleaved `f32` samples at the
//! microphone's own rate and channel count and wants as many back. Between
//! "lock" (a stream begins, everything may be allocated) and "unlock" the
//! engine calls [`Core::process`] on its realtime thread, where nothing
//! may allocate, wait or fail.
//!
//! * The voice chain is mono. The first channel is what goes through it,
//!   and the result is written to every channel: an audio interface puts
//!   the microphone on its first input, and a program that takes "the
//!   microphone" from a stereo endpoint should find the voice on both
//!   sides rather than processed on one and raw on the other.
//! * The chain runs at the microphone's own rate if that is one of the
//!   common ones ([`deinklang_dsp::SAMPLE_RATES`]); only its noise
//!   suppression converts to 48 kHz and back for itself. At any other rate
//!   the audio passes untouched and the shared block says so.
//! * Without a shared block (not installed properly, or the audio engine
//!   may not open it), or without settings in it that belong together, the
//!   audio of a stream that begins passes untouched: whatever went wrong,
//!   nobody's voice gets quieter over it. A stream that has settings already
//!   goes on with them. The probe only runs when the block asks for it.
//! * Between the chain and [`Mode::Bypass`] nothing jumps. The stream fades
//!   from the chain's output to each channel's own input, which nothing
//!   delays, and says that it runs the chain until that is over: the audio
//!   engine then goes on taking what the chain still lets out if the
//!   microphone falls silent meanwhile. On the way back the chain starts
//!   anew, and runs unheard until it is ready
//!   ([`VoiceChain::warmup_samples`]). The bypass the chain has itself does
//!   not do for this, because it writes the first channel to all of them. The
//!   probe is a measurement, and comes and goes at once.
//! * To hear the original ([`Control::original`]) is a matter of a moment,
//!   for comparing, with the chain going on unheard: that is the chain's own
//!   bypass, with its fade. It counts only while the service's beat moves,
//!   and a stream that begins waits until it has seen that.
//! * What the calibration needs to know is measured here, on the first
//!   channel in front of the chain and in every mode, because no program
//!   gets to hear the microphone as it is while the object runs.
//! * No sound leaves through the block, only numbers about it: 50 times a
//!   second the power and the peak the calibration needs, and with every block
//!   of audio (usually 100 times a second, and more often where Windows works
//!   with shorter blocks) the meters. These are peak and power before and after
//!   the chain, how likely it is that somebody speaks, and how much each stage
//!   turns down or up. Peaks and powers hold the highest value until they
//!   are read (the likelihood of speech is always the latest), but every
//!   user may read them that often and start them afresh.
//! * What the chain puts out goes to every program that records, and the
//!   settings it runs with come from a file every user of the machine may
//!   write. So the result is checked before it leaves: a block with
//!   anything in it that is not a number is not passed on (the audio goes
//!   through as it came, and the stream counts as failed), and no sample
//!   leaves louder than [`OUTPUT_LIMIT`]. While the chain runs this goes for
//!   the original it is blended with as well.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use deinklang_dsp::calibration::FrameMeter;
use deinklang_dsp::chain::{Insert, taken_in};
use deinklang_dsp::denoise::{self, DenoiseSettings, Denoiser};
use deinklang_dsp::{Meters, Settings, VoiceChain};
use deinklang_windows::block::{Counter, PROBE_GAIN, SERVICE_PATIENCE_S};
use deinklang_windows::{Block, Control, Instance, Mode, State, instance};

/// More channels than any microphone has; a bound for what gets allocated.
pub const MAX_CHANNELS: u32 = 64;

/// More frames than any block of audio has (20 seconds at 48 kHz); a bound
/// for what gets allocated.
pub const MAX_FRAMES: u32 = 1 << 20;

/// The rate the delay is worked out for while no stream runs: the one a
/// microphone most often has.
const USUAL_RATE: u32 = 48_000;

/// The loudest sample the chain is allowed to put out: the bound it holds
/// its own input to, 36 dB over full scale. With the limiter on (as it is
/// unless somebody switches it off) nothing comes near it; without, this
/// is what keeps settings that amplify by a hundred decibels from reaching
/// other programs as numbers they cannot take.
pub const OUTPUT_LIMIT: f32 = deinklang_dsp::chain::INPUT_LIMIT;

/// Time over which the stream fades between the chain and the untouched
/// audio, in a straight line. The chain's own bypass, which "hear the
/// original" goes through, has the same number as the time constant of a
/// curve and so takes about three times as long.
const FADE_S: f32 = 0.02;

/// A format of uncompressed audio, as the audio engine describes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    /// IEEE float samples (as opposed to integers).
    pub float: bool,
    pub bytes_per_sample: u32,
    pub valid_bits: u32,
    pub channels: u32,
    /// Frames per second.
    pub rate: f32,
}

impl Format {
    /// Whether the object can work on this format: 32-bit float, which is
    /// what the audio engine uses between effects, at any sensible channel
    /// count and rate.
    pub fn supported(&self) -> bool {
        self.float
            && self.bytes_per_sample == 4
            && self.valid_bits == 32
            && (1..=MAX_CHANNELS).contains(&self.channels)
            && (8_000.0..=384_000.0).contains(&self.rate)
            && self.rate.fract() == 0.0
    }

    /// Whether audio in this format can leave as `other` without being
    /// converted, which the object does not do.
    pub fn same_shape(&self, other: &Self) -> bool {
        self.channels == other.channels && self.rate == other.rate
    }
}

/// What the object answers when the audio engine asks whether it takes a
/// format on one of its sides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FormatAnswer {
    /// Yes, as it is.
    Accepted,
    /// No, but the format of its other side, which this one has to match.
    Opposite,
    /// No, but this one: 32-bit float in the same shape.
    Suggested(Format),
    /// No, and nothing close to it either.
    Refused,
}

/// Decides the answer to "do you take `requested`?".
///
/// `requested` is `None` if the format cannot be read as uncompressed
/// audio. `opposite` is the format the engine has settled on for the
/// object's other side, if it has: `None` if not, `Some(None)` if it has
/// but that one cannot be read.
///
/// The object does not convert, so with a format on the other side only
/// that very format will do, and only if the object can work on it: an
/// answer of "yes" here must hold when the stream starts with the pair.
/// Without one, a format the object does not work on is answered with the
/// closest one it does, as the interface provides for (Learn,
/// "IAudioProcessingObject::IsInputFormatSupported").
pub fn format_answer(
    requested: Option<&Format>,
    opposite: Option<Option<&Format>>,
) -> FormatAnswer {
    match opposite {
        Some(other) => match other.filter(|other| other.supported()) {
            None => FormatAnswer::Refused,
            Some(other) => match requested {
                Some(requested) if requested.supported() && requested.same_shape(other) => {
                    FormatAnswer::Accepted
                }
                _ => FormatAnswer::Opposite,
            },
        },
        None => match requested {
            Some(requested) if requested.supported() => FormatAnswer::Accepted,
            Some(requested) => {
                let float = Format {
                    float: true,
                    bytes_per_sample: 4,
                    valid_bits: 32,
                    ..*requested
                };
                if float.supported() {
                    FormatAnswer::Suggested(float)
                } else {
                    FormatAnswer::Refused
                }
            }
            None => FormatAnswer::Refused,
        },
    }
}

/// Why a stream cannot start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockError {
    /// A stream is running already.
    AlreadyLocked,
    /// Not a format the object works on.
    Format,
    /// No frames in a block, or more than [`MAX_FRAMES`].
    FrameCount,
    OutOfMemory,
}

thread_local! {
    /// Whether this thread has run the noise suppression before. The
    /// library behind it sets up its Fourier transform once per thread,
    /// on the first frame, and that allocates.
    static WARM: Cell<bool> = const { Cell::new(false) };
}

/// Switches denormal numbers off on the processor for as long as it lives.
/// Filters that ring out towards zero produce them, and arithmetic on them
/// is many times slower: enough to miss a deadline in a silent room.
struct NoDenormals {
    #[cfg(target_arch = "x86_64")]
    saved: u32,
}

impl NoDenormals {
    /// "Flush to zero" (bit 15) and "denormals are zero" (bit 6) of the
    /// MXCSR register (Intel SDM volume 1, 10.2.3).
    #[cfg(target_arch = "x86_64")]
    const FLUSH: u32 = 0x8040;

    #[cfg(target_arch = "x86_64")]
    fn new() -> Self {
        let mut saved = 0_u32;
        // SAFETY: both instructions only read or write the four bytes
        // their operand points at. The two bits change the results of
        // operations on denormals alone, which nothing here relies on, and
        // `drop` puts the caller's value back.
        unsafe {
            std::arch::asm!(
                "stmxcsr dword ptr [{}]",
                in(reg) &raw mut saved,
                options(nostack, preserves_flags)
            );
            let flushing = saved | Self::FLUSH;
            std::arch::asm!(
                "ldmxcsr dword ptr [{}]",
                in(reg) &raw const flushing,
                options(nostack, preserves_flags, readonly)
            );
        }
        Self { saved }
    }

    /// Other processors keep their setting. (On ARM the audio engine's
    /// threads are expected to run with flushing on already.)
    #[cfg(not(target_arch = "x86_64"))]
    fn new() -> Self {
        Self {}
    }
}

impl Drop for NoDenormals {
    fn drop(&mut self) {
        // SAFETY: as in `new`; restores what was read there.
        #[cfg(target_arch = "x86_64")]
        unsafe {
            std::arch::asm!(
                "ldmxcsr dword ptr [{}]",
                in(reg) &raw const self.saved,
                options(nostack, preserves_flags, readonly)
            );
        }
    }
}

/// Whether the service is there, by its beat in the shared block.
///
/// The wish to hear the original must not outlive whoever would take it back:
/// after a crash, or at the end of the session, everybody would go on hearing
/// the untreated voice with no window to say so. So it counts only while the
/// beat moves.
///
/// The time is that of the stream's own audio, the only clock there is on the
/// realtime thread.
struct Service {
    beat: u32,
    /// Frames since the beat was last seen to move, and how many are too
    /// many.
    still_for: u32,
    patience: u32,
}

impl Service {
    /// For a stream that begins with the beat at `beat`. Until that moves the
    /// service counts as gone: the wish may be one a crash has left behind,
    /// and every new recording would begin with some seconds of the original.
    /// The price is that a recording which begins while the original is
    /// wanted has the chain for up to a second.
    fn new(beat: u32, rate: u32) -> Self {
        let patience = rate * SERVICE_PATIENCE_S;
        Self {
            beat,
            still_for: patience,
            patience,
        }
    }

    /// Whether it is there at the beginning of a block of `frames` frames.
    fn is_there(&mut self, beat: u32, frames: u32) -> bool {
        if beat != self.beat {
            self.beat = beat;
            self.still_for = 0;
        }
        let there = self.still_for < self.patience;
        self.still_for = self.still_for.saturating_add(frames);
        there
    }
}

/// What exists between lock and unlock.
struct Stream<'m> {
    /// The shared block there was when the stream began, if there was one.
    /// One that is found later is not for this stream.
    block: Option<Block<'m>>,
    /// This stream in that block.
    instance: Option<Instance<'m>>,
    /// Measures the first channel as it comes in.
    meter: FrameMeter,
    channels: usize,
    max_frames: usize,
    /// The chain, where the rate allows it.
    chain: Option<VoiceChain>,
    /// The chain's way into and out of the audio. While it is out the chain
    /// does not run.
    path: Insert,
    service: Service,
    /// A noise suppression that is never heard, at the rate of its network:
    /// one frame through it makes a thread ready for the real one (see
    /// [`WARM`]).
    warmup: Option<Denoiser>,
    /// The first channel of a block, and what the chain made of it.
    input: Vec<f32>,
    output: Vec<f32>,
    control: Control,
    /// The sequence number of `control` in the shared block.
    sequence: Option<u32>,
    /// The processing failed; pass the audio through from now on.
    faulted: bool,
    /// For the tests: fail in the next block, by a panic or by a result
    /// that is not a number.
    #[cfg(test)]
    fail_next: bool,
    #[cfg(test)]
    spoil_next: bool,
}

/// What the object does without any settings: nothing.
fn without_settings() -> Control {
    Control {
        mode: Mode::Bypass,
        original: false,
        settings: Settings::default(),
    }
}

impl Stream<'_> {
    fn apply(&mut self, control: Control) {
        self.control = control;
        if let Some(chain) = &mut self.chain {
            // Does not allocate, and filters keep their state.
            chain.set_settings(&control.settings);
        }
    }

    /// Measures what comes in, for the calibration.
    fn measure(&mut self, buffer: &[f32]) {
        let Some(instance) = &self.instance else {
            return;
        };
        for sample in buffer.iter().step_by(self.channels) {
            if let Some(frame) = self.meter.push(*sample) {
                instance.measured(&frame);
            }
        }
    }

    /// Says how loud a block is that leaves `gain` times as loud as it came.
    fn publish(&self, buffer: &[f32], gain: f32) {
        let Some(instance) = &self.instance else {
            return;
        };
        let first_channel = buffer.iter().step_by(self.channels);
        let frames = first_channel.len().max(1) as f32;
        let (peak, energy) = first_channel.fold((0.0_f32, 0.0_f32), |(peak, energy), x| {
            (peak.max(x.abs()), energy + x * x)
        });
        let power = energy / frames;
        instance.publish(&Meters {
            input_peak: peak,
            input_power: power,
            output_peak: peak * gain,
            output_power: power * gain * gain,
            ..Meters::default()
        });
    }

    /// Whether the original is to be heard in the next `frames` frames.
    fn hear_original(&mut self, frames: u32) {
        let there = self
            .block
            .is_some_and(|block| self.service.is_there(block.service_beat(), frames));
        if let Some(chain) = &mut self.chain {
            chain.set_bypass(self.control.original && there);
        }
    }

    /// Processes one block in place and says what it did.
    fn run(&mut self, buffer: &mut [f32]) -> State {
        if let Some(warmup) = &mut self.warmup
            && !WARM.get()
        {
            // One frame of the network: half its delay.
            for _ in 0..denoise::latency_samples(denoise::SAMPLE_RATE) / 2 {
                warmup.process(0.0);
            }
            WARM.set(true);
        }
        #[cfg(test)]
        if std::mem::take(&mut self.fail_next) {
            panic!("a failure for the test");
        }

        match (self.control.mode, &mut self.chain) {
            (Mode::Probe, _) => {
                // Nothing of the chain is to be in what is measured.
                self.path.set(false);
                self.path.settle();
                self.publish(buffer, PROBE_GAIN);
                for sample in buffer.iter_mut() {
                    *sample *= PROBE_GAIN;
                }
                return State::Probe;
            }
            (Mode::Chain, None) => {
                self.publish(buffer, 1.0);
                return State::WrongRate;
            }
            (Mode::Chain, Some(chain)) => {
                if self.path.set(true) {
                    chain.restart();
                }
            }
            (Mode::Bypass, _) => {
                self.path.set(false);
            }
        }
        if self.path.active() {
            self.run_chain(buffer)
        } else {
            self.publish(buffer, 1.0);
            State::Bypassed
        }
    }

    /// Puts one block through the chain, and blends what comes out with what
    /// came in as far as the chain is on its way in or out.
    fn run_chain(&mut self, buffer: &mut [f32]) -> State {
        let Some(chain) = &mut self.chain else {
            return State::WrongRate;
        };
        // A block is never longer than announced at lock; if one is, it goes
        // through in pieces.
        for frames in buffer.chunks_mut(self.max_frames * self.channels) {
            let count = frames.len() / self.channels;
            let input = &mut self.input[..count];
            let output = &mut self.output[..count];
            for (mono, frame) in input.iter_mut().zip(frames.chunks(self.channels)) {
                *mono = frame[0];
            }
            let mut meters = chain.process(input, output);
            #[cfg(test)]
            if std::mem::take(&mut self.spoil_next) {
                output[count / 2] = f32::NAN;
            }
            // Not a number anywhere: the chain's state is beyond repair, and
            // nothing of this block is passed on. The frames still hold what
            // came in.
            if !output.iter().all(|sample| sample.is_finite()) {
                return State::Faulted;
            }
            // The meters show what leaves, and that need not be what the
            // chain has made.
            let (mut peak, mut energy) = (0.0_f32, 0.0_f32);
            for (mono, frame) in output.iter().zip(frames.chunks_mut(self.channels)) {
                let processed = mono.clamp(-OUTPUT_LIMIT, OUTPUT_LIMIT);
                self.path.advance();
                for sample in frame.iter_mut() {
                    *sample = self.path.blended(taken_in(*sample), processed);
                }
                peak = peak.max(frame[0].abs());
                energy += frame[0] * frame[0];
            }
            if let Some(instance) = &self.instance {
                meters.output_peak = peak;
                meters.output_power = energy / count as f32;
                instance.publish(&meters);
            }
        }
        State::Chain
    }
}

/// The state of one processing object.
pub struct Core<'m> {
    block: Option<Block<'m>>,
    stream: Option<Stream<'m>>,
}

impl<'m> Core<'m> {
    /// `block` is the shared block, if there is one to report to and take
    /// settings from.
    pub fn new(block: Option<Block<'m>>) -> Self {
        Self {
            block,
            stream: None,
        }
    }

    pub fn is_locked(&self) -> bool {
        self.stream.is_some()
    }

    /// Whether it is the moment to look for the shared block again: there is
    /// none, and no stream runs that began without it and goes on so.
    pub fn needs_block(&self) -> bool {
        self.block.is_none() && self.stream.is_none()
    }

    /// Hands in the shared block that was missing before, for the streams
    /// that begin from now on. One that runs goes on without it.
    pub fn connect(&mut self, block: Block<'m>) {
        self.block = Some(block);
    }

    /// A stream begins. Everything it will need is allocated here.
    /// `process` is the id of the process this runs in, for the report.
    pub fn lock(
        &mut self,
        format: &Format,
        max_frames: u32,
        process: u32,
    ) -> Result<(), LockError> {
        if self.stream.is_some() {
            return Err(LockError::AlreadyLocked);
        }
        if !format.supported() {
            return Err(LockError::Format);
        }
        if max_frames == 0 || max_frames > MAX_FRAMES {
            return Err(LockError::FrameCount);
        }
        let frames = max_frames as usize;
        let scratch = || -> Result<Vec<f32>, LockError> {
            let mut samples = Vec::new();
            samples
                .try_reserve_exact(frames)
                .map_err(|_| LockError::OutOfMemory)?;
            samples.resize(frames, 0.0);
            Ok(samples)
        };

        let read = self.block.and_then(|block| block.read_control());
        let control = read.map_or_else(without_settings, |(_, control)| control);
        let chain = deinklang_dsp::supports(format.rate)
            .then(|| VoiceChain::new(format.rate, &control.settings));
        // A stream that begins with the chain has it from the first sample:
        // there is nothing yet that could jump, and nothing old in it.
        let path = Insert::new(
            chain.is_some() && control.mode == Mode::Chain,
            chain.as_ref().map_or(0, VoiceChain::warmup_samples),
            FADE_S,
            format.rate,
        );
        let beat = self.block.map_or(0, |block| block.service_beat());
        let mut stream = Stream {
            block: self.block,
            instance: None,
            meter: FrameMeter::new(format.rate),
            channels: format.channels as usize,
            max_frames: frames,
            warmup: chain
                .as_ref()
                .and_then(|_| Denoiser::new(denoise::SAMPLE_RATE, &DenoiseSettings::default())),
            chain,
            path,
            service: Service::new(beat, format.rate as u32),
            input: scratch()?,
            output: scratch()?,
            control,
            sequence: read.map(|(sequence, _)| sequence),
            faulted: false,
            #[cfg(test)]
            fail_next: false,
            #[cfg(test)]
            spoil_next: false,
        };
        // Last, when nothing can go wrong any more.
        stream.instance = self.block.map(|block| {
            let told = instance::Stream {
                process,
                rate: format.rate as u32,
                channels: format.channels,
                max_frames,
            };
            Instance::join(block, told)
        });
        self.stream = Some(stream);
        Ok(())
    }

    /// The stream ends. Returns whether there was one.
    pub fn unlock(&mut self) -> bool {
        self.stream.take().is_some()
    }

    /// Processes one block of interleaved samples in place. Realtime: does
    /// not allocate (after the first block on a thread, see `WARM`) and
    /// does not wait. A panic inside, or a result that is not a number,
    /// ends the processing for this stream: from then on the audio passes
    /// through as it comes, and the shared block says so. (What neither
    /// can catch is a failure that ends the process, which is why the
    /// chain keeps numbers it cannot compute with out of its stages.)
    ///
    /// Returns what was done with the block, or `None` outside a stream.
    pub fn process(&mut self, buffer: &mut [f32]) -> Option<State> {
        let stream = self.stream.as_mut()?;
        let block = stream.block;
        let whole_frames = buffer.len() - buffer.len() % stream.channels;
        let buffer = &mut buffer[..whole_frames];
        let frames = (whole_frames / stream.channels) as u32;

        // New settings, if the tools wrote some and are done writing.
        if let Some(block) = block
            && stream.sequence != Some(block.sequence())
        {
            let read = block.read_control();
            // If there is nothing whole the old number counts no longer: the
            // block may have been wiped, and its numbers begin anew then.
            stream.sequence = read.map(|(sequence, _)| sequence);
            if let Some((_, control)) = read {
                stream.apply(control);
            }
        }
        stream.hear_original(frames);

        let _no_denormals = NoDenormals::new();
        if let Some(instance) = &mut stream.instance {
            instance.begin(frames);
        }
        stream.measure(buffer);
        let state = if stream.faulted {
            State::Faulted
        } else {
            // A panic must not leave this function: it would cross into
            // the audio engine and end it, and all sound with it.
            let state =
                catch_unwind(AssertUnwindSafe(|| stream.run(buffer))).unwrap_or(State::Faulted);
            if state == State::Faulted {
                stream.faulted = true;
                if let Some(block) = block {
                    block.count(Counter::Faults);
                }
            }
            state
        };
        if let Some(instance) = &mut stream.instance {
            instance.finish(frames, state);
        }
        Some(state)
    }
}

/// The delay the object adds with the settings in `block`, in units of 100
/// nanoseconds, for a stream at `rate` frames per second (0 if there is no
/// stream yet).
pub fn latency(block: Option<Block>, rate: u32) -> i64 {
    let rate = if rate == 0 { USUAL_RATE } else { rate };
    match block.and_then(|block| block.read_control()) {
        Some((_, control))
            if control.mode == Mode::Chain && deinklang_dsp::supports(rate as f32) =>
        {
            let frames = control.settings.latency_samples(rate as f32) as i64;
            frames * 10_000_000 / i64::from(rate)
        }
        // Probe and bypass do not delay, and at a rate the chain does not
        // work at the audio passes straight through.
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deinklang_dsp::{Calibration, Macros};
    use deinklang_windows::block::{FrameReader, zeroed};
    use deinklang_windows::wire;

    const STEREO_48K: Format = Format {
        float: true,
        bytes_per_sample: 4,
        valid_bits: 32,
        channels: 2,
        rate: 48_000.0,
    };

    fn block(mode: Mode) -> Block<'static> {
        Block::in_memory(&Control {
            mode,
            original: false,
            settings: Macros::default().to_settings(&Calibration::default()),
        })
    }

    fn locked<'m>(block: Option<Block<'m>>, format: &Format, max_frames: u32) -> Core<'m> {
        let mut core = Core::new(block);
        core.lock(format, max_frames, 77).unwrap();
        core
    }

    /// A sine on the first channel and something else on the second.
    fn stereo_tone(frames: usize, amplitude: f32) -> Vec<f32> {
        (0..frames)
            .flat_map(|n| {
                let phase = n as f32 * 440.0 * std::f32::consts::TAU / 48_000.0;
                [amplitude * phase.sin(), 0.123]
            })
            .collect()
    }

    #[test]
    fn probe_mode_turns_every_sample_down_by_twelve_decibels() {
        let block = block(Mode::Probe);
        let mut core = locked(Some(block), &STEREO_48K, 480);
        let input = stereo_tone(480, 0.5);
        let mut buffer = input.clone();
        core.process(&mut buffer);
        for (out, original) in buffer.iter().zip(&input) {
            assert_eq!(*out, original * PROBE_GAIN);
        }

        let status = block.status();
        assert_eq!(status.state, State::Probe);
        assert_eq!(status.counter(Counter::Calls), 1);
        assert_eq!(status.counter(Counter::Frames), 480);
        assert_eq!(status.counter(Counter::Locked), 1);
        assert_eq!(
            (
                status.process,
                status.rate,
                status.channels,
                status.max_frames
            ),
            (77, 48_000, 2, 480)
        );
        let levels = block.take_levels();
        assert!((levels.input_peak - 0.5).abs() < 1e-3);
        assert!((levels.output_peak - 0.5 * PROBE_GAIN).abs() < 1e-3);
        // Of a sine: half the square of its peak.
        assert!((levels.input_power - 0.125).abs() < 0.01);
        assert!((levels.output_power - 0.125 * PROBE_GAIN * PROBE_GAIN).abs() < 1e-3);
    }

    #[test]
    fn without_a_shared_block_the_audio_passes_untouched() {
        let mut core = locked(None, &STEREO_48K, 480);
        let input = stereo_tone(480, 0.8);
        let mut buffer = input.clone();
        assert_eq!(core.process(&mut buffer), Some(State::Bypassed));
        assert_eq!(buffer, input);

        // It comes to be there, and is not looked for before the stream has
        // ended. If it is handed in all the same, the stream has no entry in
        // it, and goes on as it began, also if the engine starts it once more.
        assert!(!core.needs_block());
        let block = block(Mode::Probe);
        core.connect(block);
        let again = core.lock(&STEREO_48K, 480, 77);
        assert_eq!(again, Err(LockError::AlreadyLocked));
        assert_eq!(core.process(&mut buffer), Some(State::Bypassed));
        assert_eq!(buffer, input);
        assert_eq!(block.status().counter(Counter::Locked), 0);

        // The next stream works with it.
        assert!(core.unlock());
        core.lock(&STEREO_48K, 480, 77).unwrap();
        assert_eq!(core.process(&mut buffer), Some(State::Probe));
        assert_eq!(buffer[2], input[2] * PROBE_GAIN);
        assert_eq!(block.status().counter(Counter::Locked), 1);
    }

    #[test]
    fn a_block_whose_settings_make_no_sense_leaves_the_audio_alone() {
        // Every word says something else, and none of it anything.
        for rubbish in [u32::MAX, 0x7FC0_0000, 0xDEAD_BEEF, 0] {
            let words = zeroed();
            let block = Block::format(
                &words,
                &Control {
                    mode: Mode::Probe,
                    original: false,
                    settings: Settings::default(),
                },
            );
            let mut core = locked(Some(block), &STEREO_48K, 480);
            for word in words.iter() {
                word.store(rubbish, std::sync::atomic::Ordering::Relaxed);
            }
            let input = stereo_tone(480, 0.8);
            // A stream that runs keeps the settings it has.
            for _ in 0..100 {
                let mut buffer = input.clone();
                assert_eq!(core.process(&mut buffer), Some(State::Probe));
            }
            assert!(core.unlock());
            // One that begins with it has none, and so has one that is given
            // a mode nobody defined.
            let mut core = locked(Some(block), &STEREO_48K, 480);
            for _ in 0..2 {
                let mut buffer = input.clone();
                assert_eq!(core.process(&mut buffer), Some(State::Bypassed));
                assert_eq!(buffer, input, "{rubbish:x}");
                assert!(block.write_words(rubbish.max(3), rubbish, &[rubbish; wire::WORDS]));
            }
        }
    }

    #[test]
    fn the_calibration_gets_the_first_channel_as_it_came_in_every_mode() {
        let tone = stereo_tone(48_000, 0.5);
        let expected: Vec<_> = {
            let mono: Vec<f32> = tone.iter().copied().step_by(2).collect();
            FrameMeter::new(48_000.0).frames(&mono).collect()
        };
        for mode in Mode::ALL {
            let block = block(mode);
            let mut core = locked(Some(block), &STEREO_48K, 480);
            let mut reader = FrameReader::new(block);
            let mut frames = Vec::new();
            // Blocks that line up with nothing.
            for (at, chunk) in tone.clone().chunks_mut(2 * 441).enumerate() {
                if at == 60 {
                    // The processing fails, and measuring goes on.
                    core.stream.as_mut().unwrap().fail_next = true;
                }
                core.process(chunk);
                reader.read(block, &mut frames);
            }
            assert_eq!(block.status().counter(Counter::Faults), 1);
            assert_eq!(frames, expected, "{mode:?}");
        }
    }

    #[test]
    fn a_failure_behind_one_program_is_seen_while_the_other_goes_on() {
        let block = block(Mode::Chain);
        let mut window = locked(Some(block), &STEREO_48K, 480);
        let mut voice_chat = locked(Some(block), &STEREO_48K, 480);
        let before = block.status();
        for round in 0..100 {
            if round == 50 {
                voice_chat.stream.as_mut().unwrap().fail_next = true;
            }
            window.process(&mut stereo_tone(480, 0.5));
            voice_chat.process(&mut stereo_tone(480, 0.25));
        }
        let status = block.status();
        assert_eq!(status.state, State::Chain, "that of the one that reports");
        let states: Vec<State> = status
            .running_since(&before)
            .map(|entry| entry.state)
            .collect();
        assert_eq!(states, [State::Chain, State::Faulted]);
        // The object goes without an end of the stream: that is one too.
        drop(voice_chat);
        assert_eq!(block.status().counter(Counter::Unlocked), 1);
        assert_eq!(block.status().entries.iter().flatten().count(), 1);
    }

    #[test]
    fn bypass_leaves_the_audio_alone() {
        let block = block(Mode::Bypass);
        let mut core = locked(Some(block), &STEREO_48K, 480);
        let input = stereo_tone(480, 0.5);
        let mut buffer = input.clone();
        core.process(&mut buffer);
        assert_eq!(buffer, input);
        assert_eq!(block.status().state, State::Bypassed);
        assert!((block.take_levels().output_peak - 0.5).abs() < 1e-3);
    }

    #[test]
    fn the_chain_processes_the_first_channel_onto_all_of_them() {
        let block = block(Mode::Chain);
        let mut core = locked(Some(block), &STEREO_48K, 480);
        let input = stereo_tone(48_000, 0.2);
        let mut buffer = input.clone();
        for chunk in buffer.chunks_mut(960) {
            core.process(chunk);
        }
        assert_ne!(buffer, input);
        // Both channels carry the processed first channel.
        assert!(buffer.chunks(2).all(|frame| frame[0] == frame[1]));
        // And there is a signal: the tone made it through.
        let peak = buffer[48_000..].iter().fold(0.0_f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.001, "{peak}");

        let status = block.status();
        assert_eq!(status.state, State::Chain);
        assert_eq!(status.counter(Counter::Calls), 100);
        assert_eq!(status.counter(Counter::Frames), 48_000);
        assert!(block.take_levels().input_peak > 0.19);
    }

    #[test]
    fn a_loud_signal_stays_under_the_limiter_s_ceiling() {
        // Without the noise suppression, which would take a steady tone
        // for noise, and with a gain that drives the tone into the limiter.
        let settings = Macros {
            denoise: 0.0,
            ..Macros::default()
        }
        .to_settings(&Calibration {
            input_gain_db: 12.0,
            ..Calibration::default()
        });
        let ceiling = deinklang_dsp::util::db_to_lin(settings.limiter.ceiling_db);
        let block = Block::in_memory(&Control {
            mode: Mode::Chain,
            original: false,
            settings,
        });
        let mut core = locked(Some(block), &STEREO_48K, 480);
        let mut buffer = stereo_tone(48_000, 1.0);
        for chunk in buffer.chunks_mut(960) {
            core.process(chunk);
        }
        let peak = buffer.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
        assert!(peak <= ceiling, "{peak} > {ceiling}");
        assert!(peak > ceiling / 2.0, "{peak}");
    }

    #[test]
    fn the_chain_runs_at_the_rate_the_microphone_has() {
        for rate in deinklang_dsp::SAMPLE_RATES {
            let block = block(Mode::Chain);
            let format = Format {
                rate: rate as f32,
                ..STEREO_48K
            };
            // Ten milliseconds to a block, as the audio engine does it.
            let frames = rate as usize / 100;
            let mut core = locked(Some(block), &format, frames as u32);
            let second: Vec<f32> = (0..rate as usize)
                .flat_map(|n| {
                    let phase = n as f32 * 440.0 * std::f32::consts::TAU / rate as f32;
                    [0.2 * phase.sin(), 0.123]
                })
                .collect();
            let mut buffer = [second.clone(), second.clone()].concat();
            for chunk in buffer.chunks_mut(2 * frames) {
                assert_eq!(core.process(chunk), Some(State::Chain), "{rate} Hz");
            }
            // Both channels carry the processed first channel, and the
            // tone made it through.
            assert!(buffer.chunks(2).all(|frame| frame[0] == frame[1]));
            let processed = &buffer[2 * rate as usize..];
            assert_ne!(processed, second, "{rate} Hz");
            let peak = processed.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
            assert!(peak > 0.001, "{rate} Hz: {peak}");

            let status = block.status();
            assert_eq!(status.state, State::Chain);
            assert_eq!(status.rate, rate);
            assert_eq!(status.counter(Counter::Faults), 0);

            // And it is a chain for this rate: with nothing on but the low
            // cut, set to the frequency of the tone, 3 dB of it are gone.
            let mut settings = Settings::default();
            for stage in deinklang_dsp::Stage::ALL {
                settings.set_stage_enabled(stage, false);
            }
            settings.highpass.enabled = true;
            settings.highpass.freq_hz = 440.0;
            assert!(block.write_control(&Control {
                mode: Mode::Chain,
                original: false,
                settings,
            }));
            let mut buffer = [second.clone(), second.clone()].concat();
            for chunk in buffer.chunks_mut(2 * frames) {
                core.process(chunk);
            }
            let power = |samples: &[f32]| samples.iter().step_by(2).map(|x| x * x).sum::<f32>();
            let gain = 10.0 * (power(&buffer[2 * rate as usize..]) / power(&second)).log10();
            assert!((gain + 3.0).abs() < 0.2, "{rate} Hz: {gain} dB");
        }
    }

    #[test]
    fn at_a_rate_the_chain_does_not_work_at_the_audio_passes_and_the_block_says_so() {
        let block = block(Mode::Chain);
        let odd = Format {
            rate: 50_000.0,
            ..STEREO_48K
        };
        assert!(odd.supported());
        assert!(!deinklang_dsp::supports(odd.rate));
        let mut core = locked(Some(block), &odd, 500);
        let input = stereo_tone(500, 0.5);
        let mut buffer = input.clone();
        core.process(&mut buffer);
        assert_eq!(buffer, input);
        assert!((block.take_levels().output_peak - 0.5).abs() < 1e-3);
        assert_eq!(block.status().state, State::WrongRate);
        assert_eq!(block.status().rate, 50_000);

        // Nobody asks for the chain any more: nothing is wrong then, and the
        // stream does not go on complaining about its rate.
        assert!(block.write_control(&Control {
            mode: Mode::Bypass,
            original: false,
            settings: Settings::default(),
        }));
        core.process(&mut buffer);
        assert_eq!(buffer, input);
        assert_eq!(block.status().state, State::Bypassed);

        // The probe needs no particular rate.
        assert!(block.write_control(&Control {
            mode: Mode::Probe,
            original: false,
            settings: Settings::default(),
        }));
        core.process(&mut buffer);
        assert_eq!(buffer[0], input[0] * PROBE_GAIN);
        assert_eq!(block.status().state, State::Probe);
    }

    #[test]
    fn new_settings_take_effect_with_the_next_block() {
        let block = block(Mode::Probe);
        let mut core = locked(Some(block), &STEREO_48K, 480);
        let mut buffer = vec![0.5; 960];
        core.process(&mut buffer);
        assert_eq!(buffer[0], 0.5 * PROBE_GAIN);

        let mut control = block.read_control().unwrap().1;
        control.mode = Mode::Bypass;
        assert!(block.write_control(&control));
        let mut buffer = vec![0.5; 960];
        core.process(&mut buffer);
        assert_eq!(buffer[0], 0.5);

        // Into the chain, with settings that do nothing but a gain.
        let mut plain = Settings::default();
        for stage in deinklang_dsp::Stage::ALL {
            plain.set_stage_enabled(stage, false);
        }
        plain.output_gain_db = -6.0;
        assert!(block.write_control(&Control {
            mode: Mode::Chain,
            original: false,
            settings: plain,
        }));
        let mut buffer = vec![0.5; 96_000];
        for chunk in buffer.chunks_mut(960) {
            core.process(chunk);
        }
        // The gain glides to its target; by the end it is there.
        let last = buffer[buffer.len() - 1];
        assert!((last - 0.5 * 0.501_187).abs() < 1e-3, "{last}");
    }

    #[test]
    fn settings_that_are_being_written_do_not_count_until_they_are_whole() {
        let words = zeroed();
        let bypass = Control {
            mode: Mode::Bypass,
            original: false,
            settings: Settings::default(),
        };
        let block = Block::format(&words, &bypass);
        let mut core = locked(Some(block), &STEREO_48K, 480);
        // A writer at work: the mode is in a set that is not in force.
        words[864].store(1, std::sync::atomic::Ordering::SeqCst);
        let mut buffer = vec![0.5; 960];
        core.process(&mut buffer);
        assert_eq!(buffer[0], 0.5, "still the settings from before");

        assert!(block.write_control(&Control {
            mode: Mode::Probe,
            ..bypass
        }));
        core.process(&mut buffer);
        assert_eq!(buffer[0], 0.5 * PROBE_GAIN);
    }

    #[test]
    fn a_stream_notices_a_block_that_was_wiped_and_made_anew() {
        let words = zeroed();
        let control = |mode| Control {
            mode,
            original: false,
            settings: Settings::default(),
        };
        let block = Block::format(&words, &control(Mode::Bypass));
        assert!(block.write_control(&control(Mode::Probe)));
        let mut core = locked(Some(block), &STEREO_48K, 480);
        let number = block.sequence();
        for word in words.iter() {
            word.store(0, std::sync::atomic::Ordering::SeqCst);
        }
        let mut buffer = vec![0.5; 960];
        assert_eq!(core.process(&mut buffer), Some(State::Probe));

        // As `mode` does it, which comes to the same number.
        let block = Block::format(&words, &control(Mode::Bypass));
        assert!(block.write_control(&control(Mode::Bypass)));
        assert_eq!(block.sequence(), number);
        assert_eq!(core.process(&mut buffer), Some(State::Bypassed));
    }

    #[test]
    fn a_block_longer_than_announced_is_still_processed_whole() {
        let block = block(Mode::Chain);
        let mono = Format {
            channels: 1,
            ..STEREO_48K
        };
        let mut core = locked(Some(block), &mono, 100);
        let mut plain = Settings::default();
        for stage in deinklang_dsp::Stage::ALL {
            plain.set_stage_enabled(stage, false);
        }
        assert!(block.write_control(&Control {
            mode: Mode::Chain,
            original: false,
            settings: plain,
        }));
        let mut buffer = vec![0.25; 48_000];
        core.process(&mut buffer);
        // The transparent chain only shifts phases; the end is steady.
        assert!((buffer[47_999] - 0.25).abs() < 1e-3, "{}", buffer[47_999]);
        assert!((buffer[24_050] - 0.25).abs() < 1e-3, "{}", buffer[24_050]);
        assert_eq!(block.status().counter(Counter::Frames), 48_000);
    }

    #[test]
    fn samples_that_do_not_make_a_frame_are_left_alone() {
        let block = block(Mode::Probe);
        let mut core = locked(Some(block), &STEREO_48K, 480);
        let mut buffer = vec![1.0; 5];
        core.process(&mut buffer);
        assert_eq!(buffer[..4], [PROBE_GAIN; 4]);
        assert_eq!(buffer[4], 1.0);
        assert_eq!(block.status().counter(Counter::Frames), 2);
    }

    #[test]
    fn a_failure_inside_the_processing_lets_the_audio_pass_from_then_on() {
        let block = block(Mode::Probe);
        let mut core = locked(Some(block), &STEREO_48K, 480);
        core.stream.as_mut().unwrap().fail_next = true;
        let mut buffer = vec![0.5; 960];
        core.process(&mut buffer);
        assert!(buffer.iter().all(|&sample| sample == 0.5));
        assert_eq!(block.status().state, State::Faulted);
        assert_eq!(block.status().counter(Counter::Faults), 1);

        // No second attempt in this stream.
        core.process(&mut buffer);
        assert!(buffer.iter().all(|&sample| sample == 0.5));
        assert_eq!(block.status().counter(Counter::Faults), 1);
        assert_eq!(block.status().counter(Counter::Calls), 2);

        // The next stream starts afresh.
        assert!(core.unlock());
        core.lock(&STEREO_48K, 480, 77).unwrap();
        core.process(&mut buffer);
        assert_eq!(buffer[0], 0.5 * PROBE_GAIN);
    }

    /// Noise in ±`amplitude` on every channel.
    fn noise(samples: usize, amplitude: f32, seed: &mut u32) -> Vec<f32> {
        (0..samples)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((*seed >> 8) as f32 / (1 << 23) as f32 - 1.0) * amplitude
            })
            .collect()
    }

    #[test]
    fn a_result_that_is_not_a_number_is_not_passed_on() {
        let block = block(Mode::Chain);
        let mut core = locked(Some(block), &STEREO_48K, 480);
        let mut seed = 3;
        let mut buffer = noise(960, 0.3, &mut seed);
        assert_eq!(core.process(&mut buffer), Some(State::Chain));

        core.stream.as_mut().unwrap().spoil_next = true;
        let input = noise(960, 0.3, &mut seed);
        let mut buffer = input.clone();
        assert_eq!(core.process(&mut buffer), Some(State::Faulted));
        assert_eq!(buffer, input, "the block passes as it came");
        assert_eq!(block.status().state, State::Faulted);
        assert_eq!(block.status().counter(Counter::Faults), 1);

        // The chain is not asked again in this stream.
        let mut buffer = input.clone();
        assert_eq!(core.process(&mut buffer), Some(State::Faulted));
        assert_eq!(buffer, input);
        assert_eq!(block.status().counter(Counter::Faults), 1);

        // The next stream has a chain of its own.
        assert!(core.unlock());
        core.lock(&STEREO_48K, 480, 77).unwrap();
        let mut buffer = input.clone();
        assert_eq!(core.process(&mut buffer), Some(State::Chain));
        assert_ne!(buffer, input);
    }

    #[test]
    fn samples_no_microphone_delivers_do_not_break_the_chain() {
        // With the noise suppression on: numbers like these, passed on to
        // it, end the process or leave nothing but NaN behind.
        for burst in [1.0e16, 1.0e20, f32::MAX, f32::NAN, f32::NEG_INFINITY] {
            let block = block(Mode::Chain);
            let mut core = locked(Some(block), &STEREO_48K, 480);
            let mut seed = 5;
            let check = |core: &mut Core, buffer: &mut [f32]| {
                assert_eq!(core.process(buffer), Some(State::Chain), "{burst}");
                assert!(
                    buffer.iter().all(|y| y.abs() <= OUTPUT_LIMIT),
                    "{burst}: {buffer:?}"
                );
            };
            for _ in 0..20 {
                check(&mut core, &mut noise(960, 0.3, &mut seed));
            }
            check(&mut core, &mut vec![burst; 960]);
            let mut energy = 0.0;
            for _ in 0..300 {
                let mut buffer = noise(960, 0.3, &mut seed);
                check(&mut core, &mut buffer);
                energy += buffer.iter().map(|y| y * y).sum::<f32>();
            }
            assert!(energy > 1.0, "{burst}: the chain went quiet");
            assert_eq!(block.status().counter(Counter::Faults), 0, "{burst}");
        }
    }

    #[test]
    fn what_leaves_the_chain_is_bounded_whatever_the_settings() {
        // As loud as the settings can make it, and nothing to hold it back.
        let mut settings = Settings::default();
        for stage in deinklang_dsp::Stage::ALL {
            settings.set_stage_enabled(stage, false);
        }
        settings.input_gain_db = 40.0;
        settings.output_gain_db = 40.0;
        let block = Block::in_memory(&Control {
            mode: Mode::Chain,
            original: false,
            settings,
        });
        let mut core = locked(Some(block), &STEREO_48K, 480);
        let mut buffer = stereo_tone(4_800, 1.0);
        for chunk in buffer.chunks_mut(960) {
            assert_eq!(core.process(chunk), Some(State::Chain));
        }
        let peak = buffer.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
        assert_eq!(peak, OUTPUT_LIMIT);
        assert_eq!(block.take_levels().output_peak, OUTPUT_LIMIT);
    }

    #[test]
    fn no_words_in_the_shared_block_make_the_chain_fail() {
        any_words_leave_the_chain_running(48_000.0);
    }

    /// At lower rates more of the frequencies that can be written are
    /// above what the signal holds, and the lowest are further from the
    /// highest. (Before filters out of range did nothing and filter
    /// sections had a bound, this found results that are no numbers at
    /// 22.05, 24 and 32 kHz.)
    #[test]
    fn no_words_in_the_shared_block_make_the_chain_fail_at_another_rate() {
        for rate in [8_000.0, 22_050.0, 24_000.0, 32_000.0, 44_100.0, 192_000.0] {
            any_words_leave_the_chain_running(rate);
        }
    }

    fn any_words_leave_the_chain_running(rate: f32) {
        // Every user of the machine can write the block. Whatever is in
        // it, and whatever came before, the chain keeps running and what
        // leaves it is a number within bounds.
        let block = block(Mode::Chain);
        let format = Format { rate, ..STEREO_48K };
        let mut core = locked(Some(block), &format, 480);
        let mut seed = 0x00C0_FFEE_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let mut noise_seed = 11;
        for round in 0..6_000 {
            let settings = std::array::from_fn(|_| {
                let unit = (next() >> 8) as f32 / (1 << 24) as f32;
                // For the first half nothing but arbitrary bits, which as
                // numbers are mostly far out of any range: block after
                // block with everything at one end of its range or the
                // other. Then a mix: a switch that is off, arbitrary bits,
                // a number of the size of a level or gain, one of the size
                // of a frequency or time.
                match if round < 3_000 { 1 } else { next() % 4 } {
                    0 => 0,
                    1 => next(),
                    2 => (unit * 300.0 - 150.0).to_bits(),
                    _ => (unit * 30_000.0).to_bits(),
                }
            });
            // 2 is the chain.
            assert!(block.write_words(2, 0, &settings));

            // Mostly a loud signal, now and then what a broken driver
            // delivers.
            let mut buffer = match round % 97 {
                13 => vec![f32::MAX; 960],
                57 => vec![f32::NAN; 960],
                _ => noise(960, 1.0, &mut noise_seed),
            };
            let state = core.process(&mut buffer);
            let settings = block.read_control().unwrap().1.settings;
            assert_eq!(
                state,
                Some(State::Chain),
                "{rate} Hz, round {round}: {settings:?}"
            );
            assert!(
                buffer.iter().all(|y| y.abs() <= OUTPUT_LIMIT),
                "{rate} Hz, round {round}: {settings:?}"
            );
        }
        assert_eq!(block.status().counter(Counter::Faults), 0);
    }

    #[test]
    fn a_failure_without_a_shared_block_is_just_as_quiet() {
        let mut core = locked(None, &STEREO_48K, 480);
        core.stream.as_mut().unwrap().fail_next = true;
        let mut buffer = vec![0.5; 960];
        assert_eq!(core.process(&mut buffer), Some(State::Faulted));
        assert_eq!(core.process(&mut buffer), Some(State::Faulted));
        assert!(buffer.iter().all(|&sample| sample == 0.5));
    }

    #[test]
    fn a_stream_starts_once_and_ends_once() {
        let block = block(Mode::Probe);
        let mut core = Core::new(Some(block));
        assert!(!core.is_locked());
        assert!(!core.unlock());
        // Nothing happens to audio outside a stream.
        let mut buffer = vec![0.5; 4];
        assert_eq!(core.process(&mut buffer), None);
        assert_eq!(buffer, [0.5; 4]);
        assert_eq!(block.status().counter(Counter::Calls), 0);

        core.lock(&STEREO_48K, 480, 1).unwrap();
        assert!(core.is_locked());
        assert_eq!(
            core.lock(&STEREO_48K, 480, 1),
            Err(LockError::AlreadyLocked)
        );
        assert!(core.unlock());
        assert!(!core.unlock());
        let status = block.status();
        assert_eq!(status.counter(Counter::Locked), 1);
        assert_eq!(status.counter(Counter::Unlocked), 1);
    }

    #[test]
    fn a_stream_that_cannot_be_served_is_refused() {
        let mut core = Core::new(None);
        let integers = Format {
            float: false,
            ..STEREO_48K
        };
        assert_eq!(core.lock(&integers, 480, 1), Err(LockError::Format));
        assert_eq!(core.lock(&STEREO_48K, 0, 1), Err(LockError::FrameCount));
        assert_eq!(
            core.lock(&STEREO_48K, MAX_FRAMES + 1, 1),
            Err(LockError::FrameCount)
        );
        assert!(!core.is_locked());
        core.lock(&STEREO_48K, MAX_FRAMES, 1).unwrap();
    }

    #[test]
    fn only_float_audio_in_a_sensible_shape_is_supported() {
        assert!(STEREO_48K.supported());
        let with = |change: fn(&mut Format)| {
            let mut format = STEREO_48K;
            change(&mut format);
            format
        };
        for good in [
            with(|f| f.channels = 1),
            with(|f| f.channels = 64),
            with(|f| f.rate = 8_000.0),
            with(|f| f.rate = 44_100.0),
            with(|f| f.rate = 384_000.0),
        ] {
            assert!(good.supported(), "{good:?}");
        }
        for bad in [
            with(|f| f.float = false),
            with(|f| f.bytes_per_sample = 8),
            with(|f| f.valid_bits = 24),
            with(|f| f.channels = 0),
            with(|f| f.channels = 65),
            with(|f| f.rate = 7_999.0),
            with(|f| f.rate = 400_000.0),
            with(|f| f.rate = 44_100.5),
            with(|f| f.rate = f32::NAN),
        ] {
            assert!(!bad.supported(), "{bad:?}");
        }

        assert!(STEREO_48K.same_shape(&STEREO_48K));
        assert!(!STEREO_48K.same_shape(&with(|f| f.channels = 1)));
        assert!(!STEREO_48K.same_shape(&with(|f| f.rate = 44_100.0)));
    }

    #[test]
    fn a_format_is_only_accepted_if_a_stream_can_start_with_it() {
        let integers = Format {
            float: false,
            bytes_per_sample: 2,
            valid_bits: 16,
            ..STEREO_48K
        };
        let mono = Format {
            channels: 1,
            ..STEREO_48K
        };
        let too_fast = Format {
            rate: 1_000_000.0,
            ..integers
        };

        // No format on the other side yet.
        assert_eq!(
            format_answer(Some(&STEREO_48K), None),
            FormatAnswer::Accepted
        );
        assert_eq!(
            format_answer(Some(&integers), None),
            FormatAnswer::Suggested(STEREO_48K),
            "float in the same shape is close"
        );
        assert_eq!(format_answer(Some(&too_fast), None), FormatAnswer::Refused);
        assert_eq!(format_answer(None, None), FormatAnswer::Refused);

        // The other side is settled: its format or none.
        let other = Some(Some(&STEREO_48K));
        assert_eq!(
            format_answer(Some(&STEREO_48K), other),
            FormatAnswer::Accepted
        );
        assert_eq!(format_answer(Some(&mono), other), FormatAnswer::Opposite);
        assert_eq!(
            format_answer(Some(&integers), other),
            FormatAnswer::Opposite
        );
        assert_eq!(format_answer(None, other), FormatAnswer::Opposite);

        // Settled on something the object does not work on: whatever is
        // asked, a stream with that pair would be refused.
        for requested in [Some(&STEREO_48K), Some(&integers), None] {
            assert_eq!(
                format_answer(requested, Some(Some(&integers))),
                FormatAnswer::Refused
            );
            assert_eq!(format_answer(requested, Some(None)), FormatAnswer::Refused);
        }

        // What is suggested is accepted when asked for, and starts a stream.
        let FormatAnswer::Suggested(suggested) = format_answer(Some(&integers), None) else {
            unreachable!();
        };
        assert_eq!(
            format_answer(Some(&suggested), None),
            FormatAnswer::Accepted
        );
        Core::new(None).lock(&suggested, 480, 1).unwrap();
    }

    #[test]
    fn the_delay_reported_is_that_of_the_chain_as_it_is_set() {
        // 1079 samples (noise suppression and limiter) at 48 kHz, which
        // is also the answer while no stream says what the rate is.
        let chain = block(Mode::Chain);
        assert_eq!(latency(Some(chain), 48_000), 224_791);
        assert_eq!(latency(Some(chain), 0), 224_791);
        // 1030 samples at 44.1 kHz: the same and the conversion of the
        // rate around the noise suppression.
        assert_eq!(latency(Some(chain), 44_100), 233_560);
        for rate in deinklang_dsp::SAMPLE_RATES {
            let settings = chain.read_control().unwrap().1.settings;
            let samples = settings.latency_samples(rate as f32) as i64;
            assert_eq!(
                latency(Some(chain), rate),
                samples * 10_000_000 / i64::from(rate)
            );
            // Between 22.4 and 28 milliseconds everywhere.
            assert!((224_000..280_000).contains(&latency(Some(chain), rate)));
        }
        // At a rate the chain does not work at the audio is not delayed.
        assert_eq!(latency(Some(chain), 50_000), 0);

        let mut control = chain.read_control().unwrap().1;
        control.settings.denoise.enabled = false;
        assert!(chain.write_control(&control));
        assert_eq!(latency(Some(chain), 48_000), 24_791);

        assert_eq!(latency(Some(block(Mode::Probe)), 48_000), 0);
        assert_eq!(latency(Some(block(Mode::Bypass)), 48_000), 0);
        assert_eq!(latency(None, 48_000), 0);
    }

    #[test]
    fn switching_denormals_off_is_undone_afterwards() {
        let tiny = f32::MIN_POSITIVE;
        let halved = |x: f32| std::hint::black_box(x) * std::hint::black_box(0.5);
        assert!(halved(tiny) > 0.0, "denormals work to begin with");
        {
            let _guard = NoDenormals::new();
            if cfg!(target_arch = "x86_64") {
                assert_eq!(halved(tiny), 0.0);
            }
        }
        assert!(halved(tiny) > 0.0);
    }
}
