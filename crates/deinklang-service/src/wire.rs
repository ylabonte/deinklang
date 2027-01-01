//! How requests and reports look on the line between a client and the
//! service, and what is checked of them.
//!
//! One JSON object per line, UTF-8, ended by a line feed; at most
//! [`MAX_LINE`] bytes with it, in both directions. Every object has a
//! string `type`. The client speaks first, with `hello`, and is answered
//! with `welcome` or `refused`.
//!
//! Nothing that arrives is trusted. A line that is too long, is not such
//! an object, lacks something its type needs or holds a number that
//! cannot be used is a breach of the protocol ([`Violation`]), and whoever
//! reads it hangs up: there is one rule and no answer per request. What
//! is tolerated, so that either side can grow: fields that are not known
//! are ignored, and so are lines of a type that is not known.
//!
//! # Growing
//!
//! [`PROTOCOL`] is compared for equality. It has to be raised for a new
//! request (a service that ignored it would leave its sender believing it
//! was done), a new field that has to be there, a changed meaning, a new
//! value where the reader has no fallback, and any new key in the
//! configuration: a client that does not know the key would put it back
//! to its default with its next change. A new report, or a new field that
//! may be missing, needs no new number.
//!
//! Across all numbers these stay as they are, so that any client can tell
//! what it is talking to and can end it: the framing; `hello` with
//! `protocol`; `welcome` and `refused` with `protocol`, `program` and
//! `process`; `quit` after any `hello`; and `closing`. A `hello` is
//! always answered before the line is closed, whatever its sender says
//! after it. And a line that ends without a `closing` says nothing about
//! the service: it turns away whoever it has no room for, with `refused`
//! and the reason `full`, and goes on.
//!
//! The types of the engine and the chain get no knowledge of this: the
//! shapes on the line are private structs here, so that what the line
//! looks like is decided in this file and nowhere else. The configuration
//! is the exception. It crosses with the keys it has in its file, which
//! are a format already.

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;

use deinklang_dsp::Calibration;
use deinklang_dsp::calibration::{Error as CalibrationError, Hints, Report};
use deinklang_dsp::util::SILENCE_DB;
use deinklang_engine::{Error as AudioError, InputDevice, MeterSnapshot};
use serde::{Deserialize, Serialize};

use crate::analysis::{FLOOR_DB, POINTS};
use crate::attach::{Reach, Stage};
use crate::config::{self, Config, Fault};
use crate::proto::{
    AudioState, Delivery, Event, Everything, HandOver, Lifetime, Live, Notice, ProcessorTrouble,
    Request, Role, ServiceInfo, Status, Trouble, Unread, Welcome,
};
use crate::wizard::Phase;

/// The version of what is said on the line.
///
/// Compared for equality, and nothing else is: two programs of different
/// versions that share this number talk to each other. So it has to be
/// raised with every change that the program on the other side would get
/// wrong if it were the older one; "Growing" above says which those are.
/// In particular whenever the configuration gains a key: settings travel
/// as a whole, so a window that does not know the key would put it back
/// to its default with its next change, and a service that does not know
/// it would not keep it.
///
/// What the numbers stand for:
///
/// 1. The first.
/// 2. `hand_over`, and `config_file` in `refused`. A service of protocol 1
///    does not name its file when it refuses somebody, so the one that
///    replaces it keeps the usual file, or the one the window was told.
/// 3. `rate` in the status, and `no_signal` among the reasons for which a
///    calibration has no result.
/// 4. A microphone that is processed in place: the states `ready` and
///    `not_attached`, `trouble` in place of `reason` in the state `failed`,
///    `processed` and `reach` in the status, and `delivery` in place of
///    `microphone` in the welcome.
/// 5. `on_close` in the configuration, `tray` in the status, and `goes_on`
///    in the welcome.
/// 6. `live` is not reported at every tick any more: it stands until the next
///    one, and while the displays are still that comes a second later. An older
///    window would let them fall in between. And `half_replaced` among what
///    can be wrong with a microphone that is processed in place.
/// 7. A microphone can be set up from the window: the state `setting_up`, and
///    `newer`, `sound_off` and `why` it is `unreadable` among what can be wrong.
///    An older window would hang up at the first, and give the wrong advice for
///    the others. And `default` in the list of the microphones.
pub const PROTOCOL: u32 = 7;
/// The longest line, in bytes, the line feed included.
pub const MAX_LINE: usize = 65_536;
/// The version of the program, as it is told to the other side.
pub const PROGRAM: &str = env!("CARGO_PKG_VERSION");

/// The largest whole number JSON carries exactly everywhere.
const MAX_ID: u64 = 1 << 53;
/// How much is kept of a version, and of a name or of the words of a
/// system, in bytes.
const MAX_PROGRAM: usize = 64;
const MAX_TEXT: usize = 4096;
/// More ways to attach than any system has.
const MAX_WAYS: u32 = 99;

/// How a client introduces itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub protocol: u32,
    /// The version of the program the client is.
    pub program: String,
    pub role: Role,
}

/// What a client can say.
#[derive(Clone, Debug, PartialEq)]
pub enum FromClient {
    Hello(Hello),
    Request(Request),
    /// A line of a type that is not known here. It is ignored.
    Unknown,
}

/// The answer to a `hello` that is not welcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub reason: Refusal,
    /// What the service speaks and is, for telling the user.
    pub protocol: u32,
    pub program: String,
    pub process: u32,
    pub lifetime: Lifetime,
    /// Where the service keeps the configuration, for starting its
    /// replacement on the same file. Nothing if it keeps it nowhere, or
    /// is of a version that does not say.
    pub config_file: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The client speaks another protocol. It may still say `quit`.
    Protocol,
    /// There are as many clients as the service takes. It may still say
    /// `quit`, unless the line is closed right after this: then there
    /// was no room to listen to it either.
    Full,
    /// The first line was not a `hello`.
    HelloFirst,
    /// No `hello` came in time.
    Late,
    /// A reason this version does not know.
    Unknown,
}

/// Why the service hangs up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closing {
    /// It ends because somebody asked it to.
    Asked,
    /// It ends because the system or the user told its process to.
    Signal,
    /// It ends because no window is left.
    Unused,
    /// It goes on, without this client.
    Violation(Violation),
    /// A reason this version does not know.
    Unknown,
}

/// A breach of the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Violation {
    /// A line of more than [`MAX_LINE`] bytes.
    TooLong,
    /// Not a line of the protocol: not JSON, not an object, without a
    /// type, or without something its type needs.
    Malformed,
    /// A value that cannot be used: a number that is not finite or out of
    /// its range, a text that is too long.
    Unusable,
}

/// What the service can say.
#[derive(Clone, Debug, PartialEq)]
pub enum FromService {
    Event(Event),
    Refused(Refused),
    Closing(Closing),
    /// A line of a type that is not known here. It is ignored.
    Unknown,
}

// --- The shapes on the line ---------------------------------------------

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientLine {
    Hello {
        protocol: u32,
        #[serde(default)]
        program: String,
        #[serde(default)]
        role: String,
    },
    SetConfig {
        config: Box<Config>,
    },
    HandOver {
        shown: EverythingShape,
        agreed: EverythingShape,
    },
    SetBypass {
        on: bool,
    },
    Watch {
        on: bool,
    },
    RestartAudio,
    ListInputs,
    StartCalibration {
        id: u64,
    },
    EndCalibration {
        id: u64,
    },
    Quit,
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ServiceLine {
    Welcome {
        protocol: u32,
        program: String,
        process: u32,
        lifetime: String,
        goes_on: bool,
        windows: u32,
        untouched: bool,
        delivery: DeliveryShape,
        config_file: Option<String>,
        config: Box<Config>,
        status: Box<StatusShape>,
        notice: Option<NoticeShape>,
    },
    Refused {
        reason: String,
        protocol: u32,
        program: String,
        process: u32,
        #[serde(default)]
        lifetime: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        config_file: Option<String>,
    },
    Config {
        answered: u64,
        config: Box<Config>,
    },
    Status(StatusShape),
    Notice {
        notice: Option<NoticeShape>,
    },
    Inputs {
        inputs: Vec<InputShape>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    Live {
        meters: Option<MetersShape>,
        bands: Option<Vec<f32>>,
    },
    Calibration {
        id: u64,
        phase: PhaseShape,
        progress: f32,
    },
    Closing {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        what: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Serialize, Deserialize)]
struct EverythingShape {
    config: Box<Config>,
    bypass: bool,
}

#[derive(Serialize, Deserialize)]
struct StatusShape {
    audio: AudioShape,
    bypass: bool,
    rate: u32,
    processed: Option<InputShape>,
    reach: String,
    tray: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "as", rename_all = "snake_case")]
enum DeliveryShape {
    Virtual { name: String },
    Direct,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum AudioShape {
    Connecting,
    Running,
    Ready,
    NotAttached,
    SettingUp {
        stage: String,
        /// With the stage `trying` only: the `n`th of `of` ways.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        n: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        of: Option<u32>,
    },
    Failed {
        trouble: TroubleShape,
    },
}

/// A reason for there being no processing, by who gives it: each has kinds
/// of its own.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TroubleShape {
    Engine(ReasonShape),
    Processor(ReasonShape),
}

/// A reason by its kind, with the words of a system where there are any.
#[derive(Serialize, Deserialize)]
struct ReasonShape {
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    words: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct NoticeShape {
    kind: String,
    file: String,
    fault: ReasonShape,
}

#[derive(Serialize, Deserialize)]
struct InputShape {
    id: String,
    name: String,
}

#[derive(Serialize, Deserialize)]
struct MetersShape {
    input_peak_db: f32,
    input_rms_db: f32,
    output_peak_db: f32,
    output_rms_db: f32,
    gate_db: f32,
    compressor_db: f32,
    deesser_db: f32,
    limiter_db: f32,
    leveller_db: f32,
    voice: f32,
    active: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
enum PhaseShape {
    Intro,
    Silence,
    Speech,
    Finished { report: ReportShape },
    Failed { error: String },
}

#[derive(Serialize, Deserialize)]
struct ReportShape {
    noise_floor_db: f32,
    speech_level_db: f32,
    speech_peak_db: f32,
    hints: HintsShape,
    calibration: Calibration,
}

#[derive(Serialize, Deserialize)]
struct HintsShape {
    clipping: bool,
    too_quiet: bool,
    noisy: bool,
}

// --- Writing -------------------------------------------------------------

/// A line from its shape.
fn line(shape: &impl Serialize) -> Vec<u8> {
    // These shapes always have a JSON form. Should one not, an empty line
    // goes out, which is skipped by whoever reads it.
    let mut line = serde_json::to_vec(shape).unwrap_or_default();
    line.push(b'\n');
    line
}

/// The start of `text` that fits `limit` bytes.
fn cut(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// A measurement as a number JSON can carry: `nothing` for what is not a
/// number, the largest finite one for what is infinite.
fn finite(value: f32, nothing: f32) -> f32 {
    if value.is_nan() {
        nothing
    } else {
        value.clamp(f32::MIN, f32::MAX)
    }
}

const fn role_word(role: Role) -> &'static str {
    match role {
        Role::Window => "window",
        Role::Tool => "tool",
    }
}

const fn lifetime_word(lifetime: Lifetime) -> &'static str {
    match lifetime {
        Lifetime::Stays => "stays",
        Lifetime::WithWindows => "windows",
    }
}

fn everything_shape(all: &Everything) -> EverythingShape {
    EverythingShape {
        config: Box::new(all.config.clone()),
        bypass: all.bypass,
    }
}

/// The line that says `said`. Nothing is checked here: the service is the
/// judge of what it is sent.
pub fn encode_client(said: &FromClient) -> Vec<u8> {
    line(&match said {
        FromClient::Hello(hello) => ClientLine::Hello {
            protocol: hello.protocol,
            program: hello.program.clone(),
            role: role_word(hello.role).to_owned(),
        },
        FromClient::Request(request) => match request {
            Request::SetConfig(config) => ClientLine::SetConfig {
                config: config.clone(),
            },
            Request::HandOver(offer) => ClientLine::HandOver {
                shown: everything_shape(&offer.shown),
                agreed: everything_shape(&offer.agreed),
            },
            Request::SetBypass(on) => ClientLine::SetBypass { on: *on },
            Request::Watch(on) => ClientLine::Watch { on: *on },
            Request::RestartAudio => ClientLine::RestartAudio,
            Request::ListInputs => ClientLine::ListInputs,
            Request::StartCalibration { id } => ClientLine::StartCalibration { id: *id },
            Request::EndCalibration { id } => ClientLine::EndCalibration { id: *id },
            Request::Quit => ClientLine::Quit,
        },
        FromClient::Unknown => ClientLine::Unknown,
    })
}

fn reason_shape(kind: &str, words: Option<&str>, key: Option<&str>, limit: usize) -> ReasonShape {
    ReasonShape {
        kind: kind.to_owned(),
        words: words.map(|words| cut(words, limit)),
        key: key.map(|key| cut(key, limit)),
        rate: None,
        why: None,
    }
}

fn audio_shape(state: &AudioState, limit: usize) -> AudioShape {
    match state {
        AudioState::Connecting => AudioShape::Connecting,
        AudioState::Running => AudioShape::Running,
        AudioState::Ready => AudioShape::Ready,
        AudioState::NotAttached => AudioShape::NotAttached,
        AudioState::SettingUp(stage) => {
            let (stage, n, of) = match *stage {
                Stage::Asking => ("asking", None, None),
                Stage::Preparing => ("preparing", None, None),
                Stage::Trying { n, of } => ("trying", Some(n), Some(of)),
                Stage::Testing => ("testing", None, None),
                Stage::PuttingBack => ("putting_back", None, None),
            };
            let stage = stage.to_owned();
            AudioShape::SettingUp { stage, n, of }
        }
        AudioState::Failed(trouble) => AudioShape::Failed {
            trouble: match trouble {
                Trouble::Engine(error) => TroubleShape::Engine(engine_shape(error, limit)),
                Trouble::Processor(it) => TroubleShape::Processor(processor_shape(it, limit)),
            },
        },
    }
}

fn engine_shape(error: &AudioError, limit: usize) -> ReasonShape {
    let (kind, words) = match error {
        AudioError::Unsupported => ("unsupported", None),
        AudioError::AlreadyRunning => ("already_running", None),
        AudioError::NoAnswer => ("no_answer", None),
        AudioError::ThreadNotStarted(words) => ("thread_not_started", Some(words.as_str())),
        AudioError::ThreadEnded => ("thread_ended", None),
        AudioError::Format => ("format", None),
        AudioError::Backend(words) => ("backend", Some(words.as_str())),
    };
    reason_shape(kind, words, None, limit)
}

fn processor_shape(trouble: &ProcessorTrouble, limit: usize) -> ReasonShape {
    let kind = match trouble {
        ProcessorTrouble::Outdated => "outdated",
        ProcessorTrouble::Newer => "newer",
        ProcessorTrouble::Incomplete => "incomplete",
        ProcessorTrouble::HalfReplaced => "half_replaced",
        ProcessorTrouble::Unreadable(why) => {
            let why = match why {
                Unread::InUse => "in_use",
                Unread::Newer => "newer",
                Unread::Foreign => "foreign",
                Unread::Damaged => "damaged",
            };
            return ReasonShape {
                why: Some(why.to_owned()),
                ..reason_shape("unreadable", None, None, limit)
            };
        }
        ProcessorTrouble::SoundOff => "sound_off",
        ProcessorTrouble::SwitchedOff => "switched_off",
        ProcessorTrouble::NotRunning => "not_running",
        ProcessorTrouble::WrongRate(rate) => {
            return ReasonShape {
                rate: Some(*rate),
                ..reason_shape("wrong_rate", None, None, limit)
            };
        }
        ProcessorTrouble::Faulted => "faulted",
        ProcessorTrouble::AccessDenied => "access_denied",
        ProcessorTrouble::ExclusiveUse => "exclusive_use",
        ProcessorTrouble::MicrophoneGone => "microphone_gone",
        ProcessorTrouble::OtherUser => "other_user",
        ProcessorTrouble::OutOfReach(words) => {
            return reason_shape("out_of_reach", Some(words), None, limit);
        }
        ProcessorTrouble::System(words) => {
            return reason_shape("system", Some(words), None, limit);
        }
    };
    reason_shape(kind, None, None, limit)
}

const fn reach_word(reach: Reach) -> &'static str {
    match reach {
        Reach::Every => "every",
        Reach::NotEvery => "not_every",
    }
}

fn status_shape(status: &Status, limit: usize) -> StatusShape {
    StatusShape {
        audio: audio_shape(&status.audio, limit),
        bypass: status.bypass,
        rate: status.rate,
        processed: status.processed.as_ref().map(|device| InputShape {
            id: cut(&device.id, limit),
            name: cut(&device.name, limit),
        }),
        reach: reach_word(status.reach).to_owned(),
        tray: status.tray,
    }
}

fn notice_shape(notice: &Notice, limit: usize) -> NoticeShape {
    let Notice::NotSaved(error) = notice;
    let (kind, words, key) = match &error.fault {
        Fault::System(words) => ("system", Some(words.as_str()), None),
        Fault::Toml(words) => ("toml", Some(words.as_str()), None),
        Fault::UnusableNumber(key) => ("unusable_number", None, Some(key.as_str())),
        Fault::TooLong(key) => ("too_long", None, Some(key.as_str())),
        Fault::ControlCharacter(key) => ("control_character", None, Some(key.as_str())),
    };
    NoticeShape {
        kind: "not_saved".to_owned(),
        // Only shown. A name that is not Unicode loses what is not.
        file: cut(&error.path.display().to_string(), limit),
        fault: reason_shape(kind, words, key, limit),
    }
}

fn phase_shape(phase: &Phase) -> PhaseShape {
    match phase {
        Phase::Intro => PhaseShape::Intro,
        Phase::Silence => PhaseShape::Silence,
        Phase::Speech => PhaseShape::Speech,
        Phase::Finished(Ok(report)) => PhaseShape::Finished {
            report: ReportShape {
                noise_floor_db: finite(report.noise_floor_db, SILENCE_DB),
                speech_level_db: finite(report.speech_level_db, SILENCE_DB),
                speech_peak_db: finite(report.speech_peak_db, SILENCE_DB),
                hints: HintsShape {
                    clipping: report.hints.clipping,
                    too_quiet: report.hints.too_quiet,
                    noisy: report.hints.noisy,
                },
                calibration: Calibration {
                    input_gain_db: finite(report.calibration.input_gain_db, 0.0),
                    noise_floor_db: finite(report.calibration.noise_floor_db, SILENCE_DB),
                },
            },
        },
        Phase::Finished(Err(error)) => PhaseShape::Failed {
            error: match error {
                CalibrationError::TooShort => "too_short",
                CalibrationError::NoSpeech => "no_speech",
                CalibrationError::NoSignal => "no_signal",
            }
            .to_owned(),
        },
    }
}

fn meters_shape(meters: &MeterSnapshot) -> MetersShape {
    MetersShape {
        input_peak_db: finite(meters.input_peak_db, SILENCE_DB),
        input_rms_db: finite(meters.input_rms_db, SILENCE_DB),
        output_peak_db: finite(meters.output_peak_db, SILENCE_DB),
        output_rms_db: finite(meters.output_rms_db, SILENCE_DB),
        gate_db: finite(meters.gate_db, 0.0),
        compressor_db: finite(meters.compressor_db, 0.0),
        deesser_db: finite(meters.deesser_db, 0.0),
        limiter_db: finite(meters.limiter_db, 0.0),
        leveller_db: finite(meters.leveller_db, 0.0),
        voice: finite(meters.voice, 0.0),
        active: meters.active,
    }
}

/// The shape of what the service says, with texts of a system cut to
/// `limit` bytes and a list of microphones to its first `devices`.
fn service_shape(said: &FromService, limit: usize, devices: usize) -> ServiceLine {
    let event = match said {
        FromService::Event(event) => event,
        FromService::Refused(refused) => {
            return ServiceLine::Refused {
                reason: match refused.reason {
                    Refusal::Protocol => "protocol",
                    Refusal::Full => "full",
                    Refusal::HelloFirst => "hello_first",
                    Refusal::Late => "late",
                    Refusal::Unknown => "unknown",
                }
                .to_owned(),
                protocol: refused.protocol,
                program: cut(&refused.program, MAX_PROGRAM),
                process: refused.process,
                lifetime: lifetime_word(refused.lifetime).to_owned(),
                config_file: refused.config_file.as_deref().map(|f| cut(f, limit)),
            };
        }
        FromService::Closing(closing) => {
            let (reason, what) = match closing {
                Closing::Asked => ("asked", None),
                Closing::Signal => ("signal", None),
                Closing::Unused => ("unused", None),
                Closing::Violation(Violation::TooLong) => ("violation", Some("too_long")),
                Closing::Violation(Violation::Malformed) => ("violation", Some("malformed")),
                Closing::Violation(Violation::Unusable) => ("violation", Some("unusable")),
                Closing::Unknown => ("unknown", None),
            };
            return ServiceLine::Closing {
                reason: reason.to_owned(),
                what: what.map(str::to_owned),
            };
        }
        FromService::Unknown => return ServiceLine::Unknown,
    };
    match event {
        Event::Welcome(welcome) => ServiceLine::Welcome {
            protocol: PROTOCOL,
            program: cut(&welcome.service.program, MAX_PROGRAM),
            process: welcome.service.process,
            lifetime: lifetime_word(welcome.service.lifetime).to_owned(),
            goes_on: welcome.service.goes_on,
            windows: welcome.service.windows,
            untouched: welcome.service.untouched,
            delivery: match &welcome.delivery {
                Delivery::Virtual { name } => DeliveryShape::Virtual {
                    name: cut(name, limit),
                },
                Delivery::Direct => DeliveryShape::Direct,
            },
            config_file: welcome
                .service
                .config_file
                .as_deref()
                .map(|f| cut(f, limit)),
            config: welcome.config.clone(),
            status: Box::new(status_shape(&welcome.status, limit)),
            notice: welcome.notice.as_ref().map(|n| notice_shape(n, limit)),
        },
        Event::Config { config, answered } => ServiceLine::Config {
            answered: *answered,
            config: config.clone(),
        },
        Event::Status(status) => ServiceLine::Status(status_shape(status, limit)),
        Event::Notice(notice) => ServiceLine::Notice {
            notice: notice.as_ref().map(|n| notice_shape(n, limit)),
        },
        Event::Inputs {
            devices: inputs,
            default,
        } => {
            let inputs: Vec<InputShape> = inputs
                .iter()
                // One that could not be chosen is not offered.
                .filter(|input| config::usable_input(&input.id).is_ok())
                .take(devices)
                .map(|input| InputShape {
                    id: input.id.clone(),
                    name: cut(&input.name, limit),
                })
                .collect();
            let listed = |id: &String| inputs.iter().any(|input| input.id == *id);
            let default = default.clone().filter(listed);
            ServiceLine::Inputs { inputs, default }
        }
        Event::Live(live) => ServiceLine::Live {
            meters: live.meters.as_ref().map(meters_shape),
            bands: live
                .bands
                .as_ref()
                .map(|bands| bands.iter().map(|band| finite(*band, FLOOR_DB)).collect()),
        },
        Event::Calibration {
            id,
            phase,
            progress,
        } => ServiceLine::Calibration {
            id: (*id).min(MAX_ID),
            phase: phase_shape(phase),
            progress: finite(*progress, 0.0).clamp(0.0, 1.0),
        },
    }
}

/// The line that says `said`. It never exceeds [`MAX_LINE`]: what a system
/// said, names and a list of microphones are shortened until it fits.
/// Measurements that are not numbers go out as the nothing of their kind.
pub fn encode_service(said: &FromService) -> Vec<u8> {
    let devices = match said {
        FromService::Event(Event::Inputs { devices, .. }) => devices.len(),
        _ => 0,
    };
    // Each step keeps a quarter of the texts and half of the list. With
    // nothing left of either, every line fits.
    (0..usize::BITS)
        .map(|step| {
            let limit = MAX_TEXT.checked_shr(2 * step).unwrap_or(0);
            let devices = devices.checked_shr(step).unwrap_or(0);
            line(&service_shape(said, limit, devices))
        })
        .find(|line| line.len() <= MAX_LINE)
        // There always is one: with nothing left of the texts and of the
        // list, a line is far shorter than that.
        .unwrap_or_default()
}

// --- Reading -------------------------------------------------------------

/// The shape of a line, if it is an object of the protocol.
fn shape_of<'line, Shape: Deserialize<'line>>(line: &'line [u8]) -> Result<Shape, Violation> {
    // The tag would also be found in a list: only an object is a line.
    let object = line.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'{');
    let shape = serde_json::from_slice(line).ok().filter(|_| object);
    shape.ok_or(Violation::Malformed)
}

fn usable(holds: bool) -> Result<(), Violation> {
    if holds {
        Ok(())
    } else {
        Err(Violation::Unusable)
    }
}

fn id_of(id: u64) -> Result<u64, Violation> {
    usable(id <= MAX_ID).map(|()| id)
}

fn config_of(config: Box<Config>) -> Result<Box<Config>, Violation> {
    usable(config.check().is_ok()).map(|()| config)
}

fn everything_of(shape: EverythingShape) -> Result<Everything, Violation> {
    Ok(Everything {
        config: *config_of(shape.config)?,
        bypass: shape.bypass,
    })
}

/// What a client said with this line.
pub fn decode_client(line: &[u8]) -> Result<FromClient, Violation> {
    let request = match shape_of(line)? {
        ClientLine::Hello {
            protocol,
            program,
            role,
        } => {
            return Ok(FromClient::Hello(Hello {
                protocol,
                program: cut(&program, MAX_PROGRAM),
                // Whatever is not a window keeps no service alive.
                role: if role == role_word(Role::Window) {
                    Role::Window
                } else {
                    Role::Tool
                },
            }));
        }
        ClientLine::Unknown => return Ok(FromClient::Unknown),
        ClientLine::SetConfig { config } => Request::SetConfig(config_of(config)?),
        ClientLine::HandOver { shown, agreed } => Request::HandOver(Box::new(HandOver {
            shown: everything_of(shown)?,
            agreed: everything_of(agreed)?,
        })),
        ClientLine::SetBypass { on } => Request::SetBypass(on),
        ClientLine::Watch { on } => Request::Watch(on),
        ClientLine::RestartAudio => Request::RestartAudio,
        ClientLine::ListInputs => Request::ListInputs,
        ClientLine::StartCalibration { id } => Request::StartCalibration { id: id_of(id)? },
        ClientLine::EndCalibration { id } => Request::EndCalibration { id: id_of(id)? },
        ClientLine::Quit => Request::Quit,
    };
    Ok(FromClient::Request(request))
}

/// The words of a system, or the kind of a reason that is not known here
/// in their place, so that the user gets to see something.
fn words_or_kind(shape: ReasonShape) -> String {
    shape.words.unwrap_or(shape.kind)
}

fn audio_state(shape: AudioShape) -> Result<AudioState, Violation> {
    Ok(match shape {
        AudioShape::Connecting => AudioState::Connecting,
        AudioShape::Running => AudioState::Running,
        AudioShape::Ready => AudioState::Ready,
        AudioShape::NotAttached => AudioState::NotAttached,
        AudioShape::SettingUp { stage, n, of } => {
            AudioState::SettingUp(match (stage.as_str(), n, of) {
                ("asking", ..) => Stage::Asking,
                ("trying", Some(n), Some(of)) if (1..=of).contains(&n) && of <= MAX_WAYS => {
                    Stage::Trying { n, of }
                }
                ("testing", ..) => Stage::Testing,
                ("putting_back", ..) => Stage::PuttingBack,
                // One that is not known here is as good as the first: what
                // matters is that a setup is at work.
                _ => Stage::Preparing,
            })
        }
        AudioShape::Failed { trouble } => AudioState::Failed(match trouble {
            TroubleShape::Engine(reason) => engine_error(reason).into(),
            TroubleShape::Processor(reason) => processor_trouble(reason)?.into(),
        }),
    })
}

fn engine_error(reason: ReasonShape) -> AudioError {
    match reason.kind.as_str() {
        "unsupported" => AudioError::Unsupported,
        "already_running" => AudioError::AlreadyRunning,
        "no_answer" => AudioError::NoAnswer,
        "thread_not_started" => AudioError::ThreadNotStarted(reason.words.unwrap_or_default()),
        "thread_ended" => AudioError::ThreadEnded,
        "format" => AudioError::Format,
        _ => AudioError::Backend(words_or_kind(reason)),
    }
}

fn processor_trouble(reason: ReasonShape) -> Result<ProcessorTrouble, Violation> {
    Ok(match reason.kind.as_str() {
        "outdated" => ProcessorTrouble::Outdated,
        "newer" => ProcessorTrouble::Newer,
        "incomplete" => ProcessorTrouble::Incomplete,
        "half_replaced" => ProcessorTrouble::HalfReplaced,
        "unreadable" => ProcessorTrouble::Unreadable(match reason.why.as_deref() {
            Some("in_use") => Unread::InUse,
            Some("newer") => Unread::Newer,
            Some("foreign") => Unread::Foreign,
            _ => Unread::Damaged,
        }),
        "sound_off" => ProcessorTrouble::SoundOff,
        "switched_off" => ProcessorTrouble::SwitchedOff,
        "not_running" => ProcessorTrouble::NotRunning,
        "wrong_rate" => ProcessorTrouble::WrongRate(reason.rate.ok_or(Violation::Malformed)?),
        "faulted" => ProcessorTrouble::Faulted,
        "access_denied" => ProcessorTrouble::AccessDenied,
        "exclusive_use" => ProcessorTrouble::ExclusiveUse,
        "microphone_gone" => ProcessorTrouble::MicrophoneGone,
        "other_user" => ProcessorTrouble::OtherUser,
        "out_of_reach" => ProcessorTrouble::OutOfReach(reason.words.unwrap_or_default()),
        // One that is not known here is said to be there, and no more: the
        // name of its kind would tell nobody anything.
        _ => ProcessorTrouble::System(reason.words.unwrap_or_default()),
    })
}

fn input_of(shape: InputShape) -> InputDevice {
    InputDevice {
        id: cut(&shape.id, MAX_TEXT),
        name: cut(&shape.name, MAX_TEXT),
    }
}

fn status_of(shape: StatusShape) -> Result<Status, Violation> {
    // Delays are worked out by dividing by it.
    usable(shape.rate > 0)?;
    Ok(Status {
        audio: audio_state(shape.audio)?,
        bypass: shape.bypass,
        rate: shape.rate,
        processed: shape.processed.map(input_of),
        reach: match shape.reach.as_str() {
            "every" => Reach::Every,
            "not_every" => Reach::NotEvery,
            _ => return Err(Violation::Malformed),
        },
        tray: shape.tray,
    })
}

fn notice_of(shape: NoticeShape) -> Result<Notice, Violation> {
    if shape.kind != "not_saved" {
        return Err(Violation::Malformed);
    }
    let key = shape.fault.key.clone().unwrap_or_default();
    let fault = match shape.fault.kind.as_str() {
        "toml" => Fault::Toml(shape.fault.words.unwrap_or_default()),
        "unusable_number" => Fault::UnusableNumber(key),
        "too_long" => Fault::TooLong(key),
        "control_character" => Fault::ControlCharacter(key),
        _ => Fault::System(words_or_kind(shape.fault)),
    };
    Ok(Notice::NotSaved(config::Error {
        path: PathBuf::from(shape.file),
        fault,
    }))
}

fn phase_of(shape: PhaseShape) -> Result<Phase, Violation> {
    Ok(match shape {
        PhaseShape::Intro => Phase::Intro,
        PhaseShape::Silence => Phase::Silence,
        PhaseShape::Speech => Phase::Speech,
        PhaseShape::Finished { report } => {
            let numbers = [
                report.noise_floor_db,
                report.speech_level_db,
                report.speech_peak_db,
                report.calibration.input_gain_db,
                report.calibration.noise_floor_db,
            ];
            usable(numbers.iter().all(|number| number.is_finite()))?;
            Phase::Finished(Ok(Report {
                noise_floor_db: report.noise_floor_db,
                speech_level_db: report.speech_level_db,
                speech_peak_db: report.speech_peak_db,
                hints: Hints {
                    clipping: report.hints.clipping,
                    too_quiet: report.hints.too_quiet,
                    noisy: report.hints.noisy,
                },
                calibration: report.calibration,
            }))
        }
        PhaseShape::Failed { error } => Phase::Finished(Err(match error.as_str() {
            "too_short" => CalibrationError::TooShort,
            "no_speech" => CalibrationError::NoSpeech,
            "no_signal" => CalibrationError::NoSignal,
            _ => return Err(Violation::Malformed),
        })),
    })
}

fn meters_of(shape: &MetersShape) -> Result<MeterSnapshot, Violation> {
    let meters = MeterSnapshot {
        input_peak_db: shape.input_peak_db,
        input_rms_db: shape.input_rms_db,
        output_peak_db: shape.output_peak_db,
        output_rms_db: shape.output_rms_db,
        gate_db: shape.gate_db,
        compressor_db: shape.compressor_db,
        deesser_db: shape.deesser_db,
        limiter_db: shape.limiter_db,
        leveller_db: shape.leveller_db,
        voice: shape.voice,
        active: shape.active,
    };
    let numbers = [
        meters.input_peak_db,
        meters.input_rms_db,
        meters.output_peak_db,
        meters.output_rms_db,
        meters.gate_db,
        meters.compressor_db,
        meters.deesser_db,
        meters.limiter_db,
        meters.leveller_db,
        meters.voice,
    ];
    usable(numbers.iter().all(|number| number.is_finite())).map(|()| meters)
}

fn bands_of(bands: Vec<f32>) -> Result<Box<[f32; POINTS]>, Violation> {
    usable(bands.iter().all(|band| band.is_finite()))?;
    let bands: Box<[f32]> = bands.into_boxed_slice();
    bands.try_into().map_err(|_| Violation::Unusable)
}

/// What the service said with this line.
pub fn decode_service(line: &[u8]) -> Result<FromService, Violation> {
    let event = match shape_of(line)? {
        ServiceLine::Refused {
            reason,
            protocol,
            program,
            process,
            lifetime,
            config_file,
        } => {
            return Ok(FromService::Refused(Refused {
                reason: match reason.as_str() {
                    "protocol" => Refusal::Protocol,
                    "full" => Refusal::Full,
                    "hello_first" => Refusal::HelloFirst,
                    "late" => Refusal::Late,
                    _ => Refusal::Unknown,
                },
                protocol,
                program: cut(&program, MAX_PROGRAM),
                process,
                // One that is not said, or not known, is the one that
                // leaves nothing running that nobody sees.
                lifetime: if lifetime == lifetime_word(Lifetime::Stays) {
                    Lifetime::Stays
                } else {
                    Lifetime::WithWindows
                },
                config_file: config_file.map(|file| cut(&file, MAX_TEXT)),
            }));
        }
        ServiceLine::Closing { reason, what } => {
            return Ok(FromService::Closing(
                match (reason.as_str(), what.as_deref()) {
                    ("asked", _) => Closing::Asked,
                    ("signal", _) => Closing::Signal,
                    ("unused", _) => Closing::Unused,
                    ("violation", Some("too_long")) => Closing::Violation(Violation::TooLong),
                    ("violation", Some("malformed")) => Closing::Violation(Violation::Malformed),
                    ("violation", Some("unusable")) => Closing::Violation(Violation::Unusable),
                    _ => Closing::Unknown,
                },
            ));
        }
        ServiceLine::Unknown => return Ok(FromService::Unknown),
        ServiceLine::Welcome {
            protocol: _,
            program,
            process,
            lifetime,
            goes_on,
            windows,
            untouched,
            delivery,
            config_file,
            config,
            status,
            notice,
        } => Event::Welcome(Box::new(Welcome {
            config: config_of(config)?,
            status: status_of(*status)?,
            notice: notice.map(notice_of).transpose()?,
            delivery: match delivery {
                DeliveryShape::Virtual { name } => Delivery::Virtual {
                    name: cut(&name, MAX_TEXT),
                },
                DeliveryShape::Direct => Delivery::Direct,
            },
            service: ServiceInfo {
                process,
                program: cut(&program, MAX_PROGRAM),
                lifetime: match lifetime.as_str() {
                    "stays" => Lifetime::Stays,
                    "windows" => Lifetime::WithWindows,
                    _ => return Err(Violation::Malformed),
                },
                goes_on,
                windows,
                config_file: config_file.map(|file| cut(&file, MAX_TEXT)),
                untouched,
            },
        })),
        ServiceLine::Config { answered, config } => Event::Config {
            config: config_of(config)?,
            answered: id_of(answered)?,
        },
        ServiceLine::Status(status) => Event::Status(status_of(status)?),
        ServiceLine::Notice { notice } => Event::Notice(notice.map(notice_of).transpose()?),
        ServiceLine::Inputs { inputs, default } => {
            let devices: Vec<InputDevice> = inputs.into_iter().map(input_of).collect();
            // One that is not in the list could not be chosen.
            let default = default.filter(|id| devices.iter().any(|device| device.id == *id));
            Event::Inputs { devices, default }
        }
        ServiceLine::Live { meters, bands } => Event::Live(Live {
            meters: meters.as_ref().map(meters_of).transpose()?,
            bands: bands.map(bands_of).transpose()?,
        }),
        ServiceLine::Calibration {
            id,
            phase,
            progress,
        } => {
            usable((0.0..=1.0).contains(&progress))?;
            Event::Calibration {
                id: id_of(id)?,
                phase: phase_of(phase)?,
                progress,
            }
        }
    };
    Ok(FromService::Event(event))
}

/// Takes a stream of bytes apart into lines.
pub struct Lines<R: Read> {
    reader: BufReader<R>,
}

/// What came next on a stream.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// A line with its line feed. Lines of nothing are skipped.
    Line(Vec<u8>),
    /// The stream has ended, or failed. Half a line at the end is no line.
    End,
    /// More than [`MAX_LINE`] bytes without a line feed. Nothing sensible
    /// can follow.
    TooLong,
}

impl<R: Read> Lines<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
        }
    }

    /// Waits for the next line.
    pub fn read(&mut self) -> Next {
        loop {
            let mut line = Vec::new();
            let mut limited = (&mut self.reader).take(MAX_LINE as u64);
            match limited.read_until(b'\n', &mut line) {
                Ok(_) if line.ends_with(b"\n") => {
                    if !line.iter().all(u8::is_ascii_whitespace) {
                        return Next::Line(line);
                    }
                }
                Ok(_) if line.len() >= MAX_LINE => return Next::TooLong,
                _ => return Next::End,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Error as ConfigError;
    use crate::server::testing::welcome_in;

    /// The report in a line of the service. Anything else fails the test.
    #[track_caller]
    fn report_in(line: &[u8]) -> Event {
        let said = decode_service(line).expect("a line of the protocol");
        crate::server::testing::report_in(said)
    }

    fn text(line: &[u8]) -> &str {
        std::str::from_utf8(line).unwrap()
    }

    fn speaking() -> MeterSnapshot {
        MeterSnapshot {
            input_peak_db: -12.0,
            input_rms_db: -24.0,
            output_peak_db: -6.0,
            output_rms_db: -18.0,
            gate_db: 0.0,
            compressor_db: 3.0,
            deesser_db: 0.0,
            limiter_db: 0.0,
            leveller_db: 0.0,
            voice: 0.9,
            active: true,
        }
    }

    fn report() -> Report {
        Report {
            noise_floor_db: -62.5,
            speech_level_db: -29.0,
            speech_peak_db: -11.2,
            hints: Hints {
                clipping: false,
                too_quiet: true,
                noisy: false,
            },
            calibration: Calibration {
                input_gain_db: 5.0,
                noise_floor_db: -62.5,
            },
        }
    }

    fn not_saved(fault: Fault) -> Notice {
        Notice::NotSaved(ConfigError {
            path: "/home/u/.config/deinklang/config.toml".into(),
            fault,
        })
    }

    fn failed(trouble: impl Into<Trouble>) -> Status {
        Status {
            audio: AudioState::Failed(trouble.into()),
            bypass: false,
            rate: 44_100,
            processed: None,
            reach: Reach::Every,
            tray: false,
        }
    }

    fn welcome() -> Welcome {
        Welcome {
            config: Box::new(Config::default()),
            status: Status {
                audio: AudioState::Running,
                bypass: false,
                rate: 48_000,
                processed: None,
                reach: Reach::Every,
                tray: false,
            },
            notice: None,
            delivery: Delivery::Virtual {
                name: "Deinklang Mikrofon".into(),
            },
            service: ServiceInfo {
                process: 4242,
                program: "0.1.0".into(),
                lifetime: Lifetime::WithWindows,
                goes_on: false,
                windows: 1,
                config_file: Some("/home/u/.config/deinklang/config.toml".into()),
                untouched: true,
            },
        }
    }

    /// One of everything a client can ask for.
    fn requests() -> Vec<Request> {
        // Without an arm for it a new request does not build here: it
        // has to be added to the list below, and [`PROTOCOL`] raised.
        let listed = |request: &Request| match request {
            Request::SetConfig(_)
            | Request::HandOver(_)
            | Request::SetBypass(_)
            | Request::Watch(_)
            | Request::RestartAudio
            | Request::ListInputs
            | Request::StartCalibration { .. }
            | Request::EndCalibration { .. }
            | Request::Quit => (),
        };
        let mut config = Config {
            input: Some("alsa_input.usb-Füße \"2i2\"".into()),
            ..Config::default()
        };
        config.macros.warmth = -0.25;
        config.set_expert(true);
        let shown = Everything {
            config: config.clone(),
            bypass: true,
        };
        let agreed = Everything {
            config: Config::default(),
            bypass: false,
        };
        let requests = vec![
            Request::SetConfig(Box::new(config)),
            Request::HandOver(Box::new(HandOver { shown, agreed })),
            Request::SetBypass(true),
            Request::Watch(false),
            Request::RestartAudio,
            Request::ListInputs,
            Request::StartCalibration { id: 1 },
            Request::EndCalibration { id: MAX_ID },
            Request::Quit,
        ];
        requests.iter().for_each(listed);
        requests
    }

    /// One of everything that can be wrong with a microphone that is
    /// processed in place.
    fn processor_troubles() -> Vec<ProcessorTrouble> {
        let listed = |trouble: &ProcessorTrouble| match trouble {
            ProcessorTrouble::Outdated
            | ProcessorTrouble::Incomplete
            | ProcessorTrouble::HalfReplaced
            | ProcessorTrouble::Newer
            | ProcessorTrouble::Unreadable(
                Unread::InUse | Unread::Newer | Unread::Foreign | Unread::Damaged,
            )
            | ProcessorTrouble::SoundOff
            | ProcessorTrouble::SwitchedOff
            | ProcessorTrouble::NotRunning
            | ProcessorTrouble::WrongRate(_)
            | ProcessorTrouble::Faulted
            | ProcessorTrouble::AccessDenied
            | ProcessorTrouble::ExclusiveUse
            | ProcessorTrouble::MicrophoneGone
            | ProcessorTrouble::OtherUser
            | ProcessorTrouble::OutOfReach(_)
            | ProcessorTrouble::System(_) => (),
        };
        let troubles = vec![
            ProcessorTrouble::Outdated,
            ProcessorTrouble::Incomplete,
            ProcessorTrouble::HalfReplaced,
            ProcessorTrouble::Newer,
            ProcessorTrouble::Unreadable(Unread::InUse),
            ProcessorTrouble::Unreadable(Unread::Newer),
            ProcessorTrouble::Unreadable(Unread::Foreign),
            ProcessorTrouble::Unreadable(Unread::Damaged),
            ProcessorTrouble::SoundOff,
            ProcessorTrouble::SwitchedOff,
            ProcessorTrouble::NotRunning,
            ProcessorTrouble::WrongRate(384_000),
            ProcessorTrouble::Faulted,
            ProcessorTrouble::AccessDenied,
            ProcessorTrouble::ExclusiveUse,
            ProcessorTrouble::MicrophoneGone,
            ProcessorTrouble::OtherUser,
            ProcessorTrouble::OutOfReach("Access is denied.".into()),
            ProcessorTrouble::System("Element not found.".into()),
            ProcessorTrouble::System(String::new()),
        ];
        troubles.iter().for_each(listed);
        troubles
    }

    fn scarlett() -> InputDevice {
        InputDevice {
            id: "{0.0.1.00000000}.{6cf0…}".into(),
            name: "Mikrofon (Scarlett 2i2 USB)".into(),
        }
    }

    /// One of everything the service can report, with every reason and
    /// every phase there is.
    fn events() -> Vec<Event> {
        let listed = |event: &Event| match event {
            Event::Welcome(_)
            | Event::Config { .. }
            | Event::Status(_)
            | Event::Notice(_)
            | Event::Inputs { .. }
            | Event::Live(_)
            | Event::Calibration { .. } => (),
        };
        let reasons = |error: &AudioError| match error {
            AudioError::Unsupported
            | AudioError::AlreadyRunning
            | AudioError::NoAnswer
            | AudioError::ThreadNotStarted(_)
            | AudioError::ThreadEnded
            | AudioError::Format
            | AudioError::Backend(_) => (),
        };
        let faults = |fault: &Fault| match fault {
            Fault::System(_)
            | Fault::Toml(_)
            | Fault::UnusableNumber(_)
            | Fault::TooLong(_)
            | Fault::ControlCharacter(_) => (),
        };
        let phases = |phase: &Phase| match phase {
            Phase::Intro
            | Phase::Silence
            | Phase::Speech
            | Phase::Finished(Ok(_))
            | Phase::Finished(Err(
                CalibrationError::TooShort
                | CalibrationError::NoSpeech
                | CalibrationError::NoSignal,
            )) => (),
        };

        let mut all = vec![Event::Welcome(Box::new(welcome()))];
        let mut busy = welcome();
        busy.notice = Some(not_saved(Fault::System("Permission denied".into())));
        busy.status = failed(AudioError::AlreadyRunning);
        busy.service.lifetime = Lifetime::Stays;
        busy.service.config_file = None;
        busy.service.untouched = false;
        busy.delivery = Delivery::Direct;
        busy.status.processed = Some(scarlett());
        busy.status.reach = Reach::NotEvery;
        busy.status.tray = true;
        all.push(Event::Welcome(Box::new(busy)));
        all.push(Event::Config {
            config: Box::new(Config::default()),
            answered: 3,
        });

        let errors = [
            AudioError::Unsupported,
            AudioError::AlreadyRunning,
            AudioError::NoAnswer,
            AudioError::ThreadNotStarted("resource temporarily unavailable".into()),
            AudioError::ThreadEnded,
            AudioError::Format,
            AudioError::Backend("PipeWire: connection refused".into()),
        ];
        errors.iter().for_each(reasons);
        all.extend(errors.map(|error| Event::Status(failed(error))));
        let troubles = processor_troubles();
        all.extend(troubles.into_iter().map(|it| Event::Status(failed(it))));
        let states = [
            AudioState::Connecting,
            AudioState::Running,
            AudioState::Ready,
            AudioState::NotAttached,
            AudioState::SettingUp(Stage::Asking),
            AudioState::SettingUp(Stage::Preparing),
            AudioState::SettingUp(Stage::Trying { n: 2, of: 4 }),
            AudioState::SettingUp(Stage::Testing),
            AudioState::SettingUp(Stage::PuttingBack),
        ];
        for audio in states {
            all.push(Event::Status(Status {
                audio,
                bypass: true,
                rate: 48_000,
                processed: None,
                reach: Reach::Every,
                tray: true,
            }));
        }

        let all_faults = [
            Fault::System("Permission denied (os error 13)".into()),
            Fault::Toml("invalid type".into()),
            Fault::UnusableNumber("macros.warmth".into()),
            Fault::TooLong("input".into()),
            Fault::ControlCharacter("input".into()),
        ];
        all_faults.iter().for_each(faults);
        all.extend(all_faults.map(|fault| Event::Notice(Some(not_saved(fault)))));
        all.push(Event::Notice(None));

        for default in [None, Some("alsa_input.usb-X".to_owned())] {
            all.push(Event::Inputs {
                devices: vec![InputDevice {
                    id: "alsa_input.usb-X".into(),
                    name: "Scarlett 2i2".into(),
                }],
                default,
            });
        }
        all.push(Event::Inputs {
            devices: Vec::new(),
            default: None,
        });
        let mut bands = Box::new([FLOOR_DB; POINTS]);
        bands[7] = -32.25;
        all.push(Event::Live(Live {
            meters: Some(speaking()),
            bands: Some(bands),
        }));
        all.push(Event::Live(Live {
            meters: None,
            bands: None,
        }));

        let all_phases = [
            Phase::Intro,
            Phase::Silence,
            Phase::Speech,
            Phase::Finished(Ok(report())),
            Phase::Finished(Err(CalibrationError::TooShort)),
            Phase::Finished(Err(CalibrationError::NoSpeech)),
            Phase::Finished(Err(CalibrationError::NoSignal)),
        ];
        all_phases.iter().for_each(phases);
        all.extend(all_phases.map(|phase| Event::Calibration {
            id: 2,
            phase,
            progress: 0.25,
        }));
        all.iter().for_each(listed);
        all
    }

    #[test]
    fn everything_a_client_can_say_crosses_unchanged() {
        let mut said: Vec<FromClient> = requests().into_iter().map(FromClient::Request).collect();
        for role in [Role::Window, Role::Tool] {
            said.push(FromClient::Hello(Hello {
                protocol: PROTOCOL,
                program: PROGRAM.into(),
                role,
            }));
        }
        said.push(FromClient::Unknown);
        for said in said {
            let line = encode_client(&said);
            assert!(line.ends_with(b"\n") && line.len() <= MAX_LINE);
            assert_eq!(line.iter().filter(|byte| **byte == b'\n').count(), 1);
            assert_eq!(decode_client(&line), Ok(said), "{}", text(&line));
        }
    }

    #[test]
    fn everything_the_service_can_say_crosses_unchanged() {
        let mut said: Vec<FromService> = events().into_iter().map(FromService::Event).collect();
        for reason in [
            Refusal::Protocol,
            Refusal::Full,
            Refusal::HelloFirst,
            Refusal::Late,
            Refusal::Unknown,
        ] {
            for (lifetime, file) in [
                (Lifetime::Stays, None),
                (Lifetime::WithWindows, Some("/home/u/podcast.toml")),
            ] {
                said.push(FromService::Refused(Refused {
                    reason,
                    protocol: 7,
                    program: "0.9.0".into(),
                    process: 4242,
                    lifetime,
                    config_file: file.map(str::to_owned),
                }));
            }
        }
        for closing in [
            Closing::Asked,
            Closing::Signal,
            Closing::Unused,
            Closing::Violation(Violation::TooLong),
            Closing::Violation(Violation::Malformed),
            Closing::Violation(Violation::Unusable),
            Closing::Unknown,
        ] {
            said.push(FromService::Closing(closing));
        }
        said.push(FromService::Unknown);
        for said in said {
            let line = encode_service(&said);
            assert!(line.ends_with(b"\n") && line.len() <= MAX_LINE);
            assert_eq!(line.iter().filter(|byte| **byte == b'\n').count(), 1);
            assert_eq!(decode_service(&line), Ok(said), "{}", text(&line));
        }
    }

    /// What every version has to go on understanding, byte for byte.
    #[test]
    fn the_lines_every_version_understands_stay_as_they_are() {
        let hello = FromClient::Hello(Hello {
            protocol: 1,
            program: "0.1.0".into(),
            role: Role::Window,
        });
        assert_eq!(
            text(&encode_client(&hello)),
            "{\"type\":\"hello\",\"protocol\":1,\"program\":\"0.1.0\",\"role\":\"window\"}\n"
        );
        // A hello of the future: other numbers, other roles, more fields,
        // and of the past: nothing but the number.
        assert_eq!(
            decode_client(br#"{"type":"hello","protocol":9,"role":"tray","more":[1,{}]}"#),
            Ok(FromClient::Hello(Hello {
                protocol: 9,
                program: String::new(),
                role: Role::Tool,
            }))
        );
        assert_eq!(
            text(&encode_client(&FromClient::Request(Request::Quit))),
            "{\"type\":\"quit\"}\n"
        );

        let refused = Refused {
            reason: Refusal::Protocol,
            protocol: 1,
            program: "0.1.0".into(),
            process: 4242,
            lifetime: Lifetime::Stays,
            config_file: None,
        };
        assert_eq!(
            text(&encode_service(&FromService::Refused(refused.clone()))),
            "{\"type\":\"refused\",\"reason\":\"protocol\",\"protocol\":1,\
             \"program\":\"0.1.0\",\"process\":4242,\"lifetime\":\"stays\"}\n"
        );
        // A refusal of another version: for a reason not known here, and
        // without saying how long it goes on.
        let other =
            br#"{"type":"refused","reason":"licence","protocol":9,"program":"2.0","process":7}"#;
        assert_eq!(
            decode_service(other),
            Ok(FromService::Refused(Refused {
                reason: Refusal::Unknown,
                protocol: 9,
                program: "2.0".into(),
                process: 7,
                lifetime: Lifetime::WithWindows,
                config_file: None,
            }))
        );

        let line = encode_service(&FromService::Event(Event::Welcome(Box::new(welcome()))));
        let start = "{\"type\":\"welcome\",\"protocol\":7,\"program\":\"0.1.0\",\"process\":4242,";
        assert!(text(&line).starts_with(start), "{}", text(&line));

        for (closing, line) in [
            (
                Closing::Asked,
                "{\"type\":\"closing\",\"reason\":\"asked\"}\n",
            ),
            (
                Closing::Signal,
                "{\"type\":\"closing\",\"reason\":\"signal\"}\n",
            ),
            (
                Closing::Unused,
                "{\"type\":\"closing\",\"reason\":\"unused\"}\n",
            ),
            (
                Closing::Violation(Violation::Malformed),
                "{\"type\":\"closing\",\"reason\":\"violation\",\"what\":\"malformed\"}\n",
            ),
        ] {
            assert_eq!(text(&encode_service(&FromService::Closing(closing))), line);
        }
        // A reason, or a breach, that is not known here is still an end.
        for other in [
            &br#"{"type":"closing","reason":"update"}"#[..],
            br#"{"type":"closing","reason":"violation","what":"rude"}"#,
            br#"{"type":"closing","reason":"violation"}"#,
        ] {
            assert_eq!(
                decode_service(other),
                Ok(FromService::Closing(Closing::Unknown))
            );
        }
    }

    #[test]
    fn the_lines_look_the_way_they_are_described() {
        let said = |request: Request| {
            let line = encode_client(&FromClient::Request(request));
            text(&line).trim_end().to_owned()
        };
        assert_eq!(
            said(Request::SetBypass(true)),
            r#"{"type":"set_bypass","on":true}"#
        );
        assert_eq!(said(Request::Watch(true)), r#"{"type":"watch","on":true}"#);
        assert_eq!(said(Request::RestartAudio), r#"{"type":"restart_audio"}"#);
        assert_eq!(said(Request::ListInputs), r#"{"type":"list_inputs"}"#);
        assert_eq!(
            said(Request::StartCalibration { id: 1 }),
            r#"{"type":"start_calibration","id":1}"#
        );
        assert_eq!(
            said(Request::EndCalibration { id: 1 }),
            r#"{"type":"end_calibration","id":1}"#
        );
        let set = said(Request::SetConfig(Box::default()));
        let start = r#"{"type":"set_config","config":{"input":null,"expert":false,"language":"system","on_close":"background","calibration":{"input_gain_db":0.0,"noise_floor_db":-70.0},"macros":{"#;
        assert!(set.starts_with(start), "{set}");
        let everything = |bypass| Everything {
            config: Config::default(),
            bypass,
        };
        let offer = said(Request::HandOver(Box::new(HandOver {
            shown: everything(true),
            agreed: everything(false),
        })));
        let config = serde_json::to_string(&Config::default()).unwrap();
        assert_eq!(
            offer,
            format!(
                "{{\"type\":\"hand_over\",\"shown\":{{\"config\":{config},\"bypass\":true}},\
                 \"agreed\":{{\"config\":{config},\"bypass\":false}}}}"
            )
        );

        let reported = |event: Event| {
            let line = encode_service(&FromService::Event(event));
            text(&line).trim_end().to_owned()
        };
        assert_eq!(
            reported(Event::Status(Status {
                audio: AudioState::Connecting,
                bypass: false,
                rate: 48_000,
                processed: None,
                reach: Reach::Every,
                tray: false,
            })),
            r#"{"type":"status","audio":{"state":"connecting"},"bypass":false,"rate":48000,"processed":null,"reach":"every","tray":false}"#
        );
        assert_eq!(
            reported(Event::Status(failed(AudioError::Backend(
                "PipeWire: connection refused".into()
            )))),
            r#"{"type":"status","audio":{"state":"failed","trouble":{"engine":{"kind":"backend","words":"PipeWire: connection refused"}}},"bypass":false,"rate":44100,"processed":null,"reach":"every","tray":false}"#
        );
        let mut in_place = failed(ProcessorTrouble::WrongRate(384_000));
        in_place.processed = Some(InputDevice {
            id: "{0.0.1}".into(),
            name: "Scarlett 2i2".into(),
        });
        in_place.reach = Reach::NotEvery;
        in_place.tray = true;
        assert_eq!(
            reported(Event::Status(in_place)),
            r#"{"type":"status","audio":{"state":"failed","trouble":{"processor":{"kind":"wrong_rate","rate":384000}}},"bypass":false,"rate":44100,"processed":{"id":"{0.0.1}","name":"Scarlett 2i2"},"reach":"not_every","tray":true}"#
        );
        assert_eq!(
            reported(Event::Notice(Some(not_saved(Fault::System(
                "Permission denied (os error 13)".into()
            ))))),
            r#"{"type":"notice","notice":{"kind":"not_saved","file":"/home/u/.config/deinklang/config.toml","fault":{"kind":"system","words":"Permission denied (os error 13)"}}}"#
        );
        assert_eq!(
            reported(Event::Notice(Some(not_saved(Fault::UnusableNumber(
                "macros.warmth".into()
            ))))),
            r#"{"type":"notice","notice":{"kind":"not_saved","file":"/home/u/.config/deinklang/config.toml","fault":{"kind":"unusable_number","key":"macros.warmth"}}}"#
        );
        assert_eq!(
            reported(Event::Notice(None)),
            r#"{"type":"notice","notice":null}"#
        );
        assert_eq!(
            reported(Event::Inputs {
                devices: vec![InputDevice {
                    id: "alsa_input.usb-X".into(),
                    name: "Scarlett 2i2".into()
                }],
                default: Some("alsa_input.usb-X".into()),
            }),
            r#"{"type":"inputs","inputs":[{"id":"alsa_input.usb-X","name":"Scarlett 2i2"}],"default":"alsa_input.usb-X"}"#
        );
        let mut at_work = failed(ProcessorTrouble::Unreadable(Unread::InUse));
        let rest = r#""bypass":false,"rate":44100,"processed":null,"reach":"every","tray":false}"#;
        assert_eq!(
            reported(Event::Status(at_work.clone())),
            format!(
                r#"{{"type":"status","audio":{{"state":"failed","trouble":{{"processor":{{"kind":"unreadable","why":"in_use"}}}}}},{rest}"#
            )
        );
        at_work.audio = AudioState::SettingUp(Stage::Trying { n: 2, of: 4 });
        assert_eq!(
            reported(Event::Status(at_work)),
            format!(
                r#"{{"type":"status","audio":{{"state":"setting_up","stage":"trying","n":2,"of":4}},{rest}"#
            )
        );
        assert_eq!(
            reported(Event::Live(Live {
                meters: None,
                bands: None
            })),
            r#"{"type":"live","meters":null,"bands":null}"#
        );
        let live = reported(Event::Live(Live {
            meters: Some(speaking()),
            bands: Some(Box::new([FLOOR_DB; POINTS])),
        }));
        let start = r#"{"type":"live","meters":{"input_peak_db":-12.0,"input_rms_db":-24.0,"output_peak_db":-6.0,"output_rms_db":-18.0,"gate_db":0.0,"compressor_db":3.0,"deesser_db":0.0,"limiter_db":0.0,"leveller_db":0.0,"voice":0.9,"active":true},"bands":[-110.0,-110.0,"#;
        assert!(live.starts_with(start), "{live}");
        assert_eq!(
            reported(Event::Calibration {
                id: 1,
                phase: Phase::Silence,
                progress: 0.25
            }),
            r#"{"type":"calibration","id":1,"phase":{"at":"silence"},"progress":0.25}"#
        );
        assert_eq!(
            reported(Event::Calibration {
                id: 1,
                phase: Phase::Finished(Ok(report())),
                progress: 1.0
            }),
            r#"{"type":"calibration","id":1,"phase":{"at":"finished","report":{"noise_floor_db":-62.5,"speech_level_db":-29.0,"speech_peak_db":-11.2,"hints":{"clipping":false,"too_quiet":true,"noisy":false},"calibration":{"input_gain_db":5.0,"noise_floor_db":-62.5}}},"progress":1.0}"#
        );
        assert_eq!(
            reported(Event::Calibration {
                id: 1,
                phase: Phase::Finished(Err(CalibrationError::NoSpeech)),
                progress: 1.0
            }),
            r#"{"type":"calibration","id":1,"phase":{"at":"failed","error":"no_speech"},"progress":1.0}"#
        );
        assert_eq!(
            reported(Event::Calibration {
                id: 1,
                phase: Phase::Finished(Err(CalibrationError::NoSignal)),
                progress: 1.0
            }),
            r#"{"type":"calibration","id":1,"phase":{"at":"failed","error":"no_signal"},"progress":1.0}"#
        );
        assert_eq!(
            reported(Event::Calibration {
                id: 1,
                phase: Phase::Intro,
                progress: 0.0
            }),
            r#"{"type":"calibration","id":1,"phase":{"at":"intro"},"progress":0.0}"#
        );
        let welcome = reported(Event::Welcome(Box::new(welcome())));
        let start = r#"{"type":"welcome","protocol":7,"program":"0.1.0","process":4242,"lifetime":"windows","goes_on":false,"windows":1,"untouched":true,"delivery":{"as":"virtual","name":"Deinklang Mikrofon"},"config_file":"/home/u/.config/deinklang/config.toml","config":{"#;
        assert!(welcome.starts_with(start), "{welcome}");
        let end = r#"},"status":{"audio":{"state":"running"},"bypass":false,"rate":48000,"processed":null,"reach":"every","tray":false},"notice":null}"#;
        assert!(welcome.ends_with(end), "{welcome}");
    }

    /// Every key of a configuration, as the line carries it.
    fn keys(value: &serde_json::Value, path: &str, into: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    let path = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    keys(value, &path, into);
                }
            }
            _ => into.push(path.to_owned()),
        }
    }

    /// A client that does not know a key of the configuration puts it
    /// back to its default with its next change. So a new key is a new
    /// protocol.
    #[test]
    fn a_new_key_in_the_configuration_needs_a_new_protocol_number() {
        let value = serde_json::to_value(Config::default()).unwrap();
        let mut found = Vec::new();
        keys(&value, "", &mut found);
        found.sort();
        let known = "\
calibration.input_gain_db calibration.noise_floor_db expert input language \
macros.air macros.deess macros.denoise macros.density macros.levelling_db \
macros.presence macros.warmth on_close \
settings.compressor.attack_ms settings.compressor.enabled \
settings.compressor.knee_db settings.compressor.makeup_db \
settings.compressor.ratio settings.compressor.release_ms \
settings.compressor.threshold_db \
settings.deesser.enabled settings.deesser.level_db settings.deesser.range_db \
settings.deesser.split_hz settings.deesser.threshold_db \
settings.denoise.enabled settings.denoise.reduction_db \
settings.eq.air.freq_hz settings.eq.air.gain_db settings.eq.air.q \
settings.eq.enabled \
settings.eq.mud.freq_hz settings.eq.mud.gain_db settings.eq.mud.q \
settings.eq.presence.freq_hz settings.eq.presence.gain_db settings.eq.presence.q \
settings.eq.warmth.freq_hz settings.eq.warmth.gain_db settings.eq.warmth.q \
settings.gate.attack_ms settings.gate.enabled settings.gate.hold_ms \
settings.gate.range_db settings.gate.ratio settings.gate.release_ms \
settings.gate.threshold_db \
settings.highpass.enabled settings.highpass.freq_hz \
settings.input_gain_db \
settings.leveller.bass_db settings.leveller.enabled settings.leveller.max_gain_db \
settings.limiter.ceiling_db settings.limiter.enabled settings.limiter.release_ms \
settings.output_gain_db \
stages.compressor stages.deesser stages.denoise stages.eq stages.gate \
stages.highpass stages.leveller stages.limiter";
        let known: Vec<&str> = known.split_whitespace().collect();
        assert_eq!(
            (
                PROTOCOL,
                found.iter().map(String::as_str).collect::<Vec<_>>()
            ),
            (7, known),
            "the keys of the configuration have changed: raise PROTOCOL in \
             wire.rs and bring this list and the number next to it up to date"
        );
    }

    #[test]
    fn numbers_cross_exactly() {
        // Bit patterns from all over the range of an f32.
        let mut state = 0x2545_f491_u32;
        let mut tried = 0;
        while tried < 20_000 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let value = f32::from_bits(state);
            if !value.is_finite() {
                continue;
            }
            tried += 1;
            let mut config = Config::default();
            config.settings.input_gain_db = value;
            config.macros.warmth = -value;
            let line = encode_client(&FromClient::Request(Request::SetConfig(Box::new(
                config.clone(),
            ))));
            let back = decode_client(&line);
            assert_eq!(
                back,
                Ok(FromClient::Request(Request::SetConfig(Box::new(config))))
            );
        }
        // Also the zero with a sign, which compares equal to the other.
        let mut config = Config::default();
        config.macros.air = -0.0;
        let line = encode_client(&FromClient::Request(Request::SetConfig(Box::new(config))));
        let back = format!("{:?}", decode_client(&line));
        assert!(back.contains("air: -0.0"), "{back}");
    }

    #[test]
    fn what_a_client_sends_is_not_trusted() {
        let config = |change: &str| {
            let line = encode_client(&FromClient::Request(Request::SetConfig(Box::default())));
            let line = text(&line).replace("\"warmth\":0.0", change);
            assert!(line.contains(change), "{line}");
            line.into_bytes()
        };
        let nested = format!(
            "{{\"type\":\"quit\",\"x\":{}1{}}}",
            "[".repeat(200),
            "]".repeat(200)
        );
        let long_input = format!(
            "{{\"type\":\"set_config\",\"config\":{{\"input\":\"{}\"}}}}",
            "x".repeat(1025)
        );
        let malformed: Vec<Vec<u8>> = vec![
            b"\xff\xfe{\"type\":\"quit\"}".to_vec(),
            b"{\"type\":\"qu\xffit\"}".to_vec(),
            b"quit".to_vec(),
            b"{\"type\":\"quit\"".to_vec(),
            b"{\"type\":\"quit\"} {}".to_vec(),
            b"[\"quit\"]".to_vec(),
            b"[{\"type\":\"quit\"}]".to_vec(),
            b"null".to_vec(),
            b"\"quit\"".to_vec(),
            b"7".to_vec(),
            b"{}".to_vec(),
            b"{\"type\":7}".to_vec(),
            b"{\"type\":null}".to_vec(),
            b"{\"TYPE\":\"quit\"}".to_vec(),
            // A known key twice.
            b"{\"type\":\"set_bypass\",\"on\":true,\"on\":false}".to_vec(),
            b"{\"type\":\"quit\",\"type\":\"quit\"}".to_vec(),
            // Something missing, or of the wrong kind.
            b"{\"type\":\"set_bypass\"}".to_vec(),
            b"{\"type\":\"set_bypass\",\"on\":1}".to_vec(),
            b"{\"type\":\"set_bypass\",\"on\":\"true\"}".to_vec(),
            b"{\"type\":\"watch\",\"on\":null}".to_vec(),
            b"{\"type\":\"hello\"}".to_vec(),
            b"{\"type\":\"hello\",\"protocol\":-1}".to_vec(),
            b"{\"type\":\"hello\",\"protocol\":4294967296}".to_vec(),
            b"{\"type\":\"hello\",\"protocol\":1.5}".to_vec(),
            b"{\"type\":\"hello\",\"protocol\":1,\"role\":7}".to_vec(),
            b"{\"type\":\"start_calibration\"}".to_vec(),
            b"{\"type\":\"start_calibration\",\"id\":-1}".to_vec(),
            b"{\"type\":\"start_calibration\",\"id\":1.5}".to_vec(),
            b"{\"type\":\"start_calibration\",\"id\":\"1\"}".to_vec(),
            b"{\"type\":\"set_config\"}".to_vec(),
            b"{\"type\":\"hand_over\",\"shown\":{\"config\":{},\"bypass\":true}}".to_vec(),
            b"{\"type\":\"set_config\",\"config\":null}".to_vec(),
            b"{\"type\":\"set_config\",\"config\":{\"language\":\"fr\"}}".to_vec(),
            b"{\"type\":\"set_config\",\"config\":{\"expert\":\"yes\"}}".to_vec(),
            b"{\"type\":\"set_config\",\"config\":{\"input\":7}}".to_vec(),
            config("\"warmth\":null"),
            config("\"warmth\":\"0.0\""),
            config("\"warmth\":1e400"),
            // Deeper than anything of the protocol goes.
            nested.into_bytes(),
        ];
        for line in malformed {
            let decoded = decode_client(&line);
            let shown = String::from_utf8_lossy(&line).into_owned();
            assert_eq!(decoded, Err(Violation::Malformed), "{shown}");
        }

        let unusable: Vec<Vec<u8>> = vec![
            // Too large for the precision the chain works with.
            config("\"warmth\":1e60"),
            config("\"warmth\":-1e39"),
            b"{\"type\":\"start_calibration\",\"id\":9007199254740993}".to_vec(),
            b"{\"type\":\"end_calibration\",\"id\":18446744073709551615}".to_vec(),
            long_input.into_bytes(),
            b"{\"type\":\"set_config\",\"config\":{\"input\":\"a\\u0000b\"}}".to_vec(),
            // In either half of an offer.
            b"{\"type\":\"hand_over\",\"shown\":{\"config\":{\"macros\":{\"air\":1e60}},\"bypass\":true},\"agreed\":{\"config\":{},\"bypass\":true}}".to_vec(),
            b"{\"type\":\"hand_over\",\"shown\":{\"config\":{},\"bypass\":true},\"agreed\":{\"config\":{\"macros\":{\"air\":1e60}},\"bypass\":true}}".to_vec(),
        ];
        for line in unusable {
            let decoded = decode_client(&line);
            let shown = String::from_utf8_lossy(&line).into_owned();
            assert_eq!(decoded, Err(Violation::Unusable), "{shown}");
        }

        // What is tolerated: a type that is not known, fields that are
        // not known (also in a line without fields of its own, and in the
        // configuration), whole numbers for numbers, space around it all.
        assert_eq!(
            decode_client(b"{\"type\":\"set_lifetime\",\"lifetime\":\"stays\"}"),
            Ok(FromClient::Unknown)
        );
        let quit = Ok(FromClient::Request(Request::Quit));
        assert_eq!(
            decode_client(b"{\"type\":\"quit\",\"why\":{\"a\":[1,2]}}"),
            quit
        );
        assert_eq!(decode_client(b"  {\"type\" : \"quit\"}\r\n"), quit);
        assert_eq!(decode_client(b"{\"why\":null,\"type\":\"quit\"}"), quit);
        assert_eq!(
            decode_client(b"{\"type\":\"set_bypass\",\"on\":true,\"off\":false}"),
            Ok(FromClient::Request(Request::SetBypass(true)))
        );
        let partial = b"{\"type\":\"set_config\",\"config\":{\"future\":{\"x\":1e60},\"macros\":{\"warmth\":1,\"new\":2}}}";
        let mut expected = Config::default();
        expected.macros.warmth = 1.0;
        assert_eq!(
            decode_client(partial),
            Ok(FromClient::Request(Request::SetConfig(Box::new(expected))))
        );
        assert_eq!(
            decode_client(b"{\"type\":\"start_calibration\",\"id\":9007199254740992}"),
            Ok(FromClient::Request(Request::StartCalibration {
                id: MAX_ID
            }))
        );
    }

    #[test]
    fn what_the_service_sends_is_not_trusted_either() {
        let live = |meters: &str, bands: &str| {
            format!("{{\"type\":\"live\",\"meters\":{meters},\"bands\":{bands}}}").into_bytes()
        };
        let meters = |peak: &str| {
            format!(
                "{{\"input_peak_db\":{peak},\"input_rms_db\":0,\"output_peak_db\":0,\
                 \"output_rms_db\":0,\"gate_db\":0,\"compressor_db\":0,\"deesser_db\":0,\
                 \"limiter_db\":0,\"leveller_db\":0,\"voice\":0,\"active\":true}}"
            )
        };
        let bands = |count: usize| format!("[{}]", vec!["-60.5"; count].join(","));
        let calibration = |id: &str, phase: &str, progress: &str| {
            format!(
                "{{\"type\":\"calibration\",\"id\":{id},\"phase\":{phase},\"progress\":{progress}}}"
            )
            .into_bytes()
        };
        let finished = |floor: &str| {
            format!(
                "{{\"at\":\"finished\",\"report\":{{\"noise_floor_db\":{floor},\
                 \"speech_level_db\":-29,\"speech_peak_db\":-11,\"hints\":{{\"clipping\":false,\
                 \"too_quiet\":false,\"noisy\":false}},\"calibration\":{{\"input_gain_db\":5,\
                 \"noise_floor_db\":-62}}}}}}"
            )
        };
        let welcome_with = |from: &str, to: &str| {
            let line = encode_service(&FromService::Event(Event::Welcome(Box::new(welcome()))));
            let changed = text(&line).replace(from, to);
            assert_ne!(changed, text(&line));
            changed.into_bytes()
        };

        // The lines as they should be are taken.
        assert!(decode_service(&live(&meters("-3"), &bands(POINTS))).is_ok());
        assert!(decode_service(&calibration("1", &finished("-62.5"), "1")).is_ok());

        let unusable = [
            live(&meters("1e60"), "null"),
            live("null", &bands(POINTS - 1)),
            live("null", &bands(POINTS + 1)),
            live("null", &format!("[{}]", vec!["1e60"; POINTS].join(","))),
            calibration("1", "{\"at\":\"silence\"}", "1.5"),
            calibration("1", "{\"at\":\"silence\"}", "-0.1"),
            calibration("1", "{\"at\":\"silence\"}", "1e60"),
            calibration("9007199254740993", "{\"at\":\"silence\"}", "0"),
            calibration("1", &finished("1e60"), "1"),
            b"{\"type\":\"config\",\"answered\":9007199254740993,\"config\":{}}".to_vec(),
            b"{\"type\":\"config\",\"answered\":1,\"config\":{\"macros\":{\"air\":1e60}}}".to_vec(),
            welcome_with("\"warmth\":0.0", "\"warmth\":1e60"),
            welcome_with("\"rate\":48000", "\"rate\":0"),
            b"{\"type\":\"status\",\"audio\":{\"state\":\"running\"},\"bypass\":false,\"rate\":0,\"processed\":null,\"reach\":\"every\",\"tray\":false}"
                .to_vec(),
        ];
        for line in unusable {
            let decoded = decode_service(&line);
            assert_eq!(decoded, Err(Violation::Unusable), "{}", text(&line));
        }

        let malformed = [
            live(&meters("null"), "null"),
            live("7", "null"),
            welcome_with(",\"tray\":false", ""),
            live("null", "[null]"),
            calibration("1", "{\"at\":\"lunch\"}", "0"),
            calibration("1", "{\"at\":\"failed\",\"error\":\"bored\"}", "1"),
            calibration("1", "{\"at\":\"failed\"}", "1"),
            calibration("1", "\"silence\"", "0"),
            b"{\"type\":\"status\",\"audio\":{\"state\":\"asleep\"},\"bypass\":false,\"rate\":48000,\"reach\":\"every\",\"tray\":false}".to_vec(),
            b"{\"type\":\"status\",\"audio\":{\"state\":\"failed\"},\"bypass\":false,\"rate\":48000,\"reach\":\"every\",\"tray\":false}".to_vec(),
            b"{\"type\":\"status\",\"audio\":{\"state\":\"running\"},\"rate\":48000,\"reach\":\"every\",\"tray\":false}".to_vec(),
            b"{\"type\":\"status\",\"audio\":{\"state\":\"running\"},\"bypass\":false,\"reach\":\"every\",\"tray\":false}".to_vec(),
            b"{\"type\":\"status\",\"audio\":{\"state\":\"running\"},\"bypass\":false,\"rate\":48000,\"tray\":false}".to_vec(),
            b"{\"type\":\"status\",\"audio\":{\"state\":\"running\"},\"bypass\":false,\"rate\":48000,\"reach\":\"most\",\"tray\":false}".to_vec(),
            b"{\"type\":\"status\",\"audio\":{\"state\":\"failed\",\"trouble\":{\"processor\":{\"kind\":\"wrong_rate\"}}},\"bypass\":false,\"rate\":48000,\"reach\":\"every\",\"tray\":false}".to_vec(),
            b"{\"type\":\"status\",\"audio\":{\"state\":\"failed\",\"trouble\":{\"driver\":{\"kind\":\"format\"}}},\"bypass\":false,\"rate\":48000,\"reach\":\"every\",\"tray\":false}".to_vec(),
            welcome_with("\"as\":\"virtual\"", "\"as\":\"cable\""),
            welcome_with("\"name\":\"Deinklang Mikrofon\"", "\"nickname\":\"it\""),
            b"{\"type\":\"notice\",\"notice\":{\"kind\":\"unhappy\",\"file\":\"x\",\"fault\":{\"kind\":\"system\"}}}".to_vec(),
            b"{\"type\":\"inputs\",\"inputs\":[{\"id\":\"x\"}]}".to_vec(),
            b"{\"type\":\"inputs\",\"inputs\":{}}".to_vec(),
            b"{\"type\":\"refused\",\"reason\":\"full\"}".to_vec(),
            b"{\"type\":\"closing\"}".to_vec(),
            b"[\"closing\",\"asked\"]".to_vec(),
            welcome_with("\"lifetime\":\"windows\"", "\"lifetime\":\"forever\""),
            welcome_with("\"protocol\":7,", ""),
            welcome_with("\"goes_on\":false,", ""),
            welcome_with("\"windows\":1,", "\"windows\":-1,"),
        ];
        for line in malformed {
            let decoded = decode_service(&line);
            assert_eq!(decoded, Err(Violation::Malformed), "{}", text(&line));
        }

        // A name that is too long is cut on arrival as well, whoever sent
        // it: this side has to live with it.
        let long = "x".repeat(MAX_TEXT + 1);
        let named = |line: Vec<u8>| {
            let decoded = decode_service(&line);
            let Ok(FromService::Event(Event::Welcome(welcome))) = decoded else {
                panic!("{decoded:?}");
            };
            welcome
        };
        let name = "x".repeat(MAX_TEXT);
        let virtual_one = named(welcome_with("Deinklang Mikrofon", &long));
        assert_eq!(
            virtual_one.delivery,
            Delivery::Virtual { name: name.clone() }
        );
        let processed = format!("\"processed\":{{\"id\":\"{long}\",\"name\":\"{long}\"}}");
        let in_place = named(welcome_with("\"processed\":null", &processed));
        let id = name.clone();
        assert_eq!(in_place.status.processed, Some(InputDevice { id, name }));

        // A reason of a kind that is not known here is shown by its
        // name, or by the words that came with it.
        let status = |by: &str, reason: &str| {
            let line = format!(
                "{{\"type\":\"status\",\"audio\":{{\"state\":\"failed\",\"trouble\":{{\"{by}\":{reason}}}}},\"bypass\":false,\"rate\":44100,\"reach\":\"every\",\"tray\":false}}"
            );
            decode_service(line.as_bytes())
        };
        let backend = |words: &str| {
            Ok(FromService::Event(Event::Status(failed(
                AudioError::Backend(words.into()),
            ))))
        };
        assert_eq!(
            status("engine", "{\"kind\":\"on_fire\"}"),
            backend("on_fire")
        );
        assert_eq!(
            status("engine", "{\"kind\":\"on_fire\",\"words\":\"it burns\"}"),
            backend("it burns")
        );
        assert_eq!(
            status("engine", "{\"kind\":\"thread_not_started\"}"),
            Ok(FromService::Event(Event::Status(failed(
                AudioError::ThreadNotStarted(String::new())
            ))))
        );
        // Of a microphone that is processed in place, only the words are.
        for (reason, words) in [
            ("{\"kind\":\"on_fire\"}", ""),
            ("{\"kind\":\"on_fire\",\"words\":\"it burns\"}", "it burns"),
        ] {
            assert_eq!(
                status("processor", reason),
                Ok(FromService::Event(Event::Status(failed(
                    ProcessorTrouble::System(words.into())
                ))))
            );
        }
        let notice = decode_service(
            b"{\"type\":\"notice\",\"notice\":{\"kind\":\"not_saved\",\"file\":\"/x\",\"fault\":{\"kind\":\"disk_full\"}}}",
        );
        let expected = Notice::NotSaved(ConfigError {
            path: "/x".into(),
            fault: Fault::System("disk_full".into()),
        });
        assert_eq!(
            notice,
            Ok(FromService::Event(Event::Notice(Some(expected))))
        );

        // A report of a type that is not known here is ignored, and so
        // are fields that are not known.
        assert_eq!(
            decode_service(b"{\"type\":\"tray\",\"shown\":true}"),
            Ok(FromService::Unknown)
        );
        assert_eq!(
            decode_service(b"{\"type\":\"notice\",\"notice\":null,\"since\":7}"),
            Ok(FromService::Event(Event::Notice(None)))
        );
        // Nothing where a notice may be missing is no notice.
        assert_eq!(
            decode_service(b"{\"type\":\"notice\"}"),
            Ok(FromService::Event(Event::Notice(None)))
        );
    }

    #[test]
    fn measurements_that_are_not_numbers_go_out_as_nothing() {
        let broken = MeterSnapshot {
            input_peak_db: f32::NAN,
            input_rms_db: f32::NEG_INFINITY,
            output_peak_db: f32::INFINITY,
            output_rms_db: f32::NAN,
            gate_db: f32::NAN,
            compressor_db: f32::INFINITY,
            deesser_db: f32::NAN,
            limiter_db: f32::NAN,
            leveller_db: f32::NAN,
            voice: f32::NAN,
            active: true,
        };
        let mut bands = Box::new([-40.0; POINTS]);
        bands[0] = f32::NAN;
        bands[1] = f32::INFINITY;
        let line = encode_service(&FromService::Event(Event::Live(Live {
            meters: Some(broken),
            bands: Some(bands),
        })));
        let it = report_in(&line);
        let Event::Live(live) = it else { panic!() };
        let meters = live.meters.unwrap();
        assert_eq!(meters.input_peak_db, SILENCE_DB);
        assert_eq!(meters.input_rms_db, f32::MIN);
        assert_eq!(meters.output_peak_db, f32::MAX);
        assert_eq!(meters.output_rms_db, SILENCE_DB);
        assert_eq!((meters.gate_db, meters.compressor_db), (0.0, f32::MAX));
        assert_eq!((meters.deesser_db, meters.limiter_db), (0.0, 0.0));
        assert_eq!((meters.leveller_db, meters.voice), (0.0, 0.0));
        let bands = live.bands.unwrap();
        assert_eq!((bands[0], bands[1], bands[2]), (FLOOR_DB, f32::MAX, -40.0));

        let mut odd = report();
        odd.noise_floor_db = f32::NAN;
        odd.speech_level_db = f32::NAN;
        odd.speech_peak_db = f32::NAN;
        odd.calibration.input_gain_db = f32::NAN;
        odd.calibration.noise_floor_db = f32::NAN;
        let line = encode_service(&FromService::Event(Event::Calibration {
            id: u64::MAX,
            phase: Phase::Finished(Ok(odd)),
            progress: f32::NAN,
        }));
        let mut even = report();
        even.noise_floor_db = SILENCE_DB;
        even.speech_level_db = SILENCE_DB;
        even.speech_peak_db = SILENCE_DB;
        even.calibration.input_gain_db = 0.0;
        even.calibration.noise_floor_db = SILENCE_DB;
        let arrives = Event::Calibration {
            id: MAX_ID,
            phase: Phase::Finished(Ok(even)),
            progress: 0.0,
        };
        assert_eq!(report_in(&line), arrives);
        // Progress beyond its ends is brought back to them.
        for (sent, arrives) in [(7.0, 1.0), (-7.0, 0.0), (f32::INFINITY, 1.0)] {
            let line = encode_service(&FromService::Event(Event::Calibration {
                id: 1,
                phase: Phase::Speech,
                progress: sent,
            }));
            let expected = Event::Calibration {
                id: 1,
                phase: Phase::Speech,
                progress: arrives,
            };
            assert_eq!(decode_service(&line), Ok(FromService::Event(expected)));
        }
    }

    #[test]
    fn no_line_of_the_service_is_longer_than_a_line_may_be() {
        // Every text a welcome carries, as long as a system could make
        // it and of characters that take six bytes each on the line.
        let words = "\u{1}".repeat(100_000);
        let mut long = welcome();
        long.delivery = Delivery::Virtual {
            name: words.clone(),
        };
        long.service.config_file = Some(words.clone());
        long.service.program = words.clone();
        long.status = failed(AudioError::Backend(words.clone()));
        long.status.processed = Some(InputDevice {
            id: words.clone(),
            name: words.clone(),
        });
        long.notice = Some(Notice::NotSaved(ConfigError {
            path: PathBuf::from(&words),
            fault: Fault::System(words.clone()),
        }));
        long.config.input = Some("\"".repeat(config::MAX_INPUT));
        let line = encode_service(&FromService::Event(Event::Welcome(Box::new(long.clone()))));
        assert!(line.len() <= MAX_LINE, "{}", line.len());
        let arrived = welcome_in(report_in(&line));
        // What matters arrives whole, and of the texts their beginning.
        assert_eq!(arrived.config, long.config);
        assert_eq!(arrived.service.process, 4242);
        assert_eq!(arrived.service.program, "\u{1}".repeat(MAX_PROGRAM));
        let processed = arrived.status.processed.as_ref().unwrap();
        let name = processed.name.clone();
        assert_eq!(arrived.delivery, Delivery::Virtual { name });
        for text in [&processed.id, &processed.name] {
            assert!(words.starts_with(text.as_str()) && !text.is_empty());
        }
        let cut = matches!(
            &arrived.status.audio,
            AudioState::Failed(Trouble::Engine(AudioError::Backend(said)))
                if words.starts_with(said.as_str()) && !said.is_empty()
        );
        assert!(cut, "{:?}", arrived.status);

        // Ordinary long words are cut where a character ends.
        let umlauts = "ä".repeat(3_000);
        let line = encode_service(&FromService::Event(Event::Status(failed(
            AudioError::Backend(umlauts.clone()),
        ))));
        let cut = failed(AudioError::Backend("ä".repeat(MAX_TEXT / 2)));
        assert_eq!(report_in(&line), Event::Status(cut));
        // Also where the limit falls into the middle of one.
        let odd = format!("x{umlauts}");
        let line = encode_service(&FromService::Event(Event::Status(failed(
            AudioError::Backend(odd),
        ))));
        let cut = format!("x{}", "ä".repeat(MAX_TEXT / 2 - 1));
        let cut = failed(AudioError::Backend(cut));
        assert_eq!(report_in(&line), Event::Status(cut));

        // A list of more microphones than fit keeps the first of them,
        // and one whose identifier nothing could be made of is left out.
        let device = |number: usize| InputDevice {
            id: format!("alsa_input.{number:04}.{}", "x".repeat(500)),
            name: format!("Microphone {number} {}", "y".repeat(500)),
        };
        let mut devices: Vec<InputDevice> = (0..500).map(device).collect();
        devices.insert(
            1,
            InputDevice {
                id: "a\0b".into(),
                name: "Not a name".into(),
            },
        );
        let listed = |default: usize| {
            let line = encode_service(&FromService::Event(Event::Inputs {
                devices: devices.clone(),
                default: Some(devices[default].id.clone()),
            }));
            assert!(line.len() <= MAX_LINE, "{}", line.len());
            match report_in(&line) {
                Event::Inputs { devices, default } => (devices, default),
                other => panic!("{other:?}"),
            }
        };
        let (arrived, default) = listed(0);
        assert_eq!(default.as_ref(), Some(&devices[0].id));
        // The default is one of those that got through, or none.
        assert_eq!(listed(1).1, None);
        assert_eq!(listed(500).1, None);
        assert!(arrived.len() > 30 && arrived.len() < devices.len());
        // The identifiers whole, of the names what there was room for.
        assert_eq!(arrived[0].id, devices[0].id);
        assert_eq!(arrived[1].id, devices[2].id);
        assert!(devices[0].name.starts_with(&arrived[0].name));
        assert!(arrived[0].name.starts_with("Microphone 0 yyy"));
    }

    #[test]
    fn a_stage_or_a_reason_that_is_not_known_does_not_break_the_line() {
        let said = |audio: &str| {
            let line = format!(
                r#"{{"type":"status","audio":{audio},"bypass":false,"rate":48000,"processed":null,"reach":"every","tray":false}}"#
            );
            match report_in(line.as_bytes()) {
                Event::Status(status) => status.audio,
                other => panic!("{other:?}"),
            }
        };
        for stage in [
            r#""stage":"rebooting""#,
            r#""stage":"trying""#,
            r#""stage":"trying","n":1"#,
            r#""stage":"trying","n":0,"of":4"#,
            r#""stage":"trying","n":5,"of":4"#,
            r#""stage":"trying","n":1,"of":4000000000"#,
        ] {
            let state = said(&format!(r#"{{"state":"setting_up",{stage}}}"#));
            assert_eq!(state, AudioState::SettingUp(Stage::Preparing), "{stage}");
        }
        for why in ["", r#","why":"stolen""#] {
            let trouble = format!(r#"{{"processor":{{"kind":"unreadable"{why}}}}}"#);
            let state = said(&format!(r#"{{"state":"failed","trouble":{trouble}}}"#));
            let damaged = ProcessorTrouble::Unreadable(Unread::Damaged);
            assert_eq!(state, AudioState::Failed(damaged.into()), "{why}");
        }
    }

    #[test]
    fn a_default_that_is_not_in_the_list_is_none() {
        let line = br#"{"type":"inputs","inputs":[{"id":"a","name":"A"}],"default":"b"}"#;
        let devices = vec![InputDevice {
            id: "a".into(),
            name: "A".into(),
        }];
        let default = None;
        assert_eq!(report_in(line), Event::Inputs { devices, default });
    }

    /// A stream that hands out what it holds in pieces of the given size.
    struct Pieces<'a>(&'a [u8], usize);

    impl Read for Pieces<'_> {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            let count = self.0.len().min(self.1).min(into.len());
            into[..count].copy_from_slice(&self.0[..count]);
            self.0 = &self.0[count..];
            Ok(count)
        }
    }

    fn lines(stream: &[u8], piece: usize) -> Vec<Next> {
        let mut lines = Lines::new(Pieces(stream, piece));
        let mut all = Vec::new();
        loop {
            let next = lines.read();
            let last = !matches!(next, Next::Line(_));
            all.push(next);
            if last {
                return all;
            }
        }
    }

    #[test]
    fn a_stream_is_taken_apart_into_lines() {
        let line = |text: &str| Next::Line(text.as_bytes().to_vec());
        let stream = b"{\"type\":\"quit\"}\n\n  \r\n{\"a\":1}\r\n{\"b\":2}\nhalf a li";
        // However the bytes arrive: one at a time, a few, all at once.
        for piece in [1, 7, 1_000] {
            assert_eq!(
                lines(stream, piece),
                [
                    line("{\"type\":\"quit\"}\n"),
                    line("{\"a\":1}\r\n"),
                    line("{\"b\":2}\n"),
                    // Half a line at the end is the end.
                    Next::End
                ]
            );
        }
        assert_eq!(lines(b"", 10), [Next::End]);

        // A line of exactly the length a line may have passes ...
        let mut longest = vec![b'x'; MAX_LINE - 1];
        longest.push(b'\n');
        let mut stream = longest.clone();
        stream.extend_from_slice(b"next\n");
        assert_eq!(
            lines(&stream, 4_096),
            [Next::Line(longest.clone()), line("next\n"), Next::End]
        );
        // ... and one byte more does not, wherever the stream ends.
        longest.insert(0, b'x');
        assert_eq!(lines(&longest, 4_096), [Next::TooLong]);
        assert_eq!(lines(&vec![b'x'; MAX_LINE], 999), [Next::TooLong]);
        assert_eq!(lines(&vec![b'x'; 3 * MAX_LINE], 65_536), [Next::TooLong]);
        assert_eq!(lines(&vec![b'x'; MAX_LINE - 1], 4_096), [Next::End]);
    }

    /// A stream that fails.
    struct Broken;

    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::ConnectionReset.into())
        }
    }

    #[test]
    fn a_stream_that_fails_has_ended() {
        assert_eq!(Lines::new(Broken).read(), Next::End);
    }
}
