//! Look-ahead limiter: the last stage, guarantees that no sample exceeds the
//! ceiling (a laugh or a cough must not clip in the voice chat).

use serde::{Deserialize, Serialize};

use crate::util::{db_to_lin, lin_to_db, smoothing_coeff};

/// How far the limiter looks ahead; also the length of its gain ramp.
const LOOKAHEAD_S: f32 = 0.0025;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimiterSettings {
    pub enabled: bool,
    /// Highest output level in dBFS.
    pub ceiling_db: f32,
    pub release_ms: f32,
}

/// Length of the look-ahead window in samples.
fn window(sample_rate: f32) -> usize {
    ((LOOKAHEAD_S * sample_rate) as usize).max(2)
}

/// Delay of the stage in samples at the given sample rate.
pub fn latency_samples(sample_rate: f32) -> usize {
    window(sample_rate) - 1
}

impl Default for LimiterSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            ceiling_db: -1.0,
            release_ms: 80.0,
        }
    }
}

/// The gain needed for each sample is spread over the look-ahead window in
/// three steps: a sliding minimum holds it for one window, a one-pole release
/// lets it recover, and a moving average turns the steps into ramps. The
/// average of values that are all at most the needed gain is itself at most
/// the needed gain, so the delayed sample can never exceed the ceiling.
pub struct Limiter {
    sample_rate: f32,
    settings: LimiterSettings,
    ceiling: f32,
    release: f32,
    window: usize,
    counter: u64,
    // Monotonic queue for the sliding minimum (ring buffer of value + index).
    queue_values: Box<[f32]>,
    queue_indices: Box<[u64]>,
    queue_head: usize,
    queue_len: usize,
    released: f32,
    average: Box<[f32]>,
    average_pos: usize,
    average_sum: f64,
    delay: Box<[f32]>,
    delay_pos: usize,
    gain: f32,
}

impl Limiter {
    pub fn new(sample_rate: f32, settings: &LimiterSettings) -> Self {
        let window = window(sample_rate);
        let mut limiter = Self {
            sample_rate,
            settings: *settings,
            ceiling: 1.0,
            release: 0.0,
            window,
            counter: 0,
            queue_values: vec![1.0; window].into_boxed_slice(),
            queue_indices: vec![0; window].into_boxed_slice(),
            queue_head: 0,
            queue_len: 0,
            released: 1.0,
            average: vec![1.0; window].into_boxed_slice(),
            average_pos: 0,
            average_sum: window as f64,
            delay: vec![0.0; window - 1].into_boxed_slice(),
            delay_pos: 0,
            gain: 1.0,
        };
        limiter.set(settings);
        limiter
    }

    pub fn set(&mut self, settings: &LimiterSettings) {
        self.settings = *settings;
        self.ceiling = db_to_lin(settings.ceiling_db.min(0.0));
        self.release = smoothing_coeff(settings.release_ms / 1000.0, self.sample_rate);
    }

    /// Delay of the stage in samples. While disabled it is a plain delay of
    /// the same length; the chain takes it out of the path altogether.
    pub fn latency_samples(&self) -> usize {
        self.window - 1
    }

    /// Forgets the delayed signal and the gain reduction. For coming back
    /// after a pause: the release in particular would otherwise carry on
    /// from where it stood, and turn the signal down for no reason.
    pub fn reset(&mut self) {
        self.queue_head = 0;
        self.queue_len = 0;
        self.released = 1.0;
        self.average.fill(1.0);
        self.average_pos = 0;
        self.average_sum = self.window as f64;
        self.delay.fill(0.0);
        self.delay_pos = 0;
        self.gain = 1.0;
    }

    /// After a [`Self::reset`], how many samples have to pass through
    /// before the delay line and the gain windows hold the current signal.
    pub fn warmup_samples(&self) -> usize {
        2 * self.window
    }

    /// Current gain reduction in dB (0 = none).
    pub fn reduction_db(&self) -> f32 {
        -lin_to_db(self.gain)
    }

    fn sliding_minimum(&mut self, value: f32) -> f32 {
        let window = self.window;
        while self.queue_len > 0 {
            let back = (self.queue_head + self.queue_len - 1) % window;
            if self.queue_values[back] >= value {
                self.queue_len -= 1;
            } else {
                break;
            }
        }
        let slot = (self.queue_head + self.queue_len) % window;
        self.queue_values[slot] = value;
        self.queue_indices[slot] = self.counter;
        self.queue_len += 1;
        if self.queue_indices[self.queue_head] + window as u64 <= self.counter {
            self.queue_head = (self.queue_head + 1) % window;
            self.queue_len -= 1;
        }
        self.counter += 1;
        self.queue_values[self.queue_head]
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let level = x.abs();
        let needed = if self.settings.enabled && level > self.ceiling {
            self.ceiling / level
        } else {
            1.0
        };
        let held = self.sliding_minimum(needed);
        self.released = if held < self.released {
            held
        } else {
            held + (self.released - held) * self.release
        };

        self.average_sum += f64::from(self.released) - f64::from(self.average[self.average_pos]);
        self.average[self.average_pos] = self.released;
        self.average_pos = (self.average_pos + 1) % self.window;
        self.gain = ((self.average_sum / self.window as f64) as f32).min(1.0);

        let delayed = self.delay[self.delay_pos];
        self.delay[self.delay_pos] = x;
        self.delay_pos = (self.delay_pos + 1) % self.delay.len();

        let y = delayed * self.gain;
        if self.settings.enabled {
            // Only rounding can get here; the gain above already limits.
            y.clamp(-self.ceiling, self.ceiling)
        } else {
            y
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biquad::test_util::{noise, peak, sine};

    const FS: f32 = 48_000.0;

    fn run(limiter: &mut Limiter, input: &[f32]) -> Vec<f32> {
        input.iter().map(|&x| limiter.process(x)).collect()
    }

    #[test]
    fn quiet_signal_is_only_delayed() {
        let mut limiter = Limiter::new(FS, &LimiterSettings::default());
        let input = sine(440.0, 0.5, FS, 9_600);
        let output = run(&mut limiter, &input);
        let latency = limiter.latency_samples();
        for n in latency..input.len() {
            assert!((output[n] - input[n - latency]).abs() < 1e-6);
        }
    }

    #[test]
    fn never_exceeds_the_ceiling() {
        let settings = LimiterSettings::default();
        let ceiling = db_to_lin(settings.ceiling_db);
        let mut limiter = Limiter::new(FS, &settings);
        // Loud noise bursts with sudden onsets, the worst case for a limiter.
        let mut input = noise(4.0, 48_000, 5);
        for (n, x) in input.iter_mut().enumerate() {
            if (n / 4_000) % 2 == 0 {
                *x *= 0.01;
            }
        }
        let output = run(&mut limiter, &input);
        assert!(peak(&output) <= ceiling, "{} > {ceiling}", peak(&output));
        // It limits rather than turning everything down: the loud parts end
        // up close to the ceiling.
        assert!(peak(&output[40_000..]) > ceiling * 0.9);
    }

    /// The gain is in place before the peak arrives and moves in a ramp, so
    /// the output has no step where the limiter starts to work.
    #[test]
    fn gain_ramps_in_ahead_of_a_peak() {
        let settings = LimiterSettings::default();
        let ceiling = db_to_lin(settings.ceiling_db);
        let mut limiter = Limiter::new(FS, &settings);
        let mut input = vec![0.5_f32; 4_800];
        for x in &mut input[2_400..] {
            *x = 2.0;
        }
        let output = run(&mut limiter, &input);
        let latency = limiter.latency_samples();
        let onset = 2_400 + latency;
        // Just before the loud part comes out, the quiet part is already
        // turned down ...
        assert!(output[onset - 1] < 0.5 * 0.46);
        // ... in small steps ...
        for n in 2_400..onset {
            assert!(output[n - 1] - output[n] < 0.5 / latency as f32 * 1.5);
        }
        // ... and the loud part sits exactly at the ceiling.
        assert!((output[onset] - ceiling).abs() < 1e-3);
        assert!((output[4_799] - ceiling).abs() < 1e-3);
    }

    #[test]
    fn gain_recovers_after_a_peak() {
        let mut limiter = Limiter::new(FS, &LimiterSettings::default());
        let mut input = vec![0.1_f32; 48_000];
        input[1_000] = 4.0;
        run(&mut limiter, &input);
        assert!(limiter.reduction_db() < 0.01);
    }

    #[test]
    fn reset_forgets_signal_and_gain() {
        let mut limiter = Limiter::new(FS, &LimiterSettings::default());
        run(&mut limiter, &vec![4.0_f32; 4_800]);
        assert!(limiter.reduction_db() > 10.0);
        limiter.reset();
        assert_eq!(limiter.reduction_db(), 0.0);
        // Nothing of the loud signal comes out any more, and a quiet one
        // passes at full level from the first sample on.
        let output = run(&mut limiter, &vec![0.25_f32; 1_000]);
        let latency = limiter.latency_samples();
        assert!(output[..latency].iter().all(|&y| y == 0.0));
        assert!(output[latency..].iter().all(|&y| y == 0.25));
        // It still limits afterwards.
        let ceiling = db_to_lin(LimiterSettings::default().ceiling_db);
        let output = run(&mut limiter, &vec![4.0_f32; 4_800]);
        assert!(peak(&output) <= ceiling);
        assert!((output[4_799] - ceiling).abs() < 1e-3);
    }

    #[test]
    fn disabled_lets_peaks_through() {
        let mut limiter = Limiter::new(
            FS,
            &LimiterSettings {
                enabled: false,
                ..LimiterSettings::default()
            },
        );
        let output = run(&mut limiter, &vec![2.0_f32; 1_000]);
        assert_eq!(output[999], 2.0);
    }
}
