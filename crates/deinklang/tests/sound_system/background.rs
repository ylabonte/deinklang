//! The service as the program it is, on a sound server: the virtual
//! microphone is the service's, and stays while windows come and go.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use deinklang_engine::VIRTUAL_MIC_ID;
use deinklang_service::client::{Patience, Remote, nobody};
use deinklang_service::config::Config;
use deinklang_service::host::Host;
use deinklang_service::host::linux::Linux;
use deinklang_service::link::Link;
use deinklang_service::proto::{Event, Request, Role};
use deinklang_service::wire::{Hello, PROGRAM, PROTOCOL};

use crate::session::{
    CAPTURE_PORT, MICROPHONE_PORT, Running, Session, eventually, with_sound_server,
};
use crate::signal::turned_by;

const GERMAN: &str = "de_DE.UTF-8";

/// A service that was started here, and what it says for itself.
struct Service {
    program: Running,
    log: Receiver<String>,
}

/// Starts the service and waits until it says that it listens.
fn start(service: &mut Command) -> Service {
    let mut program = Running(
        service
            .arg("service")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let said = BufReader::new(program.0.stderr.take().unwrap());
    let (hear, log) = channel();
    std::thread::spawn(move || {
        for line in said.lines().map_while(Result::ok) {
            if hear.send(line).is_err() {
                break;
            }
        }
    });
    let first = eventually("the service to say that it runs", || log.try_recv().ok());
    assert!(first.contains(&format!("{})", program.0.id())), "{first}");
    Service { program, log }
}

/// What `status` prints, line by line. Nothing if no service runs.
fn status(session: &Session) -> Vec<String> {
    let asked = session.deinklang().arg("status").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&asked.stderr), "");
    let said = String::from_utf8(asked.stdout).unwrap();
    match asked.status.code() {
        Some(0) => said.lines().map(str::to_owned).collect(),
        code => {
            assert_eq!((code, said.as_str()), (Some(3), "No service is running.\n"));
            Vec::new()
        }
    }
}

fn sound(session: &Session) -> String {
    status(session).get(2).cloned().unwrap_or_default()
}

/// The line of a window to the service, once it is up.
fn window(session: &Session) -> Remote {
    let dialer = Linux::at(session.file("runtime/deinklang"))
        .dialer()
        .unwrap();
    let hello = Hello {
        protocol: PROTOCOL,
        program: PROGRAM.into(),
        role: Role::Window,
    };
    let mut link = Remote::new(dialer, None, hello, None, Patience::default(), nobody());
    let first = eventually("the line of a window", || link.next_event());
    assert!(matches!(first, Event::Welcome(_)), "{first:?}");
    link
}

fn signal(name: &str, process: u32) {
    let sent = Command::new("sh")
        .args(["-c", "kill -s \"$1\" \"$2\"", "sh", name])
        .arg(process.to_string())
        .status();
    assert!(sent.unwrap().success(), "{name} to {process}");
}

const RUNNING: &str = "Sound: running, as \"Deinklang Microphone\"";

#[test]
fn the_virtual_microphone_is_the_service_s_and_stays_while_windows_come_and_go() {
    with_sound_server(|session| {
        let service = start(&mut session.deinklang());
        let microphone = session.awaited(VIRTUAL_MIC_ID);
        assert_eq!(
            microphone.property("node.description"),
            Some("Deinklang Microphone")
        );
        session.connect(MICROPHONE_PORT, CAPTURE_PORT);
        eventually("the sound to run", || {
            (sound(session) == RUNNING).then_some(())
        });

        for _ in 0..3 {
            let window = window(session);
            assert_eq!(status(session)[1], "Windows: 1");
            drop(window);
            eventually("the window to be gone", || {
                (status(session)[1] == "Windows: 0").then_some(())
            });
        }

        // What one window sets is heard, and another one sees it on its
        // displays: the hum has its peak at -20 dBFS, and leaves 12 dB
        // lower.
        let mut one = window(session);
        let mut other = window(session);
        other.send(Request::Watch(true));
        let quieter = Config {
            expert: true,
            settings: turned_by(-12.0),
            ..Config::default()
        };
        one.send(Request::SetConfig(Box::new(quieter.clone())));
        eventually("the displays of the other window", || {
            let Event::Live(live) = other.next_event()? else {
                return None;
            };
            let meters = live.meters?;
            let close = |level: f32, to: f32| (level - to).abs() < 0.5;
            (close(meters.input_peak_db, -20.0) && close(meters.output_peak_db, -32.0))
                .then_some(())
        });
        drop((one, other));

        // All the while it was the same microphone.
        assert_eq!(session.awaited(VIRTUAL_MIC_ID).id, microphone.id);

        let asked = session.deinklang().arg("quit").output().unwrap();
        assert_eq!(asked.status.code(), Some(0));
        assert_eq!(
            String::from_utf8_lossy(&asked.stdout),
            "The service has ended.\n"
        );
        // With the service the microphone has gone, and what was set is
        // on disk.
        assert!(session.node(VIRTUAL_MIC_ID).is_none());
        let kept = Config::load(&session.file("config/deinklang/config.toml")).unwrap();
        assert_eq!(kept, quieter);
        let mut service = service;
        let ended = eventually("the service to end", || {
            service.program.0.try_wait().unwrap()
        });
        assert_eq!(ended.code(), Some(0));
        let rest: Vec<String> = service.log.iter().collect();
        assert_eq!(rest, ["The service ends: it was asked to."]);
    });
}

#[test]
fn a_service_that_was_killed_is_followed_by_one_that_has_the_microphone() {
    with_sound_server(|session| {
        let mut first = start(&mut session.deinklang());
        let microphone = session.awaited(VIRTUAL_MIC_ID);
        signal("KILL", first.program.0.id());
        first.program.0.wait().unwrap();

        // At once: the sound server may not have noticed yet that the
        // first one is gone, and its microphone still be listed.
        let _next = start(&mut session.deinklang());
        let again = eventually("the microphone of the next service", || {
            session
                .node(VIRTUAL_MIC_ID)
                .filter(|node| node.id != microphone.id)
        });
        assert_eq!(
            again.property("node.description"),
            Some("Deinklang Microphone")
        );
        session.connect(MICROPHONE_PORT, CAPTURE_PORT);
        eventually("the sound to run", || {
            (sound(session) == RUNNING).then_some(())
        });
    });
}

#[test]
fn a_service_next_to_a_program_that_has_the_microphone_says_so_and_can_try_again() {
    with_sound_server(|session| {
        let mut headless = session.deinklang();
        headless.arg("headless").stdout(Stdio::null());
        let headless = Running(headless.spawn().unwrap());
        eventually("the first instance", || session.node(VIRTUAL_MIC_ID));

        // The service runs all the same, in German on a German system,
        // and says what is in its way.
        let mut service = session.deinklang();
        service.env("LANG", GERMAN);
        let _service = start(&mut service);
        let taken = "Sound: none (another instance of Deinklang is already running)";
        eventually("the service to give up", || {
            (sound(session) == taken).then_some(())
        });

        // The other program goes. A window asks for the microphone again.
        drop(headless);
        eventually("the first instance to be gone", || {
            session.node(VIRTUAL_MIC_ID).is_none().then_some(())
        });
        let mut window = window(session);
        window.send(Request::RestartAudio);
        let microphone = session.awaited(VIRTUAL_MIC_ID);
        // Other programs list it under its German name.
        assert_eq!(
            microphone.property("node.description"),
            Some("Deinklang Mikrofon")
        );
        session.connect(MICROPHONE_PORT, CAPTURE_PORT);
        let mut german = session.deinklang();
        german.env("LANG", GERMAN).arg("status");
        eventually("the sound to run", || {
            let said = String::from_utf8(german.output().unwrap().stdout).unwrap();
            said.contains("\nTon: läuft, als „Deinklang Mikrofon“\n")
                .then_some(())
        });
    });
}
