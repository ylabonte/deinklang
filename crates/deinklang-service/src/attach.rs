//! Attaching Deinklang to a microphone where that is a step of its own: a
//! change to the whole machine, which takes administrator rights and is
//! made by a helper. This is what the window and such a helper say to each
//! other about it, in words that fit every platform. On Linux there is
//! nothing to attach.
//!
//! What a platform brings along is an [`Attacher`]. The helper asks for
//! permission and works for minutes, so a job runs on a thread of its own
//! ([`on_a_thread`]), and whoever began it looks in from time to time.

pub mod offer;

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What the helper is asked to do.
///
/// Attaching always means doing it anew, also where everything seems to be in
/// place: whoever has pressed a button to repair or update is not to be asked
/// for their permission and then told that there was nothing to do. So there is
/// no way to ask for less.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Attach {
        /// The microphone, by the name the system gives it. None where the
        /// platform attaches without one.
        microphone: Option<String>,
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
    /// The processing is off the microphone, but the helper keeps its record:
    /// that may hold the only copy of what a microphone needs to work, and none
    /// was seen to work without it. To remove once more looks again.
    RecordKept,
    /// The system's sound is not running. Said before anything else that
    /// went wrong, and also if the job itself succeeded, but not if the helper
    /// never ran ([`Self::never_ran`]).
    SoundNotStarted,
    /// The same after a helper that ended without saying what came of it: the
    /// job was cut short, and the system's sound is not running either. That is
    /// two things to say, and the second does not explain the first.
    CutShort,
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
    /// The system did not start the helper, for a reason that is not told apart;
    /// nothing changed. The helper has written nothing: what the system says is
    /// in the log of whoever wanted to start it.
    NotStarted,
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

    /// Whether the helper did not get to work: it was not started, or it gave
    /// up at once for want of the rights or of what it is to attach. What is
    /// attached is as it was, and the reason is all there is to say.
    pub const fn never_ran(self) -> bool {
        matches!(
            self,
            Self::Declined | Self::PartMissing | Self::Blocked | Self::NotStarted
        )
    }
}

/// Where a job is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Working(Stage),
    Over(Outcome),
}

/// What speaks against a job before it was begun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    /// The helper is not there: the program was started without the rest of
    /// its package.
    PartMissing,
    /// The system keeps programs without a signature from running, so the job
    /// will probably come to nothing. A hint only.
    BlocksUnsigned,
}

/// What there is to see in a window that has a job done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occasion {
    /// The system's question for permission is gone, answered or not. The user
    /// was with the window when it came up, and goes on there.
    Answered,
    /// The job is over, which can be minutes later.
    Over,
}

/// Where a window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sight {
    InFront,
    /// Another one has the keyboard, and may cover it.
    Behind,
    /// Put away by the user.
    Minimised,
}

/// What a window does so that somebody looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    Nothing,
    /// Comes to the front with the keyboard, over whatever is there.
    ComeToFront,
    /// Says in the taskbar that there is something to see.
    AskForAttention,
}

/// What a window does on an `occasion`. It takes the front only right after the
/// question, which has just had it: later the user can be typing somewhere
/// else, and one they have put away is to stay there.
pub const fn call(occasion: Occasion, sight: Sight) -> Call {
    match (occasion, sight) {
        (_, Sight::InFront) => Call::Nothing,
        (Occasion::Answered, Sight::Behind) => Call::ComeToFront,
        (Occasion::Answered, Sight::Minimised) | (Occasion::Over, _) => Call::AskForAttention,
    }
}

/// Has jobs done by the helper of the platform.
pub trait Attacher {
    /// Begins `job` and returns at once.
    fn begin(&self, job: Job) -> Box<dyn Attaching>;

    /// What speaks against beginning one now. Quick enough to be asked every
    /// other second by whoever draws a window.
    fn warning(&self) -> Option<Warning>;

    /// The folder with the helper's log, for a user who is to have a look at it
    /// or to send it. None if the system does not say where it is. It need not
    /// be there yet.
    fn folder(&self) -> Option<PathBuf>;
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

/// What a [`Scripted`] helper reports, and what was asked of it.
#[derive(Debug)]
pub struct Script {
    /// Every job that was begun, in order.
    pub begun: Vec<Job>,
    /// Where the job is that was begun last, and every other: a test begins
    /// one at a time.
    pub state: State,
    pub warning: Option<Warning>,
    pub folder: Option<PathBuf>,
}

/// Stands in for the helper where there is none: in tests, and for looking at
/// the interface with canned content. It changes nothing and moves only when
/// its script does. Copies share one script.
#[derive(Clone, Debug)]
pub struct Scripted(Arc<Mutex<Script>>);

impl Scripted {
    /// Every job is at `state` until the script says otherwise.
    pub fn new(state: State) -> Self {
        Self(Arc::new(Mutex::new(Script {
            begun: Vec::new(),
            state,
            warning: None,
            folder: None,
        })))
    }

    /// For setting up what is reported and for looking at what was asked. Let
    /// go of it before the helper is asked for anything.
    pub fn script(&self) -> MutexGuard<'_, Script> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Attacher for Scripted {
    fn begin(&self, job: Job) -> Box<dyn Attaching> {
        self.script().begun.push(job);
        Box::new(self.clone())
    }

    fn warning(&self) -> Option<Warning> {
        self.script().warning
    }

    fn folder(&self) -> Option<PathBuf> {
        self.script().folder.clone()
    }
}

impl Attaching for Scripted {
    fn state(&mut self) -> State {
        self.script().state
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
    fn a_window_takes_the_front_only_right_after_the_question() {
        use {Call::*, Occasion::*, Sight::*};
        for (occasion, sight, wanted) in [
            (Answered, InFront, Nothing),
            (Answered, Behind, ComeToFront),
            (Answered, Minimised, AskForAttention),
            (Over, InFront, Nothing),
            (Over, Behind, AskForAttention),
            (Over, Minimised, AskForAttention),
        ] {
            assert_eq!(call(occasion, sight), wanted, "{occasion:?} {sight:?}");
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
    fn a_scripted_helper_notes_what_it_is_asked_and_goes_by_its_script() {
        let helper = Scripted::new(State::Working(Stage::Asking));
        assert_eq!((helper.warning(), helper.folder()), (None, None));
        let mut job = helper.begin(Job::Remove);
        assert_eq!(job.state(), State::Working(Stage::Asking));
        helper.script().state = State::Over(Outcome::Declined);
        assert_eq!(job.state(), State::Over(Outcome::Declined));
        helper.begin(Job::StartSound);
        let folder = PathBuf::from("folder");
        helper.script().warning = Some(Warning::PartMissing);
        helper.script().folder = Some(folder.clone());
        assert_eq!(helper.warning(), Some(Warning::PartMissing));
        assert_eq!(helper.folder(), Some(folder));
        assert_eq!(helper.script().begun, [Job::Remove, Job::StartSound]);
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
