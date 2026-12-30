//! Whether the displays move. Meters and spectrum are measured some thirty
//! times a second, and a window is drawn for each measurement that reaches
//! it. While one looks like the last, as in a silence, all of that would be
//! for nothing, and where no graphics card draws the window it would keep
//! several processors busy.

use deinklang_dsp::util::lin_to_db;
use deinklang_engine::MeterSnapshot;

use crate::analysis::POINTS;
use crate::proto::Live;

/// The lowest level the meters show. What is below looks the same.
pub const METER_FLOOR_DB: f32 = -60.0;
/// The lowest level the spectrum shows.
pub const SPECTRUM_FLOOR_DB: f32 = -100.0;

/// What is less than this apart counts as the same: it is a step of two or
/// three pixels.
const STEP_DB: f32 = 0.5;

/// The same for what a stage takes away or adds, which is on display as a
/// number with a tenth of a decibel.
const GAIN_STEP_DB: f32 = 0.05;

/// How long everything has to have looked the same before that is a rest: a
/// voice has moments in which nothing changes, too.
const REST_AFTER_S: f64 = 0.5;

/// How often whoever watches is told all the same. That is how a window knows
/// that its service is there, and it takes in what was too small to count. A
/// little less than the time between two ticks of a service with nothing to
/// do, so that none of them is passed over for having come early.
const TOLD_AGAIN_S: f64 = 0.9;

/// Whether two levels look different on a display that ends at `floor`.
pub fn differ(one: f32, other: f32, floor: f32) -> bool {
    (one.max(floor) - other.max(floor)).abs() >= STEP_DB
}

/// The levels and gains of a moment, as far as a window shows them. Where no
/// audio flows, everything is at its end.
fn shown(meters: Option<&MeterSnapshot>) -> ([f32; 4], [f32; 5]) {
    meters.map_or(([METER_FLOOR_DB; 4], [0.0; 5]), |meters| {
        let levels = [
            meters.input_peak_db,
            meters.input_rms_db,
            meters.output_peak_db,
            meters.output_rms_db,
        ];
        let gains = [
            meters.gate_db,
            meters.compressor_db,
            meters.deesser_db,
            meters.limiter_db,
            meters.leveller_db,
        ];
        (levels, gains)
    })
}

/// Whether two moments look different.
fn look_different(one: &Live, other: &Live) -> bool {
    let any = |one: &[f32], other: &[f32], floor| {
        let mut pairs = one.iter().zip(other);
        pairs.any(|(one, other)| differ(*one, *other, floor))
    };
    let gains_differ = |one: [f32; 5], other: [f32; 5]| {
        let mut pairs = one.iter().zip(other);
        pairs.any(|(one, other)| (one - other).abs() >= GAIN_STEP_DB)
    };
    let (levels, gains) = shown(one.meters.as_ref());
    let (other_levels, other_gains) = shown(other.meters.as_ref());
    let bands = |live: &Live| {
        let bands = live.bands.as_deref().copied();
        bands.unwrap_or([SPECTRUM_FLOOR_DB; POINTS])
    };
    any(&levels, &other_levels, METER_FLOOR_DB)
        || gains_differ(gains, other_gains)
        || any(&bands(one), &bands(other), SPECTRUM_FLOOR_DB)
}

/// Decides which measurements are worth telling.
#[derive(Default)]
pub struct Still {
    /// The last one that looked different, and when that was. The next is
    /// compared with it, so that many steps too small to be seen add up.
    changed: Option<(Live, f64)>,
    /// When one was told last.
    told_at: f64,
}

impl Still {
    /// Whether whoever watches is told of `live`, measured at `now` (seconds
    /// on any steady clock).
    pub fn tells(&mut self, live: &Live, now: f64) -> bool {
        let changed = self.changed.as_ref();
        if changed.is_none_or(|(before, _)| look_different(before, live)) {
            self.changed = Some((live.clone(), now));
        }
        let tells = !self.rests(now) || now - self.told_at >= TOLD_AGAIN_S;
        if tells {
            self.told_at = now;
        }
        tells
    }

    /// Whether everything has looked the same for a while.
    pub fn rests(&self, now: f64) -> bool {
        let changed = self.changed.as_ref();
        changed.is_some_and(|(_, at)| now - at >= REST_AFTER_S)
    }
}

/// Notices sound in a signal that is taken in pieces, for whoever sleeps while
/// the displays are at rest.
pub struct Ear {
    /// The peak of the last piece that differed, in dBFS.
    peak: f32,
}

impl Default for Ear {
    fn default() -> Self {
        Self {
            peak: SPECTRUM_FLOOR_DB,
        }
    }
}

impl Ear {
    /// Whether `piece` is louder or quieter than the last that was, by enough
    /// to be seen in the spectrum, which shows more than the meters do.
    pub fn notices(&mut self, piece: &[f32]) -> bool {
        if piece.is_empty() {
            return false;
        }
        let peak = piece.iter().fold(0.0_f32, |peak, x| peak.max(x.abs()));
        let peak = lin_to_db(peak);
        let noticed = differ(peak, self.peak, SPECTRUM_FLOOR_DB);
        if noticed {
            self.peak = peak;
        }
        noticed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moment(level: f32) -> Live {
        Live {
            meters: Some(MeterSnapshot {
                input_peak_db: level,
                input_rms_db: level - 10.0,
                output_peak_db: level,
                output_rms_db: level - 10.0,
                gate_db: 12.0,
                compressor_db: 0.0,
                deesser_db: 0.0,
                limiter_db: 0.0,
                leveller_db: 0.0,
                voice: 0.0,
                active: true,
            }),
            bands: Some(Box::new([level - 30.0; POINTS])),
        }
    }

    /// Tells `live` thirty times a second from `from` to `to`, and how many of
    /// them were passed on.
    fn told(still: &mut Still, live: &Live, from: f64, to: f64) -> usize {
        let count = ((to - from) * 30.0).round() as usize;
        let times = (0..count).map(|n| from + n as f64 / 30.0);
        times.filter(|now| still.tells(live, *now)).count()
    }

    #[test]
    fn what_looks_the_same_is_told_once_a_second_and_a_change_at_once() {
        // Silence, a constant tone, and nothing at all.
        let nothing = Live {
            meters: None,
            bands: None,
        };
        for same in [moment(-90.0), moment(-20.0), nothing] {
            let mut still = Still::default();
            assert!(!still.rests(0.0), "nothing was seen yet");
            assert_eq!(told(&mut still, &same, 0.0, 0.5), 15);
            assert!(!still.rests(0.49) && still.rests(0.5));
            let count = told(&mut still, &same, 0.5, 10.5);
            assert!((9..=12).contains(&count), "{count} in ten seconds");
            assert!(still.rests(10.5));
            // The first that differs is told, and those that follow it.
            assert!(still.tells(&moment(-12.0), 10.51));
            assert!(!still.rests(10.51));
            assert_eq!(told(&mut still, &moment(-12.0), 10.52, 10.82), 9);
        }
    }

    #[test]
    fn a_voice_is_told_at_every_measurement() {
        let mut still = Still::default();
        for n in 0..300 {
            let now = f64::from(n) / 30.0;
            // Never by a whole step from one measurement to the next.
            let level = -20.0 - (n % 60) as f32 / 3.0;
            assert!(still.tells(&moment(level), now), "{n}");
        }
    }

    #[test]
    fn everything_that_is_on_display_counts_and_what_is_below_it_does_not() {
        let quiet = moment(-80.0);
        let changed = |change: fn(&mut MeterSnapshot)| {
            let mut live = quiet.clone();
            change(live.meters.as_mut().unwrap());
            look_different(&quiet, &live)
        };
        let seen: [fn(&mut MeterSnapshot); 9] = [
            |meters| meters.input_peak_db = -59.0,
            |meters| meters.input_rms_db = -59.0,
            |meters| meters.output_peak_db = -59.0,
            |meters| meters.output_rms_db = -59.0,
            |meters| meters.gate_db = 12.1,
            |meters| meters.compressor_db = 1.0,
            |meters| meters.deesser_db = 1.0,
            |meters| meters.limiter_db = 1.0,
            |meters| meters.leveller_db = 1.0,
        ];
        for (number, change) in seen.into_iter().enumerate() {
            assert!(changed(change), "{number}");
        }
        assert!(!changed(|meters| meters.input_peak_db = -61.0));
        assert!(!changed(|meters| meters.gate_db = 12.04));
        // No window shows it.
        assert!(!changed(|meters| meters.voice = 1.0));

        let mut bands = moment(-80.0);
        let bands_of = |live: &mut Live, level| live.bands.as_mut().unwrap()[7] = level;
        bands_of(&mut bands, -99.0);
        assert!(look_different(&quiet, &bands));
        bands_of(&mut bands, -101.0);
        assert!(!look_different(&quiet, &bands));
    }

    #[test]
    fn a_slow_change_does_not_escape_for_long() {
        // A tenth of a decibel a second: never a step from one measurement to
        // the next.
        let mut still = Still::default();
        let mut last = 0.0;
        for n in 0..3_000 {
            let now = f64::from(n) / 30.0;
            let level = -50.0 + now as f32 / 10.0;
            if still.tells(&moment(level), now) {
                last = level;
            }
            assert!((level - last).abs() < 0.2, "{level}");
        }
    }

    #[test]
    fn sound_is_noticed_when_it_begins_and_when_it_ends_and_not_in_between() {
        let mut ear = Ear::default();
        assert!(!ear.notices(&[0.0; 960]) && !ear.notices(&[]));
        // Below what the spectrum shows.
        assert!(!ear.notices(&[1e-6; 960]));
        assert!(ear.notices(&[0.0, -0.01, 0.0]));
        assert!(!ear.notices(&[0.01; 960]) && !ear.notices(&[]));
        assert!(ear.notices(&[0.02; 960]));
        assert!(ear.notices(&[0.0; 960]));
        assert!(!ear.notices(&[0.0; 960]));
    }
}
