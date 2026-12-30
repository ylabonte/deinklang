//! Attaching Deinklang to a microphone where that is a step of its own: a
//! change to the whole machine, which takes administrator rights and is
//! made by a helper. This is what the window and such a helper say to each
//! other about it, in words that fit every platform. On Linux there is
//! nothing to attach.
//!
//! What a platform brings along is an [`Attacher`]. The helper asks for
//! permission and works for minutes, so a job runs on a thread of its own
//! ([`on_a_thread`]), and whoever began it looks in from time to time.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// What the helper is asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Attach {
        /// The microphone, by the name the system gives it. None where the
        /// platform attaches without one.
        microphone: Option<String>,
        /// Do it anew even if everything seems to be in place, which is
        /// what repairing and updating ask for.
        replace: bool,
        /// The user has agreed to the price of going on without a
        /// signature (on Windows a switch for the whole machine). Never set
        /// without having asked.
        consent: bool,
    },
    Remove,
    /// Only start the system's sound again.
    StartSound,
}

/// How far a job is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The system asks the user for permission.
    Asking,
    Preparing,
    /// The `n`th of `of` ways to attach, counted from 1.
    Trying {
        n: u32,
        of: u32,
    },
    Testing,
    /// Everything the job has changed, or the version there was before: that
    /// one is attached and tested again, all of it in this stage.
    PuttingBack,
}

/// Which programs get the processed voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Every kind of recording the microphone offers was seen to go through
    /// the processing.
    Every,
    /// At least one kind was not, or could not be tested.
    NotEvery,
}

/// What a job came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Attached. `tested` is whether the processing was seen to run. The
    /// other jobs end with [`Outcome::FINISHED`].
    Done {
        reach: Reach,
        tested: bool,
    },
    AlreadyThere,
    /// The user or the system did not grant the rights; nothing changed.
    Declined,
    /// Every way to attach was tried, and the system ran the processing in
    /// none; everything was put back. `consent` is whether it was allowed to
    /// go without a signature.
    NothingLoaded {
        consent: bool,
    },
    /// The system ran the processing, or the version there was before, but
    /// only in ways that keep some programs from recording; everything was put
    /// back. Not every way need have been tried.
    ShutsOut,
    /// The helper took too long and began no further way. The system ran the
    /// processing in none of those that were tried; everything was put back.
    OutOfTime {
        consent: bool,
    },
    /// The new version did not run or could not be installed; the one before
    /// is back in place.
    WentBack,
    /// Not everything could be put back, so the rest stays as well.
    UndoIncomplete,
    /// The system's sound is not running. Said before anything else that
    /// went wrong, and also if the job itself succeeded.
    SoundNotStarted,
    NoSuchMicrophone,
    /// The system does not let the helper record.
    MicrophoneDenied,
    /// Nothing can be tested on the microphone: it is unplugged, switched off,
    /// delivers nothing, or does not open and the system does not say why.
    MicrophoneUnavailable,
    /// The directory the helper keeps its records in is not its own.
    PlaceRefused,
    NewerInstalled,
    /// The helper is missing, or came without what it is to attach.
    PartMissing,
    /// The system did not let the helper start, by a rule of its own and not
    /// because the user said no; nothing changed.
    Blocked,
    /// Another helper is at work.
    AlreadyWorking,
    /// The record of an installation cannot be read.
    Unreadable,
    /// The helper ended without saying what came of it.
    Stopped,
    /// Anything else. The helper's log says what, unless it ended before it
    /// could write there.
    Failed,
}

impl Outcome {
    /// Removing or starting the sound went well: there is nothing to reach
    /// and nothing to test.
    pub const FINISHED: Self = Self::Done {
        reach: Reach::Every,
        tested: true,
    };
}

/// Where a job is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Working(Stage),
    Over(Outcome),
}

/// Has jobs done by the helper of the platform.
pub trait Attacher {
    /// Begins `job` and returns at once.
    fn begin(&self, job: Job) -> Box<dyn Attaching>;
}

/// A job that was begun. It goes on if this is dropped: a helper that is
/// changing the machine is not to be stopped half-way.
pub trait Attaching {
    /// Where it is now. Never waits.
    fn state(&mut self) -> State;
}

/// Runs `work` on a thread of its own. It is handed what it tells the stages
/// to, and returns what came of the job. If it ends without that, because it
/// crashed or no thread was to be had, the job has stopped. Until it says
/// something else, it is [`Stage::Asking`], with which every job begins.
pub fn on_a_thread(
    work: impl FnOnce(&dyn Fn(Stage)) -> Outcome + Send + 'static,
) -> Box<dyn Attaching> {
    let (tell, news) = channel();
    let work = move || {
        // Nobody may be listening any more, which is no reason to stop.
        let outcome = work(&|stage| _ = tell.send(State::Working(stage)));
        let _ = tell.send(State::Over(outcome));
    };
    // Without a thread `tell` goes with the work, which says enough.
    let _ = std::thread::Builder::new().spawn(work);
    Box::new(OnAThread {
        news,
        last: State::Working(Stage::Asking),
    })
}

struct OnAThread {
    news: Receiver<State>,
    last: State,
}

impl Attaching for OnAThread {
    fn state(&mut self) -> State {
        while let State::Working(_) = self.last {
            self.last = match self.news.try_recv() {
                Ok(state) => state,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => State::Over(Outcome::Stopped),
            };
        }
        self.last
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// Looks in until the state is `wanted`.
    fn wait_for(job: &mut dyn Attaching, wanted: State) {
        let begun = Instant::now();
        while job.state() != wanted {
            assert!(
                begun.elapsed() < Duration::from_secs(60),
                "never {wanted:?}"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn whoever_looks_in_sees_the_latest_stage_and_then_what_came_of_it() {
        let (go_on, wait) = channel::<()>();
        let mut job = on_a_thread(move |tell| {
            wait.recv().unwrap();
            tell(Stage::Testing);
            wait.recv().unwrap();
            Outcome::WentBack
        });
        assert_eq!(job.state(), State::Working(Stage::Asking));
        go_on.send(()).unwrap();
        wait_for(&mut *job, State::Working(Stage::Testing));
        // Nothing new: it stays where it is, and nobody has waited.
        assert_eq!(job.state(), State::Working(Stage::Testing));
        go_on.send(()).unwrap();
        wait_for(&mut *job, State::Over(Outcome::WentBack));
        // The thread is gone, and what came of the job still holds.
        assert_eq!(job.state(), State::Over(Outcome::WentBack));
    }

    #[test]
    fn one_look_passes_over_all_that_is_out_of_date() {
        let (tell, news) = channel();
        let last = State::Working(Stage::Asking);
        let mut job = OnAThread { news, last };
        for stage in [Stage::Preparing, Stage::Testing] {
            tell.send(State::Working(stage)).unwrap();
        }
        assert_eq!(job.state(), State::Working(Stage::Testing));
        for state in [
            State::Working(Stage::PuttingBack),
            State::Over(Outcome::WentBack),
        ] {
            tell.send(state).unwrap();
        }
        drop(tell);
        assert_eq!(job.state(), State::Over(Outcome::WentBack));
    }

    #[test]
    fn a_job_that_ends_without_a_word_has_stopped() {
        let mut job = on_a_thread(|tell| {
            tell(Stage::Testing);
            // Unwinds without the noise of a panic.
            std::panic::resume_unwind(Box::new(()))
        });
        wait_for(&mut *job, State::Over(Outcome::Stopped));
    }

    #[test]
    fn a_job_goes_on_when_nobody_listens_any_more() {
        let (go_on, wait) = channel::<()>();
        let (done, was_done) = channel();
        let job = on_a_thread(move |tell| {
            wait.recv().unwrap();
            tell(Stage::Testing);
            done.send(()).unwrap();
            Outcome::FINISHED
        });
        drop(job);
        go_on.send(()).unwrap();
        assert_eq!(was_done.recv_timeout(Duration::from_secs(60)), Ok(()));
    }
}
