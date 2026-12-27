//! Noise suppression with a recurrent neural network (RNNoise).
//!
//! RNNoise works on fixed frames of 480 samples at 48 kHz. This wrapper
//! collects single samples into frames and blends the cleaned signal with the
//! time-aligned original, so the amount of suppression can be limited.
//!
//! At another sample rate the signal is converted to 48 kHz in front of the
//! network and back behind it ([`crate::resample`]); the original that is
//! blended in stays at its own rate and is only delayed. Above 48 kHz this
//! means that the cleaned signal ends at 24 kHz.

use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};

use crate::chain::supports;
use crate::resample::{Ratio, Resampler};
use crate::util::{Smoothed, db_to_lin};

/// The only sample rate the network was trained for.
pub const SAMPLE_RATE: f32 = 48_000.0;

const FRAME: usize = DenoiseState::FRAME_SIZE;

/// Delay of the stage in samples at the network's own rate: one frame of
/// collecting plus one frame of overlap inside the network's synthesis
/// window.
const NETWORK_LATENCY: usize = 2 * FRAME;

/// What the network remembers beyond its delay, in samples at its own
/// rate: its pitch history (1728 samples), rounded up to whole frames.
const NETWORK_MEMORY: usize = 4 * FRAME;

/// Delay of the stage in samples at `sample_rate`, exactly: by this much
/// the original is held back before it is blended in. Zero at a rate the
/// chain does not work at, where there is no noise suppression.
///
/// At the network's rate these are its two frames. At another rate the
/// two conversions add the length of their filter, 41 sample periods of
/// the lower rate, and the whole is the smallest number of samples with
/// which a cleaned sample is there whenever one is due.
pub fn latency_samples(sample_rate: f32) -> usize {
    if !supports(sample_rate) {
        0
    } else if sample_rate == SAMPLE_RATE {
        NETWORK_LATENCY
    } else {
        Plan::new(sample_rate).delay
    }
}

/// After a pause, how many samples have to pass through before nothing from
/// before the pause can be heard any more: what the stage holds for its
/// delay (frames, filters, the dry signal), and the network's overlap and
/// pitch history.
pub fn warmup_samples(sample_rate: f32) -> usize {
    let memory = (NETWORK_MEMORY as f32 * sample_rate / SAMPLE_RATE).ceil() as usize;
    latency_samples(sample_rate) + memory
}

/// RNNoise expects samples scaled like 16-bit PCM.
const PCM_SCALE: f32 = 32_768.0;

/// The loudest sample the network is given: 60 dB over full scale. Its
/// Fourier transform fails on numbers that overflow when squared and on
/// what is not a number, and the library behind it does not check for that
/// failure: it would be undefined behaviour. The chain keeps its input far
/// below this; the limit is here as well because gains and filters sit
/// between the chain's input and this stage. (The conversion to the
/// network's rate comes after it and can overshoot a step by a fraction of
/// its height, which is nowhere near a number that overflows.)
const INPUT_LIMIT: f32 = 1.0e3;

/// From this reduction on, the original signal is no longer mixed in at all.
pub const FULL_REDUCTION_DB: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DenoiseSettings {
    pub enabled: bool,
    /// Upper limit of the noise reduction in dB. Limiting it keeps a little
    /// room tone, which sounds more natural than total silence between words.
    pub reduction_db: f32,
}

impl Default for DenoiseSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            reduction_db: 18.0,
        }
    }
}

/// The network and the frames it works on, at its own rate.
struct Network {
    state: Box<DenoiseState<'static>>,
    input: [f32; FRAME],
    /// The most recent frame that came out: the input of the frame before
    /// the one that went in, cleaned.
    output: [f32; FRAME],
    pos: usize,
    voice_probability: f32,
}

impl Network {
    fn new() -> Self {
        Self {
            state: DenoiseState::new(),
            input: [0.0; FRAME],
            output: [0.0; FRAME],
            pos: 0,
            voice_probability: 0.0,
        }
    }

    /// Takes one sample. Returns whether that completed a frame, and
    /// `output` is a new one.
    #[inline]
    fn push(&mut self, x: f32) -> bool {
        self.input[self.pos] = x * PCM_SCALE;
        self.pos += 1;
        if self.pos < FRAME {
            return false;
        }
        self.pos = 0;
        self.voice_probability = self.state.process_frame(&mut self.output, &self.input);
        true
    }
}

/// How the signal gets to the network and back at another rate than the
/// network's, and what that takes in time.
///
/// Every sample that comes in has to be answered with one that goes out,
/// but the cleaned signal arrives in pieces: the network delivers a frame
/// at a time, and the conversion back turns each into as many samples as
/// fit. They wait in a queue. It starts with `lead` samples of silence,
/// exactly as many as it takes for the queue never to be empty when a
/// sample is due: that, and the filters, is the delay of the stage.
struct Plan {
    /// By how many steps of the common grid the way back starts late, so
    /// that its samples fall on those of the original.
    offset: usize,
    lead: usize,
    /// The most samples that ever wait in the queue.
    room: usize,
    /// Delay of the whole stage in samples.
    delay: usize,
}

impl Plan {
    fn new(sample_rate: f32) -> Self {
        let there = Ratio::new(sample_rate as u32, SAMPLE_RATE as u32);
        // Steps of the grid between two samples here and at the network.
        let (here, network) = (there.input_step, there.output_step);

        // What comes back is behind by both filters and by the frame the
        // network keeps to itself. The part of that which is no whole
        // number of samples is made up by starting the way back late.
        let behind = there.filter_steps() + FRAME * network;
        let offset = behind % here;
        let filters = behind / here;

        // The queue is emptiest right before a frame comes back. With
        // `frames` frames through the network and the next one a single
        // sample short: how many samples have been taken out of the queue
        // by then (one for each that came in), and how many those frames
        // have put into it. How the frames lie between the samples repeats
        // after as many frames as there are steps between two samples
        // here.
        let taken = |frames: usize| ((frames + 1) * FRAME - 1) * network / here;
        let returned = |frames: usize| {
            (frames * FRAME * network)
                .saturating_sub(offset)
                .div_ceil(here)
        };
        let lead = (0..here)
            .map(|frames| taken(frames) - returned(frames))
            .max()
            .unwrap_or(0);
        // The queue is fullest at the start, or when a frame has just
        // come back.
        let room = (1..=here)
            .map(|frames| lead + returned(frames) - taken(frames - 1))
            .fold(lead, usize::max);
        Self {
            offset,
            lead,
            room,
            delay: filters + lead,
        }
    }
}

/// The way to the network and back at another rate than the network's.
struct Detour {
    there: Resampler,
    back: Resampler,
    /// Cleaned samples at the rate of the stream that wait for their turn:
    /// a ring of `waiting` samples from `head` on.
    queue: Box<[f32]>,
    head: usize,
    waiting: usize,
}

impl Detour {
    fn new(sample_rate: f32) -> Self {
        let plan = Plan::new(sample_rate);
        let (from, to) = (sample_rate as u32, SAMPLE_RATE as u32);
        Self {
            there: Resampler::new(from, to),
            back: Resampler::new(to, from).starting_after(plan.offset),
            // Silence to begin with, of which `lead` samples count.
            queue: vec![0.0; plan.room].into_boxed_slice(),
            head: 0,
            waiting: plan.lead,
        }
    }

    /// Takes one sample and returns the cleaned one that is due.
    #[inline]
    fn process(&mut self, x: f32, network: &mut Network) -> f32 {
        let Self {
            there,
            back,
            queue,
            head,
            waiting,
        } = self;
        there.push(x, |converted| {
            if network.push(converted) {
                for &cleaned in &network.output {
                    back.push(cleaned * (1.0 / PCM_SCALE), |y| {
                        debug_assert!(*waiting < queue.len(), "the queue has room");
                        let mut slot = *head + *waiting;
                        if slot >= queue.len() {
                            slot -= queue.len();
                        }
                        queue[slot] = y;
                        *waiting += 1;
                    });
                }
            }
        });
        debug_assert!(*waiting > 0, "a cleaned sample is waiting");
        let cleaned = queue[*head];
        *head += 1;
        if *head == queue.len() {
            *head = 0;
        }
        *waiting -= 1;
        cleaned
    }
}

pub struct Denoiser {
    network: Network,
    /// At every rate but the network's.
    detour: Option<Detour>,
    /// The original, held back by the delay of the stage.
    dry: Box<[f32]>,
    dry_pos: usize,
    /// The original of the sample that went out last.
    original: f32,
    wet: Smoothed,
}

impl Denoiser {
    /// The noise suppression for a stream at `sample_rate`, or `None` at a
    /// rate the chain does not work at.
    pub fn new(sample_rate: f32, settings: &DenoiseSettings) -> Option<Self> {
        if !supports(sample_rate) {
            return None;
        }
        let mut denoiser = Self {
            network: Network::new(),
            detour: (sample_rate != SAMPLE_RATE).then(|| Detour::new(sample_rate)),
            dry: vec![0.0; latency_samples(sample_rate)].into_boxed_slice(),
            dry_pos: 0,
            original: 0.0,
            wet: Smoothed::new(0.0, 0.03, sample_rate),
        };
        denoiser.set(settings);
        Some(denoiser)
    }

    pub fn set(&mut self, settings: &DenoiseSettings) {
        let wet = if !settings.enabled {
            0.0
        } else if settings.reduction_db >= FULL_REDUCTION_DB {
            1.0
        } else {
            // Mixing `1 - wet` of the original back in caps the reduction at
            // exactly `reduction_db` where the network removes everything.
            1.0 - db_to_lin(-settings.reduction_db.max(0.0))
        };
        self.wet.set(wet);
    }

    /// Probability (0..1) that the most recent frame contained speech.
    pub fn voice_probability(&self) -> f32 {
        self.network.voice_probability
    }

    /// What the sample that [`Self::process`] returned last was when it
    /// came in: the original, held back by the delay of the stage. The
    /// leveller judges by it whether a sound has ended, which the cleaned
    /// signal cannot tell it (see [`crate::leveller`]).
    pub fn original(&self) -> f32 {
        self.original
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = if x.is_finite() {
            x.clamp(-INPUT_LIMIT, INPUT_LIMIT)
        } else {
            0.0
        };
        let original = self.dry[self.dry_pos];
        self.original = original;
        self.dry[self.dry_pos] = x;
        self.dry_pos += 1;
        if self.dry_pos == self.dry.len() {
            self.dry_pos = 0;
        }

        let cleaned = match &mut self.detour {
            // What the network made of the sample two frames ago is at
            // this sample's place in its last frame.
            None => {
                let cleaned = self.network.output[self.network.pos] * (1.0 / PCM_SCALE);
                self.network.push(x);
                cleaned
            }
            Some(detour) => detour.process(x, &mut self.network),
        };

        original + (cleaned - original) * self.wet.tick()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biquad::test_util::{noise, rms};
    use crate::biquad::{Biquad, Coeffs};
    use crate::util::lin_to_db;

    fn run(settings: DenoiseSettings, input: &[f32]) -> Vec<f32> {
        run_at(SAMPLE_RATE, settings, input)
    }

    fn run_at(sample_rate: f32, settings: DenoiseSettings, input: &[f32]) -> Vec<f32> {
        let mut denoiser = Denoiser::new(sample_rate, &settings).unwrap();
        input.iter().map(|&x| denoiser.process(x)).collect()
    }

    #[test]
    fn disabled_is_a_pure_delay() {
        let input = noise(0.1, 4_800, 7);
        let output = run(
            DenoiseSettings {
                enabled: false,
                reduction_db: 18.0,
            },
            &input,
        );
        for n in NETWORK_LATENCY..input.len() {
            assert_eq!(output[n], input[n - NETWORK_LATENCY]);
        }
    }

    /// The leveller looks at the original next to each cleaned sample: it
    /// is the input, held back by the delay of the stage, at every rate,
    /// and as it went to the network (what is not a number is silence).
    #[test]
    fn the_original_goes_out_with_the_sample_it_became() {
        for rate in crate::chain::SAMPLE_RATES.map(|rate| rate as f32) {
            let delay = latency_samples(rate);
            let mut input = noise(0.1, delay + 2_000, 7);
            input[100] = f32::NAN;
            let mut denoiser = Denoiser::new(rate, &DenoiseSettings::default()).unwrap();
            assert_eq!(denoiser.original(), 0.0);
            for n in 0..input.len() {
                denoiser.process(input[n]);
                let expected = match n.checked_sub(delay) {
                    None | Some(100) => 0.0,
                    Some(then) => input[then],
                };
                assert_eq!(denoiser.original(), expected, "{rate} Hz, sample {n}");
            }
        }
    }

    /// The dry signal is only mixed correctly if the network's own delay is
    /// what [`NETWORK_LATENCY`] assumes. The network scales frequency bands
    /// but never moves them in time, so correlating output with input finds it.
    #[test]
    fn latency_matches_the_network() {
        let input = noise(0.2, 48_000, 3);
        let output = run(
            DenoiseSettings {
                enabled: true,
                reduction_db: FULL_REDUCTION_DB,
            },
            &input,
        );
        let correlation = |lag: usize| -> f64 {
            (24_000..40_000)
                .map(|n| f64::from(output[n]) * f64::from(input[n - lag]))
                .sum()
        };
        let best = (0..2_000)
            .max_by(|&a, &b| correlation(a).total_cmp(&correlation(b)))
            .unwrap();
        assert_eq!(best, NETWORK_LATENCY);
    }

    #[test]
    fn numbers_the_network_cannot_take_do_not_reach_it() {
        // Each of these, passed on as it is, ends the process in a debug
        // build and is undefined behaviour in a release build.
        for broken in [f32::MAX, -1.0e20, f32::INFINITY, f32::NAN] {
            let mut input = noise(0.1, 48_000, 5);
            input[2_000..2_480].fill(broken);
            let output = run(DenoiseSettings::default(), &input);
            assert!(output.iter().all(|y| y.is_finite()), "{broken}");
            assert!(rms(&output[24_000..]) > 0.001, "{broken}");
        }
    }

    /// Fan-like noise: most energy in the lows, as in a real room. (Loud noise
    /// with a flat spectrum is a different matter: the network takes it for a
    /// sustained "sss" and lets it pass.)
    fn room_noise(len: usize) -> Vec<f32> {
        room_noise_at(SAMPLE_RATE, len)
    }

    fn room_noise_at(sample_rate: f32, len: usize) -> Vec<f32> {
        let mut lowpass = Biquad::new(Coeffs::lowpass(sample_rate, 400.0, 0.5));
        // As loud as at 48 kHz: the same noise in a narrower band is more
        // of it below the filter.
        let amplitude = 0.02 * (sample_rate / SAMPLE_RATE).sqrt();
        noise(amplitude, len, 11)
            .into_iter()
            .map(|x| lowpass.process(x) * 4.0)
            .collect()
    }

    #[test]
    fn room_noise_is_reduced() {
        let input = room_noise(96_000);
        let full = run(
            DenoiseSettings {
                enabled: true,
                reduction_db: FULL_REDUCTION_DB,
            },
            &input,
        );
        let reduction = lin_to_db(rms(&full[48_000..]) / rms(&input[48_000..]));
        assert!(reduction < -30.0, "only {reduction} dB");
    }

    #[test]
    fn reduction_stops_at_the_limit() {
        let input = room_noise(96_000);
        let limited = run(
            DenoiseSettings {
                enabled: true,
                reduction_db: 12.0,
            },
            &input,
        );
        let reduction = lin_to_db(rms(&limited[48_000..]) / rms(&input[48_000..]));
        assert!((reduction + 12.0).abs() < 0.3, "{reduction} dB");
    }

    /// Every rate at which the signal takes the detour through 48 kHz.
    fn other_rates() -> impl Iterator<Item = f32> {
        crate::chain::SAMPLE_RATES
            .into_iter()
            .map(|rate| rate as f32)
            .filter(|&rate| rate != SAMPLE_RATE)
    }

    #[test]
    fn the_delay_is_twenty_milliseconds_and_the_filters_at_every_rate() {
        let samples = [
            (8_000.0, 199),
            (11_025.0, 261),
            (12_000.0, 279),
            (16_000.0, 359),
            (22_050.0, 481),
            (24_000.0, 519),
            (32_000.0, 679),
            (44_100.0, 921),
            (48_000.0, 960),
            (88_200.0, 1_837),
            (96_000.0, 1_999),
            (176_400.0, 3_674),
            (192_000.0, 3_999),
        ];
        assert_eq!(
            samples.map(|(rate, _)| rate as u32),
            crate::chain::SAMPLE_RATES
        );
        for (rate, delay) in samples {
            assert_eq!(latency_samples(rate), delay, "{rate} Hz");
            if rate == SAMPLE_RATE {
                continue;
            }
            // The network's 20 ms and the 41 sample periods of the lower
            // rate that the two filters are long together. A little less
            // where the frames end between two samples of the stream.
            let seconds = delay as f32 / rate;
            let most = 0.02 + 41.0 / rate.min(SAMPLE_RATE);
            let least = most - 2.5 / rate - 1.0 / SAMPLE_RATE;
            assert!(seconds <= most, "{rate} Hz: {seconds} s");
            assert!(seconds > least, "{rate} Hz: {seconds} s");
        }
    }

    /// At 48 kHz nothing is converted: the samples go to the network as
    /// they come, and the result is what it always was.
    #[test]
    fn at_its_own_rate_the_network_gets_the_signal_as_it_is() {
        let denoiser = Denoiser::new(SAMPLE_RATE, &DenoiseSettings::default()).unwrap();
        assert!(denoiser.detour.is_none());
        assert_eq!(denoiser.dry.len(), 960);
        for rate in other_rates() {
            let denoiser = Denoiser::new(rate, &DenoiseSettings::default()).unwrap();
            assert!(denoiser.detour.is_some(), "{rate} Hz");
        }
    }

    /// What the stage does at 48 kHz, written down a second time with the
    /// network called directly: whole frames of 480 samples scaled like
    /// 16-bit PCM, each result heard one frame later, and blended with the
    /// original of two frames before. The stage gives exactly this, bit
    /// for bit, as it did before it learned other rates.
    #[test]
    fn at_its_own_rate_the_result_is_what_the_network_makes_of_whole_frames() {
        // Half of it a hiss the network lets pass, half a noise it removes.
        let mut input = noise(0.2, 20 * FRAME, 3);
        input.extend(room_noise(20 * FRAME));
        for reduction_db in [18.0, FULL_REDUCTION_DB] {
            let settings = DenoiseSettings {
                enabled: true,
                reduction_db,
            };
            let mut network = DenoiseState::new();
            let mut wet = Smoothed::new(0.0, 0.03, 48_000.0);
            wet.set(if reduction_db == FULL_REDUCTION_DB {
                1.0
            } else {
                1.0 - db_to_lin(-reduction_db)
            });
            let mut cleaned = [0.0_f32; 480];
            let mut expected = Vec::new();
            for (frame, samples) in input.as_chunks::<480>().0.iter().enumerate() {
                for (at, cleaned) in cleaned.iter().enumerate() {
                    let original = match (frame * 480 + at).checked_sub(960) {
                        Some(before) => input[before],
                        None => 0.0,
                    };
                    let cleaned = cleaned / 32_768.0;
                    expected.push(original + (cleaned - original) * wet.tick());
                }
                let scaled: Vec<f32> = samples.iter().map(|x| x * 32_768.0).collect();
                network.process_frame(&mut cleaned, &scaled);
            }
            let output = run(settings, &input);
            assert!(output == expected, "{reduction_db} dB");
            // And there was something to compare in both halves.
            assert!(rms(&output[30 * FRAME..]) > 1.0e-5);
            assert!(rms(&output[10 * FRAME..20 * FRAME]) > 0.05);
        }
    }

    #[test]
    fn a_rate_the_chain_does_not_work_at_has_no_noise_suppression() {
        for rate in [0.0, 4_000.0, 44_100.5, 50_000.0, 384_000.0, f32::NAN] {
            assert!(Denoiser::new(rate, &DenoiseSettings::default()).is_none());
            assert_eq!(latency_samples(rate), 0, "{rate} Hz");
        }
    }

    #[test]
    fn disabled_is_a_pure_delay_at_every_rate() {
        for rate in other_rates() {
            let delay = latency_samples(rate);
            let input = noise(0.1, 3 * delay, 7);
            let output = run_at(
                rate,
                DenoiseSettings {
                    enabled: false,
                    reduction_db: 18.0,
                },
                &input,
            );
            assert!(output[..delay].iter().all(|&y| y == 0.0), "{rate} Hz");
            for n in delay..input.len() {
                assert_eq!(output[n], input[n - delay], "{rate} Hz");
            }
        }
    }

    /// The same measurement as at 48 kHz, and closer: the cleaned signal
    /// has to be behind by the delay the stage reports and not a fraction
    /// of a sample more or less, or the original that is mixed in would
    /// cancel the treble. Around the right delay the correlation falls off
    /// equally to both sides.
    #[test]
    fn the_cleaned_signal_is_behind_by_the_reported_delay_at_every_rate() {
        const WINDOW: usize = 32_000;
        for rate in other_rates() {
            let delay = latency_samples(rate);
            let input = noise(0.2, 3 * delay + WINDOW, 3);
            let output = run_at(
                rate,
                DenoiseSettings {
                    enabled: true,
                    reduction_db: FULL_REDUCTION_DB,
                },
                &input,
            );
            let correlation = |lag: usize| -> f64 {
                (3 * delay..3 * delay + WINDOW)
                    .map(|n| f64::from(output[n]) * f64::from(input[n - lag]))
                    .sum()
            };
            let best = (0..2 * delay)
                .max_by(|&a, &b| correlation(a).total_cmp(&correlation(b)))
                .unwrap();
            assert_eq!(best, delay, "{rate} Hz");
            let lopsided = (correlation(delay + 1) - correlation(delay - 1)) / correlation(delay);
            assert!(lopsided.abs() < 0.05, "{rate} Hz: {lopsided}");
        }
    }

    /// A sample has to go out for every sample that comes in, while the
    /// cleaned ones arrive a frame at a time. The delay is right if they
    /// never run out, and as short as it can be if the last one is used up
    /// at some point.
    #[test]
    fn the_delay_is_just_long_enough_for_a_cleaned_sample_to_be_there_every_time() {
        for rate in other_rates() {
            let plan = Plan::new(rate);
            let mut denoiser = Denoiser::new(rate, &DenoiseSettings::default()).unwrap();
            // After this many samples everything repeats: a whole number
            // of frames on a whole number of samples.
            let period = FRAME * Ratio::new(rate as u32, SAMPLE_RATE as u32).output_step;
            let (mut fewest, mut most) = (usize::MAX, 0);
            for x in noise(0.1, period + plan.delay, 5) {
                denoiser.process(x);
                let waiting = denoiser.detour.as_ref().unwrap().waiting;
                fewest = fewest.min(waiting);
                most = most.max(waiting + 1);
            }
            assert_eq!(fewest, 0, "{rate} Hz");
            assert_eq!(most, plan.room, "{rate} Hz");
        }
    }

    #[test]
    fn numbers_the_network_cannot_take_do_not_reach_it_at_another_rate() {
        for rate in [16_000.0, 44_100.0, 96_000.0] {
            let second = rate as usize;
            for broken in [f32::MAX, -1.0e20, f32::INFINITY, f32::NAN] {
                let mut input = noise(0.1, second, 5);
                input[second / 24..second / 20].fill(broken);
                let output = run_at(rate, DenoiseSettings::default(), &input);
                assert!(output.iter().all(|y| y.is_finite()), "{rate} Hz, {broken}");
                assert!(rms(&output[second / 2..]) > 0.001, "{rate} Hz, {broken}");
            }
        }
    }

    #[test]
    fn room_noise_is_reduced_at_every_rate() {
        for rate in other_rates() {
            let second = rate as usize;
            let input = room_noise_at(rate, 2 * second);
            let full = run_at(
                rate,
                DenoiseSettings {
                    enabled: true,
                    reduction_db: FULL_REDUCTION_DB,
                },
                &input,
            );
            let reduction = lin_to_db(rms(&full[second..]) / rms(&input[second..]));
            assert!(reduction < -30.0, "{rate} Hz: only {reduction} dB");
        }
    }

    /// The limit is kept by mixing the original back in, which only comes
    /// out at the right level if the two are in step.
    #[test]
    fn reduction_stops_at_the_limit_at_every_rate() {
        for rate in other_rates() {
            let second = rate as usize;
            let input = room_noise_at(rate, 2 * second);
            let limited = run_at(
                rate,
                DenoiseSettings {
                    enabled: true,
                    reduction_db: 12.0,
                },
                &input,
            );
            let reduction = lin_to_db(rms(&limited[second..]) / rms(&input[second..]));
            assert!((reduction + 12.0).abs() < 0.3, "{rate} Hz: {reduction} dB");
        }
    }

    /// The way back has to return the cleaned signal as loud as the
    /// network made it. The stage at 48 kHz says how loud that is, given
    /// the signal as the network gets it at another rate: converted, from
    /// the first sample on, so both networks work on the same frames.
    /// What it makes of them is converted back here to be compared, since
    /// a conversion takes away the top of the band.
    #[test]
    fn the_cleaned_signal_is_as_loud_as_the_network_made_it_at_every_rate() {
        let full = DenoiseSettings {
            enabled: true,
            reduction_db: FULL_REDUCTION_DB,
        };
        for rate in other_rates() {
            let convert = |from: f32, to: f32, input: &[f32]| {
                let mut resampler = Resampler::new(from as u32, to as u32);
                let mut output = Vec::new();
                for &x in input {
                    resampler.push(x, |y| output.push(y));
                }
                output
            };
            // A loud hiss. How much of it the network lets pass depends
            // on the band it comes in, but always enough to compare.
            let second = rate as usize;
            let input = noise(0.4, 2 * second, 3);
            let here = run_at(rate, full, &input);
            let at_the_network = run(full, &convert(rate, SAMPLE_RATE, &input));
            let expected = convert(SAMPLE_RATE, rate, &at_the_network);

            assert!(rms(&here[second..]) > 0.01, "{rate} Hz");
            let level = lin_to_db(rms(&here[second..]) / rms(&expected[second..]));
            assert!(level.abs() < 0.02, "{rate} Hz: {level} dB");
        }
    }

    /// Above 48 kHz the network never sees what lies above 24 kHz, so
    /// with the reduction at its maximum next to none of it comes out.
    /// What does is what the conversions leave of it (under -77 dB), and
    /// the original itself: the fade to the cleaned signal ends a hair
    /// short of all of it, the further the more samples a second has
    /// (-87 dB at 48 kHz, -75 dB at 192 kHz).
    #[test]
    fn above_48_khz_the_cleaned_signal_has_nothing_above_24_khz() {
        for rate in other_rates().filter(|&rate| rate > SAMPLE_RATE) {
            let second = rate as usize;
            for hz in [27_900.0, 0.45 * rate] {
                // Computed with twice the digits: at these rates a tone
                // made of single-precision angles is a noisy one.
                let turn = std::f64::consts::TAU * f64::from(hz) / f64::from(rate);
                let input: Vec<f32> = (0..2 * second)
                    .map(|n| (0.5 * (turn * n as f64).sin()) as f32)
                    .collect();
                let output = run_at(
                    rate,
                    DenoiseSettings {
                        enabled: true,
                        reduction_db: FULL_REDUCTION_DB,
                    },
                    &input,
                );
                let left = lin_to_db(rms(&output[second..]) / rms(&input[second..]));
                assert!(left < -70.0, "{rate} Hz, {hz} Hz: {left} dB");
            }
        }
    }

    /// Switching the stage on fades the cleaned signal in over a time,
    /// not over a number of samples. A steady level shows it: the network
    /// removes it altogether, so what comes out is the share of the
    /// original that is still mixed in.
    #[test]
    fn switching_on_fades_over_the_same_time_at_every_rate() {
        for rate in [8_000.0, 44_100.0, 48_000.0, 192_000.0] {
            let mut denoiser = Denoiser::new(
                rate,
                &DenoiseSettings {
                    enabled: false,
                    reduction_db: FULL_REDUCTION_DB,
                },
            )
            .unwrap();
            let second = rate as usize;
            for _ in 0..second {
                denoiser.process(0.5);
            }
            denoiser.set(&DenoiseSettings {
                enabled: true,
                reduction_db: FULL_REDUCTION_DB,
            });
            let output: Vec<f32> = (0..second).map(|_| denoiser.process(0.5)).collect();
            // Down to 1/e of the level after 30 ms, and gone in the end.
            let faded = output.iter().position(|&y| y < 0.5 / std::f32::consts::E);
            let seconds = faded.unwrap() as f32 / rate;
            assert!((seconds - 0.03).abs() < 0.001, "{rate} Hz: {seconds} s");
            assert!(output[second - 1].abs() < 1.0e-3, "{rate} Hz");
        }
    }

    #[test]
    fn the_warm_up_covers_the_delay_and_the_memory_of_the_network() {
        // At 48 kHz six frames, as it has always been.
        assert_eq!(warmup_samples(SAMPLE_RATE), 2_880);
        for rate in other_rates() {
            let memory = warmup_samples(rate) - latency_samples(rate);
            assert_eq!(memory, (0.04 * rate).ceil() as usize, "{rate} Hz");
        }
    }
}
