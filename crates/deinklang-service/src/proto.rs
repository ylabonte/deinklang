//! What the window and the service say to each other.
//!
//! Nothing here is a sentence for the user. Whoever shows something to the
//! user knows their language and finds the words; the service only says
//! what is the case. That keeps what crosses this line the same whatever
//! language either side speaks.

use deinklang_engine::{InputDevice, MeterSnapshot};

use crate::analysis::POINTS;
use crate::attach::{Reach, Stage};
use crate::config::{self, Config};
use crate::wizard::Phase;

/// How the audio side is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioState {
    /// Waiting for the audio system or the device.
    Connecting,
    /// Audio is flowing. For a microphone that is processed in place:
    /// another program is recording from it, and gets it processed.
    Running,
    /// Everything is in place, and no other program is recording: the
    /// processing starts with the first that does.
    Ready,
    /// The processing has not been put on any microphone yet. That is how
    /// everybody starts, and no fault.
    NotAttached,
    /// The processing is being put on a microphone, or taken off it, right
    /// now, whoever began that; how far that is. The sound of the machine
    /// can be away meanwhile, which is no fault. Never at [`Stage::Asking`]:
    /// before the permission nothing is at work.
    SettingUp(Stage),
    /// Something keeps the voice from being processed; what.
    Failed(Trouble),
}

impl AudioState {
    /// Whether there can be something to measure, so that it is worth
    /// looking at the rate of the displays.
    pub const fn has_sound(&self) -> bool {
        match self {
            // One program goes without the processing. What the others get,
            // and what the displays show, goes on.
            Self::Connecting
            | Self::Running
            | Self::Ready
            | Self::Failed(Trouble::Processor(ProcessorTrouble::Faulted)) => true,
            Self::NotAttached | Self::SettingUp(_) | Self::Failed(_) => false,
        }
    }
}

/// Why the voice is not processed, by who found out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The engine that runs the chain in this process.
    Engine(deinklang_engine::Error),
    /// Whoever looks after a chain that the system runs on the microphone
    /// itself.
    Processor(ProcessorTrouble),
}

impl From<deinklang_engine::Error> for Trouble {
    fn from(error: deinklang_engine::Error) -> Self {
        Self::Engine(error)
    }
}

impl From<ProcessorTrouble> for Trouble {
    fn from(trouble: ProcessorTrouble) -> Self {
        Self::Processor(trouble)
    }
}

/// What can be wrong with a microphone that is processed in place. Named
/// by what it means for the user and not by what the system calls it, so
/// that it fits every system that works this way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessorTrouble {
    /// What processes the microphone is of another version of this program.
    /// This one may not be able to talk to it.
    Outdated,
    /// It is of a newer version, which this one can neither talk to nor
    /// replace.
    Newer,
    /// Only a part of what was set up is still there.
    Incomplete,
    /// Another version was being put in the place of what was set up, and that
    /// did not get to its end. The one before is kept.
    HalfReplaced,
    /// The record of what was set up cannot be read; why.
    Unreadable(Unread),
    /// The system's sound does not run at all, for any program.
    SoundOff,
    /// The system was told to run no processing on this microphone.
    SwitchedOff,
    /// Everything is in place, and the system does not run it.
    NotRunning,
    /// The microphone runs at a rate the chain cannot; in Hz.
    WrongRate(u32),
    /// The processing has failed for one of the programs that record.
    Faulted,
    /// The system does not let this program use the microphone.
    AccessDenied,
    /// A program has the microphone to itself, past the processing.
    ExclusiveUse,
    /// The microphone is unplugged or switched off.
    MicrophoneGone,
    /// Somebody else is using this computer right now, and the processing
    /// follows their settings.
    OtherUser,
    /// The settings do not get to the processing, because the file they go
    /// through cannot be opened; why, in the words of the system.
    OutOfReach(String),
    /// Anything else, in the words of the system; empty if it had none.
    System(String),
}

/// Why the record of what was set up cannot be read, by what helps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    /// Another program keeps it open. What was known before is not known
    /// either, or that would hold.
    InUse,
    /// A newer version of this program has written it.
    Newer,
    /// It, or the folder it is in, belongs to somebody else, who can have
    /// written anything there; or it is something the helper never puts there,
    /// such as a folder in place of the file; or it is closed to this user,
    /// which the helper's own is not. It says nothing about the microphone,
    /// which need never have been set up. An administrator has to take it
    /// away.
    Foreign,
    /// Anything else: it is damaged. It takes a hand to put that right.
    Damaged,
}

/// How other programs get the processed voice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// From a microphone of its own, which has to be chosen in them;
    /// `name` is what they call it.
    Virtual { name: String },
    /// From the real microphone, which is processed in place: there is
    /// nothing to choose.
    Direct,
}

/// A problem worth showing that is not about audio.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// The configuration could not be written; why.
    NotSaved(config::Error),
}

/// What the window asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Use this configuration from now on, and remember it.
    SetConfig(Box<Config>),
    /// Take over everything the window shows, if nobody has told this
    /// service anything yet; otherwise only what is new in it.
    HandOver(Box<HandOver>),
    /// Pass the microphone on untouched, or process it again.
    SetBypass(bool),
    /// Start or stop reporting what the displays show.
    Watch(bool),
    /// Open the microphone again.
    RestartAudio,
    /// Report the microphones that can be used.
    ListInputs,
    /// Record the room and then the voice, and work out the calibration.
    /// Whoever asks chooses `id`, counting up, and every report about this
    /// measurement carries it: a report that is still on its way when the
    /// next measurement starts cannot be taken for one of the new.
    StartCalibration { id: u64 },
    /// Drop that calibration, running or finished. An `id` that is not
    /// the one in force does nothing: it was overtaken.
    EndCalibration { id: u64 },
    /// End the service, and the processing with it.
    Quit,
}

/// All that is set in a window or a service.
#[derive(Clone, Debug, PartialEq)]
pub struct Everything {
    pub config: Config,
    pub bypass: bool,
}

/// What a window that comes to a service offers it: everything it shows,
/// if it comes from another service and that may be the newest there is,
/// or what was set in it that no service was told.
///
/// Whether the window knows more than the service is for the service to
/// say. Two windows can come to it at once, and what somebody sets in the
/// one can cross on its way what the other offers. So the first who tells
/// a service anything is heard. From then on, an offer changes in what
/// the service has only what differs between `agreed` and `shown`.
///
/// Every offer counts as a change of the configuration and is answered,
/// taken or not: with [`Event::Status`] and then [`Event::Config`].
#[derive(Clone, Debug, PartialEq)]
pub struct HandOver {
    /// What the window shows.
    pub shown: Everything,
    /// What it had last agreed on with a service: where `shown` differs,
    /// the user has set something that nobody was told yet.
    pub agreed: Everything,
}

/// What a program that talks to the service is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Somebody sits in front of it: the service is in use while there is
    /// one.
    Window,
    /// A command that looks or says something and goes again.
    Tool,
}

/// What a service was started for. That alone does not say when it ends:
/// what the user has set and an icon in the tray count as well
/// ([`crate::hub::goes_on_alone`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lifetime {
    /// Somebody started it for its own sake: it stays until it is asked to
    /// end, unless the user has set that closing the last window does that.
    Stays,
    /// A window started it for itself: it ends with its last window, unless
    /// an icon in the tray stands for it then.
    WithWindows,
}

/// What a service says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceInfo {
    /// Its process, as the operating system numbers it.
    pub process: u32,
    /// The version of the program it is.
    pub program: String,
    pub lifetime: Lifetime,
    /// Whether it goes on without a window. While there is one, that is
    /// how things are now; once the service has decided that it goes on, it
    /// is what was decided, whatever has become of the tray since.
    pub goes_on: bool,
    /// How many windows are connected, the one that is told included.
    pub windows: u32,
    /// Where it keeps the configuration, as text for showing and
    /// comparing; nothing if it keeps it nowhere.
    pub config_file: Option<String>,
    /// Whether nobody has changed anything since it started: what it has
    /// is what was in its file when it read it.
    ///
    /// That alone does not say who knows more, such a service or a
    /// window that comes to it from another. The service does, as a
    /// rule: the one before it wrote what it was told when it ended, and
    /// the file may have been changed since. A window knows more only
    /// if all of this holds: the file is the one the window's settings
    /// are from ([`Self::keeps`]); and what the service before was told
    /// may never have reached that file, because it went without a word
    /// and the window's line took up with this one by itself, at once
    /// ([`crate::link::Link::follows_a_crash`]), or because it said that
    /// it could not write the file, or kept none, or because the window
    /// was to offer it all of that and it went before it took it. Then
    /// the window offers such a service everything it shows
    /// ([`Request::HandOver`]), and the service takes it if this still
    /// holds when the offer arrives.
    /// In every other case the window takes what the service has, and
    /// adds at the most what was set in it that no service was told; to
    /// a service on another file it hands nothing at all.
    pub untouched: bool,
}

impl ServiceInfo {
    /// Whether it keeps its configuration in `file`; nowhere, if that is
    /// none. A name that is no text has lost in being made text what told
    /// it from other names: a file of such a name is taken for no file's
    /// equal, not even its own.
    pub fn keeps(&self, file: Option<&str>) -> bool {
        self.config_file.as_deref() == file && file.is_none_or(told_apart)
    }
}

/// Whether the name of a file, as text, still tells it from every other.
pub fn told_apart(file: &str) -> bool {
    !file.contains(char::REPLACEMENT_CHARACTER)
}

/// Everything somebody who has just arrived needs to know.
#[derive(Clone, Debug, PartialEq)]
pub struct Welcome {
    pub config: Box<Config>,
    pub status: Status,
    pub notice: Option<Notice>,
    pub delivery: Delivery,
    pub service: ServiceInfo,
}

/// What does not change by itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub audio: AudioState,
    pub bypass: bool,
    /// The rate the voice is processed at, in Hz; never zero. The delay
    /// of the processing and the curve of the tone depend on it.
    pub rate: u32,
    /// The microphone that is processed in place, if one is.
    pub processed: Option<InputDevice>,
    /// Whether every program gets the processed voice, or some may go past
    /// it. Only in question for a microphone that is processed in place.
    pub reach: Reach,
    /// Whether an icon in the tray stands for the program: then it can go
    /// on without a window, and is still seen and can be ended. Nothing
    /// shows such an icon yet, so no service says that there is one
    /// ([`crate::hub::Hub::set_tray`]).
    pub tray: bool,
}

/// One moment of what the displays show.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    /// Nothing while no audio is flowing.
    pub meters: Option<MeterSnapshot>,
    /// The spectrum of the processed signal, if it has moved on.
    pub bands: Option<Box<[f32; POINTS]>>,
}

/// What the service reports. Every report says how something stands now,
/// so whoever falls behind may skip to the newest of each kind
/// ([`crate::mailbox`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The first report on every line to the service.
    Welcome(Box<Welcome>),
    /// The configuration in force, after somebody else has changed it,
    /// or in answer to a [`Request::HandOver`]. Not reported in answer to
    /// a window's other changes.
    Config {
        config: Box<Config>,
        /// How many of this window's own changes it includes. A report
        /// that includes fewer than the window has made is out of date.
        answered: u64,
    },
    /// Reported whenever it changes.
    Status(Status),
    /// A problem that came up, or the news that it is gone.
    Notice(Option<Notice>),
    /// The microphones that can be used.
    Inputs {
        devices: Vec<InputDevice>,
        /// Which of them, by its identifier, a program gets that names none.
        /// None if the system does not say.
        default: Option<String>,
    },
    /// Reported at the rate of the displays while watched, and once a second
    /// while one moment looks like the last ([`crate::still`]). Until the
    /// next, everything is as this says.
    Live(Live),
    /// Where the calibration with this `id` stands, whenever that
    /// changes. [`Phase::Intro`] means it is over without a result:
    /// somebody else has started one.
    Calibration {
        id: u64,
        phase: Phase,
        progress: f32,
    },
}

impl Live {
    /// Takes in a later moment, so that the two read as one: the meters
    /// hold the extremes since the previous reading, and a peak must not
    /// be lost because nobody looked in between.
    pub fn absorb(&mut self, later: Self) {
        self.meters = match (self.meters, later.meters) {
            (Some(earlier), Some(later)) => Some(MeterSnapshot {
                input_peak_db: earlier.input_peak_db.max(later.input_peak_db),
                input_rms_db: earlier.input_rms_db.max(later.input_rms_db),
                output_peak_db: earlier.output_peak_db.max(later.output_peak_db),
                output_rms_db: earlier.output_rms_db.max(later.output_rms_db),
                gate_db: earlier.gate_db.max(later.gate_db),
                compressor_db: earlier.compressor_db.max(later.compressor_db),
                deesser_db: earlier.deesser_db.max(later.deesser_db),
                limiter_db: earlier.limiter_db.max(later.limiter_db),
                leveller_db: earlier.leveller_db.max(later.leveller_db),
                // Not an extreme: how sure the noise filter is right now.
                voice: later.voice,
                active: true,
            }),
            (earlier, later) => later.or(earlier),
        };
        // The spectrum is only sent when it has moved on.
        if later.bands.is_some() {
            self.bands = later.bands;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_keeps_the_file_it_names_and_no_other() {
        let service = |file: Option<&str>| ServiceInfo {
            process: 1,
            program: "0.1.0".into(),
            lifetime: Lifetime::Stays,
            goes_on: true,
            windows: 0,
            config_file: file.map(str::to_owned),
            untouched: true,
        };
        let podcast = service(Some("/home/anna/podcast.toml"));
        assert!(podcast.keeps(Some("/home/anna/podcast.toml")));
        assert!(!podcast.keeps(Some("/home/anna/.config/deinklang/config.toml")));
        assert!(!podcast.keeps(None));
        // One that keeps it nowhere.
        assert!(service(None).keeps(None));
        assert!(!service(None).keeps(Some("/home/anna/podcast.toml")));
        // Two names that are no text can read the same as text.
        let unreadable = "/home/anna/\u{fffd}.toml";
        assert!(!service(Some(unreadable)).keeps(Some(unreadable)));
    }

    #[test]
    fn two_moments_of_the_displays_read_as_one() {
        let quiet = MeterSnapshot {
            input_peak_db: -40.0,
            input_rms_db: -50.0,
            output_peak_db: -30.0,
            output_rms_db: -40.0,
            gate_db: 12.0,
            compressor_db: 0.0,
            deesser_db: 0.0,
            limiter_db: 0.0,
            leveller_db: 6.0,
            voice: 0.1,
            active: true,
        };
        let loud = MeterSnapshot {
            input_peak_db: -1.0,
            input_rms_db: -12.0,
            output_peak_db: -3.0,
            output_rms_db: -14.0,
            gate_db: 0.0,
            compressor_db: 9.0,
            deesser_db: 2.0,
            limiter_db: 1.5,
            leveller_db: 0.0,
            voice: 0.9,
            active: true,
        };
        let moment = |meters, bands: Option<f32>| Live {
            meters,
            bands: bands.map(|level| Box::new([level; POINTS])),
        };
        // A peak that came between two looks is still there, whichever
        // of the two moments it was in.
        for (first, second) in [(loud, quiet), (quiet, loud)] {
            let mut live = moment(Some(first), Some(-60.0));
            live.absorb(moment(Some(second), None));
            let meters = live.meters.unwrap();
            assert_eq!(meters.input_peak_db, -1.0);
            assert_eq!(meters.output_rms_db, -14.0);
            assert_eq!((meters.gate_db, meters.compressor_db), (12.0, 9.0));
            assert_eq!((meters.deesser_db, meters.limiter_db), (2.0, 1.5));
            assert_eq!(meters.leveller_db, 6.0);
            assert_eq!(meters.voice, second.voice);
            // A spectrum is not taken back by a moment without a new one.
            assert_eq!(live.bands, Some(Box::new([-60.0; POINTS])));
        }

        // The newest spectrum wins, and meters outlast a moment without.
        let mut live = moment(Some(loud), Some(-60.0));
        live.absorb(moment(None, Some(-20.0)));
        assert_eq!(live, moment(Some(loud), Some(-20.0)));
        let mut live = moment(None, None);
        live.absorb(moment(Some(quiet), None));
        assert_eq!(live, moment(Some(quiet), None));
        live.absorb(moment(None, None));
        assert_eq!(live, moment(Some(quiet), None));
    }
}
