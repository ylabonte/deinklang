//! The spectrum shown behind the tone curve: how the display follows what
//! the analysis measures.

use stimmwerk_service::analysis::Analyzer;
pub use stimmwerk_service::analysis::{FLOOR_DB, MAX_HZ, MIN_HZ, POINTS, frequency};

/// How fast the display falls after the signal is gone.
const FALL_DB_PER_S: f32 = 36.0;
/// How quickly the display follows a rising signal (per second).
const RISE_RATE: f32 = 28.0;

pub struct Spectrum {
    analyzer: Analyzer,
    levels: [f32; POINTS],
}

impl Spectrum {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            analyzer: Analyzer::new(sample_rate),
            levels: [FLOOR_DB; POINTS],
        }
    }

    /// Adds newly arrived samples.
    pub fn push(&mut self, samples: &[f32]) {
        self.analyzer.push(samples);
    }

    /// Level in dB of each point of the curve; see [`frequency`].
    pub fn levels(&self) -> &[f32; POINTS] {
        &self.levels
    }

    /// Advances the display by `dt` seconds; call once per frame.
    pub fn update(&mut self, dt: f32) {
        let fall = FALL_DB_PER_S * dt;
        let Some(measured) = self.analyzer.bands() else {
            for level in &mut self.levels {
                *level = (*level - fall).max(FLOOR_DB);
            }
            return;
        };
        let rise = (RISE_RATE * dt).min(1.0);
        for (level, target) in self.levels.iter_mut().zip(measured) {
            *level = if target > *level {
                *level + (target - *level) * rise
            } else {
                target.max(*level - fall)
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amplitude: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| amplitude * (std::f32::consts::TAU * freq * n as f32 / 48_000.0).sin())
            .collect()
    }

    fn settled(samples: &[f32]) -> Spectrum {
        let mut spectrum = Spectrum::new(48_000.0);
        for _ in 0..20 {
            spectrum.push(samples);
            spectrum.update(0.1);
        }
        spectrum
    }

    fn loudest_point(spectrum: &Spectrum) -> usize {
        (0..POINTS)
            .max_by(|&a, &b| spectrum.levels()[a].total_cmp(&spectrum.levels()[b]))
            .unwrap()
    }

    #[test]
    fn settles_on_what_was_measured() {
        let spectrum = settled(&sine(1_000.0, 0.5, 8_192));
        let peak = loudest_point(&spectrum);
        assert!((frequency(peak) / 1_000.0).log2().abs() < 0.08);
        assert!((spectrum.levels()[peak] - (-6.0)).abs() < 1.0);
    }

    #[test]
    fn falls_when_the_signal_stops() {
        let mut spectrum = settled(&sine(1_000.0, 0.5, 8_192));
        let peak = loudest_point(&spectrum);
        let before = spectrum.levels()[peak];
        spectrum.update(0.5);
        assert!((before - spectrum.levels()[peak] - FALL_DB_PER_S * 0.5).abs() < 0.01);
        for _ in 0..100 {
            spectrum.update(0.5);
        }
        assert!(spectrum.levels().iter().all(|&l| l == FLOOR_DB));
    }
}
