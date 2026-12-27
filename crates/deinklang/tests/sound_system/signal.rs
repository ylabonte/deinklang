//! What the tests measure on a signal, settings that make the outcome of
//! the chain easy to predict, and what else more than one of them needs.
//!
//! Level and pitch are measured in ways that a lost block does not upset:
//! a build server has no realtime priority to give, and what matters here
//! is what arrives, not that it arrives without a gap.

use deinklang_dsp::{Settings, Stage};
use deinklang_engine::{Engine, Error};
use deinklang_service::audio::{Audio, System};

use crate::session::eventually;

/// Settings in which no stage changes the level of the signal or delays
/// it. Its shape is another matter: the filters that split the signal for
/// the de-esser run whether that stage is on or not, and they turn the
/// phase. A steady tone comes out as loud as it went in, but where it sets
/// in or skips (a block was lost) the output swings further than the tone
/// does, to about one and a half times its height at the worst.
pub fn transparent() -> Settings {
    let mut settings = Settings::default();
    for stage in Stage::ALL {
        settings.set_stage_enabled(stage, false);
    }
    settings
}

/// Like [`transparent`], with the gain of the output set.
pub fn turned_by(gain_db: f32) -> Settings {
    Settings {
        output_gain_db: gain_db,
        ..transparent()
    }
}

/// The two stages that delay the signal, set so that they do nothing else:
/// noise suppression that may not reduce anything, and the limiter, whose
/// ceiling the test tone stays far below.
pub fn delaying() -> Settings {
    let mut settings = transparent();
    settings.denoise.enabled = true;
    settings.denoise.reduction_db = 0.0;
    settings.limiter.enabled = true;
    settings
}

/// Whether these are words of PipeWire, marked as such.
pub fn are_from_pipewire(words: &str) -> bool {
    words
        .strip_prefix("PipeWire: ")
        .is_some_and(|words| !words.is_empty())
}

/// Whether `reason` is an error in PipeWire's own words, passed on as such.
pub fn is_from_pipewire(reason: &Error) -> bool {
    matches!(reason, Error::Backend(words) if are_from_pipewire(words))
}

/// Root mean square of `signal`, in dBFS.
pub fn level_db(signal: &[f32]) -> f32 {
    let power = signal.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / signal.len() as f64;
    10.0 * power.log10() as f32
}

/// The largest sample of `signal`, as a fraction of full scale.
pub fn peak(signal: &[f32]) -> f32 {
    signal.iter().fold(0.0, |peak, x| peak.max(x.abs()))
}

/// Level of a steady tone with this peak, in dBFS.
pub fn tone_db(amplitude: f32) -> f32 {
    20.0 * (amplitude / std::f32::consts::SQRT_2).log10()
}

/// The pitch of `signal` in Hz at 48 kHz, from how far it is from one rise
/// through zero to the next. Most of them decide (it is the median), so
/// that a skip here and there does not count.
pub fn pitch(signal: &[f32]) -> f32 {
    let rises: Vec<usize> = signal
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[0] < 0.0 && pair[1] >= 0.0)
        .map(|(at, _)| at)
        .collect();
    let mut periods: Vec<usize> = rises.windows(2).map(|pair| pair[1] - pair[0]).collect();
    periods.sort_unstable();
    // Without two rises it is not a tone.
    periods
        .get(periods.len() / 2)
        .map_or(0.0, |period| 48_000.0 / *period as f32)
}

/// The last `samples` of `signal`.
pub fn latest(signal: &[f32], samples: usize) -> &[f32] {
    &signal[signal.len() - samples..]
}

/// Something that hands out what went into the chain and what came out.
pub trait Tapped {
    fn tap(&mut self, input: &mut Vec<f32>, output: &mut Vec<f32>);
}

impl Tapped for Engine {
    fn tap(&mut self, input: &mut Vec<f32>, output: &mut Vec<f32>) {
        self.read_input(input);
        self.read_output(output);
    }
}

impl Tapped for System {
    fn tap(&mut self, input: &mut Vec<f32>, output: &mut Vec<f32>) {
        self.read_input(input);
        self.read_output(output);
    }
}

/// A tenth of a second, a whole number of periods of both test tones.
const MOMENT: usize = 4_800;

/// What went into the chain and what came out of it since the test began
/// to listen. Both grow by the same blocks, so the same position in both
/// is the same moment.
#[derive(Default)]
pub struct Heard {
    pub input: Vec<f32>,
    pub output: Vec<f32>,
}

impl Heard {
    pub fn listen(&mut self, to: &mut impl Tapped) {
        to.tap(&mut self.input, &mut self.output);
    }

    /// Keeps listening until `enough` is satisfied with what was heard.
    pub fn until(&mut self, to: &mut impl Tapped, what: &str, enough: impl Fn(&Self) -> bool) {
        eventually(what, || {
            self.listen(to);
            enough(self).then_some(())
        });
    }

    /// The most recent moment that both sides have: input and output.
    fn moment(&self) -> Option<(&[f32], &[f32])> {
        let end = self.input.len().min(self.output.len());
        let start = end.checked_sub(MOMENT)?;
        Some((&self.input[start..end], &self.output[start..end]))
    }

    /// By how much the output was louder than the input in the most recent
    /// moment, in dB.
    pub fn gain_db(&self) -> Option<f32> {
        self.moment()
            .map(|(input, output)| level_db(output) - level_db(input))
    }

    /// Whether the output was the input, sample for sample, in the most
    /// recent moment.
    pub fn is_the_original(&self) -> bool {
        self.moment().is_some_and(|(input, output)| {
            input.iter().zip(output).all(|(x, y)| (x - y).abs() < 1e-5)
        })
    }
}

/// A check for [`Heard::until`]: the output is this much louder than the
/// input, to a fifth of a dB.
pub fn gain_is(gain_db: f32) -> impl Fn(&Heard) -> bool {
    move |heard| {
        heard
            .gain_db()
            .is_some_and(|gain| (gain - gain_db).abs() < 0.2)
    }
}
