//! The audio side of the service on a sound server: the engine behind the
//! interface that the rest of the service talks to.

use deinklang_dsp::Settings;
use deinklang_engine::{Names, VIRTUAL_MIC_ID};
use deinklang_service::audio::{Audio, System};
use deinklang_service::proto::{AudioState, Trouble};

use crate::session::{
    CAPTURE_PORT, MICROPHONE, MICROPHONE_PORT, NICKNAMED_MICROPHONE, Running, SPARE_HUM_HZ,
    SPARE_MICROPHONE, SPARE_MICROPHONE_PORT, Session, UNNAMED_MICROPHONE, eventually,
    with_sound_server, without_sound_server,
};
use crate::signal::{Heard, gain_is, is_from_pipewire, latest, pitch, transparent, turned_by};

fn wait_for(audio: &System, state: AudioState) {
    eventually(&format!("the audio side to be {state:?}"), || {
        (audio.state() == state).then_some(())
    });
}

/// What the tests have other programs call the virtual microphone.
const VIRTUAL_MICROPHONE: &str = "Virtual microphone of a test";

/// An audio side that has not opened anything yet.
fn audio() -> System {
    System::new(Names {
        microphone: VIRTUAL_MICROPHONE.to_owned(),
        capture: "What a test records".to_owned(),
    })
}

/// An audio side that is given the hum of the test microphone.
fn running(session: &Session, settings: &Settings) -> System {
    let mut audio = audio();
    audio.start(None, settings);
    session.connect(MICROPHONE_PORT, CAPTURE_PORT);
    wait_for(&audio, AudioState::Running);
    audio
}

#[test]
fn nothing_is_open_before_the_microphone_is_opened() {
    with_sound_server(|session| {
        let mut audio = audio();
        assert_eq!(audio.state(), AudioState::Connecting);
        assert_eq!(audio.meters(), None);
        // The rate is known all the same.
        assert_eq!(audio.rate(), 48_000);

        // Whatever is asked of it meanwhile has nothing to act on.
        audio.set_settings(&turned_by(-6.0));
        audio.set_bypass(true);
        audio.poll();
        let mut heard = Heard::default();
        heard.listen(&mut audio);
        assert!(heard.input.is_empty() && heard.output.is_empty());
        let mut frames = Vec::new();
        audio.listen(true);
        audio.read_frames(&mut frames);
        assert!(frames.is_empty());
        assert!(session.node(VIRTUAL_MIC_ID).is_none());

        // The microphones can be listed all the same.
        let listed: Vec<String> = audio
            .inputs()
            .unwrap()
            .into_iter()
            .map(|input| input.id)
            .collect();
        let microphones = [
            SPARE_MICROPHONE,
            NICKNAMED_MICROPHONE,
            MICROPHONE,
            UNNAMED_MICROPHONE,
        ];
        assert_eq!(listed, microphones);
    });
}

#[test]
fn the_microphone_that_was_asked_for_is_opened_and_heard() {
    with_sound_server(|session| {
        let mut audio = audio();
        audio.start(Some(SPARE_MICROPHONE), &transparent());
        let capture = session.awaited("deinklang_capture");
        assert_eq!(capture.property("target.object"), Some(SPARE_MICROPHONE));
        // Other programs find the result under the name of the program.
        let microphone = session.awaited(VIRTUAL_MIC_ID);
        assert_eq!(
            microphone.property("node.description"),
            Some(VIRTUAL_MICROPHONE)
        );

        assert_eq!(audio.state(), AudioState::Connecting);
        session.connect(SPARE_MICROPHONE_PORT, CAPTURE_PORT);
        wait_for(&audio, AudioState::Running);

        // Once the silence of the start is over, the meters show the hum
        // with its peak at -20 dBFS.
        eventually("the meters to show the hum", || {
            audio
                .meters()
                .filter(|meters| meters.active && (meters.input_peak_db + 20.0).abs() < 0.2)
        });
        let mut heard = Heard::default();
        heard.until(&mut audio, "the spare microphone", |heard| {
            heard.input.len() >= 12_000
        });
        let hum = pitch(latest(&heard.input, 12_000));
        assert!((hum - SPARE_HUM_HZ).abs() < 20.0, "{hum}");
    });
}

#[test]
fn the_calibration_gets_frames_of_the_microphone_and_not_of_the_result() {
    with_sound_server(|session| {
        // What the chain makes of it is much quieter.
        let mut audio = running(session, &turned_by(-12.0));
        audio.listen(true);
        let mut frames = Vec::new();
        let mut output = Vec::new();
        eventually("a second of the hum in frames", || {
            audio.read_frames(&mut frames);
            audio.read_output(&mut output);
            (frames.len() >= 50).then_some(())
        });
        // Every sample was measured once at the most: the frames hold no
        // more than was delivered. That is as much as came out of the
        // chain, once the block is through that was on its way.
        let so_far = output.len();
        eventually("the next block of the result", || {
            audio.read_output(&mut output);
            (output.len() > so_far).then_some(())
        });
        let delivered = output.len();
        assert!(
            frames.len() * 960 <= delivered,
            "{} frames of {delivered} samples",
            frames.len()
        );
        // The hum has its peak at -20 dBFS, so its power is at -23.
        let last = frames.last().unwrap();
        assert!((last.peak - 0.1).abs() < 0.002, "{last:?}");
        let power_db = 10.0 * last.power.log10();
        assert!((power_db + 23.0).abs() < 0.2, "{power_db}");
    });
}

#[test]
fn settings_and_bypass_reach_the_engine() {
    with_sound_server(|session| {
        let mut audio = running(session, &turned_by(-12.0));
        let mut heard = Heard::default();
        heard.until(&mut audio, "the hum turned down", gain_is(-12.0));

        audio.set_bypass(true);
        heard.until(&mut audio, "the original", Heard::is_the_original);
        audio.set_bypass(false);
        heard.until(&mut audio, "the hum turned down again", gain_is(-12.0));

        audio.set_settings(&turned_by(-6.0));
        audio.poll();
        heard.until(&mut audio, "the hum turned down less", gain_is(-6.0));
    });
}

#[test]
fn opening_again_replaces_what_was_open() {
    with_sound_server(|session| {
        let mut audio = running(session, &transparent());
        audio.start(Some(SPARE_MICROPHONE), &transparent());

        // Not an instance in the way of itself.
        assert_eq!(audio.state(), AudioState::Connecting);
        // One virtual microphone, and the capture is the new one.
        let captures = eventually("the old stream to be gone", || {
            let nodes = session.nodes();
            let named = |name: &str| {
                nodes
                    .iter()
                    .filter(|node| node.property("node.name") == Some(name))
                    .count()
            };
            (named(VIRTUAL_MIC_ID) == 1 && named("deinklang_capture") == 1).then_some(nodes)
        });
        let capture = captures
            .iter()
            .find(|node| node.property("node.name") == Some("deinklang_capture"))
            .unwrap();
        assert_eq!(capture.property("target.object"), Some(SPARE_MICROPHONE));

        session.connect(SPARE_MICROPHONE_PORT, CAPTURE_PORT);
        wait_for(&audio, AudioState::Running);
    });
}

#[test]
fn an_opening_that_fails_shows_in_the_state() {
    without_sound_server(|_| {
        let mut audio = audio();
        audio.start(None, &transparent());
        let AudioState::Failed(Trouble::Engine(reason)) = audio.state() else {
            panic!("{:?}", audio.state());
        };
        assert!(is_from_pipewire(&reason), "{reason:?}");
        // Nothing runs, and nothing can be listed.
        assert_eq!(audio.meters(), None);
        assert_eq!(audio.inputs(), None);
        let mut heard = Heard::default();
        heard.listen(&mut audio);
        assert!(heard.input.is_empty() && heard.output.is_empty());
    });
}

#[test]
fn another_instance_shows_in_the_state_until_it_has_gone() {
    with_sound_server(|session| {
        let mut other = session.deinklang();
        other.arg("headless").stdout(std::process::Stdio::null());
        let other = Running(other.spawn().unwrap());
        eventually("the other instance", || session.node(VIRTUAL_MIC_ID));

        let mut audio = audio();
        audio.start(None, &transparent());
        assert_eq!(
            audio.state(),
            AudioState::Failed(deinklang_engine::Error::AlreadyRunning.into())
        );

        // Trying again once the other one has gone leaves nothing of the
        // failure behind.
        drop(other);
        eventually("the microphone to be opened", || {
            audio.start(None, &transparent());
            (audio.state() == AudioState::Connecting).then_some(())
        });
        session.connect(MICROPHONE_PORT, CAPTURE_PORT);
        wait_for(&audio, AudioState::Running);
    });
}

#[test]
fn a_sound_server_that_goes_away_shows_in_the_state() {
    with_sound_server(|session| {
        let audio = running(session, &transparent());
        session.stop_server();
        let reason = eventually("the audio side to report it", || match audio.state() {
            AudioState::Failed(Trouble::Engine(reason)) => Some(reason),
            _ => None,
        });
        assert!(is_from_pipewire(&reason), "{reason:?}");
    });
}
