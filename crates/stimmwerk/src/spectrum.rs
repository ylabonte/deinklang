//! The spectrum shown behind the tone curve.

use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

/// Samples per analysis; 4096 at 48 kHz resolves 12 Hz, enough to draw the
/// lows on a logarithmic axis.
const FFT_SIZE: usize = 4_096;
/// Number of points of the displayed curve.
pub const POINTS: usize = 128;
pub const MIN_HZ: f32 = 30.0;
pub const MAX_HZ: f32 = 20_000.0;
/// Level of an empty spectrum.
pub const FLOOR_DB: f32 = -110.0;
/// Speech falls by roughly this much per octave. Tilting the display around
/// 1 kHz makes a natural voice look level instead of bass-heavy.
const TILT_DB_PER_OCTAVE: f32 = 3.0;
/// How fast the display falls after the signal is gone.
const FALL_DB_PER_S: f32 = 36.0;
/// How quickly the display follows a rising signal (per second).
const RISE_RATE: f32 = 28.0;

/// Frequency of point `index` of the curve (logarithmic spacing).
pub fn frequency(index: usize) -> f32 {
    let t = index as f32 / (POINTS - 1) as f32;
    MIN_HZ * (MAX_HZ / MIN_HZ).powf(t)
}

pub struct Spectrum {
    sample_rate: f32,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// The most recent samples, oldest first.
    recent: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    levels: [f32; POINTS],
    has_new_samples: bool,
}

impl Spectrum {
    pub fn new(sample_rate: f32) -> Self {
        let window = (0..FFT_SIZE)
            .map(|n| {
                let phase = std::f32::consts::TAU * n as f32 / FFT_SIZE as f32;
                0.5 - 0.5 * phase.cos()
            })
            .collect();
        Self {
            sample_rate,
            fft: FftPlanner::new().plan_fft_forward(FFT_SIZE),
            window,
            recent: vec![0.0; FFT_SIZE],
            scratch: vec![Complex::default(); FFT_SIZE],
            levels: [FLOOR_DB; POINTS],
            has_new_samples: false,
        }
    }

    /// Adds newly arrived samples.
    pub fn push(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let keep = samples.len().min(FFT_SIZE);
        self.recent.rotate_left(keep);
        self.recent[FFT_SIZE - keep..].copy_from_slice(&samples[samples.len() - keep..]);
        self.has_new_samples = true;
    }

    /// Level in dB of each point of the curve; see [`frequency`].
    pub fn levels(&self) -> &[f32; POINTS] {
        &self.levels
    }

    /// Advances the display by `dt` seconds; call once per frame.
    pub fn update(&mut self, dt: f32) {
        let fall = FALL_DB_PER_S * dt;
        if !self.has_new_samples {
            for level in &mut self.levels {
                *level = (*level - fall).max(FLOOR_DB);
            }
            return;
        }
        self.has_new_samples = false;

        for ((slot, &sample), &window) in
            self.scratch.iter_mut().zip(&self.recent).zip(&self.window)
        {
            *slot = Complex::new(sample * window, 0.0);
        }
        self.fft.process(&mut self.scratch);

        // A full-scale sine reads 0 dB: the Hann window halves the amplitude
        // and the transform spreads it over N/2.
        let scale = 4.0 / FFT_SIZE as f32;
        let bin_hz = self.sample_rate / FFT_SIZE as f32;
        let power = |bin: usize| (self.scratch[bin].norm_sqr() * scale * scale).max(1e-12);
        let step = (MAX_HZ / MIN_HZ).powf(0.5 / (POINTS - 1) as f32);
        let rise = (RISE_RATE * dt).min(1.0);

        for (index, level) in self.levels.iter_mut().enumerate() {
            let center = frequency(index);
            let first = (center / step / bin_hz).ceil() as usize;
            let last = ((center * step / bin_hz).floor() as usize).min(FFT_SIZE / 2 - 1);
            let band_power = if first <= last {
                // Several bins fall into this point: show the strongest.
                (first..=last).map(power).fold(0.0_f32, f32::max)
            } else {
                // Fewer than one bin per point (the lows): interpolate.
                let position = (center / bin_hz).clamp(1.0, (FFT_SIZE / 2 - 2) as f32);
                let below = position.floor() as usize;
                let t = position - below as f32;
                power(below) * (1.0 - t) + power(below + 1) * t
            };
            let tilt = TILT_DB_PER_OCTAVE * (center / 1_000.0).log2();
            let target = (10.0 * band_power.log10() + tilt).max(FLOOR_DB);

            *level = if target > *level {
                *level + (target - *level) * rise
            } else {
                target.max(*level - fall)
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amplitude: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| amplitude * (std::f32::consts::TAU * freq * n as f32 / 48_000.0).sin())
            .collect()
    }

    fn settled(samples: &[f32]) -> Spectrum {
        let mut spectrum = Spectrum::new(48_000.0);
        for _ in 0..20 {
            spectrum.push(samples);
            spectrum.update(0.1);
        }
        spectrum
    }

    fn loudest_point(spectrum: &Spectrum) -> usize {
        (0..POINTS)
            .max_by(|&a, &b| spectrum.levels()[a].total_cmp(&spectrum.levels()[b]))
            .unwrap()
    }

    #[test]
    fn points_span_the_range_logarithmically() {
        assert!((frequency(0) - MIN_HZ).abs() < 1e-3);
        assert!((frequency(POINTS - 1) - MAX_HZ).abs() < 1.0);
        let ratio = frequency(11) / frequency(10);
        assert!((frequency(101) / frequency(100) - ratio).abs() < 1e-4);
    }

    #[test]
    fn a_tone_shows_at_its_frequency_and_level() {
        // 1 kHz is where the tilt is zero.
        let spectrum = settled(&sine(1_000.0, 0.5, 8_192));
        let peak = loudest_point(&spectrum);
        assert!((frequency(peak) / 1_000.0).log2().abs() < 0.08);
        assert!((spectrum.levels()[peak] - (-6.0)).abs() < 1.0);
        // Two octaves away there is nothing.
        let far = (0..POINTS).find(|&i| frequency(i) > 4_000.0).unwrap();
        assert!(spectrum.levels()[far] < -80.0);
    }

    #[test]
    fn low_tones_are_found_between_the_bins() {
        let spectrum = settled(&sine(50.0, 0.5, 8_192));
        let peak = loudest_point(&spectrum);
        assert!((frequency(peak) / 50.0).log2().abs() < 0.25);
    }

    #[test]
    fn falls_when_the_signal_stops() {
        let mut spectrum = settled(&sine(1_000.0, 0.5, 8_192));
        let peak = loudest_point(&spectrum);
        let before = spectrum.levels()[peak];
        spectrum.update(0.5);
        assert!((before - spectrum.levels()[peak] - FALL_DB_PER_S * 0.5).abs() < 0.01);
        for _ in 0..100 {
            spectrum.update(0.5);
        }
        assert!(spectrum.levels().iter().all(|&l| l == FLOOR_DB));
    }

    #[test]
    fn short_blocks_accumulate() {
        let tone = sine(1_000.0, 0.5, 8_192);
        let mut spectrum = Spectrum::new(48_000.0);
        for block in tone.chunks(256) {
            spectrum.push(block);
        }
        for _ in 0..20 {
            spectrum.has_new_samples = true;
            spectrum.update(0.1);
        }
        let peak = loudest_point(&spectrum);
        assert!((spectrum.levels()[peak] - (-6.0)).abs() < 1.0);
    }
}
