//! All parameters of the chain, and the handful of "macro" controls that set
//! them for people who do not want to think in thresholds and ratios.

use serde::{Deserialize, Serialize};

use crate::compressor::CompressorSettings;
use crate::deesser::DeEsserSettings;
use crate::denoise::{DenoiseSettings, FULL_REDUCTION_DB};
use crate::eq::{BandSettings, EqSettings, HighpassSettings};
use crate::expander::GateSettings;
use crate::limiter::LimiterSettings;

/// Level (RMS while speaking, in dBFS) at which speech is expected after the
/// input gain. Calibration sets the input gain to get there, and every
/// level-dependent default below assumes it.
pub const NOMINAL_SPEECH_DB: f32 = -24.0;

/// Gain after the compressor that brings speech from the nominal level to
/// what voice chats expect (around -18 dBFS RMS, peaks below the limiter).
const OUTPUT_LIFT_DB: f32 = 7.0;

/// The complete set of parameters ("expert view").
///
/// `Copy` on purpose: it travels to the audio thread by value, without
/// touching the allocator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Gain applied before everything else.
    pub input_gain_db: f32,
    pub highpass: HighpassSettings,
    pub denoise: DenoiseSettings,
    pub gate: GateSettings,
    pub eq: EqSettings,
    pub compressor: CompressorSettings,
    pub deesser: DeEsserSettings,
    /// Gain applied after everything but the limiter.
    pub output_gain_db: f32,
    pub limiter: LimiterSettings,
}

/// What calibration found out about microphone, gain setting and room.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Calibration {
    /// Gain that brings this speaker's voice to [`NOMINAL_SPEECH_DB`].
    pub input_gain_db: f32,
    /// Level of the room noise at the input, before the input gain.
    pub noise_floor_db: f32,
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            input_gain_db: 0.0,
            noise_floor_db: -70.0,
        }
    }
}

/// The simple view: six controls that describe the result instead of the
/// processing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Macros {
    /// 0..1: how much background noise is removed.
    pub denoise: f32,
    /// 0..1: how strongly sibilants are tamed.
    pub deess: f32,
    /// 0..1: how even and "dense" the voice gets (compression).
    pub density: f32,
    /// -1..1: less or more body in the lows.
    pub warmth: f32,
    /// -1..1: less or more of the upper mids that carry intelligibility.
    pub presence: f32,
    /// -1..1: less or more openness at the very top.
    pub air: f32,
}

impl Default for Macros {
    fn default() -> Self {
        Self {
            denoise: 0.5,
            deess: 0.5,
            density: 0.5,
            warmth: 0.0,
            presence: 0.25,
            air: 0.25,
        }
    }
}

/// Largest boost or cut of a tone control in dB.
pub const TONE_RANGE_DB: f32 = 6.0;
/// Largest reduction of the de-esser at full setting in dB.
pub const DEESS_RANGE_DB: f32 = 12.0;

impl Macros {
    /// Translates the simple controls into the full parameter set.
    pub fn to_settings(&self, calibration: &Calibration) -> Settings {
        let denoise = self.denoise.clamp(0.0, 1.0);
        let deess = self.deess.clamp(0.0, 1.0);
        let density = self.density.clamp(0.0, 1.0);
        let tone = |value: f32| value.clamp(-1.0, 1.0) * TONE_RANGE_DB;
        let defaults = Settings::default();

        // The gate sits a little above the room noise, but never so high
        // that it would cut into quiet syllables in a loud room.
        let noise_after_gain = calibration.noise_floor_db + calibration.input_gain_db;
        let gate = GateSettings {
            enabled: denoise > 0.01,
            threshold_db: (noise_after_gain + 10.0).clamp(-70.0, NOMINAL_SPEECH_DB - 16.0),
            range_db: 6.0 + 12.0 * denoise,
            ..defaults.gate
        };

        let mut compressor = CompressorSettings {
            enabled: density > 0.01,
            threshold_db: NOMINAL_SPEECH_DB + 6.0 - 14.0 * density,
            ratio: 1.5 + 3.5 * density,
            makeup_db: 0.0,
            ..defaults.compressor
        };
        // Make up for what the compressor takes away from the louder parts
        // of speech, so that the control changes density, not volume.
        compressor.makeup_db = -compressor.static_gain_db(NOMINAL_SPEECH_DB + 4.0);

        Settings {
            input_gain_db: calibration.input_gain_db,
            highpass: defaults.highpass,
            denoise: DenoiseSettings {
                enabled: denoise > 0.01,
                reduction_db: denoise * FULL_REDUCTION_DB,
            },
            gate,
            eq: EqSettings {
                enabled: true,
                // A light clean-up of the low mids that suits nearly every
                // voice spoken closely into a cardioid microphone.
                mud: BandSettings {
                    gain_db: -1.5,
                    ..defaults.eq.mud
                },
                warmth: BandSettings {
                    gain_db: tone(self.warmth),
                    ..defaults.eq.warmth
                },
                presence: BandSettings {
                    gain_db: tone(self.presence),
                    ..defaults.eq.presence
                },
                air: BandSettings {
                    gain_db: tone(self.air),
                    ..defaults.eq.air
                },
            },
            compressor,
            deesser: DeEsserSettings {
                enabled: deess > 0.01,
                range_db: deess * DEESS_RANGE_DB,
                ..defaults.deesser
            },
            output_gain_db: OUTPUT_LIFT_DB,
            limiter: defaults.limiter,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_at_zero_switches_the_stages_off() {
        let macros = Macros {
            denoise: 0.0,
            deess: 0.0,
            density: 0.0,
            warmth: 0.0,
            presence: 0.0,
            air: 0.0,
        };
        let settings = macros.to_settings(&Calibration::default());
        assert!(!settings.denoise.enabled);
        assert!(!settings.gate.enabled);
        assert!(!settings.compressor.enabled);
        assert!(!settings.deesser.enabled);
        assert_eq!(settings.eq.warmth.gain_db, 0.0);
        assert_eq!(settings.eq.presence.gain_db, 0.0);
        assert_eq!(settings.eq.air.gain_db, 0.0);
        // Protection stays on regardless.
        assert!(settings.limiter.enabled);
        assert!(settings.highpass.enabled);
    }

    #[test]
    fn controls_map_onto_their_ranges() {
        let macros = Macros {
            denoise: 1.0,
            deess: 1.0,
            density: 1.0,
            warmth: -1.0,
            presence: 1.0,
            air: 0.5,
        };
        let settings = macros.to_settings(&Calibration::default());
        assert_eq!(settings.denoise.reduction_db, FULL_REDUCTION_DB);
        assert_eq!(settings.deesser.range_db, DEESS_RANGE_DB);
        assert_eq!(settings.compressor.ratio, 5.0);
        assert_eq!(settings.eq.warmth.gain_db, -TONE_RANGE_DB);
        assert_eq!(settings.eq.presence.gain_db, TONE_RANGE_DB);
        assert_eq!(settings.eq.air.gain_db, TONE_RANGE_DB / 2.0);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let macros = Macros {
            denoise: 7.0,
            warmth: -3.0,
            ..Macros::default()
        };
        let settings = macros.to_settings(&Calibration::default());
        assert_eq!(settings.denoise.reduction_db, FULL_REDUCTION_DB);
        assert_eq!(settings.eq.warmth.gain_db, -TONE_RANGE_DB);
    }

    #[test]
    fn calibration_sets_gain_and_gate() {
        let calibration = Calibration {
            input_gain_db: 12.0,
            noise_floor_db: -72.0,
        };
        let settings = Macros::default().to_settings(&calibration);
        assert_eq!(settings.input_gain_db, 12.0);
        assert_eq!(settings.gate.threshold_db, -50.0);

        // In a loud room the gate must stay below quiet speech.
        let loud_room = Calibration {
            input_gain_db: 12.0,
            noise_floor_db: -40.0,
        };
        let settings = Macros::default().to_settings(&loud_room);
        assert_eq!(settings.gate.threshold_db, NOMINAL_SPEECH_DB - 16.0);
    }

    #[test]
    fn more_density_means_more_compression_and_more_makeup() {
        let at = |density: f32| {
            Macros {
                density,
                ..Macros::default()
            }
            .to_settings(&Calibration::default())
            .compressor
        };
        assert!(at(0.8).threshold_db < at(0.3).threshold_db);
        assert!(at(0.8).ratio > at(0.3).ratio);
        assert!(at(0.8).makeup_db > at(0.3).makeup_db);
        assert!(at(0.3).makeup_db >= 0.0);
    }
}
