//! State shared between the realtime thread and everything else, without
//! locks.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use deinklang_dsp::Meters;
use deinklang_dsp::util::{lin_to_db, power_to_db};

/// Holds the largest value written since it was last read.
///
/// The bit patterns of non-negative floats sort like the floats themselves,
/// so an atomic integer maximum does the job without a lock.
#[derive(Default)]
struct Peak(AtomicU32);

impl Peak {
    fn raise(&self, value: f32) {
        // `max` also turns a NaN into zero.
        self.0
            .fetch_max(value.max(0.0).to_bits(), Ordering::Relaxed);
    }

    fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Ordering::Relaxed))
    }
}

#[derive(Default)]
pub(crate) struct Shared {
    input_peak: Peak,
    input_power: Peak,
    output_peak: Peak,
    output_power: Peak,
    gate_db: Peak,
    compressor_db: Peak,
    deesser_db: Peak,
    limiter_db: Peak,
    leveller_db: Peak,
    voice: AtomicU32,
    blocks: AtomicU64,
    pub(crate) bypass: AtomicBool,
}

/// What the meters show: the extremes since the previous snapshot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeterSnapshot {
    /// Levels in dBFS.
    pub input_peak_db: f32,
    pub input_rms_db: f32,
    pub output_peak_db: f32,
    pub output_rms_db: f32,
    /// Gain reduction of each stage in dB (0 = idle).
    pub gate_db: f32,
    pub compressor_db: f32,
    pub deesser_db: f32,
    pub limiter_db: f32,
    /// Largest gain of the leveller in dB (0 = none).
    pub leveller_db: f32,
    /// Probability (0..1) that speech is present.
    pub voice: f32,
    /// Whether audio was processed since the previous snapshot.
    pub active: bool,
}

impl MeterSnapshot {
    /// The extremes of the chain's meters over some time, and whether any
    /// audio went through it in that time.
    pub fn of(extremes: &Meters, active: bool) -> Self {
        Self {
            input_peak_db: lin_to_db(extremes.input_peak),
            input_rms_db: power_to_db(extremes.input_power),
            output_peak_db: lin_to_db(extremes.output_peak),
            output_rms_db: power_to_db(extremes.output_power),
            gate_db: extremes.gate_db,
            compressor_db: extremes.compressor_db,
            deesser_db: extremes.deesser_db,
            limiter_db: extremes.limiter_db,
            leveller_db: extremes.leveller_db,
            voice: extremes.voice,
            active,
        }
    }
}

impl Shared {
    /// Called on the realtime thread after every block.
    pub(crate) fn publish(&self, meters: &Meters) {
        self.input_peak.raise(meters.input_peak);
        self.input_power.raise(meters.input_power);
        self.output_peak.raise(meters.output_peak);
        self.output_power.raise(meters.output_power);
        self.gate_db.raise(meters.gate_db);
        self.compressor_db.raise(meters.compressor_db);
        self.deesser_db.raise(meters.deesser_db);
        self.limiter_db.raise(meters.limiter_db);
        self.leveller_db.raise(meters.leveller_db);
        self.voice.store(meters.voice.to_bits(), Ordering::Relaxed);
        self.blocks.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(&self) -> MeterSnapshot {
        let extremes = Meters {
            input_peak: self.input_peak.take(),
            input_power: self.input_power.take(),
            output_peak: self.output_peak.take(),
            output_power: self.output_power.take(),
            gate_db: self.gate_db.take(),
            compressor_db: self.compressor_db.take(),
            deesser_db: self.deesser_db.take(),
            limiter_db: self.limiter_db.take(),
            voice: f32::from_bits(self.voice.load(Ordering::Relaxed)),
            leveller_db: self.leveller_db.take(),
        };
        MeterSnapshot::of(&extremes, self.blocks.swap(0, Ordering::Relaxed) > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_holds_the_extremes_and_resets() {
        let shared = Shared::default();
        for (peak, reduction) in [(0.1, 2.0), (0.5, 6.0), (0.2, 1.0)] {
            shared.publish(&Meters {
                input_peak: peak,
                input_power: peak * peak,
                compressor_db: reduction,
                leveller_db: 2.0 * reduction,
                voice: 0.7,
                ..Meters::default()
            });
        }
        let snapshot = shared.snapshot();
        assert!((snapshot.input_peak_db - lin_to_db(0.5)).abs() < 1e-4);
        assert!((snapshot.input_rms_db - lin_to_db(0.5)).abs() < 1e-4);
        assert_eq!(snapshot.compressor_db, 6.0);
        assert_eq!(snapshot.leveller_db, 12.0);
        assert_eq!(snapshot.voice, 0.7);
        assert!(snapshot.active);

        let idle = shared.snapshot();
        assert!(!idle.active);
        assert_eq!(idle.compressor_db, 0.0);
        assert_eq!(idle.leveller_db, 0.0);
        assert_eq!(idle.input_peak_db, deinklang_dsp::util::SILENCE_DB);
    }

    #[test]
    fn broken_values_do_not_stick() {
        let shared = Shared::default();
        shared.publish(&Meters {
            input_peak: f32::NAN,
            limiter_db: -0.0,
            ..Meters::default()
        });
        let snapshot = shared.snapshot();
        assert_eq!(snapshot.input_peak_db, deinklang_dsp::util::SILENCE_DB);
        assert_eq!(snapshot.limiter_db, 0.0);
    }
}
