//! The calibration assistant: collects frames of the silent room, then of
//! speech, and hands both to the evaluation. Only the sequence lives here,
//! not the looks.

use deinklang_dsp::calibration::{self, Error, FRAMES_PER_SECOND, Frame, Report};

/// How long the room is recorded, in seconds.
pub const SILENCE_S: u32 = 3;
/// How long speech is recorded, in seconds.
pub const SPEECH_S: u32 = 8;

const SILENCE_FRAMES: usize = SILENCE_S as usize * FRAMES_PER_SECOND;
const SPEECH_FRAMES: usize = SPEECH_S as usize * FRAMES_PER_SECOND;

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// Explaining what is about to happen; nothing is recorded yet.
    Intro,
    Silence,
    Speech,
    Finished(Result<Report, Error>),
}

/// It counts frames, so it is over when enough of the microphone has been
/// heard, at whatever rate that runs.
pub struct Wizard {
    phase: Phase,
    silence: Vec<Frame>,
    speech: Vec<Frame>,
}

impl Wizard {
    pub fn new() -> Self {
        Self {
            phase: Phase::Intro,
            silence: Vec::new(),
            speech: Vec::new(),
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Whether it is recording.
    pub fn measuring(&self) -> bool {
        matches!(self.phase, Phase::Silence | Phase::Speech)
    }

    /// Starts (or restarts) the measurement.
    pub fn start(&mut self) {
        self.silence.clear();
        self.speech.clear();
        self.phase = Phase::Silence;
    }

    /// Ends the measurement without a result.
    pub fn fail(&mut self, error: Error) {
        self.phase = Phase::Finished(Err(error));
    }

    /// How far the current recording has come, 0..1.
    pub fn progress(&self) -> f32 {
        match self.phase {
            Phase::Intro => 0.0,
            Phase::Silence => self.silence.len() as f32 / SILENCE_FRAMES as f32,
            Phase::Speech => self.speech.len() as f32 / SPEECH_FRAMES as f32,
            Phase::Finished(_) => 1.0,
        }
    }

    /// Hands over what the microphone has delivered since the last call.
    pub fn feed(&mut self, frames: &[Frame]) {
        for &frame in frames {
            match self.phase {
                Phase::Silence => {
                    self.silence.push(frame);
                    if self.silence.len() == SILENCE_FRAMES {
                        self.phase = Phase::Speech;
                    }
                }
                Phase::Speech => {
                    self.speech.push(frame);
                    if self.speech.len() == SPEECH_FRAMES {
                        let result = calibration::judge(&self.silence, &self.speech);
                        self.phase = Phase::Finished(result);
                    }
                }
                Phase::Intro | Phase::Finished(_) => return,
            }
        }
    }
}

impl Default for Wizard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use deinklang_dsp::calibration::FrameMeter;

    use super::*;

    const FS: f32 = 48_000.0;

    fn noise(amplitude: f32, len: usize) -> Vec<f32> {
        let mut state = 7_u32;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                amplitude * ((state as f32 / u32::MAX as f32) * 2.0 - 1.0)
            })
            .collect()
    }

    fn tone(amplitude: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|n| amplitude * (std::f32::consts::TAU * 220.0 * n as f32 / FS).sin())
            .collect()
    }

    fn measured(signal: &[f32]) -> Vec<Frame> {
        FrameMeter::new(FS).frames(signal).collect()
    }

    #[test]
    fn nothing_is_recorded_before_the_start() {
        let mut wizard = Wizard::default();
        wizard.feed(&measured(&noise(0.1, 48_000)));
        assert_eq!(*wizard.phase(), Phase::Intro);
        assert_eq!(wizard.progress(), 0.0);
        assert!(!wizard.measuring());
    }

    #[test]
    fn runs_through_both_recordings() {
        let mut wizard = Wizard::new();
        wizard.start();
        // Two seconds, a few frames at a time.
        for frames in measured(&noise(0.001, 96_000)).chunks(3) {
            wizard.feed(frames);
        }
        assert_eq!(*wizard.phase(), Phase::Silence);
        assert!((wizard.progress() - 2.0 / 3.0).abs() < 1e-3);

        // At once the last second of the room, and more than enough of a
        // voice.
        let mut rest = noise(0.001, 48_000);
        rest.extend(tone(0.05, 500_000));
        wizard.feed(&measured(&rest));

        let Phase::Finished(Ok(report)) = wizard.phase() else {
            panic!("unexpected phase {:?}", wizard.phase());
        };
        // 0.05 peak is -29 dBFS RMS; -24 is the target.
        assert!((report.calibration.input_gain_db - 5.0).abs() < 1.0);
        assert_eq!(wizard.progress(), 1.0);
        assert!(!wizard.measuring());
    }

    #[test]
    fn silence_during_the_speech_part_is_reported() {
        let mut wizard = Wizard::new();
        wizard.start();
        wizard.feed(&measured(&noise(0.001, 600_000)));
        assert_eq!(*wizard.phase(), Phase::Finished(Err(Error::NoSpeech)));
    }

    #[test]
    fn can_be_repeated_after_a_result_and_after_a_failure() {
        let mut wizard = Wizard::new();
        wizard.start();
        wizard.feed(&measured(&noise(0.001, 600_000)));
        wizard.start();
        assert_eq!(*wizard.phase(), Phase::Silence);
        assert_eq!(wizard.progress(), 0.0);

        wizard.feed(&measured(&noise(0.001, 48_000)));
        wizard.fail(Error::NoSignal);
        assert_eq!(*wizard.phase(), Phase::Finished(Err(Error::NoSignal)));
        assert!(!wizard.measuring());
        // What comes too late changes nothing.
        wizard.feed(&measured(&noise(0.001, 48_000)));
        assert_eq!(*wizard.phase(), Phase::Finished(Err(Error::NoSignal)));
        wizard.start();
        assert_eq!(wizard.progress(), 0.0);
    }
}
