//! The setup as the helper of the window: how the window has it do a job,
//! and how it learns what came of it.
//!
//! The window starts the setup with administrator rights and without a
//! window of its own. Windows gives it nothing of such a program but the
//! exit code ([`crate::exit_code`]); how far the setup is, it reads in a file
//! ([`crate::progress`]). Why it did not begin is in its log, if it got as far
//! as that. If the place of the log is not its own, the window looks what is in
//! the way; for the rest it notes how to learn the reason. And because the
//! setup can be ended while Windows' sound is stopped, the last thing is to ask
//! Windows whether that runs.
//!
//! The order of all that is here and tested everywhere. Asking Windows is
//! behind [`Starter`]; the real one is `crate::win::helper`.

use std::io;
use std::path::Path;

use deinklang_service::attach::{Call, Job, Occasion, Outcome, Reach, Sight, Stage, Warning, call};
use windows_codes::{BLOCKED, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};

use crate::args::FOR_WINDOW;
use crate::endpoint::is_guid;
use crate::exit_code;
use crate::journal::guid_of;
use crate::names;
use crate::progress::Seen;
use crate::registry::Registry;
use crate::services::Sound;
#[cfg(doc)]
use crate::shared_block::Installation;
use crate::text;

/// Numbers of Windows, by its names. Here, so that what they mean is tested
/// everywhere; `crate::win::helper` holds them against Windows' own.
pub(crate) mod windows_codes {
    pub const ERROR_FILE_NOT_FOUND: i32 = 2;
    pub const ERROR_PATH_NOT_FOUND: i32 = 3;
    pub const ERROR_CANCELLED: i32 = 1223;

    /// What Windows says if it is a rule that keeps a program from starting.
    pub const BLOCKED: [i32; 11] = [
        // A virus scanner.
        225, // ERROR_VIRUS_INFECTED
        226, // ERROR_VIRUS_DELETED
        // The administrator.
        1260, // ERROR_ACCESS_DISABLED_BY_POLICY
        // Smart App Control and whatever else goes by the integrity of code.
        4551, // ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION
        // The same, by what is known of a file. The names go on after
        // ERROR_SYSTEM_INTEGRITY_REPUTATION_.
        4556, // MALICIOUS
        4557, // PUA
        4558, // DANGEROUS_EXT
        4559, // OFFLINE
        4580, // UNFRIENDLY_FILE
        4581, // UNATTAINABLE
        4582, // EXPLICIT_DENY_FILE
    ];
}

/// How often to look again while the audio services are on their way up or
/// down: ten seconds, at four looks a second.
const LOOKS: u32 = 40;

/// How long to look for the beat of another setup: two seconds, in which it
/// goes up at least once ([`crate::progress::BEAT`]).
const LOOKS_FOR_A_BEAT: u32 = 8;

/// What came of bringing the window to the front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brought {
    InFront,
    /// The system has agreed, but does not show the window there yet: its thread
    /// may be in the middle of a picture.
    NotSeenYet,
    Refused,
}

/// What it takes to have the setup work.
pub trait Starter {
    /// Asks the user for administrator rights and starts the setup with
    /// them. Returns the number of its process, once the user has answered.
    fn start(&mut self, arguments: &[String]) -> io::Result<u32>;

    /// Where the window is, if there is one.
    fn sight(&mut self) -> Option<Sight>;

    /// Brings the window to the front, with the keyboard. The system can refuse.
    fn come_to_front(&mut self) -> Brought;

    /// Has the taskbar say that there is something to see in the window.
    fn ask_for_attention(&mut self);

    /// Waits a moment for the setup to end; its exit code if it has.
    fn wait(&mut self) -> io::Result<Option<u32>>;

    /// What the setup's file says, if there is one to be trusted.
    fn progress(&mut self) -> Option<Seen>;

    /// What is in the way where the setup keeps its files, and what to do
    /// about it, as far as it can be seen without administrator rights.
    fn in_the_way(&mut self) -> Option<String>;

    /// Which programs the installation that is there now reaches.
    fn reach(&mut self) -> Reach;

    /// Whether the backup is there although nothing is installed
    /// ([`Installation::FormatsKept`]).
    fn record_is_kept(&mut self) -> bool;

    /// Whether Windows' sound runs. Needs no special rights.
    fn sound(&mut self) -> io::Result<Sound>;

    /// Waits a moment.
    fn pause(&mut self);

    /// Writes a line to the log of the window.
    fn note(&mut self, line: &str);
}

/// The command line for a job. The microphone goes in as the GUID that names
/// it, and only that: a number or a part of a name could mean another one.
pub fn arguments(job: &Job) -> Result<Vec<String>, Outcome> {
    let mut arguments = Vec::new();
    match job {
        Job::Attach {
            microphone,
            consent,
        } => {
            arguments.push("install");
            if let Some(microphone) = microphone {
                let guid = guid_of(microphone);
                if !is_guid(guid) {
                    return Err(Outcome::NoSuchMicrophone);
                }
                arguments.extend(["--endpoint", guid]);
            }
            // Without it the first installation would be the probe.
            arguments.extend(["--mode", "chain"]);
            // The setup would leave alone what looks as if it were in place.
            // It answers this one before it compares anything.
            arguments.push("--replace");
            arguments.extend(consent.then_some("--allow-unsigned"));
        }
        Job::Remove => arguments.push("uninstall"),
        Job::StartSound => arguments.push("start-audio"),
    }
    arguments.push(FOR_WINDOW);
    Ok(arguments.into_iter().map(str::to_owned).collect())
}

/// What speaks against having `program` do a job. Only that Smart App Control
/// is on is a warning: a value that is missing, or that this program does not
/// know, says nothing.
pub fn warning(program: &Path, registry: &dyn Registry) -> Option<Warning> {
    if !program.is_file() {
        return Some(Warning::PartMissing);
    }
    let set = registry.get(names::CODE_INTEGRITY, names::SMART_APP_CONTROL);
    let on = set.ok().flatten().and_then(|value| value.as_dword()) == Some(1);
    on.then_some(Warning::BlocksUnsigned)
}

/// What it means that the setup could not be started.
fn not_started(error: &io::Error) -> Outcome {
    match error.raw_os_error() {
        Some(ERROR_CANCELLED) => Outcome::Declined,
        Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => Outcome::PartMissing,
        Some(code) if BLOCKED.contains(&code) => Outcome::Blocked,
        _ => Outcome::NotStarted,
    }
}

/// Has the setup do `job` and returns when it is over. That Windows' sound
/// does not run goes before whatever else came of a setup that was at work: it
/// is what the user notices, and the setup may have stopped it. That a setup was
/// cut short is said beside it. Only another setup at work has stopped the sound
/// for a reason.
///
/// One that never ran has stopped nothing. Its outcome stands also without
/// sound, or whoever says no to a job that is to start the sound would read
/// that the sound did not start, and nothing of the permission.
pub fn run(starter: &mut dyn Starter, job: &Job, tell: &dyn Fn(Stage)) -> Outcome {
    let outcome = work(starter, job, tell);
    if outcome.never_ran()
        || matches!(outcome, Outcome::AlreadyWorking | Outcome::SoundNotStarted)
        || sound_runs(starter)
        || another_works(starter)
        // One that was at work may have ended while its beat was looked for.
        || sound_runs(starter)
    {
        return outcome;
    }
    starter.note(&format!(
        "Windows' sound does not run. The setup came to: {outcome:?}"
    ));
    match outcome {
        Outcome::Stopped => Outcome::CutShort,
        _ => Outcome::SoundNotStarted,
    }
}

/// Whether a setup is at work now that the one of this job has ended: its beat
/// goes up. What one that was ended has left does not change.
fn another_works(starter: &mut dyn Starter) -> bool {
    let mut before = None;
    for _ in 0..LOOKS_FOR_A_BEAT {
        // No news is no change: the file is read in the middle of a write.
        if let Some(seen) = starter.progress() {
            if before.is_some_and(|before| before != seen) {
                return true;
            }
            before = Some(seen);
        }
        starter.pause();
    }
    false
}

fn work(starter: &mut dyn Starter, job: &Job, tell: &dyn Fn(Stage)) -> Outcome {
    let arguments = match arguments(job) {
        Ok(arguments) => arguments,
        Err(outcome) => return outcome,
    };
    tell(Stage::Asking);
    let process = match starter.start(&arguments) {
        Ok(process) => process,
        Err(error) => {
            starter.note(&format!("The setup was not started: {error}"));
            show_the_window(starter);
            return not_started(&error);
        }
    };
    tell(Stage::Preparing);
    show_the_window(starter);
    let mut began = false;
    let code = loop {
        match starter.wait() {
            Ok(Some(code)) => break code,
            Ok(None) => {}
            Err(error) => {
                starter.note(&format!("The setup cannot be waited for: {error}"));
                return Outcome::Stopped;
            }
        }
        // One that was ended may have left its file behind.
        if let Some(seen) = starter.progress()
            && seen.process == process
        {
            began |= seen.stage == Stage::PuttingBack;
            tell(seen.stage);
        }
    };
    starter.note(&format!("The setup ended with code {code:#x}"));
    let reach = match job {
        Job::Attach { .. } => starter.reach(),
        // Nothing to reach, as `Outcome::FINISHED` has it.
        Job::Remove | Job::StartSound => Reach::Every,
    };
    let outcome = match exit_code::outcome(code, reach) {
        // The effect is off, whatever else failed. In a terminal that is told
        // in the same way ([`text::in_the_first_terminal`]). One that never got to
        // work has looked at no microphone, and the backup is from before: its
        // failure is another one. From there on a removal takes seconds, because
        // it stops the sound, so the stage is not missed between two looks.
        Outcome::Failed if *job == Job::Remove && began && starter.record_is_kept() => {
            Outcome::RecordKept
        }
        outcome => outcome,
    };
    match outcome {
        Outcome::PlaceRefused => {
            let reason = starter.in_the_way();
            starter.note(reason.as_deref().unwrap_or(text::NOT_SEEN_IN_THE_WAY));
        }
        // Also what ends before there is a log to write to.
        Outcome::Failed | Outcome::Declined => starter.note(text::MAY_NOT_BE_LOGGED),
        _ => {}
    }
    outcome
}

/// Has the user see what goes on once Windows' question is gone. Windows gives
/// the front to whatever had it before the window, such as the folder it was
/// started from, and that would cover the progress and the result.
///
/// Also if the setup did not start: whether Windows had asked before it said why
/// is not told, and the user has pressed a button here either way.
///
/// It is looked twice, because Windows may only just be about to hand the front
/// on when it returns from the question. Nobody has gone to another window of
/// their own accord in the quarter of a second between.
///
/// A window that is not seen in front after that gets the sign in the taskbar,
/// whatever the reason: it ends by itself once the window is there. The log
/// tells a refusal from a window that only takes its time.
fn show_the_window(starter: &mut dyn Starter) {
    let mut brought = Brought::InFront;
    for again in [false, true] {
        if again {
            starter.pause();
        }
        let Some(sight) = starter.sight() else {
            return;
        };
        brought = match call(Occasion::Answered, sight) {
            Call::Nothing => Brought::InFront,
            Call::ComeToFront => starter.come_to_front(),
            Call::AskForAttention => return starter.ask_for_attention(),
        };
    }
    starter.note(match brought {
        Brought::InFront => return,
        Brought::NotSeenYet => text::NOT_SEEN_IN_FRONT_YET,
        Brought::Refused => text::FRONT_REFUSED,
    });
    starter.ask_for_attention();
}

/// Whether Windows' sound runs. If Windows does not say, the setup's word
/// stands.
fn sound_runs(starter: &mut dyn Starter) -> bool {
    for _ in 0..LOOKS {
        match starter.sound() {
            Ok(Sound::Changing) => starter.pause(),
            Ok(sound) => return sound == Sound::Runs,
            Err(error) => {
                starter.note(&format!("Windows does not say if sound runs: {error}"));
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;
    use crate::args::{self, Command};
    use crate::journal::tests::Scratch;
    use crate::registry::Value;
    use crate::registry::memory::MemoryRegistry;
    use deinklang_windows::Mode;

    const GUID: &str = "{6b4e9d1c-0001-4a5b-8c7d-112233445566}";
    const PROCESS: u32 = 4711;

    /// A Windows that plays a script.
    struct Script {
        /// The arguments the setup was started with.
        started: Option<Vec<String>>,
        /// The error of Windows that keeps it from starting.
        refused: Option<i32>,
        /// What the file says at each look; the setup ends after the last.
        progress: VecDeque<Option<Seen>>,
        /// The same once the setup has ended.
        left: VecDeque<Option<Seen>>,
        /// None if it cannot be waited for.
        code: Option<u32>,
        in_the_way: Option<String>,
        reach: Reach,
        record_is_kept: bool,
        /// At each look; the last one stays.
        sound: VecDeque<Option<Sound>>,
        pauses: u32,
        notes: Vec<String>,
        /// Where the window is at each look, and none after that.
        sight: VecDeque<Sight>,
        /// How often there was a pause before each look at it.
        looked_after: Vec<u32>,
        /// What Windows does when it is to come to the front.
        brought: Brought,
        /// How often it was asked to, and how often there was a sign in the
        /// taskbar.
        came: u32,
        signs: u32,
    }

    impl Script {
        fn ending_with(code: u32) -> Self {
            Self {
                started: None,
                refused: None,
                progress: VecDeque::new(),
                left: VecDeque::new(),
                code: Some(code),
                in_the_way: None,
                reach: Reach::NotEvery,
                record_is_kept: false,
                sound: [Some(Sound::Runs)].into(),
                pauses: 0,
                notes: Vec::new(),
                sight: VecDeque::new(),
                looked_after: Vec::new(),
                brought: Brought::InFront,
                came: 0,
                signs: 0,
            }
        }

        fn does(&mut self, job: &Job) -> (Outcome, Vec<Stage>) {
            let stages = RefCell::new(Vec::new());
            let outcome = run(self, job, &|stage| stages.borrow_mut().push(stage));
            (outcome, stages.into_inner())
        }
    }

    impl Starter for Script {
        fn start(&mut self, arguments: &[String]) -> io::Result<u32> {
            assert!(self.started.is_none(), "one question to the user");
            if let Some(code) = self.refused {
                return Err(io::Error::from_raw_os_error(code));
            }
            self.started = Some(arguments.to_vec());
            Ok(PROCESS)
        }

        fn sight(&mut self) -> Option<Sight> {
            self.looked_after.push(self.pauses);
            self.sight.pop_front()
        }

        fn come_to_front(&mut self) -> Brought {
            self.came += 1;
            self.brought
        }

        fn ask_for_attention(&mut self) {
            self.signs += 1;
        }

        fn wait(&mut self) -> io::Result<Option<u32>> {
            match self.code {
                None => Err(io::Error::other("no such process")),
                code if self.progress.is_empty() => Ok(code),
                _ => Ok(None),
            }
        }

        fn progress(&mut self) -> Option<Seen> {
            let next = self.progress.pop_front();
            next.or_else(|| self.left.pop_front()).flatten()
        }

        fn in_the_way(&mut self) -> Option<String> {
            self.in_the_way.clone()
        }

        fn reach(&mut self) -> Reach {
            self.reach
        }

        fn record_is_kept(&mut self) -> bool {
            self.record_is_kept
        }

        fn sound(&mut self) -> io::Result<Sound> {
            let now = if self.sound.len() > 1 {
                self.sound.pop_front().unwrap()
            } else {
                self.sound[0]
            };
            now.ok_or_else(|| io::Error::other("access denied"))
        }

        fn pause(&mut self) {
            self.pauses += 1;
        }

        fn note(&mut self, line: &str) {
            self.notes.push(line.to_owned());
        }
    }

    fn attach(microphone: Option<&str>) -> Job {
        Job::Attach {
            microphone: microphone.map(str::to_owned),
            consent: false,
        }
    }

    #[test]
    fn the_setup_reads_from_its_command_line_what_the_window_wants() {
        let id = format!("{{0.0.1.00000000}}.{GUID}");
        for consent in [false, true] {
            for microphone in [Some(id.clone()), None] {
                let job = Job::Attach {
                    microphone: microphone.clone(),
                    consent,
                };
                let read = args::parse(arguments(&job).unwrap()).unwrap();
                assert!(read.for_window && !read.relaunched);
                assert_eq!(
                    read.command,
                    Command::Install {
                        endpoint: microphone.map(|_| GUID.to_owned()),
                        allow_unsigned: consent,
                        mode: Some(Mode::Chain),
                        slot: None,
                        verify: true,
                        // Or it could end in `AlreadyThere`.
                        replace: true,
                        downgrade: false,
                        library: None,
                    }
                );
            }
        }
        for (job, command) in [
            (Job::Remove, Command::Uninstall),
            (Job::StartSound, Command::StartAudio),
        ] {
            let read = args::parse(arguments(&job).unwrap()).unwrap();
            assert_eq!((read.command, read.for_window), (command, true));
        }
    }

    #[test]
    fn a_name_that_is_no_identifier_never_gets_to_the_question() {
        for name in ["", "1", "Scarlett", "--library", "{x}.{y} --library z"] {
            let mut script = Script::ending_with(0);
            let (outcome, stages) = script.does(&attach(Some(name)));
            assert_eq!(outcome, Outcome::NoSuchMicrophone, "{name}");
            assert!(stages.is_empty() && script.started.is_none(), "{name}");
        }
    }

    #[test]
    fn the_stages_are_those_of_the_setup_that_was_started() {
        let seen = |process, stage| {
            Some(Seen {
                process,
                beat: 1,
                stage,
            })
        };
        let trying = Stage::Trying { n: 1, of: 4 };
        let mut script = Script::ending_with(0);
        script.progress = [
            // Left by one that was ended, before ours has written.
            seen(PROCESS + 1, Stage::PuttingBack),
            None,
            seen(PROCESS, trying),
            seen(PROCESS, Stage::Testing),
        ]
        .into();
        let (outcome, stages) = script.does(&attach(Some(GUID)));
        let expected = [Stage::Asking, Stage::Preparing, trying, Stage::Testing];
        assert_eq!(stages, expected);
        let (reach, tested) = (Reach::NotEvery, true);
        assert_eq!(outcome, Outcome::Done { reach, tested });
        assert_eq!(script.notes, ["The setup ended with code 0x0"]);
    }

    #[test]
    fn the_exit_code_says_what_came_of_it() {
        for (code, outcome) in [
            (3, Outcome::AlreadyThere),
            (4, Outcome::NothingLoaded { consent: false }),
            (15, Outcome::WentBack),
            // By the Task Manager, and by a crash.
            (1, Outcome::Stopped),
            (0xC000_0005, Outcome::Stopped),
        ] {
            let mut script = Script::ending_with(code);
            assert_eq!(script.does(&attach(None)).0, outcome);
        }
        // What the setup does not attach reaches nobody, and misses nobody.
        for job in [Job::Remove, Job::StartSound] {
            let mut script = Script::ending_with(0);
            assert_eq!(script.does(&job).0, Outcome::FINISHED);
        }
    }

    #[test]
    fn a_removal_that_keeps_the_backup_is_told_from_one_that_failed() {
        let any = Some("{0.0.1.00000000}.{6b4e9d1c-0001-4a5b-8c7d-112233445566}");
        let seen = |process, stage| {
            Some(Seen {
                process,
                beat: 1,
                stage,
            })
        };
        let at_work = [
            seen(PROCESS, Stage::Preparing),
            seen(PROCESS, Stage::PuttingBack),
        ];
        // It ended before it looked at a microphone, as if its lock could not
        // be had: the backup is there from the time before.
        let too_early = [
            seen(PROCESS + 1, Stage::PuttingBack),
            seen(PROCESS, Stage::Preparing),
        ];
        for (progress, code, kept, job, outcome) in [
            (at_work, 20, true, Job::Remove, Outcome::RecordKept),
            (at_work, 20, false, Job::Remove, Outcome::Failed),
            (too_early, 20, true, Job::Remove, Outcome::Failed),
            // Nobody knows how far that one came.
            (at_work, 1, true, Job::Remove, Outcome::Stopped),
            (at_work, 0, false, Job::Remove, Outcome::FINISHED),
            // What was to be attached is not, whatever is kept.
            (at_work, 20, true, attach(any), Outcome::Failed),
        ] {
            let mut script = Script::ending_with(code);
            script.progress = progress.into();
            script.record_is_kept = kept;
            assert_eq!(script.does(&job).0, outcome, "{code}, {kept}, {job:?}");
            let unlogged = script.notes.iter().any(|it| it == text::MAY_NOT_BE_LOGGED);
            assert_eq!(unlogged, outcome == Outcome::Failed, "{:?}", script.notes);
        }
    }

    #[test]
    fn only_smart_app_control_that_is_on_and_a_missing_setup_are_warned_of() {
        let scratch = Scratch::new();
        let program = scratch.0.join("deinklang-apo-setup.exe");
        let set_to = |value| {
            let values = [(names::SMART_APP_CONTROL, value)];
            MemoryRegistry::default().with(names::CODE_INTEGRITY, &values)
        };
        let on = set_to(Value::dword(1));
        assert_eq!(warning(&program, &on), Some(Warning::PartMissing));
        std::fs::write(&program, "").unwrap();
        assert_eq!(warning(&program, &on), Some(Warning::BlocksUnsigned));
        for nothing in [Value::dword(0), Value::dword(2), Value::string("1")] {
            assert_eq!(warning(&program, &set_to(nothing)), None);
        }
        assert_eq!(warning(&program, &MemoryRegistry::default()), None);
        // A folder of that name starts nothing.
        assert_eq!(warning(&scratch.0, &on), Some(Warning::PartMissing));
    }

    #[test]
    fn a_setup_that_is_not_started_changes_nothing_and_the_log_says_why() {
        for (code, outcome) in [
            (1223, Outcome::Declined),
            (2, Outcome::PartMissing),
            (3, Outcome::PartMissing),
            // A virus scanner, a rule of the administrator, Smart App Control.
            (225, Outcome::Blocked),
            (1260, Outcome::Blocked),
            (4551, Outcome::Blocked),
            (4556, Outcome::Blocked),
            // Access denied, which is no word on who denies it.
            (5, Outcome::NotStarted),
        ] {
            let mut script = Script::ending_with(0);
            script.refused = Some(code);
            let (came_to, stages) = script.does(&Job::Remove);
            assert_eq!((came_to, stages), (outcome, vec![Stage::Asking]));
            assert!(script.notes[0].starts_with("The setup was not started: "));
        }
    }

    /// Yes; No, or nobody answered; and what Windows says in place of a question,
    /// or after it.
    const ANSWERS: [Option<i32>; 3] = [None, Some(1223), Some(4551)];

    #[test]
    fn once_windows_has_asked_the_window_is_in_front_again() {
        use Brought::{NotSeenYet, Refused};
        use Sight::*;
        for refused in ANSWERS {
            for (sight, brought, came, signs) in [
                (vec![InFront, InFront], Brought::InFront, 0, 0),
                (vec![Behind, InFront], Brought::InFront, 1, 0),
                // The folder comes up a moment later, or once more.
                (vec![InFront, Behind], Brought::InFront, 1, 0),
                (vec![Behind, Behind], Brought::InFront, 2, 0),
                // It is not there: then the taskbar has to say it, once.
                (vec![Behind, Behind], Refused, 2, 1),
                (vec![Behind, Behind], NotSeenYet, 2, 1),
                // It was only slow, or somebody has clicked on it.
                (vec![Behind, InFront], Refused, 1, 0),
                (vec![Behind, InFront], NotSeenYet, 1, 0),
                // The user has put it away, and it stays there.
                (vec![Minimised, Minimised], Brought::InFront, 0, 1),
                // It was closed.
                (vec![], Brought::InFront, 0, 0),
            ] {
                let mut script = Script::ending_with(0);
                script.refused = refused;
                script.sight = sight.clone().into();
                script.brought = brought;
                script.does(&Job::Remove);
                let there = (script.came, script.signs);
                assert_eq!(there, (came, signs), "{refused:?} {sight:?} {brought:?}");
            }
        }
    }

    #[test]
    fn a_window_is_looked_for_again_only_after_a_moment() {
        use Sight::*;
        for refused in ANSWERS {
            for (sight, looked_after) in [
                // Whatever covers it may come up only then.
                (vec![InFront, InFront], vec![0, 1]),
                (vec![Behind, InFront], vec![0, 1]),
                // Nothing to wait for.
                (vec![Minimised], vec![0]),
                (vec![], vec![0]),
            ] {
                let mut script = Script::ending_with(0);
                script.refused = refused;
                script.sight = sight.clone().into();
                script.does(&Job::Remove);
                assert_eq!(script.looked_after, looked_after, "{refused:?} {sight:?}");
                assert_eq!(script.pauses, looked_after[looked_after.len() - 1]);
            }
        }
    }

    #[test]
    fn the_log_says_that_windows_refused_only_if_it_did() {
        for (brought, noted) in [
            (Brought::InFront, None),
            (Brought::NotSeenYet, Some(text::NOT_SEEN_IN_FRONT_YET)),
            (Brought::Refused, Some(text::FRONT_REFUSED)),
        ] {
            let mut script = Script::ending_with(0);
            script.sight = [Sight::Behind, Sight::Behind].into();
            script.brought = brought;
            script.does(&Job::Remove);
            let ended = "The setup ended with code 0x0";
            let expected: Vec<_> = noted.into_iter().chain([ended]).collect();
            assert_eq!(script.notes, expected);
        }
    }

    #[test]
    fn a_window_comes_to_the_front_once_and_not_while_the_setup_works() {
        let mut script = Script::ending_with(0);
        // Further looks would find it behind another window again.
        script.sight = [Sight::Behind, Sight::InFront, Sight::Behind].into();
        script.progress = vec![None; 20].into();
        script.does(&Job::Remove);
        assert_eq!((script.came, script.signs), (1, 0));
        assert_eq!(script.sight.len(), 1);
    }

    #[test]
    fn a_setup_that_cannot_be_watched_has_stopped_as_far_as_is_known() {
        let mut script = Script::ending_with(0);
        script.code = None;
        assert_eq!(script.does(&Job::Remove).0, Outcome::Stopped);
    }

    #[test]
    fn however_the_setup_ended_a_machine_without_sound_is_said_first() {
        for (code, outcome) in [
            (0, Outcome::SoundNotStarted),
            // Killed, which is said as well.
            (1, Outcome::CutShort),
            // It says so itself.
            (7, Outcome::SoundNotStarted),
        ] {
            let mut script = Script::ending_with(code);
            script.sound = [Some(Sound::Stopped)].into();
            assert_eq!(script.does(&Job::Remove).0, outcome);
            // What it came to is not lost, unless that says the same.
            let kept = script.notes.iter().any(|note| note.contains("came to"));
            assert_eq!(kept, code != 7, "{:?}", script.notes);
        }
        // Another one is at work and has stopped it.
        let mut busy = Script::ending_with(12);
        busy.sound = [Some(Sound::Stopped)].into();
        assert_eq!(busy.does(&Job::Remove).0, Outcome::AlreadyWorking);
    }

    #[test]
    fn why_the_setup_never_ran_is_said_also_on_a_machine_without_sound() {
        for (refused, outcome) in [
            (1223, Outcome::Declined),
            (2, Outcome::PartMissing),
            (4551, Outcome::Blocked),
            (5, Outcome::NotStarted),
        ] {
            for job in [Job::StartSound, Job::Remove, attach(None)] {
                let mut script = Script::ending_with(0);
                script.refused = Some(refused);
                script.sound = [Some(Sound::Stopped)].into();
                assert_eq!(script.does(&job).0, outcome, "{job:?}");
                // Nobody waits for a sound that nobody has stopped.
                assert_eq!(script.pauses, 0);
            }
        }
        // The setup itself finds that it lacks the rights, or a part.
        for (code, outcome) in [(18, Outcome::Declined), (11, Outcome::PartMissing)] {
            let mut script = Script::ending_with(code);
            script.sound = [Some(Sound::Stopped)].into();
            assert_eq!(script.does(&Job::StartSound).0, outcome);
        }
    }

    #[test]
    fn services_on_their_way_are_waited_for_but_not_for_ever() {
        for (then, outcome, more) in [
            (Sound::Runs, Outcome::Stopped, 0),
            (Sound::Stopped, Outcome::CutShort, LOOKS_FOR_A_BEAT),
        ] {
            let mut script = Script::ending_with(1);
            let changing = Some(Sound::Changing);
            script.sound = [changing, changing, Some(then)].into();
            assert_eq!(script.does(&Job::Remove).0, outcome);
            assert_eq!(script.pauses, 2 + more);
        }
        let mut stuck = Script::ending_with(1);
        stuck.sound = [Some(Sound::Changing)].into();
        assert_eq!(stuck.does(&Job::Remove).0, Outcome::CutShort);
        assert_eq!(stuck.pauses, 2 * LOOKS + LOOKS_FOR_A_BEAT);
    }

    #[test]
    fn sound_that_another_setup_has_stopped_is_not_said_to_be_missing() {
        let seen = |beat| {
            Some(Seen {
                process: PROCESS + 1,
                beat,
                stage: Stage::Testing,
            })
        };
        // One that has refused, which leaves the sound alone.
        let after_refusing = |left: &[Option<Seen>], sound: &[Sound]| {
            let mut script = Script::ending_with(10);
            script.sound = sound.iter().copied().map(Some).collect();
            script.left = left.to_vec().into();
            script.does(&Job::Remove).0
        };
        let working = [seen(7), None, seen(7), seen(8)];
        assert_eq!(
            after_refusing(&working, &[Sound::Stopped]),
            Outcome::NewerInstalled
        );
        // It was done before a second beat was seen.
        let done = [Sound::Stopped, Sound::Runs];
        assert_eq!(after_refusing(&[seen(7)], &done), Outcome::NewerInstalled);
        // Left by one that was ended.
        let left = [None, seen(7), None, seen(7)];
        assert_eq!(
            after_refusing(&left, &[Sound::Stopped]),
            Outcome::SoundNotStarted
        );
    }

    #[test]
    fn what_is_in_the_way_of_the_setup_is_in_the_log_of_the_window() {
        let foreign = "backup.toml belongs to somebody else";
        for (seen, noted) in [(Some(foreign), foreign), (None, text::NOT_SEEN_IN_THE_WAY)] {
            let mut script = Script::ending_with(9);
            script.in_the_way = seen.map(str::to_owned);
            assert_eq!(script.does(&attach(None)).0, Outcome::PlaceRefused);
            assert_eq!(script.notes[1..], [noted]);
        }
    }

    #[test]
    fn a_reason_the_setup_may_not_have_logged_comes_with_a_way_to_learn_it() {
        // Misused, without the rights, failed; and two that say it all.
        for (code, open) in [(2, true), (18, true), (20, true), (12, false), (0, false)] {
            let mut script = Script::ending_with(code);
            script.does(&Job::Remove);
            assert_eq!(
                script.notes.contains(&text::MAY_NOT_BE_LOGGED.to_owned()),
                open
            );
        }
    }

    #[test]
    fn if_windows_does_not_say_whether_sound_runs_the_setup_s_word_stands() {
        for (code, outcome) in [(0, Outcome::FINISHED), (7, Outcome::SoundNotStarted)] {
            let mut script = Script::ending_with(code);
            script.sound = [None].into();
            assert_eq!(script.does(&Job::Remove).0, outcome);
        }
    }
}
