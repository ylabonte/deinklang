//! All parameters of the chain, and the handful of "macro" controls that set
//! them for people who do not want to think in thresholds and ratios.

use serde::{Deserialize, Serialize};

use crate::compressor::CompressorSettings;
use crate::deesser::DeEsserSettings;
use crate::denoise::{self, DenoiseSettings, FULL_REDUCTION_DB};
use crate::eq::{BandSettings, EqSettings, HighpassSettings};
use crate::expander::GateSettings;
use crate::leveller::{LevellerSettings, MAX_GAIN_DB};
use crate::limiter::{self, LimiterSettings};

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
    /// Makes up for the distance to the microphone. Off unless asked for.
    pub leveller: LevellerSettings,
    pub gate: GateSettings,
    pub eq: EqSettings,
    pub compressor: CompressorSettings,
    pub deesser: DeEsserSettings,
    /// Gain applied after everything but the limiter.
    pub output_gain_db: f32,
    pub limiter: LimiterSettings,
}

/// The stages of the chain that can be switched on and off, in the order
/// the signal passes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Highpass,
    Denoise,
    Leveller,
    Gate,
    Compressor,
    Eq,
    DeEsser,
    Limiter,
}

impl Stage {
    pub const ALL: [Self; 8] = [
        Self::Highpass,
        Self::Denoise,
        Self::Leveller,
        Self::Gate,
        Self::Compressor,
        Self::Eq,
        Self::DeEsser,
        Self::Limiter,
    ];

    /// Delay the stage adds while it is switched on, in samples. Only the
    /// noise suppression (it works on frames, and away from 48 kHz converts
    /// the rate) and the limiter (it looks ahead) have one.
    pub fn latency_samples(self, sample_rate: f32) -> usize {
        match self {
            Self::Denoise => denoise::latency_samples(sample_rate),
            Self::Limiter => limiter::latency_samples(sample_rate),
            _ => 0,
        }
    }
}

impl Settings {
    pub fn stage_enabled(&self, stage: Stage) -> bool {
        match stage {
            Stage::Highpass => self.highpass.enabled,
            Stage::Denoise => self.denoise.enabled,
            Stage::Leveller => self.leveller.enabled,
            Stage::Gate => self.gate.enabled,
            Stage::Compressor => self.compressor.enabled,
            Stage::Eq => self.eq.enabled,
            Stage::DeEsser => self.deesser.enabled,
            Stage::Limiter => self.limiter.enabled,
        }
    }

    pub fn set_stage_enabled(&mut self, stage: Stage, enabled: bool) {
        match stage {
            Stage::Highpass => self.highpass.enabled = enabled,
            Stage::Denoise => self.denoise.enabled = enabled,
            Stage::Leveller => self.leveller.enabled = enabled,
            Stage::Gate => self.gate.enabled = enabled,
            Stage::Compressor => self.compressor.enabled = enabled,
            Stage::Eq => self.eq.enabled = enabled,
            Stage::DeEsser => self.deesser.enabled = enabled,
            Stage::Limiter => self.limiter.enabled = enabled,
        }
    }

    /// Delay of the whole chain with these settings, in samples: stages
    /// that are switched off do not delay.
    pub fn latency_samples(&self, sample_rate: f32) -> usize {
        Stage::ALL
            .into_iter()
            .filter(|&stage| self.stage_enabled(stage))
            .map(|stage| stage.latency_samples(sample_rate))
            .sum()
    }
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

/// The simple view: seven controls that describe the result instead of the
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
    /// 0..[`MAX_GAIN_DB`], in dB: how much of a greater distance to the
    /// microphone than at calibration is made up at the most, in whole
    /// decibels (see [`levelling_limit_db`]). Nothing as it comes: the
    /// leveller is off until somebody turns this up.
    pub levelling_db: f32,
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
            levelling_db: 0.0,
            warmth: 0.0,
            presence: 0.25,
            air: 0.25,
        }
    }
}

/// One switch per stage for the simple view. A stage that is off here stays
/// off whatever the controls say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Switches {
    pub highpass: bool,
    pub denoise: bool,
    pub leveller: bool,
    pub gate: bool,
    pub compressor: bool,
    pub eq: bool,
    pub deesser: bool,
    pub limiter: bool,
}

impl Default for Switches {
    fn default() -> Self {
        Self {
            highpass: true,
            denoise: true,
            leveller: true,
            gate: true,
            compressor: true,
            eq: true,
            deesser: true,
            limiter: true,
        }
    }
}

impl Switches {
    pub fn get(&self, stage: Stage) -> bool {
        match stage {
            Stage::Highpass => self.highpass,
            Stage::Denoise => self.denoise,
            Stage::Leveller => self.leveller,
            Stage::Gate => self.gate,
            Stage::Compressor => self.compressor,
            Stage::Eq => self.eq,
            Stage::DeEsser => self.deesser,
            Stage::Limiter => self.limiter,
        }
    }

    pub fn set(&mut self, stage: Stage, on: bool) {
        *match stage {
            Stage::Highpass => &mut self.highpass,
            Stage::Denoise => &mut self.denoise,
            Stage::Leveller => &mut self.leveller,
            Stage::Gate => &mut self.gate,
            Stage::Compressor => &mut self.compressor,
            Stage::Eq => &mut self.eq,
            Stage::DeEsser => &mut self.deesser,
            Stage::Limiter => &mut self.limiter,
        } = on;
    }

    /// Switches off, in `settings`, every stage that is off here.
    pub fn apply(&self, settings: &mut Settings) {
        for stage in Stage::ALL {
            if !self.get(stage) {
                settings.set_stage_enabled(stage, false);
            }
        }
    }
}

/// A control at or below this counts as zero and switches its stages off.
const CONTROL_OFF: f32 = 0.01;

/// Largest boost or cut of a tone control in dB.
pub const TONE_RANGE_DB: f32 = 6.0;
/// Largest reduction of the de-esser at full setting in dB.
pub const DEESS_RANGE_DB: f32 = 12.0;

/// The limit the levelling control stands for where it is turned to
/// `control_db`: the whole decibels it reads, and none where it reads
/// nothing. A limit of a fraction of a decibel would be a stage that is on
/// and does nothing that can be heard.
pub fn levelling_limit_db(control_db: f32) -> Option<f32> {
    let limit_db = control_db.clamp(0.0, MAX_GAIN_DB).round();
    (limit_db > CONTROL_OFF).then_some(limit_db)
}

impl Macros {
    /// A control at zero keeps its stages off. If that is what holds `stage`
    /// back, this returns the control to its default so the stage can run.
    /// The control for levelling is at zero as it comes; it goes to the
    /// limit the leveller comes with.
    pub fn revive(&mut self, stage: Stage) {
        let defaults = Self::default();
        let (control, default) = match stage {
            Stage::Denoise | Stage::Gate => (&mut self.denoise, defaults.denoise),
            Stage::Compressor => (&mut self.density, defaults.density),
            Stage::DeEsser => (&mut self.deess, defaults.deess),
            Stage::Leveller => {
                if levelling_limit_db(self.levelling_db).is_none() {
                    self.levelling_db = LevellerSettings::default().max_gain_db;
                }
                return;
            }
            Stage::Highpass | Stage::Eq | Stage::Limiter => return,
        };
        if *control <= CONTROL_OFF {
            *control = default;
        }
    }

    /// Translates the simple controls into the full parameter set.
    pub fn to_settings(&self, calibration: &Calibration) -> Settings {
        let denoise = self.denoise.clamp(0.0, 1.0);
        let deess = self.deess.clamp(0.0, 1.0);
        let density = self.density.clamp(0.0, 1.0);
        let tone = |value: f32| value.clamp(-1.0, 1.0) * TONE_RANGE_DB;
        let levelling = levelling_limit_db(self.levelling_db);
        let defaults = Settings::default();

        // The gate sits a little above the room noise, but never so high
        // that it would cut into quiet syllables in a loud room.
        let noise_after_gain = calibration.noise_floor_db + calibration.input_gain_db;
        let gate = GateSettings {
            enabled: denoise > CONTROL_OFF,
            threshold_db: (noise_after_gain + 10.0).clamp(-70.0, NOMINAL_SPEECH_DB - 16.0),
            range_db: 6.0 + 12.0 * denoise,
            ..defaults.gate
        };

        let mut compressor = CompressorSettings {
            enabled: density > CONTROL_OFF,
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
                enabled: denoise > CONTROL_OFF,
                reduction_db: denoise * FULL_REDUCTION_DB,
            },
            leveller: LevellerSettings {
                enabled: levelling.is_some(),
                // At zero the stage is off and keeps the limit it comes
                // with: the expert view, which starts from these settings,
                // then has one to switch it on with.
                max_gain_db: levelling.unwrap_or(defaults.leveller.max_gain_db),
                ..defaults.leveller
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
                enabled: deess > CONTROL_OFF,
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
            levelling_db: 0.0,
            warmth: 0.0,
            presence: 0.0,
            air: 0.0,
        };
        let settings = macros.to_settings(&Calibration::default());
        assert!(!settings.denoise.enabled);
        assert!(!settings.gate.enabled);
        assert!(!settings.compressor.enabled);
        assert!(!settings.deesser.enabled);
        assert!(!settings.leveller.enabled);
        assert_eq!(settings.eq.warmth.gain_db, 0.0);
        assert_eq!(settings.eq.presence.gain_db, 0.0);
        assert_eq!(settings.eq.air.gain_db, 0.0);
        // Protection stays on regardless.
        assert!(settings.limiter.enabled);
        assert!(settings.highpass.enabled);
    }

    #[test]
    fn stages_are_switched_by_name() {
        // Each stage and the switch it stands for, spelled out.
        type Switch = fn(&Settings) -> bool;
        let stages: [(Stage, Switch); 8] = [
            (Stage::Highpass, |s| s.highpass.enabled),
            (Stage::Denoise, |s| s.denoise.enabled),
            (Stage::Leveller, |s| s.leveller.enabled),
            (Stage::Gate, |s| s.gate.enabled),
            (Stage::Compressor, |s| s.compressor.enabled),
            (Stage::Eq, |s| s.eq.enabled),
            (Stage::DeEsser, |s| s.deesser.enabled),
            (Stage::Limiter, |s| s.limiter.enabled),
        ];
        assert_eq!(stages.map(|(stage, _)| stage), Stage::ALL);

        // Every stage is on as it comes but the leveller.
        let mut all_on = Settings::default();
        assert!(!all_on.stage_enabled(Stage::Leveller));
        all_on.set_stage_enabled(Stage::Leveller, true);
        for (stage, _) in stages {
            let mut settings = all_on;
            settings.set_stage_enabled(stage, false);
            for (other, enabled) in stages {
                assert_eq!(enabled(&settings), other != stage, "{stage:?} / {other:?}");
                assert_eq!(settings.stage_enabled(other), other != stage);
            }
            settings.set_stage_enabled(stage, true);
            assert_eq!(settings, all_on);
        }
    }

    #[test]
    fn only_stages_that_are_on_delay() {
        let mut settings = Settings::default();
        assert_eq!(settings.latency_samples(48_000.0), 960 + 119);
        settings.denoise.enabled = false;
        assert_eq!(settings.latency_samples(48_000.0), 119);
        settings.limiter.enabled = false;
        assert_eq!(settings.latency_samples(48_000.0), 0);
        settings.denoise.enabled = true;
        assert_eq!(settings.latency_samples(48_000.0), 960);
        // The other stages cost nothing.
        for stage in Stage::ALL {
            let free = !matches!(stage, Stage::Denoise | Stage::Limiter);
            assert_eq!(stage.latency_samples(48_000.0) == 0, free, "{stage:?}");
        }
        // At another rate it is the same time in other samples, and a
        // little more for converting the rate there and back.
        assert_eq!(Stage::Denoise.latency_samples(44_100.0), 921);
        assert_eq!(Stage::Limiter.latency_samples(44_100.0), 109);
        settings.limiter.enabled = true;
        assert_eq!(settings.latency_samples(44_100.0), 921 + 109);
        // At a rate the chain does not work at there is no noise
        // suppression, so no delay from it either.
        assert_eq!(Stage::Denoise.latency_samples(50_000.0), 0);
    }

    #[test]
    fn switches_only_ever_switch_off() {
        let all_on = Macros::default().to_settings(&Calibration::default());
        let mut settings = all_on;
        Switches::default().apply(&mut settings);
        assert_eq!(settings, all_on);

        let mut switches = Switches::default();
        switches.set(Stage::Compressor, false);
        assert!(!switches.get(Stage::Compressor));
        switches.apply(&mut settings);
        assert!(!settings.compressor.enabled);
        assert!(settings.deesser.enabled);

        // A switch that is on does not wake a stage its control keeps off.
        let mut silent = Macros {
            deess: 0.0,
            ..Macros::default()
        }
        .to_settings(&Calibration::default());
        Switches::default().apply(&mut silent);
        assert!(!silent.deesser.enabled);
    }

    /// The leveller is off as it comes because its control is at zero,
    /// not because of its switch: the switch is on like every other, and
    /// only ever switches off.
    #[test]
    fn the_leveller_is_off_until_its_control_is_turned_up() {
        let defaults = Macros::default().to_settings(&Calibration::default());
        assert_eq!(defaults.leveller, LevellerSettings::default());
        assert!(!defaults.leveller.enabled);
        assert!(Switches::default().leveller);
        let mut settings = defaults;
        Switches::default().apply(&mut settings);
        assert_eq!(settings, defaults);

        // Turned up, the control is the limit, and nothing else changes.
        let levelled = |levelling_db: f32| {
            Macros {
                levelling_db,
                ..Macros::default()
            }
            .to_settings(&Calibration::default())
        };
        let mut settings = levelled(12.0);
        assert_eq!(
            settings.leveller,
            LevellerSettings {
                enabled: true,
                max_gain_db: 12.0,
                ..LevellerSettings::default()
            }
        );
        settings.leveller = defaults.leveller;
        assert_eq!(settings, defaults);

        // Its switch switches it off like any other stage.
        let mut switches = Switches::default();
        switches.set(Stage::Leveller, false);
        let mut settings = levelled(12.0);
        switches.apply(&mut settings);
        assert!(!settings.leveller.enabled);
        assert_eq!(settings.leveller.max_gain_db, 12.0);
    }

    /// The control stands for whole decibels, as it reads: what rounds to
    /// nothing is off, and at zero the stage keeps the limit it comes
    /// with for the expert view.
    #[test]
    fn the_levelling_control_is_a_limit_in_whole_decibels() {
        for (control_db, limit_db) in [
            (0.0, None),
            (0.4, None),
            (0.5, Some(1.0)),
            (1.0, Some(1.0)),
            (14.6, Some(15.0)),
            (18.0, Some(18.0)),
            // Out of range, it is the nearest end.
            (40.0, Some(18.0)),
            (-3.0, None),
        ] {
            assert_eq!(levelling_limit_db(control_db), limit_db, "{control_db}");
            let leveller = Macros {
                levelling_db: control_db,
                ..Macros::default()
            }
            .to_settings(&Calibration::default())
            .leveller;
            assert_eq!(leveller.enabled, limit_db.is_some(), "{control_db}");
            assert_eq!(
                leveller.max_gain_db,
                limit_db.unwrap_or(LevellerSettings::default().max_gain_db),
                "{control_db}"
            );
            assert_eq!(leveller.bass_db, LevellerSettings::default().bass_db);
        }
        assert_eq!(MAX_GAIN_DB, 18.0);
    }

    #[test]
    fn a_control_at_zero_can_be_revived() {
        let mut macros = Macros {
            denoise: 0.0,
            deess: 0.0,
            density: 0.7,
            ..Macros::default()
        };
        macros.revive(Stage::Gate);
        assert_eq!(macros.denoise, Macros::default().denoise);
        macros.revive(Stage::DeEsser);
        assert_eq!(macros.deess, Macros::default().deess);
        // A control that is not at zero is left alone.
        macros.revive(Stage::Compressor);
        assert_eq!(macros.density, 0.7);
        // The control for levelling is at zero as it comes, and comes
        // back at the leveller's own limit. So does one that reads zero.
        assert_eq!(macros.levelling_db, 0.0);
        for at_zero in [0.0, 0.4] {
            macros.levelling_db = at_zero;
            macros.revive(Stage::Leveller);
            assert_eq!(macros.levelling_db, 15.0);
        }
        macros.levelling_db = 6.0;
        macros.revive(Stage::Leveller);
        assert_eq!(macros.levelling_db, 6.0);
        // Stages without a control of their own: nothing to do.
        let before = macros;
        macros.revive(Stage::Limiter);
        macros.revive(Stage::Highpass);
        macros.revive(Stage::Eq);
        assert_eq!(macros, before);
    }

    #[test]
    fn controls_map_onto_their_ranges() {
        let macros = Macros {
            denoise: 1.0,
            deess: 1.0,
            density: 1.0,
            levelling_db: 18.0,
            warmth: -1.0,
            presence: 1.0,
            air: 0.5,
        };
        let settings = macros.to_settings(&Calibration::default());
        assert_eq!(settings.leveller.max_gain_db, MAX_GAIN_DB);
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

    #[test]
    fn every_switch_belongs_to_one_stage() {
        type Switch = fn(&Switches) -> bool;
        let switches: [(Stage, Switch); 8] = [
            (Stage::Highpass, |s| s.highpass),
            (Stage::Denoise, |s| s.denoise),
            (Stage::Leveller, |s| s.leveller),
            (Stage::Gate, |s| s.gate),
            (Stage::Compressor, |s| s.compressor),
            (Stage::Eq, |s| s.eq),
            (Stage::DeEsser, |s| s.deesser),
            (Stage::Limiter, |s| s.limiter),
        ];
        assert_eq!(switches.map(|(stage, _)| stage), Stage::ALL);

        let all_on = Switches::default();
        for (stage, _) in switches {
            let mut thrown = all_on;
            thrown.set(stage, false);
            for (other, on) in switches {
                assert_eq!(on(&thrown), other != stage, "{stage:?} / {other:?}");
                assert_eq!(thrown.get(other), other != stage);
            }
            thrown.set(stage, true);
            assert_eq!(thrown, all_on);
        }
    }
}
