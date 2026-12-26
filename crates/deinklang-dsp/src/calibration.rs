//! Calibration: measures a short recording of the silent room and one of
//! normal speech, and derives everything in the chain that depends on the
//! microphone, the gain knob of the interface and the room.

use crate::eq::{Highpass, HighpassSettings};
use crate::settings::{Calibration, NOMINAL_SPEECH_DB};
use crate::util::{lin_to_db, power_to_db};

/// Length of the frames in which levels are measured.
const FRAME_S: f32 = 0.02;
/// Speech shorter than this in total is not enough to judge a level.
const MIN_SPEECH_S: f32 = 1.0;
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
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooShort => "recording too short",
            Self::NoSpeech => "no speech found in the recording",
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

/// Power of each frame after the low cut.
fn frame_powers(sample_rate: f32, samples: &[f32]) -> Vec<f32> {
    let mut highpass = Highpass::new(sample_rate, &HighpassSettings::default());
    let frame = ((FRAME_S * sample_rate) as usize).max(1);
    samples
        .chunks_exact(frame)
        .map(|chunk| {
            chunk
                .iter()
                .map(|&x| {
                    let y = highpass.process(if x.is_finite() { x } else { 0.0 });
                    y * y
                })
                .sum::<f32>()
                / frame as f32
        })
        .collect()
}

fn mean(values: impl Iterator<Item = f32>) -> Option<f32> {
    let (sum, count) = values.fold((0.0_f64, 0_u32), |(s, c), v| (s + f64::from(v), c + 1));
    (count > 0).then(|| (sum / f64::from(count)) as f32)
}

/// Level of the room noise in dBFS. The median of the frames is used, so a
/// single click or chair creak does not raise the result.
pub fn noise_floor_db(sample_rate: f32, silence: &[f32]) -> Result<f32, Error> {
    let mut powers = frame_powers(sample_rate, silence);
    if powers.len() < 5 {
        return Err(Error::TooShort);
    }
    // The filter needs a moment to settle after the first sample.
    powers.remove(0);
    powers.sort_by(f32::total_cmp);
    Ok(power_to_db(powers[powers.len() / 2]))
}

/// Level of speech in dBFS: the RMS over the time someone is actually
/// speaking, in the spirit of the "active speech level" of ITU-T P.56.
pub fn speech_level_db(
    sample_rate: f32,
    speech: &[f32],
    noise_floor_db: f32,
) -> Result<f32, Error> {
    let powers = frame_powers(sample_rate, speech);
    if powers.len() < 5 {
        return Err(Error::TooShort);
    }
    let min_frames = (MIN_SPEECH_S / FRAME_S) as usize;

    // First pass: everything clearly above the room noise.
    let above_noise_db = (noise_floor_db + 10.0).max(-60.0);
    let candidates = || {
        powers
            .iter()
            .copied()
            .filter(move |&p| power_to_db(p) > above_noise_db)
    };
    if candidates().count() < min_frames {
        return Err(Error::NoSpeech);
    }
    let rough_db = power_to_db(mean(candidates()).unwrap_or(0.0));

    // Second pass: drop pauses and trailing breaths relative to that.
    let active =
        || candidates().filter(move |&p| power_to_db(p) > rough_db - PAUSE_BELOW_AVERAGE_DB);
    mean(active()).map(power_to_db).ok_or(Error::NoSpeech)
}

/// Evaluates the two recordings of the calibration.
pub fn analyze(sample_rate: f32, silence: &[f32], speech: &[f32]) -> Result<Report, Error> {
    let noise_floor_db = noise_floor_db(sample_rate, silence)?;
    let speech_level_db = speech_level_db(sample_rate, speech, noise_floor_db)?;
    let speech_peak_db = lin_to_db(
        speech
            .iter()
            .filter(|x| x.is_finite())
            .fold(0.0_f32, |m, x| m.max(x.abs())),
    );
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
        assert!((noise_floor_db(FS, &silence).unwrap() + 65.0).abs() < 1.0);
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
    }
}
