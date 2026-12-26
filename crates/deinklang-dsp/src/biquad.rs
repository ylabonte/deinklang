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

/// Whether a signal at `sample_rate` has room for a filter at `freq_hz`:
/// only below half the sample rate, the highest frequency it can hold.
///
/// A filter that is asked for at or above that does nothing, whatever kind
/// it is: every constructor below returns [`Coeffs::IDENTITY`] for it.
/// There is nothing left of what a high shelf, a bell or the upper band of
/// the de-esser would work on, and a low cut or a low shelf up there would
/// no longer shape the signal but only turn all of it down or up. This
/// matters at the low rates of telephony: at 8 kHz the "air" band (9.5 kHz)
/// and the de-esser's band (from 4.8 kHz) do not exist. A frequency that
/// is no number counts as out of range too.
pub fn in_band(sample_rate: f32, freq_hz: f32) -> bool {
    freq_hz < sample_rate / 2.0
}

/// The largest number a filter section remembers or puts out: far above
/// what the largest gains the Windows effect accepts can make of the
/// chain's loudest input (4 × 10^12), and small enough that the stages
/// behind can still square it. What it puts out is bounded as well as
/// what it remembers because sections stand in a row: a band at +24 dB
/// passes on up to sixteen times what it gets, and so would the next.
///
/// A section is stable as long as its coefficients stay, but its memory
/// means something else to every new set of them. Settings that jump
/// between the lowest and the highest frequencies block after block can
/// make it grow with every jump, and without a bound it grows until it is
/// no number any more; with one, it comes back by itself once the settings
/// rest. (Seen with settings written straight into the Windows effect's
/// shared block: at 22.05, 24 and 32 kHz, while a frequency above half
/// the sample rate still meant a filter just below it.)
const STATE_LIMIT: f64 = 1.0e15;

impl Coeffs {
    /// Passes the signal through unchanged.
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    /// The two numbers every formula starts from, or `None` if the filter
    /// has no room at this sample rate (see [`in_band`]).
    fn prepare(sample_rate: f32, freq_hz: f32, q: f32) -> Option<(f64, f64)> {
        if !in_band(sample_rate, freq_hz) {
            return None;
        }
        let fs = f64::from(sample_rate);
        // Right below half the sample rate the formulas run out of
        // precision; the last hundredth is treated as its lower end.
        let f0 = f64::from(freq_hz).clamp(10.0, fs * 0.49);
        let w0 = 2.0 * PI * f0 / fs;
        let alpha = w0.sin() / (2.0 * f64::from(q).max(0.05));
        Some((w0.cos(), alpha))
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
        let Some((cos, alpha)) = Self::prepare(sample_rate, freq_hz, q) else {
            return Self::IDENTITY;
        };
        Self::normalised(
            [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0],
            [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
        )
    }

    pub fn highpass(sample_rate: f32, freq_hz: f32, q: f32) -> Self {
        let Some((cos, alpha)) = Self::prepare(sample_rate, freq_hz, q) else {
            return Self::IDENTITY;
        };
        Self::normalised(
            [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0],
            [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
        )
    }

    /// Bell filter: boosts or cuts around `freq_hz`.
    pub fn peaking(sample_rate: f32, freq_hz: f32, gain_db: f32, q: f32) -> Self {
        let Some((cos, alpha)) = Self::prepare(sample_rate, freq_hz, q) else {
            return Self::IDENTITY;
        };
        let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
        Self::normalised(
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        )
    }

    /// Shelf that boosts or cuts everything below `freq_hz`.
    pub fn low_shelf(sample_rate: f32, freq_hz: f32, gain_db: f32, q: f32) -> Self {
        let Some((cos, alpha)) = Self::prepare(sample_rate, freq_hz, q) else {
            return Self::IDENTITY;
        };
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
        let Some((cos, alpha)) = Self::prepare(sample_rate, freq_hz, q) else {
            return Self::IDENTITY;
        };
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
        let y = (c.b0 * x + self.z1).clamp(-STATE_LIMIT, STATE_LIMIT);
        let mut z1 = (c.b1 * x - c.a1 * y + self.z2).clamp(-STATE_LIMIT, STATE_LIMIT);
        let mut z2 = (c.b2 * x - c.a2 * y).clamp(-STATE_LIMIT, STATE_LIMIT);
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

    #[test]
    fn a_filter_at_or_above_half_the_sample_rate_does_nothing() {
        for fs in [8_000.0, 16_000.0, 48_000.0] {
            for freq in [fs / 2.0, fs * 0.6, fs * 4.0, f32::INFINITY, f32::NAN] {
                assert!(!in_band(fs, freq));
                for coeffs in [
                    Coeffs::lowpass(fs, freq, BUTTERWORTH_Q),
                    Coeffs::highpass(fs, freq, BUTTERWORTH_Q),
                    Coeffs::peaking(fs, freq, 12.0, 4.0),
                    Coeffs::low_shelf(fs, freq, -12.0, 0.3),
                    Coeffs::high_shelf(fs, freq, 12.0, 0.7),
                ] {
                    assert_eq!(coeffs, Coeffs::IDENTITY, "{freq} Hz at {fs} Hz");
                }
            }
            // Below it the filter is there.
            assert!(in_band(fs, fs * 0.499));
            assert_ne!(Coeffs::peaking(fs, fs * 0.499, 12.0, 4.0), Coeffs::IDENTITY);
            assert_ne!(Coeffs::peaking(fs, -5.0, 12.0, 4.0), Coeffs::IDENTITY);
        }
    }

    /// Whether both poles of a section are inside the unit circle.
    fn stable(c: &Coeffs) -> bool {
        c.a2.abs() < 1.0 && c.a1.abs() < 1.0 + c.a2
    }

    #[test]
    fn every_filter_there_is_room_for_is_stable() {
        for fs in [8_000.0_f32, 16_000.0, 48_000.0, 192_000.0] {
            // From far below the lowest sensible frequency to the last
            // number below half the sample rate.
            let top = (fs / 2.0).next_down();
            for freq in [
                0.0,
                1.0,
                20.0,
                fs * 0.25,
                fs * 0.45,
                fs * 0.49,
                fs * 0.4999,
                top,
            ] {
                for q in [0.0, 0.1, BUTTERWORTH_Q, 10.0, 1_000.0] {
                    let mut all = vec![Coeffs::lowpass(fs, freq, q), Coeffs::highpass(fs, freq, q)];
                    for gain in [-24.0, -1.0, 0.0, 24.0] {
                        all.push(Coeffs::peaking(fs, freq, gain, q));
                        all.push(Coeffs::low_shelf(fs, freq, gain, q));
                        all.push(Coeffs::high_shelf(fs, freq, gain, q));
                    }
                    for coeffs in all {
                        assert!(stable(&coeffs), "{freq} Hz at {fs} Hz, Q {q}: {coeffs:?}");
                        let response = coeffs.magnitude_db(fs, fs / 4.0);
                        assert!(response.is_finite(), "{freq} Hz at {fs} Hz, Q {q}");
                    }
                }
            }
        }
    }

    /// One section, fed with noise, while its settings jump between the
    /// ends of their ranges every 960 samples. Returns the section and the
    /// largest sample that came out.
    fn after_jumping_settings(fs: f32, rounds: usize) -> (Biquad, f32) {
        let mut state = 2_u32;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        let mut filter = Biquad::default();
        let mut largest = 0.0_f32;
        for _ in 0..rounds {
            let freq = if next() % 2 == 0 { 20.0 } else { fs * 0.49 };
            let gain = if next() % 2 == 0 { -24.0 } else { 24.0 };
            let q = if next() % 2 == 0 { 0.1 } else { 10.0 };
            filter.set_coeffs(match next() % 5 {
                0 => Coeffs::peaking(fs, freq, gain, q),
                1 => Coeffs::low_shelf(fs, freq, gain, q),
                2 => Coeffs::high_shelf(fs, freq, gain, q),
                3 => Coeffs::highpass(fs, freq, q),
                _ => Coeffs::lowpass(fs, freq, q),
            });
            for _ in 0..960 {
                let x = (next() >> 8) as f32 / (1 << 23) as f32 - 1.0;
                largest = largest.max(filter.process(x).abs());
            }
        }
        (filter, largest)
    }

    /// Every section is stable, but what one remembers means something
    /// else to the next set of coefficients, and from jump to jump it can
    /// grow. Without the bound this run ends in infinity after 90 rounds.
    #[test]
    fn jumping_settings_do_not_let_a_section_grow_without_bound() {
        let (_, largest) = after_jumping_settings(192_000.0, 400);
        // It did grow, which is what this is about ...
        assert!(largest > 1.0e9, "{largest}");
        // ... and stopped where the stages behind can still compute.
        assert!(f64::from(largest) <= STATE_LIMIT, "{largest}");
    }

    #[test]
    fn a_row_of_sections_puts_out_no_more_than_one_of_them() {
        // +24 dB for everything above 100 Hz, five times in a row, and a
        // signal that is at the bound after the first.
        let boost = Coeffs::high_shelf(FS, 100.0, 24.0, BUTTERWORTH_Q);
        let mut row = [Biquad::new(boost); 5];
        let mut largest = 0.0_f32;
        for x in sine(5_000.0, 1.0e14, FS, 4_800) {
            let y = row.iter_mut().fold(x, |x, section| section.process(x));
            largest = largest.max(y.abs());
        }
        assert!(largest > 1.0e14, "{largest}");
        assert!(f64::from(largest) <= STATE_LIMIT, "{largest}");
    }

    /// The bound is out of the way of every signal the chain can make:
    /// the loudest of them comes out as the same signal does at an
    /// ordinary level, only that much larger. (By a power of two, which
    /// changes no digit of a number, so the two are equal to the bit.)
    #[test]
    fn the_loudest_signal_the_chain_can_make_passes_as_any_other() {
        let loud = 2.0_f32.powi(42);
        assert!(loud > 4.0e12);
        for coeffs in [
            Coeffs::highpass(FS, 75.0, BUTTERWORTH_Q),
            Coeffs::peaking(FS, 3_600.0, -24.0, 0.8),
            Coeffs::low_shelf(FS, 180.0, -24.0, 0.7),
        ] {
            let (mut ordinary, mut large) = (Biquad::new(coeffs), Biquad::new(coeffs));
            for x in sine(1_000.0, 0.9, FS, 4_800) {
                assert_eq!(large.process(x * loud), ordinary.process(x) * loud);
            }
        }
    }

    #[test]
    fn a_section_that_hit_the_bound_comes_back_once_the_settings_rest() {
        for resting in [
            Coeffs::highpass(192_000.0, 75.0, BUTTERWORTH_Q),
            Coeffs::peaking(192_000.0, 3_600.0, 6.0, 0.8),
            Coeffs::high_shelf(192_000.0, 94_000.0, -24.0, 10.0),
        ] {
            let (mut filter, largest) = after_jumping_settings(192_000.0, 400);
            assert!(largest > 1.0e9, "{largest}");
            filter.set_coeffs(resting);
            for _ in 0..192_000 {
                filter.process(0.0);
            }
            let after: Vec<f32> = sine(1_000.0, 0.5, 192_000.0, 19_200)
                .into_iter()
                .map(|x| filter.process(x))
                .collect();
            let mut fresh = Biquad::new(resting);
            let expected: Vec<f32> = sine(1_000.0, 0.5, 192_000.0, 19_200)
                .into_iter()
                .map(|x| fresh.process(x))
                .collect();
            for (a, e) in after.iter().zip(&expected).skip(9_600) {
                assert!((a - e).abs() < 1e-3, "{resting:?}: {a} instead of {e}");
            }
        }
    }
}
