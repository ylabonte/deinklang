//! The chain's settings as a fixed row of 32-bit words, for the shared
//! block.
//!
//! Two programs built at different times read and write these words, so the
//! order below is a format of its own and not the layout of the `Settings`
//! struct: a switch is one word (0 = off), a number is the bit pattern of
//! an `f32`. Changing the order or the number of words needs a new
//! [`crate::block::VERSION`].
//!
//! The words are in the order the signal passes the stages, but for the
//! leveller, which came later and stands at the end: the words before it
//! are where they were in version 1. An object that an audio engine loaded
//! before an update keeps the block mapped, and `install` of the other
//! version formats that memory anew. The object then goes on reading words
//! that mean what they meant to it: an old one never gets to the
//! leveller's, and a new one finds zeros there, which are a leveller that
//! is off. Nothing else crosses between versions: whoever opens a block
//! of another version refuses it ([`crate::block::Mismatch`]).
//!
//! Every local user may write the block. Decoding therefore trusts nothing:
//! a number that is not finite becomes the default, and every number is
//! brought into its range below. The ranges are wider than what the
//! program's controls offer, so that settings made there cross unchanged,
//! and narrow enough that the chain's arithmetic stays within what an `f32`
//! holds whichever of them come together: at the most, input gain, the
//! leveller with its bass, four equaliser bands, make-up and output gain
//! add up to 240 dB, a factor of 10^12. That is no promise of a sensible
//! sound. The level of what leaves the object is bounded where it leaves
//! (`deinklang_apo::processing`).

use std::ops::RangeInclusive;

use deinklang_dsp::Settings;
use deinklang_dsp::compressor::CompressorSettings;
use deinklang_dsp::deesser::DeEsserSettings;
use deinklang_dsp::denoise::DenoiseSettings;
use deinklang_dsp::eq::{BandSettings, EqSettings, HighpassSettings};
use deinklang_dsp::expander::GateSettings;
use deinklang_dsp::leveller::{LevellerSettings, MAX_BASS_DB, MAX_GAIN_DB};
use deinklang_dsp::limiter::LimiterSettings;

/// Number of words the settings take.
pub const WORDS: usize = 44;

/// Input, output and make-up gain in dB (the controls: -20 to 30).
const GAIN: RangeInclusive<f32> = -40.0..=40.0;
/// Gain of an equaliser band in dB (the controls: -12 to 12).
const BAND_GAIN: RangeInclusive<f32> = -24.0..=24.0;
/// Thresholds and other levels in dBFS.
const LEVEL: RangeInclusive<f32> = -120.0..=0.0;
/// How far a stage may turn the signal down, in dB.
const REDUCTION: RangeInclusive<f32> = 0.0..=120.0;
/// Width of the compressor's knee in dB (the control: 0 to 18).
const KNEE: RangeInclusive<f32> = 0.0..=48.0;
/// Frequencies in Hz: what can be heard (the controls: 40 to 14 000).
/// What a frequency does depends on the sample rate the chain runs at,
/// which is not known here: a filter set to half the sample rate or more
/// does nothing (`deinklang_dsp::biquad::in_band`). Settings that jump
/// between the two ends of this range were what made filters end up with
/// results that are not numbers, most easily with the upper end next to
/// half the sample rate. The filters now bound what they remember, which
/// `jumping_settings_do_not_let_a_section_grow_without_bound` in
/// deinklang-dsp checks. The object's tests put random words through the
/// whole chain: at 48 kHz
/// `no_words_in_the_shared_block_make_the_chain_fail`, at several other
/// rates `no_words_in_the_shared_block_make_the_chain_fail_at_another_rate`.
const FREQUENCY: RangeInclusive<f32> = 20.0..=20_000.0;
/// Steepness of a filter (the controls: 0.3 to 4).
const Q: RangeInclusive<f32> = 0.1..=10.0;
const RATIO: RangeInclusive<f32> = 1.0..=100.0;
/// Attack and release times in milliseconds: never nothing (the controls:
/// 0.5 to 1000).
const TIME: RangeInclusive<f32> = 0.01..=10_000.0;
/// The gate's hold time in milliseconds, which may be none.
const HOLD: RangeInclusive<f32> = 0.0..=10_000.0;
/// The most the leveller turns up and the bass it brings back, in dB: what
/// the stage itself takes, which is what the controls offer. A gain that
/// sets itself gets no room beyond that.
const LEVELLER_GAIN: RangeInclusive<f32> = 0.0..=MAX_GAIN_DB;
const LEVELLER_BASS: RangeInclusive<f32> = 0.0..=MAX_BASS_DB;

struct Writer {
    words: [u32; WORDS],
    at: usize,
}

impl Writer {
    fn switch(&mut self, on: bool) {
        self.words[self.at] = u32::from(on);
        self.at += 1;
    }

    fn number(&mut self, value: f32) {
        self.words[self.at] = value.to_bits();
        self.at += 1;
    }

    fn band(&mut self, band: &BandSettings) {
        let BandSettings {
            freq_hz,
            gain_db,
            q,
        } = *band;
        self.number(freq_hz);
        self.number(gain_db);
        self.number(q);
    }
}

struct Reader<'a> {
    words: &'a [u32; WORDS],
    at: usize,
}

impl Reader<'_> {
    fn switch(&mut self) -> bool {
        self.at += 1;
        self.words[self.at - 1] != 0
    }

    fn number(&mut self, range: RangeInclusive<f32>, fallback: f32) -> f32 {
        self.at += 1;
        let value = f32::from_bits(self.words[self.at - 1]);
        if value.is_finite() {
            value.clamp(*range.start(), *range.end())
        } else {
            fallback
        }
    }

    fn band(&mut self, fallback: &BandSettings) -> BandSettings {
        BandSettings {
            freq_hz: self.number(FREQUENCY, fallback.freq_hz),
            gain_db: self.number(BAND_GAIN, fallback.gain_db),
            q: self.number(Q, fallback.q),
        }
    }
}

/// The settings as words. Every struct is taken apart by name and without
/// `..`, so that a new parameter in the chain does not compile until it has
/// a place here (and the block a new version).
pub fn encode(settings: &Settings) -> [u32; WORDS] {
    let Settings {
        input_gain_db,
        highpass,
        denoise,
        leveller,
        gate,
        eq,
        compressor,
        deesser,
        output_gain_db,
        limiter,
    } = *settings;
    let mut w = Writer {
        words: [0; WORDS],
        at: 0,
    };

    w.number(input_gain_db);
    {
        let HighpassSettings { enabled, freq_hz } = highpass;
        w.switch(enabled);
        w.number(freq_hz);
    }
    {
        let DenoiseSettings {
            enabled,
            reduction_db,
        } = denoise;
        w.switch(enabled);
        w.number(reduction_db);
    }
    {
        let GateSettings {
            enabled,
            threshold_db,
            ratio,
            range_db,
            attack_ms,
            hold_ms,
            release_ms,
        } = gate;
        w.switch(enabled);
        w.number(threshold_db);
        w.number(ratio);
        w.number(range_db);
        w.number(attack_ms);
        w.number(hold_ms);
        w.number(release_ms);
    }
    {
        let EqSettings {
            enabled,
            mud,
            warmth,
            presence,
            air,
        } = eq;
        w.switch(enabled);
        w.band(&mud);
        w.band(&warmth);
        w.band(&presence);
        w.band(&air);
    }
    {
        let CompressorSettings {
            enabled,
            threshold_db,
            ratio,
            knee_db,
            attack_ms,
            release_ms,
            makeup_db,
        } = compressor;
        w.switch(enabled);
        w.number(threshold_db);
        w.number(ratio);
        w.number(knee_db);
        w.number(attack_ms);
        w.number(release_ms);
        w.number(makeup_db);
    }
    {
        let DeEsserSettings {
            enabled,
            split_hz,
            threshold_db,
            level_db,
            range_db,
        } = deesser;
        w.switch(enabled);
        w.number(split_hz);
        w.number(threshold_db);
        w.number(level_db);
        w.number(range_db);
    }
    w.number(output_gain_db);
    {
        let LimiterSettings {
            enabled,
            ceiling_db,
            release_ms,
        } = limiter;
        w.switch(enabled);
        w.number(ceiling_db);
        w.number(release_ms);
    }
    {
        let LevellerSettings {
            enabled,
            max_gain_db,
            bass_db,
        } = leveller;
        w.switch(enabled);
        w.number(max_gain_db);
        w.number(bass_db);
    }

    debug_assert_eq!(w.at, WORDS);
    w.words
}

/// Settings from words, whatever the words contain.
pub fn decode(words: &[u32; WORDS]) -> Settings {
    let d = Settings::default();
    let mut r = Reader { words, at: 0 };

    // The fields are read in the order they are written here, which is the
    // order of the words: the leveller's come last.
    let settings = Settings {
        input_gain_db: r.number(GAIN, d.input_gain_db),
        highpass: HighpassSettings {
            enabled: r.switch(),
            freq_hz: r.number(FREQUENCY, d.highpass.freq_hz),
        },
        denoise: DenoiseSettings {
            enabled: r.switch(),
            reduction_db: r.number(REDUCTION, d.denoise.reduction_db),
        },
        gate: GateSettings {
            enabled: r.switch(),
            threshold_db: r.number(LEVEL, d.gate.threshold_db),
            ratio: r.number(RATIO, d.gate.ratio),
            range_db: r.number(REDUCTION, d.gate.range_db),
            attack_ms: r.number(TIME, d.gate.attack_ms),
            hold_ms: r.number(HOLD, d.gate.hold_ms),
            release_ms: r.number(TIME, d.gate.release_ms),
        },
        eq: EqSettings {
            enabled: r.switch(),
            mud: r.band(&d.eq.mud),
            warmth: r.band(&d.eq.warmth),
            presence: r.band(&d.eq.presence),
            air: r.band(&d.eq.air),
        },
        compressor: CompressorSettings {
            enabled: r.switch(),
            threshold_db: r.number(LEVEL, d.compressor.threshold_db),
            ratio: r.number(RATIO, d.compressor.ratio),
            knee_db: r.number(KNEE, d.compressor.knee_db),
            attack_ms: r.number(TIME, d.compressor.attack_ms),
            release_ms: r.number(TIME, d.compressor.release_ms),
            makeup_db: r.number(GAIN, d.compressor.makeup_db),
        },
        deesser: DeEsserSettings {
            enabled: r.switch(),
            split_hz: r.number(FREQUENCY, d.deesser.split_hz),
            threshold_db: r.number(LEVEL, d.deesser.threshold_db),
            level_db: r.number(LEVEL, d.deesser.level_db),
            range_db: r.number(REDUCTION, d.deesser.range_db),
        },
        output_gain_db: r.number(GAIN, d.output_gain_db),
        limiter: LimiterSettings {
            enabled: r.switch(),
            ceiling_db: r.number(LEVEL, d.limiter.ceiling_db),
            release_ms: r.number(TIME, d.limiter.release_ms),
        },
        leveller: LevellerSettings {
            enabled: r.switch(),
            max_gain_db: r.number(LEVELLER_GAIN, d.leveller.max_gain_db),
            bass_db: r.number(LEVELLER_BASS, d.leveller.bass_db),
        },
    };

    debug_assert_eq!(r.at, WORDS);
    settings
}

#[cfg(test)]
mod tests {
    use super::*;
    use deinklang_dsp::{Calibration, Macros};

    /// Settings in which no two numbers are the same, so that a swapped
    /// pair of words cannot go unnoticed: the defaults, each moved a little
    /// further than the one before.
    fn all_different() -> Settings {
        let mut defaults = Settings::default();
        defaults.leveller.enabled = true;
        let mut words = encode(&defaults);
        for (index, word) in words.iter_mut().enumerate() {
            // Every stage is on, so a 1 is a switch.
            if *word != 1 {
                *word = (f32::from_bits(*word) + (index + 1) as f32 * 0.001).to_bits();
            }
        }
        decode(&words)
    }

    #[test]
    fn what_goes_in_comes_out() {
        for settings in [
            Settings::default(),
            Macros::default().to_settings(&Calibration::default()),
            all_different(),
        ] {
            assert_eq!(decode(&encode(&settings)), settings);
        }
    }

    #[test]
    fn every_parameter_has_a_word_of_its_own() {
        let words = encode(&all_different());
        let switches = words.iter().filter(|&&word| word == 1).count();
        assert_eq!(switches, deinklang_dsp::Stage::ALL.len());
        let mut numbers: Vec<u32> = words.iter().copied().filter(|&word| word != 1).collect();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), WORDS - switches, "{words:?}");
    }

    #[test]
    fn the_order_of_the_words_is_fixed() {
        // Spot checks against the documented order: a change here is a
        // change of the format and needs a new block version.
        let settings = Macros::default().to_settings(&Calibration::default());
        let words = encode(&settings);
        assert_eq!(words[0], settings.input_gain_db.to_bits());
        assert_eq!(words[1], 1, "low cut on");
        assert_eq!(words[2], settings.highpass.freq_hz.to_bits());
        assert_eq!(words[4], settings.denoise.reduction_db.to_bits());
        assert_eq!(words[12], 1, "equaliser on");
        assert_eq!(words[13], settings.eq.mud.freq_hz.to_bits());
        assert_eq!(words[24], settings.eq.air.q.to_bits());
        assert_eq!(words[37], settings.output_gain_db.to_bits());
        assert_eq!(words[40], settings.limiter.release_ms.to_bits());
        assert_eq!(words[41], 0, "leveller off");
        assert_eq!(words[42], settings.leveller.max_gain_db.to_bits());
        assert_eq!(words[43], settings.leveller.bass_db.to_bits());
        assert_eq!(WORDS, 44);
    }

    /// The leveller came with version 2 of the block and stands behind
    /// everything version 1 had, so that the two versions cannot take each
    /// other's words for something else.
    #[test]
    fn the_words_of_the_first_version_are_where_they_were() {
        const FIRST_VERSION: usize = 41;
        let settings = all_different();
        let words = encode(&settings);
        // What an object of the first version reads does not depend on
        // the leveller ...
        let mut without = settings;
        without.leveller = LevellerSettings::default();
        assert_eq!(words[..FIRST_VERSION], encode(&without)[..FIRST_VERSION]);
        assert_ne!(words[FIRST_VERSION..], encode(&without)[FIRST_VERSION..]);

        // ... and where a tool of the first version left zeros, an object
        // of this one finds the leveller off.
        let mut old = words;
        old[FIRST_VERSION..].fill(0);
        let read = decode(&old);
        assert_eq!(
            read.leveller,
            LevellerSettings {
                enabled: false,
                max_gain_db: 0.0,
                bass_db: 0.0
            }
        );
        let mut rest = settings;
        rest.leveller = read.leveller;
        assert_eq!(read, rest);
    }

    #[test]
    fn the_extremes_of_the_program_s_controls_cross_unchanged() {
        // The ends of every control in the program's detailed view
        // (`crates/deinklang/src/panels.rs`) and of the calibration.
        let band = |freq_hz: f32, gain_db: f32, q: f32| BandSettings {
            freq_hz,
            gain_db,
            q,
        };
        let low = Settings {
            input_gain_db: -20.0,
            highpass: HighpassSettings {
                enabled: true,
                freq_hz: 40.0,
            },
            denoise: DenoiseSettings {
                enabled: true,
                reduction_db: 0.0,
            },
            gate: GateSettings {
                enabled: true,
                threshold_db: -80.0,
                ratio: 1.0,
                range_db: 0.0,
                attack_ms: 0.5,
                hold_ms: 0.0,
                release_ms: 20.0,
            },
            eq: EqSettings {
                enabled: true,
                mud: band(150.0, -12.0, 0.3),
                warmth: band(80.0, -12.0, 0.3),
                presence: band(1_500.0, -12.0, 0.3),
                air: band(5_000.0, -12.0, 0.3),
            },
            compressor: CompressorSettings {
                enabled: true,
                threshold_db: -50.0,
                ratio: 1.0,
                knee_db: 0.0,
                attack_ms: 0.5,
                release_ms: 20.0,
                makeup_db: 0.0,
            },
            deesser: DeEsserSettings {
                enabled: true,
                split_hz: 3_000.0,
                threshold_db: -20.0,
                level_db: -30.0,
                range_db: 0.0,
            },
            output_gain_db: -12.0,
            limiter: LimiterSettings {
                enabled: true,
                ceiling_db: -12.0,
                release_ms: 20.0,
            },
            leveller: LevellerSettings {
                enabled: true,
                max_gain_db: 0.0,
                bass_db: 0.0,
            },
        };
        let high = Settings {
            input_gain_db: 30.0,
            highpass: HighpassSettings {
                enabled: false,
                freq_hz: 200.0,
            },
            denoise: DenoiseSettings {
                enabled: false,
                reduction_db: 40.0,
            },
            gate: GateSettings {
                enabled: false,
                threshold_db: -20.0,
                ratio: 8.0,
                range_db: 40.0,
                attack_ms: 50.0,
                hold_ms: 500.0,
                release_ms: 1_000.0,
            },
            eq: EqSettings {
                enabled: false,
                mud: band(600.0, 12.0, 4.0),
                warmth: band(400.0, 12.0, 4.0),
                presence: band(6_000.0, 12.0, 4.0),
                air: band(14_000.0, 12.0, 4.0),
            },
            compressor: CompressorSettings {
                enabled: false,
                threshold_db: 0.0,
                ratio: 10.0,
                knee_db: 18.0,
                attack_ms: 50.0,
                release_ms: 500.0,
                makeup_db: 24.0,
            },
            deesser: DeEsserSettings {
                enabled: false,
                split_hz: 9_000.0,
                threshold_db: 0.0,
                level_db: 0.0,
                range_db: 18.0,
            },
            output_gain_db: 18.0,
            limiter: LimiterSettings {
                enabled: false,
                ceiling_db: 0.0,
                release_ms: 300.0,
            },
            leveller: LevellerSettings {
                enabled: false,
                max_gain_db: 18.0,
                bass_db: 6.0,
            },
        };
        for settings in [low, high] {
            assert_eq!(decode(&encode(&settings)), settings);
        }
    }

    #[test]
    fn numbers_that_are_not_numbers_become_the_defaults() {
        let mut words = encode(&all_different());
        for word in &mut words {
            if *word > 1 {
                *word = f32::NAN.to_bits();
            }
        }
        let decoded = decode(&words);
        let mut expected = Settings::default();
        // The switches were left as they were.
        for stage in deinklang_dsp::Stage::ALL {
            expected.set_stage_enabled(stage, true);
        }
        assert_eq!(decoded, expected);

        words[0] = f32::INFINITY.to_bits();
        assert_eq!(decode(&words).input_gain_db, 0.0);
    }

    #[test]
    fn numbers_out_of_range_are_brought_back() {
        let mut words = [f32::MAX.to_bits(); WORDS];
        let high = decode(&words);
        assert_eq!(high.input_gain_db, 40.0);
        assert_eq!(high.compressor.makeup_db, 40.0);
        assert_eq!(high.highpass.freq_hz, 20_000.0);
        assert_eq!(high.gate.threshold_db, 0.0);
        assert_eq!(high.gate.ratio, 100.0);
        assert_eq!(high.gate.hold_ms, 10_000.0);
        assert_eq!(high.eq.presence.gain_db, 24.0);
        assert_eq!(high.eq.presence.q, 10.0);
        assert_eq!(high.compressor.knee_db, 48.0);
        assert_eq!(high.compressor.attack_ms, 10_000.0);
        assert_eq!(high.limiter.ceiling_db, 0.0);
        assert_eq!(high.leveller.max_gain_db, 18.0);
        assert_eq!(high.leveller.bass_db, 6.0);
        // Any word that is not zero switches on.
        assert!(high.limiter.enabled);
        assert!(high.leveller.enabled);

        words = [f32::MIN.to_bits(); WORDS];
        let low = decode(&words);
        assert_eq!(low.output_gain_db, -40.0);
        assert_eq!(low.eq.mud.gain_db, -24.0);
        assert_eq!(low.deesser.split_hz, 20.0);
        assert_eq!(low.deesser.range_db, 0.0);
        assert_eq!(low.compressor.ratio, 1.0);
        assert_eq!(low.compressor.knee_db, 0.0);
        assert_eq!(low.eq.air.q, 0.1);
        assert_eq!(low.gate.hold_ms, 0.0);
        assert_eq!(low.leveller.max_gain_db, 0.0);
        assert_eq!(low.leveller.bass_db, 0.0);
        // A time of nothing, or one too small to tell from it, is not
        // passed on.
        assert_eq!(low.limiter.release_ms, 0.01);
        words = [f32::from_bits(1).to_bits(); WORDS];
        assert_eq!(decode(&words).compressor.attack_ms, 0.01);

        let off = decode(&[0; WORDS]);
        for stage in deinklang_dsp::Stage::ALL {
            assert!(!off.stage_enabled(stage), "{stage:?}");
        }
    }
}
