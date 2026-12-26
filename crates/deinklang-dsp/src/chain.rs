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
/// Time over which a stage with a delay is faded into or out of the path.
const SWITCH_FADE_S: f32 = 0.01;

/// The loudest sample the chain takes in: 36 dB over full scale, which no
/// microphone delivers. Far above it the stages stop computing with numbers
/// (a square overflows, a filter state becomes infinite) and do not come
/// back from that by themselves.
pub const INPUT_LIMIT: f32 = 64.0;

/// Takes a stage that delays the signal into and out of the path. While the
/// stage is off it does not run and the signal passes without its delay;
/// switching is a short crossfade between the two paths.
struct Insert {
    on: bool,
    /// 0 = around the stage, 1 = through it.
    mix: f32,
    step: f32,
    /// How long the stage runs unheard before it is faded in, so that
    /// nothing from before the pause is left in its buffers.
    warmup: usize,
    warming: usize,
}

impl Insert {
    fn new(on: bool, warmup: usize, sample_rate: f32) -> Self {
        Self {
            on,
            mix: if on { 1.0 } else { 0.0 },
            step: 1.0 / (SWITCH_FADE_S * sample_rate).max(1.0),
            warmup,
            warming: 0,
        }
    }

    /// Returns whether the stage starts again after a pause, which is the
    /// moment to clear what it still holds.
    fn set(&mut self, on: bool) -> bool {
        // A stage that is still fading out has run all along and needs no
        // warm-up.
        let restart = on && !self.on && self.mix == 0.0;
        if restart {
            self.warming = self.warmup;
        }
        self.on = on;
        restart
    }

    /// Whether the stage has to process the current sample.
    fn active(&self) -> bool {
        self.on || self.mix > 0.0
    }

    /// Advances the fade by one sample and blends the signal before the
    /// stage (`direct`) with the signal after it (`staged`).
    fn blend(&mut self, direct: f32, staged: f32) -> f32 {
        if !self.on {
            self.mix = (self.mix - self.step).max(0.0);
        } else if self.warming > 0 {
            self.warming -= 1;
        } else {
            self.mix = (self.mix + self.step).min(1.0);
        }
        // The ends exactly, so that a stage that is fully in the path is
        // not altered by rounding (the limiter's ceiling must hold).
        if self.mix >= 1.0 {
            staged
        } else if self.mix <= 0.0 {
            direct
        } else {
            direct + (staged - direct) * self.mix
        }
    }
}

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
    denoiser_insert: Insert,
    gate: Expander,
    eq: Equalizer,
    compressor: Compressor,
    deesser: DeEsser,
    output_gain: Smoothed,
    limiter: Limiter,
    limiter_insert: Insert,
    /// 0 = processed signal, 1 = original.
    bypass: Smoothed,
}

impl VoiceChain {
    pub fn new(sample_rate: f32, settings: &Settings) -> Self {
        let s = settings;
        let limiter = Limiter::new(sample_rate, &s.limiter);
        Self {
            sample_rate,
            settings: *s,
            input_gain: Smoothed::new(db_to_lin(s.input_gain_db), FADE_S, sample_rate),
            highpass: Highpass::new(sample_rate, &s.highpass),
            denoiser: (sample_rate == denoise::SAMPLE_RATE).then(|| Denoiser::new(&s.denoise)),
            denoiser_insert: Insert::new(s.denoise.enabled, denoise::WARMUP_SAMPLES, sample_rate),
            gate: Expander::new(sample_rate, &s.gate),
            eq: Equalizer::new(sample_rate, &s.eq),
            compressor: Compressor::new(sample_rate, &s.compressor),
            deesser: DeEsser::new(sample_rate, &s.deesser),
            output_gain: Smoothed::new(db_to_lin(s.output_gain_db), FADE_S, sample_rate),
            limiter_insert: Insert::new(s.limiter.enabled, limiter.warmup_samples(), sample_rate),
            limiter,
            bypass: Smoothed::new(0.0, FADE_S, sample_rate),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Applies new parameters. Safe to call on the audio thread: it does not
    /// allocate, and filters keep their state. Switching a stage that delays
    /// the signal changes [`Self::latency_samples`]; the signal moves to the
    /// new timing in a crossfade of a few hundredths of a second.
    pub fn set_settings(&mut self, settings: &Settings) {
        let s = settings;
        self.settings = *s;
        self.input_gain.set(db_to_lin(s.input_gain_db));
        self.highpass.set(&s.highpass);
        if let Some(denoiser) = &mut self.denoiser {
            denoiser.set(&s.denoise);
        }
        self.denoiser_insert.set(s.denoise.enabled);
        self.gate.set(&s.gate);
        self.eq.set(&s.eq);
        self.compressor.set(&s.compressor);
        self.deesser.set(&s.deesser);
        self.output_gain.set(db_to_lin(s.output_gain_db));
        self.limiter.set(&s.limiter);
        if self.limiter_insert.set(s.limiter.enabled) {
            self.limiter.reset();
        }
    }

    /// Switches between the processed signal and the untouched original
    /// (for comparing). The stages keep running while bypassed.
    pub fn set_bypass(&mut self, bypass: bool) {
        self.bypass.set(if bypass { 1.0 } else { 0.0 });
    }

    /// Delay between input and output in samples with the current settings:
    /// what the stages that are switched on add up to.
    pub fn latency_samples(&self) -> usize {
        self.settings.latency_samples(self.sample_rate)
    }

    /// Processes one block; `input` and `output` must have the same length.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> Meters {
        assert_eq!(input.len(), output.len());
        let mut meters = Meters::default();
        if input.is_empty() {
            return meters;
        }

        for (&raw, out) in input.iter().zip(output.iter_mut()) {
            // A broken driver must not poison the filter states for good:
            // what is not a number counts as silence, and what is absurdly
            // loud is cut off.
            let raw = if raw.is_finite() {
                raw.clamp(-INPUT_LIMIT, INPUT_LIMIT)
            } else {
                0.0
            };
            meters.input_peak = meters.input_peak.max(raw.abs());
            meters.input_power += raw * raw;

            let x = raw * self.input_gain.tick();
            let x = self.highpass.process(x);
            let x = match &mut self.denoiser {
                Some(denoiser) if self.denoiser_insert.active() => {
                    let cleaned = denoiser.process(x);
                    self.denoiser_insert.blend(x, cleaned)
                }
                _ => x,
            };
            let x = self.gate.process(x);
            let x = self.eq.process_corrective(x);
            let x = self.compressor.process(x);
            let x = self.eq.process_tone(x);
            let x = self.deesser.process(x);
            let x = x * self.output_gain.tick();
            let x = if self.limiter_insert.active() {
                let limited = self.limiter.process(x);
                meters.limiter_db = meters.limiter_db.max(self.limiter.reduction_db());
                self.limiter_insert.blend(x, limited)
            } else {
                x
            };

            meters.gate_db = meters.gate_db.max(self.gate.reduction_db());
            meters.compressor_db = meters.compressor_db.max(self.compressor.reduction_db());
            meters.deesser_db = meters.deesser_db.max(self.deesser.reduction_db());

            let bypass = self.bypass.tick();
            let y = x + (raw - x) * bypass;
            meters.output_peak = meters.output_peak.max(y.abs());
            meters.output_power += y * y;
            *out = y;
        }

        let len = input.len() as f32;
        meters.input_power /= len;
        meters.output_power /= len;
        // A stage that does not run has nothing current to say.
        meters.voice = match &self.denoiser {
            Some(denoiser) if self.denoiser_insert.active() => denoiser.voice_probability(),
            _ => 0.0,
        };
        meters
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biquad::test_util::{noise, peak, rms, sine};
    use crate::denoise::DenoiseSettings;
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

    /// Noise suppression that only delays: with no reduction allowed, all
    /// of the time-aligned original is mixed back in.
    const DELAY_ONLY: DenoiseSettings = DenoiseSettings {
        enabled: true,
        reduction_db: 0.0,
    };

    /// The lag at which `output` matches `input` best within `range`.
    fn measured_delay(input: &[f32], output: &[f32], range: std::ops::Range<usize>) -> usize {
        let correlation = |lag: usize| -> f64 {
            range
                .clone()
                .map(|n| f64::from(output[n]) * f64::from(input[n - lag]))
                .sum()
        };
        (0..2_000)
            .max_by(|&a, &b| correlation(a).total_cmp(&correlation(b)))
            .unwrap()
    }

    #[test]
    fn transparent_settings_change_nothing_but_phase() {
        let mut chain = VoiceChain::new(FS, &transparent());
        assert_eq!(chain.latency_samples(), 0);
        let input = sine(300.0, 0.4, FS, 24_000);
        let output = run(&mut chain, &input, 512);
        // The de-esser's band split shifts phases, so compare levels.
        assert!(output.iter().all(|y| y.abs() <= 0.4 + 1e-3));
        let gain = lin_to_db(rms(&output[12_000..]) / rms(&input[12_000..]));
        assert!(gain.abs() < 0.02, "{gain} dB");
    }

    #[test]
    fn only_stages_that_are_on_delay_the_signal() {
        let input = noise(0.2, 48_000, 5);
        let delay = |settings: &Settings| {
            let mut chain = VoiceChain::new(FS, settings);
            let output = run(&mut chain, &input, 256);
            (
                chain.latency_samples(),
                measured_delay(&input, &output, 30_000..40_000),
            )
        };

        // What remains with everything off is the phase shift of the
        // de-esser's band split, a sample or two.
        let (reported, base) = delay(&transparent());
        assert_eq!(reported, 0);
        assert!(base <= 2, "{base}");

        let mut settings = transparent();
        settings.denoise = DELAY_ONLY;
        assert_eq!(delay(&settings), (960, base + 960));

        settings.limiter.enabled = true;
        assert_eq!(delay(&settings), (960 + 119, base + 960 + 119));

        settings.denoise.enabled = false;
        assert_eq!(delay(&settings), (119, base + 119));
    }

    #[test]
    fn switching_at_run_time_changes_the_delay() {
        let input = noise(0.2, 144_000, 5);
        let mut settings = transparent();
        settings.denoise = DELAY_ONLY;
        let mut chain = VoiceChain::new(FS, &settings);
        let mut output = vec![0.0; input.len()];
        for (index, (i, o)) in input.chunks(480).zip(output.chunks_mut(480)).enumerate() {
            match index {
                // Off after one second, on again after two.
                100 => settings.denoise.enabled = false,
                200 => settings.denoise.enabled = true,
                _ => {}
            }
            chain.set_settings(&settings);
            chain.process(i, o);
        }
        let base = measured_delay(&input, &output, 70_000..90_000);
        assert!(base <= 2, "{base}");
        assert_eq!(measured_delay(&input, &output, 20_000..40_000), base + 960);
        assert_eq!(
            measured_delay(&input, &output, 120_000..140_000),
            base + 960
        );
    }

    /// The steepest step between two samples of `signal`, as a multiple of
    /// the steepest step of a pure tone of that frequency and amplitude.
    fn steepness(signal: &[f32], hz: f32, amplitude: f32) -> f32 {
        let natural = amplitude * std::f32::consts::TAU * hz / FS;
        let steepest = signal
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f32::max);
        steepest / natural
    }

    /// Taking a stage in or out moves the signal in time; that must not
    /// become a click, at whatever moment the switch is thrown.
    #[test]
    fn switching_a_delaying_stage_is_smooth() {
        // A tone that does not fit the delays a whole number of times, so
        // that the two paths really differ.
        const HZ: f32 = 310.0;
        const BLOCK: usize = 64;
        let mut settings = transparent();
        settings.denoise = DELAY_ONLY;
        settings.limiter.enabled = true;
        let mut chain = VoiceChain::new(FS, &settings);
        let input = sine(HZ, 0.4, FS, 2_000 * BLOCK);
        let mut output = vec![0.0; input.len()];
        for (index, (i, o)) in input
            .chunks(BLOCK)
            .zip(output.chunks_mut(BLOCK))
            .enumerate()
        {
            match index {
                // The fade takes 480 samples, the noise suppression's
                // warm-up 2880 and the limiter's 240.
                400 => settings.denoise.enabled = false,
                // Back on in the middle of the fade out.
                403 => settings.denoise.enabled = true,
                600 => settings.denoise.enabled = false,
                700 => settings.denoise.enabled = true,
                // Off again during the warm-up.
                710 => settings.denoise.enabled = false,
                800 => settings.denoise.enabled = true,
                // Off again in the middle of the fade in.
                850 => settings.denoise.enabled = false,
                1_000 => settings.denoise.enabled = true,
                // The same for the limiter.
                1_200 => settings.limiter.enabled = false,
                1_203 => settings.limiter.enabled = true,
                1_300 => settings.limiter.enabled = false,
                1_400 => settings.limiter.enabled = true,
                1_402 => settings.limiter.enabled = false,
                1_500 => settings.limiter.enabled = true,
                1_506 => settings.limiter.enabled = false,
                1_700 => settings.limiter.enabled = true,
                _ => {}
            }
            chain.set_settings(&settings);
            chain.process(i, o);
        }
        // The first samples are the tone arriving out of the initial delay.
        let steepness = steepness(&output[2_000..], HZ, 0.4);
        assert!(steepness < 1.3, "{steepness} times the tone's own");
        // ... and it is still the full tone at the end.
        assert!((peak(&output[120_000..]) - 0.4).abs() < 1e-3);
    }

    /// A stage that is off does not run, so its buffers still hold what it
    /// processed last. None of that may be heard when it comes back.
    #[test]
    fn nothing_old_is_heard_when_a_stage_comes_back() {
        for stage in ["noise suppression", "limiter"] {
            let mut settings = transparent();
            let switch = |settings: &mut Settings, on: bool| {
                if stage == "limiter" {
                    settings.limiter.enabled = on;
                } else {
                    settings.denoise = DenoiseSettings {
                        enabled: on,
                        ..DELAY_ONLY
                    };
                }
            };
            switch(&mut settings, true);
            let mut chain = VoiceChain::new(FS, &settings);
            run(&mut chain, &sine(300.0, 0.4, FS, 24_000), 256);

            switch(&mut settings, false);
            chain.set_settings(&settings);
            let silence = vec![0.0; 24_000];
            let fading = run(&mut chain, &silence, 256);
            // The tone leaves with the stage ...
            assert!(peak(&fading[..200]) > 0.1, "{stage}");
            assert_eq!(peak(&fading[12_000..]), 0.0, "{stage}");

            // ... and does not return with it.
            switch(&mut settings, true);
            chain.set_settings(&settings);
            let back = run(&mut chain, &silence, 256);
            assert_eq!(peak(&back), 0.0, "{stage}");
        }
    }

    /// The limiter's release carries on from where it stood. Switched off
    /// while it was turning a loud signal down, it must not come back still
    /// turning down.
    #[test]
    fn the_limiter_comes_back_without_its_old_gain() {
        const HZ: f32 = 310.0;
        let mut settings = transparent();
        settings.limiter.enabled = true;
        let mut chain = VoiceChain::new(FS, &settings);
        // Far over the ceiling, up to the switch and through the fade out.
        run(&mut chain, &sine(HZ, 3.5, FS, 24_000), 240);
        settings.limiter.enabled = false;
        chain.set_settings(&settings);
        run(&mut chain, &sine(HZ, 3.5, FS, 2_400), 240);
        run(&mut chain, &sine(HZ, 0.1, FS, 48_000), 240);

        settings.limiter.enabled = true;
        chain.set_settings(&settings);
        let quiet = sine(HZ, 0.1, FS, 4_800);
        let mut output = vec![0.0; quiet.len()];
        let mut reduction = 0.0_f32;
        for (i, o) in quiet.chunks(240).zip(output.chunks_mut(240)) {
            reduction = reduction.max(chain.process(i, o).limiter_db);
        }
        // Nothing to limit, so nothing is turned down ...
        assert_eq!(reduction, 0.0);
        // ... the tone has its level as soon as the limiter is back in the
        // path (240 samples of warm-up, 480 of fade) ...
        let back = &output[720..720 + 2 * 155];
        assert!((peak(back) - 0.1).abs() < 1e-3, "{}", peak(back));
        // ... and neither the loud tone nor a gap shows up on the way.
        assert!(peak(&output) < 0.1 + 1e-4);
        let steepness = steepness(&output, HZ, 0.1);
        assert!(steepness < 1.3, "{steepness} times the tone's own");
    }

    /// Something like a voice: a fundamental with harmonics that fall off,
    /// over a little noise.
    fn voice(fundamental: f32, amplitude: f32, len: usize, seed: u32) -> Vec<f32> {
        let mut signal = noise(amplitude * 0.02, len, seed);
        for harmonic in 1..=24 {
            let level = amplitude / harmonic as f32;
            let tone = sine(fundamental * harmonic as f32, level, FS, len);
            for (x, t) in signal.iter_mut().zip(tone) {
                *x += t;
            }
        }
        signal
    }

    /// The noise suppression remembers more than a second of signal in
    /// several places. What it heard before a pause must not colour what it
    /// does after it.
    #[test]
    fn the_noise_suppression_comes_back_without_its_past() {
        let after = voice(140.0, 0.1, 24_000, 3);
        let pause = voice(140.0, 0.1, 24_000, 4);
        let run_after = |before: &[f32]| {
            let mut settings = transparent();
            settings.denoise = DenoiseSettings {
                enabled: true,
                reduction_db: 30.0,
            };
            let mut chain = VoiceChain::new(FS, &settings);
            run(&mut chain, before, 256);
            settings.denoise.enabled = false;
            chain.set_settings(&settings);
            run(&mut chain, &pause, 256);
            settings.denoise.enabled = true;
            chain.set_settings(&settings);
            run(&mut chain, &after, 256)
        };
        // Two very different pasts: a low loud voice and a high quiet one.
        let one = run_after(&voice(95.0, 0.3, 48_000, 1));
        let other = run_after(&voice(260.0, 0.03, 48_000, 2));
        // Frame by frame from the moment of switching on: whenever the
        // stage becomes audible, the two results have to agree by then.
        let worst = one
            .chunks(480)
            .zip(other.chunks(480))
            .take(20)
            .map(|(a, b)| {
                let difference: Vec<f32> = a.iter().zip(b).map(|(x, y)| x - y).collect();
                lin_to_db(rms(&difference) / rms(a))
            })
            .fold(f32::NEG_INFINITY, f32::max);
        // About -40 dB remain, from the network's own memory. A warm-up of
        // four frames instead of six leaves -30 dB, one of two frames -19.
        assert!(worst < -33.0, "{worst} dB");
    }

    #[test]
    fn a_stage_that_is_off_reports_nothing() {
        let mut settings = Macros::default().to_settings(&Calibration::default());
        settings.output_gain_db = 30.0;
        let mut chain = VoiceChain::new(FS, &settings);
        let input = sine(300.0, 0.5, FS, 48_000);
        let mut output = vec![0.0; 480];
        let mut last = Meters::default();
        for block in input.chunks(480) {
            last = chain.process(block, &mut output);
        }
        assert!(last.limiter_db > 3.0);

        settings.limiter.enabled = false;
        settings.denoise.enabled = false;
        chain.set_settings(&settings);
        for block in input.chunks(480) {
            last = chain.process(block, &mut output);
        }
        assert_eq!(last.limiter_db, 0.0);
        assert_eq!(last.voice, 0.0);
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
    fn a_burst_far_beyond_full_scale_does_not_stick() {
        // With the noise suppression on: its transform is what such
        // numbers break first.
        let settings = Macros::default().to_settings(&Calibration::default());
        let ceiling = db_to_lin(settings.limiter.ceiling_db);
        for burst in [1.0e16, 1.0e20, f32::MAX, -f32::MAX] {
            let mut chain = VoiceChain::new(FS, &settings);
            let mut input = noise(0.1, 96_000, 9);
            input[4_800..5_280].fill(burst);
            let output = run(&mut chain, &input, 480);
            assert!(output.iter().all(|y| y.is_finite()), "{burst}");
            assert!(peak(&output) <= ceiling, "{burst}");
            assert!(rms(&output[48_000..]) > 0.001, "{burst}");
        }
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

    #[test]
    fn new_parameters_apply_at_other_sample_rates_too() {
        const RATE: f32 = 44_100.0;
        let mut settings = transparent();
        let mut chain = VoiceChain::new(RATE, &settings);
        let input = sine(300.0, 0.1, RATE, 44_100);
        let before = run(&mut chain, &input, 256);

        // Asking for the noise suppression, which this rate does not have,
        // costs nothing; everything else follows.
        settings.denoise.enabled = true;
        settings.output_gain_db = 6.0;
        chain.set_settings(&settings);
        assert_eq!(chain.latency_samples(), 0);
        let after = run(&mut chain, &input, 256);
        let gain = lin_to_db(rms(&after[22_050..]) / rms(&before[22_050..]));
        assert!((gain - 6.0).abs() < 0.05, "{gain} dB");
    }

    #[test]
    fn an_empty_block_is_no_block() {
        let settings = tone_friendly();
        let mut chain = VoiceChain::new(FS, &settings);
        // Not a number would come out of averaging over nothing.
        assert_eq!(chain.process(&[], &mut []), Meters::default());
        let input = sine(300.0, 0.1, FS, 4_800);
        let mut output = run(&mut chain, &input[..2_400], 480);
        chain.process(&[], &mut []);
        output.extend(run(&mut chain, &input[2_400..], 480));
        assert_eq!(
            output,
            run(&mut VoiceChain::new(FS, &settings), &input, 480)
        );
    }
}
