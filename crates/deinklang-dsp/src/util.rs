//! Small numeric helpers shared by all stages.

/// Level reported for digital silence.
pub const SILENCE_DB: f32 = -140.0;

/// Decibels to linear amplitude.
#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    (db * (std::f32::consts::LN_10 / 20.0)).exp()
}

/// Linear amplitude to decibels, floored at [`SILENCE_DB`].
#[inline]
pub fn lin_to_db(lin: f32) -> f32 {
    if lin <= 1.0e-7 {
        SILENCE_DB
    } else {
        20.0 * lin.log10()
    }
}

/// Power (squared amplitude) to decibels, floored at [`SILENCE_DB`].
#[inline]
pub fn power_to_db(power: f32) -> f32 {
    if power <= 1.0e-14 {
        SILENCE_DB
    } else {
        10.0 * power.log10()
    }
}

/// Feedback coefficient of a one-pole smoother with the given time constant.
///
/// `y = x + (y - x) * coeff` reaches 63 % of a step after `time_s`.
#[inline]
pub fn smoothing_coeff(time_s: f32, sample_rate: f32) -> f32 {
    if time_s <= 0.0 {
        0.0
    } else {
        (-1.0 / (time_s * sample_rate)).exp()
    }
}

/// A parameter that glides to its target instead of jumping, so that changing
/// a gain while audio is running does not click.
#[derive(Clone, Copy, Debug)]
pub struct Smoothed {
    current: f32,
    target: f32,
    coeff: f32,
}

impl Smoothed {
    pub fn new(value: f32, time_s: f32, sample_rate: f32) -> Self {
        Self {
            current: value,
            target: value,
            coeff: smoothing_coeff(time_s, sample_rate),
        }
    }

    pub fn set(&mut self, target: f32) {
        self.target = target;
    }

    /// Is at the target at once.
    pub fn settle(&mut self) {
        self.current = self.target;
    }

    /// Advances by one sample and returns the new value.
    #[inline]
    pub fn tick(&mut self) -> f32 {
        self.current = self.target + (self.current - self.target) * self.coeff;
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_round_trip() {
        for db in [-60.0_f32, -12.0, 0.0, 6.0] {
            assert!((lin_to_db(db_to_lin(db)) - db).abs() < 1e-3);
        }
        assert!((db_to_lin(-6.0206) - 0.5).abs() < 1e-4);
        assert_eq!(lin_to_db(0.0), SILENCE_DB);
        assert_eq!(power_to_db(0.0), SILENCE_DB);
    }

    #[test]
    fn smoothed_reaches_target() {
        let mut s = Smoothed::new(0.0, 0.01, 48_000.0);
        s.set(1.0);
        let mut v = 0.0;
        for _ in 0..480 {
            v = s.tick();
        }
        // one time constant: 1 - 1/e
        assert!((v - 0.632).abs() < 0.01, "{v}");
        for _ in 0..48_000 {
            v = s.tick();
        }
        assert!((v - 1.0).abs() < 1e-4);
    }

    #[test]
    fn without_a_time_constant_the_target_is_reached_at_once() {
        for time_s in [0.0, -1.0] {
            let mut s = Smoothed::new(0.25, time_s, 48_000.0);
            s.set(1.0);
            assert_eq!(s.tick(), 1.0);
        }
    }
}
