//! The calibration assistant: records the silent room, then speech, and
//! hands both to the analysis. Only the sequence lives here, not the looks.

use stimmwerk_dsp::calibration::{self, Error, Report};

/// How long the room is recorded.
pub const SILENCE_S: f32 = 3.0;
/// How long speech is recorded.
pub const SPEECH_S: f32 = 8.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// Explaining what is about to happen; nothing is recorded yet.
    Intro,
    Silence,
    Speech,
    Finished(Result<Report, Error>),
}

pub struct Wizard {
    sample_rate: f32,
    phase: Phase,
    silence: Vec<f32>,
    speech: Vec<f32>,
}

impl Wizard {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            phase: Phase::Intro,
            silence: Vec::new(),
            speech: Vec::new(),
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// Jumps to the end with the given outcome, without recording.
    pub fn finish_with(&mut self, outcome: Result<Report, Error>) {
        self.phase = Phase::Finished(outcome);
    }

    /// Starts (or restarts) the measurement.
    pub fn start(&mut self) {
        self.silence.clear();
        self.speech.clear();
        self.phase = Phase::Silence;
    }

    fn samples_for(&self, seconds: f32) -> usize {
        (seconds * self.sample_rate) as usize
    }

    /// How far the current recording has come, 0..1.
    pub fn progress(&self) -> f32 {
        match self.phase {
            Phase::Intro => 0.0,
            Phase::Silence => self.silence.len() as f32 / self.samples_for(SILENCE_S) as f32,
            Phase::Speech => self.speech.len() as f32 / self.samples_for(SPEECH_S) as f32,
            Phase::Finished(_) => 1.0,
        }
    }

    /// Hands over what the microphone has delivered since the last call.
    pub fn feed(&mut self, mut samples: &[f32]) {
        while !samples.is_empty() {
            let (buffer, wanted) = match self.phase {
                Phase::Silence => (&mut self.silence, (SILENCE_S * self.sample_rate) as usize),
                Phase::Speech => (&mut self.speech, (SPEECH_S * self.sample_rate) as usize),
                Phase::Intro | Phase::Finished(_) => return,
            };
            let take = samples.len().min(wanted - buffer.len());
            buffer.extend_from_slice(&samples[..take]);
            samples = &samples[take..];
            if buffer.len() == wanted {
                self.phase = match self.phase {
                    Phase::Silence => Phase::Speech,
                    _ => Phase::Finished(calibration::analyze(
                        self.sample_rate,
                        &self.silence,
                        &self.speech,
                    )),
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn nothing_is_recorded_before_the_start() {
        let mut wizard = Wizard::new(FS);
        wizard.feed(&noise(0.1, 48_000));
        assert_eq!(*wizard.phase(), Phase::Intro);
        assert_eq!(wizard.progress(), 0.0);
    }

    #[test]
    fn runs_through_both_recordings() {
        let mut wizard = Wizard::new(FS);
        wizard.start();
        // Odd block sizes, and one block that spans the change of phase.
        for block in noise(0.001, 100_000).chunks(1_234) {
            wizard.feed(block);
        }
        assert_eq!(*wizard.phase(), Phase::Silence);
        assert!((wizard.progress() - 100_000.0 / 144_000.0).abs() < 1e-3);

        let mut rest = noise(0.001, 44_000);
        rest.extend(tone(0.05, 500_000));
        wizard.feed(&rest);

        let Phase::Finished(Ok(report)) = wizard.phase() else {
            panic!("unexpected phase {:?}", wizard.phase());
        };
        // 0.05 peak is -29 dBFS RMS; -24 is the target.
        assert!((report.calibration.input_gain_db - 5.0).abs() < 1.0);
        assert_eq!(wizard.progress(), 1.0);
    }

    #[test]
    fn silence_during_the_speech_part_is_reported() {
        let mut wizard = Wizard::new(FS);
        wizard.start();
        wizard.feed(&noise(0.001, 600_000));
        assert_eq!(*wizard.phase(), Phase::Finished(Err(Error::NoSpeech)));
    }

    #[test]
    fn can_be_repeated() {
        let mut wizard = Wizard::new(FS);
        wizard.start();
        wizard.feed(&noise(0.001, 600_000));
        wizard.start();
        assert_eq!(*wizard.phase(), Phase::Silence);
        assert_eq!(wizard.progress(), 0.0);
    }
}
