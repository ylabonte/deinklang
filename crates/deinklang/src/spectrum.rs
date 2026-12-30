//! The spectrum shown behind the tone curve: how the display follows what
//! the service measures.

pub use deinklang_service::analysis::{FLOOR_DB, MAX_HZ, MIN_HZ, POINTS, frequency};
pub use deinklang_service::still::SPECTRUM_FLOOR_DB;

/// How fast the display falls after the signal is gone.
const FALL_DB_PER_S: f32 = 36.0;
/// How quickly the display follows a rising signal (per second).
const RISE_RATE: f32 = 28.0;

/// How close to the measurement the display has to be to have arrived there.
const ARRIVED_DB: f32 = 0.1;

pub struct Spectrum {
    /// What the display is on its way to: the last measurement, which stands
    /// until there is another, or an empty spectrum.
    measured: [f32; POINTS],
    levels: [f32; POINTS],
}

impl Spectrum {
    pub fn new() -> Self {
        Self {
            measured: [FLOOR_DB; POINTS],
            levels: [FLOOR_DB; POINTS],
        }
    }

    /// Takes a new measurement: the level in dB at each point of the curve, or
    /// nothing if there is none any more.
    pub fn set_bands(&mut self, bands: Option<&[f32; POINTS]>) {
        self.measured = bands.copied().unwrap_or([FLOOR_DB; POINTS]);
    }

    /// Level in dB of each point of the curve; see [`frequency`].
    pub fn levels(&self) -> &[f32; POINTS] {
        &self.levels
    }

    /// Whether what is seen of it is still on its way to the measurement.
    pub fn moves(&self) -> bool {
        let seen = |level: f32| level.max(SPECTRUM_FLOOR_DB);
        let mut pairs = self.levels.iter().zip(&self.measured);
        pairs.any(|(level, target)| (seen(*level) - seen(*target)).abs() > ARRIVED_DB)
    }

    /// Advances the display by `dt` seconds; call once per frame.
    pub fn update(&mut self, dt: f32) {
        let fall = FALL_DB_PER_S * dt;
        let rise = (RISE_RATE * dt).min(1.0);
        for (level, target) in self.levels.iter_mut().zip(self.measured) {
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
        spectrum.set_bands(Some(&peak_at(40, -10.0)));
        spectrum.update(0.01);
        let first = spectrum.levels()[40];
        assert!((first - (FLOOR_DB + 100.0 * RISE_RATE * 0.01)).abs() < 1e-3);
        assert!(spectrum.moves());
        // The measurement stands until there is another.
        for _ in 0..100 {
            spectrum.update(0.01);
        }
        assert!((spectrum.levels()[40] - (-10.0)).abs() < 0.01);
        assert!(!spectrum.moves());
        assert_eq!(spectrum.levels()[41], FLOOR_DB);
    }

    #[test]
    fn falls_at_a_steady_pace() {
        let mut spectrum = Spectrum::new();
        for _ in 0..100 {
            spectrum.set_bands(Some(&peak_at(40, -10.0)));
            spectrum.update(0.1);
        }
        // With nothing measured any more ...
        let before = spectrum.levels()[40];
        spectrum.set_bands(None);
        spectrum.update(0.5);
        assert!((before - spectrum.levels()[40] - FALL_DB_PER_S * 0.5).abs() < 0.01);
        // ... and towards one that is lower, but no further than that.
        spectrum.set_bands(Some(&peak_at(40, -60.0)));
        spectrum.update(0.5);
        assert!((before - spectrum.levels()[40] - FALL_DB_PER_S).abs() < 0.01);
        spectrum.set_bands(Some(&peak_at(40, -60.0)));
        spectrum.update(0.5);
        assert_eq!(spectrum.levels()[40], -60.0);

        spectrum.set_bands(None);
        assert!(spectrum.moves());
        // It has arrived for the eye before it has reached its end.
        spectrum.update(0.5);
        assert!(spectrum.moves());
        spectrum.update(0.7);
        assert!(!spectrum.moves() && spectrum.levels()[40] > FLOOR_DB);
        spectrum.update(1.0);
        assert!(spectrum.levels().iter().all(|&l| l == FLOOR_DB));
        // What nobody sees does not move it either.
        spectrum.set_bands(Some(&peak_at(40, SPECTRUM_FLOOR_DB - 2.0)));
        assert!(!spectrum.moves());
    }
}
