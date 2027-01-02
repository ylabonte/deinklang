//! Runs the interface without a window, audio or disk: as a smoke test of
//! every view, and to render pictures of them for looking at.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use deinklang_dsp::calibration::{self, Hints, Report};
use deinklang_dsp::eq::response_db;
use deinklang_dsp::util::SILENCE_DB;
use deinklang_dsp::{Calibration, Macros, Settings, Stage};
use deinklang_engine::identity::NAME;
use deinklang_engine::{InputDevice, MeterSnapshot, SAMPLE_RATE};
use deinklang_service::attach::offer::{Errand, Remedy, Step};
use deinklang_service::attach::{self, Outcome, Reach, Stage as SetupStage, State, Warning};
use deinklang_service::audio::Leaving;
use deinklang_service::config::{Error as ConfigError, Fault, OnClose};
use deinklang_service::link::Outage;
use deinklang_service::proto::{AudioState, Delivery, Lifetime, Notice, ProcessorTrouble};
use deinklang_service::wire::PROTOCOL;
use deinklang_text::{Amount, Language, Message, Preference, Texts, proof};
use eframe::egui::{self, Color32, Event, Key, Modifiers, Pos2, Rect, Shape, Stroke, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use crate::app::{App, MIN_WINDOW_SIZE, Status, WINDOW_SIZE};
use crate::attach::Press;
use crate::attach::testing::{Bench, OUTCOMES};
use crate::config::Config;
use crate::native::{Guide, Logs, Place};
use crate::widgets::{self, ButtonKind};
use crate::wizard::{Phase, Wizard};
use crate::{explain, icon, setting_up, theme};

/// Something with the spectrum of a voice: harmonics of a low fundamental
/// with two formants, falling off towards the top, over a little noise.
fn voice(len: usize) -> Vec<f32> {
    let mut noise = 12_345_u32;
    (0..len)
        .map(|n| {
            let t = n as f32 / SAMPLE_RATE as f32;
            let mut sample = 0.0;
            for harmonic in 1..=70 {
                let hz = 125.0 * harmonic as f32;
                let formant = |center: f32, width: f32| (-((hz - center) / width).powi(2)).exp();
                let level = 0.02 / harmonic as f32
                    + 0.05 * formant(600.0, 250.0)
                    + 0.02 * formant(2_600.0, 500.0);
                sample += level * (std::f32::consts::TAU * hz * t).sin();
            }
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            sample + 0.0004 * (noise as f32 / u32::MAX as f32 - 0.5)
        })
        .collect()
}

/// An app that looks as if someone were speaking into a Scarlett.
fn speaking(config: Config) -> App {
    let mut app = App::preview(config, Status::Running);
    app.devices = vec![InputDevice {
        id: "scarlett".into(),
        name: "Scarlett 2i2 3rd Gen Input 1 Mic/Inst/Line".into(),
    }];
    app.config.input = Some("scarlett".into());
    app
}

/// A plausible moment of speech.
const SPEECH: MeterSnapshot = MeterSnapshot {
    input_peak_db: -21.0,
    input_rms_db: -31.0,
    output_peak_db: -7.5,
    output_rms_db: -18.5,
    gate_db: 0.0,
    compressor_db: 4.6,
    deesser_db: 1.8,
    limiter_db: 0.0,
    // From a little further away than at calibration, where the leveller
    // is switched on.
    leveller_db: 6.4,
    voice: 0.96,
    active: true,
};

/// Every stage hard at work, which makes for the longest numbers.
const SHOUTING: MeterSnapshot = MeterSnapshot {
    input_peak_db: -1.0,
    input_rms_db: -9.0,
    output_peak_db: -1.0,
    output_rms_db: -8.0,
    gate_db: 9.8,
    compressor_db: 9.8,
    deesser_db: 9.8,
    limiter_db: 9.8,
    leveller_db: 14.8,
    voice: 1.0,
    active: true,
};

/// More than there should ever be: both meters at full scale, and every
/// stage turning down, or up, as far as it can be set to.
const CLIPPING: MeterSnapshot = MeterSnapshot {
    input_peak_db: 0.0,
    input_rms_db: -1.0,
    output_peak_db: 0.0,
    output_rms_db: -1.0,
    gate_db: 40.0,
    compressor_db: 40.0,
    deesser_db: 18.0,
    limiter_db: 12.0,
    leveller_db: 18.0,
    voice: 1.0,
    active: true,
};

/// Whether there is anything to measure in a view.
fn sounds(app: &App) -> bool {
    let faulted = Status::Failed(ProcessorTrouble::Faulted.into());
    let status = app.status();
    status == Status::Running || status == Status::Ready || status == faulted
}

/// Lets the displays settle on `moment`, or on nothing while there is no
/// sound: then there is nothing to measure either.
fn animate(harness: &mut Harness<'_, App>, steps: usize, moment: &MeterSnapshot) {
    let signal = voice(8_192);
    for _ in 0..steps {
        if sounds(harness.state()) {
            let mut script = harness.state().script();
            script.output = signal.clone();
            script.meters = Some(*moment);
        }
        harness.step();
    }
}

fn harness(app: App, render: bool) -> Harness<'static, App> {
    sized_harness(app, render, WINDOW_SIZE)
}

/// What the window under test calls something.
fn said(harness: &Harness<'_, App>, message: Message<'_>) -> String {
    harness.state().texts.say(message)
}

/// What it calls a control of the simple view for screen readers: its
/// name in one word, also where it stands under the control in two lines.
fn control(harness: &Harness<'_, App>, name: Message<'_>) -> String {
    said(harness, name).replace('\u{ad}', "")
}

/// What it calls the switch of the stage with this name.
fn stage(harness: &Harness<'_, App>, name: Message<'_>) -> String {
    let name = said(harness, name);
    said(harness, Message::StageSwitch { name: &name })
}

/// What it calls a parameter of the expert view.
fn parameter(harness: &Harness<'_, App>, group: Message<'_>, name: Message<'_>) -> String {
    let (group, name) = (said(harness, group), said(harness, name));
    said(
        harness,
        Message::ParameterOf {
            group: &group,
            name: &name,
        },
    )
}

fn sized_harness(app: App, render: bool, size: [f32; 2]) -> Harness<'static, App> {
    let builder = builder(size);
    let builder = if render { builder.wgpu() } else { builder };
    builder.build_ui_state(|ui, app: &mut App| frame(app, ui), app)
}

/// A frame of a window that can be seen, through the entry points and in
/// the order the real window uses. Its time is that of the test's frames.
fn frame(app: &mut App, ui: &mut egui::Ui) {
    let now = ui.input(|i| i.time);
    app.clock = Box::new(move || now);
    let mut frame = eframe::Frame::_new_kittest();
    eframe::App::logic(app, ui.ctx(), &mut frame);
    eframe::App::ui(app, ui, &mut frame);
}

/// What eframe does instead of a frame while the window that `info` tells
/// of cannot be seen: it runs the logic outside of any egui pass. What
/// that asked of the window system.
pub fn unseen(
    app: &mut App,
    ctx: &egui::Context,
    info: egui::ViewportInfo,
) -> Vec<egui::ViewportCommand> {
    let mut input = egui::RawInput::default();
    input.viewports.insert(egui::ViewportId::ROOT, info);
    let mut frame = eframe::Frame::_new_kittest();
    let mut done = ctx.run_logic(&input, |ctx| eframe::App::logic(app, ctx, &mut frame));
    let commands = done.viewport_commands.remove(&egui::ViewportId::ROOT);
    commands.unwrap_or_default()
}

/// A window of which nothing can be seen because others cover it.
pub fn covered() -> egui::ViewportInfo {
    egui::ViewportInfo {
        minimized: Some(false),
        occluded: Some(true),
        ..Default::default()
    }
}

/// What every harness here starts from. A character the typeface lacks
/// stops a test: the real window would go looking for it in the system's
/// fonts, and what it finds there is not ours to rely on.
fn builder(size: [f32; 2]) -> egui_kittest::HarnessBuilder<App> {
    Harness::builder()
        .with_size(vec2(size[0], size[1]))
        .with_pixels_per_point(1.0)
        // The frame rate of the real window; it decides what still counts
        // as a double click.
        .with_step_dt(1.0 / 30.0)
        .with_context_setup(theme::install)
}

/// A harness for a window that speaks a proof, whose marks no typeface
/// has to have. `draw` draws a frame.
fn proof_harness(
    app: App,
    mut draw: impl FnMut(&mut egui::Ui, &mut App) + 'static,
) -> Harness<'static, App> {
    assert!(app.texts == Texts::proof(app.texts.language()));
    let harness = builder(WINDOW_SIZE)
        .allow_missing_glyphs()
        .build_ui_state(move |ui, app: &mut App| draw(ui, app), app);
    // What a resting pointer brings up comes at once.
    harness.ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
    harness
}

fn report(hints: Hints) -> Report {
    Report {
        noise_floor_db: -63.0,
        speech_level_db: -33.4,
        speech_peak_db: -18.0,
        hints,
        calibration: Calibration {
            input_gain_db: 9.4,
            noise_floor_db: -63.0,
        },
    }
}

/// A configuration that sets `language`, and is the default otherwise.
fn speaks(language: Language) -> Config {
    Config {
        language: language.into(),
        ..Config::default()
    }
}

/// The microphone of a view in which it is processed in place, by the name
/// Windows gives one.
const SCARLETT: &str = "Mikrofon (Scarlett 2i2 USB)";

fn scarlett() -> InputDevice {
    InputDevice {
        id: "{0.0.1.00000000}.{6cf0a8b1}".into(),
        name: SCARLETT.into(),
    }
}

/// One whose name is longer than there is room for.
fn headset() -> InputDevice {
    InputDevice {
        id: "{0.0.1.00000000}.{b1d3772e}".into(),
        name: "Headset Microphone (2- HyperX Cloud III Wireless Gaming Headset)".into(),
    }
}

/// A window on a system that processes the real microphone itself.
fn in_place(language: Language, state: AudioState) -> App {
    in_place_with_helper(language, state).0
}

fn in_place_with_helper(language: Language, state: AudioState) -> (App, attach::Scripted) {
    let microphone = (state != AudioState::NotAttached).then(scarlett);
    let bench = Bench::new(state.clone());
    let helper = bench.helper.clone();
    let mut app = App::preview_in_place(speaks(language), state, microphone, Reach::Every);
    furnish(&mut app, bench, &[scarlett(), headset(), built_in()]);
    (app, helper)
}

/// What stands there where none is set up.
const SET_UP: [Message<'_>; 10] = [
    Message::SetUpTitle,
    Message::SetUpAbout { name: NAME },
    Message::SetUpWhich,
    Message::SetUpDefault,
    Message::SetUpPick { name: NAME },
    Message::SetUpBefore,
    Message::SetUpBeforeCalls,
    Message::SetUpBeforeAsking {
        name: NAME,
        setup: explain::SETUP_FILE,
    },
    Message::SetUpBeforeTime,
    Message::SetUpStart,
];

/// How the card writes `message`: the captions of its columns are capitals.
fn on_the_card(message: Message<'_>, texts: Texts) -> String {
    let words = texts.say(message);
    match message {
        Message::SetUpWhich | Message::SetUpBefore => words.to_uppercase(),
        _ => words,
    }
}

/// What else there is to say about setting up, on one page or another.
const ABOUT_SETTING_UP: [Message<'_>; 39] = [
    Message::SetUpNoMicrophone,
    Message::SetUpUnpackTitle,
    Message::SetUpBlocksUnsigned { name: NAME },
    Message::AskPrice,
    Message::AskInACall,
    Message::AskIfInACall,
    Message::AskMoveTitle,
    Message::AskMove {
        name: NAME,
        microphone: SCARLETT,
    },
    Message::MoveNoOther,
    Message::AskUpdate {
        name: NAME,
        microphone: SCARLETT,
    },
    Message::AskRepair {
        name: NAME,
        microphone: SCARLETT,
    },
    Message::AskSwitchesOn,
    Message::AskSwitchedOff { name: NAME },
    Message::AskSwitchOnByHand { name: NAME },
    Message::AskOtherEntry { name: NAME },
    Message::AskRepairSwitchesOn { name: NAME },
    Message::AskRemove { name: NAME },
    Message::RemoveFromMicrophone,
    Message::WorkingForeign,
    Message::StageAskingHidden,
    Message::StageTrying { n: 2, of: 4 },
    Message::WorkingOn,
    Message::WorkingLateTrying,
    Message::WorkingVeryLate { name: NAME },
    Message::UnsignedPrice,
    Message::UnsignedNotEveryWay,
    Message::UnsignedAllow,
    Message::OverCalibrate { name: NAME },
    Message::OverMovedCall {
        microphone: BUILT_IN,
    },
    Message::OverRepairedCall {
        microphone: SCARLETT,
    },
    Message::OverSetUpCutShort,
    Message::OverRemovalCutShort,
    Message::OverRepeated,
    Message::OverRemovedAbout,
    Message::NowLooking,
    Message::NowOnNone { name: NAME },
    Message::ProcessorRepairInVain,
    Message::ProcessorUpdateInVain,
    Message::SoundSettingsNotShown,
];

/// A microphone built into the machine.
const BUILT_IN: &str = "Mikrofonarray (Realtek(R) Audio)";

fn built_in() -> InputDevice {
    InputDevice {
        id: "{0.0.1.00000000}.{0a55c1d4}".into(),
        name: BUILT_IN.into(),
    }
}

/// Gives `app` the helper that `bench` has had at work, and the microphones
/// that are plugged in, of which the first is the default.
fn furnish(app: &mut App, bench: Bench, microphones: &[InputDevice]) {
    let default = microphones.first().map(|it| it.id.clone());
    {
        let mut script = app.script();
        script.inputs = Some(microphones.to_vec());
        script.default_input = default;
    }
    app.setting_up = Some(bench.it);
    app.guide = Some(Guide::new(|_, _| ()));
}

/// The first start with these `microphones`.
fn first_start(language: Language, microphones: &[InputDevice]) -> (App, attach::Scripted) {
    let bench = Bench::new(AudioState::NotAttached);
    let helper = bench.helper.clone();
    let nowhere = AudioState::NotAttached;
    let mut app = App::preview_in_place(speaks(language), nowhere, None, Reach::Every);
    furnish(&mut app, bench, microphones);
    (app, helper)
}

/// The first start with these `microphones`, of which the last is the default.
fn with_the_last_as_default(language: Language, microphones: &[InputDevice]) -> App {
    let (app, _) = first_start(language, microphones);
    app.script().default_input = microphones.last().map(|it| it.id.clone());
    app
}

/// A window in `state` with a page of the dialog that `prepare` goes to. That
/// begins on the card, or if there is a microphone, on that. It ends when the
/// window begins to be drawn.
fn at_a_page(language: Language, state: AudioState, prepare: impl FnOnce(&mut Bench)) -> App {
    at_a_page_among(
        &[scarlett(), headset(), built_in()],
        language,
        state,
        prepare,
    )
}

/// The same with these `microphones` plugged in.
fn at_a_page_among(
    microphones: &[InputDevice],
    language: Language,
    state: AudioState,
    prepare: impl FnOnce(&mut Bench),
) -> App {
    let mut bench = Bench::new(state);
    bench
        .it
        .take_inputs(microphones, Some(scarlett().id), f64::NEG_INFINITY);
    bench.processed = Some(scarlett());
    prepare(&mut bench);
    bench.pass(-bench.now);
    let state = bench.state.clone();
    let microphone = bench
        .processed
        .take()
        .filter(|_| state != AudioState::NotAttached);
    let mut app = App::preview_in_place(speaks(language), state, microphone, Reach::Every);
    furnish(&mut app, bench, microphones);
    with_logs(app)
}

/// Every page of the first start, and of the dialog around the setup.
fn views_of_setting_up(language: Language) -> Vec<(&'static str, App)> {
    use AudioState::{NotAttached, Ready, Running};
    let first = |microphones: &[InputDevice], warning| {
        let (app, helper) = first_start(language, microphones);
        helper.script().warning = warning;
        app
    };
    // Windows lets the user call one whatever they like.
    let renamed = |id: &str, name: &str| InputDevice {
        id: id.into(),
        name: name.into(),
    };
    let long = "The good microphone on the arm above the second screen, left of the lamp";
    let own = [renamed("long", long), renamed("short", "Podcast")];
    let many: Vec<InputDevice> = [scarlett(), headset(), built_in()]
        .into_iter()
        .chain((1..=6).map(|n| InputDevice {
            id: format!("{{0.0.1.00000000}}.{{{n}}}"),
            name: format!("Line In (Behringer UMC1820 {n})"),
        }))
        .collect();
    let many: Vec<InputDevice> = [many[0].clone()]
        .into_iter()
        .chain(own)
        .chain(many[1..].iter().cloned())
        .collect();
    let some = &[scarlett(), headset(), built_in()];
    // As it comes to be on a computer on which much has been plugged in and is
    // called, like most, by what it is.
    let others = (2..=18).map(|n| InputDevice {
        id: format!("{{0.0.1.00000000}}.{{f{n}}}"),
        name: match n % 3 {
            0 => format!("Headset Microphone ({n}- USB Audio Device)"),
            1 => format!("Microphone ({n}- Conference Camera with a Long Name Pro 4K)"),
            _ => format!("Line ({n}- USB Audio Device)"),
        },
    });
    let among_many: Vec<InputDevice> = [scarlett()].into_iter().chain(others).collect();
    let choose = |microphones: &[InputDevice], state, picked: Option<&InputDevice>| {
        at_a_page_among(microphones, language, state, |bench| {
            bench.press(Press::Remedy(Remedy::Choose));
            if let Some(picked) = picked {
                bench.press(Press::Pick(picked.id.clone()));
            }
        })
    };
    let page = |state, prepare: &dyn Fn(&mut Bench)| at_a_page(language, state, prepare);
    let trouble = |trouble: ProcessorTrouble| AudioState::Failed(trouble.into());
    let incomplete = || trouble(ProcessorTrouble::Incomplete);
    let outdated = || trouble(ProcessorTrouble::Outdated);
    let switched_off = || trouble(ProcessorTrouble::SwitchedOff);

    // `seconds` after Windows has got the permission.
    let working = |errand, stage, seconds: f64| {
        let state = match errand {
            Errand::Remove => Ready,
            _ => NotAttached,
        };
        page(state, &|bench| {
            bench.begin(errand);
            if stage != SetupStage::Asking {
                bench.state = AudioState::SettingUp(stage);
            }
            bench.script().state = State::Working(stage);
            bench.now = -seconds;
            bench.pass(0.0);
        })
    };
    let over = |errand, before: &AudioState, outcome, after: &AudioState| {
        page(before.clone(), &|bench| {
            bench.begin(errand);
            bench.end(outcome, after.clone());
            bench.pass(10.0);
        })
    };
    let consent = |outcome| {
        page(NotAttached, &|bench| {
            for _ in 0..2 {
                bench.begin(Errand::SetUp);
                bench.end(outcome, NotAttached);
                bench.pass(10.0);
                if bench.presses().contains(&Press::Step(Step::Unsigned)) {
                    bench.press(Press::Step(Step::Unsigned));
                    return;
                }
                bench.press(Press::Close);
            }
        })
    };
    let trying = SetupStage::Trying { n: 2, of: 4 };
    let mut views = vec![
        ("set-up", first(some, None)),
        ("set-up-one", first(&many[..1], None)),
        ("set-up-many", first(&many, None)),
        (
            "set-up-default-last",
            with_the_last_as_default(language, &many),
        ),
        ("set-up-none", first(&[], None)),
        (
            "set-up-smart-app-control",
            first(some, Some(Warning::BlocksUnsigned)),
        ),
        ("set-up-package", first(some, Some(Warning::PartMissing))),
        ("move", choose(some, Ready, None)),
        ("move-picked", choose(some, Running, Some(&built_in()))),
        (
            "move-many",
            choose(&among_many, Ready, Some(&among_many[2])),
        ),
        (
            // Picked is one that is out of sight at first.
            "move-many-last",
            choose(&among_many, Ready, among_many.last()),
        ),
        ("move-none", choose(&some[..1], Ready, None)),
        (
            "update",
            page(outdated(), &|bench| {
                bench.press(Press::Remedy(Remedy::Update));
            }),
        ),
        (
            "repair",
            page(incomplete(), &|bench| {
                bench.press(Press::Remedy(Remedy::Repair));
            }),
        ),
        (
            "repair-not-running",
            page(trouble(ProcessorTrouble::NotRunning), &|bench| {
                bench.press(Press::Remedy(Remedy::Repair));
            }),
        ),
        (
            "repair-switched-off",
            page(switched_off(), &|bench| {
                bench.press(Press::Remedy(Remedy::Repair));
            }),
        ),
        (
            "remove",
            page(Ready, &|bench| {
                bench.press(Press::Remove);
            }),
        ),
        (
            "remove-in-a-call",
            page(Running, &|bench| {
                bench.press(Press::Remove);
            }),
        ),
        (
            "working-asking",
            working(Errand::SetUp, SetupStage::Asking, 5.0),
        ),
        ("working-trying", working(Errand::SetUp, trying, 40.0)),
        (
            "working-putting-back",
            working(Errand::SetUp, SetupStage::PuttingBack, 95.0),
        ),
        (
            "working-removing",
            working(Errand::Remove, SetupStage::PuttingBack, 5.0),
        ),
        ("working-late", working(Errand::SetUp, trying, 200.0)),
        ("working-very-late", working(Errand::SetUp, trying, 400.0)),
        (
            "working-elsewhere",
            page(AudioState::SettingUp(SetupStage::Testing), &|bench| {
                bench.now = -30.0;
                bench.pass(0.0);
            }),
        ),
        (
            "consent",
            consent(Outcome::NothingLoaded { consent: false }),
        ),
        (
            "consent-out-of-time",
            consent(Outcome::OutOfTime { consent: false }),
        ),
        (
            "over-done-trouble",
            over(
                Errand::SetUp,
                &NotAttached,
                Outcome::FINISHED,
                &trouble(ProcessorTrouble::SoundOff),
            ),
        ),
        (
            "over-settling",
            page(NotAttached, &|bench| {
                bench.begin(Errand::SetUp);
                bench.now = -0.2;
                bench.end(Outcome::FINISHED, NotAttached);
            }),
        ),
        (
            "over-nothing-left",
            over(Errand::Repair, &incomplete(), Outcome::Failed, &NotAttached),
        ),
        (
            "over-repaired",
            over(Errand::Repair, &incomplete(), Outcome::FINISHED, &Ready),
        ),
        (
            "over-moved",
            over(Errand::Move, &Ready, Outcome::FINISHED, &Ready),
        ),
        (
            "over-moved-not-every",
            over(
                Errand::Move,
                &Ready,
                Outcome::Done {
                    reach: Reach::NotEvery,
                    tested: true,
                },
                &Ready,
            ),
        ),
        (
            "over-move-went-back",
            over(Errand::Move, &Ready, Outcome::WentBack, &Ready),
        ),
        (
            "over-updated",
            over(Errand::Update, &outdated(), Outcome::FINISHED, &Ready),
        ),
        (
            "over-update-went-back",
            over(Errand::Update, &outdated(), Outcome::WentBack, &outdated()),
        ),
        (
            "over-removed",
            over(Errand::Remove, &Ready, Outcome::FINISHED, &NotAttached),
        ),
        (
            "over-removal-failed",
            over(Errand::Remove, &Ready, Outcome::Failed, &incomplete()),
        ),
        (
            "over-removal-cut-short",
            over(
                Errand::Remove,
                &Ready,
                Outcome::CutShort,
                &trouble(ProcessorTrouble::SoundOff),
            ),
        ),
        (
            "over-repair-without-microphone",
            over(
                Errand::Repair,
                &incomplete(),
                Outcome::NoSuchMicrophone,
                &incomplete(),
            ),
        ),
        (
            "over-repair-incomplete",
            over(
                Errand::Repair,
                &incomplete(),
                Outcome::UndoIncomplete,
                &incomplete(),
            ),
        ),
        (
            "over-removal-incomplete",
            over(
                Errand::Remove,
                &incomplete(),
                Outcome::UndoIncomplete,
                &incomplete(),
            ),
        ),
        (
            "over-consent-taken-back",
            page(NotAttached, &|bench| {
                bench.begin(Errand::SetUp);
                bench.end(Outcome::NothingLoaded { consent: false }, NotAttached);
                bench.pass(10.0);
                bench.press(Press::Step(Step::Unsigned));
                bench.press(Press::Allow);
                bench.end(Outcome::OutOfTime { consent: true }, NotAttached);
                bench.pass(10.0);
            }),
        ),
        (
            "over-sound",
            over(
                Errand::StartSound,
                &trouble(ProcessorTrouble::SoundOff),
                Outcome::FINISHED,
                &Ready,
            ),
        ),
        (
            "over-sound-declined",
            over(
                Errand::StartSound,
                &trouble(ProcessorTrouble::SoundOff),
                Outcome::Declined,
                &trouble(ProcessorTrouble::SoundOff),
            ),
        ),
        (
            "over-sound-setup-not-started",
            over(
                Errand::StartSound,
                &trouble(ProcessorTrouble::SoundOff),
                Outcome::NotStarted,
                &trouble(ProcessorTrouble::SoundOff),
            ),
        ),
        (
            "over-sound-blocked",
            over(
                Errand::StartSound,
                &trouble(ProcessorTrouble::SoundOff),
                Outcome::Blocked,
                &trouble(ProcessorTrouble::SoundOff),
            ),
        ),
        (
            "over-sound-came-back",
            over(
                Errand::StartSound,
                &trouble(ProcessorTrouble::SoundOff),
                Outcome::Declined,
                &Ready,
            ),
        ),
        (
            "over-sound-setup-ended",
            over(
                Errand::StartSound,
                &trouble(ProcessorTrouble::SoundOff),
                Outcome::Stopped,
                &AudioState::Connecting,
            ),
        ),
        (
            "over-repeated",
            page(NotAttached, &|bench| {
                for _ in 0..2 {
                    bench.begin(Errand::SetUp);
                    bench.end(Outcome::Stopped, NotAttached);
                    bench.pass(10.0);
                    if bench.presses().len() > 1 && bench.script().begun.len() == 1 {
                        bench.press(Press::Close);
                    }
                }
            }),
        ),
        ("trouble-repair-in-vain", {
            page(incomplete(), &|bench| {
                bench.begin(Errand::Repair);
                bench.end(Outcome::FINISHED, incomplete());
                bench.pass(10.0);
                bench.press(Press::Close);
            })
        }),
        ("trouble-update-in-vain", {
            page(outdated(), &|bench| {
                bench.begin(Errand::Update);
                bench.end(Outcome::WentBack, outdated());
                bench.pass(10.0);
                bench.press(Press::Close);
            })
        }),
        ("place-not-shown", {
            let mut app = first(some, None);
            let guide = Guide::new(|_, not_shown| not_shown());
            guide.show(Place::SoundSettings, &egui::Context::default());
            app.guide = Some(guide);
            app
        }),
    ];
    views.extend(OUTCOMES.map(|(name, outcome)| {
        let after = match outcome {
            Outcome::Done { .. } | Outcome::AlreadyThere | Outcome::WentBack => Ready,
            Outcome::UndoIncomplete => incomplete(),
            Outcome::SoundNotStarted | Outcome::CutShort => trouble(ProcessorTrouble::SoundOff),
            _ => NotAttached,
        };
        let app = over(Errand::SetUp, &NotAttached, outcome, &after);
        (name_of_the_page(name), app)
    }));
    views
}

/// What the picture of an outcome is called.
fn name_of_the_page(outcome: &'static str) -> &'static str {
    let name = format!("over-{outcome}");
    // A few dozen short names, once for each time the views are made.
    Box::leak(name.into_boxed_str())
}

/// Every view of such a window.
fn views_in_place(language: Language) -> Vec<(&'static str, App)> {
    let some = |state| {
        let microphone = Some(headset());
        App::preview_in_place(speaks(language), state, microphone, Reach::NotEvery)
    };
    let original = |state| {
        let mut app = in_place(language, state);
        app.set_bypass(true);
        app
    };
    let failed = |error| {
        let mut app = in_place(language, AudioState::Ready);
        let mut wizard = Wizard::new();
        wizard.finish_with(Err(error));
        app.wizard = Some(wizard);
        app
    };
    let mut views = vec![
        ("in-place-active", in_place(language, AudioState::Running)),
        ("in-place-ready", in_place(language, AudioState::Ready)),
        ("in-place-long-name", {
            // With the sign that another one can be chosen.
            let app = in_place(language, AudioState::Ready);
            app.script().processed = Some(headset());
            app
        }),
        ("in-place-active-some", some(AudioState::Running)),
        ("in-place-ready-some", some(AudioState::Ready)),
        ("in-place-active-original", original(AudioState::Running)),
        ("in-place-ready-original", original(AudioState::Ready)),
        (
            // From a source tree, or where Windows does not say where the
            // program is.
            "in-place-not-set-up",
            App::preview_in_place(
                speaks(language),
                AudioState::NotAttached,
                None,
                Reach::Every,
            ),
        ),
        (
            // Nothing is known of the microphone yet.
            "in-place-connecting",
            App::preview_in_place(speaks(language), AudioState::Connecting, None, Reach::Every),
        ),
        (
            "in-place-setting-up",
            in_place(language, AudioState::SettingUp(SetupStage::Testing)),
        ),
        (
            "in-place-wizard-failed",
            failed(calibration::Error::NoSpeech),
        ),
        (
            "in-place-wizard-no-signal",
            failed(calibration::Error::NoSignal),
        ),
    ];
    let troubles = explain::processor_troubles().into_iter();
    views.extend(troubles.map(|(name, trouble)| {
        let state = AudioState::Failed(trouble.into());
        (name, in_place(language, state))
    }));
    views
}

/// Puts the pointer on the status in the top bar, for its hint.
fn point_at_the_status(harness: &mut Harness<'_, App>) {
    harness.ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
    let status = match harness.state().status() {
        Status::Ready => said(harness, Message::StatusReady),
        _ => said(
            harness,
            Message::StatusActive {
                delay: Amount::delay(harness.state().latency_ms()),
            },
        ),
    };
    let status = find_painted(harness, &status).expect("the status is on display");
    harness.hover_at(status.center());
}

/// Where a service of the views keeps a configuration that the window was
/// not told to use.
const ELSEWHERE: &str = "/home/anna/projects/podcast/deinklang/config.toml";

/// Every view the interface has, by name, in `language`.
fn views(language: Language) -> Vec<(&'static str, App)> {
    let simple = speaking(speaks(language));

    let mut expert = speaking(Config {
        macros: Macros {
            warmth: 0.3,
            presence: 0.5,
            air: 0.4,
            ..Macros::default()
        },
        ..speaks(language)
    });
    expert.config.set_expert(true);

    // Further from the microphone than when calibrating, with the leveller
    // making up for it: its control is turned up, where the other views
    // show it at zero.
    let mut distant = speaking(speaks(language));
    distant.config.toggle_stage(Stage::Leveller);
    assert_eq!(distant.config.macros.levelling_db, 15.0);

    let mut bypassed = speaking(speaks(language));
    bypassed.set_bypass(true);

    // Tuned for the shortest delay: the two stages that cost time are off,
    // and so is one of the others.
    let mut switched = speaking(speaks(language));
    for stage in [Stage::Denoise, Stage::Limiter, Stage::DeEsser] {
        switched.config.toggle_stage(stage);
    }

    let mut failed = App::preview(
        speaks(language),
        Status::Failed(
            deinklang_engine::Error::Backend("PipeWire: connection refused".into()).into(),
        ),
    );
    failed.config.input = Some("alsa_input.gone".into());

    // A system on which the window has no way to the sound yet.
    let unsupported = Status::Failed(deinklang_engine::Error::Unsupported.into());
    let without_sound = App::preview(speaks(language), unsupported);

    // What takes the most room in the top bar: no audio yet.
    let connecting = App::preview(speaks(language), Status::Connecting);

    // A change that could not be written: our sentence, the name of a file
    // and what the system said, which makes the longest line there is.
    let mut unsaved = speaking(speaks(language));
    unsaved.notice = Some(Notice::NotSaved(ConfigError {
        path: "/home/anna/.config/deinklang/config.toml".into(),
        fault: Fault::System("Permission denied (os error 13)".into()),
    }));

    // What was set last was dropped on the way to a service on another
    // file: a sentence of ours, and a long one.
    let mut left_behind = speaking(speaks(language));
    left_behind.left_behind = true;

    // No line to the service: it was ended, it is of an older version
    // (which can be replaced) or of a newer one (which is left alone),
    // and it keeps a file somewhere else, which makes a long line.
    let offline = |outage| App::preview(speaks(language), Status::Offline(outage));
    let version = |protocol, program: &str| Outage::OtherVersion {
        protocol,
        program: program.into(),
        process: 4711,
        lifetime: Lifetime::Stays,
        config_file: None,
    };
    let older = version(0, "0.0.9");
    let newer = version(PROTOCOL + 1, "10.12.3");
    let elsewhere = Outage::OtherConfiguration(ELSEWHERE.into());
    // The logs are wanted most when there is no service: what became of the
    // click is said also then.
    let without_logs = with_logs_not_shown(speaking(speaks(language)));
    let without_either = with_logs_not_shown(offline(Outage::Ended));

    let wizard = move |prepare: fn(&mut Wizard)| {
        let mut app = speaking(speaks(language));
        let mut wizard = Wizard::new();
        prepare(&mut wizard);
        app.wizard = Some(wizard);
        app
    };

    let mut views = vec![
        ("simple", simple),
        ("expert", expert),
        ("leveller", distant),
        ("bypassed", bypassed),
        ("stages-off", switched),
        ("failed", failed),
        ("no-sound-yet", without_sound),
        ("connecting", connecting),
        ("not-saved", unsaved),
        ("left-behind", left_behind),
        ("logs-not-shown", without_logs),
        ("logs-not-shown-offline", without_either),
        ("service-ended", offline(Outage::Ended)),
        ("service-older", offline(older)),
        ("service-newer", offline(newer)),
        ("service-other-file", offline(elsewhere)),
        ("wizard-intro", wizard(|_| {})),
        (
            "wizard-silence",
            wizard(|w| w.show(Phase::Silence, 60_000.0 / 144_000.0)),
        ),
        // The moment the countdown gives way to a bar that is still empty.
        (
            "wizard-speech-begins",
            wizard(|w| w.show(Phase::Speech, 0.0)),
        ),
        (
            "wizard-speech",
            wizard(|w| w.show(Phase::Speech, 150_000.0 / 384_000.0)),
        ),
        (
            "wizard-result",
            wizard(|w| {
                w.finish_with(Ok(report(Hints {
                    too_quiet: true,
                    ..Hints::default()
                })));
            }),
        ),
        (
            // Everything there is to say about a measurement at once.
            "wizard-result-hints",
            wizard(|w| {
                w.finish_with(Ok(report(Hints {
                    clipping: true,
                    too_quiet: true,
                    noisy: true,
                })));
            }),
        ),
        (
            "wizard-failed",
            wizard(|w| w.finish_with(Err(calibration::Error::NoSpeech))),
        ),
        (
            "wizard-too-short",
            wizard(|w| w.finish_with(Err(calibration::Error::TooShort))),
        ),
        (
            "wizard-no-signal",
            wizard(|w| w.finish_with(Err(calibration::Error::NoSignal))),
        ),
    ];
    views.extend(views_in_place(language));
    views.extend(views_of_setting_up(language));
    views
}

/// A window on a program with an icon in the tray, on a system that keeps
/// logs: with everything there is to set.
fn with_everything_to_set(language: Language, delivery: Delivery) -> App {
    let mut app = App::preview_with_tray(speaks(language), delivery);
    app.script().processed = Some(scarlett());
    furnish(&mut app, Bench::new(AudioState::Running), &[scarlett()]);
    with_logs(app)
}

/// Where the logs are on such a system: only Windows is one so far.
const LOGS: &str = r"C:\Users\Anna\AppData\Local\deinklang";

/// `app` on a system that keeps logs, and does not show the folder when it
/// is asked to.
fn with_logs(mut app: App) -> App {
    app.logs = Some(Logs::new(LOGS.into(), |_, not_shown| not_shown()));
    app
}

/// `app` on such a system after it was asked.
fn with_logs_not_shown(app: App) -> App {
    let app = with_logs(app);
    let logs = app.logs.as_ref().unwrap();
    logs.open(&egui::Context::default());
    app
}

/// What opens from the top bar, by name, with what opens it: the list of
/// microphones, and the settings as they are now, with a tray, with all
/// there is to them where the real microphone is processed, and without a
/// service on a system that keeps logs.
fn lists(language: Language) -> Vec<(&'static str, Message<'static>, App)> {
    let window = || speaking(speaks(language));
    let microphone = Delivery::Virtual {
        name: "Deinklang Microphone".into(),
    };
    let mut quits = speaks(language);
    quits.on_close = OnClose::Quit;
    vec![
        ("microphones", Message::Microphone, window()),
        ("settings", Message::Settings, window()),
        (
            "settings-tray",
            Message::Settings,
            App::preview_with_tray(quits, microphone),
        ),
        (
            // The most there is.
            "settings-in-place",
            Message::Settings,
            with_everything_to_set(language, Delivery::Direct),
        ),
        (
            // Nothing can be set, but the logs can be looked at.
            "settings-offline",
            Message::Settings,
            with_logs(App::preview(
                speaks(language),
                Status::Offline(Outage::Ended),
            )),
        ),
    ]
}

/// Scrolls the parameters of the expert view to their end, where the
/// window as it opens does not show them.
fn scroll_to_the_end(harness: &mut Harness<'_, App>) {
    // The wheel moves what the pointer is over.
    let over = parameter(harness, Message::Levels, Message::Output);
    let over = harness.get_by_label(&over).rect().center();
    harness.hover_at(over);
    harness.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -5_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    // The view glides there.
    harness.run_steps(30);
    harness.remove_cursor();
    harness.run_steps(2);
    let last = said(harness, Message::Ceiling);
    let shows_the_last = all_painted(harness)
        .iter()
        .any(|painted| painted.text == last && within(painted.rect, painted.clip));
    assert!(shows_the_last, "the parameters did not scroll to their end");
}

/// What is left for the window on a screen of 1920x1080 at 150 %, above
/// the taskbar and below its title bar.
const LAPTOP_SIZE: [f32; 2] = [1264.0, 634.0];

/// Shows every scene there is a picture of, one after the other, each
/// under the name of its picture: every view in the window as it opens
/// (`simple-de`), and in the window as it opens on a laptop
/// (`simple-de-laptop`) and the smallest one (`simple-de-small`) with every
/// stage working hard, which is when space is tightest; the parameters the
/// expert view has further down (`expert-de-end`); the hint on the status
/// where the real microphone is processed (`in-place-ready-de-hint`), and
/// everything that can be wrong there (`trouble-faulted-de`); what
/// opens from the top bar ([`lists`]: `microphones-de`, `settings-de`). The
/// pictures and the check of the layout go through the same scenes: what
/// the check passes is what the pictures show.
fn scenes(language: Language, render: bool, mut show: impl FnMut(&str, &mut Harness<'_, App>)) {
    let tag = language.tag();
    for (size, moment, suffix) in [
        (WINDOW_SIZE, &SPEECH, ""),
        (LAPTOP_SIZE, &SHOUTING, "-laptop"),
        (MIN_WINDOW_SIZE, &SHOUTING, "-small"),
    ] {
        for (name, app) in views(language) {
            // Around a page of the setup nothing of the stages can be read, and
            // the level on it is to look like that of a voice.
            let moment = if app.page().is_some() {
                &SPEECH
            } else {
                moment
            };
            let mut harness = sized_harness(app, render, size);
            animate(&mut harness, 12, moment);
            show(&format!("{name}-{tag}{suffix}"), &mut harness);
            if name == "expert" {
                scroll_to_the_end(&mut harness);
                show(&format!("{name}-{tag}{suffix}-end"), &mut harness);
            }
            // The hint on the status, which has the most to say there.
            if matches!(name, "in-place-active" | "in-place-ready")
                || matches!(name, "in-place-active-some" | "in-place-ready-some")
                || matches!(name, "in-place-active-original" | "in-place-ready-original")
            {
                point_at_the_status(&mut harness);
                animate(&mut harness, 3, moment);
                show(&format!("{name}-{tag}{suffix}-hint"), &mut harness);
            }
        }
        for (name, selector, app) in lists(language) {
            let mut harness = sized_harness(app, render, size);
            animate(&mut harness, 12, moment);
            harness.get_by_label(&said(&harness, selector)).click();
            animate(&mut harness, 3, moment);
            assert!(egui::Popup::is_any_open(&harness.ctx), "{name}");
            show(&format!("{name}-{tag}{suffix}"), &mut harness);
        }
    }
}

#[test]
fn a_view_without_sound_shows_none() {
    let (mut with, mut without) = (0, 0);
    for (name, app) in views(Language::En) {
        let mut harness = harness(app, false);
        animate(&mut harness, 4, &SPEECH);
        let app = harness.state();
        let sounds = sounds(app);
        *if sounds { &mut with } else { &mut without } += 1;
        assert_eq!(app.meters.input.peak > SILENCE_DB, sounds, "{name}");
        assert_eq!(app.meters.output.peak > SILENCE_DB, sounds, "{name}");
    }
    // There are views of either kind.
    assert!(with > 0 && without > 0);
}

/// When the window wants its next frame, if nothing arrives and nobody
/// touches it.
fn next_frame(harness: &Harness<'_, App>) -> Duration {
    harness.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

/// Draws the window as often as it asks for it, and says how many frames it
/// took until it asked for none within the next minutes.
fn frames_until_it_rests(harness: &mut Harness<'_, App>) -> usize {
    (0..200)
        .find(|_| {
            let rests = next_frame(harness) > Duration::from_secs(600);
            if !rests {
                harness.step();
            }
            rests
        })
        .expect("a window without sound that goes on drawing")
}

#[test]
fn a_window_without_sound_is_not_drawn_again_until_something_happens() {
    for expert in [false, true] {
        let mut config = Config::default();
        config.set_expert(expert);
        let unsupported = Status::Failed(deinklang_engine::Error::Unsupported.into());
        let mut harness = harness(App::preview(config, unsupported), false);
        frames_until_it_rests(&mut harness);

        // A click is drawn at once, reaches the service without another
        // touch, and then there is quiet again.
        let settings = harness.state().script().settings;
        harness
            .get_by_label(&stage(&harness, Message::NoiseFilter))
            .click();
        harness.step();
        assert_eq!(next_frame(&harness), Duration::ZERO);
        frames_until_it_rests(&mut harness);
        let app = harness.state();
        assert!(!app.config.effective_settings().denoise.enabled);
        assert_eq!(app.script().settings, app.config.effective_settings());
        assert_ne!(app.script().settings, settings);
    }
}

#[test]
fn what_is_set_in_a_frame_is_handed_on_without_waiting_for_the_user_to_move() {
    let unsupported = Status::Failed(deinklang_engine::Error::Unsupported.into());
    let app = App::preview(Config::default(), unsupported);
    // Set while a frame is drawn, as by a control, and not by anything
    // for which egui draws another frame in any case.
    let set = Rc::new(Cell::new(None));
    let setting = set.clone();
    let mut harness = builder(WINDOW_SIZE).build_ui_state(
        move |ui, app: &mut App| {
            let now = ui.input(|i| i.time);
            app.clock = Box::new(move || now);
            let mut frame = eframe::Frame::_new_kittest();
            eframe::App::logic(app, ui.ctx(), &mut frame);
            if let Some(warmth) = setting.take() {
                app.config.macros.warmth = warmth;
            }
            eframe::App::ui(app, ui, &mut frame);
        },
        app,
    );
    frames_until_it_rests(&mut harness);
    set.set(Some(0.8));
    harness.step();
    assert_eq!(next_frame(&harness), Duration::ZERO);
    frames_until_it_rests(&mut harness);
    let app = harness.state();
    assert_eq!(app.config.macros.warmth, 0.8);
    assert_eq!(app.script().settings, app.config.effective_settings());
}

#[test]
fn a_window_with_sound_moves_steadily_and_comes_to_rest_when_the_sound_ends() {
    let mut harness = started();
    animate(&mut harness, 10, &SPEECH);
    let next = next_frame(&harness);
    let interval = Duration::from_millis(33);
    assert!(next > Duration::ZERO && next <= interval, "{next:?}");

    let gone = deinklang_engine::Error::Backend("gone".into());
    harness.state().script().state = AudioState::Failed(gone.into());
    harness.step();
    // The bars fall back first, and are not left hanging. After that the
    // window only looks once a second whether the sound is back.
    let steps = (0..500).find(|_| {
        harness.step();
        next_frame(&harness) > 10 * interval
    });
    assert!(steps.is_some_and(|steps| steps > 10), "{steps:?}");
    assert!(harness.state().meters.input.hold <= crate::widgets::METER_FLOOR_DB);
}

#[test]
fn the_mark_of_the_program_stands_at_the_left_of_the_top_bar() {
    let harness = started();
    let name = find_painted(&harness, NAME).unwrap().left_center();
    let painted = shapes(&harness);
    let filled = |shape: &Shape| match shape {
        Shape::Rect(rect) => Some((rect.rect, rect.fill)),
        _ => None,
    };
    let square = |(rect, fill): (Rect, Color32)| {
        let side = icon::SIDE;
        (rect.size() - vec2(side, side)).length() < 0.01 && fill == theme::ACCENT
    };
    let marks: Vec<usize> = (0..painted.len())
        .filter(|&at| filled(painted[at]).is_some_and(square))
        .collect();
    assert_eq!(marks.len(), 1);
    let at = marks[0];
    let (mark, ground) = filled(painted[at]).unwrap();
    assert!(mark.right() < name.x && mark.y_range().contains(name.y));
    // With its waveform on it.
    for bar in &painted[at + 1..at + 5] {
        let (bar, ink) = filled(bar).unwrap();
        assert!(within(bar, mark) && ink != ground, "{bar:?}");
    }
}

/// Draws every view a few frames long; a panic anywhere in the interface
/// code fails this.
#[test]
fn every_view_draws() {
    for language in Language::ALL {
        for (name, app) in views(language) {
            let before = app.config.clone();
            let mut harness = harness(app, false);
            animate(&mut harness, 4, &SPEECH);
            assert_eq!(harness.state().texts.language(), language, "{name}");
            assert_eq!(
                harness.state().config,
                before,
                "{name}: drawing must not change the configuration"
            );
        }
    }
}

/// Renders every scene (see [`scenes`]) in every language to
/// `target/preview/NAME.png`. Needs a graphics adapter, so it only runs
/// when asked for: `cargo test -p deinklang render_views -- --ignored`.
#[test]
#[ignore = "needs a graphics adapter"]
fn render_views() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/preview");
    std::fs::create_dir_all(&dir).unwrap();
    for language in Language::ALL {
        scenes(language, true, |name, harness| {
            let image = harness.render().unwrap();
            image.save(dir.join(format!("{name}.png"))).unwrap();
        });
    }
}

/// A few frames, so that what a click changed has been drawn again.
fn settle(harness: &mut Harness<'_, App>) {
    for _ in 0..3 {
        harness.step();
    }
}

/// Presses at `from`, moves by `by` in a few steps like a hand would, and
/// lets go.
fn drag(harness: &mut Harness<'_, App>, from: Pos2, by: Vec2) {
    harness.hover_at(from);
    harness.step();
    harness.drag_at(from);
    harness.step();
    for step in 1..=5 {
        harness.hover_at(from + by * (step as f32 / 5.0));
        harness.step();
    }
    harness.drop_at(from + by);
    settle(harness);
}

/// A text as it was painted.
struct Painted {
    text: String,
    /// Where its ink is.
    rect: Rect,
    /// The part of the window it was allowed to paint into.
    clip: Rect,
    /// Its place in the order of painting: later is further up.
    order: usize,
    /// Whether it ends in an ellipsis for want of room: `text` is all of
    /// it either way.
    shortened: bool,
}

impl Painted {
    /// The part of the ink that can be seen.
    fn visible(&self) -> Rect {
        self.rect.intersect(self.clip)
    }

    fn is_visible(&self) -> bool {
        self.visible().is_positive() && !self.text.trim().is_empty()
    }
}

/// Adds the texts in `shape`, which may be a group of shapes.
fn collect_texts(shape: &Shape, clip: Rect, order: usize, into: &mut Vec<Painted>) {
    match shape {
        Shape::Text(text) => into.push(Painted {
            text: text.galley.text().to_owned(),
            rect: text.visual_bounding_rect(),
            clip,
            order,
            shortened: text.galley.elided,
        }),
        Shape::Vec(shapes) => {
            for shape in shapes {
                collect_texts(shape, clip, order, into);
            }
        }
        _ => {}
    }
}

/// Every text that was painted in the last frame, in the order of
/// painting.
fn all_painted(harness: &Harness<'_, App>) -> Vec<Painted> {
    let mut texts = Vec::new();
    for (order, clipped) in harness.output().shapes.iter().enumerate() {
        collect_texts(&clipped.shape, clipped.clip_rect, order, &mut texts);
    }
    texts
}

/// The texts on display with their places, also those that are only painted
/// and that a search by label does not find.
fn painted(harness: &Harness<'_, App>) -> Vec<(String, Rect)> {
    all_painted(harness)
        .into_iter()
        .map(|painted| (painted.text, painted.rect))
        .collect()
}

/// Where a text containing `part` is on display.
fn find_painted(harness: &Harness<'_, App>, part: &str) -> Option<Rect> {
    painted(harness)
        .into_iter()
        .find_map(|(text, rect)| text.contains(part).then_some(rect))
}

/// Whether exactly `text` is on display, all of it.
fn shows_whole(harness: &Harness<'_, App>, text: &str) -> bool {
    let all = all_painted(harness);
    all.iter().any(|it| it.text == text && !it.shortened)
}

/// Every shape painted in the last frame, in the order of painting. None
/// of those that are looked at here is part of a group.
fn shapes<'a>(harness: &'a Harness<'_, App>) -> Vec<&'a Shape> {
    let shapes = &harness.output().shapes;
    shapes.iter().map(|clipped| &clipped.shape).collect()
}

/// The colour of the dot in front of the status that reads `status`.
#[track_caller]
fn dot_beside(harness: &Harness<'_, App>, status: &str) -> Color32 {
    let text = find_painted(harness, status).unwrap();
    let dots: Vec<Color32> = shapes(harness)
        .into_iter()
        .filter_map(|shape| match shape {
            Shape::Circle(dot) => {
                let gap = text.left() - dot.center.x;
                let beside = (0.0..20.0).contains(&gap) && text.y_range().contains(dot.center.y);
                beside.then_some(dot.fill)
            }
            _ => None,
        })
        .collect();
    assert_eq!(dots.len(), 1, "{status}: {dots:?}");
    dots[0]
}

/// The colours of the banner that reads `message`: its ground and its edge.
#[track_caller]
fn banner_around(harness: &Harness<'_, App>, message: &str) -> (Color32, Color32) {
    let text = find_painted(harness, message).unwrap();
    let banners: Vec<_> = shapes(harness)
        .into_iter()
        .filter_map(|shape| match shape {
            Shape::Rect(banner) if within(text, banner.rect) && !banner.stroke.is_empty() => {
                Some((banner.fill, banner.stroke.color))
            }
            _ => None,
        })
        .collect();
    assert_eq!(banners.len(), 1, "{message}: {banners:?}");
    banners[0]
}

/// Those of a banner in `color`.
fn banner_in(color: Color32) -> (Color32, Color32) {
    (theme::fade(color, 0.12), theme::fade(color, 0.5))
}

fn started() -> Harness<'static, App> {
    let mut harness = harness(speaking(Config::default()), false);
    settle(&mut harness);
    harness
}

#[test]
fn tabs_switch_between_simple_and_expert() {
    let mut harness = started();
    assert!(
        harness
            .query_by_label(&parameter(
                &harness,
                Message::Compressor,
                Message::Threshold
            ))
            .is_none()
    );

    harness
        .get_by_label(&said(&harness, Message::Expert))
        .click();
    settle(&mut harness);
    assert!(harness.state().config.expert);
    // The expert view starts from what the simple controls had set.
    assert_eq!(
        harness.state().config.settings,
        Macros::default().to_settings(&Calibration::default())
    );
    assert!(
        harness
            .query_by_label(&parameter(
                &harness,
                Message::Compressor,
                Message::Threshold
            ))
            .is_some()
    );
    assert!(
        harness
            .query_by_label(&said(&harness, Message::Noise))
            .is_none()
    );

    harness
        .get_by_label(&said(&harness, Message::Simple))
        .click();
    settle(&mut harness);
    assert!(!harness.state().config.expert);
    assert!(
        harness
            .query_by_label(&said(&harness, Message::Noise))
            .is_some()
    );
}

#[test]
fn a_knob_turns_when_dragged_and_resets_on_double_click() {
    let mut harness = started();
    let center = harness
        .get_by_label(&said(&harness, Message::Noise))
        .rect()
        .center();
    // 170 pixels are the whole range; upwards is more.
    drag(&mut harness, center, vec2(0.0, -51.0));
    let value = harness.state().config.macros.denoise;
    assert!((value - 0.8).abs() < 0.05, "{value}");
    // The other controls stay where they are.
    assert_eq!(harness.state().config.macros.deess, Macros::default().deess);

    // Two clicks in quick succession.
    harness
        .get_by_label(&said(&harness, Message::Noise))
        .click();
    harness.step();
    harness
        .get_by_label(&said(&harness, Message::Noise))
        .click();
    settle(&mut harness);
    assert_eq!(
        harness.state().config.macros.denoise,
        Macros::default().denoise
    );
}

#[test]
fn a_tone_knob_goes_both_ways() {
    let mut harness = started();
    let center = harness
        .get_by_label(&said(&harness, Message::Warmth))
        .rect()
        .center();
    drag(&mut harness, center, vec2(0.0, 40.0));
    assert!(harness.state().config.macros.warmth < -0.3);
    // Dragging far beyond the end stops at the end.
    drag(&mut harness, center, vec2(0.0, -400.0));
    assert_eq!(harness.state().config.macros.warmth, 1.0);
}

#[test]
fn original_button_switches_the_bypass() {
    let mut harness = started();
    harness
        .get_by_label(&said(&harness, Message::HearOriginal))
        .click();
    settle(&mut harness);
    assert!(harness.state().bypass);
    harness
        .get_by_label(&said(&harness, Message::OriginalOn))
        .click();
    settle(&mut harness);
    assert!(!harness.state().bypass);
}

#[test]
fn calibration_runs_from_button_to_applied_result() {
    let mut harness = started();
    harness
        .get_by_label(&said(&harness, Message::Calibrate))
        .click();
    settle(&mut harness);
    assert_eq!(
        harness.state().wizard.as_ref().map(|w| w.phase().clone()),
        Some(crate::wizard::Phase::Intro)
    );

    harness
        .get_by_label(&said(&harness, Message::StartMeasuring))
        .click();
    settle(&mut harness);
    assert_eq!(
        harness.state().wizard.as_ref().map(|w| w.phase().clone()),
        Some(crate::wizard::Phase::Silence)
    );

    harness
        .state_mut()
        .wizard
        .as_mut()
        .unwrap()
        .finish_with(Ok(report(Hints::default())));
    settle(&mut harness);
    harness
        .get_by_label(&said(&harness, Message::Apply))
        .click();
    settle(&mut harness);
    let app = harness.state();
    assert!(app.wizard.is_none());
    assert_eq!(app.config.calibration.input_gain_db, 9.4);
    assert_eq!(app.config.effective_settings().input_gain_db, 9.4);
}

#[test]
fn calibration_can_be_discarded() {
    let mut harness = started();
    harness
        .get_by_label(&said(&harness, Message::Calibrate))
        .click();
    settle(&mut harness);
    harness
        .state_mut()
        .wizard
        .as_mut()
        .unwrap()
        .finish_with(Ok(report(Hints::default())));
    settle(&mut harness);
    harness
        .get_by_label(&said(&harness, Message::Discard))
        .click();
    settle(&mut harness);
    assert!(harness.state().wizard.is_none());
    assert_eq!(harness.state().config.calibration, Calibration::default());
}

#[test]
fn expert_controls_change_their_parameters() {
    let mut harness = started();
    harness
        .get_by_label(&said(&harness, Message::Expert))
        .click();
    settle(&mut harness);
    let before = harness.state().config.settings;

    harness
        .get_by_label(&said(&harness, Message::Compressor))
        .click();
    settle(&mut harness);
    assert!(!harness.state().config.settings.compressor.enabled);

    let slider = harness
        .get_by_label(&parameter(&harness, Message::Levels, Message::Output))
        .rect();
    drag(&mut harness, slider.center(), vec2(-20.0, 0.0));
    let after = harness.state().config.settings;
    assert!(after.output_gain_db < before.output_gain_db - 3.0);
    // Nothing else moved.
    assert_eq!(after.gate, before.gate);
    assert_eq!(after.input_gain_db, before.input_gain_db);
}

#[test]
fn another_microphone_can_be_selected() {
    let mut harness = started();
    harness
        .get_by_label(&said(&harness, Message::Microphone))
        .click();
    settle(&mut harness);
    harness
        .get_by_label(&said(&harness, Message::SystemDefault))
        .click();
    settle(&mut harness);
    assert_eq!(harness.state().config.input, None);
}

#[test]
fn a_click_on_a_stage_switches_it() {
    let mut harness = started();
    let ms = |samples: usize| samples as f32 * 1000.0 / SAMPLE_RATE as f32;
    assert_eq!(harness.state().latency_ms(), ms(960 + 119));

    harness
        .get_by_label(&stage(&harness, Message::NoiseFilter))
        .click();
    settle(&mut harness);
    let app = harness.state();
    assert!(!app.config.stages.denoise);
    assert!(!app.config.effective_settings().denoise.enabled);
    // Only the limiter's look-ahead is left.
    assert_eq!(app.latency_ms(), ms(119));
    // The control behind it stays where it was.
    assert_eq!(app.config.macros, Macros::default());

    harness
        .get_by_label(&stage(&harness, Message::Limiter))
        .click();
    settle(&mut harness);
    assert_eq!(harness.state().latency_ms(), 0.0);

    harness
        .get_by_label(&stage(&harness, Message::NoiseFilter))
        .click();
    harness
        .get_by_label(&stage(&harness, Message::Limiter))
        .click();
    settle(&mut harness);
    assert_eq!(
        harness.state().config,
        Config {
            input: Some("scarlett".into()),
            ..Config::default()
        }
    );
}

#[test]
fn the_leveller_is_switched_on_by_a_click_and_shows_what_it_adds() {
    let mut harness = started();
    let delay = harness.state().latency_ms();
    assert!(!harness.state().config.effective_settings().leveller.enabled);
    let far = MeterSnapshot {
        leveller_db: 9.0,
        ..SPEECH
    };
    let gain = "+9.0\u{a0}dB";
    // Switched off it says so, whatever is measured.
    animate(&mut harness, 4, &far);
    assert!(find_painted(&harness, gain).is_none());

    harness
        .get_by_label(&stage(&harness, Message::Leveller))
        .click();
    animate(&mut harness, 4, &far);
    let app = harness.state();
    // Its control was at zero and has come to the limit the stage comes
    // with; no switch was thrown.
    assert_eq!(app.config.stages, Config::default().stages);
    assert_eq!(app.config.macros.levelling_db, 15.0);
    assert!(app.config.effective_settings().leveller.enabled);
    // It costs no delay.
    assert_eq!(app.latency_ms(), delay);
    assert_eq!(app.meters.leveller_db, 9.0);
    assert!(find_painted(&harness, gain).is_some());

    // The expert view has its switch, its limit and its bass.
    harness
        .get_by_label(&said(&harness, Message::Expert))
        .click();
    settle(&mut harness);
    assert!(harness.state().config.settings.leveller.enabled);
    let limit = parameter(&harness, Message::Leveller, Message::MaxGain);
    let bass = parameter(&harness, Message::Leveller, Message::Bass);
    assert_eq!(
        [limit.as_str(), bass.as_str()],
        ["Leveller Max gain", "Leveller Bass"]
    );
    // They are further down than the window is high.
    harness.get_by_label(&bass).scroll_to_me();
    settle(&mut harness);
    let place = harness.get_by_label(&limit).rect();
    drag(&mut harness, place.center(), vec2(-40.0, 0.0));
    let place = harness.get_by_label(&bass).rect();
    drag(&mut harness, place.center(), vec2(40.0, 0.0));
    let leveller = harness.state().config.settings.leveller;
    assert!(leveller.max_gain_db < 13.0, "{leveller:?}");
    assert!(leveller.max_gain_db >= 0.0, "{leveller:?}");
    assert!(leveller.bass_db > 3.5, "{leveller:?}");
    assert!(leveller.bass_db <= 6.0, "{leveller:?}");
    harness
        .get_by_label(&said(&harness, Message::Leveller))
        .click();
    settle(&mut harness);
    assert!(!harness.state().config.settings.leveller.enabled);
}

/// The stages of the signal path share their row by what their texts
/// need, and eight of them are a tight fit in the smallest window. What a
/// stage needs must not depend on the number it shows right now: a row
/// that gave "−10 dB" more room than "−9.9 dB" would move under the
/// pointer while somebody speaks or turns a control.
#[test]
fn the_row_of_stages_stays_where_it_is_whatever_the_stages_show() {
    let stages = [
        Message::LowCut,
        Message::NoiseFilter,
        Message::Leveller,
        Message::Gate,
        Message::Compressor,
        Message::Tone,
        Message::DeEsser,
        Message::Limiter,
    ];
    for language in Language::ALL {
        // The expert view, where every number of the row can be set.
        let mut app = speaking(speaks(language));
        app.config.toggle_stage(Stage::Leveller);
        app.config.set_expert(true);
        let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
        let places = |harness: &Harness<'_, App>| -> Vec<Rect> {
            let place = |name| harness.get_by_label(&stage(harness, name)).rect();
            stages.map(place).to_vec()
        };
        // Whether `text` stands in the row.
        let shows = |harness: &Harness<'_, App>, text: &str| {
            let row = places(harness);
            let row = row[0].union(row[7]);
            let mut painted = painted(harness).into_iter();
            painted.any(|(painted, rect)| painted == text && row.contains_rect(rect))
        };
        let texts = harness.state().texts;
        // Somebody speaks, and no stage has anything to do yet.
        let resting = MeterSnapshot {
            gate_db: 0.0,
            compressor_db: 0.0,
            deesser_db: 0.0,
            limiter_db: 0.0,
            leveller_db: 0.0,
            ..SPEECH
        };
        animate(&mut harness, 4, &resting);
        let before = places(&harness);
        // The row fills the card it is on, and no stage is left without
        // room.
        assert!(before[7].right() > MIN_WINDOW_SIZE[0] - 40.0, "{before:?}");
        assert!(before.iter().all(|place| place.width() > 60.0));

        // Every reading a stage can show: each tenth below ten decibels,
        // whole decibels from there on. The meters only ever jump up, so
        // rising readings show at once.
        let tenths = (0..100).map(|tenth| tenth as f32 / 10.0);
        let whole = (10..=40).map(|whole| whole as f32);
        for db in tenths.chain(whole) {
            let moment = MeterSnapshot {
                gate_db: db,
                compressor_db: db,
                deesser_db: db,
                limiter_db: db,
                leveller_db: db,
                ..resting
            };
            harness.state().script().meters = Some(moment);
            harness.step();
            // The readings are on display: the row that is looked at is
            // the row with these numbers.
            let decimals = usize::from((0.05..9.95).contains(&db));
            for reading in [db, -db] {
                let reading = texts.amount(Amount::decibels(reading, decimals).signed());
                assert!(shows(&harness, &reading), "{language:?}: {reading}");
            }
            assert_eq!(places(&harness), before, "{language:?} at {db} dB");
            assert_eq!(layout_faults(&harness), [""; 0], "{language:?} at {db} dB");
        }

        // And every value of the two stages that show a setting.
        for hz in 40..=200 {
            harness.state_mut().config.settings.highpass.freq_hz = hz as f32;
            harness.step();
            let frequency = Amount::frequency(hz as f32);
            assert!(shows(&harness, &texts.amount(frequency)), "{hz} Hz");
            assert_eq!(places(&harness), before, "{language:?} at {hz} Hz");
            assert_eq!(layout_faults(&harness), [""; 0], "{language:?} at {hz} Hz");
        }
        for db in 0..=40 {
            harness.state_mut().config.settings.denoise.reduction_db = db as f32;
            harness.step();
            let limit = texts.say(Message::UpTo {
                amount: Amount::decibels(db as f32, 0),
            });
            assert!(shows(&harness, &limit), "{limit}");
            assert_eq!(places(&harness), before, "{language:?} up to {db} dB");
            assert_eq!(layout_faults(&harness), [""; 0], "{language:?} at {db} dB");
        }

        // A stage that is switched off takes the same place.
        for name in stages {
            harness.get_by_label(&stage(&harness, name)).click();
            settle(&mut harness);
            assert_eq!(places(&harness), before, "{language:?}: {name:?} off");
        }
    }
}

#[test]
fn a_control_without_a_stage_cannot_be_turned() {
    let mut harness = started();
    harness
        .get_by_label(&stage(&harness, Message::Compressor))
        .click();
    settle(&mut harness);
    let center = harness
        .get_by_label(&said(&harness, Message::Density))
        .rect()
        .center();
    drag(&mut harness, center, vec2(0.0, -60.0));
    assert_eq!(
        harness.state().config.macros.density,
        Macros::default().density
    );

    // The control for noise serves two stages and works while one is on.
    harness
        .get_by_label(&stage(&harness, Message::NoiseFilter))
        .click();
    settle(&mut harness);
    let center = harness
        .get_by_label(&said(&harness, Message::Noise))
        .rect()
        .center();
    drag(&mut harness, center, vec2(0.0, -34.0));
    assert!(harness.state().config.macros.denoise > 0.6);
    harness
        .get_by_label(&stage(&harness, Message::Gate))
        .click();
    settle(&mut harness);
    let before = harness.state().config.macros.denoise;
    drag(&mut harness, center, vec2(0.0, 60.0));
    assert_eq!(harness.state().config.macros.denoise, before);

    // Switching the stage back on frees the control again.
    harness
        .get_by_label(&stage(&harness, Message::Compressor))
        .click();
    settle(&mut harness);
    let center = harness
        .get_by_label(&said(&harness, Message::Density))
        .rect()
        .center();
    drag(&mut harness, center, vec2(0.0, -60.0));
    assert!(harness.state().config.macros.density > 0.7);

    // The leveller and its control are no different: turned up and then
    // switched off at the stage, the control cannot be turned.
    let center = harness
        .get_by_label(&control(&harness, Message::Levelling))
        .rect()
        .center();
    drag(&mut harness, center, vec2(0.0, -60.0));
    let turned = harness.state().config.macros.levelling_db;
    assert!(turned > 5.0, "{turned}");
    harness
        .get_by_label(&stage(&harness, Message::Leveller))
        .click();
    settle(&mut harness);
    assert!(!harness.state().config.stages.leveller);
    assert!(!harness.state().config.effective_settings().leveller.enabled);
    drag(&mut harness, center, vec2(0.0, -60.0));
    assert_eq!(harness.state().config.macros.levelling_db, turned);
    harness
        .get_by_label(&stage(&harness, Message::Leveller))
        .click();
    settle(&mut harness);
    assert!(harness.state().config.effective_settings().leveller.enabled);
    assert_eq!(harness.state().config.macros.levelling_db, turned);
    drag(&mut harness, center, vec2(0.0, -30.0));
    assert!(harness.state().config.macros.levelling_db > turned);
}

#[test]
fn a_stage_whose_control_is_at_zero_comes_back_on_a_click() {
    let mut config = Config::default();
    config.macros.deess = 0.0;
    let mut harness = harness(speaking(config), false);
    settle(&mut harness);
    assert!(!harness.state().config.effective_settings().deesser.enabled);

    harness
        .get_by_label(&stage(&harness, Message::DeEsser))
        .click();
    settle(&mut harness);
    let app = harness.state();
    assert!(app.config.effective_settings().deesser.enabled);
    assert_eq!(app.config.macros.deess, Macros::default().deess);

    // The control for levelling is at zero as it comes. A click on its
    // stage brings it to the limit the stage comes with.
    assert_eq!(app.config.macros.levelling_db, 0.0);
    assert!(!app.config.effective_settings().leveller.enabled);
    harness
        .get_by_label(&stage(&harness, Message::Leveller))
        .click();
    settle(&mut harness);
    let app = harness.state();
    assert_eq!(app.config.macros.levelling_db, 15.0);
    let leveller = app.config.effective_settings().leveller;
    assert!(leveller.enabled);
    assert_eq!(leveller.max_gain_db, 15.0);
}

/// What is painted on the control with this name.
fn painted_on(harness: &Harness<'_, App>, name: Message<'_>) -> Vec<String> {
    let place = harness.get_by_label(&control(harness, name)).rect();
    painted(harness)
        .into_iter()
        .filter(|(_, rect)| place.contains(rect.center()))
        .map(|(text, _)| text)
        .collect()
}

/// The seventh control of the simple view sets how much of a greater
/// distance to the microphone is made up at the most. At zero, where it
/// stands as it comes, the leveller is off; turned up, the leveller is on
/// and the control is its limit, in whole decibels.
#[test]
fn the_control_for_levelling_switches_the_leveller_on_and_is_its_limit() {
    let mut harness = started();
    let texts = harness.state().texts;
    let off = said(&harness, Message::Off);
    // The limit reads as a number with its unit below it.
    let reads = |db: f32| {
        texts
            .amount(Amount::decibels(db, 0).signed())
            .replace('\u{a0}', "\n")
    };
    assert!(painted_on(&harness, Message::Levelling).contains(&off));
    assert!(!harness.state().config.effective_settings().leveller.enabled);

    // 170 pixels are the whole range of 18 dB; upwards is more.
    let center = harness
        .get_by_label(&control(&harness, Message::Levelling))
        .rect()
        .center();
    drag(&mut harness, center, vec2(0.0, -85.0));
    let app = harness.state();
    let turned = app.config.macros.levelling_db;
    assert!((turned - 9.0).abs() < 0.6, "{turned}");
    let limit = turned.round();
    let leveller = app.config.effective_settings().leveller;
    assert!(leveller.enabled);
    assert_eq!(leveller.max_gain_db, limit);
    assert_eq!(leveller.bass_db, 3.0);
    // No other control and no switch moved.
    assert_eq!(
        app.config.macros,
        Macros {
            levelling_db: turned,
            ..Macros::default()
        }
    );
    assert_eq!(app.config.stages, Config::default().stages);
    let on_it = painted_on(&harness, Message::Levelling);
    assert!(on_it.contains(&reads(limit)), "{on_it:?}");
    assert!(!on_it.contains(&off), "{on_it:?}");

    // The expert view shows the same limit in its own row.
    harness
        .get_by_label(&said(&harness, Message::Expert))
        .click();
    settle(&mut harness);
    let leveller = harness.state().config.settings.leveller;
    assert!(leveller.enabled);
    assert_eq!(leveller.max_gain_db, limit);
    harness
        .get_by_label(&said(&harness, Message::Simple))
        .click();
    settle(&mut harness);

    // Dragging far beyond an end stops at the end: the most there is,
    // and nothing, which switches the stage off again.
    drag(&mut harness, center, vec2(0.0, -400.0));
    assert_eq!(harness.state().config.macros.levelling_db, 18.0);
    assert!(painted_on(&harness, Message::Levelling).contains(&reads(18.0)));
    drag(&mut harness, center, vec2(0.0, 400.0));
    assert_eq!(harness.state().config.macros.levelling_db, 0.0);
    assert!(!harness.state().config.effective_settings().leveller.enabled);
    assert!(painted_on(&harness, Message::Levelling).contains(&off));

    // A double click returns it to where it stands as it comes: zero.
    drag(&mut harness, center, vec2(0.0, -60.0));
    assert!(harness.state().config.effective_settings().leveller.enabled);
    for _ in 0..2 {
        harness
            .get_by_label(&control(&harness, Message::Levelling))
            .click();
        harness.step();
    }
    settle(&mut harness);
    let config = &harness.state().config;
    assert_eq!(config.macros, Macros::default());
    assert_eq!(
        config.effective_settings(),
        started().state().config.effective_settings()
    );
}

#[test]
fn stages_switch_in_the_expert_view_too() {
    let mut harness = started();
    harness
        .get_by_label(&said(&harness, Message::Expert))
        .click();
    settle(&mut harness);

    harness
        .get_by_label(&stage(&harness, Message::Compressor))
        .click();
    settle(&mut harness);
    let app = harness.state();
    assert!(!app.config.settings.compressor.enabled);
    // The simple view keeps its own switches.
    assert!(app.config.stages.compressor);

    // The switch on the stage's own panel is the same switch.
    harness
        .get_by_label(&said(&harness, Message::Compressor))
        .click();
    settle(&mut harness);
    assert!(harness.state().config.settings.compressor.enabled);
}

/// A tone at `hz`, as long as `seconds` at the engine's rate.
fn tone(hz: f32, amplitude: f32, seconds: f32) -> Vec<f32> {
    let rate = SAMPLE_RATE as f32;
    (0..(seconds * rate) as usize)
        .map(|n| amplitude * (std::f32::consts::TAU * hz * n as f32 / rate).sin())
        .collect()
}

/// Reads one of the simple settings.
type Setting = fn(&Macros) -> f32;

/// The controls of the simple view, and where each keeps what it is set to.
const SIMPLE: [(Message<'static>, Setting); 7] = [
    (Message::Noise, |macros| macros.denoise),
    (Message::Sibilants, |macros| macros.deess),
    (Message::Density, |macros| macros.density),
    (Message::Levelling, |macros| macros.levelling_db),
    (Message::Warmth, |macros| macros.warmth),
    (Message::Presence, |macros| macros.presence),
    (Message::Air, |macros| macros.air),
];

#[test]
fn every_control_of_the_simple_view_reaches_the_audio_side_however_quickly_it_is_turned() {
    for (name, of) in SIMPLE {
        // Half a turn, with many frames on the way and with few, as where the
        // processor draws them.
        let turned = [5, 1, 0].map(|frames| {
            let mut harness = started();
            let before = (
                of(&harness.state().config.macros),
                harness.state().script().settings,
            );
            let center = harness
                .get_by_label(&control(&harness, name))
                .rect()
                .center();
            // Away from the end it may stand at.
            let way = if before.0 > 0.5 { 85.0 } else { -85.0 };
            let at = |part: f32| center + vec2(0.0, way * part);
            let pressed = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            // Everything that has happened since the last frame.
            let mut frame = |events: &[egui::Event]| {
                harness.input_mut().events.extend_from_slice(events);
                harness.step();
            };
            let moved = egui::Event::PointerMoved;
            // It comes from elsewhere.
            frame(&[moved(center - vec2(0.0, 300.0))]);
            if frames == 0 {
                let begun = at(0.2);
                frame(&[moved(center), pressed(center, true), moved(begun)]);
            } else {
                frame(&[moved(center), pressed(center, true)]);
                for number in 1..=frames {
                    frame(&[moved(at(number as f32 / 5.0))]);
                }
            }
            // With few frames it is elsewhere again before the next one.
            let away = center - vec2(0.0, 300.0);
            let last = if frames < 5 { away } else { at(1.0) };
            frame(&[moved(at(1.0)), pressed(at(1.0), false), moved(last)]);
            settle(&mut harness);
            let app = harness.state();
            let after = of(&app.config.macros);
            assert_ne!(after, before.0, "{name:?} in {frames} frames");
            let settings = app.script().settings;
            assert_ne!(settings, before.1, "{name:?} is heard");
            assert_eq!(settings, app.config.effective_settings(), "{name:?}");
            after
        });
        for quick in &turned[1..] {
            assert!((quick - turned[0]).abs() < 1e-3, "{name:?}: {turned:?}");
        }
    }
}

#[test]
fn a_quick_turn_and_a_click_that_is_left_at_once_count_however_long_a_frame_takes() {
    // With a graphics card, at the rate of the displays, and where the
    // processor draws: usually, and at its worst.
    for frame_ms in [8, 33, 225, 390] {
        let mut harness = started();
        let place = |harness: &Harness<'_, App>, name: &str| harness.get_by_label(name).rect();
        let knob = place(&harness, &control(&harness, Message::Density)).center();
        let button = place(&harness, &said(&harness, Message::HearOriginal)).center();
        let before = harness.state().config.macros.density;
        let up = vec2(0.0, -34.0);
        let of_the_button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let moved = egui::Event::PointerMoved;
        // What a hand does in a tenth of a second each, with the millisecond.
        let events = [
            (0, moved(knob)),
            (1, of_the_button(knob, true)),
            (50, moved(knob + up / 2.0)),
            (99, moved(knob + up)),
            (100, of_the_button(knob + up, false)),
            (150, moved(button)),
            (160, of_the_button(button, true)),
            (200, of_the_button(button, false)),
            (210, moved(button + vec2(0.0, 200.0))),
        ];
        // Frames as eframe makes them: first the events are shown to the
        // window, and one that is asked for at once comes at once.
        let (mut now, mut next) = (frame_ms, 0);
        while next < events.len() || now < 4 * 390 {
            let there = events[next..].partition_point(|(at, _)| *at <= now);
            let new = events[next..next + there].iter();
            let mut input = egui::RawInput {
                events: new.map(|(_, event)| event.clone()).collect(),
                ..Default::default()
            };
            next += there;
            let ctx = harness.ctx.clone();
            eframe::App::raw_input_hook(harness.state_mut(), &ctx, &mut input);
            input.time = Some(ctx.input(|i| i.time) + frame_ms as f64 / 1000.0);
            *harness.input_mut() = egui::RawInput {
                screen_rect: harness.input_mut().screen_rect,
                viewports: harness.input_mut().viewports.clone(),
                ..input
            };
            harness.step();
            now += frame_ms;
        }
        let app = harness.state();
        let after = app.config.macros.density;
        assert!(
            (after - before - 0.2).abs() < 1e-3,
            "{after}, {frame_ms} ms"
        );
        assert!(app.bypass, "the button, {frame_ms} ms");
        let settings = app.script().settings;
        assert_eq!(settings, app.config.effective_settings(), "{frame_ms} ms");
    }
}

#[test]
fn a_frame_that_has_no_room_for_all_that_happened_is_followed_by_another_at_once() {
    use std::sync::{Arc, Mutex};

    let mut harness = started();
    let ctx = harness.ctx.clone();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let asking = asked.clone();
    ctx.set_request_repaint_callback(move |info| asking.lock().unwrap().push(info.delay));
    let at = egui::pos2(5.0, 5.0);
    let press = egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    let mut at_once = |events: Vec<egui::Event>| {
        // Whatever egui itself wanted after the last one is over.
        for _ in 0..5 {
            harness.step();
        }
        asked.lock().unwrap().clear();
        let mut input = egui::RawInput {
            events,
            ..Default::default()
        };
        eframe::App::raw_input_hook(harness.state_mut(), &ctx, &mut input);
        // The events themselves would have egui ask as well.
        harness.step();
        asked.lock().unwrap().contains(&std::time::Duration::ZERO)
    };
    assert!(!at_once(vec![press.clone()]));
    let away = egui::Event::PointerMoved(egui::pos2(5.0, 95.0));
    assert!(at_once(vec![press, away]));
}

#[test]
fn a_click_on_a_control_turns_nothing_also_if_the_hand_is_not_still() {
    let mut harness = started();
    let before = harness.state().config.clone();
    let center = harness
        .get_by_label(&control(&harness, Message::Density))
        .rect()
        .center();
    harness.hover_at(center);
    harness.drag_at(center);
    harness.hover_at(center + vec2(0.0, 3.0));
    harness.drop_at(center + vec2(0.0, 3.0));
    settle(&mut harness);
    assert_eq!(harness.state().config, before);
}

#[test]
fn what_is_set_in_the_window_reaches_the_audio_side() {
    let mut harness = started();
    // The microphone was chosen after the start, which opened it anew.
    assert_eq!(
        harness.state().script().starts,
        [None, Some("scarlett".to_owned())]
    );

    harness
        .get_by_label(&stage(&harness, Message::NoiseFilter))
        .click();
    settle(&mut harness);
    let app = harness.state();
    assert!(!app.script().settings.denoise.enabled);
    assert_eq!(app.script().settings, app.config.effective_settings());
    // Switching a stage does not open the microphone again.
    assert_eq!(app.script().starts.len(), 2);

    harness
        .get_by_label(&said(&harness, Message::HearOriginal))
        .click();
    settle(&mut harness);
    assert!(harness.state().script().bypass);

    harness.state_mut().select_input(None);
    settle(&mut harness);
    let app = harness.state();
    assert_eq!(app.script().starts.len(), 3);
    assert_eq!(app.script().starts.last(), Some(&None));
    // The new stream still passes the original on.
    assert!(app.script().bypass);
}

#[test]
fn the_displays_show_what_the_service_measures() {
    let mut harness = started();
    let loud = MeterSnapshot {
        input_peak_db: -9.0,
        ..SPEECH
    };
    for _ in 0..40 {
        {
            let mut script = harness.state().script();
            script.meters = Some(loud);
            script.output = tone(1_000.0, 0.5, 0.2);
        }
        harness.step();
    }
    let app = harness.state();
    assert!((app.meters.input.peak - (-9.0)).abs() < 0.5);
    let levels = app.spectrum.levels();
    let loudest = (0..levels.len())
        .max_by(|&a, &b| levels[a].total_cmp(&levels[b]))
        .unwrap();
    assert!((crate::spectrum::frequency(loudest) / 1_000.0).log2().abs() < 0.08);
    assert!((levels[loudest] - (-6.0)).abs() < 1.5);

    // When nothing comes any more, they fall back.
    for _ in 0..200 {
        harness.step();
    }
    let app = harness.state();
    assert!(app.meters.input.peak < -50.0);
    assert!(app.spectrum.levels().iter().all(|&level| level < -100.0));
}

/// Windows offers a screen reader, and the trial in the virtual machine, no
/// way to press what is on or off, only to switch it.
#[test]
fn a_button_says_that_it_can_be_pressed_and_not_that_it_is_a_switch() {
    let mut harness = started();
    for name in [
        Message::HearOriginal,
        Message::OriginalOn,
        Message::Calibrate,
        Message::StartMeasuring,
    ] {
        let name = said(&harness, name);
        let button = harness.get_by_role_and_label(egui::Role::Button, &name);
        assert_eq!(button.accesskit_node().toggled(), None, "{name}");
        button.click();
        settle(&mut harness);
    }
    // Each was pressed: the original is off again, and it measures.
    let app = harness.state();
    assert!(!app.bypass && *app.wizard.as_ref().unwrap().phase() == Phase::Silence);
}

#[test]
fn calibration_measures_through_the_service() {
    let mut harness = started();
    harness
        .get_by_label(&said(&harness, Message::Calibrate))
        .click();
    settle(&mut harness);
    harness
        .get_by_label(&said(&harness, Message::StartMeasuring))
        .click();
    settle(&mut harness);

    // Three seconds of a quiet room, then eight of a voice.
    let mut recording = tone(1_000.0, 0.0005, 3.0);
    recording.extend(tone(220.0, 0.05, 8.0));
    let mut halfway = false;
    for block in recording.chunks(16_000) {
        harness.state().script().input = block.to_vec();
        harness.step();
        let wizard = harness.state().wizard.as_ref().unwrap();
        halfway |= *wizard.phase() == Phase::Speech && (0.4..0.6).contains(&wizard.progress());
    }
    settle(&mut harness);
    assert!(halfway, "the progress of the recording never showed");
    let Some(Phase::Finished(Ok(measured))) =
        harness.state().wizard.as_ref().map(|w| w.phase().clone())
    else {
        panic!("the measurement did not finish");
    };
    // 0.05 peak is -29 dBFS RMS; -24 is the target.
    assert!((measured.calibration.input_gain_db - 5.0).abs() < 1.0);

    harness
        .get_by_label(&said(&harness, Message::Apply))
        .click();
    settle(&mut harness);
    let app = harness.state();
    assert!(app.wizard.is_none());
    assert_eq!(app.config.calibration, measured.calibration);
    assert_eq!(
        app.script().settings.input_gain_db,
        measured.calibration.input_gain_db
    );

    // A new assistant starts from the beginning, not from the old result.
    harness
        .get_by_label(&said(&harness, Message::Calibrate))
        .click();
    settle(&mut harness);
    assert_eq!(
        harness.state().wizard.as_ref().map(|w| w.phase().clone()),
        Some(Phase::Intro)
    );
}

#[test]
fn a_failure_shows_and_the_microphone_can_be_opened_again() {
    let mut harness = started();
    assert!(
        harness
            .query_by_label(&said(&harness, Message::Reconnect))
            .is_none()
    );

    let gone = deinklang_engine::Error::Backend("gone".into());
    harness.state().script().state = AudioState::Failed(gone.clone().into());
    settle(&mut harness);
    assert_eq!(harness.state().status(), Status::Failed(gone.into()));
    // What is wrong is on display, in the words of the audio system.
    let problem = said(&harness, Message::NoSound { reason: "gone" });
    assert!(find_painted(&harness, &problem).is_some());
    // It looks like the fault it is.
    assert_eq!(banner_around(&harness, &problem), banner_in(theme::BAD));
    let status = said(&harness, Message::StatusFailed);
    assert_eq!(dot_beside(&harness, &status), theme::BAD);
    let starts = harness.state().script().starts.len();

    harness
        .get_by_label(&said(&harness, Message::Reconnect))
        .click();
    harness.step();
    assert_eq!(harness.state().script().starts.len(), starts + 1);
    // This time it works.
    harness.state().script().state = deinklang_service::proto::AudioState::Running;
    settle(&mut harness);
    assert_eq!(harness.state().status(), Status::Running);
    assert!(
        harness
            .query_by_label(&said(&harness, Message::Reconnect))
            .is_none()
    );
}

#[test]
fn the_microphones_come_from_the_service() {
    let mut harness = started();
    harness.state().script().inputs = Some(vec![InputDevice {
        id: "usb-mic".into(),
        name: "Ein USB-Mikrofon".into(),
    }]);
    // Opening the list asks for what is plugged in right now.
    harness
        .get_by_label(&said(&harness, Message::Microphone))
        .click();
    settle(&mut harness);
    harness.get_by_label("Ein USB-Mikrofon").click();
    settle(&mut harness);
    let app = harness.state();
    assert_eq!(app.config.input.as_deref(), Some("usb-mic"));
    assert_eq!(
        app.script().starts.last(),
        Some(&Some("usb-mic".to_owned()))
    );
}

#[test]
fn changes_are_on_disk_when_the_window_has_closed() {
    let path = std::env::temp_dir().join(format!(
        "{}-window-{}.toml",
        deinklang_engine::identity::ID,
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let mut harness = harness(
        App::preview_with_file(Config::default(), path.clone()),
        false,
    );
    settle(&mut harness);
    harness
        .get_by_label(&stage(&harness, Message::Limiter))
        .click();
    settle(&mut harness);
    assert!(!path.exists(), "written before the usual pause");

    eframe::App::on_exit(harness.state_mut());
    let saved = Config::load(&path).unwrap();
    assert!(!saved.stages.limiter);
    assert_eq!(saved, harness.state().config);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn shift_turns_a_control_in_fine_steps() {
    type Value = fn(&Config) -> f32;
    type Label = fn(&Harness<'_, App>) -> String;
    // The same movement with and without the key.
    let turned = |expert: bool, label: Label, by: Vec2, modifiers: Modifiers, value: Value| {
        let mut harness = started();
        if expert {
            harness
                .get_by_label(&said(&harness, Message::Expert))
                .click();
            settle(&mut harness);
        }
        let before = value(&harness.state().config);
        let center = harness.get_by_label(&label(&harness)).rect().center();
        harness.event(Event::ModifiersChanged(modifiers));
        drag(&mut harness, center, by);
        value(&harness.state().config) - before
    };
    let controls: [(bool, Label, Vec2, Value); 2] = [
        (
            false,
            |harness| said(harness, Message::Noise),
            vec2(0.0, -40.0),
            |c| c.macros.denoise,
        ),
        (
            true,
            |harness| parameter(harness, Message::Levels, Message::Output),
            vec2(-20.0, 0.0),
            |c| c.settings.output_gain_db,
        ),
    ];
    for (expert, label, by, value) in controls {
        let coarse = turned(expert, label, by, Modifiers::NONE, value);
        let fine = turned(expert, label, by, Modifiers::SHIFT, value);
        assert!(coarse.abs() > 0.1, "{expert}: {coarse}");
        assert!((fine / coarse - 0.2).abs() < 0.01, "{expert}: {fine}");
    }
}

#[test]
fn moving_across_a_control_leaves_it_alone() {
    let mut harness = started();
    let before = harness.state().config.clone();
    let center = harness
        .get_by_label(&said(&harness, Message::Noise))
        .rect()
        .center();
    drag(&mut harness, center, vec2(40.0, 0.0));
    assert_eq!(harness.state().config, before);

    harness
        .get_by_label(&said(&harness, Message::Expert))
        .click();
    settle(&mut harness);
    // Values that do not survive a trip to a place on the track and back
    // exactly, and one from a file that is beyond the end of the track.
    type Set = fn(&mut Settings);
    let low_cut = parameter(&harness, Message::LowCut, Message::Frequency);
    let output = parameter(&harness, Message::Levels, Message::Output);
    let cases: [(&str, Set); 3] = [
        (&low_cut, |s| s.highpass.freq_hz = 87.3),
        (&output, |s| s.output_gain_db = 3.3),
        (&output, |s| s.output_gain_db = 25.0),
    ];
    for (label, set) in cases {
        set(&mut harness.state_mut().config.settings);
        settle(&mut harness);
        let before = harness.state().config.clone();
        let center = harness.get_by_label(label).rect().center();
        drag(&mut harness, center, vec2(0.0, 8.0));
        assert_eq!(harness.state().config, before, "{label}");
        // The pointer does reach it: along the track it moves.
        drag(&mut harness, center, vec2(-15.0, 0.0));
        assert_ne!(harness.state().config, before, "{label}");
    }
}

#[test]
fn a_frequency_moves_in_ratios_and_resets_on_double_click() {
    let mut harness = started();
    harness
        .get_by_label(&said(&harness, Message::Expert))
        .click();
    settle(&mut harness);
    let hz = |harness: &Harness<'_, App>| harness.state().config.settings.highpass.freq_hz;
    let default = hz(&harness);
    let center = harness
        .get_by_label(&parameter(&harness, Message::LowCut, Message::Frequency))
        .rect()
        .center();

    // Twice the same way multiplies by the same factor twice.
    drag(&mut harness, center, vec2(12.0, 0.0));
    let once = hz(&harness);
    drag(&mut harness, center, vec2(12.0, 0.0));
    let twice = hz(&harness);
    assert!(once > default * 1.05, "{default} -> {once}");
    assert!(
        ((twice / once) / (once / default) - 1.0).abs() < 1e-3,
        "{default} -> {once} -> {twice}"
    );

    harness
        .get_by_label(&parameter(&harness, Message::LowCut, Message::Frequency))
        .click();
    harness.step();
    harness
        .get_by_label(&parameter(&harness, Message::LowCut, Message::Frequency))
        .click();
    settle(&mut harness);
    assert_eq!(hz(&harness), default);
}

#[test]
fn the_status_says_when_the_microphone_is_not_there_yet() {
    let mut harness = harness(App::preview(Config::default(), Status::Connecting), false);
    settle(&mut harness);
    assert_eq!(harness.state().status(), Status::Connecting);
    let connecting = said(&harness, Message::StatusConnecting);
    assert!(find_painted(&harness, &connecting).is_some());
    // Waiting is not a failure.
    let no_sound = said(&harness, Message::NoSound { reason: "" });
    assert!(find_painted(&harness, &no_sound).is_none());

    harness.state().script().state = deinklang_service::proto::AudioState::Running;
    settle(&mut harness);
    assert!(find_painted(&harness, &connecting).is_none());
    assert!(find_painted(&harness, "Active · 22.5\u{a0}ms").is_some());
}

#[test]
fn a_message_about_saving_can_be_put_away_and_comes_back() {
    // A file where the directory should be.
    let blocker = std::env::temp_dir().join(format!(
        "{}-blocker-{}",
        deinklang_engine::identity::ID,
        std::process::id()
    ));
    std::fs::write(&blocker, "").unwrap();
    let path = blocker.join("config.toml");
    let mut harness = harness(
        App::preview_with_file(Config::default(), path.clone()),
        false,
    );
    settle(&mut harness);
    // How the message begins; the reason follows.
    let message = said(&harness, Message::NotSaved { reason: "" });
    let message = message.as_str();
    // Every change is written after a moment; two seconds are plenty.
    let change = |harness: &mut Harness<'_, App>| {
        harness
            .get_by_label(&stage(harness, Message::Limiter))
            .click();
        for _ in 0..60 {
            harness.step();
        }
    };
    assert!(find_painted(&harness, message).is_none());
    change(&mut harness);
    let banner = find_painted(&harness, message).unwrap();
    // It names what is in the way.
    let whole = painted(&harness)
        .into_iter()
        .find(|(text, _)| text.starts_with(message))
        .unwrap()
        .0;
    assert!(whole.contains(blocker.to_str().unwrap()), "{whole}");
    // Opening the microphone again would not help.
    assert!(
        harness
            .query_by_label(&said(&harness, Message::Reconnect))
            .is_none()
    );

    // A click puts it away ...
    harness.drag_at(banner.left_center() + vec2(5.0, 0.0));
    harness.drop_at(banner.left_center() + vec2(5.0, 0.0));
    settle(&mut harness);
    assert!(find_painted(&harness, message).is_none());
    // ... until the next change is lost as well.
    change(&mut harness);
    assert!(find_painted(&harness, message).is_some());

    // Once saving works, it goes by itself.
    std::fs::remove_file(&blocker).unwrap();
    change(&mut harness);
    assert!(find_painted(&harness, message).is_none());
    assert_eq!(Config::load(&path).unwrap(), harness.state().config);
    drop(harness);
    std::fs::remove_dir_all(&blocker).unwrap();
}

#[test]
fn a_click_on_the_banner_puts_away_the_message_on_display_and_not_the_one_behind_it() {
    let mut app = App::preview(Config::default(), Status::Running);
    app.notice = Some(Notice::NotSaved(deinklang_service::config::Error {
        path: "/somewhere/config.toml".into(),
        fault: deinklang_service::config::Fault::System("read-only".into()),
    }));
    app.left_behind = true;
    let mut harness = harness(with_logs_not_shown(app), false);
    settle(&mut harness);
    let folder = LOGS;
    let not_shown = said(&harness, Message::LogFolderNotShown { folder });
    let not_saved = said(&harness, Message::NotSaved { reason: "" });
    let left_behind = said(&harness, Message::LeftBehind);
    let click = |harness: &mut Harness<'_, App>, message: &str| {
        let banner = find_painted(harness, message).unwrap();
        harness.drag_at(banner.left_center() + vec2(5.0, 0.0));
        harness.drop_at(banner.left_center() + vec2(5.0, 0.0));
        settle(harness);
    };
    assert!(find_painted(&harness, &not_saved).is_none());
    click(&mut harness, &not_shown);
    assert!(find_painted(&harness, &not_shown).is_none());
    assert!(find_painted(&harness, &left_behind).is_none());
    click(&mut harness, &not_saved);
    // The user has not read the other one yet.
    assert!(find_painted(&harness, &not_saved).is_none());
    assert!(harness.state().left_behind);
    click(&mut harness, &left_behind);
    assert!(find_painted(&harness, &left_behind).is_none());
    assert!(!harness.state().left_behind);
}

#[test]
fn a_reason_that_is_longer_than_the_window_is_wide_is_shortened_and_shown_whole_on_request() {
    // How often the whole message is on display: once on the banner, and
    // once more when the pointer rests on a banner that had to shorten it.
    let shown = |app: App, message: &str| {
        let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
        harness.ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        settle(&mut harness);
        // Shortened is not cut off: what is painted ends before the
        // banner does, and before the button on it.
        assert_eq!(layout_faults(&harness), [""; 0], "{message}");
        let banner = find_painted(&harness, message).unwrap();
        harness.hover_at(banner.left_center() + vec2(5.0, 0.0));
        harness.run_steps(3);
        let count = painted(&harness)
            .iter()
            .filter(|(text, _)| text == message)
            .count();
        // The pointer on it has not put anything in the way.
        assert_eq!(layout_faults(&harness), [""; 0], "{message}");
        count
    };
    let unsaved = |language: Language, path: &str| {
        let error = ConfigError {
            path: path.into(),
            fault: Fault::System("Permission denied (os error 13)".into()),
        };
        let texts = Texts::new(language);
        let message = texts.say(Message::NotSaved {
            reason: &explain::configuration(texts, &error),
        });
        let mut app = speaking(speaks(language));
        app.notice = Some(Notice::NotSaved(error));
        shown(app, &message)
    };
    let failed = |language: Language, words: &str| {
        let texts = Texts::new(language);
        let message = texts.say(Message::NoSound { reason: words });
        let error = deinklang_engine::Error::Backend(words.to_owned());
        shown(
            App::preview(speaks(language), Status::Failed(error.into())),
            &message,
        )
    };
    // A configuration that lives where a sandboxed program keeps it.
    let far = "/home/anna/.var/app/org.example.Deinklang/config/deinklang/profiles/\
               streaming-with-the-large-diaphragm-microphone/config.toml";
    let long = "PipeWire: the node alsa_input.usb-Focusrite_Scarlett_2i2_USB-00.analog-stereo \
                did not answer when it was asked for the format it delivers, and was given up";
    for language in Language::ALL {
        assert_eq!(
            unsaved(language, "/home/anna/.config/deinklang/config.toml"),
            1
        );
        assert_eq!(unsaved(language, far), 2);
        assert_eq!(failed(language, "PipeWire: connection refused"), 1);
        assert_eq!(failed(language, long), 2);
    }
}

#[test]
fn the_curve_names_its_bands_only_while_the_equaliser_runs() {
    let mut harness = started();
    let named = |harness: &Harness<'_, App>, name: &str| {
        painted(harness)
            .iter()
            .filter(|(text, _)| text == name)
            .count()
    };
    // Once on the curve and once on the control.
    let bands = [Message::Warmth, Message::Presence, Message::Air].map(|band| said(&harness, band));
    for band in &bands {
        assert_eq!(named(&harness, band), 2, "{band}");
    }
    harness
        .get_by_label(&stage(&harness, Message::Tone))
        .click();
    settle(&mut harness);
    for band in &bands {
        assert_eq!(named(&harness, band), 1, "{band}");
    }
}

/// By how many decibels the curve of the tone raises the frequency `hz`,
/// read off the picture the way an eye would: from the lines of its grid.
fn curve_db(harness: &Harness<'_, App>, hz: f32) -> f32 {
    let shapes = &harness.output().shapes;
    let (plot, curve) = shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            Shape::Path(path) if path.stroke == Stroke::new(2.0, theme::ACCENT).into() => {
                Some((clipped.clip_rect, &path.points))
            }
            _ => None,
        })
        .expect("the curve is on display");
    // From -12 dB at the bottom to 12 dB at the top.
    let lines: Vec<f32> = shapes
        .iter()
        .filter(|clipped| clipped.clip_rect == plot)
        .filter_map(|clipped| match clipped.shape {
            Shape::LineSegment { points: [a, b], .. } if a.y == b.y => Some(a.y),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 5);
    // The width of the plot is the range of the spectrum, in ratios.
    let (low, high) = (crate::spectrum::MIN_HZ, crate::spectrum::MAX_HZ);
    let x = plot.left() + plot.width() * (hz / low).ln() / (high / low).ln();
    let after = curve.iter().position(|point| point.x >= x).unwrap();
    let (a, b) = (curve[after - 1], curve[after]);
    let y = a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x);
    -12.0 + 24.0 * (lines[0] - y) / (lines[0] - lines[4])
}

/// The rate is the service's to say. A delay is the same time at any rate
/// but for the conversion, and a filter close to half the rate is not the
/// same filter.
#[test]
fn the_stages_and_the_curve_go_by_the_rate_the_service_reports() {
    const HZ: f32 = 12_000.0;
    let config = Config {
        macros: Macros {
            air: 1.0,
            ..Macros::default()
        },
        ..Config::default()
    };
    let mut harness = harness(speaking(config), false);
    let mut heights = Vec::new();
    for (rate, delay) in [(48_000, "20\u{a0}ms"), (44_100, "20.9\u{a0}ms")] {
        harness.state().script().rate = rate;
        settle(&mut harness);
        assert_eq!(harness.state().rate, rate);

        let chip = harness
            .get_by_label(&stage(&harness, Message::NoiseFilter))
            .rect();
        let on_the_chip: Vec<String> = painted(&harness)
            .into_iter()
            .filter(|(_, rect)| chip.contains_rect(*rect))
            .map(|(text, _)| text)
            .collect();
        assert!(
            on_the_chip.iter().any(|text| text == delay),
            "{on_the_chip:?}"
        );

        let settings = harness.state().config.effective_settings();
        let expected = response_db(&settings.highpass, &settings.eq, rate as f32, HZ);
        let height = curve_db(&harness, HZ);
        assert!((height - expected).abs() < 0.01, "{height} for {expected}");
        heights.push(height);
    }
    // Else the curve would say nothing about the rate.
    assert!((heights[0] - heights[1]).abs() > 0.05, "{heights:?}");
}

#[test]
fn escape_closes_the_calibration() {
    let mut harness = started();
    // The microphone delivers a quarter of a second.
    let listen = |harness: &mut Harness<'_, App>| {
        harness.state().script().input = vec![0.001; SAMPLE_RATE as usize / 4];
        settle(harness);
    };
    let measurement = |harness: &Harness<'_, App>| {
        let wizard = harness.state().wizard.as_ref().unwrap();
        (wizard.phase().clone(), wizard.progress())
    };
    harness
        .get_by_label(&said(&harness, Message::Calibrate))
        .click();
    settle(&mut harness);
    harness
        .get_by_label(&said(&harness, Message::StartMeasuring))
        .click();
    settle(&mut harness);
    listen(&mut harness);
    let (phase, progress) = measurement(&harness);
    assert_eq!(phase, Phase::Silence);
    assert!(progress > 0.0);

    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert!(harness.state().wizard.is_none());

    // The measurement ended with it: opened again, the assistant waits.
    harness
        .get_by_label(&said(&harness, Message::Calibrate))
        .click();
    settle(&mut harness);
    listen(&mut harness);
    assert_eq!(measurement(&harness), (Phase::Intro, 0.0));
}

#[test]
fn a_recording_that_was_too_short_says_so_and_can_be_repeated() {
    let mut app = speaking(Config::default());
    let mut wizard = Wizard::new();
    wizard.finish_with(Err(calibration::Error::TooShort));
    app.wizard = Some(wizard);
    let mut harness = harness(app, false);
    settle(&mut harness);
    assert!(
        harness
            .query_by_label(&said(&harness, Message::TooShort))
            .is_some()
    );
    // Not the advice for a microphone that hears nobody.
    assert!(
        harness
            .query_by_label(&said(&harness, Message::NoSpeech))
            .is_none()
    );

    harness
        .get_by_label(&said(&harness, Message::Repeat))
        .click();
    settle(&mut harness);
    assert_eq!(
        harness.state().wizard.as_ref().map(|w| w.phase().clone()),
        Some(Phase::Silence)
    );
}

#[test]
fn a_calibration_with_a_dead_microphone_ends_with_a_sentence_in_both_languages() {
    for language in Language::ALL {
        let mut harness = harness(speaking(speaks(language)), false);
        settle(&mut harness);
        harness
            .get_by_label(&said(&harness, Message::Calibrate))
            .click();
        settle(&mut harness);
        harness
            .get_by_label(&said(&harness, Message::StartMeasuring))
            .click();
        settle(&mut harness);
        let ended = |harness: &Harness<'_, App>| {
            harness
                .query_by_label(&said(harness, Message::NoSignal))
                .is_some()
        };
        // Thirty frames of the window are a second of its time.
        for _ in 0..80 {
            harness.step();
            assert!(!ended(&harness));
        }
        for _ in 0..15 {
            harness.step();
        }
        assert!(ended(&harness));

        // Plugged in, it can be tried again.
        harness
            .get_by_label(&said(&harness, Message::Repeat))
            .click();
        settle(&mut harness);
        harness.state().script().input = vec![0.001; SAMPLE_RATE as usize];
        settle(&mut harness);
        let wizard = harness.state().wizard.as_ref().unwrap();
        assert_eq!(*wizard.phase(), Phase::Silence);
        assert!(wizard.progress() > 0.3);
    }
}

/// A window whose calibration stands there, while the microphone is loud.
fn measuring(language: Language, phase: Phase, progress: f32) -> Harness<'static, App> {
    let mut app = speaking(speaks(language));
    let mut wizard = Wizard::new();
    wizard.show(phase, progress);
    app.wizard = Some(wizard);
    let mut harness = harness(app, false);
    animate(&mut harness, 20, &SPEECH);
    harness
}

/// The bars in the dialog on display, with their colours: whatever is as low as
/// one and has a colour.
fn bars_in_the_dialog(harness: &Harness<'_, App>) -> Vec<(Rect, Color32)> {
    let filled = shapes(harness).into_iter().filter_map(|shape| match shape {
        Shape::Rect(it) if it.fill != Color32::TRANSPARENT => Some((it.rect, it.fill)),
        _ => None,
    });
    let filled: Vec<_> = filled.collect();
    let ground = filled.iter().rposition(|(rect, fill)| {
        *fill == theme::PANEL && rect.center().distance(harness.ctx.content_rect().center()) < 1.0
    });
    let inside = filled[ground.expect("no dialog") + 1..].iter();
    inside
        .filter(|(rect, _)| rect.height() < 10.0)
        .copied()
        .collect()
}

/// What the countdown reads, for a screen reader, if there is one.
fn countdown(harness: &Harness<'_, App>) -> Option<String> {
    let name = said(harness, Message::UntilYourTurn);
    let node = harness.query_by_role_and_label(egui::Role::Timer, &name)?;
    node.accesskit_node().value()
}

#[test]
fn the_silent_part_counts_down_and_shows_no_bar() {
    for language in Language::ALL {
        // Also a report that was late and leaves a number out, and one from a
        // measurement the service has begun anew.
        for (progress, seconds) in [(0.0, 3), (0.2, 3), (0.9, 1), (0.1, 3), (0.5, 2), (1.0, 1)] {
            let harness = measuring(language, Phase::Silence, progress);
            let left = said(&harness, Message::SecondsLeft { seconds });
            assert_eq!(countdown(&harness).as_ref(), Some(&left), "{progress}");
            let place = find_painted(&harness, &left).unwrap();
            let heading = find_painted(&harness, &said(&harness, Message::SilenceTitle)).unwrap();
            assert!(place.height() > 1.5 * heading.height(), "{place:?}");
            // The name of the timer alone would not show that anybody sees it.
            let until = said(&harness, Message::UntilYourTurn).to_uppercase();
            assert!(shows_whole(&harness, &until), "{until}");
            assert_eq!(bars_in_the_dialog(&harness), [], "{progress}");
        }
    }
}

#[test]
fn the_speaking_part_has_the_bar_and_no_countdown() {
    for language in Language::ALL {
        let harness = measuring(language, Phase::Speech, 0.25);
        assert_eq!(countdown(&harness), None);
        let bars = bars_in_the_dialog(&harness);
        // How far it is, and how loud the microphone.
        let colors: Vec<Color32> = bars.iter().map(|(_, color)| *color).collect();
        assert_eq!(
            colors,
            [theme::WELL, theme::ACCENT, theme::WELL, theme::GOOD]
        );
        let come = bars[1].0.width() / bars[0].0.width();
        assert!((come - 0.25).abs() < 0.01, "{bars:?}");
    }
}

#[test]
fn the_button_stays_in_place_when_the_speaking_part_begins() {
    for language in Language::ALL {
        let [silence, speech] = [Phase::Silence, Phase::Speech].map(|phase| {
            let harness = measuring(language, phase, 0.5);
            let cancel = said(&harness, Message::Cancel);
            harness.get_by_label(&cancel).rect()
        });
        assert_eq!(silence, speech);
    }
}

#[test]
fn the_countdown_stands_still_while_no_sound_comes() {
    let mut harness = started();
    harness
        .get_by_label(&said(&harness, Message::Calibrate))
        .click();
    settle(&mut harness);
    harness
        .get_by_label(&said(&harness, Message::StartMeasuring))
        .click();
    settle(&mut harness);
    // The service gives up after three seconds, which are ninety frames here.
    for seconds in [3, 2, 1] {
        let left = said(&harness, Message::SecondsLeft { seconds });
        for _ in 0..60 {
            harness.step();
            assert_eq!(countdown(&harness).as_ref(), Some(&left));
        }
        harness.state().script().input = vec![0.001; SAMPLE_RATE as usize];
        settle(&mut harness);
    }
    assert_eq!(countdown(&harness), None);
    let wizard = harness.state().wizard.as_ref().unwrap();
    assert_eq!(*wizard.phase(), Phase::Speech);
}

#[test]
fn a_screen_reader_says_when_to_speak_and_when_it_is_over_but_nothing_into_the_silence() {
    use egui::accesskit::Live;
    let said_unasked = |phase: Phase| {
        let harness = measuring(Language::En, phase, 0.5);
        let all = harness.query_all(egui_kittest::kittest::By::new());
        all.map(|node| node.accesskit_node())
            // The pieces a text is made of are not told of on their own.
            .filter(|node| node.live() != Live::Off && node.role() != egui::Role::TextRun)
            .map(|node| (node.value().unwrap_or_default(), node.live()))
            .collect::<Vec<_>>()
    };
    let say = |message: Message<'_>| Texts::new(Language::En).say(message);
    assert_eq!(said_unasked(Phase::Silence), []);
    assert_eq!(
        said_unasked(Phase::Speech),
        [(say(Message::SpeechTitle), Live::Assertive)]
    );
    let measured = Phase::Finished(Ok(report(Hints::default())));
    assert_eq!(
        said_unasked(measured),
        [(say(Message::ResultTitle), Live::Polite)]
    );
    let failed = Phase::Finished(Err(calibration::Error::NoSpeech));
    assert_eq!(
        said_unasked(failed),
        [(say(Message::FailedTitle), Live::Polite)]
    );
}

#[test]
fn a_late_report_does_not_open_a_closed_calibration() {
    let mut harness = started();
    let app = harness.state_mut();
    app.wizard = Some(Wizard::new());
    // Both before the window gets to read what the start had to report.
    app.start_calibration();
    app.close_calibration();
    settle(&mut harness);
    assert!(harness.state().wizard.is_none());
}

// --- Two languages ----------------------------------------------------------

/// Whether two rectangles share more than a hair of area.
fn collide(a: Rect, b: Rect) -> bool {
    let shared = a.intersect(b);
    shared.width() > 1.0 && shared.height() > 1.0
}

/// The least room between two texts that stand next to each other on a
/// line: two spaces of the smallest type the window uses (a space is
/// three pixels wide there). With less they read as one text, although
/// they do not touch.
const ROOM_BETWEEN_TEXTS: f32 = 6.0;

/// Whether two texts that do not overlap stand so close on one line that
/// they read as one.
fn crowd(a: Rect, b: Rect) -> bool {
    let on_one_line =
        a.y_range().intersection(b.y_range()).span() > 0.5 * a.height().min(b.height());
    let between = (a.left() - b.right()).max(b.left() - a.right());
    on_one_line && between < ROOM_BETWEEN_TEXTS
}

/// Whether `inner` lies in `outer`, give or take the rounding of a pixel.
fn within(inner: Rect, outer: Rect) -> bool {
    outer.expand(0.5).contains_rect(inner)
}

/// Whether the range `inner` lies in `outer` from left to right.
fn within_sides(inner: Rect, outer: Rect) -> bool {
    inner.left() >= outer.left() - 0.5 && inner.right() <= outer.right() + 0.5
}

/// A control of the window: what can be pressed, turned, switched or
/// chosen.
struct Control {
    /// Its whole place.
    place: Rect,
    /// The part of its place that can be seen. The parameters of the
    /// expert view scroll, and those out of sight are still there.
    seen: Rect,
    /// Whether it is on something that lies on top of the window: a
    /// dialog, a list that was opened.
    on_top: bool,
    /// Whether it is offered to be used, to a screen reader as well.
    usable: bool,
    name: Option<String>,
}

/// The controls of the window that can be seen, at least in part.
fn controls(harness: &Harness<'_, App>) -> Vec<Control> {
    use egui::Role;
    // What the last frame left of each widget after clipping, and
    // whether it was drawn on the window itself.
    let drawn: std::collections::HashMap<_, (Rect, bool)> = harness.ctx.viewport(|viewport| {
        let widgets = viewport.prev_pass.widgets.layers();
        widgets
            .flat_map(|(_, widgets)| widgets)
            .map(|widget| {
                let on_top = widget.layer_id.order != egui::Order::Background;
                (widget.id.accesskit_id(), (widget.interact_rect, on_top))
            })
            .collect()
    });
    harness
        .root()
        .children_recursive()
        .filter(|node| {
            matches!(
                node.accesskit_node().role(),
                Role::Button | Role::Slider | Role::Switch | Role::RadioButton | Role::ComboBox
            )
        })
        .map(|node| {
            let (seen, on_top) = drawn[&node.accesskit_node().locate().0];
            Control {
                place: node.rect(),
                seen,
                on_top,
                usable: !node.accesskit_node().is_disabled(),
                name: node.accesskit_node().label(),
            }
        })
        .filter(|control| control.seen.is_positive())
        .collect()
}

/// Everything that is wrong with the places of the texts in the frame on
/// display: a description of each fault.
fn layout_faults(harness: &Harness<'_, App>) -> Vec<String> {
    let app = harness.state();
    let screen = harness.ctx.content_rect();
    let texts: Vec<Painted> = all_painted(harness)
        .into_iter()
        .filter(Painted::is_visible)
        .collect();
    let mut faults = Vec::new();

    for painted in &texts {
        let Painted {
            text, rect, clip, ..
        } = painted;
        if !within_sides(*rect, *clip) {
            faults.push(format!("{text:?} is cut off at the side: {rect} in {clip}"));
        }
        // Only the parameters of the expert view scroll, and what is
        // scrolled half out of sight is cut on purpose.
        if !app.config.expert && !within(*rect, *clip) {
            faults.push(format!("{text:?} is cut off: {rect} in {clip}"));
        }
        if !within(painted.visible(), screen) {
            faults.push(format!("{text:?} leaves the window: {rect}"));
        }
    }

    // What is painted on a dialog or on a list that was opened is on top
    // of what came before it, not in its way.
    let surfaces = surfaces(harness);
    let layer = |painted: &Painted| surfaces.iter().filter(|at| **at <= painted.order).count();
    for (index, a) in texts.iter().enumerate() {
        for b in &texts[index + 1..] {
            if layer(a) != layer(b) {
                continue;
            }
            if collide(a.visible(), b.visible()) {
                faults.push(format!(
                    "{:?} and {:?} overlap: {} and {}",
                    a.text, b.text, a.rect, b.rect
                ));
            } else if crowd(a.visible(), b.visible()) {
                faults.push(format!(
                    "{:?} and {:?} stand too close: {} and {}",
                    a.text, b.text, a.rect, b.rect
                ));
            }
        }
    }

    for control in controls(harness) {
        let Control {
            place, seen, name, ..
        } = &control;
        for painted in &texts {
            if control.on_top != (layer(painted) > 0) {
                continue;
            }
            let Painted { text, rect, .. } = painted;
            let its_own = place.contains(rect.center());
            if !its_own && collide(painted.visible(), *seen) {
                faults.push(format!(
                    "{text:?} runs into the control {name:?}: {rect} and {seen}"
                ));
            }
            // The caption style shows a name in capitals, and a name
            // that is too long for one line stands in two.
            let names_it = name.as_ref().is_some_and(|name| {
                name == text || name.to_uppercase() == *text || *name == text.replace("-\n", "")
            });
            if its_own && names_it && !within(*rect, *place) {
                faults.push(format!(
                    "{text:?} does not fit its control: {rect} in {place}"
                ));
            }
        }
    }
    faults
}

/// The least height at which the curve can still be read as one. Where it
/// is tightest, in the smallest window with a banner, it has 68.
const LEAST_CURVE_HEIGHT: f32 = 65.0;

/// Where the tone curve is.
fn curve(harness: &Harness<'_, App>) -> Rect {
    // Its ground is by far the widest of the sunken ones.
    let grounds = shapes(harness).into_iter().filter_map(|shape| match shape {
        Shape::Rect(ground) if ground.fill == theme::WELL => Some(ground.rect),
        _ => None,
    });
    grounds
        .max_by(|a, b| a.width().total_cmp(&b.width()))
        .unwrap()
}

/// Everything that is wrong with the tone curve in the frame on display.
fn curve_faults(harness: &Harness<'_, App>) -> Vec<String> {
    let mut faults = Vec::new();
    if harness.state().status() == Status::NotAttached {
        // There is a card in its place.
        return faults;
    }
    let curve = curve(harness);
    if curve.height() < LEAST_CURVE_HEIGHT {
        faults.push(format!("the tone curve is squashed: {curve}"));
    }
    let numbers: Vec<Painted> = all_painted(harness)
        .into_iter()
        .filter(|painted| painted.clip == curve && painted.text.ends_with("dB"))
        .collect();
    let lines = harness.output().shapes.iter().filter_map(|clipped| {
        let Shape::LineSegment { points, stroke } = &clipped.shape else {
            return None;
        };
        let line = Rect::from_two_pos(points[0], points[1]);
        (clipped.clip_rect == curve).then(|| line.expand(stroke.width / 2.0))
    });
    let lines: Vec<Rect> = lines.collect();
    // The check sees something.
    assert!(numbers.len() >= 3 && lines.len() >= 3);
    for Painted { text, rect, .. } in &numbers {
        if let Some(line) = lines.iter().find(|line| line.intersects(*rect)) {
            faults.push(format!("a line runs through {text:?}: {line} and {rect}"));
        }
    }
    faults
}

/// Whether `shape` paints a surface that `area` lies on.
fn carries(shape: &Shape, area: Rect) -> bool {
    match shape {
        Shape::Rect(rect) => within(area, rect.rect),
        Shape::Vec(shapes) => shapes.iter().any(|shape| carries(shape, area)),
        _ => false,
    }
}

/// Where in the order of painting something begins that lies on top of
/// what was painted before it: the shade behind a dialog, the dialog, a
/// list that was opened.
fn surfaces(harness: &Harness<'_, App>) -> Vec<usize> {
    let mut on_top = vec![harness.ctx.content_rect()];
    harness.ctx.memory(|memory| {
        let layers = memory.areas().visible_layer_ids();
        let floating = layers
            .iter()
            .filter(|layer| layer.order != egui::Order::Background);
        on_top.extend(floating.filter_map(|layer| memory.area_rect(layer.id)));
    });
    let shapes = &harness.output().shapes;
    on_top
        .iter()
        .filter_map(|area| {
            shapes
                .iter()
                .rposition(|clipped| carries(&clipped.shape, *area))
        })
        .collect()
}

#[test]
fn nothing_is_cut_off_or_overlaps_in_either_language() {
    let mut found = Vec::new();
    for language in Language::ALL {
        scenes(language, false, |name, harness| {
            // The check sees something: the views are full of text.
            assert!(all_painted(harness).len() > 10, "{name}");
            let mut faults = layout_faults(harness);
            faults.extend(curve_faults(harness));
            found.push((name.to_owned(), faults));
        });
    }
    // Every scene has a picture of its own.
    let mut names: Vec<&String> = found.iter().map(|(name, _)| name).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), found.len());

    found.retain(|(_, faults)| !faults.is_empty());
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_layout_check_finds_what_it_is_there_for() {
    let finds = |harness: &Harness<'_, App>, kind: &str| {
        let faults = layout_faults(harness);
        assert!(
            faults.iter().any(|fault| fault.contains(kind)),
            "no text that {kind}: {faults:?}"
        );
    };

    // The same view, far narrower than the window can be made: the
    // controls of the top bar no longer fit next to each other.
    let mut harness = sized_harness(speaking(Config::default()), false, [520.0, 740.0]);
    animate(&mut harness, 4, &SPEECH);
    finds(&harness, "overlap");
    finds(&harness, "runs into the control");

    // The window as it is, with texts that are given less room than they
    // need, one that hangs out of the window where nothing cuts it (as
    // on a list that was opened too close to the edge), and a button
    // that is too small for its name.
    let narrow = Rect::from_min_size(Pos2::new(40.0, 300.0), vec2(30.0, 30.0));
    let low = Rect::from_min_size(Pos2::new(40.0, 400.0), vec2(300.0, 6.0));
    let outside = Rect::from_min_size(Pos2::new(-40.0, 500.0), vec2(4000.0, 30.0));
    let small = Rect::from_min_size(Pos2::new(40.0, 600.0), vec2(20.0, 20.0));
    let mut harness = builder(WINDOW_SIZE).build_ui_state(
        move |ui, app: &mut App| {
            frame(app, ui);
            for clip in [narrow, low, outside] {
                let mut painter = ui.painter().clone();
                painter.set_clip_rect(clip);
                painter.text(
                    clip.left_top(),
                    egui::Align2::LEFT_TOP,
                    "a text that needs more room",
                    theme::regular(12.0),
                    theme::TEXT,
                );
            }
            let _ = widgets::button(ui, small, "a long name", ButtonKind::Secondary);
            // Two texts on one line with a hair between them, as a limit
            // and a delay had in the narrow chip of the noise filter.
            let first = ui.painter().text(
                Pos2::new(40.0, 660.0),
                egui::Align2::LEFT_TOP,
                "bis 20 dB",
                theme::regular(11.5),
                theme::TEXT,
            );
            ui.painter().text(
                first.right_top() + vec2(2.6, 0.0),
                egui::Align2::LEFT_TOP,
                "20 ms",
                theme::regular(11.5),
                theme::TEXT,
            );
        },
        speaking(Config::default()),
    );
    settle(&mut harness);
    finds(&harness, "is cut off at the side");
    finds(&harness, "is cut off:");
    finds(&harness, "leaves the window");
    finds(&harness, "does not fit its control");
    finds(&harness, "stand too close");
    let faults = layout_faults(&harness);
    let close: Vec<&String> = faults
        .iter()
        .filter(|fault| fault.contains("stand too close"))
        .collect();
    assert_eq!(close.len(), 1, "{close:?}");
    assert!(
        close[0].contains("\"bis 20 dB\" and \"20 ms\""),
        "{close:?}"
    );

    // What lies on a list that was opened is not in the way of what is
    // below it, and is looked at all the same.
    let mut harness = sized_harness(speaking(Config::default()), false, MIN_WINDOW_SIZE);
    settle(&mut harness);
    harness
        .get_by_label(&said(&harness, Message::Settings))
        .click();
    settle(&mut harness);
    assert_eq!(surfaces(&harness).len(), 1);
    assert!(controls(&harness).iter().any(|control| control.on_top));
    assert_eq!(layout_faults(&harness), [""; 0]);
}

#[test]
fn the_check_of_the_tone_curve_finds_what_it_is_there_for() {
    // Lower than the window can be made.
    let mut low = sized_harness(speaking(Config::default()), false, [1060.0, 540.0]);
    settle(&mut low);
    let faults = curve_faults(&low);
    assert!(faults[0].contains("squashed"), "{faults:?}");

    // The window as it is, with a line across everything on its curve.
    let mut whole = started();
    settle(&mut whole);
    assert_eq!(curve_faults(&whole), [""; 0]);
    let curve = curve(&whole);
    let number = Amount::decibels(12.0, 0).signed();
    let number = whole.state().texts.amount(number);
    let number = find_painted(&whole, &number).unwrap();
    let mut harness = builder(WINDOW_SIZE).build_ui_state(
        move |ui, app: &mut App| {
            frame(app, ui);
            ui.painter().with_clip_rect(curve).hline(
                curve.x_range(),
                number.center().y,
                egui::Stroke::new(1.0, theme::BORDER),
            );
        },
        speaking(Config::default()),
    );
    settle(&mut harness);
    let faults = curve_faults(&harness);
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(faults[0].contains("a line runs through"), "{faults:?}");
}

#[test]
fn the_line_next_to_the_name_makes_room_when_the_bar_is_full() {
    for language in Language::ALL {
        let tagline = Texts::new(language).say(Message::Tagline);
        let shows = |width: f32, status: Status| {
            let app = App::preview(speaks(language), status);
            let mut harness = sized_harness(app, false, [width, 740.0]);
            settle(&mut harness);
            find_painted(&harness, &tagline).is_some()
        };
        // In every window that can be made it is there, whatever the
        // status says ...
        for status in [Status::Running, Status::Connecting] {
            assert!(shows(MIN_WINDOW_SIZE[0], status.clone()), "{language:?}");
            assert!(shows(WINDOW_SIZE[0], status), "{language:?}");
        }
        // ... and where it would run into the controls, it is left out.
        assert!(!shows(900.0, Status::Running), "{language:?}");
    }
}

/// Everything that is on display or read out: what is painted, and what
/// the widgets are called for screen readers.
fn on_display(harness: &Harness<'_, App>) -> Vec<String> {
    let mut texts: Vec<String> = all_painted(harness)
        .into_iter()
        .map(|painted| painted.text)
        .collect();
    for node in harness.root().children_recursive() {
        let node = node.accesskit_node();
        // A label that takes several lines has each line once more as a
        // part of it. The label itself is looked at whole.
        if node.role() == egui::Role::TextRun {
            continue;
        }
        texts.extend(
            [node.label(), node.value(), node.description()]
                .into_iter()
                .flatten(),
        );
    }
    texts
}

/// The names the window shows that come from outside and are the same in
/// every language: the program's and that of its virtual microphone, those
/// of the microphones, what a system said about a failure and the file it
/// said it about. They are known by their value from what the window was
/// given, not from a list of texts.
fn names_from_outside(app: &App) -> Vec<String> {
    let mut names = vec![NAME.to_owned(), explain::SETUP.to_owned()];
    // The files the user meets in Windows' question and in the folders.
    let files = [
        explain::SETUP_FILE,
        explain::SHEET,
        "setup.log",
        "window.log",
    ];
    names.extend(files.map(str::to_owned));
    let microphones = app.setting_up.iter().flat_map(|it| it.microphones());
    for microphone in microphones {
        let (name, device) = setting_up::name_and_device(microphone);
        names.push(microphone.name.clone());
        names.extend(
            [Some(name), device]
                .into_iter()
                .flatten()
                .map(str::to_owned),
        );
    }
    if let Delivery::Virtual { name } = &app.delivery {
        names.push(name.clone());
    }
    names.extend(app.script().processed.iter().map(|it| it.name.clone()));
    names.extend(app.devices.iter().map(|device| device.name.clone()));
    // A microphone that is not plugged in is shown by its identifier.
    names.extend(app.config.input.clone());
    let logs = app.logs.iter();
    names.extend(logs.map(|logs| logs.folder().display().to_string()));
    if let Status::Failed(error) = app.status() {
        names.extend(explain::words_of_the_system(&error).map(str::to_owned));
    }
    if let Some(Notice::NotSaved(error)) = &app.notice {
        names.extend(explain::names_in(error));
    }
    if let Status::Offline(outage) = app.status() {
        names.extend(explain::names_in_outage(&outage));
    }
    names
}

/// The place in `text` where a line could be broken between a number and
/// what it is a number of: an ordinary space after a digit and before a
/// letter or a percent sign.
fn torn_number(text: &str) -> Option<String> {
    let characters: Vec<char> = text.chars().collect();
    characters
        .windows(3)
        .find(|window| {
            window[0].is_ascii_digit()
                && window[1] == ' '
                && (window[2].is_alphabetic() || window[2] == '%')
        })
        .map(|window| window.iter().collect())
}

/// Checks that every word and number on display was said by the message
/// tables, and that no number can be torn from its unit where a line
/// ends. The window under test has to speak a proof.
#[track_caller]
fn assert_all_from_the_tables(harness: &Harness<'_, App>, seen: &mut Vec<String>, view: &str) {
    let names = names_from_outside(harness.state());
    for text in on_display(harness) {
        if let Some(word) = proof::stray_besides(&text, &names) {
            panic!(
                "{view}: {word:?} in {text:?} is not from the message tables: it was written \
                 into the interface code, formatted there, or handed to a message as a word"
            );
        }
        // Looked at without the names and the marks, which are not ours
        // to set and stand between the words.
        let mut ours = text.replace([proof::OPEN, proof::CLOSE], "");
        for name in &names {
            ours = ours.replace(name.as_str(), "");
        }
        if let Some(place) = torn_number(&ours) {
            panic!(
                "{view}: a line can end inside {place:?} in {text:?}: a number and its unit \
                 are kept together by a no-break space"
            );
        }
        seen.push(text);
    }
}

/// Puts the pointer on everything there is, one after the other, and
/// checks what shows then.
fn point_at_everything(harness: &mut Harness<'_, App>, seen: &mut Vec<String>, view: &str) {
    let mut places: Vec<Pos2> = all_painted(harness)
        .iter()
        .filter(|painted| painted.is_visible())
        .map(|painted| painted.visible().center())
        .collect();
    places.extend(
        controls(harness)
            .iter()
            .map(|control| control.seen.center()),
    );
    for place in places {
        harness.hover_at(place);
        harness.run_steps(2);
        assert_all_from_the_tables(harness, seen, view);
    }
    harness.remove_cursor();
    harness.run_steps(2);
}

/// Draws every view with a proof for texts (see [`proof`]) and looks at
/// everything that turns up: on the cards, in the lists behind the two
/// selectors, in the dialog, in what shows when the pointer rests on
/// something, and in the names for screen readers; with the levels at
/// their highest, with none at all, and while somebody speaks. A text that
/// was written into the interface code, or a number that was formatted
/// there, has no marks and fails this, without anybody keeping a list of
/// texts. So does a word that a message was merely filled in with, and a
/// number that a line break could tear from its unit.
#[test]
fn every_text_on_display_comes_from_the_message_tables() {
    for language in Language::ALL {
        let proof = Texts::proof(language);
        let mut seen = Vec::new();
        let mut windows = views(language);
        windows.extend(
            lists(language)
                .into_iter()
                .map(|(name, _, app)| (name, app)),
        );
        for (name, mut app) in windows {
            app.texts = proof;
            let mut harness = proof_harness(app, |ui, app| frame(app, ui));
            // What shows only while the levels are high, and what shows
            // when nothing arrives any more.
            for loud in [&CLIPPING, &SHOUTING] {
                animate(&mut harness, 4, loud);
                assert_all_from_the_tables(&harness, &mut seen, name);
            }
            harness.run_steps(120);
            assert_all_from_the_tables(&harness, &mut seen, name);
            animate(&mut harness, 4, &SPEECH);
            assert!(harness.state().texts == proof, "{name}: the proof was lost");
            assert_all_from_the_tables(&harness, &mut seen, name);
            point_at_everything(&mut harness, &mut seen, name);

            // A dialog keeps the rest of the window out of reach.
            if harness.state().wizard.is_some() || harness.state().page().is_some() {
                continue;
            }
            // The parameters the expert view has further down.
            if harness.state().config.expert {
                scroll_to_the_end(&mut harness);
                assert_all_from_the_tables(&harness, &mut seen, name);
                point_at_everything(&mut harness, &mut seen, name);
            }
            // What opens from the top bar.
            for selector in [Message::Microphone, Message::Settings] {
                // One that is processed in place is not chosen from a list.
                let direct = harness.state().delivery == Delivery::Direct;
                if direct && selector == Message::Microphone {
                    continue;
                }
                harness.get_by_label(&proof.say(selector)).click();
                settle(&mut harness);
                assert_all_from_the_tables(&harness, &mut seen, name);
                if selector == Message::Settings {
                    point_at_everything(&mut harness, &mut seen, name);
                }
                harness.key_press(Key::Escape);
                settle(&mut harness);
            }
        }

        // The search has been where the texts are that only show on
        // request: had it not, it would prove nothing about them.
        for expected in [
            Message::CalibrateHint,
            Message::OriginalHint,
            Message::StatusHint {
                // The views stand on a system that names no language.
                microphone: "Deinklang Microphone",
            },
            Message::ControlOff,
            Message::Settings,
            Message::LanguageSetting,
            Message::OnCloseSetting,
            Message::OnCloseBackground,
            Message::OnCloseBackgroundAbout,
            Message::OnCloseQuit,
            Message::OnCloseQuitVirtual,
            Message::OnCloseQuitInPlace,
            Message::OpenLogFolder,
            Message::LogFolderNotShown { folder: LOGS },
            Message::SystemDefault,
            Message::SystemLanguage {
                language: &proof.say(Message::English),
            },
            Message::German,
            Message::HintNoisy,
            Message::TooShort,
            Message::NoSignal,
            Message::NotSaved {
                reason: &proof.say(Message::FileProblem {
                    file: "/home/anna/.config/deinklang/config.toml",
                    detail: "Permission denied (os error 13)",
                }),
            },
            Message::NotConnected {
                id: "alsa_input.gone",
            },
            Message::InPlaceNone,
            Message::InPlaceSetUpOn {
                name: NAME,
                microphone: &headset().name,
            },
            Message::NoSignalInPlace {
                microphone: &scarlett().name,
            },
            Message::NoSpeechInPlace {
                microphone: &scarlett().name,
            },
            Message::NoConnection {
                reason: &proof.say(Message::ServiceEnded),
            },
            Message::NoConnection {
                reason: &proof.say(Message::OlderService {
                    program: "0.0.9",
                    process: 4711,
                }),
            },
            Message::RestartService,
            Message::NoConnection {
                reason: &proof.say(Message::OtherConfiguration { file: ELSEWHERE }),
            },
        ] {
            let expected = proof.say(expected);
            // What a screen reader is told of a choice takes several lines.
            assert!(
                seen.iter()
                    .any(|text| *text == expected || text.lines().any(|line| line == expected)),
                "{language:?}: {expected} never showed"
            );
        }
        for expected in SET_UP.into_iter().chain(ABOUT_SETTING_UP) {
            let words = on_the_card(expected, proof);
            assert!(seen.contains(&words), "{language:?}: {expected:?}");
        }
        for (_, trouble) in explain::processor_troubles() {
            let expected = explain::processor_here(proof, &trouble, Some(&scarlett()));
            assert!(seen.contains(&expected), "{language:?}: {expected}");
        }
        let lines_of_a_stage = [
            proof.say(Message::NoiseFilterPurpose),
            proof.say(Message::StageDelays {
                delay: Amount::delay(20.0),
            }),
            proof.say(Message::ClickSwitchesOff),
        ]
        .join("\n");
        assert!(seen.contains(&lines_of_a_stage), "{language:?}");
        // The control for levelling has been seen at zero and turned up,
        // under its name as it stands there and as it is read out.
        let levelling = proof.say(Message::Levelling);
        for expected in [
            levelling.replace('\u{ad}', "-\n"),
            levelling.replace('\u{ad}', ""),
            proof.say(Message::LevellingHint),
            proof.say(Message::Off),
            proof
                .amount(Amount::decibels(15.0, 0).signed())
                .replace('\u{a0}', "\n"),
        ] {
            assert!(
                seen.contains(&expected),
                "{language:?}: {expected} never showed"
            );
        }
        // The leveller has been seen at work, and its parameters by name.
        let lines_of_the_leveller = [
            proof.say(Message::LevellerPurpose),
            proof.say(Message::StageDoesNotDelay),
            proof.say(Message::ClickSwitchesOff),
        ]
        .join("\n");
        assert!(seen.contains(&lines_of_the_leveller), "{language:?}");
        let leveller = proof.say(Message::Leveller);
        for expected in [
            proof.amount(Amount::decibels(SHOUTING.leveller_db, 0).signed()),
            proof.say(Message::StageSwitch { name: &leveller }),
            proof.say(Message::ParameterOf {
                group: &leveller,
                name: &proof.say(Message::MaxGain),
            }),
            proof.say(Message::ParameterOf {
                group: &leveller,
                name: &proof.say(Message::Bass),
            }),
        ] {
            assert!(
                seen.contains(&expected),
                "{language:?}: {expected} never showed"
            );
        }
    }
}

#[test]
fn the_proof_finds_a_text_that_is_written_into_the_interface_code() {
    // A window that is drawn the way the real one is, with something that
    // did not come from the message tables: a word, a number, and a word
    // and a number that a message was filled in with.
    let proof = Texts::proof(Language::En);
    let smuggled = proof.say(Message::NotConnected {
        id: &format!("Peak hold {:.1} ms", 3.25_f32),
    });
    // What the tables did say is not found, also not inside a message
    // or next to a name the window knows from outside.
    let said_by_the_tables = proof.say(Message::StageSwitch {
        name: &proof.say(Message::Gate),
    });
    let named = proof.say(Message::NotConnected { id: "scarlett" });
    for (written, found) in [
        ("Levels", Some("\"Levels\" in")),
        ("−4.6 dB", Some("\"4\" in")),
        (smuggled.as_str(), Some("\"Peak\" in")),
        // The number is in the tables' own writing, but torn from its unit.
        ("⟦20 ms⟧", Some("a line can end inside \"0 m\"")),
        ("⟦50 %⟧", Some("a line can end inside \"0 %\"")),
        (said_by_the_tables.as_str(), None),
        (named.as_str(), None),
        ("⟦20\u{a0}ms⟧ · ⟦4,5\u{a0}:\u{a0}1⟧ › –", None),
    ] {
        let mut app = speaking(Config::default());
        app.texts = proof;
        let text = written.to_owned();
        let mut harness = proof_harness(app, move |ui, app| {
            frame(app, ui);
            ui.painter().text(
                Pos2::new(8.0, 8.0),
                egui::Align2::LEFT_TOP,
                &text,
                theme::regular(12.0),
                theme::TEXT,
            );
        });
        settle(&mut harness);
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_all_from_the_tables(&harness, &mut Vec::new(), "a view with a stray text");
        }));
        let complaint = caught
            .err()
            .map(|message| message.downcast_ref::<String>().unwrap().clone());
        match found {
            None => assert_eq!(complaint, None, "{written:?}"),
            Some(found) => {
                let complaint = complaint.unwrap_or_default();
                assert!(complaint.contains(found), "{written:?}: {complaint}");
                assert!(complaint.contains(&format!("{written:?}")), "{complaint}");
            }
        }
    }
}

#[test]
fn the_lists_of_the_top_bar_give_their_entries_the_same_room() {
    // The room to the left of each entry's name, the least room to the
    // right of one, and how high an entry is.
    let room = |selector: Message<'_>| {
        let mut harness = started();
        harness.get_by_label(&said(&harness, selector)).click();
        settle(&mut harness);
        let texts = all_painted(&harness);
        let entries: Vec<(f32, f32, f32)> = controls(&harness)
            .iter()
            .filter(|control| control.on_top)
            .map(|control| {
                let name = control.name.as_deref().unwrap();
                let text = texts
                    .iter()
                    .rfind(|text| text.text == name && control.place.contains(text.rect.center()))
                    .unwrap();
                (
                    text.rect.left() - control.place.left(),
                    control.place.right() - text.rect.right(),
                    control.place.height(),
                )
            })
            .collect();
        assert!(entries.len() >= 2, "{entries:?}");
        let left = entries[0].0;
        let right = entries.iter().map(|entry| entry.1).fold(f32::MAX, f32::min);
        // Within a list every entry begins at the same place; the first
        // letters differ by a part of a pixel.
        for entry in &entries {
            assert!((entry.0 - left).abs() < 1.5, "{entries:?}");
            assert_eq!(entry.2, entries[0].2, "{entries:?}");
        }
        (left, right, entries[0].2)
    };
    // The room is the theme's, not that of a menu.
    let microphones = room(Message::Microphone);
    assert!(microphones.0 > 10.0, "{microphones:?}");
    // The settings have a mark in front of each name, and the names have at
    // least the same room behind them.
    let settings = room(Message::Settings);
    assert!(settings.0 > microphones.0 + 14.0, "{settings:?}");
    assert!(settings.1 > 10.0, "{settings:?}");
    assert_eq!(microphones.2, settings.2);
}

/// Opens the settings of `app`.
fn with_settings_open(app: App) -> Harness<'static, App> {
    let mut harness = harness(app, false);
    settle(&mut harness);
    harness
        .get_by_label(&said(&harness, Message::Settings))
        .click();
    settle(&mut harness);
    harness
}

/// Whether the entry `name` of the settings is there, and whether it is the
/// chosen one: for whoever has the screen read out, and for the eye, which
/// has only the mark in front of the name to go by.
#[track_caller]
fn chosen(harness: &Harness<'_, App>, name: Message<'_>) -> Option<bool> {
    let name = said(harness, name);
    let entry = harness.query_by_label(&name)?;
    let chosen = entry.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True);
    let (_, text) = painted(harness)
        .into_iter()
        .find(|(text, _)| *text == name)
        .unwrap();
    // The ring, and the dot in it.
    let mark: Vec<(Color32, Color32)> = shapes(harness)
        .into_iter()
        .filter_map(|shape| match shape {
            Shape::Circle(part) => {
                let gap = text.left() - part.center.x;
                let beside = (0.0..30.0).contains(&gap) && text.y_range().contains(part.center.y);
                beside.then_some((part.fill, part.stroke.color))
            }
            _ => None,
        })
        .collect();
    let nothing = Color32::TRANSPARENT;
    let expected = if chosen {
        vec![(nothing, theme::ACCENT), (theme::ACCENT, nothing)]
    } else {
        vec![(nothing, theme::TEXT_MUTED)]
    };
    assert_eq!(mark, expected, "the mark of {name}");
    Some(chosen)
}

/// Closes the window, and says why the service in it let go of the
/// microphone. The service goes by what it was told, not by what the
/// window shows.
fn left_because(harness: &mut Harness<'_, App>) -> Vec<Leaving> {
    harness.state_mut().leave(&mut Vec::new());
    harness.state().script().leavings.clone()
}

#[test]
fn what_closing_does_is_offered_only_where_the_window_can_leave_something_behind() {
    let open = || {
        let name = "Deinklang Microphone".into();
        let app = App::preview_with_tray(Config::default(), Delivery::Virtual { name });
        with_settings_open(app)
    };
    let mut harness = open();
    let (background, quit) = (Message::OnCloseBackground, Message::OnCloseQuit);
    // As it comes, the program goes on.
    assert_eq!(chosen(&harness, background), Some(true));
    assert_eq!(chosen(&harness, quit), Some(false));

    let on_quit = said(&harness, quit);
    harness.get_by_label(&on_quit).click();
    settle(&mut harness);
    // The mark is seen to move.
    assert_eq!(chosen(&harness, background), Some(false));
    assert_eq!(chosen(&harness, quit), Some(true));
    assert_eq!(harness.state().config.on_close, OnClose::Quit);
    let on_background = said(&harness, background);
    harness.get_by_label(&on_background).click();
    settle(&mut harness);
    assert_eq!(chosen(&harness, background), Some(true));
    assert_eq!(chosen(&harness, quit), Some(false));
    assert_eq!(harness.state().config.on_close, OnClose::Background);
    // The service has been told, of either.
    assert_eq!(left_because(&mut harness), [Leaving::SessionEnds]);
    let mut harness = open();
    harness.get_by_label(&on_quit).click();
    settle(&mut harness);
    assert_eq!(left_because(&mut harness), [Leaving::Asked]);

    // Without a tray closing does what it does, whatever is set.
    let harness = with_settings_open(speaking(Config::default()));
    assert_eq!(chosen(&harness, Message::German), Some(false));
    assert_eq!(chosen(&harness, background), None);
    assert_eq!(chosen(&harness, quit), None);
}

#[test]
fn quitting_says_what_others_get_to_hear_then() {
    let name = "Deinklang Microphone".into();
    let (of_its_own, unprocessed) = (Message::OnCloseQuitVirtual, Message::OnCloseQuitInPlace);
    for (delivery, said_there, not_there) in [
        (Delivery::Virtual { name }, of_its_own, unprocessed),
        (Delivery::Direct, unprocessed, of_its_own),
    ] {
        let harness = with_settings_open(App::preview_with_tray(Config::default(), delivery));
        assert!(shows_whole(&harness, &said(&harness, said_there)));
        assert!(!shows_whole(&harness, &said(&harness, not_there)));
        // Whoever has the screen read out hears what the choice is about.
        let about = said(&harness, Message::OnCloseSetting);
        let quit = said(&harness, Message::OnCloseQuit);
        let quit = harness.get_by_label(&quit);
        let description = quit.accesskit_node().description().unwrap();
        let expected = format!("{about}\n{}", said(&harness, said_there));
        assert_eq!(description, expected);
    }
}

#[test]
fn what_a_choice_is_about_stands_out_from_the_captions_of_the_cards() {
    let app = with_everything_to_set(Language::En, Delivery::Direct);
    let harness = with_settings_open(app);
    let colour = |name| {
        let caption = said(&harness, name).to_uppercase();
        let mut texts = shapes(&harness)
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Text(text) if text.galley.text() == caption => {
                    Some(text.galley.job.sections[0].format.color)
                }
                _ => None,
            });
        texts.next().unwrap()
    };
    assert_eq!(colour(Message::Levels), theme::TEXT_MUTED);
    assert_eq!(colour(Message::LanguageSetting), theme::TEXT_DIM);
    assert_eq!(colour(Message::OnCloseSetting), theme::TEXT_DIM);
}

/// Makes the explanations under the pointer come up at once.
fn explain_at_once(harness: &Harness<'_, App>) {
    harness.ctx.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.0;
        style.interaction.show_tooltips_only_when_still = false;
    });
}

/// The entries of the menu on display that stand on the ground of the one
/// that a click or Enter would choose.
fn entries_in_focus(harness: &Harness<'_, App>) -> Vec<String> {
    let shapes = shapes(harness);
    let grounds: Vec<Rect> = shapes
        .into_iter()
        .filter_map(|shape| match shape {
            Shape::Rect(ground) if ground.fill == theme::RAISED => Some(ground.rect),
            _ => None,
        })
        .collect();
    controls(harness)
        .into_iter()
        .filter(|control| control.on_top && grounds.contains(&control.place))
        .map(|control| control.name.unwrap())
        .collect()
}

#[test]
fn the_entry_under_the_pointer_or_the_keyboard_is_seen_to_be_the_one() {
    let app = with_everything_to_set(Language::En, Delivery::Direct);
    let mut harness = with_settings_open(app);
    harness.remove_cursor();
    settle(&mut harness);
    assert_eq!(entries_in_focus(&harness), [""; 0]);

    let quit = said(&harness, Message::OnCloseQuit);
    let place = harness.get_by_label(&quit).rect().center();
    harness.hover_at(place);
    settle(&mut harness);
    assert_eq!(entries_in_focus(&harness), [quit.as_str()]);
    harness.remove_cursor();
    settle(&mut harness);
    assert_eq!(entries_in_focus(&harness), [""; 0]);

    // The Tab key gets to every entry, and each says when it is there.
    let mut reached = Vec::new();
    for _ in 0..60 {
        harness.key_press(egui::Key::Tab);
        settle(&mut harness);
        let seen = entries_in_focus(&harness);
        assert!(seen.len() <= 1, "{seen:?}");
        reached.extend(seen);
        if reached.last() == Some(&quit) {
            break;
        }
    }
    for name in [
        Message::English,
        Message::German,
        Message::OnCloseBackground,
        Message::OnCloseQuit,
    ] {
        assert!(reached.contains(&said(&harness, name)), "{reached:?}");
    }
    // And it is the one that Enter chooses.
    assert_eq!(harness.state().config.on_close, OnClose::Background);
    harness.key_press(egui::Key::Enter);
    settle(&mut harness);
    assert_eq!(harness.state().config.on_close, OnClose::Quit);
}

#[test]
fn the_gear_is_bright_while_the_settings_are_open_and_says_its_name_only_before() {
    /// The colour of the ring of the gear around `center`.
    #[track_caller]
    fn ring(harness: &Harness<'_, App>, center: Pos2) -> Color32 {
        let rings: Vec<Color32> = shapes(harness)
            .into_iter()
            .filter_map(|shape| match shape {
                Shape::Circle(ring) if ring.center.distance(center) < 1.0 => {
                    Some(ring.stroke.color)
                }
                _ => None,
            })
            .collect();
        assert_eq!(rings.len(), 1, "{rings:?}");
        rings[0]
    }

    let mut harness = started();
    explain_at_once(&harness);
    let name = said(&harness, Message::Settings);
    let gear = harness.get_by_label(&name).rect().center();
    assert_eq!(ring(&harness, gear), theme::TEXT_DIM);
    assert!(!shows_whole(&harness, &name));
    harness.hover_at(gear);
    settle(&mut harness);
    assert_eq!(ring(&harness, gear), theme::TEXT);
    assert!(shows_whole(&harness, &name));

    // The name on display is a text of its own by now.
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, &name)
        .click();
    settle(&mut harness);
    // The pointer is still there. The name would lie on the settings.
    harness.hover_at(gear);
    settle(&mut harness);
    assert!(egui::Popup::is_any_open(&harness.ctx));
    assert!(!shows_whole(&harness, &name));
    harness.remove_cursor();
    settle(&mut harness);
    assert!(egui::Popup::is_any_open(&harness.ctx));
    assert_eq!(ring(&harness, gear), theme::TEXT);

    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
    assert!(!egui::Popup::is_any_open(&harness.ctx));
    assert_eq!(ring(&harness, gear), theme::TEXT_DIM);
}

#[test]
fn the_folder_with_the_logs_is_shown_on_a_click_where_there_is_one() {
    thread_local! {
        static SHOWN: Cell<usize> = const { Cell::new(0) };
    }
    let mut app = speaking(Config::default());
    app.logs = Some(Logs::new(LOGS.into(), |folder, _| {
        assert_eq!(folder, std::path::Path::new(LOGS));
        SHOWN.set(SHOWN.get() + 1);
    }));
    let mut harness = with_settings_open(app);
    let entry = said(&harness, Message::OpenLogFolder);
    // Where it is can be read before anything is clicked.
    assert!(!shows_whole(&harness, LOGS));
    explain_at_once(&harness);
    let place = harness.get_by_label(&entry).rect().center();
    harness.hover_at(place);
    harness.run_steps(2);
    assert!(shows_whole(&harness, LOGS));
    harness.get_by_label(&entry).click();
    settle(&mut harness);
    assert_eq!(SHOWN.get(), 1);
    // There is nothing more to do in the settings.
    assert!(!egui::Popup::is_any_open(&harness.ctx));
    let folder = LOGS;
    let failed = said(&harness, Message::LogFolderNotShown { folder });
    assert!(find_painted(&harness, &failed).is_none());

    let harness = with_settings_open(speaking(Config::default()));
    assert!(harness.query_by_label(&entry).is_none());
}

#[test]
fn a_log_folder_that_the_system_does_not_show_is_named_until_it_is_read_or_shown() {
    thread_local! {
        static WORKS: Cell<bool> = const { Cell::new(false) };
    }
    // Without a service, when the logs are wanted most. What there is to say
    // about that waits behind the answer to the click.
    let mut app = App::preview(Config::default(), Status::Offline(Outage::Ended));
    app.logs = Some(Logs::new(LOGS.into(), |_, not_shown| {
        if !WORKS.get() {
            // As on Windows: the answer comes from another thread.
            let elsewhere = std::thread::spawn(move || not_shown());
            elsewhere.join().unwrap();
        }
    }));
    let mut harness = harness(app, false);
    settle(&mut harness);
    let folder = LOGS;
    let failed = said(&harness, Message::LogFolderNotShown { folder });
    let reconnect = said(&harness, Message::Reconnect);
    let click_the_entry = |harness: &mut Harness<'_, App>| {
        for name in [Message::Settings, Message::OpenLogFolder] {
            harness.get_by_label(&said(harness, name)).click();
            settle(harness);
        }
    };
    assert!(find_painted(&harness, &failed).is_none());
    assert!(harness.query_by_label(&reconnect).is_some());

    click_the_entry(&mut harness);
    let banner = find_painted(&harness, &failed).unwrap();
    assert!(harness.query_by_label(&reconnect).is_none());
    // Read, it makes room for what was there before.
    harness.drag_at(banner.left_center() + vec2(5.0, 0.0));
    harness.drop_at(banner.left_center() + vec2(5.0, 0.0));
    settle(&mut harness);
    assert!(find_painted(&harness, &failed).is_none());
    assert!(harness.query_by_label(&reconnect).is_some());

    // It comes again with the next click, and goes with one that helps.
    click_the_entry(&mut harness);
    assert!(find_painted(&harness, &failed).is_some());
    WORKS.set(true);
    click_the_entry(&mut harness);
    assert!(find_painted(&harness, &failed).is_none());
}

#[test]
fn the_virtual_microphone_is_named_in_the_language_of_the_system() {
    // Not in the one the window is set to: other programs list it.
    let called = |name: &str| Delivery::Virtual { name: name.into() };
    let named = |wanted: &[&str], config: Config| App::preview_on_system(config, wanted).delivery;
    assert_eq!(
        named(&["de_DE"], speaks(Language::En)),
        called("Deinklang Mikrofon")
    );
    assert_eq!(
        named(&["en_GB"], speaks(Language::De)),
        called("Deinklang Microphone")
    );
    assert_eq!(
        named(&[], Config::default()),
        called("Deinklang Microphone")
    );

    // The hint on the status quotes that name, in the window's language.
    let mut harness = harness(
        App::preview_on_system(speaks(Language::En), &["de_DE"]),
        false,
    );
    settle(&mut harness);
    let hint = harness.state().texts.say(Message::StatusHint {
        microphone: "Deinklang Mikrofon",
    });
    assert!(hint.starts_with("Select “Deinklang Mikrofon” as the microphone"));
    assert_eq!(harness.state().delivery, called("Deinklang Mikrofon"));

    // And it is the name the sound system was given.
    let given = |wanted: &[&str], config: Config| {
        let names = App::preview_on_system(config, wanted).named.unwrap();
        (names.microphone, names.capture)
    };
    assert_eq!(
        given(&["de_DE"], speaks(Language::En)),
        (
            "Deinklang Mikrofon".to_owned(),
            "Deinklang Mikrofon (Eingang)".to_owned()
        )
    );
    assert_eq!(
        given(&["en_GB"], speaks(Language::De)),
        (
            "Deinklang Microphone".to_owned(),
            "Deinklang Microphone (input)".to_owned()
        )
    );
}

#[test]
fn the_entry_for_the_system_says_which_language_that_is() {
    let entry = |wanted: &[&str], config: Config| {
        let mut harness = harness(App::preview_on_system(config, wanted), false);
        settle(&mut harness);
        harness
            .get_by_label(&said(&harness, Message::Settings))
            .click();
        settle(&mut harness);
        ["System (English)", "System (Deutsch)"]
            .into_iter()
            .filter(|entry| harness.query_by_label(entry).is_some())
            .collect::<Vec<_>>()
    };
    // Also while another language is set, which is when it is not plain.
    assert_eq!(entry(&["de-DE"], Config::default()), ["System (Deutsch)"]);
    assert_eq!(
        entry(&["de-DE"], speaks(Language::En)),
        ["System (Deutsch)"]
    );
    assert_eq!(
        entry(&["en-GB"], speaks(Language::De)),
        ["System (English)"]
    );
    // A system that does not say gets the language of last resort.
    assert_eq!(entry(&[], speaks(Language::De)), ["System (English)"]);
}

#[test]
fn the_language_is_switched_in_the_window_without_a_restart() {
    // A system that does not say what its user wants: English.
    let mut harness = started();
    assert_eq!(harness.state().texts.language(), Language::En);
    assert_eq!(harness.state().config.language, Preference::System);
    assert!(harness.query_by_label("Calibrate").is_some());
    assert!(find_painted(&harness, "Active · 22.5\u{a0}ms").is_some());
    assert!(find_painted(&harness, "50%").is_some());

    harness.get_by_label("Settings").click();
    settle(&mut harness);
    harness.get_by_label("Deutsch").click();
    settle(&mut harness);
    assert_eq!(harness.state().config.language, Preference::De);
    assert_eq!(harness.state().texts.language(), Language::De);
    assert!(harness.query_by_label("Calibrate").is_none());
    assert!(harness.query_by_label("Einmessen").is_some());
    // Numbers follow: a decimal comma, and a space before the percent sign.
    assert!(find_painted(&harness, "Aktiv · 22,5\u{a0}ms").is_some());
    assert!(find_painted(&harness, "50\u{a0}%").is_some());
    assert!(find_painted(&harness, "PEGEL").is_some());
    // The settings are still open, in German as well.
    assert!(find_painted(&harness, "SPRACHE").is_some());
    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert!(harness.query_by_label("System (English)").is_none());

    // And back, now asked for in German.
    harness.get_by_label("Einstellungen").click();
    settle(&mut harness);
    harness.get_by_label("English").click();
    settle(&mut harness);
    assert_eq!(harness.state().config.language, Preference::En);
    assert!(harness.query_by_label("Calibrate").is_some());
    assert!(find_painted(&harness, "LEVELS").is_some());

    harness.get_by_label("System (English)").click();
    settle(&mut harness);
    assert_eq!(harness.state().config.language, Preference::System);
    assert_eq!(harness.state().texts.language(), Language::En);
}

#[test]
fn the_window_speaks_the_language_of_the_system_unless_one_is_set() {
    let language_on = |wanted: &[&str], config: Config| {
        let mut harness = harness(App::preview_on_system(config, wanted), false);
        settle(&mut harness);
        // What is on display is in it.
        let shown = ["Calibrate", "Einmessen"].map(|it| harness.query_by_label(it).is_some());
        (harness.state().texts.language(), shown)
    };
    let german = (Language::De, [false, true]);
    let english = (Language::En, [true, false]);
    assert_eq!(language_on(&["de-DE", "en"], Config::default()), german);
    assert_eq!(language_on(&["en-GB", "de"], Config::default()), english);
    assert_eq!(language_on(&["fr-FR"], Config::default()), english);
    assert_eq!(language_on(&["fr-FR", "de-CH"], Config::default()), german);
    assert_eq!(language_on(&["de-DE"], speaks(Language::En)), english);
    assert_eq!(language_on(&["en-US"], speaks(Language::De)), german);
}

#[test]
fn the_language_that_was_set_is_kept_with_the_configuration() {
    let path = std::env::temp_dir().join(format!(
        "{}-language-{}.toml",
        deinklang_engine::identity::ID,
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let mut harness = harness(
        App::preview_with_file(Config::default(), path.clone()),
        false,
    );
    settle(&mut harness);
    harness.get_by_label("Settings").click();
    settle(&mut harness);
    harness.get_by_label("Deutsch").click();
    settle(&mut harness);
    eframe::App::on_exit(harness.state_mut());
    assert_eq!(Config::load(&path).unwrap().language, Preference::De);
    // Nothing else was touched.
    assert_eq!(Config::load(&path).unwrap(), speaks(Language::De));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_window_without_a_way_to_the_sound_says_so_and_does_not_look_broken() {
    for language in Language::ALL {
        let unsupported = Status::Failed(deinklang_engine::Error::Unsupported.into());
        let app = App::preview(speaks(language), unsupported);
        let mut harness = harness(app, false);
        settle(&mut harness);
        let shows = |harness: &Harness<'_, App>, message: Message<'_>| {
            let words = said(harness, message);
            painted(harness).iter().any(|(text, _)| *text == words)
        };
        assert!(shows(&harness, Message::NoSoundYet));
        assert!(shows(&harness, Message::StatusNoSoundYet));
        // It does not look like a fault: nothing about it is red.
        let note = said(&harness, Message::NoSoundYet);
        assert_eq!(banner_around(&harness, &note), banner_in(theme::TEXT_DIM));
        let status = said(&harness, Message::StatusNoSoundYet);
        assert_eq!(dot_beside(&harness, &status), theme::TEXT_MUTED);
        // Nothing that speaks of a fault, and nothing to try in vain.
        assert!(!shows(&harness, Message::StatusFailed));
        assert!(!shows(&harness, Message::Reconnect));

        // What needs a microphone cannot be used.
        for message in [Message::Calibrate, Message::HearOriginal] {
            let label = said(&harness, message);
            let button = harness.get_by_label(&label);
            assert!(button.accesskit_node().is_disabled(), "{label}");
            button.click();
        }
        settle(&mut harness);
        assert!(harness.state().wizard.is_none() && !harness.state().bypass);
        // The settings can, and a problem with them is still a problem.
        harness
            .get_by_label(&said(&harness, Message::Expert))
            .click();
        settle(&mut harness);
        assert!(harness.state().config.expert);
        let error = ConfigError {
            path: "config.toml".into(),
            fault: Fault::System("disk full".into()),
        };
        let texts = harness.state().texts;
        let reason = explain::configuration(texts, &error);
        harness.state_mut().notice = Some(Notice::NotSaved(error));
        settle(&mut harness);
        assert!(shows(&harness, Message::NotSaved { reason: &reason }));
        assert!(!shows(&harness, Message::NoSoundYet));
        // And it looks like one, while the missing sound still does not.
        let fault = said(&harness, Message::NotSaved { reason: &reason });
        assert_eq!(banner_around(&harness, &fault), banner_in(theme::BAD));
        assert_eq!(dot_beside(&harness, &status), theme::TEXT_MUTED);
    }
}

#[test]
fn a_window_without_a_microphone_set_up_says_calmly_what_to_do_and_offers_nothing_in_vain() {
    for language in Language::ALL {
        let app = in_place(language, AudioState::NotAttached);
        let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
        settle(&mut harness);
        let card = SET_UP.map(|message| on_the_card(message, harness.state().texts));
        for words in &card {
            assert!(shows_whole(&harness, words), "{language:?}: {words}");
        }
        // The setup stops the sound for each slot it tries, and nobody is to
        // find that out in a call.
        let price = match language {
            Language::En => [
                "less than a minute",
                "few minutes",
                "more than once",
                "started again",
            ],
            Language::De => ["keine Minute", "paar Minuten", "mehrmals", "neu starten"],
        };
        let points = card.join(" ");
        assert!(price.iter().all(|words| points.contains(words)), "{points}");
        assert_eq!(layout_faults(&harness), [""; 0], "{language:?}");
        let status = said(&harness, Message::StatusNotSetUp);
        assert_eq!(dot_beside(&harness, &status), theme::TEXT_MUTED);
        for message in [Message::Calibrate, Message::HearOriginal] {
            let label = said(&harness, message);
            let button = harness.get_by_label(&label);
            assert!(button.accesskit_node().is_disabled(), "{label}");
            button.click();
        }
        settle(&mut harness);
        assert!(harness.state().wizard.is_none() && !harness.state().bypass);
        // Nothing that would work on a voice is there.
        let switch = said(&harness, Message::Expert);
        assert!(harness.query_by_label(&switch).is_none());
        // A problem with the settings is said as well, and the card stays.
        harness.state_mut().left_behind = true;
        settle(&mut harness);
        let left_behind = said(&harness, Message::LeftBehind);
        assert_eq!(banner_around(&harness, &left_behind), banner_in(theme::BAD));
        for words in &card {
            assert!(shows_whole(&harness, words), "{language:?}: {words}");
        }
        assert_eq!(layout_faults(&harness), [""; 0], "{language:?}");
        // Set up in the meantime, everything can be used.
        harness.state_mut().left_behind = false;
        harness.state().script().state = AudioState::Ready;
        harness.state().script().processed = Some(scarlett());
        settle(&mut harness);
        assert!(find_painted(&harness, &card[0]).is_none());
        assert!(find_painted(&harness, &scarlett().name).is_some());
        assert!(harness.query_by_label(&switch).is_some());
        let calibrate = said(&harness, Message::Calibrate);
        let button = harness.get_by_label(&calibrate);
        assert!(!button.accesskit_node().is_disabled());
    }
}

#[test]
fn the_microphone_the_button_goes_by_is_in_sight() {
    let microphones: Vec<InputDevice> = (1..=9)
        .map(|n| InputDevice {
            id: format!("{n}"),
            name: format!("Line {n}"),
        })
        .collect();
    let in_sight = |harness: &Harness<'_, App>, name: &str| {
        let all = all_painted(harness);
        let it = all.iter().find(|it| it.text == name).unwrap();
        it.visible().height() > 0.9 * it.rect.height()
    };
    for size in [WINDOW_SIZE, MIN_WINDOW_SIZE] {
        let app = with_the_last_as_default(Language::En, &microphones);
        let mut harness = sized_harness(app, false, size);
        wait(&mut harness, 1.0);
        assert!(in_sight(&harness, "Line 9"));
        assert!(!in_sight(&harness, "Line 1"));
        // It moves by itself, because Windows has another default.
        harness.state().script().default_input = Some("1".into());
        wait(&mut harness, 6.0);
        assert!(in_sight(&harness, "Line 1"));
        // Who looks for another one is not taken back to it.
        let list = find_painted(&harness, "Line 2").unwrap().center();
        harness.hover_at(list);
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -2000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        wait(&mut harness, 6.0);
        assert!(in_sight(&harness, "Line 9"));
    }
}

#[test]
fn what_is_open_in_the_window_closes_when_a_setup_begins_elsewhere() {
    let app = at_a_page(Language::En, AudioState::Ready, |_| ());
    let mut harness = with_settings_open(app);
    assert!(egui::Popup::is_any_open(&harness.ctx));
    harness.state().script().state = AudioState::SettingUp(SetupStage::Testing);
    wait(&mut harness, 1.0);
    assert!(!egui::Popup::is_any_open(&harness.ctx));
    assert_shows(&harness, Message::WorkingForeign);
}

/// Lets `seconds` go by in the window.
fn wait(harness: &mut Harness<'_, App>, seconds: f64) {
    harness.run_steps((seconds * 30.0).ceil() as usize);
}

/// Presses the button that says this, once it takes a press.
#[track_caller]
fn press(harness: &mut Harness<'_, App>, message: Message<'_>) {
    wait(harness, 0.7);
    let label = said(harness, message);
    harness.get_by_label(&label).click();
    harness.run_steps(2);
}

#[track_caller]
fn assert_shows(harness: &Harness<'_, App>, message: Message<'_>) {
    let words = said(harness, message);
    assert!(shows_whole(harness, &words), "{words}");
}

/// The helper goes on to `state`, and the audio side sees `audio`.
fn go_on(
    harness: &mut Harness<'_, App>,
    helper: &attach::Scripted,
    state: State,
    audio: AudioState,
) {
    helper.script().state = state;
    {
        let mut script = harness.state().script();
        script.processed = (audio != AudioState::NotAttached).then(scarlett);
        script.state = audio;
    }
    harness.run_steps(3);
}

#[test]
fn somebody_who_only_clicks_gets_from_the_first_start_to_the_calibration() {
    for language in Language::ALL {
        let (app, helper) = first_start(language, &[scarlett(), headset()]);
        let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
        settle(&mut harness);
        press(&mut harness, Message::SetUpStart);
        let job = attach::Job::Attach {
            microphone: Some(scarlett().id),
            consent: false,
        };
        assert_eq!(helper.script().begun, [job]);
        assert_shows(&harness, Message::StageAsking);

        // The state under the dialog goes through all kinds of things, and
        // the dialog stays, with nothing beside it that speaks of a fault.
        for (stage, audio) in [
            (
                SetupStage::Trying { n: 1, of: 4 },
                AudioState::SettingUp(SetupStage::Trying { n: 1, of: 4 }),
            ),
            (
                SetupStage::Testing,
                AudioState::Failed(ProcessorTrouble::SoundOff.into()),
            ),
            (SetupStage::Testing, AudioState::Connecting),
            (SetupStage::Testing, AudioState::Ready),
        ] {
            go_on(&mut harness, &helper, State::Working(stage), audio);
            assert_shows(&harness, Message::WorkingAttach);
            assert_shows(&harness, Message::WorkingOn);
            let trouble = said(&harness, Message::ProcessorSoundOffHere);
            assert!(find_painted(&harness, &trouble).is_none());
            // Neither a key nor a click beside it closes it.
            harness.key_press(Key::Escape);
            harness.run_steps(2);
            harness.drag_at(Pos2::new(5.0, 300.0));
            harness.drop_at(Pos2::new(5.0, 300.0));
            harness.run_steps(2);
            assert_shows(&harness, Message::WorkingAttach);
        }
        let over = State::Over(Outcome::FINISHED);
        go_on(&mut harness, &helper, over, AudioState::Ready);
        assert_shows(&harness, Message::NowLooking);
        wait(&mut harness, 2.5);
        assert_shows(
            &harness,
            Message::OverSetUp {
                microphone: &scarlett().name,
            },
        );
        assert_eq!(layout_faults(&harness), [""; 0], "{language:?}");
        press_on_top(&mut harness, Message::Calibrate);
        settle(&mut harness);
        assert!(harness.state().wizard.is_some());
        assert!(harness.state().page().is_none());
        assert_eq!(helper.script().begun.len(), 1);
    }
}

/// Like [`press`], where the window behind the dialog has a button that says
/// the same.
#[track_caller]
fn press_on_top(harness: &mut Harness<'_, App>, message: Message<'_>) {
    wait(harness, 0.7);
    let label = said(harness, message);
    let all = controls(harness);
    let on_top = |it: &&Control| it.on_top && it.name.as_deref() == Some(label.as_str());
    let place = all
        .iter()
        .find(on_top)
        .expect("no such button")
        .place
        .center();
    harness.hover_at(place);
    harness.step();
    harness.drag_at(place);
    harness.drop_at(place);
    harness.run_steps(2);
}

/// The name of what the keyboard is on.
fn focused(harness: &Harness<'_, App>) -> Option<String> {
    let all = harness.query_all(egui_kittest::kittest::By::new());
    let mut focused = all.filter(|node| node.accesskit_node().is_focused());
    focused.find_map(|node| node.accesskit_node().label())
}

#[track_caller]
fn walk_to(harness: &mut Harness<'_, App>, label: &str) {
    let there = (0..30).any(|_| {
        let there = focused(harness).as_deref() == Some(label);
        if !there {
            harness.key_press(Key::Tab);
            harness.run_steps(2);
        }
        there
    });
    assert!(there, "the keyboard does not get to {label}");
}

/// How many rings there are around the control of that name, which show that the
/// keyboard is on it.
fn rings(harness: &Harness<'_, App>, label: &str) -> usize {
    let button = harness.get_by_label(label).rect();
    let shapes = harness.output().shapes.iter();
    let ring = |shape: &Shape| match shape {
        Shape::Rect(it) => it.fill == Color32::TRANSPARENT && it.rect == button.expand(2.5),
        _ => false,
    };
    shapes.filter(|clipped| ring(&clipped.shape)).count()
}

#[test]
fn the_keyboard_alone_sets_a_microphone_up_and_begins_on_the_way_out() {
    let (app, helper) = first_start(Language::En, &[scarlett(), headset()]);
    let mut harness = harness(app, false);
    settle(&mut harness);
    // The second microphone, by its name without what it is on.
    walk_to(&mut harness, "Headset Microphone");
    harness.key_press(Key::Space);
    harness.run_steps(2);
    let start = said(&harness, Message::SetUpStart);
    walk_to(&mut harness, &start);
    wait(&mut harness, 0.7);
    harness.key_press(Key::Enter);
    harness.run_steps(2);
    let job = attach::Job::Attach {
        microphone: Some(headset().id),
        consent: false,
    };
    assert_eq!(helper.script().begun, [job]);

    // Wherever something is asked or offered, the first thing the keyboard is
    // on does nothing.
    let over = State::Over(Outcome::NothingLoaded { consent: false });
    go_on(&mut harness, &helper, over, AudioState::NotAttached);
    let close = said(&harness, Message::Close);
    assert_eq!(focused(&harness).as_deref(), Some(close.as_str()));
    // And it is seen where it is: there is a ring around that, and no other.
    assert_eq!(rings(&harness, &close), 1);
    wait(&mut harness, 3.0);
    assert_eq!(focused(&harness).as_deref(), Some(close.as_str()));
    harness.key_press(Key::Tab);
    harness.run_steps(2);
    let unsigned = said(&harness, Message::UnsignedEffects);
    assert_eq!(focused(&harness).as_deref(), Some(unsigned.as_str()));
    assert_eq!(
        (rings(&harness, &close), rings(&harness, &unsigned)),
        (0, 1)
    );
    harness.key_press(Key::Enter);
    harness.run_steps(3);
    assert_shows(&harness, Message::UnsignedTitle);
    let cancel = said(&harness, Message::Cancel);
    assert_eq!(focused(&harness).as_deref(), Some(cancel.as_str()));
    wait(&mut harness, 0.7);
    harness.key_press(Key::Escape);
    harness.run_steps(2);
    assert!(harness.state().page().is_none());
    assert_eq!(helper.script().begun.len(), 1);
}

/// Presses and lets go of the mouse at the edge of the window, beside a dialog.
fn click_beside(harness: &mut Harness<'_, App>) {
    let edge = Pos2::new(5.0, 300.0);
    harness.hover_at(edge);
    harness.step();
    harness.drag_at(edge);
    harness.step();
    harness.drop_at(edge);
    harness.run_steps(2);
}

#[test]
fn a_click_that_brings_the_window_to_the_front_does_not_put_the_result_away() {
    // While it is still looked what is there, and after that.
    for waited in [1.0, 5.0] {
        let app = at_a_page(Language::En, AudioState::NotAttached, |bench| {
            bench.begin(Errand::SetUp);
            let nothing = Outcome::NothingLoaded { consent: false };
            bench.end(nothing, AudioState::NotAttached);
            bench.pass(waited - 0.1);
        });
        let mut harness = harness(app, false);
        harness.run_steps(2);
        wait(&mut harness, 0.7);
        click_beside(&mut harness);
        assert_shows(&harness, Message::OverNotSetUp);
        harness.key_press(Key::Escape);
        harness.run_steps(2);
        assert!(harness.state().page().is_none());
    }
}

#[test]
fn a_click_beside_the_calibration_does_not_throw_away_what_was_measured() {
    let phases = [
        Phase::Intro,
        Phase::Speech,
        Phase::Finished(Ok(report(Hints::default()))),
        Phase::Finished(Err(calibration::Error::NoSpeech)),
    ];
    for phase in phases {
        let mut harness = started();
        let mut wizard = Wizard::new();
        wizard.show(phase.clone(), 0.5);
        harness.state_mut().wizard = Some(wizard);
        settle(&mut harness);
        click_beside(&mut harness);
        let there = harness.state().wizard.as_ref().map(|it| it.phase().clone());
        assert_eq!(there, Some(phase));
        harness.key_press(Key::Escape);
        settle(&mut harness);
        assert!(harness.state().wizard.is_none());
    }
    // And it can still be applied.
    let mut harness = started();
    let mut wizard = Wizard::new();
    wizard.finish_with(Ok(report(Hints::default())));
    harness.state_mut().wizard = Some(wizard);
    settle(&mut harness);
    click_beside(&mut harness);
    let apply = said(&harness, Message::Apply);
    harness.get_by_label(&apply).click();
    settle(&mut harness);
    let applied = &harness.state().config.calibration;
    assert_eq!(applied.input_gain_db, 9.4);
}

#[test]
fn what_a_press_brings_up_is_drawn_at_once() {
    let mut app = in_place(Language::En, AudioState::Ready);
    let ctx = egui::Context::default();
    let (tell, asked) = std::sync::mpsc::channel();
    ctx.set_request_repaint_callback(move |request| _ = tell.send(request.delay));
    app.press(&ctx, Press::Remove);
    assert!(app.page().is_some());
    assert_eq!(asked.try_recv(), Ok(Duration::ZERO));
}

#[test]
fn the_warning_on_the_card_has_air_above_it() {
    for language in Language::ALL {
        let (app, helper) = first_start(language, &[scarlett()]);
        helper.script().warning = Some(Warning::BlocksUnsigned);
        let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
        settle(&mut harness);
        let place = |message| find_painted(&harness, &said(&harness, message)).unwrap();
        let above = place(Message::SetUpAbout { name: NAME });
        let warning = place(Message::SetUpBlocksUnsigned { name: NAME });
        // The box is nine points larger than its words.
        let air = warning.top() - 9.0 - above.bottom();
        assert!(air >= 18.0, "{air}");
    }
}

#[test]
fn what_is_set_up_is_removed_from_behind_the_gear_after_a_question() {
    for language in Language::ALL {
        let app = in_place(language, AudioState::Ready);
        let mut harness = with_settings_open(app);
        press(&mut harness, Message::RemoveFromMicrophone);
        harness.run_steps(3);
        assert_shows(
            &harness,
            Message::AskRemoveTitle {
                name: NAME,
                microphone: &scarlett().name,
            },
        );
        assert_eq!(layout_faults(&harness), [""; 0], "{language:?}");
        press(&mut harness, Message::Remove);
        assert_shows(&harness, Message::WorkingRemove);
        // The status says the same, whatever the state is.
        let words = said(&harness, Message::WorkingRemove);
        let all = painted(&harness);
        assert_eq!(all.iter().filter(|(text, _)| *text == words).count(), 2);
        assert!(harness.state().setting_up.as_ref().unwrap().is_at_work());
        assert!(harness.state().removal().is_none());
    }
    // Nothing is there to be removed, or it is not known how.
    for app in [
        in_place(Language::En, AudioState::NotAttached),
        in_place(
            Language::En,
            AudioState::Failed(ProcessorTrouble::SoundOff.into()),
        ),
        App::preview(speaks(Language::En), Status::Running),
        App::preview_in_place(
            speaks(Language::En),
            AudioState::Ready,
            Some(scarlett()),
            Reach::Every,
        ),
    ] {
        let harness = with_settings_open(app);
        let remove = said(&harness, Message::RemoveFromMicrophone);
        assert!(harness.query_by_label(&remove).is_none());
    }
}

#[test]
fn the_banner_that_names_a_trouble_has_the_button_that_helps() {
    for language in Language::ALL {
        for (name, trouble) in explain::processor_troubles() {
            let state = AudioState::Failed(trouble.into());
            let app = in_place(language, state.clone());
            let remedy = app.setting_up.as_ref().unwrap().offer(&state).remedy;
            let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
            settle(&mut harness);
            assert_eq!(layout_faults(&harness), [""; 0], "{language:?} {name}");
            let Some(remedy) = remedy else {
                continue;
            };
            press(&mut harness, crate::attach::label_of(remedy));
            let page = harness.state().page().map(|view| view.title);
            let place = harness.state().guide.is_some();
            match remedy {
                Remedy::Repair => {
                    let title = Message::AskRepairTitle { name: NAME };
                    assert_eq!(page, Some(said(&harness, title)));
                }
                Remedy::Update => {
                    let title = Message::AskUpdateTitle { name: NAME };
                    assert_eq!(page, Some(said(&harness, title)));
                }
                Remedy::StartSound => {
                    assert_eq!(page, Some(said(&harness, Message::WorkingSound)));
                }
                Remedy::Choose => {
                    assert_eq!(page, Some(said(&harness, Message::AskMoveTitle)));
                }
                _ => assert!(page.is_none() && place, "{name}"),
            }
        }
    }
}

#[test]
fn below_the_buttons_a_dialog_has_its_margin_however_many_there_are() {
    let unsigned = Outcome::NothingLoaded { consent: true };
    let cases = [
        (Errand::Remove, AudioState::Ready, Outcome::FINISHED, 1),
        (Errand::SetUp, AudioState::NotAttached, Outcome::WentBack, 2),
        (Errand::SetUp, AudioState::NotAttached, unsigned, 3),
    ];
    for (errand, before, outcome, count) in cases {
        let app = at_a_page(Language::En, before, |bench| {
            bench.begin(errand);
            bench.end(outcome, AudioState::NotAttached);
            bench.pass(10.0);
        });
        let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
        settle(&mut harness);
        let buttons = harness.state().page().unwrap().buttons;
        assert_eq!(buttons.len(), count, "{outcome:?}");
        // It lies on top of everything else that has this colour.
        let of_a_panel = |shape: &Shape| match shape {
            Shape::Rect(it) if it.fill == theme::PANEL => Some(it.rect),
            _ => None,
        };
        let dialog = shapes(&harness).into_iter().rev().find_map(of_a_panel);
        let dialog = dialog.unwrap();
        for button in &buttons {
            let bottom = harness.get_by_label(&button.label).rect().bottom();
            let below = dialog.bottom() - bottom;
            assert!((below - 26.0).abs() <= 1.0, "{count} buttons: {below}");
        }
    }
}

#[test]
fn a_place_that_was_not_shown_is_said_on_the_banner_and_in_the_dialog() {
    let mut app = in_place(
        Language::En,
        AudioState::Failed(ProcessorTrouble::AccessDenied.into()),
    );
    app.guide = Some(Guide::new(|_, not_shown| not_shown()));
    let mut harness = harness(app, false);
    settle(&mut harness);
    press(&mut harness, Message::OpenPrivacySettings);
    harness.run_steps(2);
    assert_shows(&harness, Message::PrivacySettingsNotShown);
    // A click has read it, and what is behind it shows again.
    let words = said(&harness, Message::PrivacySettingsNotShown);
    let banner = find_painted(&harness, &words).unwrap().left_center();
    harness.drag_at(banner);
    harness.drop_at(banner);
    settle(&mut harness);
    assert!(find_painted(&harness, &words).is_none());
    assert_shows(&harness, Message::OpenPrivacySettings);

    // The dialog lies on top of the banner.
    let mut app = at_a_page(Language::En, AudioState::NotAttached, |bench| {
        bench.begin(Errand::SetUp);
        bench.end(Outcome::ShutsOut, AudioState::NotAttached);
        bench.pass(10.0);
    });
    app.guide = Some(Guide::new(|_, not_shown| not_shown()));
    let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
    settle(&mut harness);
    press(&mut harness, Message::OpenSetupFolder);
    harness.run_steps(2);
    let all = painted(&harness);
    let folder = said(&harness, Message::SetupFolderNotShown { folder: "setup" });
    assert_eq!(all.iter().filter(|(text, _)| *text == folder).count(), 2);
    assert_eq!(layout_faults(&harness), [""; 0]);
}

#[test]
fn from_the_repair_of_what_does_not_run_the_sound_settings_are_a_click_away() {
    let off = (
        ProcessorTrouble::SwitchedOff,
        Message::AskRepairSwitchesOn { name: NAME },
    );
    let not_running = (
        ProcessorTrouble::NotRunning,
        Message::AskOtherEntry { name: NAME },
    );
    let cases = [off, not_running];
    for (language, (trouble, about)) in Language::ALL
        .into_iter()
        .flat_map(|language| cases.clone().map(|case| (language, case)))
    {
        let mut app = in_place(language, AudioState::Failed(trouble.into()));
        // With a refusal the page has the most to say.
        app.guide = Some(Guide::new(|_, not_shown| not_shown()));
        let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
        settle(&mut harness);
        press(&mut harness, Message::Repair);
        settle(&mut harness);
        press(&mut harness, Message::OpenSoundSettings);
        harness.run_steps(2);
        assert_shows(&harness, Message::SoundSettingsNotShown);
        // The repair is still there to be chosen, and was not begun.
        assert_shows(&harness, about);
        assert!(!harness.state().setting_up.as_ref().unwrap().is_at_work());
        assert_eq!(layout_faults(&harness), [""; 0], "{language:?}");
    }
}

#[test]
fn the_log_of_the_window_is_shown_where_the_reason_is() {
    let app = at_a_page(Language::En, AudioState::NotAttached, |bench| {
        bench.begin(Errand::SetUp);
        bench.end(Outcome::PlaceRefused, AudioState::NotAttached);
        bench.pass(10.0);
    });
    let mut harness = harness(app, false);
    settle(&mut harness);
    press(&mut harness, Message::OpenLogFolder);
    assert!(harness.state().logs.as_ref().unwrap().not_shown());
}

#[test]
fn a_window_that_is_in_front_does_not_ask_for_attention() {
    for (in_front, wanted) in [(true, 0), (false, 1)] {
        let app = at_a_page(Language::En, AudioState::NotAttached, |bench| {
            bench.begin(Errand::SetUp);
        });
        let mut harness = harness(app, false);
        let root = egui::ViewportId::ROOT;
        let input = harness.input_mut();
        input.viewports.entry(root).or_default().focused = Some(in_front);
        settle(&mut harness);
        // The helper of the page is not at hand, so another one takes over.
        let mut bench = Bench::first();
        bench.begin(Errand::SetUp);
        bench.script().state = State::Over(Outcome::Failed);
        harness.state_mut().setting_up = Some(bench.it);
        harness.step();
        let output = harness.output().viewport_output.get(&root).unwrap();
        let asks = |it: &&egui::ViewportCommand| {
            matches!(it, egui::ViewportCommand::RequestUserAttention(_))
        };
        assert_eq!(output.commands.iter().filter(asks).count(), wanted);
    }
}

#[test]
fn a_window_that_nobody_looks_at_asks_for_attention_when_a_job_is_over() {
    let attention = |commands: &[egui::ViewportCommand]| {
        let asks = |it: &&egui::ViewportCommand| {
            matches!(it, egui::ViewportCommand::RequestUserAttention(_))
        };
        commands.iter().filter(asks).count()
    };
    let app = in_place(Language::En, AudioState::NotAttached);
    let ctx = egui::Context::default();
    let mut app = app;
    let mut bench = Bench::first();
    bench.now = 0.0;
    bench.begin(Errand::SetUp);
    let helper = bench.helper.clone();
    app.setting_up = Some(bench.it);
    app.clock = Box::new(|| 5.0);
    assert_eq!(attention(&unseen(&mut app, &ctx, covered())), 0);
    // It is looked after without being drawn, and at least every second.
    assert!(app.setting_up.as_ref().unwrap().is_at_work());
    helper.script().state = State::Over(Outcome::Failed);
    assert_eq!(attention(&unseen(&mut app, &ctx, covered())), 1);
    assert!(app.page().is_some());
    assert_eq!(attention(&unseen(&mut app, &ctx, covered())), 0);
}

#[test]
fn a_screen_reader_is_offered_nothing_behind_a_dialog() {
    let card = at_a_page(Language::En, AudioState::NotAttached, |bench| {
        bench.begin(Errand::SetUp);
        bench.end(Outcome::Declined, AudioState::NotAttached);
    });
    let question = at_a_page(Language::En, AudioState::Ready, |bench| {
        bench.press(Press::Remove);
    });
    let mut calibration = in_place(Language::En, AudioState::Ready);
    calibration.wizard = Some(Wizard::new());
    for app in [card, question, calibration] {
        let mut harness = harness(app, false);
        settle(&mut harness);
        let usable = |harness: &Harness<'_, App>, wanted: bool| {
            let all = controls(harness).into_iter();
            let of_the_layer = all.filter(|it| it.on_top == wanted);
            of_the_layer.filter(|it| it.usable).count()
        };
        assert!(usable(&harness, true) > 0);
        assert_eq!(usable(&harness, false), 0);
        // And everything is back once the dialog is gone.
        wait(&mut harness, 0.7);
        harness.key_press(Key::Escape);
        settle(&mut harness);
        assert!(usable(&harness, false) > 0);
    }
}

#[test]
fn a_setup_at_work_does_not_keep_the_window_drawing_at_full_rate() {
    let app = at_a_page(Language::En, AudioState::NotAttached, |bench| {
        bench.begin(Errand::SetUp);
        bench.script().state = State::Working(SetupStage::Testing);
        bench.state = AudioState::SettingUp(SetupStage::Testing);
    });
    let mut harness = harness(app, false);
    settle(&mut harness);
    let next = next_frame(&harness);
    assert!(next >= Duration::from_millis(200), "{next:?}");
    assert!(next <= Duration::from_millis(250), "{next:?}");
}

#[test]
fn calibrate_and_the_original_are_not_offered_where_nothing_can_be_measured() {
    let faulted = || AudioState::Failed(ProcessorTrouble::Faulted.into());
    for (state, usable) in [
        (AudioState::Ready, true),
        (AudioState::Running, true),
        (faulted(), true),
        (AudioState::Connecting, false),
        (AudioState::NotAttached, false),
        (AudioState::SettingUp(SetupStage::Testing), false),
        (
            AudioState::Failed(ProcessorTrouble::Incomplete.into()),
            false,
        ),
        (AudioState::Failed(ProcessorTrouble::SoundOff.into()), false),
    ] {
        let app = in_place(Language::En, state.clone());
        let mut harness = harness(app, false);
        settle(&mut harness);
        assert_eq!(!harness.state().without_microphone(), usable, "{state:?}");
    }
    // One that others record from has a signal of its own.
    let app = App::preview(Config::default(), Status::Connecting);
    assert!(!app.without_microphone());
}

#[test]
fn a_job_of_the_window_ends_its_calibration() {
    let state = AudioState::Failed(ProcessorTrouble::SoundOff.into());
    let mut app = in_place(Language::En, state);
    app.wizard = Some(Wizard::new());
    let start = Press::Remedy(Remedy::StartSound);
    app.press(&egui::Context::default(), start);
    assert!(app.setting_up.as_ref().unwrap().is_at_work());
    assert!(app.wizard.is_none());
}

#[test]
fn a_calibration_gives_way_to_a_setup_that_begins_elsewhere() {
    let mut harness = harness(in_place(Language::En, AudioState::Ready), false);
    settle(&mut harness);
    harness.state_mut().wizard = Some(Wizard::new());
    settle(&mut harness);
    harness.state().script().state = AudioState::SettingUp(SetupStage::Testing);
    harness.run_steps(3);
    assert!(harness.state().wizard.is_none());
    assert_shows(&harness, Message::WorkingForeign);
    harness.state().script().state = AudioState::Ready;
    harness.run_steps(3);
    assert!(harness.state().page().is_none());
}

#[test]
fn without_an_attacher_nothing_speaks_of_setting_up() {
    let mut app = App::preview(Config::default(), Status::NotAttached);
    app.press(&egui::Context::default(), Press::SetUp);
    app.press(&egui::Context::default(), Press::Remove);
    assert!(app.page().is_none() && app.removal().is_none());
    // Where the window cannot repair, the sentence names the command.
    let trouble = ProcessorTrouble::Incomplete;
    let state = AudioState::Failed(trouble.clone().into());
    let microphone = Some(scarlett());
    let app = App::preview_in_place(speaks(Language::En), state, microphone, Reach::Every);
    let mut harness = harness(app, false);
    settle(&mut harness);
    let words = explain::processor(harness.state().texts, &trouble, None);
    assert!(shows_whole(&harness, &words));
    let repair = said(&harness, Message::Repair);
    assert!(harness.query_by_label(&repair).is_none());
}

#[test]
fn a_microphone_that_is_plugged_in_appears_by_itself() {
    let (app, _) = first_start(Language::En, &[]);
    let mut harness = harness(app, false);
    settle(&mut harness);
    assert_shows(&harness, Message::SetUpNoMicrophone);
    let start = said(&harness, Message::SetUpStart);
    assert!(harness.get_by_label(&start).accesskit_node().is_disabled());
    let guide = Guide::new(|place, not_shown| {
        assert_eq!(*place, Place::SoundSettings);
        not_shown();
    });
    harness.state_mut().guide = Some(guide);
    press(&mut harness, Message::OpenSoundSettings);
    harness.run_steps(2);
    assert_shows(&harness, Message::SoundSettingsNotShown);
    {
        let mut script = harness.state().script();
        script.inputs = Some(vec![scarlett()]);
        script.default_input = Some(scarlett().id);
    }
    // Nobody moves the mouse meanwhile.
    assert!(next_frame(&harness) <= Duration::from_secs(2));
    wait(&mut harness, 2.2);
    assert!(find_painted(&harness, "Scarlett 2i2 USB").is_some());
    assert!(!harness.get_by_label(&start).accesskit_node().is_disabled());
}

#[test]
fn another_microphone_that_is_plugged_in_appears_on_the_page_by_itself() {
    let app = at_a_page_among(&[scarlett()], Language::En, AudioState::Ready, |bench| {
        bench.press(Press::Remedy(Remedy::Choose));
    });
    let mut harness = harness(app, false);
    settle(&mut harness);
    assert_shows(&harness, Message::MoveNoOther);
    let start = said(&harness, Message::SetUpStart);
    assert!(harness.get_by_label(&start).accesskit_node().is_disabled());
    harness.state().script().inputs = Some(vec![scarlett(), built_in()]);
    // Nobody moves the mouse meanwhile.
    assert!(next_frame(&harness) <= Duration::from_secs(2));
    wait(&mut harness, 2.2);
    assert!(find_painted(&harness, "Mikrofonarray").is_some());
    // It is there to be picked, and is not picked by itself.
    assert!(harness.get_by_label(&start).accesskit_node().is_disabled());
    harness.get_by_label("Mikrofonarray").click();
    harness.run_steps(2);
    assert!(!harness.get_by_label(&start).accesskit_node().is_disabled());
}

#[test]
fn the_name_in_the_top_bar_opens_the_choice_in_every_state_that_allows_it() {
    use ProcessorTrouble::{Newer, OtherUser, SoundOff, Unreadable};
    let troubles = explain::processor_troubles().into_iter();
    let states = troubles.map(|(_, trouble)| {
        // Whatever is not one of these is on a microphone and can leave it.
        let stays = matches!(trouble, Newer | OtherUser | SoundOff | Unreadable(_));
        (AudioState::Failed(trouble.into()), !stays)
    });
    let others = [
        (AudioState::Ready, true),
        (AudioState::Running, true),
        (AudioState::Connecting, false),
        (AudioState::NotAttached, false),
        (AudioState::SettingUp(SetupStage::Testing), false),
        (
            AudioState::Failed(deinklang_engine::Error::AlreadyRunning.into()),
            false,
        ),
    ];
    for (state, opens) in states.chain(others) {
        let mut harness = harness(in_place(Language::En, state.clone()), false);
        settle(&mut harness);
        let microphone = said(&harness, Message::Microphone);
        let before = harness.state().page().map(|view| view.title);
        let field = harness.get_by_label(&microphone);
        let role = field.accesskit_node().role();
        assert_eq!(role == egui::Role::Button, opens, "{state:?}");
        assert!(opens || field.accesskit_node().is_read_only(), "{state:?}");
        field.click();
        harness.run_steps(3);
        let after = harness.state().page().map(|view| view.title);
        let wanted = opens.then(|| said(&harness, Message::AskMoveTitle));
        assert_eq!(after, wanted.or(before), "{state:?}");
    }
    // While a setup of this window works, whatever the state says meanwhile.
    let app = at_a_page(Language::En, AudioState::Ready, |bench| {
        bench.begin(Errand::Remove);
    });
    let mut harness = harness(app, false);
    settle(&mut harness);
    let microphone = said(&harness, Message::Microphone);
    let field = harness.get_by_label(&microphone);
    assert!(field.accesskit_node().is_read_only());
    field.click();
    harness.run_steps(3);
    assert_shows(&harness, Message::WorkingRemove);
}

/// The job that puts the effect on `microphone`.
fn attach_to(microphone: &InputDevice) -> attach::Job {
    attach::Job::Attach {
        microphone: Some(microphone.id.clone()),
        consent: false,
    }
}

#[test]
fn somebody_who_only_clicks_gets_from_a_microphone_that_is_gone_to_another() {
    for language in Language::ALL {
        let gone = AudioState::Failed(ProcessorTrouble::MicrophoneGone.into());
        let (app, helper) = in_place_with_helper(language, gone);
        let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
        settle(&mut harness);
        press(&mut harness, Message::Microphone);
        assert_shows(&harness, Message::AskMoveTitle);
        // What is picked is seen to be it, and the button waits for that.
        press(&mut harness, Message::SetUpStart);
        assert!(helper.script().begun.is_empty());
        harness.get_by_label("Headset Microphone").click();
        harness.run_steps(2);
        let tile = harness.get_by_label("Headset Microphone");
        let chosen = tile.accesskit_node().toggled();
        assert_eq!(chosen, Some(egui::accesskit::Toggled::True));
        press(&mut harness, Message::SetUpStart);
        assert_eq!(helper.script().begun, [attach_to(&headset())]);

        helper.script().state = State::Over(Outcome::FINISHED);
        {
            let mut script = harness.state().script();
            script.processed = Some(headset());
            script.state = AudioState::Ready;
        }
        wait(&mut harness, 2.5);
        let microphone = &headset().name;
        assert_shows(&harness, Message::OverSetUp { microphone });
        assert_shows(&harness, Message::OverMovedCall { microphone });
        assert_eq!(layout_faults(&harness), [""; 0], "{language:?}");
        press_on_top(&mut harness, Message::Calibrate);
        settle(&mut harness);
        assert!(harness.state().wizard.is_some());
    }
}

#[test]
fn the_keyboard_alone_moves_the_effect_to_another_microphone() {
    let (app, helper) = in_place_with_helper(Language::En, AudioState::Ready);
    let mut harness = harness(app, false);
    settle(&mut harness);
    let microphone = said(&harness, Message::Microphone);
    walk_to(&mut harness, &microphone);
    assert_eq!(rings(&harness, &microphone), 1);
    harness.key_press(Key::Enter);
    harness.run_steps(3);
    assert_shows(&harness, Message::AskMoveTitle);
    let cancel = said(&harness, Message::Cancel);
    assert_eq!(focused(&harness).as_deref(), Some(cancel.as_str()));
    walk_to(&mut harness, "Mikrofonarray");
    harness.key_press(Key::Space);
    harness.run_steps(2);
    let start = said(&harness, Message::SetUpStart);
    walk_to(&mut harness, &start);
    wait(&mut harness, 0.7);
    harness.key_press(Key::Enter);
    harness.run_steps(2);
    assert_eq!(helper.script().begun, [attach_to(&built_in())]);
}

#[test]
fn a_list_that_is_opened_again_begins_at_the_top() {
    let many: Vec<InputDevice> = (1..=9)
        .map(|n| InputDevice {
            id: format!("{n}"),
            name: format!("Line {n}"),
        })
        .collect();
    let app = at_a_page_among(&many, Language::En, AudioState::Ready, |bench| {
        bench.press(Press::Remedy(Remedy::Choose));
        bench.press(Press::Pick("9".into()));
    });
    let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
    wait(&mut harness, 1.0);
    let in_sight = |harness: &Harness<'_, App>, name: &str| {
        let all = all_painted(harness);
        all.iter().any(|it| it.text == name && it.is_visible())
    };
    // Three are, and the picked one is among them.
    assert!(in_sight(&harness, "Line 9") && in_sight(&harness, "Line 7"));
    assert!(!in_sight(&harness, "Line 6") && !in_sight(&harness, "Line 1"));
    press(&mut harness, Message::Cancel);
    press(&mut harness, Message::Microphone);
    wait(&mut harness, 1.0);
    assert!(in_sight(&harness, "Line 1") && !in_sight(&harness, "Line 9"));
}

#[test]
fn no_text_promises_that_everything_is_as_before() {
    for language in Language::ALL {
        for (name, app) in views_of_setting_up(language) {
            let Some(view) = app.page() else { continue };
            for line in view.lines {
                let text = format!("{line:?}").to_lowercase();
                for promise in ["as before", "as it was", "wie vorher", "wie zuvor"] {
                    assert!(!text.contains(promise), "{name}: {text}");
                }
            }
        }
    }
}

#[test]
fn what_is_wrong_with_a_microphone_processed_in_place_fits_the_smallest_window() {
    for language in Language::ALL {
        for (name, trouble) in explain::processor_troubles() {
            let state = AudioState::Failed(trouble.clone().into());
            let app = in_place(language, state);
            let mut harness = sized_harness(app, false, MIN_WINDOW_SIZE);
            settle(&mut harness);
            let texts = harness.state().texts;
            let words = explain::processor_here(texts, &trouble, Some(&scarlett()));
            // Not shortened, and red.
            assert!(shows_whole(&harness, &words), "{language:?}: {words}");
            assert_eq!(banner_around(&harness, &words), banner_in(theme::BAD));
            // Opening the microphone again would change nothing.
            let reconnect = said(&harness, Message::Reconnect);
            assert!(harness.query_by_label(&reconnect).is_none(), "{name}");
            // A click neither puts it away nor what is waiting behind it.
            harness.state_mut().left_behind = true;
            let banner = find_painted(&harness, &words).unwrap();
            harness.drag_at(banner.left_center() + vec2(5.0, 0.0));
            harness.drop_at(banner.left_center() + vec2(5.0, 0.0));
            settle(&mut harness);
            assert!(shows_whole(&harness, &words), "{language:?}, {name}");
            assert!(harness.state().left_behind);
        }
    }
}

#[test]
fn a_microphone_that_is_ready_shows_a_ring_and_its_levels() {
    let mut harness = harness(in_place(Language::En, AudioState::Ready), false);
    animate(&mut harness, 10, &SPEECH);
    let status = said(&harness, Message::StatusReady);
    // Hollow, so that it is told from the one of a running microphone
    // without its colour.
    assert_eq!(dot_beside(&harness, &status), Color32::TRANSPARENT);
    // The window listens itself, so there is a level, and it moves.
    assert!(harness.state().meters.input.hold > SILENCE_DB);
    assert!(next_frame(&harness) <= Duration::from_millis(33));
}

#[test]
fn nothing_is_explained_on_the_status_of_a_virtual_microphone_that_nobody_records_from() {
    for status in [Status::Ready, Status::NotAttached] {
        let app = App::preview(Config::default(), status.clone());
        let mut harness = harness(app, false);
        settle(&mut harness);
        assert_eq!(harness.state().status(), status);
        assert_eq!(harness.state().status_hint(), None);
    }
}

#[test]
fn a_setup_at_work_is_said_in_the_status_and_is_no_error() {
    let status = Status::SettingUp(SetupStage::Testing);
    let mut harness = harness(App::preview(Config::default(), status.clone()), false);
    settle(&mut harness);
    assert_eq!(harness.state().status(), status);
    let words = said(&harness, Message::StatusSettingUp);
    let all = painted(&harness);
    assert!(all.iter().any(|(text, _)| *text == words), "{all:?}");
}

#[test]
fn the_hint_on_the_status_says_who_gets_the_processed_voice_and_what_to_do() {
    let with = |state, reach, original| {
        let microphone = Some(scarlett());
        let mut app = App::preview_in_place(speaks(Language::En), state, microphone, reach);
        app.set_bypass(original);
        let mut harness = harness(app, false);
        settle(&mut harness);
        point_at_the_status(&mut harness);
        settle(&mut harness);
        let all = painted(&harness);
        let hint = all.iter().find(|(text, _)| text.contains("Keep this"));
        hint.expect("no hint").0.clone()
    };
    let hint = |state, reach| with(state, reach, false);
    let keep = "Keep this microphone selected in your voice chat; you do not need another one \
                there.";
    let delay = "The number is the delay the processing adds; it depends on which stages of the \
                 chain are switched on.";
    let every = "“Mikrofon (Scarlett 2i2 USB)” is processed for every program.";
    assert_eq!(
        hint(AudioState::Running, Reach::Every),
        format!("{every}\n{keep}\n{delay}")
    );
    let some = "“Mikrofon (Scarlett 2i2 USB)” is processed, but some programs ask Windows for \
                the untouched signal and may get it unprocessed. Chrome, Edge and programs \
                built on them can be among them.";
    assert_eq!(
        hint(AudioState::Running, Reach::NotEvery),
        format!("{some}\n{keep}\n{delay}")
    );

    // Before anybody records there is no number to explain.
    let set_up = "“Mikrofon (Scarlett 2i2 USB)” is set up. No other program is recording \
                  right now.";
    let soon = "As soon as one does, your voice is processed.";
    assert_eq!(
        hint(AudioState::Ready, Reach::Every),
        format!("{set_up}\n{soon}\n{keep}")
    );
    let but = "Some programs ask Windows for the untouched signal, though, and may get it \
               unprocessed. Chrome, Edge and programs built on them can be among them.";
    assert_eq!(
        hint(AudioState::Ready, Reach::NotEvery),
        format!("{set_up}\n{soon} {but}\n{keep}")
    );

    // While the original is on nobody gets it processed, and the hint does
    // not say otherwise.
    for reach in [Reach::Every, Reach::NotEvery] {
        assert_eq!(
            with(AudioState::Running, reach, true),
            format!(
                "The original is on: other programs get “Mikrofon (Scarlett 2i2 USB)” \
                 unprocessed until you switch it off.\n{keep}\n{delay}"
            )
        );
        assert_eq!(
            with(AudioState::Ready, reach, true),
            format!(
                "{set_up}\nThe original is on: one that does gets your voice unprocessed \
                 until you switch it off.\n{keep}"
            )
        );
    }
}

#[test]
fn a_microphone_that_is_processed_in_place_is_named_and_not_chosen() {
    // Nothing is there that could put the effect on another one.
    let (state, microphone) = (AudioState::Running, Some(scarlett()));
    let app = App::preview_in_place(speaks(Language::En), state, microphone, Reach::Every);
    let mut harness = harness(app, false);
    settle(&mut harness);
    // What the configuration says about an input means nothing here.
    harness.state_mut().config.input = Some("alsa_input.gone".into());
    harness.state().script().inputs = Some(vec![scarlett(), headset()]);
    settle(&mut harness);
    let shown = |harness: &Harness<'_, App>, name: &str| find_painted(harness, name);
    let name = shown(&harness, &scarlett().name).unwrap();
    assert!(shown(&harness, "alsa_input.gone").is_none());
    harness.drag_at(name.center());
    harness.drop_at(name.center());
    settle(&mut harness);
    assert!(shown(&harness, "HyperX").is_none());
    // For whoever does not see it, it says what it is.
    let microphone = said(&harness, Message::Microphone);
    let node = harness.get_by_label(&microphone);
    assert_eq!(node.accesskit_node().value(), Some(scarlett().name));
    assert!(node.accesskit_node().is_read_only());
}

#[test]
fn a_failure_reads_the_same_reason_in_the_words_of_each_language() {
    let shown = |language: Language, error: deinklang_engine::Error| {
        let app = App::preview(speaks(language), Status::Failed(error.into()));
        let mut harness = harness(app, false);
        settle(&mut harness);
        let prefix = said(&harness, Message::NoSound { reason: "" });
        painted(&harness)
            .into_iter()
            .find(|(text, _)| text.starts_with(&prefix))
            .map(|(text, _)| text)
    };
    let another = deinklang_engine::Error::AlreadyRunning;
    assert_eq!(
        shown(Language::En, another.clone()).as_deref(),
        Some("No sound: another instance of Deinklang is already running")
    );
    assert_eq!(
        shown(Language::De, another).as_deref(),
        Some("Kein Ton: es läuft schon eine andere Instanz von Deinklang")
    );
    // What the audio system said stands next to our words, as it said it.
    let refused = deinklang_engine::Error::Backend("PipeWire: connection refused".into());
    assert_eq!(
        shown(Language::De, refused).as_deref(),
        Some("Kein Ton: PipeWire: connection refused")
    );
}

/// The window on a line to a service, as the program makes it, with the
/// service on a thread and its sound system scripted.
mod with_a_service {
    use std::io::Write;
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Mutex};

    use deinklang_service::audio::Scripted;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use deinklang_engine::identity::ID;
    use deinklang_service::client::{Order, Patience, Remote, establish, nobody};
    use deinklang_service::host::memory::{self, Memory};
    use deinklang_service::host::{Dialer, Host, Launcher, Listener, Stream};
    use deinklang_service::proto::{AudioState, Request, Role, Welcome};
    use deinklang_service::wire::{self, FromClient, FromService, Lines, Next, Refusal, Refused};

    use eframe::egui::pos2;

    use super::*;
    use crate::cli::testing::{PATIENCE, Serving, eventually, unheard};
    use crate::cli::{self, ServiceStart};
    use crate::line;

    fn english() -> Texts {
        Texts::new(Language::En)
    }

    /// A window on the service of `host`, which read `config` from its
    /// file. `launcher` starts a service if none is running.
    fn window_on(
        host: &Memory,
        launcher: Option<Box<dyn Launcher>>,
        config: Config,
    ) -> Harness<'static, App> {
        window_with(host, launcher, config, None, None)
    }

    /// The same, which read `config` from `file` without having been
    /// told to, and was started with `--input`.
    fn window_with(
        host: &Memory,
        launcher: Option<Box<dyn Launcher>>,
        config: Config,
        file: Option<&Path>,
        input: Option<&str>,
    ) -> Harness<'static, App> {
        let hello = line::hello(Role::Window);
        // Whatever is waited for is waited for: how long a busy machine
        // takes is not what these tests are about.
        let patience = Patience {
            appear: PATIENCE,
            welcome: PATIENCE,
            farewell: PATIENCE,
            quit: PATIENCE,
            silence: PATIENCE,
            ..Patience::default()
        };
        let link = Remote::new(host.clone(), launcher, hello, None, patience, nobody());
        // Nothing plays this script: the audio side is the service's.
        let input = input.map(str::to_owned);
        let file = file.map(|file| file.display().to_string());
        harness(
            App::on_line(Box::new(link), config, file, input, unheard()),
            false,
        )
    }

    /// Draws frames until `look` finds what the test waits for. What it
    /// looks at is the window as the last frame drew it: the window goes
    /// by one state of its line per frame.
    #[track_caller]
    fn frames_until<T>(
        harness: &mut Harness<'_, App>,
        what: &str,
        mut look: impl FnMut(&App) -> Option<T>,
    ) -> T {
        eventually(what, || {
            harness.step();
            look(harness.state())
        })
    }

    /// The services a launcher has started, and what each was ordered
    /// as.
    #[derive(Clone, Default)]
    struct Started {
        services: Arc<Mutex<Vec<Serving>>>,
        asked: Arc<Mutex<Vec<Order>>>,
    }

    impl Started {
        fn count(&self) -> usize {
            self.services.lock().unwrap().len()
        }

        fn audio(&self, index: usize) -> Scripted {
            self.services.lock().unwrap()[index].audio.clone()
        }

        /// Ends the services and waits until they have: only then is all
        /// written. To drop this does not do it, because the launcher of
        /// a window has it as well, on the thread that looks after the
        /// window's line, and that thread goes in its own time.
        fn end(self) {
            let services = std::mem::take(&mut *self.services.lock().unwrap());
            drop(services);
        }
    }

    /// Starts services on `host` the way the program starts itself. With
    /// a `gate`, the first one waits until the test lets it go.
    fn launching(
        host: &Memory,
        started: &Started,
        gate: Option<Receiver<()>>,
    ) -> Box<dyn Launcher> {
        let (host, started) = (host.clone(), started.clone());
        let gate = Mutex::new(gate);
        Box::new(memory::launcher(move |order| {
            if let Some(gate) = gate.lock().unwrap().take() {
                let _ = gate.recv();
            }
            started.asked.lock().unwrap().push(order.clone());
            let serving = match &order.config_file {
                Some(file) => keeping(&host, Path::new(file), order.lifetime),
                None => Serving::start(&host, english(), order.lifetime),
            };
            started.services.lock().unwrap().push(serving);
            Ok(memory::on_thread(|| {}))
        }))
    }

    /// A service on `host` that keeps `file`, started the way the program
    /// starts: with what it finds in the file.
    fn keeping(host: &Memory, file: &Path, lifetime: Lifetime) -> Serving {
        let start = ServiceStart {
            config: Config::load(file).unwrap(),
            path: Some(file.to_owned()),
            lifetime,
        };
        Serving::start_from(host, english(), start, AudioState::Running)
    }

    /// Starts services on `host` that keep `file`, whatever is ordered:
    /// as the program does for a window that was told to use that file.
    fn launching_on(host: &Memory, started: &Started, file: &Path) -> Box<dyn Launcher> {
        let (host, started, file) = (host.clone(), started.clone(), file.to_owned());
        Box::new(memory::launcher(move |order| {
            started.asked.lock().unwrap().push(order.clone());
            let serving = keeping(&host, &file, order.lifetime);
            started.services.lock().unwrap().push(serving);
            Ok(memory::on_thread(|| {}))
        }))
    }

    /// Ends the service on `host` the way `deinklang quit` does, and
    /// waits until `window` says that it was ended.
    #[track_caller]
    fn end_the_service(host: &Memory, window: &mut Harness<'_, App>) {
        let mut out = Vec::new();
        cli::quit(english(), host, &mut out).unwrap();
        assert_eq!(out, b"The service has ended.\n");
        frames_until(window, "the window to say so", |app| {
            (app.status() == Status::Offline(Outage::Ended)).then_some(())
        });
    }

    /// Presses the button that asks for the line again, and waits for
    /// a line.
    #[track_caller]
    fn reconnect(window: &mut Harness<'_, App>) {
        let reconnect = said(window, Message::Reconnect);
        window.get_by_label(&reconnect).click();
        frames_until(window, "the line to the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
    }

    /// A configuration file of a test's own, holding `warmth` and nothing
    /// else of note.
    fn file_with(name: &str, warmth: f32) -> PathBuf {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{ID}-window-{}-{count}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        warmer(warmth).save(&path).unwrap();
        path
    }

    fn warmer(warmth: f32) -> Config {
        let mut config = Config::default();
        config.macros.warmth = warmth;
        config
    }

    fn warmth_in(file: &Path) -> f32 {
        Config::load(file).unwrap().macros.warmth
    }

    /// Uses whatever the window offers outside `spared`: a click and a
    /// pull at every spot of a grid that no control slips through.
    fn use_everything(window: &mut Harness<'_, App>, spared: Rect) {
        let size = window.ctx.content_rect();
        let step = 22.0;
        let mut y = size.top() + step / 2.0;
        while y < size.bottom() {
            let mut x = size.left() + step / 2.0;
            while x < size.right() {
                let at = pos2(x, y);
                if !spared.expand(step).contains(at) {
                    window.hover_at(at);
                    window.drag_at(at);
                    window.drop_at(at);
                    window.step();
                    window.drag_at(at);
                    window.step();
                    window.hover_at(at + vec2(9.0, -31.0));
                    window.step();
                    window.drop_at(at + vec2(9.0, -31.0));
                    window.step();
                }
                x += step;
            }
            y += step;
        }
        window.remove_cursor();
        window.step();
    }

    /// What of a window a user can set.
    fn set_in(window: &Harness<'_, App>) -> (Config, bool, bool) {
        let app = window.state();
        (app.config.clone(), app.bypass, app.wizard.is_some())
    }

    /// Closes the window: what it had to say about that.
    fn closed(window: &mut Harness<'_, App>) -> String {
        let mut said = Vec::new();
        window.state_mut().leave(&mut said);
        String::from_utf8(said).unwrap()
    }

    fn windows_of(host: &Memory) -> String {
        let mut out = Vec::new();
        cli::status(english(), host, &mut out).unwrap();
        let said = String::from_utf8(out).unwrap();
        said.lines().nth(1).unwrap().to_owned()
    }

    #[test]
    fn a_window_without_a_line_says_why_and_offers_nothing_that_could_not_take_effect() {
        let ended = App::preview(Config::default(), Status::Offline(Outage::Ended));
        let mut window = harness(ended, false);
        window.run_steps(3);
        let reason = said(&window, Message::ServiceEnded);
        let problem = said(&window, Message::NoConnection { reason: &reason });
        assert!(find_painted(&window, &problem).is_some());
        // Nothing is on its way: the status says that something is wrong.
        assert!(find_painted(&window, &said(&window, Message::StatusFailed)).is_some());

        // Trying again changes nothing while nothing has changed.
        let reconnect = said(&window, Message::Reconnect);
        window.get_by_label(&reconnect).click();
        window.run_steps(3);
        assert_eq!(window.state().status(), Status::Offline(Outage::Ended));

        // Nothing can be set: there is nobody to take it, and nobody
        // who would keep it. Not with the pointer anywhere in the window,
        // the button of the banner aside, ...
        let before = set_in(&window);
        let button = window.get_by_label(&reconnect).rect();
        use_everything(&mut window, button);
        assert_eq!(set_in(&window), before);
        // ... and not by name, as a screen reader would.
        for name in [Message::HearOriginal, Message::Calibrate] {
            let name = said(&window, name);
            window.get_by_label(&name).click();
            window.run_steps(3);
        }
        let expert = said(&window, Message::Expert);
        window.get_by_label(&expert).click();
        window.run_steps(3);
        assert_eq!(set_in(&window), before);
        // A measurement cannot be started either, whoever tries.
        window.state_mut().wizard = Some(Wizard::new());
        window.state_mut().start_calibration();
        window.run_steps(2);
        assert!(window.state().wizard.is_none());
        // So nothing is lost when the window goes, and it has nothing to
        // say about it.
        assert_eq!(closed(&mut window), "");

        // The same pointer in a window with a line sets a lot: it is not
        // for want of trying that nothing happened above.
        let mut usable = started();
        let before = set_in(&usable);
        use_everything(&mut usable, Rect::NOTHING);
        assert_ne!(set_in(&usable).0, before.0);
    }

    #[test]
    fn windows_show_and_change_the_state_of_a_service_that_outlives_them() {
        let host = Memory::new();
        let mut theirs = Config::default();
        theirs.macros.warmth = 0.6;
        let start = ServiceStart {
            config: theirs.clone(),
            path: None,
            lifetime: Lifetime::Stays,
        };
        let serving = Serving::start_from(&host, english(), start, AudioState::Running);

        // What the window read from the file is older than what the
        // service has: the service knows best.
        let mut first = window_on(&host, None, Config::default());
        frames_until(&mut first, "the line to the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        assert_eq!(first.state().config, theirs);
        // So it does with the name of its microphone.
        let name = Scripted::MICROPHONE.into();
        assert_eq!(first.state().delivery, Delivery::Virtual { name });

        // What is set in the window reaches the chain of the service.
        first.state_mut().config.macros.warmth = 0.1;
        let wanted = first.state().config.effective_settings();
        frames_until(&mut first, "the change to arrive", |_| {
            (serving.audio.script().settings == wanted).then_some(())
        });

        // A second window shows the same, and what is done in it shows
        // in the first.
        let mut second = window_on(&host, None, Config::default());
        frames_until(&mut second, "the second window", |app| {
            (app.config.macros.warmth == 0.1).then_some(())
        });
        assert_eq!(windows_of(&host), "Windows: 2");
        second.state_mut().set_bypass(true);
        second.state_mut().config.macros.air = 0.9;
        frames_until(&mut first, "the first window to follow", |app| {
            second.step();
            (app.bypass && app.config.macros.air == 0.9).then_some(())
        });
        assert_eq!(first.state().config, second.state().config);

        // The windows are closed. The service goes on, with the
        // microphone and with what was set. Only the original ends with
        // the last window: other programs get the processed voice.
        for mut window in [first, second] {
            window.state_mut().config.macros.presence = 0.7;
            eframe::App::on_exit(window.state_mut());
        }
        eventually("the service to see them go", || {
            (windows_of(&host) == "Windows: 0").then_some(())
        });
        assert!(!serving.audio.script().bypass);
        // Also what the last frame of a window changed. A window that
        // is started with a microphone to use has the service switch to
        // it, and leaves the rest as it finds it.
        let asked_for = Some("usb-mic".to_owned());
        let mut later = window_with(&host, None, Config::default(), None, Some("usb-mic"));
        frames_until(&mut later, "a later window", |_| {
            (serving.audio.script().starts.last() == Some(&asked_for)).then_some(())
        });
        let found = &later.state().config;
        assert_eq!((found.macros.air, found.macros.presence), (0.9, 0.7));
        assert_eq!(found.input, asked_for);
        assert!(!later.state().bypass);
    }

    #[test]
    fn a_window_starts_a_service_for_itself_and_gets_another_when_that_one_dies() {
        let host = Memory::new();
        let started = Started::default();
        let (go, gate) = channel();
        let launcher = launching(&host, &started, Some(gate));
        let mut window = window_on(&host, Some(launcher), Config::default());

        // While the service is on its way, the window says so.
        window.step();
        assert_eq!(window.state().status(), Status::Connecting);
        let connecting = said(&window, Message::StatusConnecting);
        assert!(find_painted(&window, &connecting).is_some());
        go.send(()).unwrap();
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        let its_own = Order::lasting(Lifetime::WithWindows);
        assert_eq!(*started.asked.lock().unwrap(), [its_own]);

        // The user sets things, and is in the middle of a measurement.
        window.state_mut().config.macros.warmth = 0.8;
        window.state_mut().set_bypass(true);
        window.state_mut().wizard = Some(Wizard::new());
        let wanted = window.state().config.effective_settings();
        frames_until(&mut window, "the service to hear of it", |_| {
            let script = started.audio(0);
            let script = script.script();
            (script.settings == wanted && script.bypass).then_some(())
        });

        // The service dies. The next one is there without the user doing
        // anything, and is told what the one before knew.
        host.kill();
        frames_until(&mut window, "the next service", |app| {
            let script = (started.count() == 2).then(|| started.audio(1))?;
            let script = script.script();
            let told = script.settings == wanted && script.bypass;
            (told && app.status() == Status::Running).then_some(())
        });
        let app = window.state();
        assert_eq!(app.config.macros.warmth, 0.8);
        assert!(app.bypass);
        // The measurement went with the service that ran it.
        assert!(app.wizard.is_none());
        let reconnect = said(&window, Message::Reconnect);
        assert!(window.query_by_label(&reconnect).is_none());

        // It dies again at once. What is wrong would be wrong again:
        // the window says so and leaves the next step to the user.
        host.kill();
        let status = frames_until(&mut window, "the window to say so", |app| {
            Some(app.status()).filter(|status| matches!(status, Status::Offline(_)))
        });
        assert_eq!(status, Status::Offline(Outage::Lost));
        let reason = said(&window, Message::ServiceLost);
        let problem = said(&window, Message::NoConnection { reason: &reason });
        assert!(find_painted(&window, &problem).is_some());
        assert!(find_painted(&window, &said(&window, Message::StatusFailed)).is_some());
        assert_eq!(started.count(), 2);

        // The controls are not offered meanwhile. What was set in the
        // moment the line went down, before the window could know, is
        // kept for when there is a line again.
        window.state_mut().config.macros.air = 0.9;
        window.step();
        let wanted = window.state().config.effective_settings();
        window.get_by_label(&reconnect).click();
        frames_until(&mut window, "the service that was asked for", |app| {
            let script = (started.count() == 3).then(|| started.audio(2))?;
            let script = script.script();
            let told = script.settings == wanted && script.bypass;
            (told && app.status() == Status::Running).then_some(())
        });
        assert!(window.query_by_label(&reconnect).is_none());
    }

    #[test]
    fn a_window_notices_a_service_that_hangs_also_while_its_microphone_has_failed() {
        let host = Memory::new();
        let gone = deinklang_engine::Error::Backend("gone".into());
        let failed = AudioState::Failed(gone.clone().into());
        let service = Serving::start_with(&host, english(), Lifetime::Stays, None, failed);
        let patience = Patience {
            welcome: PATIENCE,
            silence: Duration::from_millis(500),
            ..Patience::default()
        };
        let hello = line::hello(Role::Window);
        let link = Remote::new(host.clone(), None, hello, None, patience, nobody());
        let app = App::on_line(Box::new(link), Config::default(), None, None, unheard());
        let mut window = harness(app, false);
        frames_until(&mut window, "the failure", |app| {
            (app.status() == Status::Failed(gone.clone().into())).then_some(())
        });
        // The service gets stuck where it looks after its microphone.
        let stuck = service.audio.clone();
        let stuck = stuck.script();
        frames_until(&mut window, "the window to say so", |app| {
            (app.status() == Status::Offline(Outage::Silent)).then_some(())
        });
        drop(stuck);
    }

    /// What the service on `host` tells a command that looks in: asked
    /// after everything a window that has gone had said was taken in.
    fn looked_in(host: &Memory) -> Welcome {
        looked_in_on(host, 0)
    }

    /// The same, asked while `windows` of them are connected.
    fn looked_in_on(host: &Memory, windows: u32) -> Welcome {
        let counted = format!("Windows: {windows}");
        eventually("the service to count its windows", || {
            (windows_of(host) == counted).then_some(())
        });
        let tool = line::hello(Role::Tool);
        let order = Order::lasting(Lifetime::Stays);
        let patience = Patience::default();
        let (_line, welcome) = establish(host, None, &tool, &order, &patience, &nobody()).unwrap();
        welcome
    }

    #[test]
    fn a_window_never_hands_the_settings_of_one_file_to_a_service_that_keeps_another() {
        // A service that the user started on a file of its own, and a
        // window that was told no file and has read the usual one.
        let podcast = file_with("podcast.toml", 0.91);
        let usual = file_with("config.toml", 0.11);
        let host = Memory::new();
        let first = keeping(&host, &podcast, Lifetime::Stays);
        // Whatever the window orders, the next service keeps the usual
        // file: as if somebody else had started it, or as the program
        // did when a window did not say which file it was on.
        let next = Started::default();
        let launcher = {
            let (host, next, usual) = (host.clone(), next.clone(), usual.clone());
            memory::launcher(move |order| {
                let serving = keeping(&host, &usual, order.lifetime);
                next.services.lock().unwrap().push(serving);
                Ok(memory::on_thread(|| {}))
            })
        };
        let read = Config::load(&usual).unwrap();
        let mut window = window_with(&host, Some(Box::new(launcher)), read, Some(&usual), None);
        // The service knows best what is in its file.
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        assert_eq!(window.state().config, warmer(0.91));
        window.state_mut().set_bypass(true);
        frames_until(&mut window, "the service to hear of it", |_| {
            first.audio.script().bypass.then_some(())
        });

        // That service dies, and the next one is there without the user
        // doing anything. It has read another file, and nobody has told
        // it anything: the window shows what it has, and tells it
        // nothing, however long it is given to.
        host.kill();
        frames_until(
            &mut window,
            "the window to show what the next service has",
            |app| (app.config == warmer(0.11)).then_some(()),
        );
        assert_eq!(next.count(), 1);
        assert_eq!(window.state().status(), Status::Running);
        assert!(!window.state().bypass);
        window.run_steps(5);
        assert_eq!(closed(&mut window), "");
        let welcome = looked_in(&host);
        assert!(welcome.service.untouched);
        assert_eq!(*welcome.config, warmer(0.11));
        assert!(!welcome.status.bypass);
        // When all is over and written, each file holds what it held.
        drop(first);
        next.end();
        assert_eq!(warmth_in(&usual), 0.11);
        assert_eq!(warmth_in(&podcast), 0.91);
        for file in [usual, podcast] {
            std::fs::remove_file(file).unwrap();
        }
    }

    #[test]
    fn the_service_a_window_starts_in_place_of_another_keeps_the_file_of_that_one() {
        let podcast = file_with("podcast.toml", 0.91);
        let usual = file_with("config.toml", 0.11);
        let host = Memory::new();
        let first = keeping(&host, &podcast, Lifetime::Stays);
        let started = Started::default();
        let launcher = launching(&host, &started, None);
        let read = Config::load(&usual).unwrap();
        let mut window = window_with(&host, Some(launcher), read, Some(&usual), None);
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        // Something the service is told and has not written when it dies.
        host.lose_what_is_written();
        window.state_mut().config.macros.air = 0.7;
        let wanted = window.state().config.clone();
        frames_until(&mut window, "the service to hear of it", |_| {
            (first.audio.script().settings == wanted.effective_settings()).then_some(())
        });

        // The next one is started to go on as the first did, on the
        // file of the first, and is handed what the window shows: it
        // has only what was in the file.
        host.kill();
        frames_until(&mut window, "the next service", |_| {
            let script = (started.count() == 1).then(|| started.audio(0))?;
            (script.script().settings == wanted.effective_settings()).then_some(())
        });
        let order = Order {
            lifetime: Lifetime::Stays,
            config_file: Some(podcast.display().to_string()),
        };
        assert_eq!(*started.asked.lock().unwrap(), [order]);
        assert_eq!(window.state().config, wanted);
        assert_eq!(closed(&mut window), "");
        assert_eq!(*looked_in(&host).config, wanted);
        // The usual file is none of this window's business.
        drop(first);
        started.end();
        assert_eq!(Config::load(&podcast).unwrap(), wanted);
        assert_eq!(Config::load(&usual).unwrap(), warmer(0.11));
        for file in [usual, podcast] {
            std::fs::remove_file(file).unwrap();
        }
    }

    #[test]
    fn a_window_that_comes_back_to_a_service_on_another_file_takes_what_that_one_has() {
        let podcast = file_with("podcast.toml", 0.91);
        let other = file_with("other.toml", 0.33);
        let host = Memory::new();
        let first = keeping(&host, &podcast, Lifetime::Stays);
        let read = Config::load(&podcast).unwrap();
        let mut window = window_with(&host, None, read, Some(&podcast), None);
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });

        // The user ends the service, and starts one on another file.
        end_the_service(&host, &mut window);
        // The one thing that was set in the window as the line went
        // down, before it could know.
        window.state_mut().config.macros.air = 0.9;
        let second = keeping(&host, &other, Lifetime::Stays);
        reconnect(&mut window);

        // The window shows what that service has and nothing else. What
        // was set in it was set in the settings of the other file, and
        // does not reach this one: the window says so, until the user
        // has seen it.
        assert_eq!(window.state().config, warmer(0.33));
        let dropped = said(&window, Message::LeftBehind);
        let banner = find_painted(&window, &dropped).unwrap();
        window.run_steps(5);
        assert!(looked_in_on(&host, 1).service.untouched);
        window.drag_at(banner.left_center() + vec2(5.0, 0.0));
        window.drop_at(banner.left_center() + vec2(5.0, 0.0));
        window.run_steps(3);
        assert!(find_painted(&window, &dropped).is_none());
        // It has been said, and is not said again when the window goes.
        assert_eq!(closed(&mut window), "");
        let welcome = looked_in(&host);
        assert!(welcome.service.untouched);
        assert_eq!(*welcome.config, warmer(0.33));
        drop((first, second));
        assert_eq!(Config::load(&other).unwrap(), warmer(0.33));
        assert_eq!(Config::load(&podcast).unwrap(), warmer(0.91));
        for file in [other, podcast] {
            std::fs::remove_file(file).unwrap();
        }
    }

    #[test]
    fn after_an_orderly_end_a_window_takes_what_is_in_the_file_by_then() {
        let file = file_with("config.toml", 0.5);
        let host = Memory::new();
        let first = keeping(&host, &file, Lifetime::Stays);
        let read = Config::load(&file).unwrap();
        let mut window = window_with(&host, None, read, Some(&file), None);
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });

        // The user ends the service, edits the file by hand and starts
        // a service again. The window has been open all the while.
        end_the_service(&host, &mut window);
        assert_eq!(first.ended().0, Ok(()));
        warmer(0.2).save(&file).unwrap();
        // The one thing that was set in the window as the line went
        // down, before it could know.
        window.state_mut().config.macros.air = 0.9;
        let second = keeping(&host, &file, Lifetime::Stays);
        reconnect(&mut window);

        // The window shows what is in the file now. Of what it showed
        // before, it adds what nobody had been told, and nothing else:
        // the service that ended had written all it knew.
        let mut wanted = warmer(0.2);
        wanted.macros.air = 0.9;
        assert_eq!(window.state().config, wanted);
        frames_until(&mut window, "the service to hear of it", |_| {
            (second.audio.script().settings == wanted.effective_settings()).then_some(())
        });
        assert_eq!(closed(&mut window), "");
        assert_eq!(*looked_in(&host).config, wanted);
        drop(second);
        assert_eq!(Config::load(&file).unwrap(), wanted);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_window_does_not_undo_what_another_window_set_in_the_same_file_meanwhile() {
        let file = file_with("config.toml", 0.5);
        let host = Memory::new();
        let first = keeping(&host, &file, Lifetime::Stays);
        let started = Started::default();
        let launcher = launching(&host, &started, None);
        let read = Config::load(&file).unwrap();
        let mut window = window_with(&host, Some(launcher), read, Some(&file), None);
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        end_the_service(&host, &mut window);
        assert_eq!(first.ended().0, Ok(()));

        // Another window starts a service for itself on the same file.
        // Something is set in it, it is closed, and its service ends.
        let theirs = Started::default();
        let launcher = launching_on(&host, &theirs, &file);
        let read = Config::load(&file).unwrap();
        let mut other = window_with(&host, Some(launcher), read, Some(&file), None);
        frames_until(&mut other, "a service for the other window", |app| {
            (app.status() == Status::Running).then_some(())
        });
        other.state_mut().config.macros.warmth = 0.9;
        let wanted = warmer(0.9).effective_settings();
        frames_until(&mut other, "its service to hear of it", |_| {
            (theirs.audio(0).script().settings == wanted).then_some(())
        });
        assert_eq!(closed(&mut other), "");
        let mut out = Vec::new();
        cli::quit(english(), &host, &mut out).unwrap();
        let service = theirs.services.lock().unwrap().pop().unwrap();
        assert_eq!(service.ended().0, Ok(()));
        assert_eq!(warmth_in(&file), 0.9);

        // The first window has shown the old settings all the while.
        // Told to try again, it starts the next service on that file,
        // and shows what is in it now: it knows nothing newer.
        assert_eq!(window.state().config, warmer(0.5));
        reconnect(&mut window);
        let on_the_file = Order {
            lifetime: Lifetime::Stays,
            config_file: Some(file.display().to_string()),
        };
        assert_eq!(*started.asked.lock().unwrap(), [on_the_file]);
        assert_eq!(window.state().config, warmer(0.9));
        window.run_steps(5);
        assert_eq!(closed(&mut window), "");
        let welcome = looked_in(&host);
        assert!(welcome.service.untouched);
        assert_eq!(*welcome.config, warmer(0.9));
        started.end();
        assert_eq!(warmth_in(&file), 0.9);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_line_that_the_user_asked_for_after_a_crash_brings_what_the_service_has() {
        let file = file_with("config.toml", 0.5);
        let host = Memory::new();
        let first = keeping(&host, &file, Lifetime::Stays);
        let started = Started::default();
        let launcher = launching(&host, &started, None);
        let read = Config::load(&file).unwrap();
        let mut window = window_with(&host, Some(launcher), read, Some(&file), None);
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        window.state_mut().config.macros.warmth = 0.8;
        window.state_mut().set_bypass(true);
        let wanted = warmer(0.8).effective_settings();
        frames_until(&mut window, "the service to hear of it", |_| {
            let script = first.audio.script();
            (script.settings == wanted && script.bypass).then_some(())
        });

        // The service dies. The next one comes by itself, and is handed
        // what the window shows: the window may be the only one to know.
        // That the original is passed on is in no file, so the next one
        // has it from the window and from nowhere else.
        host.kill();
        frames_until(&mut window, "the next service to be told", |_| {
            let script = (started.count() == 1).then(|| started.audio(0))?;
            let script = script.script();
            (script.settings == wanted && script.bypass).then_some(())
        });
        // That one dies as well, and the window leaves it at that.
        host.kill();
        frames_until(&mut window, "the window to say so", |app| {
            (app.status() == Status::Offline(Outage::Lost)).then_some(())
        });
        // Both are gone for good. Later, the file is another: somebody
        // has edited it, or set something on another service.
        drop(first);
        started.services.lock().unwrap().clear();
        warmer(0.2).save(&file).unwrap();

        // Asked for by the user, whenever that is, a line brings what
        // the service has: what the window shows is from before.
        reconnect(&mut window);
        assert_eq!(started.count(), 1);
        assert_eq!(window.state().config, warmer(0.2));
        assert!(!window.state().bypass);
        window.run_steps(5);
        assert_eq!(closed(&mut window), "");
        let welcome = looked_in(&host);
        assert!(welcome.service.untouched);
        assert_eq!(*welcome.config, warmer(0.2));
        started.end();
        assert_eq!(warmth_in(&file), 0.2);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_window_that_was_covered_during_a_crash_does_not_undo_what_was_set_in_another_since() {
        let file = file_with("config.toml", 0.5);
        let host = Memory::new();
        let first = keeping(&host, &file, Lifetime::Stays);
        let started = Started::default();
        let read = Config::load(&file).unwrap();
        // One window starts the next service, and the other waits for it.
        // It is not started before both have lost the one they were on.
        let (noticed, gate) = channel();
        let launcher = launching(&host, &started, Some(gate));
        let mut shown = window_with(&host, Some(launcher), read.clone(), Some(&file), None);
        let waits = {
            let host = host.clone();
            memory::launcher(move |_| {
                let _ = noticed.send(());
                let host = host.clone();
                Ok(memory::on_thread(move || {
                    eventually("somebody else's service", || host.dial().ok().map(drop));
                }))
            })
        };
        let mut hidden = window_with(&host, Some(Box::new(waits)), read, Some(&file), None);
        for window in [&mut shown, &mut hidden] {
            frames_until(window, "the service", |app| {
                (app.status() == Status::Running).then_some(())
            });
        }
        // From here on one of them is covered: frames of the other go by,
        // and no frame of this one.
        let both_until = |shown: &mut Harness<'_, App>,
                          hidden: &mut Harness<'_, App>,
                          wanted: &Config| {
            eventually("both windows to show it, on a service", || {
                shown.step();
                let ctx = hidden.ctx.clone();
                unseen(hidden.state_mut(), &ctx, covered());
                let shows = |app: &App| app.status() == Status::Running && app.config == *wanted;
                (shows(shown.state()) && shows(hidden.state())).then_some(())
            });
        };
        // Something is set that the service has not written yet when it
        // dies.
        host.lose_what_is_written();
        shown.state_mut().config.macros.air = 0.7;
        let mut wanted = shown.state().config.clone();
        both_until(&mut shown, &mut hidden, &wanted);
        host.kill();
        frames_until(&mut shown, "the next service to have it", |app| {
            let script = (started.count() == 1).then(|| started.audio(0))?;
            let has = script.script().settings == wanted.effective_settings();
            (has && app.status() == Status::Running).then_some(())
        });
        eventually("the covered window to come to that service", || {
            let ctx = hidden.ctx.clone();
            unseen(hidden.state_mut(), &ctx, covered());
            (windows_of(&host) == "Windows: 2" && hidden.state().status() == Status::Running)
                .then_some(())
        });

        // Later something else is set in the window that can be seen.
        shown.state_mut().config.macros.warmth = 0.9;
        wanted.macros.warmth = 0.9;
        both_until(&mut shown, &mut hidden, &wanted);
        // The other one is uncovered, and has nothing older to say.
        hidden.run_steps(5);
        assert_eq!(hidden.state().config, wanted);
        assert_eq!(closed(&mut hidden), "");
        assert_eq!(*looked_in_on(&host, 1).config, wanted);
        shown.run_steps(5);
        assert_eq!(shown.state().config, wanted);
        assert_eq!(closed(&mut shown), "");
        assert_eq!(*looked_in(&host).config, wanted);
        drop(first);
        started.end();
        assert_eq!(Config::load(&file).unwrap(), wanted);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn what_a_service_could_not_write_is_handed_to_the_next_one_on_that_file() {
        // Whether the service could write the file at its end after
        // all, or not even then.
        for written_at_the_end in [false, true] {
            // A file where the directory of the configuration should be.
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            let count = COUNT.fetch_add(1, Ordering::Relaxed);
            let name = format!("{ID}-window-{}-blocker-{count}", std::process::id());
            let blocker = std::env::temp_dir().join(name);
            std::fs::write(&blocker, "").unwrap();
            let file = blocker.join("config.toml");
            let host = Memory::new();
            // The service has started before the directory was lost.
            let (kept, state) = (Some(file.clone()), AudioState::Running);
            let first = Serving::start_with(&host, english(), Lifetime::Stays, kept, state);
            let mut window = window_with(&host, None, Config::default(), Some(&file), None);
            frames_until(&mut window, "the service", |app| {
                (app.status() == Status::Running).then_some(())
            });
            window.state_mut().config.macros.warmth = 0.7;
            frames_until(&mut window, "the message about saving", |app| {
                app.notice.is_some().then_some(())
            });

            if written_at_the_end {
                std::fs::remove_file(&blocker).unwrap();
            }
            end_the_service(&host, &mut window);
            assert_eq!(first.ended().0, Ok(()));
            if written_at_the_end {
                // The file has what the service was told. Later it has
                // something else: somebody has edited it.
                assert_eq!(warmth_in(&file), 0.7);
                warmer(0.2).save(&file).unwrap();
            } else {
                // Nothing is written anywhere. The way is clear only
                // now, for the next service.
                std::fs::remove_file(&blocker).unwrap();
                assert!(!file.exists());
            }
            let second = keeping(&host, &file, Lifetime::Stays);
            reconnect(&mut window);

            // What the window shows is all there is of what was set, if
            // the service never said that it had written it: then the
            // next one is handed all of it. If it did say so, the file
            // counts, as after any orderly end.
            let wanted = warmer(if written_at_the_end { 0.2 } else { 0.7 });
            assert_eq!(window.state().config, wanted, "{written_at_the_end}");
            frames_until(&mut window, "the service to have it", |_| {
                (second.audio.script().settings == wanted.effective_settings()).then_some(())
            });
            assert_eq!(closed(&mut window), "");
            let welcome = looked_in(&host);
            assert_eq!(welcome.service.untouched, written_at_the_end);
            assert_eq!(*welcome.config, wanted);
            drop(second);
            assert_eq!(Config::load(&file).unwrap(), wanted);
            std::fs::remove_dir_all(&blocker).unwrap();
        }
    }

    #[test]
    fn what_a_service_without_a_file_was_told_is_handed_to_the_next_one_without_a_file() {
        let host = Memory::new();
        let first = Serving::start(&host, english(), Lifetime::Stays);
        let mut window = window_on(&host, None, Config::default());
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        window.state_mut().config.macros.warmth = 0.7;
        window.state_mut().set_bypass(true);
        let wanted = warmer(0.7);
        frames_until(&mut window, "the service to hear of it", |_| {
            let script = first.audio.script();
            (script.settings == wanted.effective_settings() && script.bypass).then_some(())
        });

        // It ends in order, and has nowhere to write what it was told:
        // what the window shows is all there is of it. The next one
        // keeps no file either, so nothing newer can be anywhere.
        end_the_service(&host, &mut window);
        assert_eq!(first.ended().0, Ok(()));
        let second = Serving::start(&host, english(), Lifetime::Stays);
        reconnect(&mut window);
        assert_eq!(window.state().config, wanted);
        assert!(window.state().bypass);
        frames_until(&mut window, "the next service to have it", |_| {
            let script = second.audio.script();
            (script.settings == wanted.effective_settings() && script.bypass).then_some(())
        });
        assert_eq!(closed(&mut window), "");
        let welcome = looked_in(&host);
        assert!(!welcome.service.untouched);
        assert_eq!(*welcome.config, wanted);
        assert!(!welcome.status.bypass, "that ended with the window");
    }

    #[test]
    fn a_list_that_is_open_when_the_line_goes_down_is_closed_and_stays_closed() {
        let host = Memory::new();
        let _service = Serving::start(&host, english(), Lifetime::Stays);
        let mut window = window_on(&host, None, Config::default());
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        // The settings are open, and the service goes.
        let settings = said(&window, Message::Settings);
        let german = said(&window, Message::German);
        window.get_by_label(&settings).click();
        window.run_steps(3);
        assert!(egui::Popup::is_any_open(&window.ctx));
        assert!(window.query_by_label(&german).is_some());
        end_the_service(&host, &mut window);
        // Its entries are controls like any other: with nobody to take
        // what they set, they are not offered. Not those that were on
        // display already, and not by opening the list again.
        window.run_steps(3);
        assert!(!egui::Popup::is_any_open(&window.ctx));
        assert!(window.query_by_label(&german).is_none());
        window.get_by_label(&settings).click();
        window.run_steps(3);
        assert!(!egui::Popup::is_any_open(&window.ctx));
        assert!(window.query_by_label(&german).is_none());
        assert_eq!(window.state().config.language, Preference::System);
        assert_eq!(closed(&mut window), "");
    }

    #[test]
    fn without_a_service_the_settings_still_lead_to_the_logs_and_set_nothing() {
        thread_local! {
            static SHOWN: Cell<usize> = const { Cell::new(0) };
        }
        let host = Memory::new();
        let _service = Serving::start(&host, english(), Lifetime::Stays);
        let mut window = window_on(&host, None, Config::default());
        let logs = Logs::new(LOGS.into(), |_, _| SHOWN.set(SHOWN.get() + 1));
        window.state_mut().logs = Some(logs);
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        let settings = said(&window, Message::Settings);
        window.get_by_label(&settings).click();
        window.run_steps(3);
        assert!(egui::Popup::is_any_open(&window.ctx));
        end_the_service(&host, &mut window);
        // As if an icon had stood in the tray when it was last heard of.
        window.state_mut().tray = true;
        window.run_steps(3);
        // The settings close like every list, but can be opened again.
        assert!(!egui::Popup::is_any_open(&window.ctx));
        window.get_by_label(&settings).click();
        window.run_steps(3);
        assert!(egui::Popup::is_any_open(&window.ctx));
        // What would set something is there to be read and no more.
        let before = set_in(&window);
        for name in [Message::German, Message::OnCloseQuit] {
            let entry = said(&window, name);
            assert!(window.get_by_label(&entry).accesskit_node().is_disabled());
            window.get_by_label(&entry).click();
            window.run_steps(3);
            assert!(egui::Popup::is_any_open(&window.ctx));
        }
        assert_eq!(set_in(&window), before);
        // The other controls of the bar are as out of reach as ever.
        let calibrate = said(&window, Message::Calibrate);
        assert!(
            window
                .get_by_label(&calibrate)
                .accesskit_node()
                .is_disabled()
        );

        let logs = said(&window, Message::OpenLogFolder);
        window.get_by_label(&logs).click();
        window.run_steps(3);
        assert_eq!(SHOWN.get(), 1);
        assert!(!egui::Popup::is_any_open(&window.ctx));
        assert_eq!(closed(&mut window), "");
    }

    #[test]
    fn before_its_first_connection_a_window_offers_no_controls_and_then_shows_what_the_service_has()
    {
        let host = Memory::new();
        let started = Started::default();
        let (go, gate) = channel();
        let launcher = launching(&host, &started, Some(gate));
        let mut read = Config::default();
        read.macros.presence = 0.2;
        let mut window = window_on(&host, Some(launcher), read.clone());

        // The service is on its way. Whatever the user does with the
        // window meanwhile sets nothing: it would be gone a moment
        // later, when the service says how things stand.
        window.step();
        assert_eq!(window.state().status(), Status::Connecting);
        let before = set_in(&window);
        use_everything(&mut window, Rect::NOTHING);
        assert_eq!(window.state().status(), Status::Connecting);
        assert_eq!(set_in(&window), before);

        // A change that got in all the same, before the window could
        // know better, is not thrown away: it is the user's, and is set
        // in what the service has.
        window.state_mut().config.macros.warmth = 0.87;
        go.send(()).unwrap();
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        let wanted = warmer(0.87);
        assert_eq!(window.state().config, wanted);
        frames_until(&mut window, "the service to hear of it", |_| {
            (started.audio(0).script().settings == wanted.effective_settings()).then_some(())
        });

        // From here on the controls are there to be used.
        let original = said(&window, Message::HearOriginal);
        window.get_by_label(&original).click();
        frames_until(&mut window, "the service to pass on the original", |_| {
            started.audio(0).script().bypass.then_some(())
        });
        assert_eq!(closed(&mut window), "");
    }

    #[test]
    fn a_window_that_closes_without_a_line_writes_no_file_and_says_what_it_could_not_hand_over() {
        let file = file_with("config.toml", 0.5);
        let host = Memory::new();
        let service = keeping(&host, &file, Lifetime::Stays);
        let read = Config::load(&file).unwrap();
        let mut window = window_with(&host, None, read, Some(&file), None);
        frames_until(&mut window, "the service", |app| {
            (app.status() == Status::Running).then_some(())
        });
        let mut out = Vec::new();
        cli::quit(english(), &host, &mut out).unwrap();
        let (ended, _) = service.ended();
        assert_eq!(ended, Ok(()));
        frames_until(&mut window, "the window to say so", |app| {
            (app.status() == Status::Offline(Outage::Ended)).then_some(())
        });

        // Closed as it is, nothing is lost, and nothing said.
        let written = std::fs::read(&file).unwrap();
        // What was set as the line went down is all that can be left,
        // and nobody is there to take it. The file is the service's to
        // write, the next one's as it was the last one's: the window
        // says what becomes of the change, and leaves the file alone.
        window.state_mut().config.macros.warmth = 0.8;
        window.run_steps(3);
        assert_eq!(
            closed(&mut window),
            "deinklang: what was set last in the window did not reach the service and is not \
             kept\n"
        );
        assert_eq!(std::fs::read(&file).unwrap(), written);
        assert_eq!(warmth_in(&file), 0.5);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_service_of_an_older_version_is_replaced_when_the_user_says_so() {
        let host = Memory::new();
        // Something that speaks an older protocol: it refuses whoever
        // says hello, and ends when it is asked to.
        let claim = host.claim().unwrap();
        let listener = host.listen(&claim).unwrap();
        let old = std::thread::spawn(move || {
            let refused = wire::encode_service(&FromService::Refused(Refused {
                reason: Refusal::Protocol,
                protocol: 0,
                program: "0.0.9".into(),
                process: 4711,
                lifetime: Lifetime::Stays,
                config_file: None,
            }));
            let quit = FromClient::Request(Request::Quit);
            'clients: loop {
                let mut client = listener.accept().unwrap().split().unwrap();
                client.writer.write_all(&refused).unwrap();
                let mut lines = Lines::new(client.reader);
                while let Next::Line(line) = lines.read() {
                    if wire::decode_client(&line).as_ref() == Ok(&quit) {
                        break 'clients;
                    }
                }
            }
            // Gone in the order a service goes.
            drop(listener);
            drop(claim);
        });

        let started = Started::default();
        let launcher = launching(&host, &started, None);
        let mut window = window_on(&host, Some(launcher), Config::default());
        frames_until(&mut window, "the window to say so", |app| {
            matches!(app.status(), Status::Offline(_)).then_some(())
        });
        let reason = said(
            &window,
            Message::OlderService {
                program: "0.0.9",
                process: 4711,
            },
        );
        let problem = said(&window, Message::NoConnection { reason: &reason });
        assert!(find_painted(&window, &problem).is_some());
        // Nothing was done to the other one, and nothing started next
        // to it.
        assert!(!old.is_finished());
        assert_eq!(started.count(), 0);
        let reconnect = said(&window, Message::Reconnect);
        assert!(window.query_by_label(&reconnect).is_none());

        let restart = said(&window, Message::RestartService);
        window.get_by_label(&restart).click();
        frames_until(&mut window, "the service of this version", |app| {
            (app.status() == Status::Running).then_some(())
        });
        old.join().unwrap();
        // It goes on the way the one it replaced did.
        let stays = Order::lasting(Lifetime::Stays);
        assert_eq!(*started.asked.lock().unwrap(), [stays]);
        assert!(window.query_by_label(&restart).is_none());
    }
}
