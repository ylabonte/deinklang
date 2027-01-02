//! Setting a microphone up, going over to another one, repairing what is there,
//! starting the sound and removing it all again, as the window goes through it
//! with the user: which page of the dialog is on display, what it says and which
//! buttons it has. Nothing here draws, and what helps when is decided by the
//! table that [`offer`](deinklang_service::attach::offer) is.
//!
//! The first microphone is set up from a card that stands in place of the
//! controls. Everything else goes through one dialog, which asks first, then
//! shows how far the setup is, and then what came of it. While the setup works
//! the state of the microphone goes through all kinds of things; the dialog
//! does not follow it, so that nothing jumps.
//!
//! What came of a job and what is in place now are two things, and the pages
//! say them apart. The first is the word of the setup. The second is only ever
//! what the audio side sees, which lags behind by a moment: until it can have
//! seen the result, the page says that it is looking ([`LOOKS_AT_LEAST_S`]).
//!
//! Another microphone is chosen on a page of the dialog ([`Question::Move`]). What
//! is picked there is kept apart from the mark on the card, so that neither can be
//! taken for the other: nothing is picked in advance there, because the page is as
//! close to a job as the card is, and comes up over a microphone that works.

use deinklang_engine::InputDevice;
use deinklang_engine::identity::NAME;
use deinklang_service::attach::offer::{
    Ended, Errand, Offer, Remedy, Step, job, next, offer, once_more, tells_of_sound,
};
use deinklang_service::attach::{Attacher, Attaching, Job, Outcome, Reach, Stage, State, Warning};
use deinklang_service::proto::{AudioState, ProcessorTrouble, Trouble};
use deinklang_text::{Message, Texts};

use crate::explain;

/// How long a new page takes no press, in seconds. The second click of a double
/// click would otherwise press what has come up under the pointer, and that can
/// be the consent to something.
const TAKES_NO_PRESS_S: f64 = 0.6;

/// How long after a job what is in place is looked for, in seconds: at least
/// until the audio side has looked at the machine once more, which it does every
/// second, and at most until nobody would wait any longer.
const LOOKS_AT_LEAST_S: f64 = 2.0;
const LOOKS_AT_MOST_S: f64 = 8.0;

/// How often it is asked what speaks against setting up, in seconds.
const ASKS_EVERY_S: f64 = 2.0;

/// From when on the page says how long the setup has been at work, that this is
/// long, and what to do if it does not end. In seconds, from when Windows has
/// the user's permission.
const SAYS_HOW_LONG_S: f64 = 20.0;
const LATE_S: f64 = 60.0;
const VERY_LATE_S: f64 = 360.0;

/// How long the bar of a setup at work takes from one end to the other.
const ONE_WAY_S: f64 = 2.4;

/// The logs a user may be sent to: that of the setup, and the window's own.
const SETUP_LOG: &str = "setup.log";
const OWN_LOG: &str = "window.log";

/// What the user can press. Only the first two are on the card, the next two on
/// the banner, behind the gear and on the microphone's name in the top bar. The
/// first is on the page for another microphone as well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// A microphone of the list, by the name the system gives it.
    Pick(String),
    SetUp,
    Remedy(Remedy),
    Remove,
    /// Go on, on a page that asks.
    Confirm,
    /// Do without a signature. The only way to that consent.
    Allow,
    Step(Step),
    Close,
}

/// What is left to be done for a press by whoever has the rest of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// A job has begun, which takes the microphone.
    Begun,
    Calibrate,
    SetupFolder,
    OwnLog,
    SoundSettings,
    PrivacySettings,
}

/// What has happened by itself since the pass before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct News {
    /// A job of this window is over.
    pub ended: bool,
    /// A setup that this window has not begun is at work.
    pub another: bool,
}

/// How things stand around the dialog.
pub struct Around<'a> {
    pub texts: Texts,
    pub state: &'a AudioState,
    /// The microphone the effect is on, if that is known.
    pub processed: Option<&'a InputDevice>,
}

/// How much what a line says matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// To be thought of before going on.
    Careful,
    /// It keeps the voice from being processed.
    Wrong,
}

/// The microphones to choose one from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listed {
    pub there: Vec<InputDevice>,
    /// The chosen one, and the one a program gets that names none, by the names
    /// the system gives them.
    pub chosen: Option<String>,
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Words(String),
    /// What is going on right now.
    Stage(String),
    /// Something beside it, like how long it takes.
    Aside(String),
    Note(Tone, String),
    /// A bar that shows that something goes on, but not how far it is: nobody
    /// knows. How far the mark on it has come, 0..1.
    Moving(f32),
    /// How loud the microphone is.
    Level,
    Microphones(Listed),
}

pub struct Button {
    pub label: String,
    pub press: Press,
    /// Whether what it needs is there. What is missing can be seen on the page.
    pub enabled: bool,
}

/// A page of the dialog, ready to be drawn. The last of several buttons is what
/// the page is about.
pub struct View {
    /// Another number for every page: with a new one the keyboard is given to
    /// the first button.
    pub page: u64,
    pub title: String,
    pub lines: Vec<Line>,
    pub buttons: Vec<Button>,
}

/// What the dialog asks before a job. The card asks for the first set-up, and
/// starting the sound costs nothing: there is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Question {
    /// Which microphone it is to be from now on.
    Move,
    Update,
    Repair,
    Remove,
}

impl Question {
    const fn errand(self) -> Errand {
        match self {
            Self::Move => Errand::Move,
            Self::Update => Errand::Update,
            Self::Repair => Errand::Repair,
            Self::Remove => Errand::Remove,
        }
    }

    /// Whether there still is in `state` what it asks about. A state that is
    /// passing by says nothing on that.
    fn stands_in(self, state: &AudioState) -> bool {
        let offer = offer(state);
        let offered = match self {
            Self::Move => offer.moves,
            Self::Update => offer.remedy == Some(Remedy::Update),
            Self::Repair => offer.remedy == Some(Remedy::Repair),
            Self::Remove => offer.removes,
        };
        offered || unsettled(state)
    }
}

/// An errand with everything that is needed to do the same once more.
#[derive(Clone)]
struct Attempt {
    errand: Errand,
    /// The microphone it is about, if that is known: the one that was chosen, or
    /// for a repair the one the effect is on. The setup goes by its own record
    /// then, but if a repair takes everything back there is none any more.
    microphone: Option<InputDevice>,
    consent: bool,
}

impl Attempt {
    fn job(&self) -> Option<Job> {
        let chosen = self.microphone.as_ref().map(|it| it.id.as_str());
        job(self.errand, chosen, self.consent)
    }

    /// The same once more, in the `state` things are in now.
    fn again(&self, state: &AudioState) -> Self {
        Self {
            errand: once_more(self.errand, state),
            ..self.clone()
        }
    }

    /// What tells this attempt from others: two that try to do the same to the
    /// same microphone are alike, whatever was there before them.
    fn sort(&self) -> Option<Job> {
        let of_the_record = matches!(self.errand, Errand::Repair | Errand::Update);
        let named = Self {
            errand: if of_the_record {
                Errand::SetUp
            } else {
                self.errand
            },
            ..self.clone()
        };
        named.job().or_else(|| self.job())
    }
}

/// A job that is under way.
struct Working {
    attempt: Attempt,
    attaching: Box<dyn Attaching>,
    stage: Stage,
    /// When it began, and when Windows had the permission.
    begun: f64,
    since: Option<f64>,
    /// How things stood when it began.
    before: AudioState,
}

/// A job that is over.
struct Over {
    attempt: Attempt,
    ended: Ended,
    at: f64,
    /// Whether what is in place now has been looked at, or need not be.
    looked: bool,
    /// Whether the audio side can have seen the result.
    seen: bool,
}

enum Page {
    Ask(Question),
    Working(Working),
    /// Whether to do the same without a signature.
    Unsigned(Over),
    Over(Over),
}

/// Whether what is in place is to be looked at after a job: it may have changed,
/// or the user has to know. The others were refused before the first change, or
/// have not begun.
const fn looks(errand: Errand, outcome: Outcome) -> bool {
    match outcome {
        Outcome::Done { .. } => !matches!(errand, Errand::Remove),
        Outcome::AlreadyThere
        | Outcome::NothingLoaded { .. }
        | Outcome::ShutsOut
        | Outcome::OutOfTime { .. }
        | Outcome::WentBack
        | Outcome::MicrophoneUnavailable
        | Outcome::UndoIncomplete
        | Outcome::Unreadable
        | Outcome::Stopped
        | Outcome::Failed => true,
        Outcome::Declined
        | Outcome::MicrophoneDenied
        | Outcome::NoSuchMicrophone
        // The sound comes first, and what is there cannot be judged without.
        | Outcome::SoundNotStarted
        | Outcome::CutShort
        | Outcome::AlreadyWorking
        | Outcome::NewerInstalled
        | Outcome::PartMissing
        | Outcome::Blocked
        | Outcome::NotStarted
        | Outcome::PlaceRefused => false,
    }
}

/// Whether a repair that ended like this has done what it can, by the word of
/// the setup itself. It may well help the next time if the microphone could not
/// be tried, if the record could not be read, so that nothing was begun, or if
/// something ended the setup before it was done.
const fn has_tried(outcome: Outcome) -> bool {
    let cut_short = matches!(
        outcome,
        Outcome::MicrophoneUnavailable | Outcome::Unreadable | Outcome::Stopped
    );
    looks(Errand::Repair, outcome) && !cut_short
}

/// Whether Windows does not run the effect, be it that it has switched the
/// effects of the microphone off by then. It does that by itself after some ten
/// failures, so the one state turns into the other while nothing has changed for
/// the user, and a repair in vain uses up the failures with its own tests.
const fn does_not_run(state: &AudioState) -> bool {
    use ProcessorTrouble::{NotRunning, SwitchedOff};
    matches!(
        state,
        AudioState::Failed(Trouble::Processor(NotRunning | SwitchedOff))
    )
}

/// Whether the same is wrong in both states, as far as a repair goes.
fn alike(one: &AudioState, other: &AudioState) -> bool {
    one == other || does_not_run(one) && does_not_run(other)
}

/// What an update or a repair would be for in `state`, if `known` was it until
/// then. It is also what is wrong again once the setup has put back what there
/// was before.
///
/// A job that came to nothing can leave another state behind: the microphone is
/// unplugged, the sound is off, or it looks well because nothing has recorded
/// for long enough to tell that Windows does not run the effect. None of that
/// says that the trouble is over, and whoever tries again still does so for its
/// sake. Nor does a replacement that was broken off: what it would put back is
/// what it was to replace, which is another version unless more is known.
fn wrong_in(state: &AudioState, known: Option<ProcessorTrouble>) -> Option<ProcessorTrouble> {
    use ProcessorTrouble::{HalfReplaced, NotRunning, Outdated};
    match state {
        state if does_not_run(state) => Some(NotRunning),
        AudioState::Failed(Trouble::Processor(Outdated)) => Some(Outdated),
        AudioState::Failed(Trouble::Processor(HalfReplaced)) => known.or(Some(Outdated)),
        AudioState::Running | AudioState::NotAttached => None,
        _ => known,
    }
}

/// Whether the effects of the microphone are seen to be switched off. Other
/// states go before that one, and say nothing about it.
fn switched_off(state: &AudioState) -> bool {
    *state == AudioState::Failed(ProcessorTrouble::SwitchedOff.into())
}

/// Whether something of an installation is there that has to be finished or
/// taken off.
fn half_done(state: &AudioState) -> bool {
    [ProcessorTrouble::Incomplete, ProcessorTrouble::HalfReplaced]
        .into_iter()
        .any(|trouble| *state == AudioState::Failed(trouble.into()))
}

/// Whether what is seen in this state is not to be relied on: it will be
/// another one in a moment.
const fn unsettled(state: &AudioState) -> bool {
    matches!(state, AudioState::Connecting | AudioState::SettingUp(_))
}

/// Whether the microphone is processed as it should be.
const fn in_order(state: &AudioState) -> bool {
    matches!(state, AudioState::Ready | AudioState::Running)
}

/// Whether enough time has gone by at `now` for the result of a job that ended
/// at `at` to be seen in `state`.
fn seen_by(now: f64, at: f64, state: &AudioState) -> bool {
    let since = now - at;
    since >= LOOKS_AT_MOST_S || (since >= LOOKS_AT_LEAST_S && !unsettled(state))
}

/// Everything about setting up that the window keeps in mind.
pub struct SettingUp {
    attacher: Box<dyn Attacher>,
    /// Whether there is a folder with the window's own log to show.
    own_log: bool,
    page: Option<Page>,
    /// The number of the page, and its buttons as they were last on display.
    number: u64,
    shown: Vec<Press>,
    /// Whether the page was last about effects that are switched off: a repair
    /// then does more, with the same buttons.
    shown_off: bool,
    /// Since when what can be pressed, and what that would do, has been the same.
    fresh_since: f64,
    microphones: Vec<InputDevice>,
    default: Option<String>,
    /// The microphone that is marked on the card, which need not be plugged in
    /// any more, and whether it stays marked whatever becomes the default.
    marked: Option<String>,
    pinned: bool,
    /// The microphone the user has picked on the page for another one. It need
    /// not be plugged in any more either, and a page that comes up has none.
    picked: Option<String>,
    warning: Option<Warning>,
    asked_at: Option<f64>,
    /// The job before, and what came of it.
    last: Option<(Job, Outcome)>,
    /// What was wrong with the effect when no job of this window was under way
    /// ([`wrong_in`]).
    wrong: Option<ProcessorTrouble>,
    /// How things stood before a repair that is over, and since when it is.
    repaired: Option<(AudioState, f64)>,
    /// What a repair or an update has not changed, until another one has, or the
    /// effect works. Only this window knows: one that is started anew offers the
    /// job once more, which goes with the advice to restart the computer.
    in_vain: Option<AudioState>,
    /// Since when a setup that this window has not begun is at work.
    another_since: Option<f64>,
    /// Until when the audio side may still speak of one of this window's own.
    own_until: f64,
}

impl SettingUp {
    pub fn new(attacher: Box<dyn Attacher>) -> Self {
        Self {
            attacher,
            own_log: false,
            page: None,
            number: 0,
            shown: Vec::new(),
            shown_off: false,
            fresh_since: f64::NEG_INFINITY,
            microphones: Vec::new(),
            default: None,
            marked: None,
            pinned: false,
            picked: None,
            warning: None,
            asked_at: None,
            last: None,
            wrong: None,
            repaired: None,
            in_vain: None,
            another_since: None,
            own_until: f64::NEG_INFINITY,
        }
    }

    // --- The card ---------------------------------------------------------

    /// Takes in which microphones there are, and which of them a program gets
    /// that names none.
    ///
    /// That one is marked until the user marks another. If the marked one is
    /// unplugged, none is until it is back or the user marks one: whoever
    /// presses the button a moment later must not set up another than they have
    /// seen there. For the same reason a mark that has moved by itself counts as
    /// new at `now`, and what is new takes no press at first.
    pub fn take_inputs(&mut self, microphones: &[InputDevice], default: Option<String>, now: f64) {
        let known = |it: &Self| [it.chosen(), it.picked(None)].map(|it| it.map(|it| it.id.clone()));
        let before = known(self);
        self.mark(microphones, default);
        if before != known(self) {
            self.fresh_since = now;
        }
    }

    fn mark(&mut self, microphones: &[InputDevice], default: Option<String>) {
        self.microphones = microphones.to_vec();
        self.default = default;
        let there = |id: &String| microphones.iter().any(|it| it.id == *id);
        // Another one can be the default from then on, also once it is back.
        self.pinned |= self.marked.is_some() && self.chosen().is_none();
        if self.pinned {
            return;
        }
        let only = match microphones {
            [only] => Some(only.id.clone()),
            _ => None,
        };
        let default = self.default.clone().filter(there);
        self.marked = default.or(self.marked.take()).or(only);
    }

    pub fn microphones(&self) -> &[InputDevice] {
        &self.microphones
    }

    /// The one a program gets that names none.
    pub fn default(&self) -> Option<&str> {
        self.default.as_deref()
    }

    /// The microphone that would be set up.
    pub fn chosen(&self) -> Option<&InputDevice> {
        let marked = self.marked.as_ref()?;
        self.microphones.iter().find(|it| it.id == *marked)
    }

    /// The microphone to go over to, if the user has picked one that is there.
    /// None takes its place once it is unplugged, and if the effect has got there
    /// in another way it is no other one any more.
    fn picked(&self, processed: Option<&InputDevice>) -> Option<&InputDevice> {
        let picked = self.picked.as_ref()?;
        self.others(processed).find(|it| it.id == *picked)
    }

    /// The microphones there are besides the one the effect is on. If that is
    /// not known, they are all there.
    fn others(&self, processed: Option<&InputDevice>) -> impl Iterator<Item = &InputDevice> {
        // The setup does not go by the case of an identifier either.
        let current = processed.map(|it| it.id.clone());
        let differs = move |id: &str| {
            !current
                .as_ref()
                .is_some_and(|it| it.eq_ignore_ascii_case(id))
        };
        self.microphones.iter().filter(move |it| differs(&it.id))
    }

    /// Whether the page is on display on which another microphone is picked.
    pub fn is_choosing(&self) -> bool {
        matches!(self.page, Some(Page::Ask(Question::Move)))
    }

    pub fn warning(&self) -> Option<Warning> {
        self.warning
    }

    // --- What the rest of the window goes by ------------------------------

    /// The title of the page while a job of this window is under way.
    pub fn working(&self) -> Option<Message<'static>> {
        match &self.page {
            Some(Page::Working(working)) => Some(title_of(working.attempt.errand)),
            _ => None,
        }
    }

    /// Whether any setup is at work, as far as this window knows.
    pub fn is_at_work(&self) -> bool {
        self.working().is_some() || self.another_since.is_some()
    }

    /// Whether the page changes by itself, also if nobody does anything.
    pub fn moves(&self) -> bool {
        let looking = match &self.page {
            Some(Page::Over(over)) => !over.looked,
            _ => false,
        };
        self.is_at_work() || looking
    }

    /// Whether there is something to look after for as long as this lasts: a
    /// page that moves or says that there is no sound, which may just have come
    /// back, or what a repair has come to, also once its page is closed.
    pub fn is_awaited(&self) -> bool {
        let sound = match &self.page {
            Some(Page::Over(over)) => !over.seen && over.ended.lacks_sound(),
            _ => false,
        };
        self.moves() || sound || self.repaired.is_some()
    }

    /// What to offer in `state`, with what has turned out to be in vain, and
    /// only what can be shown.
    pub fn offer(&self, state: &AudioState) -> Offer {
        let mut offer = offer(state);
        if self.is_in_vain(state) {
            offer = offer.in_vain();
        }
        // Without a folder the button would do nothing.
        offer
            .remedy
            .take_if(|remedy| *remedy == Remedy::Folder && self.folder().is_none());
        offer
    }

    pub fn is_in_vain(&self, state: &AudioState) -> bool {
        self.in_vain.as_ref().is_some_and(|it| alike(it, state))
    }

    pub fn folder(&self) -> Option<std::path::PathBuf> {
        self.attacher.folder()
    }

    // --- What happens -----------------------------------------------------

    /// Looks after the job and the page at `now` seconds on the window's clock,
    /// also while nobody sees the window. `runs` is whether the effect has just
    /// processed audio, whoever records: the state only tells of other programs.
    pub fn pass(&mut self, now: f64, state: &AudioState, runs: bool, own_log: bool) -> News {
        let mut news = News::default();
        self.own_log = own_log;
        self.ask_what_speaks_against_it(now, state);
        // While the setup works the state goes through all kinds of things.
        if self.working().is_none() {
            self.wrong = wrong_in(state, self.wrong.take());
        }
        match self.page.take() {
            Some(Page::Working(mut working)) => match working.attaching.state() {
                State::Working(stage) => {
                    working.stage = stage;
                    if stage != Stage::Asking {
                        working.since.get_or_insert(now);
                    }
                    self.page = Some(Page::Working(working));
                }
                State::Over(outcome) => {
                    self.end(working, outcome, now);
                    news.ended = true;
                }
            },
            page => self.page = page,
        }
        if let Some(Page::Over(over)) = &mut self.page {
            let seen = seen_by(now, over.at, state);
            over.looked |= seen;
            let first = seen && !over.seen;
            over.seen |= seen;
            // The setup has done with a removal also if its record could not be
            // deleted. The banner then speaks of an installation that is not
            // finished, and what helps is to remove it once more.
            let removed = over.ended.errand == Errand::Remove
                && matches!(over.ended.outcome, Outcome::Done { .. });
            if first && removed && half_done(state) {
                over.ended.outcome = Outcome::Failed;
            }
            // The sound can come back by itself, or because of a setup that was
            // ended before it could say so. That stays known: what comes after
            // it is another matter.
            if over.seen && over.ended.lacks_sound() && tells_of_sound(state) {
                over.ended = over.ended.with_sound();
            }
        }
        // What was asked about can be gone, by the work of somebody else.
        if let Some(Page::Ask(question)) = &self.page
            && !question.stands_in(state)
        {
            self.turn_to(None);
        }
        if let Some((before, _)) = self
            .repaired
            .take_if(|(_, at)| seen_by(now, *at, state))
            .filter(|_| !unsettled(state))
        {
            self.in_vain = alike(&before, state).then_some(before);
        }
        // While nothing records nobody can tell whether Windows runs the effect. It
        // is enough to minimise the window to get there. If it is seen to run in
        // the window's own recording, what goes wrong later is another trouble: the
        // user may then have switched the effects off.
        let proves_nothing =
            *state == AudioState::Ready && !runs && self.in_vain.as_ref().is_some_and(does_not_run);
        if (in_order(state) && !proves_nothing) || *state == AudioState::NotAttached {
            self.in_vain = None;
        }

        // Whoever began it, this window can only watch. What it asks would come
        // to nothing. What came of a job of its own stays to be read, unless it
        // is that the other setup was in the way: that one's page says more.
        let own = match &self.page {
            Some(Page::Working(_)) => true,
            Some(Page::Over(over)) => over.ended.outcome != Outcome::AlreadyWorking,
            Some(Page::Ask(_) | Page::Unsigned(_)) | None => false,
        };
        if matches!(state, AudioState::SettingUp(_)) && !own && now >= self.own_until {
            if self.another_since.is_none() {
                self.another_since = Some(now);
                news.another = true;
                self.turn_to(None);
            }
        } else if self.another_since.take().is_some() {
            // What was behind its page comes up under the pointer.
            self.fresh_since = now;
        }

        self.show_buttons(now, state);
        news
    }

    fn show_buttons(&mut self, now: f64, state: &AudioState) {
        let buttons = self.buttons(state);
        let off = matches!(self.page, Some(Page::Ask(Question::Repair))) && switched_off(state);
        if buttons != self.shown || off != self.shown_off {
            self.shown = buttons;
            self.shown_off = off;
            self.fresh_since = now;
        }
    }

    /// Asks at once when the card or the dialog comes up, and then from time to
    /// time: the user may do something about it.
    fn ask_what_speaks_against_it(&mut self, now: f64, state: &AudioState) {
        if self.page.is_none() && *state != AudioState::NotAttached {
            self.asked_at = None;
        } else if self.asked_at.is_none_or(|at| now - at >= ASKS_EVERY_S) {
            self.asked_at = Some(now);
            self.warning = self.attacher.warning();
        }
    }

    /// The buttons of the page are new as soon as they are known
    /// ([`Self::show_buttons`]). What was picked goes with the page it was picked
    /// on.
    fn turn_to(&mut self, page: Option<Page>) {
        self.page = page;
        self.picked = None;
        self.number += 1;
    }

    fn end(&mut self, working: Working, outcome: Outcome, now: f64) {
        let Working {
            attempt, before, ..
        } = working;
        let errand = attempt.errand;
        // Whoever says no twice has not found out anything about the setup.
        let mut repeated = false;
        if outcome != Outcome::Declined
            && let Some(sort) = attempt.sort()
        {
            let this = (sort, outcome);
            repeated = self.last.as_ref() == Some(&this);
            self.last = Some(this);
        }
        if matches!(errand, Errand::Repair | Errand::Update) && has_tried(outcome) {
            // By the word of the setup what was wrong is back. The state says so
            // only later, or not at all for now, and a button that comes back with
            // the next recording would stop all sound each time for nothing.
            //
            // This outcome also stands for a search that was given up because it
            // took too long. The slot that worked before was tried first then, so
            // what was most likely to help was not left out.
            let back = self.wrong.clone().filter(|_| outcome == Outcome::WentBack);
            match back {
                Some(wrong) => self.in_vain = Some(AudioState::Failed(wrong.into())),
                None => self.repaired = Some((before, now)),
            }
            // What is wrong after one that is done is another matter.
            self.wrong
                .take_if(|_| matches!(outcome, Outcome::Done { .. }));
        }
        // All of that was about the microphone that was left.
        if errand == Errand::Move && matches!(outcome, Outcome::Done { .. }) {
            self.wrong = None;
            self.repaired = None;
            self.in_vain = None;
        }
        // The one that was in the way is still at work, and this window goes on
        // with it. One that never ran leaves nothing behind to be taken for
        // somebody else's.
        if outcome != Outcome::AlreadyWorking && !outcome.never_ran() {
            self.own_until = now + LOOKS_AT_MOST_S;
        }
        let ended = Ended {
            errand,
            outcome,
            repeated,
        };
        let over = Over {
            attempt,
            ended,
            at: now,
            looked: !looks(errand, outcome),
            seen: false,
        };
        self.turn_to(Some(Page::Over(over)));
    }

    fn begin(&mut self, attempt: Attempt, now: f64, state: &AudioState) -> Option<Act> {
        let Some(job) = attempt.job() else {
            // Nobody knows which microphone it is about any more: the user has to
            // say.
            self.turn_to(None);
            return None;
        };
        let attaching = self.attacher.begin(job);
        let working = Working {
            attempt,
            attaching,
            stage: Stage::Asking,
            begun: now,
            since: None,
            before: state.clone(),
        };
        self.turn_to(Some(Page::Working(working)));
        Some(Act::Begun)
    }

    /// Does what a press asks for, and says what is left to be done. A press
    /// that comes too soon after what is pressed has come up does nothing, and
    /// neither does one of something that is not there. `processed` is the
    /// microphone the effect is on, if that is known.
    pub fn press(
        &mut self,
        press: Press,
        now: f64,
        state: &AudioState,
        processed: Option<&InputDevice>,
    ) -> Option<Act> {
        // Marking another one can be undone as quickly.
        let harmless = matches!(press, Press::Pick(_));
        let too_soon = now - self.fresh_since < TAKES_NO_PRESS_S;
        if self.is_at_work() || (too_soon && !harmless) {
            return None;
        }
        let of_the_page = matches!(
            press,
            Press::Confirm | Press::Allow | Press::Step(_) | Press::Close
        );
        // The card has a list as well, and is no page.
        let of_the_list = harmless && self.is_choosing();
        let there = of_the_list || !of_the_page || self.shown.contains(&press);
        if (of_the_page || of_the_list) != self.page.is_some() || !there {
            return None;
        }
        let act = self.carry_out(press, now, state, processed);
        // The page can be drawn before the next pass.
        self.show_buttons(now, state);
        act
    }

    fn carry_out(
        &mut self,
        press: Press,
        now: f64,
        state: &AudioState,
        processed: Option<&InputDevice>,
    ) -> Option<Act> {
        let first = |errand| Attempt {
            errand,
            microphone: processed.cloned(),
            consent: false,
        };
        match press {
            Press::Pick(id) if self.is_choosing() => {
                self.picked = Some(id);
                None
            }
            Press::Pick(id) => {
                self.marked = Some(id);
                self.pinned = true;
                None
            }
            Press::SetUp => {
                let microphone = Some(self.chosen()?.clone());
                let attempt = Attempt {
                    microphone,
                    ..first(Errand::SetUp)
                };
                self.begin(attempt, now, state)
            }
            Press::Remove => {
                self.turn_to(Some(Page::Ask(Question::Remove)));
                None
            }
            // The page says what: consent comes from its own page only.
            Press::Confirm | Press::Allow | Press::Step(Step::Again) => {
                let attempt = match &self.page {
                    // Any other is about the microphone the effect is on.
                    Some(Page::Ask(Question::Move)) => Attempt {
                        microphone: Some(self.picked(processed)?.clone()),
                        ..first(Errand::Move)
                    },
                    Some(Page::Ask(question)) => first(question.errand()),
                    Some(Page::Unsigned(over)) => Attempt {
                        consent: true,
                        ..over.attempt.again(state)
                    },
                    Some(Page::Over(over)) => over.attempt.again(state),
                    Some(Page::Working(_)) | None => return None,
                };
                self.begin(attempt, now, state)
            }
            Press::Close => {
                self.turn_to(None);
                None
            }
            Press::Step(Step::Choose) => self.choose(state),
            Press::Step(Step::Unsigned) => {
                let page = match self.page.take() {
                    Some(Page::Over(over)) => Some(Page::Unsigned(over)),
                    page => page,
                };
                self.turn_to(page);
                None
            }
            Press::Step(Step::Calibrate) => {
                self.turn_to(None);
                Some(Act::Calibrate)
            }
            Press::Step(Step::OwnLog) => Some(Act::OwnLog),
            Press::Step(Step::Remedy(remedy)) | Press::Remedy(remedy) => match remedy {
                Remedy::Repair => {
                    self.turn_to(Some(Page::Ask(Question::Repair)));
                    None
                }
                Remedy::Update => {
                    self.turn_to(Some(Page::Ask(Question::Update)));
                    None
                }
                Remedy::StartSound => self.begin(first(Errand::StartSound), now, state),
                Remedy::SoundSettings => Some(Act::SoundSettings),
                Remedy::PrivacySettings => Some(Act::PrivacySettings),
                Remedy::Folder => Some(Act::SetupFolder),
                // That is what the card is for.
                Remedy::SetUp => {
                    self.turn_to(None);
                    None
                }
                Remedy::Choose => self.choose(state),
            },
        }
    }

    /// Turns to where a microphone is chosen: the card as long as none is set up,
    /// and a page of the dialog after that.
    fn choose(&mut self, state: &AudioState) -> Option<Act> {
        let set_up = *state != AudioState::NotAttached;
        self.turn_to(set_up.then_some(Page::Ask(Question::Move)));
        None
    }

    // --- The page ---------------------------------------------------------

    /// What helps after a job, as far as it is known what is in place.
    fn steps(&self, over: &Over, state: &AudioState) -> Vec<Step> {
        if !over.looked {
            return Vec::new();
        }
        let folder = Step::Remedy(Remedy::Folder);
        let mut steps = next(&over.ended, state, self.warning);
        let unnamed = over.attempt.again(state).job().is_none();
        for step in &mut steps {
            // The banner would say so as well.
            if let Step::Remedy(Remedy::Repair | Remedy::Update) = step
                && self.is_in_vain(state)
            {
                *step = folder;
            }
            if unnamed && matches!(step, Step::Again | Step::Unsigned) {
                *step = Step::Choose;
            }
        }
        steps.dedup();
        steps.retain(|step| match step {
            Step::OwnLog => self.own_log,
            step if *step == folder => self.attacher.folder().is_some(),
            _ => true,
        });
        steps
    }

    /// What can be pressed on the page. Nothing can while a setup works: it
    /// cannot be stopped half-way.
    fn buttons(&self, state: &AudioState) -> Vec<Press> {
        match &self.page {
            None | Some(Page::Working(_)) => Vec::new(),
            // The effects may be off on purpose, or another entry than theirs is
            // chosen in Windows' list, which a repair does not change. So the
            // page has both ways.
            Some(Page::Ask(Question::Repair)) if does_not_run(state) => vec![
                Press::Close,
                Press::Step(Step::Remedy(Remedy::SoundSettings)),
                Press::Confirm,
            ],
            Some(Page::Ask(_)) => vec![Press::Close, Press::Confirm],
            Some(Page::Unsigned(_)) => vec![Press::Close, Press::Allow],
            Some(Page::Over(over)) => {
                let steps = self.steps(over, state).into_iter();
                let mut buttons = vec![Press::Close];
                buttons.extend(steps.map(Press::Step));
                buttons
            }
        }
    }

    /// What the button for a press says.
    pub fn label(&self, press: &Press) -> Message<'static> {
        match press {
            Press::Close => match &self.page {
                Some(Page::Ask(_) | Page::Unsigned(_)) => Message::Cancel,
                _ if self.shown.contains(&Press::Step(Step::Calibrate)) => Message::Later,
                _ => Message::Close,
            },
            Press::Confirm => match &self.page {
                Some(Page::Ask(Question::Remove)) => Message::Remove,
                Some(Page::Ask(Question::Update)) => Message::Update,
                Some(Page::Ask(Question::Move)) => Message::SetUpStart,
                _ => Message::Repair,
            },
            Press::Allow => Message::UnsignedAllow,
            Press::Remove => Message::RemoveFromMicrophone,
            Press::SetUp | Press::Pick(_) => Message::SetUpStart,
            Press::Remedy(remedy) | Press::Step(Step::Remedy(remedy)) => label_of(*remedy),
            Press::Step(Step::Again) => Message::TryAgain,
            Press::Step(Step::Unsigned) => Message::UnsignedEffects,
            Press::Step(Step::Choose) => label_of(Remedy::Choose),
            Press::Step(Step::Calibrate) => Message::Calibrate,
            Press::Step(Step::OwnLog) => Message::OpenLogFolder,
        }
    }

    /// The page to be drawn, if there is one.
    pub fn view(&self, now: f64, around: &Around<'_>) -> Option<View> {
        let texts = around.texts;
        let (title, lines) = match (&self.page, self.another_since, around.state) {
            (Some(Page::Ask(question)), ..) => {
                ask(*question, || self.other_microphones(around), around)
            }
            (Some(Page::Unsigned(over)), ..) => ask_for_consent(over, around),
            (Some(Page::Over(over)), ..) => self.what_came_of_it(over, now, around),
            (Some(Page::Working(working)), ..) => {
                let title = texts.say(title_of(working.attempt.errand));
                let since = working.since.map(|since| now - since);
                let errand = Some(working.attempt.errand);
                let mut lines = Vec::new();
                let attempt = &working.attempt;
                if let Some(microphone) = attempt
                    .microphone
                    .as_ref()
                    .filter(|_| attaches(attempt.errand))
                {
                    let microphone = &explain::processed(texts, Some(microphone));
                    lines.push(Line::Words(
                        texts.say(Message::WorkingOnMicrophone { microphone }),
                    ));
                }
                lines.extend(line_of(working.stage, errand).map(|it| Line::Stage(texts.say(it))));
                lines.push(moving(now - working.begun));
                lines.extend(while_it_works(texts, errand, since));
                (title, lines)
            }
            (None, Some(since), AudioState::SettingUp(stage)) => {
                let mut lines = Vec::new();
                lines.extend(line_of(*stage, None).map(|it| Line::Stage(texts.say(it))));
                lines.push(moving(now - since));
                lines.extend(while_it_works(texts, None, Some(now - since)));
                (texts.say(Message::WorkingForeign), lines)
            }
            (None, ..) => return None,
        };
        let waits_for_nothing = !self.is_choosing() || self.picked(around.processed).is_some();
        let buttons = self.shown.iter().map(|press| Button {
            label: texts.say(self.label(press)),
            press: press.clone(),
            enabled: *press != Press::Confirm || waits_for_nothing,
        });
        Some(View {
            page: self.number,
            title,
            lines,
            buttons: buttons.collect(),
        })
    }

    /// What there is to choose from on the page for another microphone.
    fn other_microphones(&self, around: &Around<'_>) -> Line {
        let there: Vec<InputDevice> = self.others(around.processed).cloned().collect();
        if there.is_empty() {
            return Line::Note(Tone::Careful, around.texts.say(Message::MoveNoOther));
        }
        Line::Microphones(Listed {
            there,
            chosen: self.picked(around.processed).map(|it| it.id.clone()),
            default: self.default.clone(),
        })
    }

    fn what_came_of_it(&self, over: &Over, now: f64, around: &Around<'_>) -> (String, Vec<Line>) {
        let Around { texts, state, .. } = *around;
        let say = |message: Message<'_>| texts.say(message);
        let Ended {
            errand,
            outcome,
            repeated,
        } = over.ended;
        let named = over.attempt.microphone.as_ref().or(around.processed);
        let microphone = &explain::processed(texts, named);
        let attaches = attaches(errand);
        let done = matches!(outcome, Outcome::Done { .. } | Outcome::AlreadyThere);
        if done && !over.looked {
            // Nothing is claimed before it was seen.
            let looking = Line::Stage(say(Message::NowLooking));
            let lines = vec![looking, moving(now - over.at)];
            return (say(title_of(errand)), lines);
        }
        let in_order = in_order(state);
        let silent = *state == AudioState::Failed(ProcessorTrouble::SoundOff.into());
        // A setup that was ended may have been done with the removal by then.
        let ended_early = matches!(outcome, Outcome::Stopped | Outcome::Failed);
        let title = match (errand, outcome) {
            (_, Outcome::SoundNotStarted) => Message::OverNoSound,
            (Errand::StartSound, Outcome::CutShort) => Message::OverNoSound,
            // What was asked for comes first. The sound that is off is said
            // below, and has the button.
            (Errand::Remove, Outcome::CutShort) => Message::OverRemovalCutShort,
            (_, Outcome::CutShort) => Message::OverSetUpCutShort,
            (Errand::Remove | Errand::StartSound, _) if ended_early && !over.looked => {
                title_of(errand)
            }
            // The sound ran when that setup had ended, or Windows did not say.
            // Unless the state knows better, that is no reason to deny it.
            (Errand::StartSound, _) if ended_early && !silent => title_of(errand),
            (Errand::Remove, _) if ended_early && *state == AudioState::NotAttached => {
                Message::OverRemoved { name: NAME }
            }
            (Errand::Remove, _) if done => Message::OverRemoved { name: NAME },
            (Errand::StartSound, _) if done && !silent => Message::OverSound,
            (Errand::StartSound, _) => Message::OverNoSound,
            _ if done && (in_order || unsettled(state)) => Message::OverSetUp { microphone },
            _ if done => Message::OverSetUpBut,
            (Errand::Remove, _) => Message::OverNotRemoved,
            _ => Message::OverNotSetUp,
        };

        let stuck = over.looked && half_done(state);
        let words = |message: Message<'_>| Line::Words(say(message));
        let mut lines = Vec::new();
        match outcome {
            Outcome::Done { tested: false, .. } => {
                lines.push(words(Message::OverNotTested { microphone }));
            }
            Outcome::Done { .. } if errand == Errand::Remove => {
                lines.push(words(Message::OverRemovedAbout));
            }
            Outcome::Done { reach, .. } if attaches && in_order => {
                let first = matches!(errand, Errand::SetUp | Errand::Move);
                if first {
                    lines.push(words(Message::OverSaySomething { name: NAME }));
                    lines.push(Line::Level);
                }
                if reach == Reach::NotEvery {
                    lines.push(words(Message::InPlaceNotForAll { microphone }));
                }
                if first {
                    lines.push(words(Message::OverCalibrate { name: NAME }));
                    lines.push(words(match errand {
                        // The voice chat is still on the one before.
                        Errand::Move => Message::OverMovedCall { microphone },
                        _ => Message::OverBackToTheCall,
                    }));
                } else {
                    lines.push(words(match errand {
                        // It may have been a move that it has finished.
                        Errand::Repair => Message::OverRepairedCall { microphone },
                        _ => Message::OverBackToTheCallNow,
                    }));
                }
            }
            Outcome::Done { .. } => {}
            other => lines.push(words(cause(errand, other, repeated, stuck))),
        }
        if outcome == Outcome::CutShort {
            lines.push(words(Message::OverSoundNotStarted));
        }
        // What the page that asked for it has said of the way back.
        let nothing_left = over.looked && *state == AudioState::NotAttached;
        if over.attempt.consent && looks(errand, outcome) && nothing_left {
            lines.push(words(Message::OverConsentTakenBack { name: NAME }));
        }

        let steps: Vec<Step> = self.shown.iter().filter_map(step_of).collect();
        let folder = steps.contains(&Step::Remedy(Remedy::Folder));
        let blocks = self.warning == Some(Warning::BlocksUnsigned);
        let none_ran = matches!(
            outcome,
            Outcome::NothingLoaded { consent: false } | Outcome::OutOfTime { consent: false }
        );
        if blocks && none_ran && folder {
            lines.push(words(Message::OverBlocksUnsigned));
        }
        // The title has said it.
        let ran = matches!(outcome, Outcome::Done { tested: true, .. });
        let known = ran && attaches && in_order;
        // Whoever was not let in has changed nothing, but a machine without
        // sound is worth a word whatever came of the job.
        let still_silent = outcome.never_ran() && silent;
        if looks(errand, outcome) && !known || still_silent {
            lines.push(self.what_is_there_now(over.looked, around));
        }
        // That is what the folder stands for then, or the window's own log, in
        // place of another try.
        let first = Ended {
            repeated: false,
            ..over.ended
        };
        let new = repeated && next(&first, state, self.warning) != steps;
        let no_more = folder || outcome == Outcome::NotStarted;
        if new && no_more && outcome != Outcome::SoundNotStarted {
            lines.push(words(Message::OverRepeated));
        } else if still_silent {
            // If the setup cannot be made to run, there is no other way.
            lines.push(words(Message::OverRestartForSound));
        }
        if folder {
            let log = SETUP_LOG;
            lines.push(Line::Aside(say(Message::OverWithTheFolder { log })));
        }
        (say(title), lines)
    }

    /// What is in place, from what the audio side sees and never from what came
    /// of the job.
    fn what_is_there_now(&self, looked: bool, around: &Around<'_>) -> Line {
        let Around {
            texts,
            state,
            processed,
            ..
        } = *around;
        let words = |message: Message<'_>| Line::Words(texts.say(message));
        if !looked {
            return words(Message::NowLooking);
        }
        match state {
            AudioState::Ready | AudioState::Running => words(Message::NowOn {
                name: NAME,
                microphone: &explain::processed(texts, processed),
            }),
            AudioState::NotAttached => words(Message::NowOnNone { name: NAME }),
            AudioState::Connecting | AudioState::SettingUp(_) => words(Message::NowUnknown),
            AudioState::Failed(Trouble::Processor(trouble)) => {
                let sentence = explain::processor_here(texts, trouble, processed);
                Line::Note(Tone::Wrong, sentence)
            }
            AudioState::Failed(Trouble::Engine(error)) => {
                let reason = &explain::audio(texts, error);
                Line::Note(Tone::Wrong, texts.say(Message::NoSound { reason }))
            }
        }
    }
}

const fn step_of(press: &Press) -> Option<Step> {
    match press {
        Press::Step(step) => Some(*step),
        _ => None,
    }
}

/// What the button for a remedy says, on the banner as in the dialog.
pub const fn label_of(remedy: Remedy) -> Message<'static> {
    match remedy {
        Remedy::SetUp => Message::SetUpStart,
        Remedy::Update => Message::Update,
        Remedy::Repair => Message::Repair,
        Remedy::Choose => Message::ChooseMicrophone,
        Remedy::StartSound => Message::StartSound,
        Remedy::SoundSettings => Message::OpenSoundSettings,
        Remedy::PrivacySettings => Message::OpenPrivacySettings,
        Remedy::Folder => Message::OpenSetupFolder,
    }
}

const fn title_of(errand: Errand) -> Message<'static> {
    match errand {
        Errand::SetUp | Errand::Move | Errand::Update | Errand::Repair => Message::WorkingAttach,
        Errand::Remove => Message::WorkingRemove,
        Errand::StartSound => Message::WorkingSound,
    }
}

/// What a page that asks says about somebody who may be in a call: that a program
/// is recording, if that is seen.
fn in_a_call(around: &Around<'_>) -> Option<Line> {
    let words = || around.texts.say(Message::AskInACall);
    (*around.state == AudioState::Running).then(|| Line::Note(Tone::Careful, words()))
}

/// The same where it cannot be seen, because the effect is out of order or of
/// another version. That is what a repair and an update are for, so it stands
/// there also while the state is another one for a moment.
fn maybe_in_a_call(question: Question, around: &Around<'_>) -> Option<Line> {
    let unknown = question != Question::Remove || matches!(around.state, AudioState::Failed(_));
    let words = || around.texts.say(Message::AskIfInACall);
    unknown.then(|| Line::Note(Tone::Careful, words()))
}

/// What a page that asks says. `list` is for the one that has microphones to choose
/// from.
fn ask(
    question: Question,
    list: impl FnOnce() -> Line,
    around: &Around<'_>,
) -> (String, Vec<Line>) {
    let texts = around.texts;
    let microphone = &explain::processed(texts, around.processed);
    let name = NAME;
    let (title, about) = match question {
        Question::Move => (
            Message::AskMoveTitle,
            vec![Message::AskMove { name, microphone }],
        ),
        Question::Update => (
            Message::AskUpdateTitle { name },
            vec![
                Message::AskUpdate { name, microphone },
                Message::AskSwitchesOn,
            ],
        ),
        Question::Repair if switched_off(around.state) => (
            Message::AskRepairTitle { name },
            vec![
                Message::AskSwitchedOff { name },
                Message::AskSwitchOnByHand { name },
                Message::AskRepairSwitchesOn { name },
            ],
        ),
        // They are on then. Another entry than the device's default effects, in
        // the list that Windows 11 has, looks like that too.
        Question::Repair if does_not_run(around.state) => (
            Message::AskRepairTitle { name },
            vec![
                Message::AskRepair { name, microphone },
                Message::AskSwitchesOn,
                Message::AskOtherEntry { name },
            ],
        ),
        Question::Repair => (
            Message::AskRepairTitle { name },
            vec![
                Message::AskRepair { name, microphone },
                Message::AskSwitchesOn,
            ],
        ),
        Question::Remove => (
            Message::AskRemoveTitle { name, microphone },
            vec![Message::AskRemove { name }],
        ),
    };
    let price = match question {
        Question::Move | Question::Update | Question::Repair => Message::AskPrice,
        Question::Remove => Message::AskPriceRemoving,
    };
    let words = |message| Line::Words(texts.say(message));
    let mut lines: Vec<Line> = about.into_iter().map(words).collect();
    if question == Question::Move {
        lines.push(list());
    }
    lines.push(words(price));
    // Two microphones are on the page for another one, and the sentence on
    // what is seen speaks of "this" one.
    let seen = in_a_call(around).filter(|_| question != Question::Move);
    lines.extend(seen.or_else(|| maybe_in_a_call(question, around)));
    (texts.say(title), lines)
}

fn ask_for_consent(over: &Over, around: &Around<'_>) -> (String, Vec<Line>) {
    let texts = around.texts;
    let name = NAME;
    let mut messages = Vec::new();
    // First, so that what follows on the switch is not torn apart.
    if matches!(over.ended.outcome, Outcome::OutOfTime { .. }) {
        messages.push(Message::UnsignedNotEveryWay);
    }
    messages.extend([
        Message::UnsignedWhy { name },
        Message::UnsignedPrice,
        Message::UnsignedUndo { name },
        Message::UnsignedNext,
    ]);
    let words = messages.into_iter().map(|it| Line::Words(texts.say(it)));
    let mut lines: Vec<Line> = words.collect();
    lines.extend(in_a_call(around));
    (texts.say(Message::UnsignedTitle), lines)
}

/// Whether an errand puts the effect on a microphone.
const fn attaches(errand: Errand) -> bool {
    match errand {
        Errand::SetUp | Errand::Move | Errand::Update | Errand::Repair => true,
        Errand::Remove | Errand::StartSound => false,
    }
}

/// Why a job has come to nothing. `stuck` is whether it is seen to have left
/// something half done.
fn cause(errand: Errand, outcome: Outcome, repeated: bool, stuck: bool) -> Message<'static> {
    let name = NAME;
    let removing = errand == Errand::Remove;
    match outcome {
        Outcome::Done { .. } | Outcome::AlreadyThere => Message::OverAlreadyThere,
        Outcome::Declined => Message::OverDeclined,
        Outcome::NothingLoaded { consent: false } => Message::OverNothingLoaded { name },
        Outcome::NothingLoaded { consent: true } => Message::OverNothingLoadedUnsigned { name },
        Outcome::ShutsOut => Message::OverShutsOut { name },
        Outcome::OutOfTime { .. } => Message::OverOutOfTime,
        Outcome::WentBack => Message::OverWentBack,
        Outcome::MicrophoneUnavailable => Message::OverMicrophoneUnavailable,
        Outcome::MicrophoneDenied => Message::OverMicrophoneDenied,
        Outcome::NoSuchMicrophone => Message::OverNoSuchMicrophone,
        Outcome::UndoIncomplete if removing => Message::OverUndoIncompleteRemoving { name },
        Outcome::UndoIncomplete => Message::OverUndoIncomplete { name },
        Outcome::SoundNotStarted if repeated => Message::OverSoundNotStartedAgain,
        Outcome::SoundNotStarted => Message::OverSoundNotStarted,
        Outcome::AlreadyWorking => Message::OverAlreadyWorking { name },
        Outcome::NewerInstalled => Message::OverNewerInstalled { name },
        Outcome::PartMissing => Message::OverPartMissing { name },
        Outcome::Blocked => Message::OverBlocked,
        Outcome::NotStarted => Message::OverNotStarted { log: OWN_LOG },
        Outcome::PlaceRefused => Message::OverPlaceRefused { log: OWN_LOG },
        Outcome::Unreadable => Message::OverUnreadable,
        Outcome::Stopped | Outcome::CutShort => Message::OverStopped,
        // Without that it need not even have begun: Windows may not have started
        // the setup, or the record could not be written.
        Outcome::Failed if removing && stuck => Message::OverFailedRemoving { name },
        Outcome::Failed => Message::OverFailed,
    }
}

/// What the setup is doing, if that says more than the title does. The errand is
/// none if this window has not begun it.
fn line_of(stage: Stage, errand: Option<Errand>) -> Option<Message<'static>> {
    let attaches = errand.is_none_or(attaches);
    Some(match stage {
        Stage::Asking => Message::StageAsking,
        Stage::Preparing if errand == Some(Errand::StartSound) => return None,
        Stage::Preparing if attaches && errand.is_some() => Message::StageChecking,
        Stage::Preparing => Message::StagePreparing,
        Stage::Trying { n, of } => Message::StageTrying { n, of },
        Stage::Testing => Message::StageTesting,
        Stage::PuttingBack => Message::StagePuttingBack,
    })
}

fn moving(since: f64) -> Line {
    Line::Moving((since.max(0.0) / ONE_WAY_S).fract() as f32)
}

/// What there is to know while a setup has been at work for `since` seconds, or
/// while Windows still asks. The errand is none if this window has not begun it.
fn while_it_works(texts: Texts, errand: Option<Errand>, since: Option<f64>) -> Vec<Line> {
    let words = |message: Message<'_>| Line::Words(texts.say(message));
    let Some(since) = since else {
        // From the first moment: whoever does not see the question would wait
        // for nothing.
        let setup = explain::SETUP_FILE;
        return vec![
            words(Message::StageAskingWhere { setup }),
            words(Message::StageAskingHidden),
        ];
    };
    let mut lines = Vec::new();
    if since >= SAYS_HOW_LONG_S {
        let seconds = since as u32;
        lines.push(Line::Aside(texts.say(if seconds < 60 {
            Message::WorkingSeconds { seconds }
        } else {
            Message::WorkingMinutes {
                minutes: seconds / 60,
                seconds: seconds % 60,
            }
        })));
    }
    lines.push(words(Message::WorkingOn));
    let late = if since >= VERY_LATE_S {
        Some(Message::WorkingVeryLate { name: NAME })
    } else if since < LATE_S {
        None
    } else if errand.is_some_and(attaches) {
        Some(Message::WorkingLateTrying)
    } else {
        Some(Message::WorkingLate)
    };
    lines.extend(late.map(|late| Line::Note(Tone::Careful, texts.say(late))));
    lines
}

#[cfg(test)]
pub mod testing {
    //! Setting up with a helper that goes by a script, brought to the page a
    //! test is about by what a user would press.

    use deinklang_service::attach::{Script, Scripted};
    use std::sync::MutexGuard;

    use super::*;

    /// Every way a job can end, by the name of its picture.
    pub const OUTCOMES: [(&str, Outcome); 27] = [
        ("done", Outcome::FINISHED),
        (
            "done-not-every",
            Outcome::Done {
                reach: Reach::NotEvery,
                tested: true,
            },
        ),
        (
            "not-tested",
            Outcome::Done {
                reach: Reach::Every,
                tested: false,
            },
        ),
        ("already-there", Outcome::AlreadyThere),
        ("declined", Outcome::Declined),
        ("nothing-loaded", Outcome::NothingLoaded { consent: false }),
        (
            "nothing-loaded-unsigned",
            Outcome::NothingLoaded { consent: true },
        ),
        ("shuts-out", Outcome::ShutsOut),
        ("out-of-time", Outcome::OutOfTime { consent: false }),
        ("out-of-time-unsigned", Outcome::OutOfTime { consent: true }),
        ("went-back", Outcome::WentBack),
        ("microphone-unavailable", Outcome::MicrophoneUnavailable),
        ("microphone-denied", Outcome::MicrophoneDenied),
        ("no-such-microphone", Outcome::NoSuchMicrophone),
        ("undo-incomplete", Outcome::UndoIncomplete),
        ("sound-not-started", Outcome::SoundNotStarted),
        ("cut-short", Outcome::CutShort),
        ("already-working", Outcome::AlreadyWorking),
        ("newer-installed", Outcome::NewerInstalled),
        ("part-missing", Outcome::PartMissing),
        ("blocked", Outcome::Blocked),
        ("not-started", Outcome::NotStarted),
        ("place-refused", Outcome::PlaceRefused),
        ("unreadable", Outcome::Unreadable),
        ("stopped", Outcome::Stopped),
        ("failed", Outcome::Failed),
        (
            "not-tested-not-every",
            Outcome::Done {
                reach: Reach::NotEvery,
                tested: false,
            },
        ),
    ];

    pub fn microphone(id: &str) -> InputDevice {
        InputDevice {
            id: id.into(),
            name: format!("Mikrofon ({id})"),
        }
    }

    /// The model with its script. Time stands still unless a test says so.
    pub struct Bench {
        pub it: SettingUp,
        pub helper: Scripted,
        pub now: f64,
        pub state: AudioState,
        pub processed: Option<InputDevice>,
        /// Whether the effect is seen to process audio.
        pub runs: bool,
    }

    impl Bench {
        pub fn new(state: AudioState) -> Self {
            let helper = Scripted::new(State::Working(Stage::Asking));
            helper.script().folder = Some("setup".into());
            Self {
                it: SettingUp::new(Box::new(helper.clone())),
                helper,
                now: -1_000.0,
                runs: false,
                processed: (state != AudioState::NotAttached).then(|| microphone("in place")),
                state,
            }
        }

        /// With a microphone chosen on the card.
        pub fn first() -> Self {
            let mut bench = Self::new(AudioState::NotAttached);
            let there = [microphone("one"), microphone("two")];
            bench
                .it
                .take_inputs(&there, Some("one".into()), f64::NEG_INFINITY);
            bench
        }

        /// With the effect on one of three microphones.
        pub fn in_place(state: AudioState) -> Self {
            let mut bench = Self::new(state);
            let there = ["in place", "one", "two"].map(microphone);
            let default = Some("in place".into());
            bench.it.take_inputs(&there, default, f64::NEG_INFINITY);
            bench
        }

        pub fn script(&self) -> MutexGuard<'_, Script> {
            self.helper.script()
        }

        pub fn pass(&mut self, seconds: f64) -> News {
            self.now += seconds;
            self.it.pass(self.now, &self.state, self.runs, true)
        }

        /// Presses once the page has been there for long enough.
        pub fn press(&mut self, press: Press) -> Option<Act> {
            self.pass(TAKES_NO_PRESS_S);
            self.press_now(press)
        }

        pub fn press_now(&mut self, press: Press) -> Option<Act> {
            let processed = self.processed.as_ref();
            self.it.press(press, self.now, &self.state, processed)
        }

        /// Begins `errand` in the way the window has for it.
        pub fn begin(&mut self, errand: Errand) {
            let begun = self.script().begun.len();
            self.script().state = State::Working(Stage::Asking);
            match errand {
                Errand::Update => {
                    self.press(Press::Remedy(Remedy::Update));
                    self.press(Press::Confirm);
                }
                Errand::SetUp => {
                    self.press(Press::SetUp);
                }
                Errand::Move => {
                    let others = self.it.others(self.processed.as_ref());
                    let last = others.last().expect("no other microphone").id.clone();
                    self.press(Press::Remedy(Remedy::Choose));
                    self.press(Press::Pick(last));
                    self.press(Press::Confirm);
                }
                Errand::Repair => {
                    self.press(Press::Remedy(Remedy::Repair));
                    self.press(Press::Confirm);
                }
                Errand::Remove => {
                    self.press(Press::Remove);
                    self.press(Press::Confirm);
                }
                Errand::StartSound => {
                    self.press(Press::Remedy(Remedy::StartSound));
                }
            }
            assert_eq!(self.script().begun.len(), begun + 1, "{errand:?}");
        }

        /// The job ends like this and leaves `state`.
        pub fn end(&mut self, outcome: Outcome, state: AudioState) -> News {
            if let Some(Page::Working(Working { attempt, .. })) = &self.it.page
                && attempt.errand == Errand::Move
                && matches!(outcome, Outcome::Done { .. })
            {
                self.processed = attempt.microphone.clone();
            }
            if state != AudioState::NotAttached && self.processed.is_none() {
                self.processed = Some(microphone("one"));
            }
            self.state = state;
            self.script().state = State::Over(outcome);
            self.pass(0.1)
        }

        pub fn view(&self, texts: Texts) -> Option<View> {
            let around = Around {
                texts,
                state: &self.state,
                processed: self.processed.as_ref(),
            };
            self.it.view(self.now, &around)
        }

        pub fn presses(&self) -> Vec<Press> {
            self.it.shown.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use deinklang_service::proto::Unread;
    use deinklang_text::Language;

    use super::testing::{Bench, OUTCOMES, microphone};
    use super::*;

    const TEXTS: Texts = Texts::new(Language::En);

    /// Every errand the window can begin, with a state in which it does.
    const ERRANDS: [Errand; 6] = [
        Errand::SetUp,
        Errand::Move,
        Errand::Update,
        Errand::Repair,
        Errand::Remove,
        Errand::StartSound,
    ];

    fn at(errand: Errand) -> Bench {
        match errand {
            Errand::SetUp => Bench::first(),
            Errand::Move => Bench::in_place(AudioState::Ready),
            Errand::Update => Bench::new(ProcessorTrouble::Outdated.into_state()),
            Errand::Repair => Bench::new(ProcessorTrouble::Incomplete.into_state()),
            Errand::Remove => Bench::new(AudioState::Ready),
            Errand::StartSound => Bench::new(ProcessorTrouble::SoundOff.into_state()),
        }
    }

    trait IntoState {
        fn into_state(self) -> AudioState;
    }

    impl IntoState for ProcessorTrouble {
        fn into_state(self) -> AudioState {
            AudioState::Failed(self.into())
        }
    }

    fn states() -> Vec<AudioState> {
        let mut states = vec![
            AudioState::NotAttached,
            AudioState::Connecting,
            AudioState::Ready,
            AudioState::Running,
            AudioState::Failed(deinklang_engine::Error::Unsupported.into()),
        ];
        let troubles = explain::processor_troubles().into_iter();
        states.extend(troubles.map(|(_, trouble)| trouble.into_state()));
        states
    }

    fn words(view: &View) -> Vec<&str> {
        let texts = view.lines.iter().filter_map(|line| match line {
            Line::Words(text) | Line::Stage(text) | Line::Aside(text) | Line::Note(_, text) => {
                Some(text.as_str())
            }
            Line::Moving(_) | Line::Level | Line::Microphones(_) => None,
        });
        texts.collect()
    }

    fn says(bench: &Bench, message: Message<'_>) -> bool {
        let wanted = TEXTS.say(message);
        let view = bench.view(TEXTS).unwrap();
        view.title == wanted || words(&view).contains(&wanted.as_str())
    }

    fn begun(bench: &Bench) -> usize {
        bench.script().begun.len()
    }

    #[test]
    fn every_outcome_has_a_sentence_and_a_way_on() {
        for errand in ERRANDS {
            for (name, outcome) in OUTCOMES {
                for state in states() {
                    for warning in [None, Some(Warning::BlocksUnsigned)] {
                        for language in Language::ALL {
                            let mut bench = at(errand);
                            bench.script().warning = warning;
                            bench.begin(errand);
                            assert!(bench.end(outcome, state.clone()).ended);
                            bench.pass(LOOKS_AT_MOST_S);
                            let view = bench.view(Texts::new(language)).unwrap();
                            let which = format!("{errand:?} {name} {state:?} {warning:?}");
                            assert!(!words(&view).is_empty(), "{which}");
                            assert!(!view.title.is_empty(), "{which}");
                            let presses = bench.presses();
                            assert_eq!(presses[0], Press::Close, "{which}");
                            assert!(presses.len() <= 3, "{which}: {presses:?}");
                            let mut labels: Vec<_> =
                                view.buttons.iter().map(|it| &it.label).collect();
                            labels.sort();
                            labels.dedup();
                            assert_eq!(labels.len(), presses.len(), "{which}: {labels:?}");
                            // The same sentence twice would be a slip.
                            let mut said = words(&view);
                            let all = said.len();
                            said.sort_unstable();
                            said.dedup();
                            assert_eq!(said.len(), all, "{which}: {said:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_outcome_says_its_own_cause() {
        let mut causes = Vec::new();
        for (_, outcome) in OUTCOMES {
            if matches!(outcome, Outcome::Done { .. } | Outcome::OutOfTime { .. }) {
                continue;
            }
            // The cause is that of one that was ended with the sound on.
            if outcome == Outcome::CutShort {
                continue;
            }
            let mut bench = Bench::first();
            bench.begin(Errand::SetUp);
            // It stands only for as long as the state does not know better.
            let after = match outcome {
                Outcome::SoundNotStarted => ProcessorTrouble::SoundOff.into_state(),
                _ => AudioState::NotAttached,
            };
            bench.end(outcome, after);
            bench.pass(LOOKS_AT_MOST_S);
            assert!(says(&bench, cause(Errand::SetUp, outcome, false, false)));
            causes.push(TEXTS.say(cause(Errand::SetUp, outcome, false, false)));
        }
        let all = causes.len();
        causes.sort();
        causes.dedup();
        assert_eq!(causes.len(), all);
    }

    #[test]
    fn every_button_there_is_was_pressed() {
        // Of all that is offered in any state, and after any job, nothing
        // begins a job that would find everything in place: an attaching one
        // names a microphone only if the user has chosen it, and the setup
        // replaces whatever is there.
        let mut jobs = Vec::new();
        for errand in ERRANDS {
            for (name, outcome) in OUTCOMES {
                for state in states() {
                    let after = || {
                        let mut bench = at(errand);
                        bench.begin(errand);
                        bench.end(outcome, state.clone());
                        bench.pass(LOOKS_AT_MOST_S);
                        bench
                    };
                    for press in after().presses() {
                        let mut bench = after();
                        let act = bench.press(press.clone());
                        let which = format!("{errand:?} {name} {state:?} {press:?}");
                        let more = begun(&bench) - 1;
                        assert_eq!(more == 1, act == Some(Act::Begun), "{which}");
                        let turned = bench.it.number != after().it.number;
                        assert!(turned || act.is_some(), "{which} does nothing");
                        jobs.push(bench.script().begun.last().unwrap().clone());
                    }
                }
            }
        }
        for state in states() {
            let bench = Bench::new(state.clone());
            let offer = bench.it.offer(&state);
            if let Some(remedy) = offer.remedy.filter(|it| *it != Remedy::SetUp) {
                let mut bench = Bench::new(state.clone());
                let act = bench.press(Press::Remedy(remedy));
                assert!(act.is_some() || bench.it.page.is_some(), "{state:?}");
            }
        }
        for job in jobs {
            if let Job::Attach { consent, .. } = job {
                assert!(!consent, "a consent that nobody gave");
            }
        }
    }

    #[test]
    fn what_is_repaired_is_the_microphone_of_the_record() {
        let mut bench = at(Errand::Repair);
        bench.begin(Errand::Repair);
        let job = Job::Attach {
            microphone: None,
            consent: false,
        };
        assert_eq!(bench.script().begun, [job]);
        let mut bench = Bench::first();
        bench.press(Press::Pick("two".into()));
        bench.begin(Errand::SetUp);
        let job = Job::Attach {
            microphone: Some("two".into()),
            consent: false,
        };
        assert_eq!(bench.script().begun, [job]);
    }

    #[test]
    fn what_is_updated_is_the_microphone_of_the_record() {
        let mut bench = at(Errand::Update);
        bench.press(Press::Remedy(Remedy::Update));
        // The page names it, as far as the window knows.
        let (name, microphone) = (NAME, "Mikrofon (in place)");
        assert!(says(&bench, Message::AskUpdateTitle { name }));
        assert!(says(&bench, Message::AskUpdate { name, microphone }));
        assert!(matches!(bench.it.label(&Press::Confirm), Message::Update));
        // The job does not: the setup knows better.
        assert_eq!(bench.press(Press::Confirm), Some(Act::Begun));
        assert_eq!(bench.script().begun, [attach_to(None, false)]);
    }

    #[test]
    fn nothing_can_be_pressed_while_the_setup_works() {
        for errand in ERRANDS {
            let mut bench = at(errand);
            bench.begin(errand);
            let number = bench.it.number;
            for stage in [
                Stage::Asking,
                Stage::Preparing,
                Stage::Trying { n: 1, of: 4 },
                Stage::Testing,
                Stage::PuttingBack,
            ] {
                bench.script().state = State::Working(stage);
                for press in [
                    Press::SetUp,
                    Press::Remove,
                    Press::Confirm,
                    Press::Allow,
                    Press::Close,
                    Press::Step(Step::Again),
                    Press::Remedy(Remedy::Repair),
                    Press::Remedy(Remedy::Choose),
                    Press::Remedy(Remedy::StartSound),
                ] {
                    assert_eq!(bench.press(press), None);
                }
                assert!(bench.view(TEXTS).unwrap().buttons.is_empty());
                assert_eq!(bench.it.number, number);
            }
            assert_eq!(begun(&bench), 1);
        }
    }

    #[test]
    fn why_the_switch_is_not_offered_is_said() {
        for warning in [None, Some(Warning::BlocksUnsigned)] {
            for (_, outcome) in OUTCOMES {
                let mut bench = Bench::first();
                bench.script().warning = warning;
                bench.begin(Errand::SetUp);
                bench.end(outcome, AudioState::NotAttached);
                bench.pass(LOOKS_AT_LEAST_S);
                let none_ran = outcome == Outcome::NothingLoaded { consent: false };
                let wanted = none_ran && warning.is_some();
                assert_eq!(says(&bench, Message::OverBlocksUnsigned), wanted);
            }
        }
    }

    #[test]
    fn a_double_click_gives_no_consent() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(
            Outcome::NothingLoaded { consent: false },
            AudioState::NotAttached,
        );
        bench.pass(LOOKS_AT_LEAST_S);
        let unsigned = Press::Step(Step::Unsigned);
        assert_eq!(bench.press(unsigned), None);
        assert_eq!(bench.presses(), [Press::Close, Press::Allow]);
        // The second click.
        bench.pass(0.3);
        assert_eq!(bench.press_now(Press::Allow), None);
        assert_eq!(begun(&bench), 1);
        assert_eq!(bench.press(Press::Allow), Some(Act::Begun));
        let job = Job::Attach {
            microphone: Some("one".into()),
            consent: true,
        };
        assert_eq!(bench.script().begun.last(), Some(&job));
        // Another errand does not have it.
        bench.end(Outcome::Failed, AudioState::NotAttached);
        bench.pass(LOOKS_AT_LEAST_S);
        bench.press(Press::Close);
        bench.begin(Errand::SetUp);
        let last = bench.script().begun.last().cloned();
        assert!(matches!(last, Some(Job::Attach { consent: false, .. })));
    }

    #[test]
    fn the_trial_in_the_virtual_machine_waits_until_a_press_counts() {
        let script = include_str!("../../../ci/vm/windows-trial.ps1");
        let press = script.split("function Push-Button").nth(1).unwrap();
        let before = press.split(".Invoke()").next().unwrap();
        let waits = before.split("Start-Sleep -Seconds ").nth(1);
        let seconds: Option<f64> = waits.and_then(|it| it.split_whitespace().next()?.parse().ok());
        assert!(
            seconds.is_some_and(|it| it > TAKES_NO_PRESS_S),
            "{seconds:?}"
        );
    }

    #[test]
    fn a_button_that_turns_up_under_the_pointer_takes_no_press_at_first() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::Stopped, AudioState::NotAttached);
        assert_eq!(bench.presses(), [Press::Close]);
        bench.pass(LOOKS_AT_LEAST_S);
        let again = Press::Step(Step::Again);
        assert!(bench.presses().contains(&again));
        let press = |bench: &mut Bench| bench.press_now(again.clone());
        assert_eq!(press(&mut bench), None);
        bench.pass(TAKES_NO_PRESS_S);
        assert_eq!(press(&mut bench), Some(Act::Begun));
    }

    #[test]
    fn the_price_comes_before_every_job_that_stops_the_sound() {
        for (errand, state) in [
            (Press::Remedy(Remedy::Choose), Errand::Move),
            (Press::Remedy(Remedy::Repair), Errand::Repair),
            (Press::Remedy(Remedy::Update), Errand::Update),
            (Press::Remove, Errand::Remove),
        ]
        .map(|(press, errand)| (press, at(errand).state))
        {
            let mut bench = Bench::new(state);
            assert_eq!(bench.press(errand.clone()), None);
            let price = if errand == Press::Remove {
                Message::AskPriceRemoving
            } else {
                Message::AskPrice
            };
            assert!(says(&bench, price));
            assert!(!says(&bench, Message::AskInACall));
            assert_eq!(begun(&bench), 0);
            // The way out comes first, so the keyboard is there.
            assert_eq!(bench.presses(), [Press::Close, Press::Confirm]);
            bench.press(Press::Close);
            assert!(bench.view(TEXTS).is_none());
            assert_eq!(begun(&bench), 0);
        }
    }

    #[test]
    fn what_the_consent_costs_is_not_said_of_the_removal() {
        for language in Language::ALL {
            let mut bench = Bench::first();
            bench.begin(Errand::SetUp);
            // Twice too long, after which there is the most to say.
            let too_long = Outcome::OutOfTime { consent: false };
            bench.end(too_long, AudioState::NotAttached);
            bench.pass(LOOKS_AT_LEAST_S);
            bench.press(Press::Close);
            bench.begin(Errand::SetUp);
            bench.end(too_long, AudioState::NotAttached);
            bench.pass(LOOKS_AT_LEAST_S);
            bench.press(Press::Step(Step::Unsigned));
            let texts = Texts::new(language);
            let view = bench.view(texts).unwrap();
            let words = words(&view);
            let undo = texts.say(Message::UnsignedUndo { name: NAME });
            assert!(words.contains(&undo.as_str()));
            let sound = match language {
                Language::En => "sound",
                Language::De => "Ton",
            };
            assert!(!undo.contains(sound), "{undo}");
            // "This" is the switch, so nothing comes between the two.
            let place = |message| words.iter().position(|it| *it == texts.say(message));
            let why = place(Message::UnsignedWhy { name: NAME }).unwrap();
            assert_eq!(place(Message::UnsignedPrice), Some(why + 1));
            // The price of this very button comes last.
            assert_eq!(words.last(), Some(&&*texts.say(Message::UnsignedNext)));
        }
    }

    #[test]
    fn who_is_in_a_call_is_told_that_it_will_be_interrupted() {
        let mut bench = Bench::new(AudioState::Running);
        bench.press(Press::Remove);
        assert!(says(&bench, Message::AskInACall));
        // It is about what is going on now.
        bench.state = AudioState::Ready;
        assert!(!says(&bench, Message::AskInACall));
        bench.press(Press::Close);

        let mut bench = at(Errand::Repair);
        bench.begin(Errand::Repair);
        bench.end(
            Outcome::NothingLoaded { consent: false },
            AudioState::Running,
        );
        bench.pass(LOOKS_AT_LEAST_S);
        bench.press(Press::Step(Step::Unsigned));
        assert!(says(&bench, Message::UnsignedTitle));
        assert!(says(&bench, Message::AskInACall));
    }

    #[test]
    fn where_nobody_can_tell_who_records_the_page_says_what_if() {
        let maybe = Message::AskIfInACall;
        for (state, press, wanted) in [
            // A microphone in this state never counts as in use.
            (
                ProcessorTrouble::Incomplete.into_state(),
                Press::Remedy(Remedy::Repair),
                true,
            ),
            (
                ProcessorTrouble::Outdated.into_state(),
                Press::Remedy(Remedy::Update),
                true,
            ),
            (
                ProcessorTrouble::Incomplete.into_state(),
                Press::Remove,
                true,
            ),
            // "This microphone" could be either of the two on that page.
            (AudioState::Ready, Press::Remedy(Remedy::Choose), true),
            (AudioState::Running, Press::Remedy(Remedy::Choose), true),
            // Nobody records, and somebody does: that is known.
            (AudioState::Ready, Press::Remove, false),
            (AudioState::Running, Press::Remove, false),
        ] {
            let mut bench = Bench::new(state.clone());
            bench.press(press.clone());
            assert_eq!(says(&bench, maybe), wanted, "{state:?} {press:?}");
            let seen = says(&bench, Message::AskInACall);
            assert_eq!(seen, state == AudioState::Running && !wanted);
            // It does not come and go with a state that passes by.
            if press != Press::Remove {
                bench.state = AudioState::Connecting;
                bench.pass(0.1);
                assert!(says(&bench, maybe));
            }
        }
    }

    #[test]
    fn a_job_that_was_cut_short_says_so_beside_the_sound_that_is_off() {
        let silent = ProcessorTrouble::SoundOff.into_state();
        let start = Press::Step(Step::Remedy(Remedy::StartSound));
        for (errand, title) in [
            (Errand::SetUp, Message::OverSetUpCutShort),
            (Errand::Move, Message::OverSetUpCutShort),
            (Errand::Update, Message::OverSetUpCutShort),
            (Errand::Repair, Message::OverSetUpCutShort),
            (Errand::Remove, Message::OverRemovalCutShort),
            // There it is the sound that the user has asked for.
            (Errand::StartSound, Message::OverNoSound),
        ] {
            let mut bench = at(errand);
            bench.begin(errand);
            bench.end(Outcome::CutShort, silent.clone());
            for _ in 0..2 {
                let view = bench.view(TEXTS).unwrap();
                assert_eq!(view.title, TEXTS.say(title), "{errand:?}");
                assert!(says(&bench, Message::OverStopped), "{errand:?}");
                assert!(says(&bench, Message::OverSoundNotStarted), "{errand:?}");
                assert_eq!(bench.presses(), [Press::Close, start.clone()]);
                bench.pass(LOOKS_AT_MOST_S);
            }
            // The sound comes back by itself: the job is still not done.
            bench.state = AudioState::Ready;
            bench.pass(0.1);
            let sound = errand == Errand::StartSound;
            assert_eq!(says(&bench, Message::OverSound), sound, "{errand:?}");
            assert_eq!(says(&bench, Message::OverStopped), !sound, "{errand:?}");
            assert!(!says(&bench, Message::OverSoundNotStarted), "{errand:?}");
        }
    }

    #[test]
    fn the_switch_is_offered_only_when_no_way_ran() {
        let unsigned = Press::Step(Step::Unsigned);
        for (_, outcome) in OUTCOMES {
            for warning in [None, Some(Warning::BlocksUnsigned)] {
                let mut bench = Bench::first();
                bench.script().warning = warning;
                for time in 1..=2 {
                    bench.begin(Errand::SetUp);
                    bench.end(outcome, AudioState::NotAttached);
                    bench.pass(LOOKS_AT_MOST_S);
                    let wanted = warning.is_none()
                        && match outcome {
                            Outcome::NothingLoaded { consent } => !consent,
                            Outcome::OutOfTime { consent } => !consent && time == 2,
                            _ => false,
                        };
                    let offered = bench.presses().contains(&unsigned);
                    assert_eq!(offered, wanted, "{outcome:?} {warning:?} {time}");
                    if offered {
                        bench.press(unsigned.clone());
                        let some_were_left = matches!(outcome, Outcome::OutOfTime { .. });
                        assert_eq!(says(&bench, Message::UnsignedNotEveryWay), some_were_left);
                        assert!(says(&bench, Message::UnsignedPrice));
                    }
                    bench.press(Press::Close);
                }
            }
        }
    }

    #[test]
    fn who_has_no_sound_twice_is_told_once_to_restart_the_computer() {
        let silent = ProcessorTrouble::SoundOff.into_state();
        let mut bench = Bench::new(silent.clone());
        for again in [false, true] {
            bench.begin(Errand::StartSound);
            bench.end(Outcome::SoundNotStarted, silent.clone());
            assert_eq!(says(&bench, Message::OverSoundNotStartedAgain), again);
            assert!(!says(&bench, Message::OverRepeated));
            bench.press(Press::Close);
        }
    }

    #[test]
    fn the_same_twice_is_not_offered_a_third_time() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::Stopped, AudioState::NotAttached);
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(!says(&bench, Message::OverRepeated));
        bench.script().state = State::Working(Stage::Asking);
        assert_eq!(bench.press(Press::Step(Step::Again)), Some(Act::Begun));
        // It is the same job.
        {
            let script = bench.script();
            assert_eq!(script.begun[0], script.begun[1]);
        }
        // Whoever says no in between has not found out anything.
        bench.end(Outcome::Declined, AudioState::NotAttached);
        assert!(bench.presses().contains(&Press::Step(Step::Again)));
        bench.script().state = State::Working(Stage::Asking);
        bench.press(Press::Step(Step::Again));
        bench.end(Outcome::Stopped, AudioState::NotAttached);
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(says(&bench, Message::OverRepeated));
        let folder = Press::Step(Step::Remedy(Remedy::Folder));
        assert_eq!(bench.presses(), [Press::Close, folder]);
        assert!(says(&bench, Message::OverWithTheFolder { log: SETUP_LOG }));

        // With another microphone it is not the same.
        bench.press(Press::Close);
        bench.press(Press::Pick("two".into()));
        bench.begin(Errand::SetUp);
        bench.end(Outcome::Stopped, AudioState::NotAttached);
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(!says(&bench, Message::OverRepeated));
    }

    #[test]
    fn saying_no_twice_is_no_reason_to_restart_the_computer() {
        let mut bench = Bench::first();
        for _ in 0..3 {
            bench.begin(Errand::SetUp);
            bench.end(Outcome::Declined, AudioState::NotAttached);
            assert!(!says(&bench, Message::OverRepeated));
            // Nothing has to be looked for: nothing was changed.
            assert!(!says(&bench, Message::NowLooking));
            assert!(bench.presses().contains(&Press::Step(Step::Again)));
            bench.press(Press::Close);
        }
    }

    #[test]
    fn a_repair_in_vain_does_not_lead_the_banner_again() {
        let broken = ProcessorTrouble::Incomplete.into_state();
        let mut bench = Bench::new(broken.clone());
        assert_eq!(bench.it.offer(&broken).remedy, Some(Remedy::Repair));
        bench.begin(Errand::Repair);
        bench.end(Outcome::FINISHED, broken.clone());
        assert!(!bench.it.is_in_vain(&broken), "nobody can know yet");
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(bench.it.is_in_vain(&broken));
        assert_eq!(bench.it.offer(&broken).remedy, Some(Remedy::Folder));
        // The page and the banner say the same.
        let repair = Press::Step(Step::Remedy(Remedy::Repair));
        assert!(!bench.presses().contains(&repair));
        // It has not come to the same twice, though.
        assert!(!says(&bench, Message::OverRepeated));
        // It says nothing about another trouble, and nothing after a repair
        // that has helped.
        let other = ProcessorTrouble::SoundOff.into_state();
        assert_eq!(bench.it.offer(&other).remedy, Some(Remedy::StartSound));
        let mut bench = Bench::new(broken.clone());
        bench.begin(Errand::Repair);
        bench.end(Outcome::FINISHED, AudioState::Ready);
        bench.pass(LOOKS_AT_MOST_S);
        assert!(!bench.it.is_in_vain(&broken));
    }

    #[test]
    fn a_repair_that_brought_back_what_does_not_run_is_in_vain_also_while_it_looks_well() {
        let still = ProcessorTrouble::NotRunning.into_state();
        let mut bench = Bench::new(still.clone());
        bench.begin(Errand::Repair);
        // Nobody records yet, so nothing is missed.
        bench.end(Outcome::WentBack, AudioState::Ready);
        bench.pass(LOOKS_AT_MOST_S + 2.0);
        assert!(bench.it.offer(&AudioState::Ready).remedy.is_none());
        bench.state = still.clone();
        bench.pass(0.1);
        assert!(bench.it.is_in_vain(&still));
        assert_eq!(bench.it.offer(&still).remedy, Some(Remedy::Folder));
        // A program is heard to get the processed voice: what comes after that
        // is another trouble.
        bench.state = AudioState::Running;
        bench.pass(0.1);
        assert!(!bench.it.is_in_vain(&still));
        assert_eq!(bench.it.offer(&still).remedy, Some(Remedy::Repair));
    }

    #[test]
    fn what_does_not_run_can_be_repaired_also_once_the_effects_are_off() {
        let repair = Some(Remedy::Repair);
        let off = ProcessorTrouble::SwitchedOff.into_state();
        // A window that has seen it before, with the question open already.
        let mut bench = Bench::new(ProcessorTrouble::NotRunning.into_state());
        bench.press(Press::Remedy(Remedy::Repair));
        bench.pass(1.0);
        bench.state = off.clone();
        bench.pass(0.1);
        assert_eq!(bench.it.offer(&off).remedy, repair);
        assert!(says(&bench, Message::AskSwitchedOff { name: NAME }));
        // The page says something else now, so a press for the one before it
        // does not count.
        assert_eq!(bench.press_now(Press::Confirm), None);
        assert_eq!(bench.press(Press::Confirm), Some(Act::Begun));
        assert_eq!(bench.script().begun, [attach_to(None, false)]);

        // And one that is started only now.
        let mut bench = Bench::new(off.clone());
        assert_eq!(bench.it.offer(&off).remedy, repair);
        bench.begin(Errand::Repair);
        assert_eq!(bench.script().begun, [attach_to(None, false)]);
    }

    #[test]
    fn effects_that_may_be_off_on_purpose_are_not_switched_on_unasked() {
        let name = NAME;
        let settings = Press::Step(Step::Remedy(Remedy::SoundSettings));
        let mut bench = Bench::new(ProcessorTrouble::SwitchedOff.into_state());
        bench.press(Press::Remedy(Remedy::Repair));
        for message in [
            Message::AskSwitchedOff { name },
            Message::AskSwitchOnByHand { name },
            Message::AskRepairSwitchesOn { name },
            Message::AskPrice,
        ] {
            assert!(says(&bench, message));
        }
        // The other way is there as well, and is no job.
        let presses = [Press::Close, settings.clone(), Press::Confirm];
        assert_eq!(bench.presses(), presses);
        assert_eq!(bench.press(settings), Some(Act::SoundSettings));
        assert!(says(&bench, Message::AskRepairSwitchesOn { name }));
        bench.press(Press::Close);
        assert!(bench.view(TEXTS).is_none());
        assert_eq!(begun(&bench), 0);

        // Where nobody has looked whether they are off, it is said all the same.
        for (press, trouble) in [
            (Remedy::Repair, ProcessorTrouble::Incomplete),
            (Remedy::Repair, ProcessorTrouble::HalfReplaced),
            (Remedy::Update, ProcessorTrouble::Outdated),
        ] {
            let mut bench = Bench::new(trouble.clone().into_state());
            bench.press(Press::Remedy(press));
            assert!(says(&bench, Message::AskSwitchesOn), "{trouble:?}");
            assert_eq!(bench.presses(), [Press::Close, Press::Confirm]);
        }
    }

    #[test]
    fn whoever_chooses_the_wrong_entry_is_told_which_one_it_has_to_be() {
        let (name, microphone) = (NAME, "Mikrofon (in place)");
        let settings = Press::Step(Step::Remedy(Remedy::SoundSettings));
        let mut bench = Bench::new(ProcessorTrouble::SwitchedOff.into_state());
        bench.press(Press::Remedy(Remedy::Repair));
        assert_eq!(bench.press(settings.clone()), Some(Act::SoundSettings));
        assert!(says(&bench, Message::AskSwitchOnByHand { name }));
        // With another entry they are on, and the effect does not run.
        bench.state = ProcessorTrouble::NotRunning.into_state();
        bench.pass(0.1);
        for message in [
            Message::AskRepair { name, microphone },
            Message::AskSwitchesOn,
            Message::AskOtherEntry { name },
        ] {
            assert!(says(&bench, message));
        }
        let presses = [Press::Close, settings.clone(), Press::Confirm];
        assert_eq!(bench.presses(), presses);
        assert_eq!(bench.press(settings), Some(Act::SoundSettings));
        assert_eq!(begun(&bench), 0);

        // An installation that is not finished has nothing to do with that.
        let mut bench = Bench::new(ProcessorTrouble::Incomplete.into_state());
        bench.press(Press::Remedy(Remedy::Repair));
        assert!(!says(&bench, Message::AskOtherEntry { name }));
    }

    #[test]
    fn whoever_has_switched_them_on_in_vain_still_has_the_repair() {
        let off = ProcessorTrouble::SwitchedOff.into_state();
        let on = [
            AudioState::Connecting,
            ProcessorTrouble::NotRunning.into_state(),
        ];
        let mut bench = Bench::new(off.clone());
        bench.press(Press::Remedy(Remedy::Repair));
        bench.press(Press::Step(Step::Remedy(Remedy::SoundSettings)));
        // Windows switches them off again within a moment, which may be seen.
        for state in on {
            bench.state = state;
            bench.pass(0.1);
            bench.state = off.clone();
            bench.pass(1.0);
            assert!(bench.presses().contains(&Press::Confirm));
        }
        assert_eq!(bench.press(Press::Confirm), Some(Act::Begun));

        // With the page closed, or gone because it looked well, the banner has it.
        let mut bench = Bench::new(off.clone());
        bench.press(Press::Remedy(Remedy::Repair));
        bench.press(Press::Step(Step::Remedy(Remedy::SoundSettings)));
        bench.state = AudioState::Ready;
        bench.pass(0.1);
        assert!(bench.view(TEXTS).is_none());
        bench.state = off.clone();
        bench.pass(0.1);
        assert_eq!(bench.it.offer(&off).remedy, Some(Remedy::Repair));
    }

    #[test]
    fn a_repair_in_vain_is_that_whatever_windows_does_to_the_switch() {
        let not_running = ProcessorTrouble::NotRunning.into_state();
        let off = ProcessorTrouble::SwitchedOff.into_state();
        for before in [&not_running, &off] {
            for outcome in [Outcome::WentBack, Outcome::Failed, Outcome::FINISHED] {
                for after in [&not_running, &off] {
                    let case = format!("{before:?}, {outcome:?}, {after:?}");
                    let mut bench = Bench::new(before.clone());
                    bench.begin(Errand::Repair);
                    bench.end(outcome, after.clone());
                    bench.pass(LOOKS_AT_LEAST_S);
                    let repair = Press::Step(Step::Remedy(Remedy::Repair));
                    assert!(!bench.presses().contains(&repair), "{case}");
                    // Also once it is switched on by hand, or off by Windows, and
                    // while nothing records in between.
                    for state in [&not_running, &AudioState::Ready, &off, &not_running] {
                        bench.state = state.clone();
                        bench.pass(1.0);
                        if *state != AudioState::Ready {
                            assert!(bench.it.is_in_vain(state), "{case}, {state:?}");
                            let remedy = bench.it.offer(state).remedy;
                            assert_eq!(remedy, Some(Remedy::Folder), "{case}, {state:?}");
                        }
                    }
                    // Once it has run, that is history.
                    bench.state = AudioState::Running;
                    bench.pass(0.1);
                    assert!(!bench.it.is_in_vain(&off), "{case}");
                    assert_eq!(bench.it.offer(&off).remedy, Some(Remedy::Repair));
                }
            }
            // By the word of the setup also where nothing records at first.
            let mut bench = Bench::new(before.clone());
            bench.begin(Errand::Repair);
            bench.end(Outcome::WentBack, AudioState::Ready);
            bench.pass(LOOKS_AT_MOST_S);
            for state in [&off, &not_running] {
                bench.state = state.clone();
                bench.pass(1.0);
                let remedy = bench.it.offer(state).remedy;
                assert_eq!(remedy, Some(Remedy::Folder), "{before:?}, {state:?}");
            }
        }
    }

    #[test]
    fn once_the_effect_has_run_for_the_window_itself_a_repair_in_vain_is_history() {
        let not_running = ProcessorTrouble::NotRunning.into_state();
        let off = ProcessorTrouble::SwitchedOff.into_state();
        for runs in [false, true] {
            let mut bench = Bench::new(not_running.clone());
            bench.begin(Errand::Repair);
            bench.end(Outcome::WentBack, not_running.clone());
            bench.pass(LOOKS_AT_LEAST_S);
            bench.press(Press::Close);
            // No other program records, so the state is the same in both cases.
            bench.state = AudioState::Ready;
            bench.runs = runs;
            bench.pass(1.0);
            // Somebody switches the effects off later.
            bench.state = off.clone();
            bench.runs = false;
            bench.pass(1.0);
            assert_eq!(bench.it.is_in_vain(&off), !runs);
            let remedy = if runs { Remedy::Repair } else { Remedy::Folder };
            assert_eq!(bench.it.offer(&off).remedy, Some(remedy));
        }
    }

    #[test]
    fn an_update_that_went_back_is_in_vain_whatever_the_state_says_at_first() {
        let outdated = ProcessorTrouble::Outdated.into_state();
        for (errand, before) in [
            (Errand::Update, ProcessorTrouble::Outdated),
            // The version before is back, and with it what an update is for.
            (Errand::Repair, ProcessorTrouble::HalfReplaced),
        ] {
            let mut bench = Bench::new(before.clone().into_state());
            bench.begin(errand);
            // It is unplugged at the very moment the result is looked for.
            bench.end(
                Outcome::WentBack,
                ProcessorTrouble::MicrophoneGone.into_state(),
            );
            bench.pass(LOOKS_AT_LEAST_S);
            bench.press(Press::Close);
            bench.state = outdated.clone();
            bench.pass(0.1);
            assert!(bench.it.is_in_vain(&outdated), "{before:?}");
            let remedy = bench.it.offer(&outdated).remedy;
            assert_eq!(remedy, Some(Remedy::Folder), "{before:?}");
            // Once the microphone is free of it, that is history.
            bench.state = AudioState::NotAttached;
            bench.pass(0.1);
            assert!(!bench.it.is_in_vain(&outdated), "{before:?}");
        }
    }

    #[test]
    fn what_was_wrong_at_first_is_still_what_is_back_after_another_try() {
        use ProcessorTrouble::{HalfReplaced, MicrophoneGone, NotRunning, Outdated, SoundOff};
        let again = Press::Step(Step::Again);
        let unavailable = Outcome::MicrophoneUnavailable;
        let passing = [
            AudioState::Ready,
            AudioState::Connecting,
            MicrophoneGone.into_state(),
            SoundOff.into_state(),
        ];
        let mut cases = vec![
            // It looks well, because nothing has recorded for long enough.
            (
                Errand::Repair,
                NotRunning,
                Outcome::Failed,
                AudioState::Ready,
            ),
            // What is half replaced is the very one that did not run.
            (
                Errand::Repair,
                NotRunning,
                Outcome::Failed,
                HalfReplaced.into_state(),
            ),
            (
                Errand::Update,
                Outdated,
                Outcome::Failed,
                HalfReplaced.into_state(),
            ),
        ];
        for between in passing {
            cases.push((Errand::Repair, NotRunning, unavailable, between.clone()));
            cases.push((Errand::Update, Outdated, unavailable, between));
        }
        for (errand, wrong, first, between) in cases {
            let case = format!("{wrong:?}, {first:?}, {between:?}");
            let wrong = wrong.into_state();
            let mut bench = Bench::new(wrong.clone());
            bench.begin(errand);
            // What the state goes through meanwhile says nothing.
            bench.state = AudioState::NotAttached;
            bench.pass(1.0);
            bench.end(first, between);
            bench.pass(LOOKS_AT_MOST_S);
            assert!(!bench.it.is_in_vain(&wrong), "{case}");
            bench.script().state = State::Working(Stage::Asking);
            if bench.state == HalfReplaced.into_state() {
                // From the banner it is a question of its own.
                bench.press(Press::Close);
                bench.begin(Errand::Repair);
            } else {
                assert_eq!(bench.press(again.clone()), Some(Act::Begun), "{case}");
            }
            bench.end(Outcome::WentBack, AudioState::Connecting);
            bench.state = wrong.clone();
            bench.pass(LOOKS_AT_MOST_S);
            let remedy = bench.it.offer(&wrong).remedy;
            assert_eq!(remedy, Some(Remedy::Folder), "{case}");
        }
    }

    #[test]
    fn what_was_wrong_before_it_was_put_right_says_nothing_about_a_later_repair() {
        let not_running = ProcessorTrouble::NotRunning.into_state();
        let half = ProcessorTrouble::HalfReplaced.into_state();
        let outdated = ProcessorTrouble::Outdated.into_state();
        let repaired = |bench: &mut Bench| {
            bench.begin(Errand::Repair);
            bench.end(Outcome::FINISHED, AudioState::Ready);
            bench.pass(LOOKS_AT_LEAST_S);
            bench.press(Press::Close);
        };
        let by_others = |bench: &mut Bench, state| {
            bench.state = state;
            bench.pass(1.0);
        };
        let ways: [&dyn Fn(&mut Bench); 3] = [
            &repaired,
            &|bench| by_others(bench, AudioState::Running),
            &|bench| by_others(bench, AudioState::NotAttached),
        ];
        for (number, put_right) in ways.into_iter().enumerate() {
            let mut bench = Bench::new(not_running.clone());
            bench.pass(0.1);
            put_right(&mut bench);
            // Somebody has begun to replace it in a terminal since.
            bench.state = half.clone();
            bench.begin(Errand::Repair);
            bench.end(Outcome::WentBack, outdated.clone());
            bench.pass(LOOKS_AT_LEAST_S);
            assert!(bench.it.is_in_vain(&outdated), "{number}");
        }
    }

    #[test]
    fn only_what_the_setup_put_back_stays_in_vain_while_it_looks_well() {
        let not_running = ProcessorTrouble::NotRunning.into_state();
        for outcome in [
            Outcome::FINISHED,
            Outcome::Failed,
            Outcome::MicrophoneUnavailable,
        ] {
            let mut bench = Bench::new(not_running.clone());
            bench.begin(Errand::Repair);
            bench.end(outcome, AudioState::Ready);
            bench.pass(LOOKS_AT_MOST_S);
            bench.state = not_running.clone();
            bench.pass(0.1);
            assert!(!bench.it.is_in_vain(&not_running), "{outcome:?}");
            let remedy = bench.it.offer(&not_running).remedy;
            assert_eq!(remedy, Some(Remedy::Repair), "{outcome:?}");
        }
    }

    #[test]
    fn an_update_in_vain_is_made_good_as_soon_as_the_microphone_is_in_order() {
        let outdated = ProcessorTrouble::Outdated.into_state();
        let mut bench = Bench::new(outdated.clone());
        bench.begin(Errand::Update);
        bench.end(Outcome::WentBack, outdated.clone());
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(bench.it.is_in_vain(&outdated));
        // That it is of another version would be seen without a recording.
        bench.state = AudioState::Ready;
        bench.pass(0.1);
        bench.state = outdated.clone();
        bench.pass(0.1);
        assert!(!bench.it.is_in_vain(&outdated));
        assert_eq!(bench.it.offer(&outdated).remedy, Some(Remedy::Update));
    }

    #[test]
    fn a_repair_that_did_not_get_to_work_was_not_in_vain() {
        let broken = ProcessorTrouble::Incomplete.into_state();
        for outcome in [
            Outcome::NotStarted,
            Outcome::Blocked,
            Outcome::Declined,
            Outcome::Stopped,
            Outcome::Unreadable,
            Outcome::MicrophoneUnavailable,
        ] {
            let mut bench = Bench::new(broken.clone());
            bench.begin(Errand::Repair);
            bench.end(outcome, broken.clone());
            bench.pass(LOOKS_AT_MOST_S);
            assert!(!bench.it.is_in_vain(&broken), "{outcome:?}");
            bench.press(Press::Close);
            let remedy = bench.it.offer(&broken).remedy;
            assert_eq!(remedy, Some(Remedy::Repair), "{outcome:?}");
        }
    }

    #[test]
    fn a_setup_that_was_not_started_sends_nobody_to_its_log() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::NotStarted, AudioState::NotAttached);
        assert!(says(&bench, Message::OverNotStarted { log: OWN_LOG }));
        let (log, again) = (Press::Step(Step::OwnLog), Press::Step(Step::Again));
        assert_eq!(bench.presses(), [Press::Close, log.clone(), again.clone()]);
        assert!(!says(&bench, Message::OverRepeated));
        bench.script().state = State::Working(Stage::Asking);
        assert_eq!(bench.press(again), Some(Act::Begun));
        bench.end(Outcome::NotStarted, AudioState::NotAttached);
        assert_eq!(bench.presses(), [Press::Close, log]);
        assert!(says(&bench, Message::OverRepeated));
        assert!(!says(&bench, Message::OverWithTheFolder { log: SETUP_LOG }));
    }

    #[test]
    fn a_repair_that_has_helped_makes_good_one_that_was_in_vain() {
        let broken = ProcessorTrouble::Incomplete.into_state();
        let in_vain = || {
            let mut bench = Bench::new(broken.clone());
            bench.begin(Errand::Repair);
            bench.end(Outcome::Failed, broken.clone());
            bench.pass(LOOKS_AT_LEAST_S);
            assert!(bench.it.is_in_vain(&broken));
            bench
        };
        // The next one gets further, even if not all the way.
        for after in [AudioState::Ready, ProcessorTrouble::NotRunning.into_state()] {
            let mut bench = in_vain();
            bench.script().state = State::Working(Stage::Testing);
            assert_eq!(bench.press(Press::Step(Step::Again)), Some(Act::Begun));
            bench.end(Outcome::FINISHED, after);
            bench.pass(LOOKS_AT_LEAST_S);
            assert!(!bench.it.is_in_vain(&broken));
            assert_eq!(bench.it.offer(&broken).remedy, Some(Remedy::Repair));
        }
        // Or it was put right in a terminal.
        for after in [AudioState::Running, AudioState::NotAttached] {
            let mut bench = in_vain();
            bench.state = after;
            bench.pass(0.1);
            assert!(!bench.it.is_in_vain(&broken));
        }
        // One whose result nobody could see says nothing either.
        let mut bench = in_vain();
        bench.script().state = State::Working(Stage::Testing);
        assert_eq!(bench.press(Press::Step(Step::Again)), Some(Act::Begun));
        bench.end(Outcome::FINISHED, AudioState::Connecting);
        bench.pass(LOOKS_AT_MOST_S);
        assert!(bench.it.is_in_vain(&broken));
        // What passes by says nothing.
        let mut bench = in_vain();
        bench.state = AudioState::Connecting;
        bench.pass(0.1);
        assert!(bench.it.is_in_vain(&broken));
    }

    #[test]
    fn a_page_that_is_closed_early_does_not_keep_what_a_repair_came_to_from_being_seen() {
        let broken = ProcessorTrouble::Incomplete.into_state();
        let mut bench = Bench::new(broken.clone());
        bench.begin(Errand::Repair);
        bench.end(Outcome::Failed, broken.clone());
        bench.press(Press::Close);
        assert!(bench.view(TEXTS).is_none());
        // The window has to look after itself until then.
        assert!(bench.it.is_awaited());
        // But nothing on display moves.
        assert!(!bench.it.moves());
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(bench.it.is_in_vain(&broken) && !bench.it.is_awaited());
    }

    #[test]
    fn a_removal_that_is_done_needs_no_second_look() {
        let mut bench = at(Errand::Remove);
        bench.begin(Errand::Remove);
        bench.end(Outcome::FINISHED, AudioState::Ready);
        assert!(says(&bench, Message::OverRemoved { name: NAME }));
        assert!(!says(&bench, Message::NowLooking) && !bench.it.moves());
    }

    #[test]
    fn a_removal_that_left_its_record_behind_is_tried_again_and_not_called_done() {
        for left in [ProcessorTrouble::Incomplete, ProcessorTrouble::HalfReplaced] {
            let left = left.into_state();
            let mut bench = Bench::new(left.clone());
            bench.begin(Errand::Remove);
            bench.end(Outcome::FINISHED, left.clone());
            // That can still be how it was before.
            assert!(says(&bench, Message::OverRemoved { name: NAME }));
            assert_eq!(bench.presses(), [Press::Close]);
            bench.pass(LOOKS_AT_LEAST_S);
            assert!(says(&bench, Message::OverNotRemoved));
            assert!(says(
                &bench,
                Message::OverFailedRemoving { name: "Deinklang" }
            ));
            let again = Press::Step(Step::Again);
            assert_eq!(bench.presses(), [Press::Close, again.clone()]);
            bench.script().state = State::Working(Stage::Asking);
            assert_eq!(bench.press(again), Some(Act::Begun));
            assert_eq!(bench.script().begun, [Job::Remove, Job::Remove]);
            // The second time it is something to look into.
            bench.end(Outcome::FINISHED, left);
            bench.pass(LOOKS_AT_LEAST_S);
            assert!(says(&bench, Message::OverRepeated));
        }
        // What becomes of the microphone later is not the result of this one.
        let mut bench = at(Errand::Remove);
        bench.begin(Errand::Remove);
        bench.end(Outcome::FINISHED, AudioState::NotAttached);
        bench.pass(LOOKS_AT_LEAST_S);
        bench.state = ProcessorTrouble::Incomplete.into_state();
        bench.pass(60.0);
        assert!(says(&bench, Message::OverRemoved { name: NAME }));
    }

    #[test]
    fn a_question_goes_when_there_is_nothing_left_to_ask_about() {
        let broken = ProcessorTrouble::Incomplete.into_state();
        for (press, before, gone) in [
            (
                Press::Remedy(Remedy::Repair),
                broken.clone(),
                vec![AudioState::NotAttached, AudioState::Ready],
            ),
            (
                Press::Remedy(Remedy::Update),
                ProcessorTrouble::Outdated.into_state(),
                vec![AudioState::NotAttached, AudioState::Ready],
            ),
            (Press::Remove, broken.clone(), vec![AudioState::NotAttached]),
            // What is newer is not replaced, wherever it is to go.
            (
                Press::Remedy(Remedy::Choose),
                broken,
                vec![
                    AudioState::NotAttached,
                    ProcessorTrouble::SoundOff.into_state(),
                    ProcessorTrouble::Newer.into_state(),
                ],
            ),
        ] {
            for after in gone {
                let mut bench = Bench::new(before.clone());
                bench.press(press.clone());
                // What passes by is no answer.
                bench.state = AudioState::Connecting;
                bench.pass(0.1);
                assert!(bench.view(TEXTS).is_some(), "{press:?}");
                // It was removed or repaired in a terminal.
                bench.state = after.clone();
                bench.pass(0.1);
                assert!(bench.view(TEXTS).is_none(), "{press:?} {after:?}");
                assert_eq!(bench.press_now(Press::Confirm), None);
                assert_eq!(begun(&bench), 0);
            }
        }
    }

    #[test]
    fn a_setup_that_never_ran_says_why_and_that_a_restart_can_bring_the_sound() {
        let silent = ProcessorTrouble::SoundOff.into_state();
        let mut bench = Bench::new(silent.clone());
        for _ in 0..3 {
            bench.begin(Errand::StartSound);
            bench.end(Outcome::Declined, silent.clone());
            assert!(says(&bench, Message::OverNoSound));
            assert!(says(&bench, Message::OverDeclined));
            assert!(says(&bench, Message::ProcessorSoundOffHere));
            assert!(says(&bench, Message::OverRestartForSound));
            assert!(!says(&bench, Message::OverSoundNotStartedAgain));
            assert!(!says(&bench, Message::OverRepeated));
            let again = Press::Step(Step::Again);
            assert_eq!(bench.presses(), [Press::Close, again]);
            bench.press(Press::Close);
        }
        for outcome in [Outcome::Blocked, Outcome::PartMissing, Outcome::NotStarted] {
            // Whatever the job was for, and only while it is true.
            for (errand, state) in [
                (Errand::StartSound, silent.clone()),
                (Errand::Remove, silent.clone()),
                (Errand::Remove, AudioState::Ready),
            ] {
                let mut bench = at(errand);
                bench.begin(errand);
                bench.end(outcome, state.clone());
                assert!(says(&bench, cause(errand, outcome, false, false)));
                let off = says(&bench, Message::ProcessorSoundOffHere);
                assert_eq!(off, state == silent, "{errand:?} {outcome:?}");
                let restart = says(&bench, Message::OverRestartForSound);
                assert_eq!(restart, state == silent, "{errand:?} {outcome:?}");
                // The setup has done nothing that would have to be looked at.
                let name = NAME;
                let microphone = "Mikrofon (in place)";
                assert!(!says(&bench, Message::NowOn { name, microphone }));
            }
        }
        // The second time the page names the restart anyway.
        let mut bench = at(Errand::StartSound);
        for again in [false, true] {
            bench.begin(Errand::StartSound);
            bench.end(Outcome::NotStarted, silent.clone());
            assert_eq!(says(&bench, Message::OverRepeated), again);
            assert_eq!(says(&bench, Message::OverRestartForSound), !again);
            bench.press(Press::Close);
        }
    }

    #[test]
    fn sound_that_runs_after_all_is_not_said_to_have_failed() {
        let silent = ProcessorTrouble::SoundOff.into_state();
        let (name, microphone) = (NAME, "Mikrofon (in place)");
        for (label, outcome) in OUTCOMES {
            if matches!(outcome, Outcome::Done { .. } | Outcome::AlreadyThere) {
                continue;
            }
            let mut bench = at(Errand::StartSound);
            bench.begin(Errand::StartSound);
            bench.end(outcome, silent.clone());
            bench.pass(LOOKS_AT_MOST_S);
            assert!(says(&bench, Message::OverNoSound), "{label}");
            // What passes by, or goes before the sound, is no news of it.
            for state in [
                AudioState::Connecting,
                ProcessorTrouble::Incomplete.into_state(),
            ] {
                bench.state = state;
                bench.pass(0.1);
                assert!(!says(&bench, Message::OverSound), "{label}");
            }
            bench.state = AudioState::Ready;
            bench.pass(0.1);
            let view = bench.view(TEXTS).unwrap();
            assert_eq!(view.title, TEXTS.say(Message::OverSound), "{label}");
            let now = TEXTS.say(Message::NowOn { name, microphone });
            assert_eq!(words(&view), [now], "{label}");
            assert_eq!(bench.presses(), [Press::Close], "{label}");
            // That does not become untrue while the state is another one for
            // a moment, but it does when the sound is gone again.
            bench.state = AudioState::Connecting;
            bench.pass(0.1);
            assert!(says(&bench, Message::OverSound), "{label}");
            bench.state = silent.clone();
            bench.pass(0.1);
            assert!(says(&bench, Message::OverNoSound), "{label}");
            let start = Press::Step(Step::Remedy(Remedy::StartSound));
            assert_eq!(bench.presses(), [Press::Close, start], "{label}");
        }
    }

    #[test]
    fn a_setup_that_was_ended_does_not_deny_the_sound_it_may_have_started() {
        for outcome in [Outcome::Stopped, Outcome::Failed] {
            let mut bench = at(Errand::StartSound);
            bench.begin(Errand::StartSound);
            // The audio side does not know it yet.
            bench.end(outcome, ProcessorTrouble::SoundOff.into_state());
            assert!(says(&bench, Message::WorkingSound), "{outcome:?}");
            bench.state = AudioState::Connecting;
            bench.pass(LOOKS_AT_MOST_S);
            assert!(says(&bench, Message::WorkingSound), "{outcome:?}");
            assert!(says(&bench, Message::NowUnknown), "{outcome:?}");
            bench.state = ProcessorTrouble::SoundOff.into_state();
            bench.pass(0.1);
            assert!(says(&bench, Message::OverNoSound), "{outcome:?}");
        }
    }

    #[test]
    fn sound_that_comes_back_after_another_job_leaves_what_is_in_place_now() {
        let start = Press::Step(Step::Remedy(Remedy::StartSound));
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        // The state from before the job says nothing about the sound now.
        bench.end(Outcome::SoundNotStarted, AudioState::NotAttached);
        assert!(says(&bench, Message::OverNoSound));
        assert_eq!(bench.presses(), [Press::Close, start]);
        assert!(bench.it.is_awaited(), "nobody would look again");
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(!bench.it.is_awaited());
        assert!(says(&bench, Message::OverSound));
        assert!(!says(&bench, Message::OverSoundNotStarted));
        assert!(says(&bench, Message::NowOnNone { name: NAME }));
        let set_up = Press::Step(Step::Remedy(Remedy::SetUp));
        assert_eq!(bench.presses(), [Press::Close, set_up.clone()]);
        // Back on the card.
        assert_eq!(bench.press(set_up), None);
        assert!(bench.view(TEXTS).is_none());

        // An unfinished installation hides whether there is sound.
        let mut bench = at(Errand::Repair);
        bench.begin(Errand::Repair);
        let broken = ProcessorTrouble::Incomplete.into_state();
        bench.end(Outcome::SoundNotStarted, broken);
        bench.pass(LOOKS_AT_MOST_S);
        assert!(says(&bench, Message::OverNoSound));
        assert!(says(&bench, Message::OverSoundNotStarted));
    }

    #[test]
    fn only_a_removal_that_left_something_is_said_to_have_failed_in_spite_of_its_word() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::FINISHED, ProcessorTrouble::Incomplete.into_state());
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(says(&bench, Message::OverSetUpBut));
        assert!(!says(&bench, Message::OverFailed));
    }

    #[test]
    fn a_record_that_cannot_be_read_is_followed_by_what_is_in_place_now() {
        let mut bench = at(Errand::Repair);
        bench.begin(Errand::Repair);
        bench.end(Outcome::Unreadable, AudioState::Ready);
        assert!(says(&bench, Message::NowLooking));
        bench.pass(LOOKS_AT_LEAST_S);
        let microphone = "Mikrofon (in place)";
        let name = NAME;
        assert!(says(&bench, Message::NowOn { name, microphone }));
    }

    fn attach_to(microphone: Option<&str>, consent: bool) -> Job {
        Job::Attach {
            microphone: microphone.map(str::to_owned),
            consent,
        }
    }

    #[test]
    fn after_a_repair_that_took_everything_back_the_same_microphone_is_set_up() {
        let nothing = AudioState::NotAttached;
        let nothing_ran = Outcome::NothingLoaded { consent: false };
        let begun = |bench: &Bench| bench.script().begun.last().cloned().unwrap();

        let mut bench = at(Errand::Repair);
        bench.begin(Errand::Repair);
        assert_eq!(begun(&bench), attach_to(None, false));
        bench.end(nothing_ran, nothing.clone());
        // Nothing is processed any more, and the window has forgotten which
        // microphone that was.
        bench.processed = None;
        bench.pass(LOOKS_AT_LEAST_S);
        bench.press(Press::Step(Step::Unsigned));
        assert_eq!(bench.press(Press::Allow), Some(Act::Begun));
        assert_eq!(begun(&bench), attach_to(Some("in place"), true));

        // And so on, also when it is tried again without the consent. The same
        // microphone in the same way is the same twice, whatever it is called.
        let too_long = Outcome::OutOfTime { consent: false };
        let mut bench = at(Errand::Repair);
        bench.begin(Errand::Repair);
        bench.end(too_long, nothing.clone());
        bench.processed = None;
        bench.pass(LOOKS_AT_LEAST_S);
        bench.script().state = State::Working(Stage::Asking);
        bench.press(Press::Step(Step::Again));
        assert_eq!(begun(&bench), attach_to(Some("in place"), false));
        bench.end(too_long, nothing.clone());
        bench.pass(LOOKS_AT_LEAST_S);
        let unsigned = Press::Step(Step::Unsigned);
        assert_eq!(bench.presses(), [Press::Close, unsigned]);

        // Nobody knows which one it was: the card asks.
        let mut bench = at(Errand::Repair);
        bench.processed = None;
        bench.begin(Errand::Repair);
        bench.end(nothing_ran, nothing);
        bench.pass(LOOKS_AT_LEAST_S);
        let choose = Press::Step(Step::Choose);
        assert_eq!(bench.presses(), [Press::Close, choose.clone()]);
        assert_eq!(bench.press(choose), None);
        assert!(bench.view(TEXTS).is_none());
    }

    #[test]
    fn a_question_whose_microphone_is_not_known_any_more_leads_back_to_the_card() {
        let broken = ProcessorTrouble::Incomplete.into_state();
        let mut bench = at(Errand::Repair);
        bench.processed = None;
        bench.begin(Errand::Repair);
        bench.end(Outcome::NothingLoaded { consent: false }, broken);
        bench.pass(LOOKS_AT_LEAST_S);
        bench.press(Press::Step(Step::Unsigned));
        // Somebody removes what is left meanwhile.
        bench.state = AudioState::NotAttached;
        assert_eq!(bench.press(Press::Allow), None);
        assert!(bench.view(TEXTS).is_none());
        assert_eq!(begun(&bench), 1);
    }

    #[test]
    fn trying_again_keeps_the_consent() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        let nothing_ran = Outcome::NothingLoaded { consent: false };
        bench.end(nothing_ran, AudioState::NotAttached);
        bench.pass(LOOKS_AT_LEAST_S);
        bench.press(Press::Step(Step::Unsigned));
        for outcome in [Outcome::OutOfTime { consent: true }, Outcome::Failed] {
            bench.script().state = State::Working(Stage::Asking);
            let press = bench.presses().pop().unwrap();
            assert_eq!(bench.press(press), Some(Act::Begun));
            let last = bench.script().begun.last().cloned();
            assert_eq!(last, Some(attach_to(Some("one"), true)));
            bench.end(outcome, AudioState::NotAttached);
            bench.pass(LOOKS_AT_LEAST_S);
            assert_eq!(bench.presses().last(), Some(&Press::Step(Step::Again)));
        }
    }

    #[test]
    fn who_has_given_the_consent_is_told_what_becomes_of_it() {
        let taken_back = Message::OverConsentTakenBack { name: NAME };
        for (consent, after, wanted) in [
            (true, AudioState::NotAttached, true),
            (false, AudioState::NotAttached, false),
            // Then it is taken back with the rest.
            (true, ProcessorTrouble::Incomplete.into_state(), false),
        ] {
            let mut bench = Bench::first();
            bench.begin(Errand::SetUp);
            let nothing_ran = Outcome::NothingLoaded { consent: false };
            bench.end(nothing_ran, AudioState::NotAttached);
            bench.pass(LOOKS_AT_LEAST_S);
            if consent {
                bench.press(Press::Step(Step::Unsigned));
                bench.press(Press::Allow);
                bench.end(Outcome::NothingLoaded { consent }, after.clone());
                assert!(!says(&bench, taken_back), "it has not been seen yet");
                bench.pass(LOOKS_AT_LEAST_S);
            }
            assert_eq!(says(&bench, taken_back), wanted, "{consent} {after:?}");
        }
    }

    #[test]
    fn a_microphone_that_does_not_come_back_is_no_dead_end() {
        let gone = ProcessorTrouble::MicrophoneGone.into_state();
        // The banner that says so has the way out.
        let mut bench = Bench::in_place(gone.clone());
        assert_eq!(bench.it.offer(&gone).remedy, Some(Remedy::Choose));
        bench.press(Press::Remedy(Remedy::Choose));
        assert!(says(&bench, Message::AskMoveTitle));
        // So has the page of a repair that cannot do without it.
        let broken = ProcessorTrouble::Incomplete.into_state();
        for outcome in [Outcome::NoSuchMicrophone, Outcome::MicrophoneUnavailable] {
            for state in [&broken, &gone] {
                let mut bench = Bench::in_place(broken.clone());
                bench.begin(Errand::Repair);
                bench.end(outcome, state.clone());
                bench.pass(LOOKS_AT_LEAST_S);
                assert_eq!(bench.press(Press::Step(Step::Choose)), None);
                assert!(says(&bench, Message::AskMoveTitle), "{outcome:?}");
            }
        }
    }

    /// The microphones to choose from on the page on display, and the one that is
    /// picked.
    fn listed(bench: &Bench) -> (Vec<String>, Option<String>) {
        let view = bench.view(TEXTS).unwrap();
        let list = view.lines.into_iter().find_map(|line| match line {
            Line::Microphones(listed) => Some(listed),
            _ => None,
        });
        let Listed { there, chosen, .. } = list.unwrap_or_default();
        (there.into_iter().map(|it| it.id).collect(), chosen)
    }

    /// Whether the last button of the page can be used.
    fn can_go_on(bench: &Bench) -> bool {
        bench.view(TEXTS).unwrap().buttons.last().unwrap().enabled
    }

    #[test]
    fn nothing_is_picked_until_the_user_picks() {
        let mut bench = at(Errand::Move);
        // Not even if there is only one to pick, and that is the default.
        for there in [&["in place", "one", "two"][..], &["in place", "two"]] {
            let there: Vec<_> = there.iter().copied().map(microphone).collect();
            bench.it.take_inputs(&there, Some("two".into()), bench.now);
            bench.press(Press::Remedy(Remedy::Choose));
            assert_eq!(listed(&bench).1, None);
            let view = bench.view(TEXTS).unwrap();
            let enabled: Vec<bool> = view.buttons.iter().map(|it| it.enabled).collect();
            assert_eq!(enabled, [true, false]);
            assert_eq!(bench.press(Press::Confirm), None);
            assert_eq!(begun(&bench), 0);
            assert!(says(&bench, Message::AskMoveTitle), "it is still asked");
            bench.press(Press::Pick("two".into()));
            assert_eq!(listed(&bench).1.as_deref(), Some("two"));
            assert!(can_go_on(&bench));
            bench.press(Press::Close);
        }
        // What the other pages ask about is there.
        bench.press(Press::Remove);
        assert!(can_go_on(&bench));
    }

    #[test]
    fn the_microphone_in_use_is_not_in_the_list() {
        for id in ["in place", "IN PLACE"] {
            let mut bench = at(Errand::Move);
            bench.processed = Some(microphone(id));
            bench.press(Press::Remedy(Remedy::Choose));
            assert_eq!(listed(&bench).0, ["one", "two"]);
            // Nor is it taken from anywhere else.
            bench.press(Press::Pick("in place".into()));
            assert!(!can_go_on(&bench));
            assert_eq!(bench.press(Press::Confirm), None);
            assert_eq!(begun(&bench), 0);
        }
        // Somebody moves it in a terminal, to the very one that is picked.
        let mut bench = at(Errand::Move);
        bench.press(Press::Remedy(Remedy::Choose));
        bench.press(Press::Pick("one".into()));
        bench.processed = Some(microphone("one"));
        assert_eq!(
            listed(&bench),
            (vec!["in place".into(), "two".into()], None)
        );
        assert!(!can_go_on(&bench));
        // If it is not known which one it is, none is kept from the user.
        bench.processed = None;
        assert_eq!(listed(&bench).0.len(), 3);
    }

    #[test]
    fn without_another_microphone_the_page_says_so_and_waits_for_one() {
        let mut bench = at(Errand::Move);
        bench.it.take_inputs(&[microphone("in place")], None, 0.0);
        bench.press(Press::Remedy(Remedy::Choose));
        assert!(says(&bench, Message::MoveNoOther));
        assert!(!can_go_on(&bench));
        let there = ["in place", "one"].map(microphone);
        bench.it.take_inputs(&there, None, bench.now);
        assert!(!says(&bench, Message::MoveNoOther));
        assert_eq!(listed(&bench), (vec!["one".into()], None));
    }

    #[test]
    fn the_job_names_the_picked_microphone_and_not_the_one_before() {
        let mut bench = at(Errand::Move);
        bench.press(Press::Remedy(Remedy::Choose));
        let (name, microphone) = (NAME, "Mikrofon (in place)");
        assert!(says(&bench, Message::AskMove { name, microphone }));
        bench.press(Press::Pick("one".into()));
        bench.press(Press::Pick("two".into()));
        assert!(matches!(
            bench.it.label(&Press::Confirm),
            Message::SetUpStart
        ));
        assert_eq!(bench.press(Press::Confirm), Some(Act::Begun));
        assert_eq!(bench.script().begun, [attach_to(Some("two"), false)]);
        let microphone = "Mikrofon (two)";
        assert!(says(&bench, Message::WorkingOnMicrophone { microphone }));
        // Also once more, and with the consent.
        bench.end(Outcome::Declined, AudioState::Ready);
        bench.script().state = State::Working(Stage::Asking);
        bench.press(Press::Step(Step::Again));
        let nothing_ran = Outcome::NothingLoaded { consent: false };
        bench.end(nothing_ran, AudioState::NotAttached);
        bench.pass(LOOKS_AT_LEAST_S);
        bench.press(Press::Step(Step::Unsigned));
        bench.press(Press::Allow);
        let two = Some("two");
        let jobs = [false, false, true].map(|consent| attach_to(two, consent));
        assert_eq!(bench.script().begun, jobs);
    }

    #[test]
    fn a_picked_one_that_is_unplugged_is_not_swapped_for_another() {
        let mut bench = at(Errand::Move);
        bench.press(Press::Remedy(Remedy::Choose));
        bench.press(Press::Pick("one".into()));
        let there = ["in place", "one", "two"].map(microphone);
        let without = ["in place", "two"].map(microphone);
        bench
            .it
            .take_inputs(&without, Some("two".into()), bench.now);
        assert_eq!(listed(&bench), (vec!["two".into()], None));
        assert!(!can_go_on(&bench));
        assert_eq!(bench.press(Press::Confirm), None);
        assert_eq!(begun(&bench), 0);
        // It is the one the user wants, so it is picked again once it is back. But
        // that is new, and takes no press that was under way.
        bench.it.take_inputs(&there, Some("two".into()), bench.now);
        assert_eq!(listed(&bench).1.as_deref(), Some("one"));
        assert_eq!(bench.press_now(Press::Confirm), None);
        assert_eq!(bench.press(Press::Confirm), Some(Act::Begun));
        assert_eq!(bench.script().begun, [attach_to(Some("one"), false)]);
    }

    #[test]
    fn a_pick_does_not_reach_the_card() {
        let mut bench = at(Errand::Move);
        bench.press(Press::Remedy(Remedy::Choose));
        bench.press(Press::Pick("two".into()));
        bench.press(Press::Close);
        // Another look has none either.
        bench.press(Press::Remedy(Remedy::Choose));
        assert_eq!(listed(&bench).1, None);
        bench.press(Press::Pick("two".into()));
        bench.state = AudioState::NotAttached;
        bench.pass(0.1);
        assert!(bench.view(TEXTS).is_none());
        assert_eq!(bench.it.chosen(), Some(&microphone("in place")));
        // And what is marked there is no pick.
        bench.press(Press::Pick("one".into()));
        bench.state = AudioState::Ready;
        bench.press(Press::Remedy(Remedy::Choose));
        assert_eq!(listed(&bench).1, None);
    }

    #[test]
    fn a_microphone_is_picked_on_no_other_page() {
        let mut bench = at(Errand::Move);
        bench.press(Press::Remove);
        let before = bench.it.chosen().cloned();
        bench.press(Press::Pick("two".into()));
        assert_eq!(bench.it.chosen().cloned(), before);
        bench.press(Press::Close);
        bench.press(Press::Remedy(Remedy::Choose));
        assert_eq!(listed(&bench).1, None);
    }

    #[test]
    fn choose_leads_to_the_card_only_where_nothing_is_set_up() {
        let choose = Press::Step(Step::Choose);
        for (errand, outcome, state, page) in [
            (
                Errand::SetUp,
                Outcome::ShutsOut,
                AudioState::NotAttached,
                false,
            ),
            (
                Errand::Move,
                Outcome::NothingLoaded { consent: true },
                AudioState::NotAttached,
                false,
            ),
            (Errand::Move, Outcome::WentBack, AudioState::Ready, true),
            (
                Errand::Repair,
                Outcome::ShutsOut,
                ProcessorTrouble::Incomplete.into_state(),
                true,
            ),
        ] {
            let mut bench = at(errand);
            bench.begin(errand);
            bench.end(outcome, state);
            bench.pass(LOOKS_AT_LEAST_S);
            assert_eq!(bench.press(choose.clone()), None);
            assert_eq!(bench.view(TEXTS).is_some(), page, "{errand:?}");
            assert!(!page || says(&bench, Message::AskMoveTitle));
        }
    }

    #[test]
    fn a_move_that_went_back_offers_another_choice() {
        let mut bench = at(Errand::Move);
        for _ in 0..2 {
            bench.begin(Errand::Move);
            bench.end(Outcome::WentBack, AudioState::Ready);
            bench.pass(LOOKS_AT_LEAST_S);
            let (name, microphone) = (NAME, "Mikrofon (in place)");
            assert!(says(&bench, Message::OverNotSetUp));
            assert!(says(&bench, Message::NowOn { name, microphone }));
            let folder = Press::Step(Step::Remedy(Remedy::Folder));
            let choose = Press::Step(Step::Choose);
            assert_eq!(bench.presses(), [Press::Close, folder, choose]);
            bench.press(Press::Close);
        }
    }

    #[test]
    fn after_a_move_the_voice_chat_is_to_be_changed_too() {
        let microphone = "Mikrofon (two)";
        let change = Message::OverMovedCall { microphone };
        let mut bench = at(Errand::Move);
        bench.begin(Errand::Move);
        bench.end(Outcome::FINISHED, AudioState::Ready);
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(says(&bench, Message::OverSetUp { microphone }));
        assert!(says(&bench, change));
        assert!(!says(&bench, Message::OverBackToTheCall));
        // It is as new as after the first set-up.
        let calibrate = Press::Step(Step::Calibrate);
        assert_eq!(bench.presses(), [Press::Close, calibrate]);
        assert!(bench.view(TEXTS).unwrap().lines.contains(&Line::Level));

        let mut bench = Bench::first();
        bench.press(Press::Pick("two".into()));
        bench.begin(Errand::SetUp);
        bench.end(Outcome::FINISHED, AudioState::Ready);
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(!says(&bench, change));
        assert!(says(&bench, Message::OverBackToTheCall));
    }

    #[test]
    fn a_repair_that_finishes_a_move_says_which_microphone_the_voice_chat_needs() {
        let (name, microphone) = (NAME, "Mikrofon (two)");
        let mut bench = at(Errand::Move);
        bench.begin(Errand::Move);
        bench.end(
            Outcome::Stopped,
            ProcessorTrouble::HalfReplaced.into_state(),
        );
        // The record names the new one by then.
        bench.processed = Some(super::testing::microphone("two"));
        bench.pass(LOOKS_AT_LEAST_S);
        bench.script().state = State::Working(Stage::Asking);
        bench.press(Press::Step(Step::Remedy(Remedy::Repair)));
        assert!(says(&bench, Message::AskRepair { name, microphone }));
        assert_eq!(bench.press(Press::Confirm), Some(Act::Begun));
        bench.end(Outcome::FINISHED, AudioState::Ready);
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(says(&bench, Message::OverSetUp { microphone }));
        assert!(says(&bench, Message::OverRepairedCall { microphone }));
        assert!(!says(&bench, Message::OverBackToTheCallNow));

        // An update stays on the microphone the voice chat is on.
        let mut bench = at(Errand::Update);
        bench.begin(Errand::Update);
        bench.end(Outcome::FINISHED, AudioState::Ready);
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(says(&bench, Message::OverBackToTheCallNow));
    }

    #[test]
    fn a_repair_in_vain_is_not_held_against_another_microphone() {
        let not_running = ProcessorTrouble::NotRunning.into_state();
        for (looked, outcome, in_vain) in [
            (true, Outcome::FINISHED, false),
            (true, Outcome::WentBack, true),
            // What the repair came to has not been seen yet.
            (false, Outcome::FINISHED, false),
            (false, Outcome::WentBack, true),
        ] {
            let mut bench = Bench::in_place(not_running.clone());
            bench.begin(Errand::Repair);
            bench.end(Outcome::Failed, not_running.clone());
            if looked {
                bench.pass(LOOKS_AT_LEAST_S);
                assert!(bench.it.is_in_vain(&not_running));
            }
            bench.press(Press::Close);
            // As quickly as the pages allow it.
            bench.script().state = State::Working(Stage::Asking);
            bench.press(Press::Remedy(Remedy::Choose));
            bench.press_now(Press::Pick("two".into()));
            assert_eq!(bench.press(Press::Confirm), Some(Act::Begun));
            assert_eq!(bench.it.is_in_vain(&not_running), looked);
            bench.end(outcome, AudioState::Connecting);
            bench.pass(0.1);
            bench.state = not_running.clone();
            bench.pass(LOOKS_AT_MOST_S);
            assert_eq!(bench.it.is_in_vain(&not_running), in_vain, "{outcome:?}");
            let remedy = if in_vain {
                Remedy::Folder
            } else {
                Remedy::Repair
            };
            assert_eq!(bench.it.offer(&not_running).remedy, Some(remedy));
        }
    }

    #[test]
    fn what_was_wrong_with_the_one_before_is_not_what_a_later_repair_brings_back() {
        let half = ProcessorTrouble::HalfReplaced.into_state();
        let outdated = ProcessorTrouble::Outdated.into_state();
        let mut bench = Bench::in_place(ProcessorTrouble::NotRunning.into_state());
        bench.begin(Errand::Move);
        bench.end(Outcome::FINISHED, AudioState::Ready);
        bench.pass(LOOKS_AT_LEAST_S);
        bench.press(Press::Close);
        bench.state = half;
        bench.begin(Errand::Repair);
        bench.end(Outcome::WentBack, outdated.clone());
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(bench.it.is_in_vain(&outdated));
    }

    #[test]
    fn the_state_from_before_the_job_is_not_taken_for_its_result() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        // The audio side still shows what was there before.
        bench.end(Outcome::FINISHED, AudioState::NotAttached);
        bench.pass(1.0);
        let on_none = Message::NowOnNone { name: NAME };
        assert!(says(&bench, Message::NowLooking) && !says(&bench, on_none));
        assert!(says(&bench, Message::WorkingAttach));
        assert_eq!(bench.presses(), [Press::Close]);
        assert!(bench.it.moves());
        // Then it is on its way.
        bench.state = AudioState::Connecting;
        bench.pass(3.0);
        assert!(says(&bench, Message::NowLooking));
        bench.state = AudioState::Ready;
        bench.pass(0.1);
        assert!(!says(&bench, Message::NowLooking));
        assert!(!bench.it.moves());
        // What is known stays known.
        bench.state = AudioState::Connecting;
        bench.pass(0.1);
        assert!(!says(&bench, Message::NowLooking));

        // Nobody waits for ever.
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::Stopped, AudioState::Connecting);
        bench.pass(LOOKS_AT_MOST_S - 0.2);
        assert!(says(&bench, Message::NowLooking));
        bench.pass(0.3);
        assert!(says(&bench, Message::NowUnknown));
    }

    #[test]
    fn what_is_there_now_is_said_from_the_state_and_not_from_the_outcome() {
        for (state, wanted) in [
            (AudioState::NotAttached, Message::NowOnNone { name: NAME }),
            (
                AudioState::Ready,
                Message::NowOn {
                    name: NAME,
                    microphone: "Mikrofon (one)",
                },
            ),
        ] {
            for outcome in [Outcome::WentBack, Outcome::Stopped, Outcome::Failed] {
                let mut bench = Bench::first();
                bench.begin(Errand::SetUp);
                bench.end(outcome, state.clone());
                bench.pass(LOOKS_AT_LEAST_S);
                assert!(says(&bench, wanted), "{outcome:?} {state:?}");
            }
        }
        let trouble = ProcessorTrouble::SoundOff;
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::FINISHED, trouble.clone().into_state());
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(says(&bench, Message::OverSetUpBut));
        assert!(says(&bench, Message::ProcessorSoundOffHere));
        assert!(
            bench
                .presses()
                .contains(&Press::Step(Step::Remedy(Remedy::StartSound)))
        );
        // The other way round: said to be removed, and still there.
        let mut bench = at(Errand::Remove);
        bench.begin(Errand::Remove);
        bench.end(Outcome::Failed, AudioState::Ready);
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(says(&bench, Message::OverNotRemoved));
        // That something is left half done is only said where it is.
        assert!(says(&bench, Message::OverFailed));
        let mut bench = at(Errand::Remove);
        bench.begin(Errand::Remove);
        bench.end(Outcome::Failed, ProcessorTrouble::Incomplete.into_state());
        assert!(
            !says(&bench, Message::OverFailedRemoving { name: "Deinklang" }),
            "not seen yet"
        );
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(says(
            &bench,
            Message::OverFailedRemoving { name: "Deinklang" }
        ));
    }

    #[test]
    fn a_removal_that_was_ended_when_all_was_off_has_worked() {
        for outcome in [Outcome::Stopped, Outcome::Failed] {
            let mut bench = at(Errand::Remove);
            bench.begin(Errand::Remove);
            bench.end(outcome, AudioState::NotAttached);
            let not_removed = Message::OverNotRemoved;
            assert!(!says(&bench, not_removed), "nobody has looked yet");
            bench.pass(LOOKS_AT_LEAST_S);
            assert!(!says(&bench, not_removed), "{outcome:?}");
            assert!(says(&bench, Message::OverRemoved { name: NAME }));
            assert!(says(&bench, Message::NowOnNone { name: NAME }));
            assert_eq!(bench.presses(), [Press::Close], "{outcome:?}");
        }
    }

    #[test]
    fn nothing_was_changed_is_only_said_where_the_setup_refuses_before_it_begins() {
        for language in Language::ALL {
            let texts = Texts::new(language);
            let promise = match language {
                Language::En => "Nothing was changed",
                Language::De => "nichts verändert",
            };
            for (_, outcome) in OUTCOMES {
                for errand in ERRANDS {
                    let refused = matches!(
                        outcome,
                        Outcome::Declined
                            | Outcome::MicrophoneDenied
                            | Outcome::NoSuchMicrophone
                            | Outcome::NewerInstalled
                            | Outcome::PartMissing
                            | Outcome::NotStarted
                            | Outcome::PlaceRefused
                            | Outcome::Unreadable
                    );
                    let said = texts.say(cause(errand, outcome, false, false));
                    assert!(refused || !said.contains(promise), "{outcome:?}: {said}");
                }
            }
        }
    }

    #[test]
    fn the_calibration_is_offered_after_a_new_microphone_once_it_answers() {
        let calibrate = Press::Step(Step::Calibrate);
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::FINISHED, AudioState::Ready);
        assert_eq!(bench.presses(), [Press::Close]);
        bench.pass(LOOKS_AT_LEAST_S);
        assert_eq!(bench.presses(), [Press::Close, calibrate.clone()]);
        let view = bench.view(TEXTS).unwrap();
        assert!(view.lines.contains(&Line::Level));
        assert_eq!(view.buttons[0].label, TEXTS.say(Message::Later));
        assert_eq!(bench.press(calibrate.clone()), Some(Act::Calibrate));
        assert!(bench.view(TEXTS).is_none());

        // Not where nothing arrives, and not after a repair: it has been done.
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::FINISHED, ProcessorTrouble::NotRunning.into_state());
        bench.pass(LOOKS_AT_LEAST_S);
        assert!(!bench.presses().contains(&calibrate));
        let mut bench = at(Errand::Repair);
        bench.begin(Errand::Repair);
        bench.end(Outcome::FINISHED, AudioState::Ready);
        bench.pass(LOOKS_AT_LEAST_S);
        assert_eq!(bench.presses(), [Press::Close]);
        assert!(!bench.view(TEXTS).unwrap().lines.contains(&Line::Level));
    }

    #[test]
    fn some_programs_that_get_the_voice_unprocessed_are_told_of() {
        let reach = Reach::NotEvery;
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(
            Outcome::Done {
                reach,
                tested: true,
            },
            AudioState::Ready,
        );
        bench.pass(LOOKS_AT_LEAST_S);
        let microphone = "Mikrofon (one)";
        assert!(says(&bench, Message::InPlaceNotForAll { microphone }));
    }

    #[test]
    fn the_default_microphone_is_chosen_until_the_user_chooses() {
        let there = [microphone("one"), microphone("two")];
        let mut it = Bench::new(AudioState::NotAttached).it;
        let chosen = |it: &SettingUp| it.chosen().map(|it| it.id.clone());
        it.take_inputs(&there, Some("two".into()), 0.0);
        assert_eq!(chosen(&it).as_deref(), Some("two"));
        assert_eq!(it.default(), Some("two"));
        it.take_inputs(&there, Some("one".into()), 0.0);
        assert_eq!(chosen(&it).as_deref(), Some("one"));
        let state = AudioState::NotAttached;
        it.press(Press::Pick("two".into()), 0.0, &state, None);
        it.take_inputs(&there, Some("one".into()), 0.0);
        assert_eq!(chosen(&it).as_deref(), Some("two"));
    }

    #[test]
    fn a_mark_that_moves_by_itself_is_not_set_up_by_a_press_that_was_meant_for_another() {
        let there = [microphone("one"), microphone("two")];
        let two = || Some("two".into());
        let mut bench = Bench::first();
        bench.pass(5.0);
        // A headset is plugged in, just as the user presses the button.
        bench.it.take_inputs(&there, two(), bench.now);
        bench.now += 0.01;
        assert_eq!(bench.press_now(Press::SetUp), None);
        assert_eq!(begun(&bench), 0);
        // The same list again is nothing new.
        bench.now += TAKES_NO_PRESS_S;
        bench.it.take_inputs(&there, two(), bench.now);
        assert_eq!(bench.press_now(Press::SetUp), Some(Act::Begun));
        assert_eq!(bench.script().begun, [attach_to(Some("two"), false)]);
        // And the page says which one it is, while Windows still asks.
        let microphone = "Mikrofon (two)";
        assert!(says(&bench, Message::WorkingOnMicrophone { microphone }));
    }

    #[test]
    fn one_that_was_unplugged_is_not_swapped_for_another() {
        let there = [microphone("one"), microphone("two")];
        for by_the_user in [false, true] {
            let mut bench = Bench::first();
            if by_the_user {
                bench.press(Press::Pick("one".into()));
            }
            bench.it.take_inputs(&there[1..], Some("two".into()), 0.0);
            assert_eq!(bench.it.chosen(), None);
            // Nor is it set up by a click that comes a moment too late.
            assert_eq!(bench.press(Press::SetUp), None);
            assert_eq!(begun(&bench), 0);
            bench.it.take_inputs(&there, Some("two".into()), 0.0);
            assert_eq!(bench.it.chosen(), Some(&there[0]));
        }
    }

    #[test]
    fn without_a_default_nobody_is_chosen_among_several() {
        let there = [microphone("one"), microphone("two")];
        let mut it = Bench::new(AudioState::NotAttached).it;
        it.take_inputs(&there, None, 0.0);
        assert_eq!(it.chosen(), None);
        it.take_inputs(&there[..1], None, 0.0);
        assert_eq!(it.chosen(), Some(&there[0]));
        // A default that is not in the list is none.
        let mut it = Bench::new(AudioState::NotAttached).it;
        it.take_inputs(&there, Some("three".into()), 0.0);
        assert_eq!(it.chosen(), None);
    }

    #[test]
    fn a_setup_at_work_says_how_far_it_is_and_when_it_takes_long() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        let setup = explain::SETUP_FILE;
        // However long the question of Windows is on display.
        bench.pass(500.0);
        assert!(says(&bench, Message::StageAskingWhere { setup }));
        assert!(!says(&bench, Message::WorkingOn));
        assert!(!says(&bench, Message::WorkingVeryLate { name: NAME }));
        let trying = Stage::Trying { n: 2, of: 4 };
        bench.script().state = State::Working(trying);
        bench.pass(0.1);
        assert!(says(&bench, Message::StageTrying { n: 2, of: 4 }));
        assert!(says(&bench, Message::WorkingOn));
        // Besides the microphone.
        assert_eq!(words(&bench.view(TEXTS).unwrap()).len(), 3);
        bench.pass(45.0);
        assert!(says(&bench, Message::WorkingSeconds { seconds: 45 }));
        // The card speaks of less than a minute, so that is where it gets long.
        assert!(!says(&bench, Message::WorkingLateTrying));
        bench.pass(60.0 - 45.0);
        assert!(says(&bench, Message::WorkingLateTrying));
        let time = Message::WorkingMinutes {
            minutes: 1,
            seconds: 0,
        };
        assert!(says(&bench, time));
        // The setup begins nothing new after three minutes and was seen to take
        // five: until then nothing is wrong.
        bench.pass(300.0 - 60.0);
        assert!(says(&bench, Message::WorkingLateTrying));
        bench.pass(VERY_LATE_S - 300.0);
        assert!(says(&bench, Message::WorkingVeryLate { name: NAME }));
        assert!(!says(&bench, Message::WorkingLateTrying));
    }

    #[test]
    fn only_a_setup_that_has_several_ways_to_try_is_said_to_need_them() {
        for errand in ERRANDS {
            let mut bench = at(errand);
            bench.begin(errand);
            bench.script().state = State::Working(Stage::Preparing);
            bench.pass(0.1);
            bench.pass(LATE_S);
            let tries = says(&bench, Message::WorkingLateTrying);
            assert_eq!(tries, attaches(errand), "{errand:?}");
            assert_eq!(says(&bench, Message::WorkingLate), !tries, "{errand:?}");
        }
        // Nobody knows what somebody else's is for.
        let mut bench = Bench::new(AudioState::SettingUp(Stage::Testing));
        bench.pass(0.0);
        bench.pass(LATE_S);
        assert!(says(&bench, Message::WorkingLate));
    }

    #[test]
    fn each_errand_says_what_its_stages_are() {
        for (errand, preparing) in [
            (Some(Errand::SetUp), Some(Message::StageChecking)),
            (Some(Errand::Repair), Some(Message::StageChecking)),
            (Some(Errand::Remove), Some(Message::StagePreparing)),
            (Some(Errand::StartSound), None),
            // Somebody else's can be of any kind.
            (None, Some(Message::StagePreparing)),
        ] {
            assert_eq!(line_of(Stage::Preparing, errand), preparing, "{errand:?}");
            assert_eq!(line_of(Stage::Asking, errand), Some(Message::StageAsking));
        }
    }

    #[test]
    fn a_setup_somebody_else_began_is_watched_and_ends_by_itself() {
        let mut bench = Bench::new(AudioState::Ready);
        bench.press(Press::Remove);
        bench.state = AudioState::SettingUp(Stage::Testing);
        assert!(bench.pass(0.1).another);
        // What the window has asked would come to nothing.
        assert!(says(&bench, Message::WorkingForeign));
        assert!(says(&bench, Message::StageTesting));
        assert!(bench.it.is_at_work() && bench.it.moves());
        assert!(bench.it.working().is_none());
        assert!(!bench.pass(1.0).another, "it is told once");
        assert_eq!(bench.press(Press::Remove), None);
        bench.state = AudioState::Ready;
        bench.pass(0.1);
        assert!(bench.view(TEXTS).is_none() && !bench.it.is_at_work());
        assert_eq!(begun(&bench), 0);
    }

    #[test]
    fn what_came_of_a_job_stays_to_be_read_when_another_setup_begins() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(
            Outcome::NothingLoaded { consent: false },
            AudioState::NotAttached,
        );
        bench.pass(LOOKS_AT_MOST_S + 1.0);
        bench.state = AudioState::SettingUp(Stage::Testing);
        assert!(!bench.pass(0.1).another);
        assert!(says(&bench, Message::OverNothingLoaded { name: NAME }));
        bench.press(Press::Close);
        bench.pass(0.1);
        assert!(says(&bench, Message::WorkingForeign));
    }

    #[test]
    fn the_setup_that_was_in_the_way_is_watched_until_it_is_done() {
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::AlreadyWorking, AudioState::Connecting);
        // Its beat has not been seen yet.
        assert!(says(&bench, Message::OverAlreadyWorking { name: NAME }));
        bench.state = AudioState::SettingUp(Stage::Testing);
        assert!(bench.pass(1.0).another);
        assert!(says(&bench, Message::WorkingForeign));
        assert!(says(&bench, Message::StageTesting));
        bench.state = AudioState::NotAttached;
        bench.pass(60.0);
        assert!(bench.view(TEXTS).is_none());
        // The card is back, and takes no press that was meant for something else.
        assert_eq!(bench.press_now(Press::SetUp), None);
        bench.script().state = State::Working(Stage::Asking);
        assert_eq!(bench.press(Press::SetUp), Some(Act::Begun));
    }

    #[test]
    fn what_the_window_did_itself_is_not_taken_for_somebody_elses() {
        let working = AudioState::SettingUp(Stage::PuttingBack);
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.state = working.clone();
        assert!(!bench.pass(1.0).another);
        bench.end(Outcome::Failed, working.clone());
        bench.press(Press::Close);
        assert!(!bench.pass(0.1).another, "the state lags behind");
        assert!(bench.pass(LOOKS_AT_MOST_S).another);

        // One that never ran cannot be what is seen at work.
        for outcome in [Outcome::Declined, Outcome::NotStarted] {
            let mut bench = Bench::first();
            bench.begin(Errand::SetUp);
            bench.end(outcome, AudioState::NotAttached);
            bench.press(Press::Close);
            bench.state = working.clone();
            assert!(bench.pass(0.1).another, "{outcome:?}");
        }

        // The one that was in the way goes on.
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.end(Outcome::AlreadyWorking, working);
        bench.press(Press::Close);
        bench.pass(0.1);
        assert!(bench.it.is_at_work());
        assert!(says(&bench, Message::WorkingForeign));
    }

    #[test]
    fn what_cannot_be_read_gets_no_job() {
        for reason in [Unread::InUse, Unread::Newer, Unread::Damaged] {
            let state = ProcessorTrouble::Unreadable(reason).into_state();
            let mut bench = Bench::new(state.clone());
            let offer = bench.it.offer(&state);
            assert!(!offer.removes);
            if let Some(remedy) = offer.remedy {
                assert_eq!(bench.press(Press::Remedy(remedy)), Some(Act::SetupFolder));
            }
            assert_eq!(begun(&bench), 0);
        }
    }

    #[test]
    fn what_speaks_against_it_is_asked_while_it_matters_and_not_all_the_time() {
        let mut bench = Bench::new(AudioState::Ready);
        bench.script().warning = Some(Warning::BlocksUnsigned);
        bench.pass(10.0);
        assert_eq!(bench.it.warning(), None);
        let mut bench = Bench::first();
        bench.pass(0.0);
        bench.script().warning = Some(Warning::PartMissing);
        bench.pass(ASKS_EVERY_S / 2.0);
        assert_eq!(bench.it.warning(), None);
        bench.pass(ASKS_EVERY_S / 2.0);
        assert_eq!(bench.it.warning(), Some(Warning::PartMissing));
    }

    #[test]
    fn what_is_not_on_display_cannot_be_pressed() {
        // Nor what the page before had.
        let mut bench = Bench::new(AudioState::Ready);
        for press in [
            Press::Confirm,
            Press::Allow,
            Press::Close,
            Press::Step(Step::Again),
            Press::Step(Step::Calibrate),
        ] {
            assert_eq!(bench.press(press), None);
        }
        bench.press(Press::Remove);
        for press in [
            Press::Allow,
            Press::Step(Step::Again),
            Press::SetUp,
            Press::Remedy(Remedy::StartSound),
        ] {
            assert_eq!(bench.press(press), None);
            assert!(says(&bench, Message::AskRemove { name: NAME }));
        }
        assert_eq!(begun(&bench), 0);
    }

    #[test]
    fn what_cannot_be_shown_has_no_button() {
        let mut bench = Bench::first();
        bench.script().folder = None;
        bench.begin(Errand::SetUp);
        bench.end(Outcome::ShutsOut, AudioState::NotAttached);
        bench.pass(LOOKS_AT_LEAST_S);
        let folder = Press::Step(Step::Remedy(Remedy::Folder));
        assert!(!bench.presses().contains(&folder));
        assert!(!says(&bench, Message::OverWithTheFolder { log: SETUP_LOG }));
        bench.press(Press::Close);
        bench.begin(Errand::SetUp);
        bench.end(Outcome::PlaceRefused, AudioState::NotAttached);
        assert!(bench.presses().contains(&Press::Step(Step::OwnLog)));
        assert_eq!(bench.press(Press::Step(Step::OwnLog)), Some(Act::OwnLog));
        // The banner has none either.
        let damaged = ProcessorTrouble::Unreadable(Unread::Damaged).into_state();
        assert_eq!(bench.it.offer(&damaged).remedy, None);
        bench.script().folder = Some("setup".into());
        assert_eq!(bench.it.offer(&damaged).remedy, Some(Remedy::Folder));
        // There is no such log.
        bench.it.pass(bench.now, &bench.state, false, false);
        assert_eq!(bench.presses(), [Press::Close]);
    }
}
