//! The complete voice chain, from raw microphone signal to what the voice
//! chat receives.

use crate::compressor::Compressor;
use crate::deesser::DeEsser;
use crate::denoise::{self, Denoiser};
use crate::eq::{Equalizer, Highpass};
use crate::expander::Expander;
use crate::limiter::Limiter;
use crate::settings::Settings;
use crate::util::{Smoothed, db_to_lin};

/// Time over which gain changes and the bypass switch are faded.
const FADE_S: f32 = 0.02;

/// What happened during one call of [`VoiceChain::process`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meters {
    /// Highest absolute sample at the input, before any processing.
    pub input_peak: f32,
    /// Mean square at the input (take the square root for RMS).
    pub input_power: f32,
    pub output_peak: f32,
    pub output_power: f32,
    /// Largest reduction of each dynamics stage in dB (0 = idle).
    pub gate_db: f32,
    pub compressor_db: f32,
    pub deesser_db: f32,
    pub limiter_db: f32,
    /// Probability (0..1) that speech is present, from the noise suppression.
    pub voice: f32,
}

pub struct VoiceChain {
    sample_rate: f32,
    settings: Settings,
    input_gain: Smoothed,
    highpass: Highpass,
    /// Only available at 48 kHz, the rate the network was trained for.
    denoiser: Option<Denoiser>,
    gate: Expander,
    eq: Equalizer,
    compressor: Compressor,
    deesser: DeEsser,
    output_gain: Smoothed,
    limiter: Limiter,
    /// 0 = processed signal, 1 = original.
    bypass: Smoothed,
}

impl VoiceChain {
    pub fn new(sample_rate: f32, settings: &Settings) -> Self {
        let s = settings;
        Self {
            sample_rate,
            settings: *s,
            input_gain: Smoothed::new(db_to_lin(s.input_gain_db), FADE_S, sample_rate),
            highpass: Highpass::new(sample_rate, &s.highpass),
            denoiser: (sample_rate == denoise::SAMPLE_RATE).then(|| Denoiser::new(&s.denoise)),
            gate: Expander::new(sample_rate, &s.gate),
            eq: Equalizer::new(sample_rate, &s.eq),
            compressor: Compressor::new(sample_rate, &s.compressor),
            deesser: DeEsser::new(sample_rate, &s.deesser),
            output_gain: Smoothed::new(db_to_lin(s.output_gain_db), FADE_S, sample_rate),
            limiter: Limiter::new(sample_rate, &s.limiter),
            bypass: Smoothed::new(0.0, FADE_S, sample_rate),
        }
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Applies new parameters. Safe to call on the audio thread: it does not
    /// allocate, and filters keep their state.
    pub fn set_settings(&mut self, settings: &Settings) {
        let s = settings;
        self.settings = *s;
        self.input_gain.set(db_to_lin(s.input_gain_db));
        self.highpass.set(&s.highpass);
        if let Some(denoiser) = &mut self.denoiser {
            denoiser.set(&s.denoise);
        }
        self.gate.set(&s.gate);
        self.eq.set(&s.eq);
        self.compressor.set(&s.compressor);
        self.deesser.set(&s.deesser);
        self.output_gain.set(db_to_lin(s.output_gain_db));
        self.limiter.set(&s.limiter);
    }

    /// Switches between the processed signal and the untouched original
    /// (for comparing). The stages keep running while bypassed.
    pub fn set_bypass(&mut self, bypass: bool) {
        self.bypass.set(if bypass { 1.0 } else { 0.0 });
    }

    /// Delay between input and output in samples. Constant, whatever the
    /// settings are.
    pub fn latency_samples(&self) -> usize {
        let denoiser = if self.denoiser.is_some() {
            denoise::LATENCY_SAMPLES
        } else {
            0
        };
        denoiser + self.limiter.latency_samples()
    }

    /// Processes one block; `input` and `output` must have the same length.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> Meters {
        assert_eq!(input.len(), output.len());
        let mut meters = Meters::default();
        if input.is_empty() {
            return meters;
        }

        for (&raw, out) in input.iter().zip(output.iter_mut()) {
            // A broken driver must not poison the filter states for good.
            let raw = if raw.is_finite() { raw } else { 0.0 };
            meters.input_peak = meters.input_peak.max(raw.abs());
            meters.input_power += raw * raw;

            let x = raw * self.input_gain.tick();
            let x = self.highpass.process(x);
            let x = match &mut self.denoiser {
                Some(denoiser) => denoiser.process(x),
                None => x,
            };
            let x = self.gate.process(x);
            let x = self.eq.process_corrective(x);
            let x = self.compressor.process(x);
            let x = self.eq.process_tone(x);
            let x = self.deesser.process(x);
            let x = x * self.output_gain.tick();
            let x = self.limiter.process(x);

            meters.gate_db = meters.gate_db.max(self.gate.reduction_db());
            meters.compressor_db = meters.compressor_db.max(self.compressor.reduction_db());
            meters.deesser_db = meters.deesser_db.max(self.deesser.reduction_db());
            meters.limiter_db = meters.limiter_db.max(self.limiter.reduction_db());

            let bypass = self.bypass.tick();
            let y = x + (raw - x) * bypass;
            meters.output_peak = meters.output_peak.max(y.abs());
            meters.output_power += y * y;
            *out = y;
        }

        let len = input.len() as f32;
        meters.input_power /= len;
        meters.output_power /= len;
        meters.voice = self
            .denoiser
            .as_ref()
            .map_or(0.0, Denoiser::voice_probability);
        meters
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biquad::test_util::{noise, peak, rms, sine};
    use crate::settings::{Calibration, Macros};
    use crate::util::lin_to_db;

    const FS: f32 = 48_000.0;

    /// Settings in which no stage changes the signal.
    fn transparent() -> Settings {
        let mut s = Settings::default();
        s.highpass.enabled = false;
        s.denoise.enabled = false;
        s.gate.enabled = false;
        s.eq.enabled = false;
        s.compressor.enabled = false;
        s.deesser.enabled = false;
        s.limiter.enabled = false;
        s
    }

    /// The defaults without noise suppression, which would (rightly) treat
    /// the steady test tones as noise.
    fn tone_friendly() -> Settings {
        Macros {
            denoise: 0.0,
            ..Macros::default()
        }
        .to_settings(&Calibration::default())
    }

    fn run(chain: &mut VoiceChain, input: &[f32], block: usize) -> Vec<f32> {
        let mut output = vec![0.0; input.len()];
        for (i, o) in input.chunks(block).zip(output.chunks_mut(block)) {
            chain.process(i, o);
        }
        output
    }

    #[test]
    fn transparent_settings_only_delay() {
        let mut chain = VoiceChain::new(FS, &transparent());
        let latency = chain.latency_samples();
        assert_eq!(latency, 960 + 119);
        let input = sine(300.0, 0.4, FS, 24_000);
        let output = run(&mut chain, &input, 512);
        // The de-esser's band split shifts phases, so compare levels.
        assert!(output[latency..].iter().all(|y| y.abs() <= 0.4 + 1e-3));
        let gain = lin_to_db(rms(&output[12_000..]) / rms(&input[12_000..]));
        assert!(gain.abs() < 0.02, "{gain} dB");
    }

    #[test]
    fn result_does_not_depend_on_block_size() {
        let settings = Macros::default().to_settings(&Calibration::default());
        let mut input = sine(220.0, 0.2, FS, 48_000);
        for (x, n) in input.iter_mut().zip(noise(0.02, 48_000, 21)) {
            *x += n;
        }
        let reference = run(&mut VoiceChain::new(FS, &settings), &input, 48_000);
        for block in [1, 64, 441, 480, 1_024] {
            let output = run(&mut VoiceChain::new(FS, &settings), &input, block);
            assert_eq!(output, reference, "block size {block}");
        }
    }

    #[test]
    fn output_never_exceeds_the_ceiling() {
        let settings = Macros {
            density: 1.0,
            presence: 1.0,
            air: 1.0,
            warmth: 1.0,
            ..Macros::default()
        }
        .to_settings(&Calibration {
            input_gain_db: 30.0,
            noise_floor_db: -60.0,
        });
        let mut chain = VoiceChain::new(FS, &settings);
        let mut input = sine(180.0, 0.9, FS, 96_000);
        for (x, n) in input.iter_mut().zip(noise(0.9, 96_000, 4)) {
            *x += n;
        }
        let output = run(&mut chain, &input, 256);
        let ceiling = db_to_lin(settings.limiter.ceiling_db);
        assert!(peak(&output) <= ceiling, "{}", peak(&output));
        assert!(output.iter().all(|y| y.is_finite()));
    }

    #[test]
    fn broken_input_does_not_stick() {
        let settings = tone_friendly();
        let mut chain = VoiceChain::new(FS, &settings);
        let mut input = sine(300.0, 0.1, FS, 48_000);
        input[100] = f32::NAN;
        input[200] = f32::INFINITY;
        let output = run(&mut chain, &input, 128);
        assert!(output.iter().all(|y| y.is_finite()));
        assert!(rms(&output[24_000..]) > 0.01);
    }

    #[test]
    fn bypass_returns_the_original() {
        let settings = Macros::default().to_settings(&Calibration::default());
        let mut chain = VoiceChain::new(FS, &settings);
        chain.set_bypass(true);
        let input = sine(300.0, 0.1, FS, 48_000);
        let output = run(&mut chain, &input, 256);
        for n in 24_000..48_000 {
            assert!((output[n] - input[n]).abs() < 1e-5);
        }
    }

    #[test]
    fn meters_report_levels_and_activity() {
        let settings = tone_friendly();
        let mut chain = VoiceChain::new(FS, &settings);
        let input = sine(300.0, 0.5, FS, 48_000);
        let mut output = vec![0.0; 48_000];
        let mut last = Meters::default();
        for (i, o) in input.chunks(480).zip(output.chunks_mut(480)) {
            last = chain.process(i, o);
        }
        assert!((last.input_peak - 0.5).abs() < 1e-3);
        assert!((last.input_power.sqrt() - 0.5 / 2.0_f32.sqrt()).abs() < 1e-3);
        // A loud steady tone is far above the compressor's threshold.
        assert!(last.compressor_db > 3.0);
        assert!(last.gate_db < 0.1);
        assert!(last.output_peak > 0.1);
    }

    #[test]
    fn other_sample_rates_work_without_noise_suppression() {
        let settings = Macros::default().to_settings(&Calibration::default());
        let mut chain = VoiceChain::new(44_100.0, &settings);
        assert!(chain.latency_samples() < 200);
        let input = sine(300.0, 0.1, 44_100.0, 44_100);
        let output = run(&mut chain, &input, 256);
        assert!(rms(&output[22_050..]) > 0.01);
    }
}
