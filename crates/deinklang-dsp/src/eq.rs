//! Low cut and a four-band equaliser whose bands are named after what they
//! do to a voice.

use serde::{Deserialize, Serialize};

use crate::biquad::{Biquad, Coeffs};

/// Q values of the two sections of a fourth-order Butterworth filter.
const BUTTERWORTH_4_Q: [f32; 2] = [0.541_196_1, 1.306_563];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HighpassSettings {
    pub enabled: bool,
    /// Everything below is removed with 24 dB per octave: footfall, desk
    /// bumps, the boom of speaking close to the microphone.
    pub freq_hz: f32,
}

impl Default for HighpassSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            freq_hz: 75.0,
        }
    }
}

impl HighpassSettings {
    /// A low cut set to half the sample rate or more does nothing (see
    /// [`crate::biquad::in_band`]).
    pub fn coeffs(&self, sample_rate: f32) -> [Coeffs; 2] {
        if self.enabled {
            BUTTERWORTH_4_Q.map(|q| Coeffs::highpass(sample_rate, self.freq_hz, q))
        } else {
            [Coeffs::IDENTITY; 2]
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BandSettings {
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EqSettings {
    pub enabled: bool,
    /// Bell in the low mids; cutting here removes boxiness and "mud".
    /// Applied before the compressor.
    pub mud: BandSettings,
    /// Low shelf: body and warmth of the voice.
    pub warmth: BandSettings,
    /// Bell in the upper mids: intelligibility, how far "forward" a voice is.
    pub presence: BandSettings,
    /// High shelf: openness and "air".
    pub air: BandSettings,
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            mud: BandSettings {
                freq_hz: 300.0,
                gain_db: 0.0,
                q: 0.9,
            },
            warmth: BandSettings {
                freq_hz: 180.0,
                gain_db: 0.0,
                q: 0.7,
            },
            presence: BandSettings {
                freq_hz: 3_600.0,
                gain_db: 0.0,
                q: 0.8,
            },
            air: BandSettings {
                freq_hz: 9_500.0,
                gain_db: 0.0,
                q: 0.7,
            },
        }
    }
}

impl EqSettings {
    /// Coefficients in the order mud, warmth, presence, air. A band set to
    /// half the sample rate or more does nothing (see
    /// [`crate::biquad::in_band`]): at 16 kHz and below that is "air" as
    /// it comes.
    pub fn coeffs(&self, sample_rate: f32) -> [Coeffs; 4] {
        if !self.enabled {
            return [Coeffs::IDENTITY; 4];
        }
        let fs = sample_rate;
        [
            Coeffs::peaking(fs, self.mud.freq_hz, self.mud.gain_db, self.mud.q),
            Coeffs::low_shelf(fs, self.warmth.freq_hz, self.warmth.gain_db, self.warmth.q),
            Coeffs::peaking(
                fs,
                self.presence.freq_hz,
                self.presence.gain_db,
                self.presence.q,
            ),
            Coeffs::high_shelf(fs, self.air.freq_hz, self.air.gain_db, self.air.q),
        ]
    }
}

/// Gain of low cut and equaliser together at one frequency, in dB. This is
/// the curve shown in the user interface. It is what the filters do at this
/// sample rate, so a band that has no room in it shows as flat. (Above half
/// the sample rate there is no signal; asked for a frequency there, this
/// answers for the one it would be taken for.)
pub fn response_db(
    highpass: &HighpassSettings,
    eq: &EqSettings,
    sample_rate: f32,
    freq_hz: f32,
) -> f32 {
    highpass
        .coeffs(sample_rate)
        .iter()
        .chain(eq.coeffs(sample_rate).iter())
        .map(|c| c.magnitude_db(sample_rate, freq_hz))
        .sum()
}

pub struct Equalizer {
    sample_rate: f32,
    bands: [Biquad; 4],
}

impl Equalizer {
    pub fn new(sample_rate: f32, settings: &EqSettings) -> Self {
        let mut eq = Self {
            sample_rate,
            bands: [Biquad::default(); 4],
        };
        eq.set(settings);
        eq
    }

    pub fn set(&mut self, settings: &EqSettings) {
        for (band, coeffs) in self.bands.iter_mut().zip(settings.coeffs(self.sample_rate)) {
            band.set_coeffs(coeffs);
        }
    }

    /// The cut that belongs before the compressor, so the compressor does
    /// not react to what is removed anyway.
    #[inline]
    pub fn process_corrective(&mut self, x: f32) -> f32 {
        self.bands[0].process(x)
    }

    /// The tone shaping that belongs after the compressor, so the compressor
    /// does not work against it.
    #[inline]
    pub fn process_tone(&mut self, x: f32) -> f32 {
        let x = self.bands[1].process(x);
        let x = self.bands[2].process(x);
        self.bands[3].process(x)
    }
}

#[derive(Clone, Debug)]
pub struct Highpass {
    sample_rate: f32,
    sections: [Biquad; 2],
}

impl Highpass {
    pub fn new(sample_rate: f32, settings: &HighpassSettings) -> Self {
        let mut highpass = Self {
            sample_rate,
            sections: [Biquad::default(); 2],
        };
        highpass.set(settings);
        highpass
    }

    pub fn set(&mut self, settings: &HighpassSettings) {
        for (section, coeffs) in self
            .sections
            .iter_mut()
            .zip(settings.coeffs(self.sample_rate))
        {
            section.set_coeffs(coeffs);
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = self.sections[0].process(x);
        self.sections[1].process(x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biquad::test_util::{rms, sine};
    use crate::util::lin_to_db;

    const FS: f32 = 48_000.0;

    #[test]
    fn highpass_is_fourth_order_butterworth() {
        let settings = HighpassSettings::default();
        let mut highpass = Highpass::new(FS, &settings);
        let mut gain = |freq: f32| {
            let input = sine(freq, 0.5, FS, 48_000);
            let output: Vec<f32> = input.iter().map(|&x| highpass.process(x)).collect();
            lin_to_db(rms(&output[24_000..]) / rms(&input[24_000..]))
        };
        assert!((gain(75.0) + 3.0).abs() < 0.2);
        // One octave below: 24 dB down.
        assert!((gain(37.5) + 24.0).abs() < 0.5);
        assert!(gain(300.0).abs() < 0.1);
    }

    #[test]
    fn neutral_settings_are_flat() {
        let highpass = HighpassSettings {
            enabled: false,
            ..HighpassSettings::default()
        };
        let eq = EqSettings::default();
        for freq in [50.0, 300.0, 3_600.0, 15_000.0] {
            assert!(response_db(&highpass, &eq, FS, freq).abs() < 1e-4);
        }
    }

    #[test]
    fn response_matches_the_processed_signal() {
        let highpass = HighpassSettings::default();
        let mut eq_settings = EqSettings::default();
        eq_settings.mud.gain_db = -3.0;
        eq_settings.warmth.gain_db = 2.0;
        eq_settings.presence.gain_db = 4.0;
        eq_settings.air.gain_db = -2.5;
        let mut hp = Highpass::new(FS, &highpass);
        let mut eq = Equalizer::new(FS, &eq_settings);
        for freq in [60.0, 150.0, 300.0, 1_000.0, 3_600.0, 12_000.0] {
            let input = sine(freq, 0.25, FS, 48_000);
            let output: Vec<f32> = input
                .iter()
                .map(|&x| {
                    let x = hp.process(x);
                    let x = eq.process_corrective(x);
                    eq.process_tone(x)
                })
                .collect();
            let measured = lin_to_db(rms(&output[24_000..]) / rms(&input[24_000..]));
            let predicted = response_db(&highpass, &eq_settings, FS, freq);
            assert!((measured - predicted).abs() < 0.05, "{freq} Hz");
        }
    }

    #[test]
    fn disabled_eq_is_flat() {
        let mut settings = EqSettings::default();
        settings.presence.gain_db = 6.0;
        settings.enabled = false;
        assert!(settings.coeffs(FS).iter().all(|c| *c == Coeffs::IDENTITY));
    }

    #[test]
    fn each_band_works_where_its_name_says() {
        let highpass = HighpassSettings {
            enabled: false,
            ..HighpassSettings::default()
        };
        let gain = |eq: &EqSettings, freq: f32| response_db(&highpass, eq, FS, freq);

        // The two shelves: everything on one side of them, nothing on the
        // other.
        let mut eq = EqSettings::default();
        eq.air.gain_db = 6.0;
        assert!((gain(&eq, 20_000.0) - 6.0).abs() < 0.1);
        assert!(gain(&eq, 200.0).abs() < 0.1);
        let mut eq = EqSettings::default();
        eq.warmth.gain_db = 4.0;
        assert!((gain(&eq, 30.0) - 4.0).abs() < 0.1);
        assert!(gain(&eq, 5_000.0).abs() < 0.1);

        // The two bells: around their frequency, nothing far from it.
        let mut eq = EqSettings::default();
        eq.mud.gain_db = -5.0;
        assert!((gain(&eq, 300.0) + 5.0).abs() < 0.1);
        assert!(gain(&eq, 30.0).abs() < 0.2 && gain(&eq, 10_000.0).abs() < 0.1);
        let mut eq = EqSettings::default();
        eq.presence.gain_db = 5.0;
        assert!((gain(&eq, 3_600.0) - 5.0).abs() < 0.1);
        assert!(gain(&eq, 100.0).abs() < 0.1 && gain(&eq, 22_000.0).abs() < 0.2);
    }

    /// Every band and the low cut as far from neutral as the Windows
    /// effect lets settings get, at frequencies from far below to far
    /// above what a low sample rate holds.
    fn extreme_settings() -> Vec<(HighpassSettings, EqSettings)> {
        let mut all = Vec::new();
        for freq_hz in [20.0, 3_900.0, 3_999.9, 4_000.0, 7_999.0, 8_000.0, 20_000.0] {
            for (gain_db, q) in [(24.0, 10.0), (-24.0, 0.1), (24.0, 0.1), (-24.0, 10.0)] {
                let band = BandSettings {
                    freq_hz,
                    gain_db,
                    q,
                };
                all.push((
                    HighpassSettings {
                        enabled: true,
                        freq_hz,
                    },
                    EqSettings {
                        enabled: true,
                        mud: band,
                        warmth: band,
                        presence: band,
                        air: band,
                    },
                ));
            }
        }
        all
    }

    #[test]
    fn a_band_above_what_the_sample_rate_holds_does_nothing() {
        // The defaults at 8 kHz, where "air" (9.5 kHz) has no room.
        let mut eq = EqSettings::default();
        eq.air.gain_db = 6.0;
        eq.presence.gain_db = 6.0;
        let coeffs = eq.coeffs(8_000.0);
        assert_eq!(coeffs[3], Coeffs::IDENTITY);
        assert_ne!(coeffs[2], Coeffs::IDENTITY);
        // At 22.05 kHz it has.
        assert_ne!(eq.coeffs(22_050.0)[3], Coeffs::IDENTITY);

        // The low cut and every band right at half the sample rate, and
        // beyond.
        for (highpass, eq) in extreme_settings() {
            for fs in [8_000.0, 16_000.0] {
                let gone = highpass.freq_hz >= fs / 2.0;
                let identity = |c: &Coeffs| *c == Coeffs::IDENTITY;
                assert_eq!(highpass.coeffs(fs).iter().all(identity), gone);
                assert_eq!(eq.coeffs(fs).iter().all(identity), gone);
                if gone {
                    for freq in [50.0, 1_000.0, 3_000.0] {
                        assert_eq!(response_db(&highpass, &eq, fs, freq), 0.0);
                    }
                }
            }
        }
    }

    #[test]
    fn the_response_is_a_number_at_low_sample_rates_whatever_the_settings() {
        let mut all = extreme_settings();
        all.push((HighpassSettings::default(), EqSettings::default()));
        for (highpass, eq) in all {
            for fs in [8_000.0, 16_000.0] {
                // The frequencies the interface draws, to its right edge.
                for step in 0..=200 {
                    let freq = 20.0 * 1_000.0_f32.powf(step as f32 / 200.0);
                    let response = response_db(&highpass, &eq, fs, freq);
                    assert!(
                        response.is_finite() && response.abs() < 400.0,
                        "{freq} Hz at {fs} Hz: {response} dB with {eq:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn extreme_settings_at_low_sample_rates_filter_without_running_away() {
        for (highpass, eq_settings) in extreme_settings() {
            for fs in [8_000.0, 16_000.0] {
                let mut hp = Highpass::new(fs, &highpass);
                let mut eq = Equalizer::new(fs, &eq_settings);
                let mut process = |x: f32| {
                    let x = hp.process(x);
                    let x = eq.process_corrective(x);
                    eq.process_tone(x)
                };
                // The level settles where the response says, which it
                // would not if a section were unstable ...
                // (A tone that is exact: eight samples to a cycle. The
                // rounding of any other is a noise that the narrow bands
                // would bring up.)
                let freq = fs / 8.0;
                let input: Vec<f32> = (0..4 * fs as usize)
                    .map(|n| 0.25 * (std::f64::consts::FRAC_PI_4 * (n % 8) as f64).sin() as f32)
                    .collect();
                let output: Vec<f32> = input.iter().map(|&x| process(x)).collect();
                let tail = 3 * fs as usize;
                let measured = lin_to_db(rms(&output[tail..]) / rms(&input[tail..]));
                let predicted = response_db(&highpass, &eq_settings, fs, freq);
                // (Where next to nothing is left of the tone, what is
                // measured is the rounding of the tone itself.)
                assert!(
                    (measured - predicted).abs() < 0.1 || predicted < -60.0,
                    "at {fs} Hz: {measured} dB, not {predicted} dB, with {eq_settings:?}"
                );
                // ... and it dies away when the signal ends. (The
                // narrowest bands at 20 Hz ring for seconds.)
                let silence: Vec<f32> = (0..12 * fs as usize).map(|_| process(0.0)).collect();
                let end = rms(&silence[11 * fs as usize..]);
                assert!(
                    end < 1e-3 * rms(&output[tail..]).max(1e-3),
                    "at {fs} Hz: {end} is left with {eq_settings:?}"
                );
            }
        }
    }
}
