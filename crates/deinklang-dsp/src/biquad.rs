//! Second-order filter sections (Audio EQ Cookbook formulas).

use std::f64::consts::PI;

/// Normalised biquad coefficients (`a0 == 1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

/// Butterworth Q of a single second-order section.
pub const BUTTERWORTH_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;

impl Coeffs {
    /// Passes the signal through unchanged.
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    fn prepare(sample_rate: f32, freq_hz: f32, q: f32) -> (f64, f64) {
        let fs = f64::from(sample_rate);
        let f0 = f64::from(freq_hz).clamp(10.0, fs * 0.49);
        let w0 = 2.0 * PI * f0 / fs;
        let alpha = w0.sin() / (2.0 * f64::from(q).max(0.05));
        (w0.cos(), alpha)
    }

    fn normalised(b: [f64; 3], a: [f64; 3]) -> Self {
        Self {
            b0: b[0] / a[0],
            b1: b[1] / a[0],
            b2: b[2] / a[0],
            a1: a[1] / a[0],
            a2: a[2] / a[0],
        }
    }

    pub fn lowpass(sample_rate: f32, freq_hz: f32, q: f32) -> Self {
        let (cos, alpha) = Self::prepare(sample_rate, freq_hz, q);
        Self::normalised(
            [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0],
            [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
        )
    }

    pub fn highpass(sample_rate: f32, freq_hz: f32, q: f32) -> Self {
        let (cos, alpha) = Self::prepare(sample_rate, freq_hz, q);
        Self::normalised(
            [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0],
            [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
        )
    }

    /// Bell filter: boosts or cuts around `freq_hz`.
    pub fn peaking(sample_rate: f32, freq_hz: f32, gain_db: f32, q: f32) -> Self {
        let (cos, alpha) = Self::prepare(sample_rate, freq_hz, q);
        let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
        Self::normalised(
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        )
    }

    /// Shelf that boosts or cuts everything below `freq_hz`.
    pub fn low_shelf(sample_rate: f32, freq_hz: f32, gain_db: f32, q: f32) -> Self {
        let (cos, alpha) = Self::prepare(sample_rate, freq_hz, q);
        let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
        let k = 2.0 * a.sqrt() * alpha;
        Self::normalised(
            [
                a * ((a + 1.0) - (a - 1.0) * cos + k),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - k),
            ],
            [
                (a + 1.0) + (a - 1.0) * cos + k,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - k,
            ],
        )
    }

    /// Shelf that boosts or cuts everything above `freq_hz`.
    pub fn high_shelf(sample_rate: f32, freq_hz: f32, gain_db: f32, q: f32) -> Self {
        let (cos, alpha) = Self::prepare(sample_rate, freq_hz, q);
        let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
        let k = 2.0 * a.sqrt() * alpha;
        Self::normalised(
            [
                a * ((a + 1.0) + (a - 1.0) * cos + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - k),
            ],
            [
                (a + 1.0) - (a - 1.0) * cos + k,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - k,
            ],
        )
    }

    /// Gain of the filter at `freq_hz` in decibels (for drawing response curves).
    pub fn magnitude_db(&self, sample_rate: f32, freq_hz: f32) -> f32 {
        let w = 2.0 * PI * f64::from(freq_hz) / f64::from(sample_rate);
        let (c1, s1) = (w.cos(), w.sin());
        let (c2, s2) = ((2.0 * w).cos(), (2.0 * w).sin());
        let num_re = self.b0 + self.b1 * c1 + self.b2 * c2;
        let num_im = -(self.b1 * s1 + self.b2 * s2);
        let den_re = 1.0 + self.a1 * c1 + self.a2 * c2;
        let den_im = -(self.a1 * s1 + self.a2 * s2);
        let num = num_re * num_re + num_im * num_im;
        let den = den_re * den_re + den_im * den_im;
        (10.0 * (num / den.max(1e-300)).max(1e-30).log10()) as f32
    }
}

/// One filter section with its state (transposed direct form II).
///
/// State is kept in `f64`: at 48 kHz a high-pass near 80 Hz has its poles so
/// close to the unit circle that `f32` state adds audible rounding noise.
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    coeffs: Coeffs,
    z1: f64,
    z2: f64,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::new(Coeffs::IDENTITY)
    }
}

impl Biquad {
    pub fn new(coeffs: Coeffs) -> Self {
        Self {
            coeffs,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Replaces the coefficients and keeps the state, so a moving control
    /// does not restart the filter.
    pub fn set_coeffs(&mut self, coeffs: Coeffs) {
        self.coeffs = coeffs;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let c = &self.coeffs;
        let x = f64::from(x);
        let y = c.b0 * x + self.z1;
        let mut z1 = c.b1 * x - c.a1 * y + self.z2;
        let mut z2 = c.b2 * x - c.a2 * y;
        // Decaying state would otherwise turn into denormals during silence,
        // which are an order of magnitude slower to compute.
        if z1.abs() < 1e-30 {
            z1 = 0.0;
        }
        if z2.abs() < 1e-30 {
            z2 = 0.0;
        }
        self.z1 = z1;
        self.z2 = z2;
        y as f32
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use std::f32::consts::TAU;

    /// A sine of the given peak amplitude.
    pub fn sine(freq_hz: f32, amplitude: f32, sample_rate: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| amplitude * (TAU * freq_hz * n as f32 / sample_rate).sin())
            .collect()
    }

    pub fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    pub fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0_f32, |m, s| m.max(s.abs()))
    }

    /// Deterministic white noise in `[-amplitude, amplitude]`.
    pub fn noise(amplitude: f32, len: usize, seed: u32) -> Vec<f32> {
        let mut state = seed.max(1);
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                amplitude * ((state as f32 / u32::MAX as f32) * 2.0 - 1.0)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::{rms, sine};
    use super::*;
    use crate::util::lin_to_db;

    const FS: f32 = 48_000.0;

    /// Measures the steady-state gain of a filter with a sine.
    fn measured_gain_db(coeffs: Coeffs, freq_hz: f32) -> f32 {
        let mut filter = Biquad::new(coeffs);
        let input = sine(freq_hz, 0.5, FS, 48_000);
        let output: Vec<f32> = input.iter().map(|&x| filter.process(x)).collect();
        lin_to_db(rms(&output[24_000..]) / rms(&input[24_000..]))
    }

    #[test]
    fn highpass_removes_rumble() {
        let c = Coeffs::highpass(FS, 80.0, BUTTERWORTH_Q);
        assert!((measured_gain_db(c, 80.0) + 3.0).abs() < 0.2);
        assert!(measured_gain_db(c, 20.0) < -23.0);
        assert!(measured_gain_db(c, 1_000.0).abs() < 0.1);
    }

    #[test]
    fn lowpass_removes_highs() {
        let c = Coeffs::lowpass(FS, 1_000.0, BUTTERWORTH_Q);
        assert!((measured_gain_db(c, 1_000.0) + 3.0).abs() < 0.2);
        assert!(measured_gain_db(c, 8_000.0) < -35.0);
        assert!(measured_gain_db(c, 100.0).abs() < 0.1);
    }

    #[test]
    fn peaking_hits_its_gain() {
        let c = Coeffs::peaking(FS, 3_500.0, 6.0, 1.0);
        assert!((measured_gain_db(c, 3_500.0) - 6.0).abs() < 0.1);
        assert!(measured_gain_db(c, 100.0).abs() < 0.2);
        let c = Coeffs::peaking(FS, 300.0, -4.0, 1.0);
        assert!((measured_gain_db(c, 300.0) + 4.0).abs() < 0.1);
    }

    #[test]
    fn shelves_reach_their_gain() {
        let c = Coeffs::low_shelf(FS, 200.0, 5.0, BUTTERWORTH_Q);
        assert!((measured_gain_db(c, 30.0) - 5.0).abs() < 0.3);
        assert!(measured_gain_db(c, 5_000.0).abs() < 0.1);
        let c = Coeffs::high_shelf(FS, 8_000.0, -6.0, BUTTERWORTH_Q);
        assert!((measured_gain_db(c, 20_000.0) + 6.0).abs() < 0.3);
        assert!(measured_gain_db(c, 200.0).abs() < 0.1);
    }

    #[test]
    fn magnitude_matches_measurement() {
        let c = Coeffs::peaking(FS, 2_000.0, 4.5, 0.8);
        for f in [200.0, 1_000.0, 2_000.0, 6_000.0] {
            assert!((c.magnitude_db(FS, f) - measured_gain_db(c, f)).abs() < 0.05);
        }
        assert!(Coeffs::IDENTITY.magnitude_db(FS, 1_000.0).abs() < 1e-6);
    }

    #[test]
    fn silence_does_not_leave_denormals() {
        let mut filter = Biquad::new(Coeffs::highpass(FS, 80.0, BUTTERWORTH_Q));
        filter.process(1.0);
        for _ in 0..2_000_000 {
            filter.process(0.0);
        }
        assert_eq!(filter.z1, 0.0);
        assert_eq!(filter.z2, 0.0);
    }

    #[test]
    fn a_new_curve_carries_on_where_the_old_one_was() {
        let lowpass = Coeffs::lowpass(FS, 1_000.0, BUTTERWORTH_Q);
        let mut filter = Biquad::new(Coeffs::highpass(FS, 80.0, BUTTERWORTH_Q));
        for x in sine(100.0, 0.5, FS, 1_000) {
            filter.process(x);
        }
        // The new curve with everything the filter remembers.
        let mut expected = Biquad {
            coeffs: lowpass,
            ..filter
        };
        assert!(filter.z1 != 0.0 && filter.z2 != 0.0);
        filter.set_coeffs(lowpass);
        for x in sine(300.0, 0.5, FS, 1_000) {
            assert_eq!(filter.process(x), expected.process(x));
        }
    }
}
