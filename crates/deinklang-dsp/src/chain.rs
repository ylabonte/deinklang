//! The complete voice chain, from raw microphone signal to what the voice
//! chat receives.

use crate::compressor::Compressor;
use crate::deesser::DeEsser;
use crate::denoise::{self, Denoiser};
use crate::eq::{Equalizer, Highpass};
use crate::expander::Expander;
use crate::leveller::Leveller;
use crate::limiter::Limiter;
use crate::settings::Settings;
use crate::util::{Smoothed, db_to_lin};

/// The sample rates the chain works at: those a microphone commonly runs
/// at. The noise suppression is what limits them, its network only exists
/// at 48 kHz, and the way there and back is prepared for each of these.
pub const SAMPLE_RATES: [u32; 13] = [
    8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400,
    192_000,
];

/// Whether the chain works at this sample rate. Whoever has audio at a
/// rate of its own asks here before building a chain.
pub fn supports(sample_rate: f32) -> bool {
    SAMPLE_RATES
        .iter()
        .any(|&supported| supported as f32 == sample_rate)
}

/// The supported sample rates in Hz as words, for messages: "8000, 11025,
/// ... or 192000".
pub fn sample_rate_list() -> String {
    let [others @ .., last] = &SAMPLE_RATES;
    let others: Vec<String> = others.iter().map(u32::to_string).collect();
    format!("{} or {last}", others.join(", "))
}

/// Time over which gain changes and the bypass switch are faded.
const FADE_S: f32 = 0.02;
/// Time over which a stage with a delay is faded into or out of the path.
const SWITCH_FADE_S: f32 = 0.01;
/// How long the chain runs unheard after a [`VoiceChain::restart`], beyond
/// its delay: until the network of the noise suppression has forgotten what
/// it heard before the pause (it takes [`denoise::warmup_samples`]), and until
/// the detectors of gate and compressor, which begin anew, have found the
/// level of the signal.
const RESTART_S: f32 = 0.2;

/// The loudest sample the chain takes in: 36 dB over full scale, which no
/// microphone delivers. Far above it the stages stop computing with numbers
/// (a square overflows, a filter state becomes infinite) and do not come
/// back from that by themselves.
pub const INPUT_LIMIT: f32 = 64.0;

/// A sample from outside as the chain takes it in. A broken driver must not
/// poison the filter states for good: what is not a number counts as silence,
/// and what is absurdly loud is cut off.
#[inline]
pub fn taken_in(raw: f32) -> f32 {
    if raw.is_finite() {
        raw.clamp(-INPUT_LIMIT, INPUT_LIMIT)
    } else {
        0.0
    }
}

/// Takes a stage that delays the signal into and out of the path. While the
/// stage is off it does not run and the signal passes without its delay;
/// switching is a short crossfade between the two paths.
///
/// The chain has one for each of its own stages with a delay, and the Windows
/// effect one for the whole chain.
pub struct Insert {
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
    /// `warmup` is in samples, `fade_s` the length of the crossfade in
    /// seconds.
    pub fn new(on: bool, warmup: usize, fade_s: f32, sample_rate: f32) -> Self {
        Self {
            on,
            mix: if on { 1.0 } else { 0.0 },
            step: 1.0 / (fade_s * sample_rate).max(1.0),
            warmup,
            warming: 0,
        }
    }

    /// Returns whether the stage starts again after a pause, which is the
    /// moment to clear what it still holds.
    pub fn set(&mut self, on: bool) -> bool {
        // A stage that is still fading out has run all along and needs no
        // warm-up.
        let restart = on && !self.on && self.mix == 0.0;
        if restart {
            self.warming = self.warmup;
        }
        self.on = on;
        restart
    }

    /// Is where it is going at once, without warm-up and fade: for when
    /// nobody hears the signal, or the stage is not to be heard any more.
    pub fn settle(&mut self) {
        self.mix = if self.on { 1.0 } else { 0.0 };
        self.warming = 0;
    }

    /// Whether the stage has to process the current sample.
    pub fn active(&self) -> bool {
        self.on || self.mix > 0.0
    }

    /// Advances the fade by one sample and blends the signal before the
    /// stage (`direct`) with the signal after it (`staged`).
    fn blend(&mut self, direct: f32, staged: f32) -> f32 {
        self.advance();
        self.blended(direct, staged)
    }

    /// Advances the fade by one sample.
    pub fn advance(&mut self) {
        if !self.on {
            self.mix = (self.mix - self.step).max(0.0);
        } else if self.warming > 0 {
            self.warming -= 1;
        } else {
            self.mix = (self.mix + self.step).min(1.0);
        }
    }

    /// The blend of the two as the fade stands, without advancing it.
    pub fn blended(&self, direct: f32, staged: f32) -> f32 {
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
    /// Largest gain of the leveller in dB (0 = none): what it added to the
    /// voice to make up for the distance to the microphone.
    pub leveller_db: f32,
}

pub struct VoiceChain {
    sample_rate: f32,
    settings: Settings,
    input_gain: Smoothed,
    highpass: Highpass,
    /// At every rate in [`SAMPLE_RATES`]. At any other there is none, and
    /// the rest of the chain runs without it.
    denoiser: Option<Denoiser>,
    denoiser_insert: Insert,
    leveller: Leveller,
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
    /// A chain for a signal at `sample_rate`, which is meant to be one of
    /// [`SAMPLE_RATES`] (see [`supports`]). Everything the chain will ever
    /// need is allocated here.
    pub fn new(sample_rate: f32, settings: &Settings) -> Self {
        let s = settings;
        let limiter = Limiter::new(sample_rate, &s.limiter);
        Self {
            sample_rate,
            settings: *s,
            input_gain: Smoothed::new(db_to_lin(s.input_gain_db), FADE_S, sample_rate),
            highpass: Highpass::new(sample_rate, &s.highpass),
            denoiser: Denoiser::new(sample_rate, &s.denoise),
            denoiser_insert: Insert::new(
                s.denoise.enabled,
                denoise::warmup_samples(sample_rate),
                SWITCH_FADE_S,
                sample_rate,
            ),
            leveller: Leveller::new(sample_rate, &s.leveller, s.gate.threshold_db),
            gate: Expander::new(sample_rate, &s.gate),
            eq: Equalizer::new(sample_rate, &s.eq),
            compressor: Compressor::new(sample_rate, &s.compressor),
            deesser: DeEsser::new(sample_rate, &s.deesser),
            output_gain: Smoothed::new(db_to_lin(s.output_gain_db), FADE_S, sample_rate),
            limiter_insert: Insert::new(
                s.limiter.enabled,
                limiter.warmup_samples(),
                SWITCH_FADE_S,
                sample_rate,
            ),
            limiter,
            bypass: Smoothed::new(0.0, FADE_S, sample_rate),
        }
    }

    /// The leveller, for tests that ask what it has settled on.
    #[cfg(test)]
    pub(crate) fn leveller(&self) -> &Leveller {
        &self.leveller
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
        self.leveller.set(&s.leveller, s.gate.threshold_db);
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

    /// For going on after a pause in which the chain was not given the
    /// signal: forgets what it heard before, as far as it can. Safe to call
    /// on the audio thread. The settings stay, and are in force at once.
    ///
    /// The network of the noise suppression, with what waits around it,
    /// cannot be cleared without allocating it anew. So the chain has to run
    /// unheard for [`Self::warmup_samples`] before it is as good as new.
    pub fn restart(&mut self) {
        let (rate, s) = (self.sample_rate, &self.settings);
        // None of the stages made anew here has memory of its own to
        // allocate.
        self.input_gain.settle();
        self.highpass = Highpass::new(rate, &s.highpass);
        self.denoiser_insert.settle();
        self.leveller = Leveller::new(rate, &s.leveller, s.gate.threshold_db);
        self.gate = Expander::new(rate, &s.gate);
        self.eq = Equalizer::new(rate, &s.eq);
        self.compressor = Compressor::new(rate, &s.compressor);
        self.deesser = DeEsser::new(rate, &s.deesser);
        self.output_gain.settle();
        self.limiter.reset();
        self.limiter_insert.settle();
        self.bypass.settle();
    }

    /// How many samples the chain has to run unheard after a
    /// [`Self::restart`]. That does not depend on the settings: it is enough
    /// with every stage switched on that delays the signal.
    pub fn warmup_samples(&self) -> usize {
        denoise::latency_samples(self.sample_rate)
            + self.limiter.latency_samples()
            + (RESTART_S * self.sample_rate) as usize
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
            let raw = taken_in(raw);
            meters.input_peak = meters.input_peak.max(raw.abs());
            meters.input_power += raw * raw;

            let x = raw * self.input_gain.tick();
            let x = self.highpass.process(x);
            // `sound` is the same moment of the signal as it was in front
            // of the noise suppression, for the leveller: what the
            // suppression held back while it worked, on the same way
            // through or around the stage as the signal itself.
            let (x, sound, voice) = match &mut self.denoiser {
                Some(denoiser) if self.denoiser_insert.active() => {
                    let cleaned = denoiser.process(x);
                    let through = self.denoiser_insert.blend(x, cleaned);
                    let sound = self.denoiser_insert.blended(x, denoiser.original());
                    (through, sound, denoiser.voice_probability())
                }
                // The leveller needs the network's judgement, not its
                // signal: while the noise suppression is off the network
                // listens on, and the signal goes around it undelayed.
                Some(denoiser) if self.leveller.listens() => {
                    denoiser.process(x);
                    (x, x, denoiser.voice_probability())
                }
                _ => (x, x, 0.0),
            };
            // The gate judges the signal as it was before the leveller: it
            // opens and closes exactly when it would without that stage.
            let key = x;
            let x = self.leveller.process(x, sound, voice);
            meters.leveller_db = meters.leveller_db.max(self.leveller.applied_db());
            let x = self.gate.process_keyed(key, x);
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
            Some(denoiser) if self.denoiser_insert.active() || self.leveller.listens() => {
                denoiser.voice_probability()
            }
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
    use crate::settings::{Calibration, Macros, Stage};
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
        measured_delay_up_to(2_000, input, output, range)
    }

    /// The same for lags below `limit`.
    fn measured_delay_up_to(
        limit: usize,
        input: &[f32],
        output: &[f32],
        range: std::ops::Range<usize>,
    ) -> usize {
        let correlation = |lag: usize| -> f64 {
            range
                .clone()
                .map(|n| f64::from(output[n]) * f64::from(input[n - lag]))
                .sum()
        };
        (0..limit)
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

    /// A chain that has just heard something loud, which leaves its mark in
    /// every stage.
    fn ruffled(settings: &Settings, rate: f32) -> VoiceChain {
        let mut chain = VoiceChain::new(rate, settings);
        run(&mut chain, &noise(0.9, 20_011, 8), 256);
        chain
    }

    /// Without the network, which cannot be cleared, a chain that starts
    /// anew is a new chain, to the last bit and in its first sample.
    #[test]
    fn a_restart_leaves_nothing_of_the_past_in_any_stage() {
        let mut settings = Macros {
            density: 1.0,
            presence: 1.0,
            air: 1.0,
            warmth: 1.0,
            ..Macros::default()
        }
        .to_settings(&Calibration::default());
        settings.input_gain_db = 24.0;
        settings.denoise.enabled = false;
        for stage in Stage::ALL {
            assert_eq!(
                settings.stage_enabled(stage),
                !matches!(stage, Stage::Denoise | Stage::Leveller),
                "{stage:?}"
            );
        }
        let after = noise(0.05, 24_000, 9);
        let new = run(&mut VoiceChain::new(FS, &settings), &after, 256);

        let mut chain = ruffled(&settings, FS);
        chain.restart();
        assert_eq!(run(&mut chain, &after, 256), new);

        // The gate is what a loud end leaves open, so once more after a
        // quiet one.
        run(&mut chain, &noise(1e-5, 48_000, 4), 256);
        chain.restart();
        assert_eq!(run(&mut chain, &after, 256), new);

        // Also if everything was set just before: nothing glides there, and
        // no stage is on its way in or out.
        let before = Settings {
            input_gain_db: -20.0,
            output_gain_db: -20.0,
            denoise: DELAY_ONLY,
            ..transparent()
        };
        let mut chain = ruffled(&before, FS);
        chain.set_bypass(true);
        run(&mut chain, &after, 256);
        chain.set_bypass(false);
        chain.set_settings(&settings);
        chain.restart();
        assert_eq!(run(&mut chain, &after, 256), new);

        // And if the original is wanted, that is there from the first sample.
        chain.set_bypass(true);
        chain.restart();
        let original = run(&mut chain, &after, 256);
        assert!(
            original
                .iter()
                .zip(&after)
                .all(|(x, y)| (x - y).abs() < 1e-6)
        );
    }

    /// The same for the leveller, which only turns up where the network hears
    /// a voice: so it has to have turned up before.
    #[test]
    fn a_restart_forgets_where_the_speaker_was() {
        let mut settings = Macros::default().to_settings(&Calibration::default());
        settings.leveller.enabled = true;
        let mut chain = VoiceChain::new(FS, &settings);
        let far_away = crate::leveller::test_util::talk(FS, 12.0, 7).at(12.0);
        run(&mut chain, &far_away, 480);
        assert!(chain.leveller().gain_db() > 3.0);
        chain.restart();
        assert_eq!(chain.leveller().gain_db(), 0.0);
    }

    /// After the warm-up the noise suppression has forgotten as well, at
    /// every rate: also if it was off when the pause began.
    #[test]
    fn after_a_restart_and_its_warm_up_two_pasts_sound_the_same() {
        for rate in SAMPLE_RATES.map(|rate| rate as f32) {
            let mut settings = Settings::default();
            settings.denoise.reduction_db = 30.0;
            let len = rate as usize / 2;
            let after = voice_of(140.0, rate, 0.1, len, 3);
            let mut run_after = |before: &[f32], on: bool| {
                settings.denoise.enabled = true;
                let mut chain = VoiceChain::new(rate, &settings);
                run(&mut chain, before, 256);
                if !on {
                    settings.denoise.enabled = false;
                    chain.set_settings(&settings);
                    run(&mut chain, before, 256);
                    settings.denoise.enabled = true;
                    chain.set_settings(&settings);
                }
                chain.restart();
                let warmup = chain.warmup_samples();
                run(&mut chain, &after, 256).split_off(warmup)
            };
            let one = run_after(&voice_of(95.0, rate, 0.3, 2 * len, 1), true);
            let other = run_after(&voice_of(260.0, rate, 0.03, 2 * len, 2), false);
            assert!(rms(&one) > 0.005, "{rate} Hz: there is a voice");
            let difference: Vec<f32> = one.iter().zip(&other).map(|(x, y)| x - y).collect();
            let left = lin_to_db(rms(&difference) / rms(&one));
            assert!(left < -20.0, "{rate} Hz: {left} dB");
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
    fn the_chain_works_at_the_rates_microphones_commonly_have() {
        for rate in [
            8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 88_200, 96_000,
            176_400, 192_000,
        ] {
            assert!(supports(rate as f32), "{rate} Hz");
            assert!(SAMPLE_RATES.contains(&rate), "{rate} Hz");
        }
        assert_eq!(SAMPLE_RATES.len(), 13);
        assert_eq!(
            sample_rate_list(),
            "8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000, \
             176400 or 192000"
        );
        for rate in [
            0.0,
            4_000.0,
            44_099.0,
            44_100.5,
            50_000.0,
            384_000.0,
            f32::NAN,
        ] {
            assert!(!supports(rate), "{rate} Hz");
        }
    }

    /// Nobody builds a chain for a rate that is not supported without
    /// having asked; if it happens, everything works but the noise
    /// suppression, which is tied to its rates.
    #[test]
    fn a_rate_outside_the_list_runs_without_noise_suppression() {
        const RATE: f32 = 50_000.0;
        assert!(!supports(RATE));
        let settings = Macros::default().to_settings(&Calibration::default());
        let mut chain = VoiceChain::new(RATE, &settings);
        assert_eq!(
            chain.latency_samples(),
            crate::limiter::latency_samples(RATE)
        );
        let input = sine(300.0, 0.1, RATE, 50_000);
        let mut output = vec![0.0; input.len()];
        let meters = chain.process(&input, &mut output);
        assert!(rms(&output[25_000..]) > 0.01);
        assert_eq!(meters.voice, 0.0);
    }

    #[test]
    fn new_parameters_apply_at_a_rate_outside_the_list_too() {
        const RATE: f32 = 50_000.0;
        let mut settings = transparent();
        let mut chain = VoiceChain::new(RATE, &settings);
        let input = sine(300.0, 0.1, RATE, 50_000);
        let before = run(&mut chain, &input, 256);

        // Asking for the noise suppression, which this rate does not have,
        // costs nothing; everything else follows.
        settings.denoise.enabled = true;
        settings.output_gain_db = 6.0;
        chain.set_settings(&settings);
        assert_eq!(chain.latency_samples(), 0);
        let after = run(&mut chain, &input, 256);
        let gain = lin_to_db(rms(&after[25_000..]) / rms(&before[25_000..]));
        assert!((gain - 6.0).abs() < 0.05, "{gain} dB");
    }

    /// Every supported rate but 48 kHz, which the tests above are about.
    fn other_rates() -> impl Iterator<Item = f32> {
        SAMPLE_RATES
            .into_iter()
            .map(|rate| rate as f32)
            .filter(|&rate| rate != FS)
    }

    #[test]
    fn the_delay_reported_is_the_delay_measured_at_every_rate() {
        for rate in other_rates() {
            let denoise = Stage::Denoise.latency_samples(rate);
            let limiter = Stage::Limiter.latency_samples(rate);
            // About 20 ms and 2.5 ms, as at 48 kHz.
            assert!(
                (0.020..0.026).contains(&(denoise as f32 / rate)),
                "{rate} Hz"
            );
            assert!(
                (0.002..0.0026).contains(&(limiter as f32 / rate)),
                "{rate} Hz"
            );

            let window = 3 * denoise..3 * denoise + 10_000;
            let input = noise(0.2, window.end, 5);
            let delay = |settings: &Settings| {
                let mut chain = VoiceChain::new(rate, settings);
                let output = run(&mut chain, &input, 256);
                (
                    chain.latency_samples(),
                    measured_delay_up_to(2 * denoise, &input, &output, window.clone()),
                )
            };
            // With everything off what remains is the phase shift of the
            // de-esser's band split, at most three samples.
            let (reported, base) = delay(&transparent());
            assert_eq!(reported, 0, "{rate} Hz");
            assert!(base <= 3, "{rate} Hz: {base}");

            let mut settings = transparent();
            settings.denoise = DELAY_ONLY;
            assert_eq!(delay(&settings), (denoise, base + denoise), "{rate} Hz");
            settings.limiter.enabled = true;
            assert_eq!(
                delay(&settings),
                (denoise + limiter, base + denoise + limiter),
                "{rate} Hz"
            );
            settings.denoise.enabled = false;
            assert_eq!(delay(&settings), (limiter, base + limiter), "{rate} Hz");
        }
    }

    #[test]
    fn switching_at_run_time_changes_the_delay_at_every_rate() {
        for rate in other_rates() {
            let delay = Stage::Denoise.latency_samples(rate);
            // On for the first third, then off, then on again.
            let third = 6 * delay + 10_000;
            let input = noise(0.2, 3 * third, 5);
            let mut settings = transparent();
            settings.denoise = DELAY_ONLY;
            let mut chain = VoiceChain::new(rate, &settings);
            let mut output = vec![0.0; input.len()];
            for (part, (i, o)) in input
                .chunks(third)
                .zip(output.chunks_mut(third))
                .enumerate()
            {
                settings.denoise.enabled = part != 1;
                chain.set_settings(&settings);
                for (i, o) in i.chunks(441).zip(o.chunks_mut(441)) {
                    chain.process(i, o);
                }
            }
            // The last 10 000 samples of each third: long after the warm-up
            // and the fade.
            let measured = |part: usize| {
                let end = (part + 1) * third;
                measured_delay_up_to(2 * delay, &input, &output, end - 10_000..end)
            };
            let base = measured(1);
            assert!(base <= 3, "{rate} Hz: {base}");
            assert_eq!(measured(0), base + delay, "{rate} Hz");
            assert_eq!(measured(2), base + delay, "{rate} Hz");
        }
    }

    /// The warm-up is counted in samples of the stream: long enough at
    /// every rate for nothing old to be left when the stage is heard again.
    ///
    /// (Nothing is less than 10^-20 here and not zero: a filter that rings
    /// out can keep circling where its memory is cut off, at 10^-30, and
    /// the de-esser's band split does at 44.1 kHz.)
    #[test]
    fn nothing_old_is_heard_when_the_noise_suppression_comes_back_at_another_rate() {
        for rate in other_rates() {
            let half_second = rate as usize / 2;
            let mut settings = transparent();
            settings.denoise = DELAY_ONLY;
            let mut chain = VoiceChain::new(rate, &settings);
            run(&mut chain, &sine(300.0, 0.4, rate, half_second), 256);

            settings.denoise.enabled = false;
            chain.set_settings(&settings);
            let silence = vec![0.0; half_second];
            let fading = run(&mut chain, &silence, 256);
            assert!(peak(&fading[..rate as usize / 240]) > 0.1, "{rate} Hz");
            assert!(peak(&fading[half_second / 2..]) < 1e-20, "{rate} Hz");

            settings.denoise.enabled = true;
            chain.set_settings(&settings);
            let back = run(&mut chain, &silence, 256);
            assert!(peak(&back) < 1e-20, "{rate} Hz: {}", peak(&back));
        }
    }

    /// The same fade as at 48 kHz, with the delay and the warm-up of
    /// another rate: no click at whatever moment the switch is thrown.
    #[test]
    fn switching_the_noise_suppression_is_smooth_at_another_rate() {
        const HZ: f32 = 310.0;
        const BLOCK: usize = 64;
        for rate in [16_000.0, 44_100.0, 96_000.0] {
            let mut settings = transparent();
            settings.denoise = DELAY_ONLY;
            let mut chain = VoiceChain::new(rate, &settings);
            // Blocks to a tenth of a second.
            let tenth = rate as usize / 10 / BLOCK;
            let input = sine(HZ, 0.4, rate, 40 * tenth * BLOCK);
            let mut output = vec![0.0; input.len()];
            for (index, (i, o)) in input
                .chunks(BLOCK)
                .zip(output.chunks_mut(BLOCK))
                .enumerate()
            {
                // Off and on with time to settle, back on in the middle of
                // the fade out (10 ms), off again during the warm-up
                // (about 60 ms) and in the middle of the fade in.
                let (tenths, blocks) = (index / tenth, index % tenth);
                match (tenths, blocks) {
                    (5, 0) => settings.denoise.enabled = false,
                    (5, 1) => settings.denoise.enabled = true,
                    (10, 0) => settings.denoise.enabled = false,
                    (15, 0) => settings.denoise.enabled = true,
                    (15, 2) => settings.denoise.enabled = false,
                    (20, 0) => settings.denoise.enabled = true,
                    (20, b) if b == 7 * tenth / 10 => settings.denoise.enabled = false,
                    (25, 0) => settings.denoise.enabled = true,
                    _ => {}
                }
                chain.set_settings(&settings);
                chain.process(i, o);
            }
            let start = 2 * Stage::Denoise.latency_samples(rate);
            let natural = 0.4 * std::f32::consts::TAU * HZ / rate;
            let steepest = output[start..]
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .fold(0.0, f32::max);
            assert!(
                steepest < 1.3 * natural,
                "{rate} Hz: {} times the tone's own",
                steepest / natural
            );
            let end = output.len() - rate as usize / 10;
            assert!((peak(&output[end..]) - 0.4).abs() < 1e-3, "{rate} Hz");
        }
    }

    /// Something like a voice at any rate: a fundamental of 140 Hz with
    /// harmonics that fall off, up to 3.4 kHz, over a little noise.
    fn voice_at(rate: f32, amplitude: f32, len: usize) -> Vec<f32> {
        voice_of(140.0, rate, amplitude, len, 3)
    }

    /// The same with a fundamental and a noise of one's choice. Harmonics
    /// stay below 3.9 kHz, which every rate holds.
    fn voice_of(fundamental: f32, rate: f32, amplitude: f32, len: usize, seed: u32) -> Vec<f32> {
        let mut signal = noise(amplitude * 0.02, len, seed);
        for harmonic in (1..=24).take_while(|&h| fundamental * h as f32 <= 3_900.0) {
            let level = amplitude / harmonic as f32;
            let tone = sine(fundamental * harmonic as f32, level, rate, len);
            for (x, t) in signal.iter_mut().zip(tone) {
                *x += t;
            }
        }
        signal
    }

    /// As at 48 kHz: what the network heard before a pause must not colour
    /// what it does after it. The warm-up that sees to that is as long in
    /// time at every rate, and longer by what the conversion holds.
    #[test]
    fn the_noise_suppression_comes_back_without_its_past_at_every_rate() {
        for rate in SAMPLE_RATES.map(|rate| rate as f32) {
            let half_second = rate as usize / 2;
            let after = voice_of(140.0, rate, 0.1, half_second, 3);
            let pause = voice_of(140.0, rate, 0.1, half_second, 4);
            let run_after = |before: &[f32]| {
                let mut settings = transparent();
                settings.denoise = DenoiseSettings {
                    enabled: true,
                    reduction_db: 30.0,
                };
                let mut chain = VoiceChain::new(rate, &settings);
                run(&mut chain, before, 256);
                settings.denoise.enabled = false;
                chain.set_settings(&settings);
                run(&mut chain, &pause, 256);
                settings.denoise.enabled = true;
                chain.set_settings(&settings);
                run(&mut chain, &after, 256)
            };
            let one = run_after(&voice_of(95.0, rate, 0.3, 2 * half_second, 1));
            let other = run_after(&voice_of(260.0, rate, 0.03, 2 * half_second, 2));
            // In pieces of ten milliseconds from the moment of switching
            // on, as there.
            let piece = rate as usize / 100;
            let worst = one
                .chunks(piece)
                .zip(other.chunks(piece))
                .take(20)
                .map(|(a, b)| {
                    let difference: Vec<f32> = a.iter().zip(b).map(|(x, y)| x - y).collect();
                    lin_to_db(rms(&difference) / rms(a))
                })
                .fold(f32::NEG_INFINITY, f32::max);
            // With these voices, which end at 3.9 kHz for the sake of the
            // lowest rate, -24 dB remain at 48 kHz and no more at any
            // other rate. A warm-up that only covered the delay of the
            // stage, and not the network's memory, leaves -13 dB.
            assert!(worst < -22.0, "{rate} Hz: {worst} dB");
        }
    }

    #[test]
    fn the_defaults_work_at_every_rate() {
        let settings = Macros::default().to_settings(&Calibration::default());
        let ceiling = db_to_lin(settings.limiter.ceiling_db);
        for rate in other_rates() {
            let second = rate as usize;
            let input = voice_at(rate, 0.1, 2 * second);
            let mut chain = VoiceChain::new(rate, &settings);
            let mut output = vec![0.0; input.len()];
            let mut voice = 0.0_f32;
            for (i, o) in input.chunks(480).zip(output.chunks_mut(480)) {
                let meters = chain.process(i, o);
                assert!((0.0..=1.0).contains(&meters.voice), "{rate} Hz");
                voice = voice.max(meters.voice);
            }
            assert!(output.iter().all(|y| y.is_finite()), "{rate} Hz");
            assert!(peak(&output) <= ceiling, "{rate} Hz: {}", peak(&output));
            // The voice comes through at a level of its own kind, and the
            // network heard one.
            let level = lin_to_db(rms(&output[second..]) / rms(&input[second..]));
            assert!((-6.0..12.0).contains(&level), "{rate} Hz: {level} dB");
            assert!(voice > 0.5, "{rate} Hz: {voice}");
        }
    }

    #[test]
    fn the_result_does_not_depend_on_block_size_at_another_rate() {
        let settings = Macros::default().to_settings(&Calibration::default());
        for rate in [11_025.0, 44_100.0, 96_000.0] {
            let input = voice_at(rate, 0.2, rate as usize / 2);
            let reference = run(&mut VoiceChain::new(rate, &settings), &input, input.len());
            for block in [1, 64, 441, 480, 1_024] {
                let output = run(&mut VoiceChain::new(rate, &settings), &input, block);
                assert_eq!(output, reference, "{rate} Hz, block size {block}");
            }
        }
    }

    #[test]
    fn broken_input_does_not_stick_at_another_rate() {
        let settings = Macros::default().to_settings(&Calibration::default());
        let ceiling = db_to_lin(settings.limiter.ceiling_db);
        for rate in [8_000.0, 44_100.0, 192_000.0] {
            let second = rate as usize;
            for burst in [1.0e20, f32::MAX, f32::NAN, f32::NEG_INFINITY] {
                let mut chain = VoiceChain::new(rate, &settings);
                let mut input = noise(0.1, 2 * second, 9);
                input[second / 10..second / 10 + second / 100].fill(burst);
                let output = run(&mut chain, &input, 480);
                assert!(output.iter().all(|y| y.is_finite()), "{rate} Hz, {burst}");
                assert!(peak(&output) <= ceiling, "{rate} Hz, {burst}");
                assert!(rms(&output[second..]) > 0.001, "{rate} Hz, {burst}");
            }
        }
    }

    /// Settings as far out as the Windows effect lets them get, with every
    /// filter at `freq_hz`.
    fn extreme(freq_hz: f32, gain_db: f32, q: f32) -> Settings {
        let band = crate::eq::BandSettings {
            freq_hz,
            gain_db,
            q,
        };
        let defaults = Settings::default();
        Settings {
            input_gain_db: 40.0,
            highpass: crate::eq::HighpassSettings {
                freq_hz,
                ..defaults.highpass
            },
            eq: crate::eq::EqSettings {
                enabled: true,
                mud: band,
                warmth: band,
                presence: band,
                air: band,
            },
            compressor: crate::compressor::CompressorSettings {
                makeup_db: 40.0,
                ..defaults.compressor
            },
            deesser: crate::deesser::DeEsserSettings {
                enabled: true,
                split_hz: freq_hz,
                threshold_db: -120.0,
                level_db: -120.0,
                range_db: 120.0,
            },
            output_gain_db: 40.0,
            ..defaults
        }
    }

    /// At 8 and 16 kHz half the frequencies a control can be set to are
    /// more than the signal holds. Whatever is set, what comes out is a
    /// number under the limiter's ceiling, and the chain is itself again
    /// when the settings are.
    #[test]
    fn extreme_settings_at_low_rates_leave_the_chain_working() {
        // What the chain goes back to: the defaults without the noise
        // suppression, whose network never quite forgets what it heard.
        let defaults = tone_friendly();
        for rate in [8_000.0, 16_000.0] {
            let second = rate as usize;
            let input = voice_at(rate, 0.5, second);
            let expected = run(&mut VoiceChain::new(rate, &defaults), &input, 480);
            let half = rate / 2.0;
            for freq_hz in [20.0, half * 0.98, half.next_down(), half, 9_500.0, 20_000.0] {
                for (gain_db, q) in [(24.0, 10.0), (-24.0, 0.1), (24.0, 0.1), (-24.0, 10.0)] {
                    let settings = extreme(freq_hz, gain_db, q);
                    let ceiling = db_to_lin(settings.limiter.ceiling_db);
                    let mut chain = VoiceChain::new(rate, &settings);
                    let output = run(&mut chain, &input, 480);
                    let what = format!("{rate} Hz with {freq_hz} Hz, {gain_db} dB, Q {q}");
                    assert!(output.iter().all(|y| y.is_finite()), "{what}");
                    assert!(peak(&output) <= ceiling, "{what}");

                    // Back to the defaults, and after what the narrowest
                    // bands take to ring out the result is the one of a
                    // chain that never had other settings.
                    chain.set_settings(&defaults);
                    let mut fresh = VoiceChain::new(rate, &defaults);
                    for _ in 0..12 {
                        run(&mut chain, &input, 480);
                        run(&mut fresh, &input, 480);
                    }
                    let after = run(&mut chain, &input, 480);
                    let reference = run(&mut fresh, &input, 480);
                    let difference: Vec<f32> =
                        after.iter().zip(&reference).map(|(a, r)| a - r).collect();
                    let level = lin_to_db(rms(&difference) / rms(&reference));
                    assert!(level < -80.0, "{what}: {level} dB apart");
                }
            }
            // The defaults themselves did something to the voice.
            assert!(rms(&expected[second / 2..]) > 0.01, "{rate} Hz");
        }
    }

    /// A number that is finite and absurd is as bad for the chain as one
    /// that is not a number: a gain of 10 000 dB leaves results behind
    /// that are not numbers, and the stages remember them. Within the
    /// limits, whatever is set, numbers come out, and the chain is
    /// audible again when the settings are sensible again.
    #[test]
    fn settings_brought_within_their_limits_do_not_poison_the_chain() {
        let input = voice_at(FS, 0.3, 48_000);
        let defaults = Settings::default();
        for absurd in [1e4, -1e4, f32::MAX, f32::MIN, f32::NAN, f32::INFINITY] {
            let band = crate::eq::BandSettings {
                freq_hz: absurd,
                gain_db: absurd,
                q: absurd,
            };
            let mut settings = Settings {
                input_gain_db: absurd,
                output_gain_db: absurd,
                ..defaults
            };
            settings.highpass.freq_hz = absurd;
            settings.denoise.reduction_db = absurd;
            settings.gate.threshold_db = absurd;
            settings.gate.ratio = absurd;
            settings.gate.range_db = absurd;
            settings.gate.attack_ms = absurd;
            settings.gate.hold_ms = absurd;
            settings.gate.release_ms = absurd;
            settings.eq.mud = band;
            settings.eq.warmth = band;
            settings.eq.presence = band;
            settings.eq.air = band;
            settings.compressor.threshold_db = absurd;
            settings.compressor.ratio = absurd;
            settings.compressor.knee_db = absurd;
            settings.compressor.attack_ms = absurd;
            settings.compressor.release_ms = absurd;
            settings.compressor.makeup_db = absurd;
            settings.deesser.split_hz = absurd;
            settings.deesser.threshold_db = absurd;
            settings.deesser.level_db = absurd;
            settings.deesser.range_db = absurd;
            settings.limiter.ceiling_db = absurd;
            settings.limiter.release_ms = absurd;
            settings.leveller.enabled = true;
            settings.leveller.max_gain_db = absurd;
            settings.leveller.bass_db = absurd;

            let mut chain = VoiceChain::new(FS, &defaults);
            run(&mut chain, &input, 480);
            chain.set_settings(&settings.within_limits());
            let output = run(&mut chain, &input, 480);
            assert!(output.iter().all(|y| y.is_finite()), "{absurd}");

            chain.set_settings(&defaults);
            run(&mut chain, &input, 480);
            let output = run(&mut chain, &input, 480);
            assert!(output.iter().all(|y| y.is_finite()), "{absurd}");
            assert!(rms(&output[24_000..]) > 0.01, "{absurd}");
        }
    }

    /// At 8 kHz neither the "air" band (9.5 kHz) nor the de-esser's band
    /// (from 4.8 kHz) exists. Switching them off changes nothing, because
    /// they did nothing.
    #[test]
    fn stages_without_room_at_8_khz_do_nothing() {
        const TELEPHONE: f32 = 8_000.0;
        let mut with = Macros {
            air: 1.0,
            deess: 1.0,
            ..Macros::default()
        }
        .to_settings(&Calibration::default());
        with.denoise.enabled = false;
        let mut without = with;
        without.eq.air.gain_db = 0.0;
        without.deesser.enabled = false;

        let input = voice_at(TELEPHONE, 0.3, 16_000);
        let mut chain = VoiceChain::new(TELEPHONE, &with);
        let mut output = vec![0.0; input.len()];
        let meters = chain.process(&input, &mut output);
        assert_eq!(meters.deesser_db, 0.0);
        assert_eq!(
            output,
            run(&mut VoiceChain::new(TELEPHONE, &without), &input, 16_000)
        );

        // At 16 kHz the de-esser has its band, and "air" still has not.
        const WIDEBAND: f32 = 16_000.0;
        let input = voice_at(WIDEBAND, 0.3, 32_000);
        let both = run(&mut VoiceChain::new(WIDEBAND, &with), &input, 32_000);
        let mut no_air = with;
        no_air.eq.air.gain_db = 0.0;
        assert_eq!(
            both,
            run(&mut VoiceChain::new(WIDEBAND, &no_air), &input, 32_000)
        );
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
