//! Runs the interface without a window, audio or disk: as a smoke test of
//! every view, and to render pictures of them for looking at.

use deinklang_dsp::calibration::{self, Hints, Report};
use deinklang_dsp::{Calibration, Macros, Settings, Stage};
use deinklang_engine::{InputDevice, MeterSnapshot, SAMPLE_RATE};
use eframe::egui::{Event, Key, Modifiers, Pos2, Rect, Shape, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::{App, MIN_WINDOW_SIZE, Status, WINDOW_SIZE};
use crate::config::Config;
use crate::theme;
use crate::wizard::{Phase, Wizard};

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
    voice: 1.0,
    active: true,
};

/// Lets the displays settle on `moment`.
fn animate(harness: &mut Harness<'_, App>, steps: usize, moment: &MeterSnapshot) {
    let signal = voice(8_192);
    for _ in 0..steps {
        {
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

fn sized_harness(app: App, render: bool, size: [f32; 2]) -> Harness<'static, App> {
    let builder = Harness::builder()
        .with_size(vec2(size[0], size[1]))
        .with_pixels_per_point(1.0)
        // The frame rate of the real window; it decides what still counts
        // as a double click.
        .with_step_dt(1.0 / 30.0)
        .with_context_setup(theme::install);
    let builder = if render { builder.wgpu() } else { builder };
    // Through the entry point the real window uses.
    let mut frame = eframe::Frame::_new_kittest();
    builder.build_ui_state(
        move |ui, app: &mut App| eframe::App::ui(app, ui, &mut frame),
        app,
    )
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

/// Every view the interface has, by name.
fn views() -> Vec<(&'static str, App)> {
    let simple = speaking(Config::default());

    let mut expert = speaking(Config {
        macros: Macros {
            warmth: 0.3,
            presence: 0.5,
            air: 0.4,
            ..Macros::default()
        },
        ..Config::default()
    });
    expert.config.set_expert(true);

    let mut bypassed = speaking(Config::default());
    bypassed.set_bypass(true);

    // Tuned for the shortest delay: the two stages that cost time are off,
    // and so is one of the others.
    let mut switched = speaking(Config::default());
    for stage in [Stage::Denoise, Stage::Limiter, Stage::DeEsser] {
        switched.config.toggle_stage(stage);
    }

    let mut failed = App::preview(
        Config::default(),
        Status::Failed("PipeWire: connection refused".into()),
    );
    failed.config.input = Some("alsa_input.gone".into());

    let wizard = |prepare: fn(&mut Wizard)| {
        let mut app = speaking(Config::default());
        let mut wizard = Wizard::new();
        prepare(&mut wizard);
        app.wizard = Some(wizard);
        app
    };

    vec![
        ("simple", simple),
        ("expert", expert),
        ("bypassed", bypassed),
        ("stages-off", switched),
        ("failed", failed),
        ("wizard-intro", wizard(|_| {})),
        (
            "wizard-silence",
            wizard(|w| w.show(Phase::Silence, 60_000.0 / 144_000.0)),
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
            "wizard-failed",
            wizard(|w| w.finish_with(Err(calibration::Error::NoSpeech))),
        ),
    ]
}

/// Draws every view a few frames long; a panic anywhere in the interface
/// code fails this.
#[test]
fn every_view_draws() {
    for (name, app) in views() {
        let mut harness = harness(app, false);
        animate(&mut harness, 4, &SPEECH);
        assert!(
            harness.state().config.input.is_some(),
            "{name}: drawing must not change the configuration"
        );
    }
}

/// Renders every view to `target/preview/NAME.png`, and the two main views
/// once more as `NAME-small.png`: in the smallest window and with every
/// stage working hard, which is when space is tightest. Needs a graphics
/// adapter, so it only runs when asked for:
/// `cargo test -p deinklang render_views -- --ignored`.
#[test]
#[ignore = "needs a graphics adapter"]
fn render_views() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/preview");
    std::fs::create_dir_all(&dir).unwrap();
    let render = |name: String, app: App, size: [f32; 2], moment: &MeterSnapshot| {
        let mut harness = sized_harness(app, true, size);
        animate(&mut harness, 12, moment);
        let image = harness.render().unwrap();
        image.save(dir.join(format!("{name}.png"))).unwrap();
    };
    for (name, app) in views() {
        render(name.to_owned(), app, WINDOW_SIZE, &SPEECH);
    }
    for (name, app) in views().into_iter().take(2) {
        render(format!("{name}-small"), app, MIN_WINDOW_SIZE, &SHOUTING);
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

/// The texts on display with their places, also those that are only painted
/// and that a search by label does not find.
fn painted(harness: &Harness<'_, App>) -> Vec<(String, Rect)> {
    harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) => Some((text.galley.text().to_owned(), text.visual_bounding_rect())),
            _ => None,
        })
        .collect()
}

/// Where a text containing `part` is on display.
fn find_painted(harness: &Harness<'_, App>, part: &str) -> Option<Rect> {
    painted(harness)
        .into_iter()
        .find_map(|(text, rect)| text.contains(part).then_some(rect))
}

fn started() -> Harness<'static, App> {
    let mut harness = harness(speaking(Config::default()), false);
    settle(&mut harness);
    harness
}

#[test]
fn tabs_switch_between_simple_and_expert() {
    let mut harness = started();
    assert!(harness.query_by_label("Kompressor Schwelle").is_none());

    harness.get_by_label("Experte").click();
    settle(&mut harness);
    assert!(harness.state().config.expert);
    // The expert view starts from what the simple controls had set.
    assert_eq!(
        harness.state().config.settings,
        Macros::default().to_settings(&Calibration::default())
    );
    assert!(harness.query_by_label("Kompressor Schwelle").is_some());
    assert!(harness.query_by_label("Rauschen").is_none());

    harness.get_by_label("Einfach").click();
    settle(&mut harness);
    assert!(!harness.state().config.expert);
    assert!(harness.query_by_label("Rauschen").is_some());
}

#[test]
fn a_knob_turns_when_dragged_and_resets_on_double_click() {
    let mut harness = started();
    let center = harness.get_by_label("Rauschen").rect().center();
    // 170 pixels are the whole range; upwards is more.
    drag(&mut harness, center, vec2(0.0, -51.0));
    let value = harness.state().config.macros.denoise;
    assert!((value - 0.8).abs() < 0.05, "{value}");
    // The other controls stay where they are.
    assert_eq!(harness.state().config.macros.deess, Macros::default().deess);

    // Two clicks in quick succession.
    harness.get_by_label("Rauschen").click();
    harness.step();
    harness.get_by_label("Rauschen").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().config.macros.denoise,
        Macros::default().denoise
    );
}

#[test]
fn a_tone_knob_goes_both_ways() {
    let mut harness = started();
    let center = harness.get_by_label("Wärme").rect().center();
    drag(&mut harness, center, vec2(0.0, 40.0));
    assert!(harness.state().config.macros.warmth < -0.3);
    // Dragging far beyond the end stops at the end.
    drag(&mut harness, center, vec2(0.0, -400.0));
    assert_eq!(harness.state().config.macros.warmth, 1.0);
}

#[test]
fn original_button_switches_the_bypass() {
    let mut harness = started();
    harness.get_by_label("Original hören").click();
    settle(&mut harness);
    assert!(harness.state().bypass);
    harness.get_by_label("Original aktiv").click();
    settle(&mut harness);
    assert!(!harness.state().bypass);
}

#[test]
fn calibration_runs_from_button_to_applied_result() {
    let mut harness = started();
    harness.get_by_label("Einmessen").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().wizard.as_ref().map(|w| w.phase().clone()),
        Some(crate::wizard::Phase::Intro)
    );

    harness.get_by_label("Messung starten").click();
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
    harness.get_by_label("Übernehmen").click();
    settle(&mut harness);
    let app = harness.state();
    assert!(app.wizard.is_none());
    assert_eq!(app.config.calibration.input_gain_db, 9.4);
    assert_eq!(app.config.effective_settings().input_gain_db, 9.4);
}

#[test]
fn calibration_can_be_discarded() {
    let mut harness = started();
    harness.get_by_label("Einmessen").click();
    settle(&mut harness);
    harness
        .state_mut()
        .wizard
        .as_mut()
        .unwrap()
        .finish_with(Ok(report(Hints::default())));
    settle(&mut harness);
    harness.get_by_label("Verwerfen").click();
    settle(&mut harness);
    assert!(harness.state().wizard.is_none());
    assert_eq!(harness.state().config.calibration, Calibration::default());
}

#[test]
fn expert_controls_change_their_parameters() {
    let mut harness = started();
    harness.get_by_label("Experte").click();
    settle(&mut harness);
    let before = harness.state().config.settings;

    harness.get_by_label("Kompressor").click();
    settle(&mut harness);
    assert!(!harness.state().config.settings.compressor.enabled);

    let slider = harness.get_by_label("Pegel Ausgang").rect();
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
    harness.get_by_label("Mikrofon").click();
    settle(&mut harness);
    harness.get_by_label("Systemstandard").click();
    settle(&mut harness);
    assert_eq!(harness.state().config.input, None);
}

#[test]
fn a_click_on_a_stage_switches_it() {
    let mut harness = started();
    let ms = |samples: usize| samples as f32 * 1000.0 / SAMPLE_RATE as f32;
    assert_eq!(harness.state().latency_ms(), ms(960 + 119));

    harness.get_by_label("Stufe Rauschfilter").click();
    settle(&mut harness);
    let app = harness.state();
    assert!(!app.config.stages.denoise);
    assert!(!app.config.effective_settings().denoise.enabled);
    // Only the limiter's look-ahead is left.
    assert_eq!(app.latency_ms(), ms(119));
    // The control behind it stays where it was.
    assert_eq!(app.config.macros, Macros::default());

    harness.get_by_label("Stufe Limiter").click();
    settle(&mut harness);
    assert_eq!(harness.state().latency_ms(), 0.0);

    harness.get_by_label("Stufe Rauschfilter").click();
    harness.get_by_label("Stufe Limiter").click();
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
fn a_control_without_a_stage_cannot_be_turned() {
    let mut harness = started();
    harness.get_by_label("Stufe Kompressor").click();
    settle(&mut harness);
    let center = harness.get_by_label("Dichte").rect().center();
    drag(&mut harness, center, vec2(0.0, -60.0));
    assert_eq!(
        harness.state().config.macros.density,
        Macros::default().density
    );

    // The control for noise serves two stages and works while one is on.
    harness.get_by_label("Stufe Rauschfilter").click();
    settle(&mut harness);
    let center = harness.get_by_label("Rauschen").rect().center();
    drag(&mut harness, center, vec2(0.0, -34.0));
    assert!(harness.state().config.macros.denoise > 0.6);
    harness.get_by_label("Stufe Gate").click();
    settle(&mut harness);
    let before = harness.state().config.macros.denoise;
    drag(&mut harness, center, vec2(0.0, 60.0));
    assert_eq!(harness.state().config.macros.denoise, before);

    // Switching the stage back on frees the control again.
    harness.get_by_label("Stufe Kompressor").click();
    settle(&mut harness);
    let center = harness.get_by_label("Dichte").rect().center();
    drag(&mut harness, center, vec2(0.0, -60.0));
    assert!(harness.state().config.macros.density > 0.7);
}

#[test]
fn a_stage_whose_control_is_at_zero_comes_back_on_a_click() {
    let mut config = Config::default();
    config.macros.deess = 0.0;
    let mut harness = harness(speaking(config), false);
    settle(&mut harness);
    assert!(!harness.state().config.effective_settings().deesser.enabled);

    harness.get_by_label("Stufe De-Esser").click();
    settle(&mut harness);
    let app = harness.state();
    assert!(app.config.effective_settings().deesser.enabled);
    assert_eq!(app.config.macros.deess, Macros::default().deess);
}

#[test]
fn stages_switch_in_the_expert_view_too() {
    let mut harness = started();
    harness.get_by_label("Experte").click();
    settle(&mut harness);

    harness.get_by_label("Stufe Kompressor").click();
    settle(&mut harness);
    let app = harness.state();
    assert!(!app.config.settings.compressor.enabled);
    // The simple view keeps its own switches.
    assert!(app.config.stages.compressor);

    // The switch on the stage's own panel is the same switch.
    harness.get_by_label("Kompressor").click();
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

#[test]
fn what_is_set_in_the_window_reaches_the_audio_side() {
    let mut harness = started();
    // The microphone was chosen after the start, which opened it anew.
    assert_eq!(
        harness.state().script().starts,
        [None, Some("scarlett".to_owned())]
    );

    harness.get_by_label("Stufe Rauschfilter").click();
    settle(&mut harness);
    let app = harness.state();
    assert!(!app.script().settings.denoise.enabled);
    assert_eq!(app.script().settings, app.config.effective_settings());
    // Switching a stage does not open the microphone again.
    assert_eq!(app.script().starts.len(), 2);

    harness.get_by_label("Original hören").click();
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

#[test]
fn calibration_measures_through_the_service() {
    let mut harness = started();
    harness.get_by_label("Einmessen").click();
    settle(&mut harness);
    harness.get_by_label("Messung starten").click();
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

    harness.get_by_label("Übernehmen").click();
    settle(&mut harness);
    let app = harness.state();
    assert!(app.wizard.is_none());
    assert_eq!(app.config.calibration, measured.calibration);
    assert_eq!(
        app.script().settings.input_gain_db,
        measured.calibration.input_gain_db
    );

    // A new assistant starts from the beginning, not from the old result.
    harness.get_by_label("Einmessen").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().wizard.as_ref().map(|w| w.phase().clone()),
        Some(Phase::Intro)
    );
}

#[test]
fn a_failure_shows_and_the_microphone_can_be_opened_again() {
    let mut harness = started();
    assert!(harness.query_by_label("Neu verbinden").is_none());

    harness.state().script().state = deinklang_service::proto::AudioState::Failed("gone".into());
    settle(&mut harness);
    assert_eq!(harness.state().status(), Status::Failed("gone".into()));
    let starts = harness.state().script().starts.len();

    harness.get_by_label("Neu verbinden").click();
    harness.step();
    assert_eq!(harness.state().script().starts.len(), starts + 1);
    // This time it works.
    harness.state().script().state = deinklang_service::proto::AudioState::Running;
    settle(&mut harness);
    assert_eq!(harness.state().status(), Status::Running);
    assert!(harness.query_by_label("Neu verbinden").is_none());
}

#[test]
fn the_microphones_come_from_the_service() {
    let mut harness = started();
    harness.state().script().inputs = Some(vec![InputDevice {
        id: "usb-mic".into(),
        name: "Ein USB-Mikrofon".into(),
    }]);
    // Opening the list asks for what is plugged in right now.
    harness.get_by_label("Mikrofon").click();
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
    harness.get_by_label("Stufe Limiter").click();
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
    // The same movement with and without the key.
    let turned = |label: &str, by: Vec2, modifiers: Modifiers, value: Value| {
        let mut harness = started();
        if label.contains(' ') {
            harness.get_by_label("Experte").click();
            settle(&mut harness);
        }
        let before = value(&harness.state().config);
        let center = harness.get_by_label(label).rect().center();
        harness.event(Event::ModifiersChanged(modifiers));
        drag(&mut harness, center, by);
        value(&harness.state().config) - before
    };
    let controls: [(&str, Vec2, Value); 2] = [
        ("Rauschen", vec2(0.0, -40.0), |c| c.macros.denoise),
        ("Pegel Ausgang", vec2(-20.0, 0.0), |c| {
            c.settings.output_gain_db
        }),
    ];
    for (label, by, value) in controls {
        let coarse = turned(label, by, Modifiers::NONE, value);
        let fine = turned(label, by, Modifiers::SHIFT, value);
        assert!(coarse.abs() > 0.1, "{label}: {coarse}");
        assert!((fine / coarse - 0.2).abs() < 0.01, "{label}: {fine}");
    }
}

#[test]
fn moving_across_a_control_leaves_it_alone() {
    let mut harness = started();
    let before = harness.state().config.clone();
    let center = harness.get_by_label("Rauschen").rect().center();
    drag(&mut harness, center, vec2(40.0, 0.0));
    assert_eq!(harness.state().config, before);

    harness.get_by_label("Experte").click();
    settle(&mut harness);
    // Values that do not survive a trip to a place on the track and back
    // exactly, and one from a file that is beyond the end of the track.
    type Set = fn(&mut Settings);
    let cases: [(&str, Set); 3] = [
        ("Hochpass Frequenz", |s| s.highpass.freq_hz = 87.3),
        ("Pegel Ausgang", |s| s.output_gain_db = 3.3),
        ("Pegel Ausgang", |s| s.output_gain_db = 25.0),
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
    harness.get_by_label("Experte").click();
    settle(&mut harness);
    let hz = |harness: &Harness<'_, App>| harness.state().config.settings.highpass.freq_hz;
    let default = hz(&harness);
    let center = harness.get_by_label("Hochpass Frequenz").rect().center();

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

    harness.get_by_label("Hochpass Frequenz").click();
    harness.step();
    harness.get_by_label("Hochpass Frequenz").click();
    settle(&mut harness);
    assert_eq!(hz(&harness), default);
}

#[test]
fn the_status_says_when_the_microphone_is_not_there_yet() {
    let mut harness = harness(App::preview(Config::default(), Status::Connecting), false);
    settle(&mut harness);
    assert_eq!(harness.state().status(), Status::Connecting);
    assert!(find_painted(&harness, "Verbinde").is_some());
    // Waiting is not a failure.
    assert!(find_painted(&harness, "Kein Ton").is_none());

    harness.state().script().state = deinklang_service::proto::AudioState::Running;
    settle(&mut harness);
    assert!(find_painted(&harness, "Verbinde").is_none());
    assert!(find_painted(&harness, "Aktiv · 22,5 ms").is_some());
}

#[test]
fn a_message_about_saving_can_be_put_away_and_comes_back() {
    const MESSAGE: &str = "Einstellungen konnten nicht gespeichert werden";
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
    // Every change is written after a moment; two seconds are plenty.
    let change = |harness: &mut Harness<'_, App>| {
        harness.get_by_label("Stufe Limiter").click();
        for _ in 0..60 {
            harness.step();
        }
    };
    assert!(find_painted(&harness, MESSAGE).is_none());
    change(&mut harness);
    let banner = find_painted(&harness, MESSAGE).unwrap();
    // Opening the microphone again would not help.
    assert!(harness.query_by_label("Neu verbinden").is_none());

    // A click puts it away ...
    harness.drag_at(banner.left_center() + vec2(5.0, 0.0));
    harness.drop_at(banner.left_center() + vec2(5.0, 0.0));
    settle(&mut harness);
    assert!(find_painted(&harness, MESSAGE).is_none());
    // ... until the next change is lost as well.
    change(&mut harness);
    assert!(find_painted(&harness, MESSAGE).is_some());

    // Once saving works, it goes by itself.
    std::fs::remove_file(&blocker).unwrap();
    change(&mut harness);
    assert!(find_painted(&harness, MESSAGE).is_none());
    assert_eq!(Config::load(&path).unwrap(), harness.state().config);
    drop(harness);
    std::fs::remove_dir_all(&blocker).unwrap();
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
    for band in ["Wärme", "Präsenz", "Luft"] {
        assert_eq!(named(&harness, band), 2, "{band}");
    }
    harness.get_by_label("Stufe Klang").click();
    settle(&mut harness);
    for band in ["Wärme", "Präsenz", "Luft"] {
        assert_eq!(named(&harness, band), 1, "{band}");
    }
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
    harness.get_by_label("Einmessen").click();
    settle(&mut harness);
    harness.get_by_label("Messung starten").click();
    settle(&mut harness);
    listen(&mut harness);
    let (phase, progress) = measurement(&harness);
    assert_eq!(phase, Phase::Silence);
    assert!(progress > 0.0);

    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert!(harness.state().wizard.is_none());

    // The measurement ended with it: opened again, the assistant waits.
    harness.get_by_label("Einmessen").click();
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
    assert!(harness.query_by_label_contains("zu kurz").is_some());
    // Not the advice for a microphone that hears nobody.
    assert!(harness.query_by_label_contains("keine Stimme").is_none());

    harness.get_by_label("Wiederholen").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().wizard.as_ref().map(|w| w.phase().clone()),
        Some(Phase::Silence)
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
