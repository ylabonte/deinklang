//! Switching while somebody records: between the chain and the untouched
//! microphone, and to the original for a moment. Nothing jumps, nothing the
//! chain still holds is cut off, and nobody goes on hearing the original when
//! the program that asked for it is gone.
//!
//! The streams here have two channels with different tones, because that is
//! where the ways differ: the chain writes its result to both, the untouched
//! audio keeps them apart.

use std::f32::consts::TAU;

use deinklang_apo::processing::{Core, Format, OUTPUT_LIMIT};
use deinklang_dsp::{Settings, Stage, VoiceChain};
use deinklang_windows::block::Counter;
use deinklang_windows::{Block, Control, Mode, State, wire};

/// Tones that do not fit the delays or the fades a whole number of times.
const FIRST_HZ: f32 = 310.0;
const SECOND_HZ: f32 = 470.0;
const AMPLITUDE: f32 = 0.4;

const RATES: [u32; 3] = [16_000, 44_100, 48_000];

/// A chain that leaves the tone a tone: it delays, as the noise suppression
/// and the limiter do, and turns it down by 6 dB.
fn plain() -> Settings {
    let mut settings = Settings::default();
    for stage in Stage::ALL {
        settings.set_stage_enabled(stage, false);
    }
    settings.denoise.enabled = true;
    settings.denoise.reduction_db = 0.0;
    settings.limiter.enabled = true;
    settings.output_gain_db = -6.0;
    settings
}

fn control(mode: Mode) -> Control {
    Control {
        mode,
        original: false,
        settings: plain(),
    }
}

fn tone(rate: u32, n: usize) -> [f32; 2] {
    [FIRST_HZ, SECOND_HZ].map(|hz| AMPLITUDE * (TAU * (hz * n as f32 / rate as f32).fract()).sin())
}

/// The fade between chain and untouched audio, in samples.
fn fade(rate: u32) -> usize {
    rate as usize / 50
}

/// A recording: tones go in, and what comes out is kept.
struct Recording {
    block: Block<'static>,
    core: Core<'static>,
    rate: u32,
    input: Vec<[f32; 2]>,
    output: Vec<[f32; 2]>,
    /// The state after each block of audio, and the sample the block ended at.
    states: Vec<(usize, State)>,
}

impl Recording {
    fn new(rate: u32, control: &Control) -> Self {
        let block = Block::in_memory(control);
        let mut core = Core::new(Some(block));
        let format = Format {
            float: true,
            bytes_per_sample: 4,
            valid_bits: 32,
            channels: 2,
            rate: rate as f32,
        };
        core.lock(&format, 480, 7).unwrap();
        Self {
            block,
            core,
            rate,
            input: Vec::new(),
            output: Vec::new(),
            states: Vec::new(),
        }
    }

    fn set(&self, control: &Control) {
        assert!(self.block.write_control(control));
    }

    fn mode(&self, mode: Mode) {
        self.set(&control(mode));
    }

    fn feed(&mut self, frames: &[[f32; 2]]) {
        let mut buffer = frames.concat();
        let state = self.core.process(&mut buffer).unwrap();
        self.input.extend_from_slice(frames);
        self.output
            .extend(buffer.chunks(2).map(|frame| [frame[0], frame[1]]));
        self.states.push((self.input.len(), state));
    }

    /// So many more samples of `source`, in blocks that line up with nothing.
    fn run_with(&mut self, samples: usize, source: impl Fn(usize) -> [f32; 2]) {
        let end = self.now() + samples;
        while self.now() < end {
            let count = (end - self.now()).min(147);
            let frames: Vec<_> = (self.now()..self.now() + count).map(&source).collect();
            self.feed(&frames);
        }
    }

    fn run(&mut self, samples: usize) {
        let rate = self.rate;
        self.run_with(samples, |n| tone(rate, n));
    }

    fn now(&self) -> usize {
        self.input.len()
    }

    /// What a chain that ran all along would have made of the first channel.
    fn processed(&self) -> Vec<f32> {
        let input: Vec<f32> = self.input.iter().map(|frame| frame[0]).collect();
        let mut output = vec![0.0; input.len()];
        VoiceChain::new(self.rate as f32, &plain()).process(&input, &mut output);
        output
    }

    /// Asserts that nowhere from `from` on the sound jumps: no step between
    /// two samples is much steeper than those of the tones themselves.
    fn assert_smooth(&self, from: usize) {
        let natural = AMPLITUDE * TAU * SECOND_HZ / self.rate as f32;
        for (at, pair) in self.output[from..].windows(2).enumerate() {
            for channel in 0..2 {
                let step = (pair[1][channel] - pair[0][channel]).abs();
                assert!(
                    step < 1.3 * natural,
                    "{} Hz, channel {channel}, sample {}: {:?}",
                    self.rate,
                    from + at,
                    step / natural
                );
            }
        }
    }

    fn assert_untouched(&self, samples: std::ops::Range<usize>) {
        assert_eq!(
            self.output[samples.clone()],
            self.input[samples],
            "{} Hz",
            self.rate
        );
    }

    /// Both channels carry what the chain makes of the first.
    fn assert_processed(&self, samples: std::ops::Range<usize>) {
        let processed = self.processed();
        for n in samples {
            let [first, second] = self.output[n];
            assert_eq!(first, second, "{} Hz, sample {n}", self.rate);
            assert!(
                (first - processed[n]).abs() < 1e-3,
                "{} Hz, sample {n}: {first} instead of {}",
                self.rate,
                processed[n]
            );
        }
    }

    /// The first sample from `from` on that is not what came in.
    fn first_touched(&self, from: usize) -> usize {
        (from..self.now())
            .find(|&n| self.output[n] != self.input[n])
            .unwrap()
    }
}

#[test]
fn switching_the_chain_off_and_on_fades_each_channel_to_itself_and_back() {
    for rate in RATES {
        let second = rate as usize;
        let mut recording = Recording::new(rate, &control(Mode::Chain));
        recording.run(second);
        let off = recording.now();
        recording.mode(Mode::Bypass);
        recording.run(second);
        let on = recording.now();
        recording.mode(Mode::Chain);
        recording.run(second);

        recording.assert_processed(second / 2..off);
        // Halfway through the fade each channel is halfway between the two.
        let processed = recording.processed();
        for (at, share) in [(fade(rate) / 4, 0.75), (fade(rate) / 2, 0.5)] {
            let n = off + at;
            for channel in 0..2 {
                let direct = recording.input[n][channel];
                let expected = direct + (processed[n] - direct) * share;
                let found = recording.output[n][channel];
                assert!(
                    (found - expected).abs() < 5e-3,
                    "{rate} Hz: {found}, {expected}"
                );
            }
        }
        // Then nothing is left of the chain, to the last bit.
        recording.assert_untouched(off + fade(rate) + 1..on);

        // It comes back after the time it takes to be ready: its delay and a
        // fifth of a second.
        let back = recording.first_touched(on);
        let delay = plain().latency_samples(rate as f32);
        assert!(
            (delay + second / 5..=delay + second / 5 + 2).contains(&(back - on)),
            "{rate} Hz: after {}",
            back - on
        );
        recording.assert_processed(back + fade(rate) + 1..recording.now());
        recording.assert_smooth(second / 10);
        assert_eq!(recording.block.status().counter(Counter::Faults), 0);
    }
}

#[test]
fn the_stream_says_chain_for_as_long_as_anything_of_the_chain_is_heard() {
    for rate in RATES {
        let mut recording = Recording::new(rate, &control(Mode::Chain));
        recording.run(rate as usize / 2);
        let off = recording.now();
        recording.mode(Mode::Bypass);
        recording.run(rate as usize / 2);
        let on = recording.now();
        recording.mode(Mode::Chain);
        recording.run(1_000);
        for &(end, state) in &recording.states {
            // The block that holds the end of the fade still counts.
            let expected = if end <= off + fade(rate) || end > on {
                State::Chain
            } else if end > off + fade(rate) + 148 {
                State::Bypassed
            } else {
                continue;
            };
            assert_eq!(state, expected, "{rate} Hz, {end}");
        }
    }
}

/// The microphone falls silent in the middle of the fade. What the chain
/// holds back comes out nevertheless, turned down by the fade and not cut
/// off; and the stream says that it runs the chain until then, by which the
/// audio engine knows that the output is no silence.
#[test]
fn silence_in_the_middle_of_a_fade_does_not_cut_the_tail_off() {
    for rate in RATES {
        for silent_after in [0, fade(rate) / 2] {
            let mut recording = Recording::new(rate, &control(Mode::Chain));
            // To the end of a second, where both tones pass through zero, so
            // that the end of the sound is no jump itself.
            recording.run(rate as usize - silent_after);
            let off = recording.now();
            recording.mode(Mode::Bypass);
            recording.run(silent_after);
            let silent = recording.now();
            recording.run_with(rate as usize / 10, |_| [0.0; 2]);

            let end = off + fade(rate);
            let loudest = |from: usize, to: usize| {
                recording.output[from..to]
                    .iter()
                    .flatten()
                    .fold(0.0_f32, |most, x| most.max(x.abs()))
            };
            let middle = (silent + end) / 2;
            assert!(loudest(silent, middle) > 0.05, "{rate} Hz");
            assert!(loudest(middle, end) > 0.005, "{rate} Hz");
            assert_eq!(loudest(end + 1, recording.now()), 0.0, "{rate} Hz");
            recording.assert_smooth(rate as usize / 10);
            for &(at, state) in &recording.states {
                if at <= end {
                    assert_eq!(state, State::Chain, "{rate} Hz");
                }
            }
            assert_eq!(recording.states.last().unwrap().1, State::Bypassed);
        }
    }
}

#[test]
fn changing_one_s_mind_in_the_middle_of_it_is_smooth_too() {
    for rate in RATES {
        let mut recording = Recording::new(rate, &control(Mode::Chain));
        recording.run(rate as usize / 2);

        // Back in the middle of the fade out: the chain never stopped, and is
        // whole again without a new start.
        recording.mode(Mode::Bypass);
        recording.run(fade(rate) / 2);
        let turned = recording.now();
        recording.mode(Mode::Chain);
        recording.run(rate as usize / 2);
        recording.assert_processed(turned + fade(rate) / 2 + 148..recording.now());

        // Off again while the chain still runs unheard: nothing was heard of
        // it, and nothing is.
        recording.mode(Mode::Bypass);
        recording.run(rate as usize / 2);
        let on = recording.now();
        recording.mode(Mode::Chain);
        recording.run(rate as usize / 10);
        recording.mode(Mode::Bypass);
        recording.run(rate as usize / 2);
        recording.assert_untouched(on..recording.now());

        // Off again in the middle of the fade in. The wait begins anew each
        // time.
        let on = recording.now();
        recording.mode(Mode::Chain);
        let ready = plain().latency_samples(rate as f32) + rate as usize / 5;
        recording.run(ready + fade(rate) / 2);
        assert!(recording.first_touched(on) >= on + ready);
        let off = recording.now();
        recording.mode(Mode::Bypass);
        recording.run(rate as usize / 2);
        recording.assert_untouched(off + fade(rate) / 2 + 2..recording.now());
        recording.assert_smooth(rate as usize / 10);
    }
}

#[test]
fn what_the_chain_heard_before_a_pause_is_not_heard_after_it() {
    for rate in RATES {
        let mut recording = Recording::new(rate, &control(Mode::Chain));
        recording.run(rate as usize);
        recording.mode(Mode::Bypass);
        recording.run_with(rate as usize / 10, |_| [0.0; 2]);
        let on = recording.now();
        recording.mode(Mode::Chain);
        recording.run_with(rate as usize, |_| [0.0; 2]);
        // (The network is not silent to the last bit.)
        let left = recording.output[on..]
            .iter()
            .flatten()
            .fold(0.0_f32, |most, x| most.max(x.abs()));
        assert!(left < 1e-5, "{rate} Hz: {left}");
    }
}

/// The warm-up alone would not see to that: a limiter that lets go slowly
/// would still turn down what comes after the pause.
#[test]
fn the_chain_starts_anew_after_a_pause() {
    let mut settings = plain();
    settings.limiter.release_ms = 1_000.0;
    settings.input_gain_db = 30.0;
    let with = |mode| Control {
        mode,
        original: false,
        settings,
    };
    let quiet = |n| tone(48_000, n).map(|x| x * 0.01);
    let mut recording = Recording::new(48_000, &with(Mode::Chain));
    recording.run(48_000);
    recording.set(&with(Mode::Bypass));
    recording.run_with(48_000, quiet);
    recording.block.take_levels();
    recording.set(&with(Mode::Chain));
    recording.run_with(48_000, quiet);
    assert_eq!(recording.block.take_levels().limiter_db, 0.0);
}

/// The probe is there to be measured, so it is whole from the first sample
/// on, and nothing of the chain is in it.
#[test]
fn the_probe_comes_and_goes_at_once() {
    use deinklang_windows::block::PROBE_GAIN;
    let mut recording = Recording::new(48_000, &control(Mode::Chain));
    recording.run(24_000);
    let probe = recording.now();
    recording.mode(Mode::Probe);
    recording.run(24_000);
    let chain = recording.now();
    recording.mode(Mode::Chain);
    recording.run(24_000);
    for n in probe..chain {
        assert_eq!(
            recording.output[n],
            recording.input[n].map(|x| x * PROBE_GAIN)
        );
    }
    // The way into the chain is the same as ever.
    let back = recording.first_touched(chain);
    assert!(back - chain > 9_600);
    recording.assert_untouched(chain..back);
    recording.assert_smooth(chain);
    recording.assert_processed(back + 961..recording.now());

    // Out of a fade that is under way, too.
    recording.mode(Mode::Bypass);
    recording.run(200);
    let probe = recording.now();
    recording.mode(Mode::Probe);
    recording.run(200);
    recording.mode(Mode::Bypass);
    recording.run(200);
    assert_eq!(
        recording.output[probe],
        recording.input[probe].map(|x| x * PROBE_GAIN)
    );
    recording.assert_untouched(probe + 200..recording.now());
}

fn wants_original() -> Control {
    Control {
        original: true,
        ..control(Mode::Chain)
    }
}

impl Recording {
    /// So many seconds with a service that beats once in each.
    fn run_served(&mut self, seconds: usize) {
        for _ in 0..seconds {
            self.block.beat_as_service();
            self.run(self.rate as usize);
        }
    }

    /// Whether the original was heard in the hundredth of a second that ends
    /// at `at`: the first channel, on both.
    fn original_at(&self, at: usize) -> bool {
        let differs = |n: usize, from: f32| {
            let [first, second] = self.output[n];
            assert_eq!(first, second, "{} Hz, sample {n}", self.rate);
            (first - from).abs() > 1e-3
        };
        let samples = at - self.rate as usize / 100..at;
        let original = !samples.clone().any(|n| differs(n, self.input[n][0]));
        let processed = self.processed();
        let chain = !samples.clone().any(|n| differs(n, processed[n]));
        assert_ne!(original, chain, "{} Hz, sample {at}: neither", self.rate);
        original
    }
}

#[test]
fn the_original_is_heard_while_the_service_is_there_and_not_after_it_has_gone() {
    for rate in RATES {
        let second = rate as usize;
        let mut recording = Recording::new(rate, &control(Mode::Chain));
        recording.run_served(1);
        recording.set(&wants_original());
        // Longer than a service may be silent: it is not.
        recording.run_served(7);
        assert!(recording.original_at(2 * second));
        assert!(recording.original_at(recording.now()));

        // It dies. Its last beat was a second ago.
        let gone = recording.now() - second;
        recording.run(6 * second);
        assert!(recording.original_at(gone + 5 * second));
        assert!(!recording.original_at(gone + 5 * second + second / 4));
        assert!(!recording.original_at(recording.now()));

        // Somebody takes its place, and the wish is still there.
        recording.run_served(1);
        assert!(recording.original_at(recording.now()));
        recording.set(&control(Mode::Chain));
        recording.run_served(1);
        assert!(!recording.original_at(recording.now()));

        recording.assert_smooth(second / 10);
        // The chain ran all along.
        assert!(recording.states.iter().all(|s| s.1 == State::Chain));
        assert_eq!(recording.block.status().counter(Counter::Faults), 0);
    }
}

/// What a crash has left behind must not give every new recording some
/// seconds of the original.
#[test]
fn a_recording_that_begins_with_nobody_there_has_the_chain() {
    let second = 48_000;
    let mut recording = Recording::new(48_000, &wants_original());
    recording.run(6 * second);
    recording.assert_processed(second / 10..recording.now());

    // Also if the service had beaten before the recording began.
    recording.block.beat_as_service();
    let block = recording.block;
    let mut recording = Recording::new(48_000, &wants_original());
    recording.core = Core::new(Some(block));
    recording.block = block;
    let format = Format {
        float: true,
        bytes_per_sample: 4,
        valid_bits: 32,
        channels: 2,
        rate: 48_000.0,
    };
    recording.core.lock(&format, 480, 7).unwrap();
    recording.run(second);
    recording.assert_processed(second / 10..recording.now());
    recording.run_served(1);
    assert!(recording.original_at(recording.now()));
}

#[test]
fn a_program_that_waits_for_its_recording_does_not_use_the_service_s_time_up() {
    // The time is that of the audio. A stream that stands still for long and
    // finds the beat where it was goes on where it stopped.
    let mut recording = Recording::new(48_000, &control(Mode::Chain));
    recording.set(&wants_original());
    recording.run_served(1);
    recording.run(3 * 48_000);
    assert!(recording.original_at(recording.now()));
    for _ in 0..1_000 {
        // Calls without a sample are no time.
        recording.feed(&[]);
    }
    recording.run(24_000);
    assert!(recording.original_at(recording.now()));
}

#[test]
fn the_meters_show_what_leaves_and_not_what_the_chain_makes_unheard() {
    let mut recording = Recording::new(48_000, &control(Mode::Bypass));
    recording.run(4_800);
    recording.block.take_levels();
    recording.mode(Mode::Chain);
    // The chain runs, and is not heard yet.
    recording.run(9_600);
    assert_eq!(recording.states.last().unwrap().1, State::Chain);
    let levels = recording.block.take_levels();
    assert!((levels.output_peak - AMPLITUDE).abs() < 1e-3, "{levels:?}");
    assert!((levels.output_power - levels.input_power).abs() < 1e-6);
    recording.run(9_600);
    recording.block.take_levels();
    recording.run(9_600);
    let levels = recording.block.take_levels();
    let expected = AMPLITUDE * deinklang_dsp::util::db_to_lin(-6.0);
    assert!((levels.output_peak - expected).abs() < 1e-3, "{levels:?}");
    let ratio = levels.output_power / levels.input_power;
    assert!((ratio - 0.251).abs() < 5e-3, "{ratio}");
}

/// Whatever is switched and written at whatever moment, and whatever the
/// microphone delivers: the processing does not fail, and what leaves while
/// the chain runs is a number within bounds.
#[test]
fn no_order_of_switching_makes_the_chain_fail_or_lets_anything_out() {
    let mut seed = 0x0BAD_5EED_u32;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut seen = [0; 3];
    for rate in [8_000, 48_000] {
        let mut recording = Recording::new(rate, &control(Mode::Chain));
        for round in 0..6_000 {
            if next() % 8 == 0 {
                let settings: [u32; wire::WORDS] = std::array::from_fn(|_| match next() % 3 {
                    0 => 0,
                    1 => next(),
                    _ => ((next() >> 8) as f32 / 1_000.0).to_bits(),
                });
                // Every mode there is, and one there is not.
                assert!(
                    recording
                        .block
                        .write_words(next() % 4, next() % 2, &settings)
                );
            }
            if next() % 16 == 0 {
                recording.block.beat_as_service();
            }
            let broken = match next() % 24 {
                0 => f32::NAN,
                1 => f32::MAX,
                2 => f32::NEG_INFINITY,
                _ => 0.5,
            };
            let mut buffer = vec![broken; 2 * (next() % 481) as usize];
            match recording.core.process(&mut buffer).unwrap() {
                State::Chain => {
                    seen[0] += 1;
                    assert!(
                        buffer.iter().all(|y| y.abs() <= OUTPUT_LIMIT),
                        "{rate} Hz, round {round}"
                    );
                }
                State::Bypassed => {
                    seen[1] += 1;
                    assert!(
                        buffer
                            .iter()
                            .all(|y| *y == broken || (y.is_nan() && broken.is_nan()))
                    );
                }
                State::Probe => seen[2] += 1,
                other => panic!("{rate} Hz, round {round}: {other:?}"),
            }
        }
        assert_eq!(recording.block.status().counter(Counter::Faults), 0);
    }
    assert!(seen.iter().all(|&count| count > 500), "{seen:?}");
}
