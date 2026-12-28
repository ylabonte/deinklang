//! Turns the signal into the spectrum that is drawn behind the tone curve.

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

/// Frequency of point `index` of the curve (logarithmic spacing).
pub fn frequency(index: usize) -> f32 {
    let t = index as f32 / (POINTS - 1) as f32;
    MIN_HZ * (MAX_HZ / MIN_HZ).powf(t)
}

/// Keeps the most recent stretch of signal and measures its spectrum.
pub struct Analyzer {
    sample_rate: f32,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// The most recent samples, oldest first.
    recent: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    has_new_samples: bool,
}

impl Analyzer {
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
            has_new_samples: false,
        }
    }

    /// The rate of the signal it was made for.
    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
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

    /// Level in dB at each point of the curve (see [`frequency`]), or
    /// nothing if no samples have arrived since the last call.
    pub fn bands(&mut self) -> Option<[f32; POINTS]> {
        if !std::mem::take(&mut self.has_new_samples) {
            return None;
        }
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

        let mut bands = [FLOOR_DB; POINTS];
        for (index, band) in bands.iter_mut().enumerate() {
            let center = frequency(index);
            if center >= self.sample_rate / 2.0 {
                // A signal at this rate has nothing up there.
                break;
            }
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
            *band = (10.0 * band_power.log10() + tilt).max(FLOOR_DB);
        }
        Some(bands)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amplitude: f32, len: usize) -> Vec<f32> {
        sine_at(48_000.0, freq, amplitude, len)
    }

    fn sine_at(rate: f32, freq: f32, amplitude: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| amplitude * (std::f32::consts::TAU * freq * n as f32 / rate).sin())
            .collect()
    }

    fn bands_of(samples: &[f32]) -> [f32; POINTS] {
        let mut analyzer = Analyzer::new(48_000.0);
        analyzer.push(samples);
        analyzer.bands().unwrap()
    }

    fn loudest_point(bands: &[f32; POINTS]) -> usize {
        (0..POINTS)
            .max_by(|&a, &b| bands[a].total_cmp(&bands[b]))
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
        let bands = bands_of(&sine(1_000.0, 0.5, 8_192));
        let peak = loudest_point(&bands);
        assert!((frequency(peak) / 1_000.0).log2().abs() < 0.08);
        assert!((bands[peak] - (-6.0)).abs() < 1.0);
        // Two octaves away there is nothing.
        let far = (0..POINTS).find(|&i| frequency(i) > 4_000.0).unwrap();
        assert!(bands[far] < -80.0);
    }

    #[test]
    fn a_tone_shows_where_it_belongs_at_any_rate() {
        for rate in [16_000.0, 44_100.0, 96_000.0] {
            let mut analyzer = Analyzer::new(rate);
            assert_eq!(analyzer.sample_rate(), rate);
            analyzer.push(&sine_at(rate, 1_000.0, 0.5, 8_192));
            let bands = analyzer.bands().unwrap();
            let peak = loudest_point(&bands);
            assert!((frequency(peak) / 1_000.0).log2().abs() < 0.08, "{rate}");
            assert!((bands[peak] - (-6.0)).abs() < 1.5, "{rate}");
            // Above half the rate there is no signal, and none is shown.
            let above = (0..POINTS).filter(|&point| frequency(point) >= rate / 2.0);
            assert!(above.map(|point| bands[point]).all(|db| db == FLOOR_DB));
        }
    }

    #[test]
    fn low_tones_are_found_between_the_bins() {
        let peak = loudest_point(&bands_of(&sine(50.0, 0.5, 8_192)));
        assert!((frequency(peak) / 50.0).log2().abs() < 0.25);
    }

    #[test]
    fn short_blocks_accumulate() {
        let mut analyzer = Analyzer::new(48_000.0);
        for block in sine(1_000.0, 0.5, 8_192).chunks(256) {
            analyzer.push(block);
        }
        let bands = analyzer.bands().unwrap();
        assert!((bands[loudest_point(&bands)] - (-6.0)).abs() < 1.0);
    }

    #[test]
    fn there_is_nothing_new_without_new_samples() {
        let mut analyzer = Analyzer::new(48_000.0);
        assert!(analyzer.bands().is_none());
        analyzer.push(&[]);
        assert!(analyzer.bands().is_none());
        analyzer.push(&sine(1_000.0, 0.5, 100));
        assert!(analyzer.bands().is_some());
        assert!(analyzer.bands().is_none());
    }
}
