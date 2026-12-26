//! Noise suppression with a recurrent neural network (RNNoise).
//!
//! RNNoise works on fixed frames of 480 samples at 48 kHz. This wrapper
//! collects single samples into frames and blends the cleaned signal with the
//! time-aligned original, so the amount of suppression can be limited.

use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};

use crate::util::{Smoothed, db_to_lin};

/// The only sample rate the network was trained for.
pub const SAMPLE_RATE: f32 = 48_000.0;

const FRAME: usize = DenoiseState::FRAME_SIZE;

/// Delay of the stage in samples: one frame of collecting plus one frame of
/// overlap inside the network's synthesis window.
pub const LATENCY_SAMPLES: usize = 2 * FRAME;

/// After a pause, how many samples have to pass through before nothing from
/// before the pause can be heard any more: the frames and the dry signal in
/// this wrapper, and the network's overlap and pitch history (1728 samples).
pub const WARMUP_SAMPLES: usize = 6 * FRAME;

/// RNNoise expects samples scaled like 16-bit PCM.
const PCM_SCALE: f32 = 32_768.0;

/// The loudest sample the network is given: 60 dB over full scale. Its
/// Fourier transform fails on numbers that overflow when squared and on
/// what is not a number, and the library behind it does not check for that
/// failure: it would be undefined behaviour. The chain keeps its input far
/// below this; the limit is here as well because gains and filters sit
/// between the chain's input and this stage.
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

pub struct Denoiser {
    state: Box<DenoiseState<'static>>,
    input: [f32; FRAME],
    output: [f32; FRAME],
    pos: usize,
    dry: [f32; LATENCY_SAMPLES],
    dry_pos: usize,
    wet: Smoothed,
    voice_probability: f32,
}

impl Denoiser {
    pub fn new(settings: &DenoiseSettings) -> Self {
        let mut denoiser = Self {
            state: DenoiseState::new(),
            input: [0.0; FRAME],
            output: [0.0; FRAME],
            pos: 0,
            dry: [0.0; LATENCY_SAMPLES],
            dry_pos: 0,
            wet: Smoothed::new(0.0, 0.03, SAMPLE_RATE),
            voice_probability: 0.0,
        };
        denoiser.set(settings);
        denoiser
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
        self.voice_probability
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = if x.is_finite() {
            x.clamp(-INPUT_LIMIT, INPUT_LIMIT)
        } else {
            0.0
        };
        let cleaned = self.output[self.pos] * (1.0 / PCM_SCALE);
        let original = self.dry[self.dry_pos];
        self.dry[self.dry_pos] = x;
        self.dry_pos = (self.dry_pos + 1) % LATENCY_SAMPLES;

        self.input[self.pos] = x * PCM_SCALE;
        self.pos += 1;
        if self.pos == FRAME {
            self.pos = 0;
            self.voice_probability = self.state.process_frame(&mut self.output, &self.input);
        }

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
        let mut denoiser = Denoiser::new(&settings);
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
        for n in LATENCY_SAMPLES..input.len() {
            assert_eq!(output[n], input[n - LATENCY_SAMPLES]);
        }
    }

    /// The dry signal is only mixed correctly if the network's own delay is
    /// what [`LATENCY_SAMPLES`] assumes. The network scales frequency bands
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
        assert_eq!(best, LATENCY_SAMPLES);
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
        let mut lowpass = Biquad::new(Coeffs::lowpass(SAMPLE_RATE, 400.0, 0.5));
        noise(0.02, len, 11)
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
}
