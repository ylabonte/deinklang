//! The engine on a sound server.

use deinklang_dsp::{Calibration, Macros, Settings};
use deinklang_engine::{
    Engine, EngineConfig, Error, InputDevice, Names, StreamState, VIRTUAL_MIC_ID, inputs,
};

use crate::session::{
    CAPTURE_PORT, HUM_AMPLITUDE, HUM_HZ, MICROPHONE, MICROPHONE_NAME, MICROPHONE_PORT,
    NICKNAMED_MICROPHONE, NICKNAMED_MICROPHONE_NAME, Running, SPARE_HUM_HZ, SPARE_MICROPHONE,
    SPARE_MICROPHONE_NAME, SPARE_MICROPHONE_PORT, Session, UNNAMED_MICROPHONE, eventually,
    eventually_or, with_sound_server, without_sound_server,
};
use crate::signal::{
    Heard, delaying, gain_is, is_from_pipewire, latest, level_db, peak, pitch, tone_db,
    transparent, turned_by,
};

/// What the tests call the virtual microphone, and the stream that
/// records for it.
const NAME: &str = "Microphone of a test";
const CAPTURE: &str = "What a test records";

fn configuration(input: Option<&str>, settings: Settings) -> EngineConfig {
    EngineConfig {
        input: input.map(str::to_owned),
        names: Names {
            microphone: NAME.to_owned(),
            capture: CAPTURE.to_owned(),
        },
        settings,
    }
}

fn start(input: Option<&str>, settings: Settings) -> Engine {
    Engine::start(configuration(input, settings)).expect("the engine did not start")
}

fn wait_for(engine: &Engine, state: StreamState) {
    eventually(&format!("the engine to be {state:?}"), || {
        (engine.state() == state).then_some(())
    });
}

/// An engine that is given the hum of the test microphone.
fn running(session: &Session, settings: Settings) -> Engine {
    let engine = start(None, settings);
    session.connect(MICROPHONE_PORT, CAPTURE_PORT);
    wait_for(&engine, StreamState::Running);
    engine
}

/// What this process has open: files, and the sockets and the like that
/// a connection to the sound server consists of.
fn open_files() -> Vec<String> {
    let mut files: Vec<String> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| std::fs::read_link(entry.unwrap().path()).ok())
        .map(|file| file.display().to_string())
        .collect();
    files.sort();
    files
}

/// Whether the library of this version leaves it to the program to ask
/// for realtime priority: every one before the release candidates of 1.4.
fn leaves_realtime_to_the_program(version: &str) -> bool {
    let numbers: Vec<u32> = version
        .split('.')
        .map(|number| number.parse().expect(version))
        .collect();
    numbers < vec![1, 3, 81]
}

#[test]
fn the_virtual_microphone_is_there_as_long_as_the_engine_is() {
    with_sound_server(|session| {
        assert!(session.node(VIRTUAL_MIC_ID).is_none());
        let engine = start(None, transparent());

        // What makes it a microphone to every other program.
        let microphone = session.awaited(VIRTUAL_MIC_ID);
        assert_eq!(microphone.property("media.class"), Some("Audio/Source"));
        assert_eq!(microphone.property("node.description"), Some(NAME));
        // The other half records, and is told apart by its name.
        let capture = session.awaited("deinklang_capture");
        assert_eq!(capture.property("media.class"), Some("Stream/Input/Audio"));
        assert_eq!(capture.property("node.description"), Some(CAPTURE));
        // It says what it records for, which is what a session manager
        // goes by, and asks to be connected to a microphone. The virtual
        // microphone does not ask: who wants it comes to it.
        assert_eq!(capture.property("media.category"), Some("Capture"));
        assert_eq!(capture.property("media.role"), Some("Communication"));
        assert_eq!(capture.property("node.autoconnect"), Some("true"));
        assert_eq!(microphone.property("node.autoconnect"), None);
        // No microphone was chosen: which one it is, is left to the system.
        assert_eq!(capture.property("target.object"), None);
        // The two belong together: they run from one clock, in blocks of
        // 256 samples, and are not to be connected to each other.
        for property in ["node.group", "node.link-group"] {
            let group = capture.property(property);
            assert!(group.is_some_and(|group| group.starts_with(VIRTUAL_MIC_ID)));
            assert_eq!(microphone.property(property), group, "{property}");
        }
        for half in [&capture, &microphone] {
            assert_eq!(half.property("node.latency"), Some("256/48000"));
        }

        // Nothing is connected to it yet.
        assert_eq!(engine.state(), StreamState::Connecting);
        session.connect(MICROPHONE_PORT, CAPTURE_PORT);
        wait_for(&engine, StreamState::Running);

        drop(engine);
        eventually("the virtual microphone to be gone", || {
            let nodes = session.nodes();
            nodes
                .iter()
                .all(|node| {
                    !node
                        .property("node.name")
                        .unwrap_or("")
                        .starts_with(VIRTUAL_MIC_ID)
                })
                .then_some(())
        });
    });
}

#[test]
fn the_engine_asks_for_the_microphone_that_was_chosen() {
    with_sound_server(|session| {
        let _engine = start(Some(SPARE_MICROPHONE), transparent());
        let capture = session.awaited("deinklang_capture");
        assert_eq!(capture.property("target.object"), Some(SPARE_MICROPHONE));
    });
}

#[test]
fn a_library_that_leaves_realtime_priority_to_the_program_is_told_what_to_load() {
    with_sound_server(|session| {
        let _engine = start(None, transparent());
        // The server knows which library the program runs with, and what
        // the program told it.
        let client = session.client_of(&session.awaited("deinklang_capture"));
        let version = client.property("core.version").unwrap();
        let addition = session.file("runtime/deinklang/realtime.conf");
        if leaves_realtime_to_the_program(version) {
            // An addition to its configuration, in the runtime directory,
            // that names the module which asks for the priority.
            assert_eq!(
                client.property("config.override.prefix"),
                addition.parent().and_then(|directory| directory.to_str())
            );
            assert_eq!(
                client.property("config.override.name"),
                Some("realtime.conf")
            );
            let addition = std::fs::read_to_string(addition).unwrap();
            assert!(addition.contains("libpipewire-module-rt"), "{addition}");
            assert!(addition.contains("rtportal.enabled = false"), "{addition}");
        } else {
            // Nothing to add to what the library does anyway.
            assert_eq!(client.property("config.override.name"), None);
            assert!(!addition.exists());
        }
    });
}

#[test]
fn the_start_is_silent_and_then_the_delay_is_what_the_engine_says() {
    with_sound_server(|session| {
        let mut engine = running(session, delaying());
        // 20 ms of noise suppression and 2.5 ms of looking ahead.
        assert!((engine.latency_ms() - 22.5).abs() < 0.05);
        let delay = (engine.latency_ms() * 48.0).round() as usize;

        let mut heard = Heard::default();
        heard.until(&mut engine, "half a second", |heard| {
            heard.input.len().min(heard.output.len()) >= 24_000
        });
        // The microphone hums all the while ...
        let hum_db = tone_db(HUM_AMPLITUDE);
        assert!((level_db(&heard.input[2_400..12_000]) - hum_db).abs() < 0.2);
        // ... but for a quarter of a second the chain is given silence, and
        // what it is given then takes the delay to come out.
        let onset = heard.output.iter().position(|y| *y != 0.0).unwrap();
        let expected = 12_000 + delay;
        // A sample of the tone can be zero itself.
        assert!((expected..expected + 3).contains(&onset), "{onset}");
        // From there it is the hum, as loud as it came in.
        let tone = &heard.output[14_400..24_000];
        assert!((level_db(tone) - hum_db).abs() < 0.2, "{}", level_db(tone));
        assert!((pitch(tone) - HUM_HZ).abs() < 20.0, "{}", pitch(tone));
    });
}

#[test]
fn a_program_that_records_the_virtual_microphone_gets_the_processed_signal() {
    with_sound_server(|session| {
        let _engine = running(session, turned_by(-6.0));
        let recorded = session.record().finish(48_000);
        let tone = latest(&recorded, 24_000);
        let expected = tone_db(HUM_AMPLITUDE) - 6.0;
        assert!(
            (level_db(tone) - expected).abs() < 0.5,
            "{}",
            level_db(tone)
        );
        assert!((pitch(tone) - HUM_HZ).abs() < 20.0, "{}", pitch(tone));
        // Whatever the recording begins with, and whatever was lost on the
        // way, nothing in it is as loud as the hum came in. Half of that
        // is where the tone peaks; where it sets in or skips, the filters
        // of the chain swing further, to about three quarters of it at worst.
        assert!(peak(&recorded) < HUM_AMPLITUDE, "{}", peak(&recorded));
    });
}

#[test]
fn the_virtual_microphone_is_silent_while_the_engine_has_no_microphone() {
    with_sound_server(|session| {
        // Nothing is connected to the engine. Whoever records its
        // microphone meanwhile gets silence, and gets it without waiting.
        let _engine = start(None, transparent());
        let recorded = session.record().finish(24_000);
        assert_eq!(peak(&recorded), 0.0);
    });
}

#[test]
fn bypass_passes_the_microphone_on_untouched() {
    with_sound_server(|session| {
        let settings = Macros::default().to_settings(&Calibration::default());
        let mut engine = running(session, settings);
        let mut heard = Heard::default();
        // As it comes, the chain makes the hum a good deal louder.
        let processed = |heard: &Heard| heard.gain_db().is_some_and(|gain| gain > 3.0);
        heard.until(&mut engine, "the processed signal", processed);
        assert!(!engine.bypass());

        engine.set_bypass(true);
        assert!(engine.bypass());
        heard.until(&mut engine, "the original", Heard::is_the_original);

        engine.set_bypass(false);
        heard.until(&mut engine, "the processed signal again", processed);
    });
}

#[test]
fn new_settings_reach_the_running_chain() {
    with_sound_server(|session| {
        let mut engine = running(session, transparent());
        assert_eq!(engine.latency_ms(), 0.0);
        let mut heard = Heard::default();
        heard.until(&mut engine, "the hum as it is", gain_is(0.0));

        engine.set_settings(&turned_by(-12.0));
        heard.until(&mut engine, "the hum turned down", gain_is(-12.0));

        // The delay the engine reports is the one of the new settings.
        engine.set_settings(&delaying());
        assert!((engine.latency_ms() - 22.5).abs() < 0.05);
        heard.until(&mut engine, "the hum as it is again", gain_is(0.0));
    });
}

#[test]
fn settings_that_had_to_wait_go_out_with_the_next_poll() {
    with_sound_server(|session| {
        let mut engine = running(session, transparent());
        // Far more changes in a row than the audio thread takes between
        // two blocks, each a little quieter: the last ones do not fit.
        for step in 0..=120 {
            engine.set_settings(&turned_by(-0.1 * step as f32));
        }
        let mut heard = Heard::default();
        eventually("the last change to arrive", || {
            engine.poll();
            heard.listen(&mut engine);
            gain_is(-12.0)(&heard).then_some(())
        });
    });
}

#[test]
fn the_meters_show_the_levels_at_both_ends() {
    with_sound_server(|session| {
        let engine = start(None, turned_by(-6.0));
        // Nothing is connected, so nothing is processed, and they say so.
        assert!(!engine.meters().active);

        session.connect(MICROPHONE_PORT, CAPTURE_PORT);
        // The hum has its peak at -20 dBFS and its level 3 dB below that;
        // the output is another 6 dB below. Not every reading is of the
        // steady hum: there is the silence of the start, the moment the
        // hum sets in after it, where the output swings further than the
        // tone, and the same again wherever a busy machine loses a block.
        let meters = eventually_or("the meters to show the steady hum", || {
            let meters = engine.meters();
            let steady = meters.active
                && (meters.input_peak_db + 20.0).abs() < 0.2
                && (meters.input_rms_db + 23.0).abs() < 0.5
                && (meters.output_peak_db + 26.0).abs() < 0.2
                && (meters.output_rms_db + 29.0).abs() < 0.5;
            if steady { Ok(meters) } else { Err(meters) }
        });
        // No stage is on that could have turned anything down.
        assert_eq!(
            (meters.gate_db, meters.compressor_db, meters.limiter_db),
            (0.0, 0.0, 0.0)
        );
    });
}

#[test]
fn the_microphones_are_listed_by_name_without_the_virtual_one() {
    with_sound_server(|session| {
        let listed = |id: &str, name: &str| InputDevice {
            id: id.to_owned(),
            name: name.to_owned(),
        };
        // Not in the order the server has them, and neither the
        // loudspeaker nor a program's stream among them.
        let microphones = vec![
            listed(SPARE_MICROPHONE, SPARE_MICROPHONE_NAME),
            listed(NICKNAMED_MICROPHONE, NICKNAMED_MICROPHONE_NAME),
            listed(MICROPHONE, MICROPHONE_NAME),
            // Nothing else to call it by.
            listed(UNNAMED_MICROPHONE, UNNAMED_MICROPHONE),
        ];
        assert_eq!(inputs(), Ok(microphones.clone()));

        // The virtual microphone is a source like them, and is left out.
        let _engine = running(session, transparent());
        assert_eq!(
            session.awaited(VIRTUAL_MIC_ID).property("media.class"),
            Some("Audio/Source")
        );
        assert_eq!(inputs(), Ok(microphones));
    });
}

#[test]
fn a_second_instance_is_turned_away() {
    with_sound_server(|session| {
        let mut other = session.deinklang();
        other.arg("headless").stdout(std::process::Stdio::null());
        let other = Running(other.spawn().unwrap());
        eventually("the other instance", || session.node(VIRTUAL_MIC_ID));

        let refused = Engine::start(configuration(None, transparent())).err();
        // The reason, not a sentence: the words are found further up.
        assert_eq!(refused, Some(Error::AlreadyRunning));

        // Once the other one has gone there is nothing in the way.
        drop(other);
        eventually("the engine to start", || {
            Engine::start(configuration(None, transparent())).ok()
        });
    });
}

#[test]
fn the_engine_can_be_started_again_right_after_it_was_stopped() {
    with_sound_server(|session| {
        for _ in 0..10 {
            drop(running(session, transparent()));
        }
    });
}

#[test]
fn an_engine_that_was_dropped_has_let_go_of_the_sound_server() {
    with_sound_server(|session| {
        let before = open_files();
        let engine = running(session, transparent());
        // The connection, for one.
        assert!(open_files().len() > before.len());

        // Not a moment later, but when the drop is over: nothing of the
        // engine is still at work then.
        drop(engine);
        assert_eq!(open_files(), before);
    });
}

#[test]
fn a_virtual_microphone_of_this_process_is_not_another_instance() {
    with_sound_server(|session| {
        // The server may still list the microphone of an engine that has
        // just been stopped. How long that moment is, is up to the server;
        // here an engine that is still there holds it.
        let _still_listed = start(None, transparent());
        // Listed for certain before the next one starts and looks.
        session.awaited(VIRTUAL_MIC_ID);
        let engine = start(None, transparent());
        session.connect(MICROPHONE_PORT, CAPTURE_PORT);
        wait_for(&engine, StreamState::Running);
    });
}

#[test]
fn without_a_sound_server_the_engine_fails_in_the_words_of_pipewire() {
    without_sound_server(|_| {
        let refused = Engine::start(configuration(None, transparent())).err();
        assert!(
            refused.as_ref().is_some_and(is_from_pipewire),
            "{refused:?}"
        );
        // The microphones cannot be listed for the same reason.
        assert_eq!(inputs().err(), refused);
    });
}

#[test]
fn the_engine_reports_that_the_sound_server_has_gone() {
    with_sound_server(|session| {
        let engine = running(session, transparent());
        session.stop_server();
        let reason = eventually("the engine to report it", || match engine.state() {
            StreamState::Failed(reason) => Some(reason),
            _ => None,
        });
        // In the words of the library, marked as such.
        assert!(is_from_pipewire(&reason), "{reason:?}");
    });
}

#[test]
fn the_engine_waits_for_a_microphone_and_carries_on_with_the_next() {
    with_sound_server(|session| {
        let mut engine = running(session, transparent());
        let mut heard = Heard::default();
        heard.until(&mut engine, "the microphone", |heard| {
            heard.input.len() >= 12_000
        });
        let hum = pitch(latest(&heard.input, 12_000));
        assert!((hum - HUM_HZ).abs() < 20.0, "{hum}");

        // Unplugged.
        session.remove(MICROPHONE);
        wait_for(&engine, StreamState::Connecting);

        // What a session manager does then: connect the one that is left.
        session.connect(SPARE_MICROPHONE_PORT, CAPTURE_PORT);
        wait_for(&engine, StreamState::Running);
        heard.listen(&mut engine);
        let so_far = heard.input.len();
        heard.until(&mut engine, "the spare microphone", |heard| {
            heard.input.len() >= so_far + 24_000
        });
        let hum = pitch(latest(&heard.input, 12_000));
        assert!((hum - SPARE_HUM_HZ).abs() < 20.0, "{hum}");
    });
}
