//! Conversion between two sample rates, for the noise suppression: its
//! network only exists at 48 kHz, so at any other rate the signal is taken
//! there and back.
//!
//! Two rates whose ratio is one of whole numbers share a fine grid in time
//! on which the samples of both lie: from 44.1 kHz to 48 kHz, an input
//! sample on every 160th step of it and an output sample on every 147th.
//! An output sample is a weighted sum of the input samples before it. The
//! weights are a low-pass filter laid out on that grid and read at the
//! distances from the output sample to each of them, which removes what the
//! other rate cannot hold (going down) or what the gaps between the samples
//! would add (going up). An output sample can only lie in as many positions
//! between two input samples as these have steps between them, so the
//! weights for every position are worked out when the converter is built,
//! and converting is one sum of products per output sample.
//!
//! The filter is a sinc under a Kaiser window. It is symmetric, so every
//! frequency is delayed by the same time, half the filter's length: that is
//! what lets the noise suppression mix the original back in sample by
//! sample. Its length is a number of sample periods of the lower rate, 41,
//! whatever the two rates are; there and back the signal is delayed by that
//! many periods.

/// Length of the filter in sample periods of the lower of the two rates.
///
/// With [`BETA`] and [`CUTOFF`] this is the shortest filter found that
/// does what is asked of it at every rate of the chain: there and back the
/// signal loses less than half a decibel up to 0.816 of what the lower
/// rate holds (18 kHz at 44.1 kHz), and about a tenth of a decibel up to
/// 0.8 of it; and whatever one conversion adds to a tone, or leaves of one
/// that the other rate cannot hold, is 70 dB below it, from exactly half
/// the lower rate on. No pair of the other two numbers does that with one
/// period less. The tests below measure all of it.
const SPAN: usize = 41;

/// Shape of the Kaiser window: how far down the filter is beyond its
/// slope, paid for with the width of that slope. This one leaves 70.6 dB
/// and not much more: a wider slope would no longer end at half the lower
/// rate, where a tone and what a conversion makes of it lie next to each
/// other.
const BETA: f64 = 6.85;

/// Where the filter has fallen to half the amplitude, as a fraction of the
/// lower rate. The slope around it ends at half that rate, from where
/// everything has to be gone, and begins as far below as the half decibel
/// allows.
const CUTOFF: f64 = 0.4460;

const fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// How two rates lie on their common grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ratio {
    /// Steps of the grid between two input samples.
    pub input_step: usize,
    /// Steps of the grid between two output samples.
    pub output_step: usize,
}

impl Ratio {
    /// For a conversion from `from` to `to` samples per second, neither of
    /// which may be zero.
    pub const fn new(from: u32, to: u32) -> Self {
        assert!(from > 0 && to > 0);
        let common = gcd(from, to);
        Self {
            input_step: (to / common) as usize,
            output_step: (from / common) as usize,
        }
    }

    /// Number of weights of the filter on the grid.
    const fn filter_len(&self) -> usize {
        let per_period = if self.input_step > self.output_step {
            self.input_step
        } else {
            self.output_step
        };
        SPAN * per_period
    }

    /// Steps of the grid from the first weight of the filter to the last:
    /// twice the delay of one conversion, and so the delay of the way there
    /// and back, which use the same filter.
    pub const fn filter_steps(&self) -> usize {
        self.filter_len() - 1
    }
}

/// Modified Bessel function of the first kind and order zero, which the
/// Kaiser window is made of.
fn bessel_i0(x: f64) -> f64 {
    let quarter = x * x / 4.0;
    let (mut sum, mut term) = (1.0, 1.0);
    let mut k = 1.0;
    while term > sum * 1e-17 {
        term *= quarter / (k * k);
        sum += term;
        k += 1.0;
    }
    sum
}

/// The filter on the grid, scaled so that a steady signal keeps its level.
fn filter(ratio: &Ratio) -> Vec<f64> {
    let len = ratio.filter_len();
    let per_period = (len / SPAN) as f64;
    let middle = (len - 1) as f64 / 2.0;
    let mut weights: Vec<f64> = (0..len)
        .map(|index| {
            let from_middle = index as f64 - middle;
            let phase = std::f64::consts::PI * 2.0 * CUTOFF * from_middle / per_period;
            let sinc = if phase == 0.0 {
                1.0
            } else {
                phase.sin() / phase
            };
            let position = from_middle / middle;
            let window = bessel_i0(BETA * (1.0 - position * position).max(0.0).sqrt());
            sinc * window
        })
        .collect();
    // Each output sample uses every `input_step`-th weight.
    let scale = ratio.input_step as f64 / weights.iter().sum::<f64>();
    for weight in &mut weights {
        *weight *= scale;
    }
    weights
}

/// Converts a signal from one rate to another, sample by sample. Nothing
/// is allocated after [`Resampler::new`].
pub struct Resampler {
    ratio: Ratio,
    /// How many input samples go into one output sample (a multiple of
    /// eight, see [`dot`]).
    taps: usize,
    /// For every position of an output sample, in steps after the newest
    /// input sample, the weights of the last `taps` input samples, oldest
    /// first.
    weights: Box<[f32]>,
    /// The last `taps` input samples, twice in a row, so that they can
    /// always be read as one slice.
    history: Box<[f32]>,
    at: usize,
    /// Steps from the newest input sample to the next output sample.
    next: usize,
}

impl Resampler {
    /// A converter from `from` to `to` samples per second.
    pub fn new(from: u32, to: u32) -> Self {
        let ratio = Ratio::new(from, to);
        let filter = filter(&ratio);
        let taps = filter
            .len()
            .div_ceil(ratio.input_step)
            .next_multiple_of(LANES);
        let mut weights = vec![0.0_f32; ratio.input_step * taps];
        for (position, row) in weights.chunks_exact_mut(taps).enumerate() {
            for (age, weight) in row.iter_mut().rev().enumerate() {
                // An input sample `age` samples back lies this many steps
                // before the output sample. Beyond the filter's end the
                // weight stays zero.
                if let Some(value) = filter.get(position + age * ratio.input_step) {
                    *weight = *value as f32;
                }
            }
        }
        Self {
            ratio,
            taps,
            weights: weights.into_boxed_slice(),
            history: vec![0.0; 2 * taps].into_boxed_slice(),
            at: 0,
            next: 0,
        }
    }

    /// Puts the first output sample `steps` of the grid after the first
    /// input sample instead of on it; all others follow from there. The
    /// way back uses it to land on the samples of the original again.
    pub fn starting_after(mut self, steps: usize) -> Self {
        self.next = steps;
        self
    }

    /// Takes one input sample and hands every output sample that lies
    /// before the next one to `emit`: none, one or several, depending on
    /// the two rates. An output sample is `filter_steps() / 2` steps
    /// behind the input.
    #[inline]
    pub fn push(&mut self, x: f32, mut emit: impl FnMut(f32)) {
        self.history[self.at] = x;
        self.history[self.at + self.taps] = x;
        self.at += 1;
        if self.at == self.taps {
            self.at = 0;
        }
        let recent = &self.history[self.at..self.at + self.taps];
        while self.next < self.ratio.input_step {
            let weights = &self.weights[self.next * self.taps..][..self.taps];
            emit(dot(recent, weights));
            self.next += self.ratio.output_step;
        }
        self.next -= self.ratio.input_step;
    }
}

/// Running sums kept side by side in [`dot`].
const LANES: usize = 8;

/// Sum of the products of two rows of the same length, a multiple of
/// [`LANES`]. Floating-point sums are only computed in the order they are
/// written in, one after the other; eight sums that do not depend on each
/// other are what lets the processor work on eight products at a time.
#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0.0_f32; LANES];
    let (a, b) = (a.as_chunks::<LANES>().0, b.as_chunks::<LANES>().0);
    for (a, b) in a.iter().zip(b) {
        for ((sum, a), b) in sums.iter_mut().zip(a).zip(b) {
            *sum += a * b;
        }
    }
    sums.iter().sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::SAMPLE_RATES;
    use crate::denoise;

    const NETWORK_RATE: u32 = denoise::SAMPLE_RATE as u32;

    fn tone(hz: f64, rate: u32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| (0.5 * (std::f64::consts::TAU * hz * n as f64 / f64::from(rate)).sin()) as f32)
            .collect()
    }

    fn convert(resampler: &mut Resampler, input: &[f32]) -> Vec<f32> {
        let mut output = Vec::new();
        for &x in input {
            resampler.push(x, |y| output.push(y));
        }
        output
    }

    /// To the network's rate and back. Returns the result and by how many
    /// samples it is behind the input.
    fn there_and_back(rate: u32, input: &[f32]) -> (Vec<f32>, usize) {
        let mut there = Resampler::new(rate, NETWORK_RATE);
        let steps = there.ratio.filter_steps();
        let step = there.ratio.input_step;
        let mut back = Resampler::new(NETWORK_RATE, rate).starting_after(steps % step);
        let between = convert(&mut there, input);
        (convert(&mut back, &between), steps / step)
    }

    fn rms(signal: &[f32]) -> f64 {
        (signal.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / signal.len() as f64).sqrt()
    }

    fn db(ratio: f64) -> f64 {
        20.0 * ratio.max(1e-12).log10()
    }

    /// The part of `signal` that is a tone of `hz`, as an amplitude, and
    /// the level (RMS) of everything else in it.
    fn tone_and_rest(signal: &[f32], hz: f64, rate: u32) -> (f64, f64) {
        let w = std::f64::consts::TAU * hz / f64::from(rate);
        let (mut ss, mut sc, mut cc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (n, &y) in signal.iter().enumerate() {
            let (s, c) = (w * n as f64).sin_cos();
            ss += s * s;
            sc += s * c;
            cc += c * c;
            ys += f64::from(y) * s;
            yc += f64::from(y) * c;
        }
        let det = ss * cc - sc * sc;
        let a = (ys * cc - yc * sc) / det;
        let b = (yc * ss - ys * sc) / det;
        let rest: Vec<f32> = signal
            .iter()
            .enumerate()
            .map(|(n, &y)| {
                let (s, c) = (w * n as f64).sin_cos();
                (f64::from(y) - a * s - b * c) as f32
            })
            .collect();
        (a.hypot(b), rms(&rest))
    }

    /// Level in dB relative to the tones of [`tone`].
    fn relative_to_tone(level: f64) -> f64 {
        db(level / (0.5 / 2.0_f64.sqrt()))
    }

    /// Every rate of the chain but the network's own.
    fn other_rates() -> impl Iterator<Item = u32> {
        SAMPLE_RATES
            .into_iter()
            .filter(|&rate| rate != NETWORK_RATE)
    }

    /// The last `window` samples of a tone of `hz` converted from `from`
    /// to `to`, long after the filter has filled.
    fn converted_tone(hz: f64, from: u32, to: u32, window: usize) -> Vec<f32> {
        let len = ((window + WINDOW) * from as usize).div_ceil(to as usize);
        let output = convert(&mut Resampler::new(from, to), &tone(hz, from, len));
        output[output.len() - window..].to_vec()
    }

    const WINDOW: usize = 2_048;

    #[test]
    fn two_rates_meet_on_the_coarsest_grid_that_holds_both() {
        let ratio = Ratio::new(44_100, 48_000);
        assert_eq!((ratio.input_step, ratio.output_step), (160, 147));
        let ratio = Ratio::new(48_000, 8_000);
        assert_eq!((ratio.input_step, ratio.output_step), (1, 6));
        let ratio = Ratio::new(11_025, 48_000);
        assert_eq!((ratio.input_step, ratio.output_step), (640, 147));
        // The filter is as long in time whichever way it goes.
        for rate in other_rates() {
            assert_eq!(
                Ratio::new(rate, NETWORK_RATE).filter_steps(),
                Ratio::new(NETWORK_RATE, rate).filter_steps()
            );
        }
    }

    #[test]
    fn as_many_samples_come_out_as_the_rates_say() {
        for rate in other_rates() {
            let second = vec![0.0; rate as usize];
            assert_eq!(
                convert(&mut Resampler::new(rate, NETWORK_RATE), &second).len(),
                48_000,
                "{rate} Hz"
            );
            let second = vec![0.0; 48_000];
            assert_eq!(
                convert(&mut Resampler::new(NETWORK_RATE, rate), &second).len(),
                rate as usize,
                "{rate} Hz"
            );
        }
    }

    /// What makes the delay the same at every frequency.
    #[test]
    fn the_filter_is_symmetric() {
        for rate in [8_000, 44_100, 192_000] {
            let filter = filter(&Ratio::new(rate, NETWORK_RATE));
            let mirrored: Vec<f64> = filter.iter().rev().copied().collect();
            assert_eq!(filter, mirrored, "{rate} Hz");
        }
    }

    #[test]
    fn a_steady_level_stays_what_it_is() {
        for rate in other_rates() {
            for (from, to) in [(rate, NETWORK_RATE), (NETWORK_RATE, rate)] {
                let output = convert(&mut Resampler::new(from, to), &vec![0.5; 2_000]);
                for &y in &output[output.len() / 2..] {
                    assert!((y - 0.5).abs() < 0.5e-3, "{from} to {to} Hz: {y}");
                }
            }
        }
    }

    #[test]
    fn a_late_start_moves_every_output_sample_by_that_much() {
        // Six output samples between two input samples: starting four
        // steps late leaves the first four out.
        let input = tone(440.0, 8_000, 400);
        let all = convert(&mut Resampler::new(8_000, 48_000), &input);
        let late = convert(&mut Resampler::new(8_000, 48_000).starting_after(4), &input);
        assert_eq!(late, all[4..]);
        // And further than to the next input sample.
        let input = tone(440.0, 48_000, 2_400);
        let all = convert(&mut Resampler::new(48_000, 8_000), &input);
        let late = convert(
            &mut Resampler::new(48_000, 8_000).starting_after(12),
            &input,
        );
        assert_eq!(late, all[2..]);
    }

    /// Frequencies as fractions of `top`, spread unevenly so that they
    /// are no simple fractions of either rate.
    fn spread(count: usize, top: f64) -> impl Iterator<Item = f64> {
        (0..count).map(move |i| (i as f64 + 0.61) / count as f64 * top)
    }

    #[test]
    fn there_and_back_is_flat_up_to_eight_tenths_of_what_the_lower_rate_holds() {
        for rate in other_rates() {
            let half = f64::from(rate.min(NETWORK_RATE)) / 2.0;
            // A little further than 0.8: up to 18 kHz at 44.1 kHz.
            let top = 18_000.0 / 22_050.0;
            for fraction in spread(24, top).chain([0.8, top]) {
                let hz = fraction * half;
                let len = 8 * WINDOW * (rate as usize).div_ceil(48_000);
                let (output, _) = there_and_back(rate, &tone(hz, rate, len));
                let (level, _) = tone_and_rest(&output[len - WINDOW..], hz, rate);
                let gain = db(level / 0.5);
                let allowed = if fraction <= 0.8 { 0.15 } else { 0.5 };
                assert!(gain.abs() < allowed, "{rate} Hz, {hz} Hz: {gain} dB");
            }
        }
    }

    /// With the delay it reports, to a small fraction of a sample: a tone
    /// that came out early or late by a hundredth of a sample period would
    /// differ from the original by -40 dB here.
    #[test]
    fn there_and_back_is_the_signal_itself_a_whole_number_of_samples_later() {
        for rate in other_rates() {
            let half = f64::from(rate.min(NETWORK_RATE)) / 2.0;
            for hz in spread(12, 0.6 * half) {
                let len = 8 * WINDOW * (rate as usize).div_ceil(48_000);
                let input = tone(hz, rate, len);
                let (output, delay) = there_and_back(rate, &input);
                let difference: Vec<f32> = (len - WINDOW..len)
                    .map(|n| output[n] - input[n - delay])
                    .collect();
                let level = relative_to_tone(rms(&difference));
                assert!(level < -66.0, "{rate} Hz, {hz} Hz: {level} dB");
            }
        }
    }

    /// What a conversion makes of a tone of `hz` that is not that tone, in
    /// dB relative to it, measured on `window` samples of the result. For
    /// a tone that the other rate cannot hold, that is all of it.
    fn added_to_a_tone(hz: f64, from: u32, to: u32, window: usize) -> f64 {
        let output = converted_tone(hz, from, to, window);
        let added = if hz < f64::from(from.min(to)) / 2.0 {
            tone_and_rest(&output, hz, to).1
        } else {
            rms(&output)
        };
        relative_to_tone(added)
    }

    /// Going up, the gaps between the samples would add copies of the
    /// signal above it; going down, what the lower rate cannot hold would
    /// fold back into it. Whatever comes out that is not the tone that
    /// went in is one or the other.
    #[test]
    fn a_conversion_adds_nothing_louder_than_70_db_below_the_signal() {
        for rate in other_rates() {
            for (from, to) in [(rate, NETWORK_RATE), (NETWORK_RATE, rate)] {
                for hz in spread(48, f64::from(from) / 2.0) {
                    let level = added_to_a_tone(hz, from, to, WINDOW);
                    assert!(level < -70.0, "{from} to {to} Hz, {hz} Hz: {level} dB");
                }
            }
        }
    }

    /// The hardest tones are the ones next to half the lower rate, where
    /// the filter's slope ends: a tone a hertz below it and its copy a
    /// hertz above it (going up), or a tone a hertz above it that lands a
    /// hertz below it (going down). The two are told apart by listening
    /// for a whole second, in which every tone of a whole number of hertz
    /// completes a whole number of periods.
    #[test]
    fn right_at_half_the_lower_rate_a_conversion_adds_no_more_either() {
        for rate in other_rates() {
            let half = f64::from(rate.min(NETWORK_RATE)) / 2.0;
            for (from, to) in [(rate, NETWORK_RATE), (NETWORK_RATE, rate)] {
                // Whole hertz on both sides of it, the nearest first.
                for distance in [1.0, 2.0, 4.0, 9.0, 20.0, 45.0] {
                    for hz in [half.ceil() - distance, half.floor() + distance] {
                        if hz >= f64::from(from) / 2.0 {
                            continue;
                        }
                        let level = added_to_a_tone(hz, from, to, to as usize);
                        assert!(level < -70.0, "{from} to {to} Hz, {hz} Hz: {level} dB");
                    }
                }
            }
        }
    }

    #[test]
    fn there_and_back_from_a_higher_rate_keeps_nothing_above_24_khz() {
        for rate in other_rates().filter(|&rate| rate > NETWORK_RATE) {
            for fraction in spread(24, 1.0) {
                let hz = 24_000.0 + fraction * (f64::from(rate) / 2.0 - 24_000.0);
                let len = 8 * WINDOW * (rate as usize).div_ceil(48_000);
                let (output, _) = there_and_back(rate, &tone(hz, rate, len));
                let level = relative_to_tone(rms(&output[len - WINDOW..]));
                assert!(level < -70.0, "{rate} Hz, {hz} Hz: {level} dB");
            }
        }
    }
}
