//! The spectrum shown behind the tone curve: how the display follows what
//! the service measures.

pub use deinklang_service::analysis::{FLOOR_DB, MAX_HZ, MIN_HZ, POINTS, frequency};

/// How fast the display falls after the signal is gone.
const FALL_DB_PER_S: f32 = 36.0;
/// How quickly the display follows a rising signal (per second).
const RISE_RATE: f32 = 28.0;

pub struct Spectrum {
    /// A measurement that is not on display yet.
    measured: Option<[f32; POINTS]>,
    levels: [f32; POINTS],
}

impl Spectrum {
    pub fn new() -> Self {
        Self {
            measured: None,
            levels: [FLOOR_DB; POINTS],
        }
    }

    /// Takes a new measurement: the level in dB at each point of the curve.
    pub fn set_bands(&mut self, bands: [f32; POINTS]) {
        self.measured = Some(bands);
    }

    /// Level in dB of each point of the curve; see [`frequency`].
    pub fn levels(&self) -> &[f32; POINTS] {
        &self.levels
    }

    /// Whether nothing is on display, and nothing on its way there: then
    /// one moment looks like the next.
    pub fn at_rest(&self) -> bool {
        self.measured.is_none() && self.levels.iter().all(|level| *level <= FLOOR_DB)
    }

    /// Advances the display by `dt` seconds; call once per frame.
    pub fn update(&mut self, dt: f32) {
        let fall = FALL_DB_PER_S * dt;
        let Some(measured) = self.measured.take() else {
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

    /// A spectrum with one point standing out.
    fn peak_at(index: usize, level: f32) -> [f32; POINTS] {
        let mut bands = [FLOOR_DB; POINTS];
        bands[index] = level;
        bands
    }

    #[test]
    fn rises_quickly_but_not_at_once() {
        let mut spectrum = Spectrum::new();
        spectrum.set_bands(peak_at(40, -10.0));
        spectrum.update(0.01);
        let first = spectrum.levels()[40];
        assert!((first - (FLOOR_DB + 100.0 * RISE_RATE * 0.01)).abs() < 1e-3);
        for _ in 0..100 {
            spectrum.set_bands(peak_at(40, -10.0));
            spectrum.update(0.01);
        }
        assert!((spectrum.levels()[40] - (-10.0)).abs() < 0.01);
        assert_eq!(spectrum.levels()[41], FLOOR_DB);
    }

    #[test]
    fn falls_at_a_steady_pace() {
        let mut spectrum = Spectrum::new();
        for _ in 0..100 {
            spectrum.set_bands(peak_at(40, -10.0));
            spectrum.update(0.1);
        }
        // Without a new measurement ...
        let before = spectrum.levels()[40];
        spectrum.update(0.5);
        assert!((before - spectrum.levels()[40] - FALL_DB_PER_S * 0.5).abs() < 0.01);
        // ... and towards one that is lower, but no further than that.
        spectrum.set_bands(peak_at(40, -60.0));
        spectrum.update(0.5);
        assert!((before - spectrum.levels()[40] - FALL_DB_PER_S).abs() < 0.01);
        spectrum.set_bands(peak_at(40, -60.0));
        spectrum.update(0.5);
        assert_eq!(spectrum.levels()[40], -60.0);

        assert!(!spectrum.at_rest());
        for _ in 0..100 {
            spectrum.update(0.5);
        }
        assert!(spectrum.levels().iter().all(|&l| l == FLOOR_DB));
        assert!(spectrum.at_rest());
        spectrum.set_bands(peak_at(40, -60.0));
        assert!(!spectrum.at_rest(), "it is not on display yet");
    }
}
