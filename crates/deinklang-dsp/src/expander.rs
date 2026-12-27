//! Downward expander ("soft gate"): turns the signal down while nobody speaks.

use serde::{Deserialize, Serialize};

use crate::util::{db_to_lin, lin_to_db, smoothing_coeff};

/// Width of the soft knee around the threshold in dB.
pub(crate) const KNEE_DB: f32 = 6.0;
/// Release of the level detector; long enough to bridge single cycles of a
/// low voice, short enough not to delay closing.
const DETECTOR_RELEASE_S: f32 = 0.010;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GateSettings {
    pub enabled: bool,
    /// Level below which the signal is turned down.
    pub threshold_db: f32,
    /// Steepness: every dB below the threshold becomes `ratio` dB.
    pub ratio: f32,
    /// Largest attenuation in dB. A moderate range sounds less choppy than
    /// a gate that closes completely.
    pub range_db: f32,
    pub attack_ms: f32,
    /// Time the gate stays open after the level dropped, so word endings
    /// and short pauses are not cut.
    pub hold_ms: f32,
    pub release_ms: f32,
}

impl Default for GateSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_db: -50.0,
            ratio: 2.0,
            range_db: 12.0,
            attack_ms: 2.0,
            hold_ms: 150.0,
            release_ms: 200.0,
        }
    }
}

pub struct Expander {
    sample_rate: f32,
    settings: GateSettings,
    detector_release: f32,
    attack: f32,
    release: f32,
    hold_samples: u32,
    envelope: f32,
    gain_db: f32,
    hold_left: u32,
}

impl Expander {
    pub fn new(sample_rate: f32, settings: &GateSettings) -> Self {
        let mut expander = Self {
            sample_rate,
            settings: *settings,
            detector_release: smoothing_coeff(DETECTOR_RELEASE_S, sample_rate),
            attack: 0.0,
            release: 0.0,
            hold_samples: 0,
            envelope: 0.0,
            gain_db: 0.0,
            hold_left: 0,
        };
        expander.set(settings);
        expander
    }

    pub fn set(&mut self, settings: &GateSettings) {
        self.settings = *settings;
        self.attack = smoothing_coeff(settings.attack_ms / 1000.0, self.sample_rate);
        self.release = smoothing_coeff(settings.release_ms / 1000.0, self.sample_rate);
        self.hold_samples = (settings.hold_ms.max(0.0) / 1000.0 * self.sample_rate) as u32;
    }

    /// Current attenuation in dB (0 = open).
    pub fn reduction_db(&self) -> f32 {
        -self.gain_db
    }

    /// Gain in dB (<= 0) the static curve asks for at a given input level.
    fn target_gain_db(&self, level_db: f32) -> f32 {
        let under = self.settings.threshold_db - level_db;
        let slope = (self.settings.ratio - 1.0).max(0.0);
        let reduction = if under <= -KNEE_DB / 2.0 {
            0.0
        } else if under >= KNEE_DB / 2.0 {
            under * slope
        } else {
            let x = under + KNEE_DB / 2.0;
            slope * x * x / (2.0 * KNEE_DB)
        };
        -reduction.min(self.settings.range_db.max(0.0))
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.process_keyed(x, x)
    }

    /// Turns `x` down by what the level of `key` asks for. The chain hands
    /// in the signal as it was before the leveller turned the voice up, so
    /// that the gate opens and closes exactly when it would without that
    /// stage.
    #[inline]
    pub fn process_keyed(&mut self, key: f32, x: f32) -> f32 {
        if !self.settings.enabled {
            self.gain_db = 0.0;
            return x;
        }
        let level = key.abs();
        self.envelope = if level > self.envelope {
            level
        } else {
            (level + (self.envelope - level) * self.detector_release).max(1e-9)
        };
        let target = self.target_gain_db(lin_to_db(self.envelope));
        if target >= self.gain_db {
            self.gain_db = target + (self.gain_db - target) * self.attack;
            self.hold_left = self.hold_samples;
        } else if self.hold_left > 0 {
            self.hold_left -= 1;
        } else {
            self.gain_db = target + (self.gain_db - target) * self.release;
        }
        x * db_to_lin(self.gain_db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biquad::test_util::{rms, sine};

    const FS: f32 = 48_000.0;

    fn settings() -> GateSettings {
        GateSettings {
            enabled: true,
            threshold_db: -40.0,
            ratio: 2.0,
            range_db: 12.0,
            attack_ms: 2.0,
            hold_ms: 100.0,
            release_ms: 100.0,
        }
    }

    fn gain_db_for(level_db: f32) -> f32 {
        let mut expander = Expander::new(FS, &settings());
        let input = sine(500.0, db_to_lin(level_db), FS, 96_000);
        let output: Vec<f32> = input.iter().map(|&x| expander.process(x)).collect();
        lin_to_db(rms(&output[72_000..]) / rms(&input[72_000..]))
    }

    /// With a signal to judge by that is not the one to turn down, only
    /// the first decides.
    #[test]
    fn the_key_decides_and_the_signal_is_turned_down() {
        let (loud, quiet) = (
            sine(500.0, db_to_lin(-20.0), FS, 96_000),
            sine(500.0, db_to_lin(-48.0), FS, 96_000),
        );
        let gain_db = |key: &[f32], signal: &[f32]| {
            let mut expander = Expander::new(FS, &settings());
            let output: Vec<f32> = key
                .iter()
                .zip(signal)
                .map(|(&key, &x)| expander.process_keyed(key, x))
                .collect();
            lin_to_db(rms(&output[72_000..]) / rms(&signal[72_000..]))
        };
        // A loud signal behind a quiet key is turned down as the key
        // would be, a quiet one behind a loud key is left alone.
        assert!((gain_db(&quiet, &loud) - gain_db_for(-48.0)).abs() < 1e-3);
        assert!(gain_db(&loud, &quiet).abs() < 0.05);

        // Switched off, neither matters.
        let mut off = Expander::new(
            FS,
            &GateSettings {
                enabled: false,
                ..settings()
            },
        );
        assert_eq!(off.process_keyed(0.0, 0.25), 0.25);
    }

    #[test]
    fn loud_signal_passes_untouched() {
        assert!(gain_db_for(-20.0).abs() < 0.05);
    }

    #[test]
    fn quiet_signal_is_turned_down() {
        // 8 dB below the threshold at 2:1 means 8 dB less.
        assert!(
            (gain_db_for(-48.0) + 8.0).abs() < 0.6,
            "{}",
            gain_db_for(-48.0)
        );
    }

    #[test]
    fn attenuation_stops_at_the_range() {
        assert!((gain_db_for(-80.0) + 12.0).abs() < 0.1);
    }

    #[test]
    fn hold_keeps_the_gate_open() {
        let mut expander = Expander::new(FS, &settings());
        for &x in &sine(500.0, 0.3, FS, 24_000) {
            expander.process(x);
        }
        // 50 ms after the signal stopped the gate is still held open ...
        for _ in 0..2_400 {
            expander.process(0.0);
        }
        assert!(expander.reduction_db() < 0.1, "{}", expander.reduction_db());
        // ... and a second later it has closed to its full range.
        for _ in 0..48_000 {
            expander.process(0.0);
        }
        assert!((expander.reduction_db() - 12.0).abs() < 0.1);
    }

    #[test]
    fn disabled_is_transparent() {
        let mut expander = Expander::new(
            FS,
            &GateSettings {
                enabled: false,
                ..settings()
            },
        );
        for &x in &sine(500.0, 0.001, FS, 4_800) {
            assert_eq!(expander.process(x), x);
        }
    }
}
