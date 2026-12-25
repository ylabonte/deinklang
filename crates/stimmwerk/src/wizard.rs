//! The calibration assistant as the window knows it: where the service
//! says the measurement stands. Only that lives here, not the looks.

pub use stimmwerk_service::wizard::{Phase, SILENCE_S, SPEECH_S};

pub struct Wizard {
    phase: Phase,
    progress: f32,
}

impl Wizard {
    /// An assistant that is explaining what is about to happen.
    pub fn new() -> Self {
        Self {
            phase: Phase::Intro,
            progress: 0.0,
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// How far the current recording has come, 0..1.
    pub fn progress(&self) -> f32 {
        self.progress
    }

    /// Takes over where the measurement stands.
    pub fn show(&mut self, phase: Phase, progress: f32) {
        self.phase = phase;
        self.progress = progress;
    }

    /// Jumps to the end with the given outcome.
    #[cfg(test)]
    pub fn finish_with(
        &mut self,
        outcome: Result<stimmwerk_dsp::calibration::Report, stimmwerk_dsp::calibration::Error>,
    ) {
        self.show(Phase::Finished(outcome), 1.0);
    }
}
