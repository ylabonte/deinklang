//! The calibration assistant as the window knows it: where the service
//! says the measurement stands. Only that lives here, not the looks.

pub use deinklang_service::wizard::{Phase, SILENCE_S, SPEECH_S};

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

    /// What is left of the silent part, in whole seconds for a countdown: each
    /// number stands for the second it begins, so the last one is 1 and a 0
    /// never shows. It follows from what the service has heard and not from a
    /// clock, so it stands still while no sound comes and cannot be over
    /// before the service asks for the voice.
    pub fn seconds_of_silence_left(&self) -> u32 {
        let left = (1.0 - self.progress) * SILENCE_S as f32;
        (left.ceil() as u32).clamp(1, SILENCE_S)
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
        outcome: Result<deinklang_dsp::calibration::Report, deinklang_dsp::calibration::Error>,
    ) {
        self.show(Phase::Finished(outcome), 1.0);
    }
}

#[cfg(test)]
mod tests {
    use deinklang_dsp::calibration::{FRAMES_PER_SECOND, Frame};
    use deinklang_service::wizard::Wizard as Measurement;

    use super::*;

    #[test]
    fn each_number_of_the_countdown_lasts_a_second_of_sound() {
        let mut service = Measurement::new();
        let mut window = Wizard::new();
        service.start();
        for second in 0..SILENCE_S {
            for frame in 0..FRAMES_PER_SECOND {
                window.show(service.phase().clone(), service.progress());
                assert_eq!(*window.phase(), Phase::Silence);
                let left = window.seconds_of_silence_left();
                assert_eq!(left, SILENCE_S - second, "{second} {frame}");
                service.feed(&[Frame::default()]);
            }
        }
        assert_eq!(*service.phase(), Phase::Speech);
    }

    #[test]
    fn the_countdown_never_reads_zero_or_more_than_there_was() {
        let mut window = Wizard::new();
        for (progress, left) in [(1.0, 1), (1.5, 1), (-0.5, SILENCE_S), (f32::NAN, 1)] {
            window.show(Phase::Silence, progress);
            assert_eq!(window.seconds_of_silence_left(), left, "{progress}");
        }
    }
}
