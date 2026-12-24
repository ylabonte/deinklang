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
    /// Coefficients in the order mud, warmth, presence, air.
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
/// the curve shown in the user interface.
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
}
