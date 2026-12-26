//! De-esser: turns down the treble only while a sibilant ("s", "sh", "z")
//! is being spoken.
//!
//! The signal is split into two bands. A sibilant is recognised by two things
//! together: most of the energy sits in the upper band, and that band is loud
//! compared to the voice itself. The level of the voice is tracked while it
//! speaks, so the stage behaves the same for loud and quiet speech and needs
//! no absolute threshold. Soft consonants ("f", "th") stay untouched; they
//! carry intelligibility and are never what makes a voice sound sharp.

use serde::{Deserialize, Serialize};

use crate::biquad::{BUTTERWORTH_Q, Biquad, Coeffs, in_band};
use crate::util::{db_to_lin, power_to_db, smoothing_coeff};

const DETECTOR_ATTACK_S: f32 = 0.001;
const DETECTOR_RELEASE_S: f32 = 0.015;
const GAIN_ATTACK_S: f32 = 0.001;
const GAIN_RELEASE_S: f32 = 0.025;
/// How the level of the voice is tracked: quick to rise with a vowel, slow to
/// fall, so it survives the pauses and consonants in between.
const VOICE_ATTACK_S: f32 = 0.030;
const VOICE_RELEASE_S: f32 = 4.0;
/// Signal this far below the tracked level is a pause: the level is held
/// rather than released, so the first consonant after a long silence is
/// still measured against the voice.
const PAUSE_BELOW_VOICE: f32 = 0.001;
/// Below this level in the upper band there is nothing worth reducing; it
/// keeps the stage from working on the noise floor.
const FLOOR_DB: f32 = -65.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeEsserSettings {
    pub enabled: bool,
    /// Frequency where the signal is split; everything above is the band
    /// that gets reduced.
    pub split_hz: f32,
    /// Share of the upper band in the total energy (in dB, <= 0) from which
    /// on a sound counts as a sibilant. Vowels are around -25 dB, a sharp
    /// "s" close to 0 dB.
    pub threshold_db: f32,
    /// How loud the upper band may get during a sibilant, relative to the
    /// level of the voice. Whatever exceeds it is turned down.
    pub level_db: f32,
    /// Largest reduction of the upper band in dB.
    pub range_db: f32,
}

impl Default for DeEsserSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            split_hz: 4_800.0,
            threshold_db: -9.0,
            level_db: -18.0,
            range_db: 6.0,
        }
    }
}

pub struct DeEsser {
    sample_rate: f32,
    settings: DeEsserSettings,
    /// Whether there is an upper band at all: not if the split is at or
    /// above half the sample rate (see [`in_band`]). Without one the stage
    /// has nothing to turn down and passes the signal as it is.
    has_band: bool,
    // Two cascaded Butterworth sections per band (Linkwitz-Riley, 24 dB per
    // octave): the bands add up to a flat response again.
    low: [Biquad; 2],
    high: [Biquad; 2],
    detector_attack: f32,
    detector_release: f32,
    gain_attack: f32,
    gain_release: f32,
    voice_attack: f32,
    voice_release: f32,
    high_power: f32,
    full_power: f32,
    voice_power: f32,
    reduction_db: f32,
}

impl DeEsser {
    pub fn new(sample_rate: f32, settings: &DeEsserSettings) -> Self {
        let mut deesser = Self {
            sample_rate,
            settings: *settings,
            has_band: true,
            low: [Biquad::default(); 2],
            high: [Biquad::default(); 2],
            detector_attack: smoothing_coeff(DETECTOR_ATTACK_S, sample_rate),
            detector_release: smoothing_coeff(DETECTOR_RELEASE_S, sample_rate),
            gain_attack: smoothing_coeff(GAIN_ATTACK_S, sample_rate),
            gain_release: smoothing_coeff(GAIN_RELEASE_S, sample_rate),
            voice_attack: smoothing_coeff(VOICE_ATTACK_S, sample_rate),
            voice_release: smoothing_coeff(VOICE_RELEASE_S, sample_rate),
            high_power: 0.0,
            full_power: 0.0,
            voice_power: 0.0,
            reduction_db: 0.0,
        };
        deesser.set(settings);
        deesser
    }

    pub fn set(&mut self, settings: &DeEsserSettings) {
        self.settings = *settings;
        self.has_band = in_band(self.sample_rate, settings.split_hz);
        let low = Coeffs::lowpass(self.sample_rate, settings.split_hz, BUTTERWORTH_Q);
        let high = Coeffs::highpass(self.sample_rate, settings.split_hz, BUTTERWORTH_Q);
        for section in &mut self.low {
            section.set_coeffs(low);
        }
        for section in &mut self.high {
            section.set_coeffs(high);
        }
    }

    /// Current reduction of the upper band in dB (0 = none).
    pub fn reduction_db(&self) -> f32 {
        self.reduction_db
    }

    #[inline]
    fn follow(&self, state: f32, input: f32) -> f32 {
        let coeff = if input > state {
            self.detector_attack
        } else {
            self.detector_release
        };
        (input + (state - input) * coeff).max(1e-12)
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        if !self.has_band {
            self.reduction_db = 0.0;
            return x;
        }
        // The filters always run so that enabling the stage does not start
        // them from an empty state (which would click).
        let low = self.low[0].process(x);
        let low = self.low[1].process(low);
        let high = self.high[0].process(x);
        let high = self.high[1].process(high);

        self.high_power = self.follow(self.high_power, high * high);
        self.full_power = self.follow(self.full_power, x * x);
        let voice_coeff = if self.full_power > self.voice_power {
            self.voice_attack
        } else if self.full_power > self.voice_power * PAUSE_BELOW_VOICE {
            self.voice_release
        } else {
            1.0
        };
        self.voice_power =
            (self.full_power + (self.voice_power - self.full_power) * voice_coeff).max(1e-12);

        let high_db = power_to_db(self.high_power);
        let target = if self.settings.enabled && high_db > FLOOR_DB {
            // How clearly it is a sibilant, and how much too loud it is.
            let share_excess = high_db - power_to_db(self.full_power) - self.settings.threshold_db;
            let level_excess = high_db - power_to_db(self.voice_power) - self.settings.level_db;
            share_excess
                .min(level_excess)
                .clamp(0.0, self.settings.range_db.max(0.0))
        } else {
            0.0
        };
        let coeff = if target > self.reduction_db {
            self.gain_attack
        } else {
            self.gain_release
        };
        self.reduction_db = target + (self.reduction_db - target) * coeff;

        low + high * db_to_lin(-self.reduction_db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biquad::test_util::{noise, rms, sine};
    use crate::util::lin_to_db;

    const FS: f32 = 48_000.0;

    fn run(deesser: &mut DeEsser, input: &[f32]) -> Vec<f32> {
        input.iter().map(|&x| deesser.process(x)).collect()
    }

    /// Something like an "s": noise with nearly all energy above 5 kHz.
    fn sibilant(amplitude: f32, len: usize) -> Vec<f32> {
        let mut filter = [Biquad::new(Coeffs::highpass(FS, 5_500.0, BUTTERWORTH_Q)); 2];
        noise(amplitude, len, 9)
            .into_iter()
            .map(|x| {
                let x = filter[0].process(x);
                filter[1].process(x)
            })
            .collect()
    }

    /// Something like a vowel: harmonics of 140 Hz falling by 12 dB per octave.
    fn vowel(amplitude: f32, len: usize) -> Vec<f32> {
        let mut out = vec![0.0; len];
        for harmonic in 1..=40 {
            let h = harmonic as f32;
            for (o, s) in out
                .iter_mut()
                .zip(sine(140.0 * h, amplitude / (h * h), FS, len))
            {
                *o += s;
            }
        }
        out
    }

    #[test]
    fn bands_add_up_to_a_flat_response() {
        let mut deesser = DeEsser::new(
            FS,
            &DeEsserSettings {
                enabled: false,
                ..DeEsserSettings::default()
            },
        );
        // Including the split frequency itself, where both bands contribute.
        for freq in [200.0, 2_000.0, 4_800.0, 9_000.0, 15_000.0] {
            let input = sine(freq, 0.3, FS, 24_000);
            let output = run(&mut deesser, &input);
            let gain = lin_to_db(rms(&output[12_000..]) / rms(&input[12_000..]));
            assert!(gain.abs() < 0.05, "{freq} Hz: {gain} dB");
        }
    }

    #[test]
    fn sibilants_are_reduced_by_the_range() {
        let settings = DeEsserSettings::default();
        let mut deesser = DeEsser::new(FS, &settings);
        let input = sibilant(0.3, 24_000);
        let output = run(&mut deesser, &input);
        let gain = lin_to_db(rms(&output[12_000..]) / rms(&input[12_000..]));
        assert!((gain + settings.range_db).abs() < 0.7, "{gain} dB");
    }

    #[test]
    fn works_the_same_at_any_level() {
        for amplitude in [0.5, 0.02] {
            let mut deesser = DeEsser::new(FS, &DeEsserSettings::default());
            run(&mut deesser, &sibilant(amplitude, 24_000));
            assert!(deesser.reduction_db() > 5.0, "amplitude {amplitude}");
        }
    }

    #[test]
    fn vowels_are_left_alone() {
        let mut deesser = DeEsser::new(FS, &DeEsserSettings::default());
        let input = vowel(0.3, 24_000);
        let output = run(&mut deesser, &input);
        assert!(deesser.reduction_db() < 0.01);
        let gain = lin_to_db(rms(&output[12_000..]) / rms(&input[12_000..]));
        assert!(gain.abs() < 0.05, "{gain} dB");
    }

    #[test]
    fn soft_consonants_after_a_vowel_are_spared() {
        // A loud "s" right after a vowel is reduced ...
        let mut deesser = DeEsser::new(FS, &DeEsserSettings::default());
        run(&mut deesser, &vowel(0.3, 24_000));
        run(&mut deesser, &sibilant(0.3, 4_800));
        assert!(deesser.reduction_db() > 5.0, "{}", deesser.reduction_db());

        // ... a soft "f", 30 dB below the voice, is not.
        let mut deesser = DeEsser::new(FS, &DeEsserSettings::default());
        run(&mut deesser, &vowel(0.3, 24_000));
        let mut most = 0.0_f32;
        for x in sibilant(0.3 * db_to_lin(-30.0), 4_800) {
            deesser.process(x);
            most = most.max(deesser.reduction_db());
        }
        assert!(most < 0.5, "{most}");
    }

    #[test]
    fn voice_level_survives_a_long_pause() {
        let mut deesser = DeEsser::new(FS, &DeEsserSettings::default());
        run(&mut deesser, &vowel(0.3, 24_000));
        run(&mut deesser, &vec![0.0; 30 * 48_000]);
        let mut most = 0.0_f32;
        for x in sibilant(0.3 * db_to_lin(-30.0), 4_800) {
            deesser.process(x);
            most = most.max(deesser.reduction_db());
        }
        assert!(most < 0.5, "{most}");
    }

    #[test]
    fn noise_floor_is_left_alone() {
        let mut deesser = DeEsser::new(FS, &DeEsserSettings::default());
        run(&mut deesser, &sibilant(0.0002, 24_000));
        assert!(deesser.reduction_db() < 0.01);
    }

    #[test]
    fn recovers_quickly_after_a_sibilant() {
        let mut deesser = DeEsser::new(FS, &DeEsserSettings::default());
        run(&mut deesser, &sibilant(0.3, 12_000));
        // 150 ms into the following vowel the treble is back.
        run(&mut deesser, &vowel(0.3, 7_200));
        assert!(deesser.reduction_db() < 0.5, "{}", deesser.reduction_db());
    }

    #[test]
    fn without_room_for_the_upper_band_the_signal_passes_as_it_is() {
        // As sharp as the stage can be set, so that it would work on
        // anything it took for its band.
        let eager = |split_hz: f32| DeEsserSettings {
            enabled: true,
            split_hz,
            threshold_db: -120.0,
            level_db: -120.0,
            range_db: 120.0,
        };
        // 8 kHz holds nothing above 4 kHz; the band begins at 4.8 kHz as
        // it comes.
        let input = noise(0.5, 8_000, 3);
        for split_hz in [4_000.0, DeEsserSettings::default().split_hz, 20_000.0] {
            let mut deesser = DeEsser::new(8_000.0, &eager(split_hz));
            assert_eq!(run(&mut deesser, &input), input, "{split_hz} Hz");
            assert_eq!(deesser.reduction_db(), 0.0);
        }

        // A band there is room for is worked on, and one that is moved out
        // of the signal at run time is let go of.
        let mut deesser = DeEsser::new(8_000.0, &eager(2_000.0));
        assert_ne!(run(&mut deesser, &input), input);
        assert!(deesser.reduction_db() > 6.0);
        deesser.set(&eager(4_800.0));
        assert_eq!(run(&mut deesser, &input), input);
        assert_eq!(deesser.reduction_db(), 0.0);
    }

    #[test]
    fn a_split_right_below_half_the_sample_rate_stays_stable() {
        for fs in [8_000.0_f32, 16_000.0] {
            for split_hz in [fs * 0.45, fs * 0.49, (fs / 2.0).next_down()] {
                let settings = DeEsserSettings {
                    split_hz,
                    range_db: 120.0,
                    ..DeEsserSettings::default()
                };
                let mut deesser = DeEsser::new(fs, &settings);
                let loud = run(&mut deesser, &noise(1.0, 2 * fs as usize, 5));
                assert!(loud.iter().all(|y| y.abs() < 4.0), "{split_hz} Hz");
                let silence = run(&mut deesser, &vec![0.0; 2 * fs as usize]);
                assert!(rms(&silence[fs as usize..]) < 1e-6, "{split_hz} Hz");
            }
        }
    }

    #[test]
    fn sibilants_are_reduced_at_16_khz_too() {
        const WIDEBAND: f32 = 16_000.0;
        let settings = DeEsserSettings::default();
        let mut deesser = DeEsser::new(WIDEBAND, &settings);
        // What is left of an "s" at this rate: noise from 5.5 kHz to 8 kHz.
        let mut filter = [Biquad::new(Coeffs::highpass(WIDEBAND, 5_500.0, BUTTERWORTH_Q)); 2];
        let input: Vec<f32> = noise(0.3, 16_000, 9)
            .into_iter()
            .map(|x| {
                let x = filter[0].process(x);
                filter[1].process(x)
            })
            .collect();
        let output = run(&mut deesser, &input);
        let gain = lin_to_db(rms(&output[8_000..]) / rms(&input[8_000..]));
        assert!((gain + settings.range_db).abs() < 0.7, "{gain} dB");
    }
}
