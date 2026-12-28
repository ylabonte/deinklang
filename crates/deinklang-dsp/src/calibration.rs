//! Calibration: measures a short recording of the silent room and one of
//! normal speech, and derives everything in the chain that depends on the
//! microphone, the gain knob of the interface and the room.

use crate::eq::{Highpass, HighpassSettings};
use crate::settings::{Calibration, NOMINAL_SPEECH_DB};
use crate::util::{lin_to_db, power_to_db};

/// Levels are measured in frames of 20 ms.
pub const FRAMES_PER_SECOND: usize = 50;
/// With fewer frames than this there is nothing to evaluate.
const MIN_FRAMES: usize = 5;
/// Speech shorter than this in total (one second) is not enough to judge a
/// level.
const MIN_SPEECH_FRAMES: usize = FRAMES_PER_SECOND;
/// Frames this far below the average of speech count as pauses.
const PAUSE_BELOW_AVERAGE_DB: f32 = 15.0;

/// Input gain outside this range points to a setup problem that software
/// should not paper over.
pub const INPUT_GAIN_RANGE_DB: (f32, f32) = (-20.0, 30.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A recording is shorter than a few frames.
    TooShort,
    /// The speech recording contains (almost) nothing above the room noise.
    NoSpeech,
    /// The microphone delivers nothing at all, not even silence. Whoever
    /// records finds this out; it cannot be told from a recording.
    NoSignal,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooShort => "recording too short",
            Self::NoSpeech => "no speech found in the recording",
            Self::NoSignal => "the microphone delivers nothing",
        })
    }
}

impl std::error::Error for Error {}

/// Things worth telling the user because only they can fix them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hints {
    /// The signal hits full scale: turn the gain knob down.
    pub clipping: bool,
    /// Speech arrives very quietly: turn the gain knob up or move closer.
    /// Gain added in software raises the noise of the converter with it.
    pub too_quiet: bool,
    /// Little distance between speech and room noise.
    pub noisy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Report {
    /// Level of the silent room in dBFS (RMS, after the low cut).
    pub noise_floor_db: f32,
    /// Level of speech in dBFS (RMS while speaking, pauses excluded).
    pub speech_level_db: f32,
    /// Highest sample of the speech recording in dBFS.
    pub speech_peak_db: f32,
    pub hints: Hints,
    /// What to store and feed into [`crate::Macros::to_settings`].
    pub calibration: Calibration,
}

/// What the calibration needs to know of 20 ms of the microphone. No voice
/// can be made out in it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// Mean square after the low cut.
    pub power: f32,
    /// Highest sample as it came from the microphone.
    pub peak: f32,
}

/// Measures the frames of a signal as it arrives. It allocates nothing and
/// cannot fail, whatever it is given, so it can run where the audio does.
#[derive(Clone, Debug)]
pub struct FrameMeter {
    highpass: Highpass,
    /// Samples in a frame, and how many of the current one have arrived.
    len: u32,
    arrived: u32,
    /// Of the current frame so far.
    energy: f32,
    peak: f32,
}

impl FrameMeter {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            highpass: Highpass::new(sample_rate, &HighpassSettings::default()),
            len: ((sample_rate / FRAMES_PER_SECOND as f32).round() as u32).max(1),
            arrived: 0,
            energy: 0.0,
            peak: 0.0,
        }
    }

    /// Takes in one sample, and hands out the frame that ends with it.
    pub fn push(&mut self, sample: f32) -> Option<Frame> {
        // What is no number counts as silence: in the filter it would
        // stay for good.
        let sample = if sample.is_finite() { sample } else { 0.0 };
        let cut = self.highpass.process(sample);
        self.energy += cut * cut;
        self.peak = self.peak.max(sample.abs());
        self.arrived += 1;
        if self.arrived < self.len {
            return None;
        }
        let frame = Frame {
            power: self.energy / self.len as f32,
            peak: self.peak,
        };
        self.arrived = 0;
        self.energy = 0.0;
        self.peak = 0.0;
        Some(frame)
    }

    /// Takes in `samples`, and hands out the frames that end in them.
    pub fn frames(&mut self, samples: &[f32]) -> impl Iterator<Item = Frame> {
        samples.iter().filter_map(|&sample| self.push(sample))
    }
}

fn mean(values: impl Iterator<Item = f32>) -> Option<f32> {
    let (sum, count) = values.fold((0.0_f64, 0_u32), |(s, c), v| (s + f64::from(v), c + 1));
    (count > 0).then(|| (sum / f64::from(count)) as f32)
}

/// Level of the room noise in dBFS. The median of the frames is used, so a
/// single click or chair creak does not raise the result.
fn noise_floor_db(silence: &[Frame]) -> Result<f32, Error> {
    if silence.len() < MIN_FRAMES {
        return Err(Error::TooShort);
    }
    // The filter needs a moment to settle after the first sample.
    let mut powers: Vec<f32> = silence[1..].iter().map(|frame| frame.power).collect();
    powers.sort_by(f32::total_cmp);
    Ok(power_to_db(powers[powers.len() / 2]))
}

/// Level of speech in dBFS: the RMS over the time someone is actually
/// speaking, in the spirit of the "active speech level" of ITU-T P.56.
pub(crate) fn speech_level_db(speech: &[Frame], noise_floor_db: f32) -> Result<f32, Error> {
    if speech.len() < MIN_FRAMES {
        return Err(Error::TooShort);
    }

    // First pass: everything clearly above the room noise.
    let above_noise_db = (noise_floor_db + 10.0).max(-60.0);
    let candidates = || {
        speech
            .iter()
            .map(|frame| frame.power)
            .filter(move |&p| power_to_db(p) > above_noise_db)
    };
    if candidates().count() < MIN_SPEECH_FRAMES {
        return Err(Error::NoSpeech);
    }
    let rough_db = power_to_db(mean(candidates()).unwrap_or(0.0));

    // Second pass: drop pauses and trailing breaths relative to that.
    let active =
        || candidates().filter(move |&p| power_to_db(p) > rough_db - PAUSE_BELOW_AVERAGE_DB);
    mean(active()).map(power_to_db).ok_or(Error::NoSpeech)
}

/// Evaluates the two parts of the calibration.
pub fn judge(silence: &[Frame], speech: &[Frame]) -> Result<Report, Error> {
    let noise_floor_db = noise_floor_db(silence)?;
    let speech_level_db = speech_level_db(speech, noise_floor_db)?;
    let speech_peak_db = lin_to_db(speech.iter().fold(0.0, |peak, frame| frame.peak.max(peak)));
    let input_gain_db =
        (NOMINAL_SPEECH_DB - speech_level_db).clamp(INPUT_GAIN_RANGE_DB.0, INPUT_GAIN_RANGE_DB.1);
    Ok(Report {
        noise_floor_db,
        speech_level_db,
        speech_peak_db,
        hints: Hints {
            clipping: speech_peak_db > -1.0,
            too_quiet: speech_level_db < -45.0,
            noisy: speech_level_db - noise_floor_db < 25.0,
        },
        calibration: Calibration {
            input_gain_db,
            noise_floor_db,
        },
    })
}

/// Measures and evaluates two recordings. What is left at the end of one
/// and fills no frame does not count.
pub fn analyze(sample_rate: f32, silence: &[f32], speech: &[f32]) -> Result<Report, Error> {
    let frames = |recording: &[f32]| -> Vec<Frame> {
        FrameMeter::new(sample_rate).frames(recording).collect()
    };
    judge(&frames(silence), &frames(speech))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biquad::test_util::{noise, sine};
    use crate::util::db_to_lin;

    const FS: f32 = 48_000.0;

    fn room(level_db: f32, len: usize) -> Vec<f32> {
        // Uniform noise of amplitude a has an RMS of a / sqrt(3).
        noise(db_to_lin(level_db) * 3.0_f32.sqrt(), len, 17)
    }

    /// Half a second of a tone at `level_db` RMS, half a second of pause,
    /// over room noise.
    fn talking(level_db: f32, noise_db: f32, seconds: usize) -> Vec<f32> {
        let len = seconds * FS as usize;
        let tone = sine(220.0, db_to_lin(level_db) * 2.0_f32.sqrt(), FS, len);
        room(noise_db, len)
            .into_iter()
            .zip(tone)
            .enumerate()
            .map(|(n, (noise, tone))| {
                if (n / 24_000) % 2 == 0 {
                    noise + tone
                } else {
                    noise
                }
            })
            .collect()
    }

    #[test]
    fn measures_room_and_speech() {
        let report = analyze(FS, &room(-65.0, 96_000), &talking(-32.0, -65.0, 8)).unwrap();
        assert!((report.noise_floor_db + 65.0).abs() < 1.0, "{report:?}");
        assert!((report.speech_level_db + 32.0).abs() < 1.0, "{report:?}");
        assert!((report.calibration.input_gain_db - 8.0).abs() < 1.0);
        assert_eq!(report.calibration.noise_floor_db, report.noise_floor_db);
        assert_eq!(report.hints, Hints::default());
    }

    #[test]
    fn a_click_in_the_silence_does_not_count() {
        let mut silence = room(-65.0, 96_000);
        for x in &mut silence[40_000..40_400] {
            *x = 0.8;
        }
        let report = analyze(FS, &silence, &talking(-32.0, -65.0, 8)).unwrap();
        assert!((report.noise_floor_db + 65.0).abs() < 1.0, "{report:?}");
    }

    #[test]
    fn silence_instead_of_speech_is_an_error() {
        let silence = room(-65.0, 96_000);
        assert_eq!(analyze(FS, &silence, &silence), Err(Error::NoSpeech));
        assert_eq!(analyze(FS, &silence[..100], &silence), Err(Error::TooShort));
        // Too short to tell is not the same as nobody speaking.
        // Three frames, one or none.
        for len in [2_880, 960, 100] {
            assert_eq!(analyze(FS, &silence, &silence[..len]), Err(Error::TooShort));
        }
    }

    #[test]
    fn hints_point_out_setup_problems() {
        let silence = room(-65.0, 96_000);

        let quiet = analyze(FS, &silence, &talking(-50.0, -65.0, 8)).unwrap();
        assert!(quiet.hints.too_quiet && quiet.hints.noisy && !quiet.hints.clipping);
        assert!((quiet.calibration.input_gain_db - 26.0).abs() < 1.0);

        let mut clipped = talking(-12.0, -65.0, 8);
        for x in &mut clipped {
            *x = x.clamp(-1.0, 1.0) * 4.0;
            *x = x.clamp(-1.0, 1.0);
        }
        let report = analyze(FS, &silence, &clipped).unwrap();
        assert!(report.hints.clipping && !report.hints.too_quiet);
        // The gain stays within what software should correct.
        assert!(report.calibration.input_gain_db >= INPUT_GAIN_RANGE_DB.0);
    }

    #[test]
    fn errors_say_what_is_wrong_with_the_recording() {
        assert_eq!(Error::TooShort.to_string(), "recording too short");
        assert_eq!(
            Error::NoSpeech.to_string(),
            "no speech found in the recording"
        );
        assert_eq!(
            Error::NoSignal.to_string(),
            "the microphone delivers nothing"
        );
    }

    #[test]
    fn a_frame_is_20_ms_whatever_the_rate_and_the_blocks() {
        for (rate, len) in [
            (8_000.0, 160),
            (44_100.0, 882),
            (48_000.0, 960),
            (192_000.0, 3_840),
        ] {
            let signal = sine(1_000.0, 0.5, rate, 3 * len + len / 2);
            let mut meter = FrameMeter::new(rate);
            let ends: Vec<usize> = (1..)
                .zip(&signal)
                .filter_map(|(count, &sample)| meter.push(sample).map(|_| count))
                .collect();
            assert_eq!(ends, [len, 2 * len, 3 * len], "{rate} Hz");

            // The same frames, however the signal is cut up.
            let whole: Vec<Frame> = FrameMeter::new(rate).frames(&signal).collect();
            let mut meter = FrameMeter::new(rate);
            let mut pieces = Vec::new();
            for block in signal.chunks(77) {
                pieces.extend(meter.frames(block));
            }
            assert_eq!(pieces, whole);
            // Once the low cut has settled: the tone at its level.
            let last = whole[2];
            assert!((power_to_db(last.power) + 9.03).abs() < 0.05, "{last:?}");
            assert!((last.peak - 0.5).abs() < 0.01, "{last:?}");
        }
    }

    #[test]
    fn a_frame_knows_the_power_without_the_rumble_and_the_peak_with_it() {
        let frames: Vec<Frame> = FrameMeter::new(FS)
            .frames(&sine(15.0, 0.5, FS, 48_000))
            .collect();
        assert_eq!(frames.len(), FRAMES_PER_SECOND);
        let settled = &frames[10..];
        assert!(settled.iter().all(|frame| power_to_db(frame.power) < -50.0));
        assert!(settled.iter().any(|frame| (frame.peak - 0.5).abs() < 1e-3));
    }

    #[test]
    fn whatever_a_microphone_delivers_makes_a_frame_and_is_over_with_it() {
        let hum = sine(220.0, 0.1, FS, 960);
        for broken in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut signal = hum.clone();
            signal[300] = 0.0;
            let expected: Vec<Frame> = FrameMeter::new(FS).frames(&signal).collect();
            signal[300] = broken;
            let frames: Vec<Frame> = FrameMeter::new(FS).frames(&signal).collect();
            assert_eq!(frames, expected, "{broken}");
        }
        // Numbers that no sound is made of.
        let mut meter = FrameMeter::new(FS);
        for absurd in [f32::MAX, f32::MIN, f32::MIN_POSITIVE] {
            let frame = meter.frames(&[absurd; 960]).next().unwrap();
            assert!(frame.power.is_finite() && frame.peak == absurd.abs());
        }
        let after = meter.frames(&vec![0.0; 48_000]).last().unwrap();
        assert!(after.power < 1e-6 && after.peak == 0.0, "{after:?}");
        // Rates nobody records at: every sample is a frame, or none is.
        assert!(FrameMeter::new(0.0).push(0.5).is_some());
        assert!(FrameMeter::new(f32::NAN).push(0.5).is_some());
        assert!(FrameMeter::new(f32::INFINITY).push(0.5).is_none());
    }

    #[test]
    fn a_recording_at_44_1_khz_gives_the_same_result() {
        // The same room and the same voice, heard by another device.
        let at = |rate: f32| {
            let silence: Vec<f32> = room(-65.0, 3 * rate as usize);
            let speech = sine(220.0, db_to_lin(-29.0), rate, 8 * rate as usize);
            analyze(rate, &silence, &speech).unwrap()
        };
        let (here, there) = (at(FS), at(44_100.0));
        assert!((there.noise_floor_db - here.noise_floor_db).abs() < 0.2);
        assert!((there.speech_level_db - here.speech_level_db).abs() < 0.05);
        assert!((there.speech_peak_db - here.speech_peak_db).abs() < 0.05);
        assert_eq!(there.hints, here.hints);
    }
}
