//! Feed-forward compressor: evens out loud and quiet passages.

use serde::{Deserialize, Serialize};

use crate::util::{db_to_lin, lin_to_db, smoothing_coeff};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompressorSettings {
    pub enabled: bool,
    /// Level above which the signal is turned down.
    pub threshold_db: f32,
    /// Every `ratio` dB above the threshold become 1 dB.
    pub ratio: f32,
    /// Width of the soft transition around the threshold.
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    /// Gain added after compression to make up for the reduction.
    pub makeup_db: f32,
}

impl Default for CompressorSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_db: -24.0,
            ratio: 3.0,
            knee_db: 8.0,
            // Fast enough that the first syllable after a pause does not
            // jump out before the gain has come down.
            attack_ms: 3.0,
            release_ms: 120.0,
            makeup_db: 6.0,
        }
    }
}

impl CompressorSettings {
    /// Gain change in dB (<= 0) the static curve asks for at an input level.
    pub fn static_gain_db(&self, level_db: f32) -> f32 {
        let over = level_db - self.threshold_db;
        let slope = 1.0 / self.ratio.max(1.0) - 1.0;
        let knee = self.knee_db.max(0.0);
        if 2.0 * over <= -knee {
            0.0
        } else if 2.0 * over >= knee {
            slope * over
        } else {
            let x = over + knee / 2.0;
            slope * x * x / (2.0 * knee)
        }
    }
}

pub struct Compressor {
    sample_rate: f32,
    settings: CompressorSettings,
    attack: f32,
    release: f32,
    gain_db: f32,
}

impl Compressor {
    pub fn new(sample_rate: f32, settings: &CompressorSettings) -> Self {
        let mut compressor = Self {
            sample_rate,
            settings: *settings,
            attack: 0.0,
            release: 0.0,
            gain_db: 0.0,
        };
        compressor.set(settings);
        compressor
    }

    pub fn set(&mut self, settings: &CompressorSettings) {
        self.settings = *settings;
        self.attack = smoothing_coeff(settings.attack_ms / 1000.0, self.sample_rate);
        self.release = smoothing_coeff(settings.release_ms / 1000.0, self.sample_rate);
    }

    /// Current gain reduction in dB (0 = none), without make-up gain.
    pub fn reduction_db(&self) -> f32 {
        -self.gain_db
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        if !self.settings.enabled {
            self.gain_db = 0.0;
            return x;
        }
        // The gain computer runs on the instantaneous level and the result is
        // smoothed in the dB domain, which gives level-independent timing.
        let target = self.settings.static_gain_db(lin_to_db(x.abs()));
        let coeff = if target < self.gain_db {
            self.attack
        } else {
            self.release
        };
        self.gain_db = target + (self.gain_db - target) * coeff;
        x * db_to_lin(self.gain_db + self.settings.makeup_db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: f32 = 48_000.0;

    fn settings() -> CompressorSettings {
        CompressorSettings {
            enabled: true,
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 0.0,
            attack_ms: 5.0,
            release_ms: 100.0,
            makeup_db: 0.0,
        }
    }

    /// A square wave has a constant level, so the output settles exactly on
    /// the static curve.
    fn settled_output_db(settings: CompressorSettings, level_db: f32) -> f32 {
        let mut compressor = Compressor::new(FS, &settings);
        let amplitude = db_to_lin(level_db);
        let mut last = 0.0;
        for n in 0..48_000 {
            let x = if (n / 48) % 2 == 0 {
                amplitude
            } else {
                -amplitude
            };
            last = compressor.process(x);
        }
        lin_to_db(last.abs())
    }

    #[test]
    fn below_threshold_is_untouched() {
        assert!((settled_output_db(settings(), -30.0) + 30.0).abs() < 0.01);
    }

    #[test]
    fn above_threshold_follows_the_ratio() {
        // 12 dB over at 4:1 leaves 3 dB over.
        assert!((settled_output_db(settings(), -8.0) + 17.0).abs() < 0.05);
    }

    #[test]
    fn makeup_gain_is_added() {
        let with_makeup = CompressorSettings {
            makeup_db: 6.0,
            ..settings()
        };
        assert!((settled_output_db(with_makeup, -30.0) + 24.0).abs() < 0.01);
    }

    #[test]
    fn soft_knee_is_continuous() {
        let soft = CompressorSettings {
            knee_db: 8.0,
            ..settings()
        };
        assert_eq!(soft.static_gain_db(-24.0), 0.0);
        // In the middle of the knee the reduction is a quarter of the hard curve's
        // value at the knee's upper end.
        let at_threshold = soft.static_gain_db(-20.0);
        assert!((at_threshold + 0.75).abs() < 1e-4, "{at_threshold}");
        assert!((soft.static_gain_db(-16.0) + 3.0).abs() < 1e-4);
        let mut previous = 0.0;
        for step in 0..400 {
            let gain = soft.static_gain_db(-30.0 + step as f32 * 0.05);
            assert!(gain <= previous + 1e-6);
            assert!(previous - gain < 0.05);
            previous = gain;
        }
    }

    #[test]
    fn attack_takes_its_time() {
        let mut compressor = Compressor::new(FS, &settings());
        for _ in 0..240 {
            compressor.process(db_to_lin(-8.0));
        }
        // After one attack time constant about 63 % of the 9 dB are reached.
        assert!((compressor.reduction_db() - 5.7).abs() < 0.3);
    }
}
