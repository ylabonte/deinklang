//! The commands `devices` and `headless`, run as the programs they are.

use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use deinklang_engine::VIRTUAL_MIC_ID;
use deinklang_service::config::Config;

use crate::session::{
    CAPTURE_PORT, MICROPHONE_PORT, MICROPHONES, Running, SPARE_MICROPHONE, SPARE_MICROPHONE_PORT,
    eventually, with_sound_server, without_sound_server,
};
use crate::signal::{are_from_pipewire, turned_by};

const ANNOUNCEMENT: &str = "Running. Select \"Deinklang Microphone\" as the microphone in your \
     voice chat. Processing delay: 22.5 ms. Press Ctrl+C to stop.";
const WAITING: &str = "waiting for audio ...\n";
const SECOND_INSTANCE: &str = "deinklang: another instance of Deinklang is already running\n";

/// How a program ended and what it printed.
#[derive(Debug, PartialEq)]
struct Outcome {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn outcome(code: i32, stdout: &str, stderr: &str) -> Outcome {
    Outcome {
        code: Some(code),
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
    }
}

fn spawn(command: &mut Command) -> Running {
    Running(
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}

/// A program that ended because of PipeWire and said so, in PipeWire's
/// words, and said nothing else.
fn failed_with_the_words_of_pipewire(outcome: &Outcome) -> bool {
    let reason = outcome
        .stderr
        .strip_prefix("deinklang: ")
        .and_then(|reason| reason.strip_suffix('\n'));
    outcome.code == Some(1) && outcome.stdout.is_empty() && reason.is_some_and(are_from_pipewire)
}

/// Everything that is left to read from an output of a program.
fn rest(stream: Option<impl Read>) -> String {
    let mut text = String::new();
    if let Some(mut stream) = stream {
        stream.read_to_string(&mut text).unwrap();
    }
    text
}

/// Waits for a program to end by itself.
fn ended(mut program: Running) -> Outcome {
    let status = eventually("the program to end", || program.0.try_wait().unwrap());
    Outcome {
        code: status.code(),
        stdout: rest(program.0.stdout.take()),
        stderr: rest(program.0.stderr.take()),
    }
}

fn run(command: &mut Command) -> Outcome {
    ended(spawn(command))
}

/// Starts `headless`, waits for it to announce itself, and hands out the
/// lines it prints from then on.
fn listen(headless: &mut Command, announcement: &str) -> (Running, impl Iterator<Item = String>) {
    let mut program = spawn(headless);
    let mut lines = BufReader::new(program.0.stdout.take().unwrap())
        .lines()
        .map(|line| line.unwrap());
    assert_eq!(lines.next().as_deref(), Some(announcement));
    (program, lines)
}

/// An output that nobody reads: the other end is closed already.
fn closed() -> Stdio {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    writer.into()
}

#[test]
fn devices_lists_every_microphone_with_its_identifier() {
    with_sound_server(|session| {
        let list = "A spare microphone\n    spare-microphone\n\
                    Nickname of a microphone\n    nicknamed-microphone\n\
                    Test microphone\n    test-microphone\n\
                    unnamed-microphone\n    unnamed-microphone\n";
        assert_eq!(
            run(session.deinklang().arg("devices")),
            outcome(0, list, "")
        );
    });
}

#[test]
fn devices_says_so_when_there_is_no_microphone() {
    with_sound_server(|session| {
        for microphone in MICROPHONES {
            session.remove(microphone);
        }
        assert_eq!(
            run(session.deinklang().arg("devices")),
            outcome(0, "No microphones found.\n", "")
        );
    });
}

#[test]
fn devices_ends_quietly_when_nobody_reads_the_list() {
    with_sound_server(|session| {
        let mut devices = session.deinklang();
        devices.arg("devices").stdout(closed());
        let program = Running(devices.stderr(Stdio::piped()).spawn().unwrap());
        assert_eq!(ended(program), outcome(0, "", ""));
    });
}

#[test]
fn devices_fails_with_the_reason_without_a_sound_server() {
    without_sound_server(|session| {
        let outcome = run(session.deinklang().arg("devices"));
        assert!(failed_with_the_words_of_pipewire(&outcome), "{outcome:?}");
    });
}

#[test]
fn devices_gives_up_on_a_sound_server_that_does_not_answer() {
    without_sound_server(|session| {
        // Takes the connection and then says nothing.
        let _mute = UnixListener::bind(session.file("runtime/pipewire-0")).unwrap();
        assert_eq!(
            run(session.deinklang().arg("devices")),
            outcome(
                1,
                "",
                "deinklang: the audio system did not answer in time\n"
            )
        );
    });
}

#[test]
fn headless_announces_itself_and_waits_for_audio() {
    with_sound_server(|session| {
        // Nothing is connected to it, so there are no meters to print.
        assert_eq!(
            run(session.deinklang().args(["headless", "--seconds", "1"])),
            outcome(0, &format!("{ANNOUNCEMENT}\n{WAITING}"), "")
        );
    });
}

#[test]
fn headless_reports_once_even_when_given_no_time() {
    with_sound_server(|session| {
        assert_eq!(
            run(session.deinklang().args(["headless", "--seconds", "0"])),
            outcome(0, &format!("{ANNOUNCEMENT}\n{WAITING}"), "")
        );
    });
}

#[test]
fn headless_runs_for_the_seconds_it_was_given() {
    with_sound_server(|session| {
        let started = Instant::now();
        let Outcome {
            code,
            stdout,
            stderr,
        } = run(session.deinklang().args(["headless", "--seconds", "2"]));
        let lasted = started.elapsed();
        assert_eq!((code, stderr.as_str()), (Some(0), ""));
        assert!(lasted >= Duration::from_secs(2), "{lasted:?}");
        // A report every second. A machine that stood still for one of
        // them can swallow the second report; nothing adds a third.
        let reports = stdout.strip_prefix(&format!("{ANNOUNCEMENT}\n"));
        assert!(
            reports == Some(WAITING) || reports == Some(&WAITING.repeat(2)),
            "{stdout}"
        );
    });
}

#[test]
fn headless_runs_without_a_runtime_directory() {
    with_sound_server(|session| {
        // The runtime directory is where the engine puts what it tells
        // PipeWire about realtime priority. With nowhere to put it the
        // audio has to run all the same.
        let mut headless = session.deinklang();
        headless.arg("headless").env_remove("XDG_RUNTIME_DIR");
        let (program, mut lines) = listen(&mut headless, ANNOUNCEMENT);

        // A line every second, and before long it is the hum, which has
        // its peak at -20 dBFS.
        session.connect(MICROPHONE_PORT, CAPTURE_PORT);
        eventually("the meters to show the hum", || {
            let line = lines.next().expect("the program has ended");
            println!("{line}");
            line.starts_with("in  -20.0 dBFS |").then_some(())
        });
        assert!(!session.file("runtime/deinklang").exists());

        drop(lines);
        assert_eq!(ended(program), outcome(0, "", ""));
    });
}

#[test]
fn headless_prints_the_meters_of_the_chosen_microphone() {
    with_sound_server(|session| {
        // Settings that make the meters easy to predict: 6 dB down and
        // nothing else, which also means no delay.
        let configuration = session.file("config.toml");
        Config {
            expert: true,
            settings: turned_by(-6.0),
            ..Config::default()
        }
        .save(&configuration)
        .unwrap();

        let mut headless = session.deinklang();
        headless
            .args(["headless", "--input", SPARE_MICROPHONE, "--config"])
            .arg(&configuration);
        let announcement = ANNOUNCEMENT.replace("22.5 ms", "0.0 ms");
        let (program, mut lines) = listen(&mut headless, &announcement);

        session.connect(SPARE_MICROPHONE_PORT, CAPTURE_PORT);
        let capture = session.awaited("deinklang_capture");
        assert_eq!(capture.property("target.object"), Some(SPARE_MICROPHONE));

        // A line every second. The first ones may be from before the
        // microphone was connected, or from the silence of the start; then
        // it is the hum, which has its peak at -20 dBFS.
        let meters = "in  -20.0 dBFS | out  -26.0 dBFS | gate  0.0 | comp  0.0 | \
                      de-ess  0.0 | limit  0.0 | voice   0%";
        eventually("the meters to show the hum", || {
            let line = lines.next().expect("the program has ended");
            println!("{line}");
            (line == meters).then_some(())
        });

        // Enough seen. With nobody reading it ends by itself.
        drop(lines);
        assert_eq!(ended(program), outcome(0, "", ""));
    });
}

#[test]
fn headless_ends_quietly_when_nobody_reads_from_the_start() {
    with_sound_server(|session| {
        let mut headless = session.deinklang();
        headless.arg("headless").stdout(closed());
        let program = Running(headless.stderr(Stdio::piped()).spawn().unwrap());
        assert_eq!(ended(program), outcome(0, "", ""));
    });
}

#[test]
fn headless_ends_quietly_when_nobody_reads_any_more() {
    with_sound_server(|session| {
        let mut program = spawn(session.deinklang().arg("headless"));
        let mut announcement = String::new();
        BufReader::new(program.0.stdout.take().unwrap())
            .read_line(&mut announcement)
            .unwrap();
        assert_eq!(announcement.trim_end(), ANNOUNCEMENT);
        // The reader is gone with the line it read: the next line that
        // the program prints goes nowhere.
        assert_eq!(ended(program), outcome(0, "", ""));
    });
}

#[test]
fn headless_refuses_to_run_next_to_another_instance() {
    with_sound_server(|session| {
        let mut first = session.deinklang();
        first.arg("headless").stdout(Stdio::null());
        let _first = Running(first.spawn().unwrap());
        eventually("the first instance", || session.node(VIRTUAL_MIC_ID));

        assert_eq!(
            run(session.deinklang().args(["headless", "--seconds", "1"])),
            outcome(1, "", SECOND_INSTANCE)
        );
    });
}

#[test]
fn headless_fails_with_the_reason_without_a_sound_server() {
    without_sound_server(|session| {
        let outcome = run(session.deinklang().args(["headless", "--seconds", "1"]));
        assert!(failed_with_the_words_of_pipewire(&outcome), "{outcome:?}");
    });
}

#[test]
fn headless_ends_with_the_reason_when_the_sound_server_goes_away() {
    with_sound_server(|session| {
        let mut program = spawn(session.deinklang().arg("headless"));
        let mut stdout = BufReader::new(program.0.stdout.take().unwrap());
        let mut announcement = String::new();
        stdout.read_line(&mut announcement).unwrap();
        assert_eq!(announcement.trim_end(), ANNOUNCEMENT);

        session.stop_server();
        let outcome = ended(program);
        assert!(failed_with_the_words_of_pipewire(&outcome), "{outcome:?}");
    });
}

/// What a German desktop sets `LANG` to.
const GERMAN: &str = "de_DE.UTF-8";
const GERMAN_ANNOUNCEMENT: &str = "Läuft. Wähle im Voice-Chat „Deinklang Mikrofon“ als \
     Mikrofon. Verzögerung durch die Bearbeitung: 22,5 ms. Beenden mit Strg+C.";

#[test]
fn devices_says_in_german_that_there_is_no_microphone() {
    with_sound_server(|session| {
        for microphone in MICROPHONES {
            session.remove(microphone);
        }
        assert_eq!(
            run(session.deinklang().env("LANG", GERMAN).arg("devices")),
            outcome(0, "Keine Mikrofone gefunden.\n", "")
        );
    });
}

#[test]
fn headless_announces_itself_in_german_and_prints_the_meters_with_a_comma() {
    with_sound_server(|session| {
        let mut headless = session.deinklang();
        headless.env("LANG", GERMAN).arg("headless");
        let (program, mut lines) = listen(&mut headless, GERMAN_ANNOUNCEMENT);
        assert_eq!(lines.next().as_deref(), Some("warte auf Ton ..."));

        // Other programs list the microphone under its German name. Its
        // identifier is the same in every language.
        let microphone = session.awaited(VIRTUAL_MIC_ID);
        assert_eq!(
            microphone.property("node.description"),
            Some("Deinklang Mikrofon")
        );
        let capture = session.awaited("deinklang_capture");
        assert_eq!(
            capture.property("node.description"),
            Some("Deinklang Mikrofon (Eingang)")
        );

        // Before long it is the hum, which has its peak at -20 dBFS.
        session.connect(MICROPHONE_PORT, CAPTURE_PORT);
        eventually("the meters to show the hum", || {
            let line = lines.next().expect("the program has ended");
            println!("{line}");
            line.starts_with("In  -20,0 dBFS | Out ").then_some(())
        });
        drop(lines);
        assert_eq!(ended(program), outcome(0, "", ""));
    });
}

#[test]
fn headless_speaks_the_language_set_in_its_configuration() {
    with_sound_server(|session| {
        let configuration = session.file("config.toml");
        std::fs::write(&configuration, "language = \"de\"\n").unwrap();
        let mut headless = session.deinklang();
        headless
            .args(["headless", "--seconds", "3", "--config"])
            .arg(&configuration);
        // The system names no language here, and it is the system that
        // names the microphone: other programs list it.
        let announcement =
            GERMAN_ANNOUNCEMENT.replace("Deinklang Mikrofon", "Deinklang Microphone");
        let (program, mut lines) = listen(&mut headless, &announcement);
        assert_eq!(lines.next().as_deref(), Some("warte auf Ton ..."));
        // It is also the name the sound system was given.
        let microphone = session.awaited(VIRTUAL_MIC_ID);
        assert_eq!(
            microphone.property("node.description"),
            Some("Deinklang Microphone")
        );
        let capture = session.awaited("deinklang_capture");
        assert_eq!(
            capture.property("node.description"),
            Some("Deinklang Microphone (input)")
        );
        // Nothing is connected to it, so it says nothing else to its end.
        assert!(lines.all(|line| line == "warte auf Ton ..."));
        assert_eq!(ended(program), outcome(0, "", ""));
    });
}

#[test]
fn headless_refuses_in_german_to_run_next_to_another_instance() {
    with_sound_server(|session| {
        let mut first = session.deinklang();
        first.arg("headless").stdout(Stdio::null());
        let _first = Running(first.spawn().unwrap());
        eventually("the first instance", || session.node(VIRTUAL_MIC_ID));

        let mut second = session.deinklang();
        second
            .env("LANG", GERMAN)
            .args(["headless", "--seconds", "1"]);
        let complaint = "deinklang: es läuft schon eine andere Instanz von Deinklang\n";
        assert_eq!(run(&mut second), outcome(1, "", complaint));
    });
}

#[test]
fn devices_gives_up_in_german_on_a_sound_server_that_does_not_answer() {
    without_sound_server(|session| {
        // Takes the connection and then says nothing.
        let _mute = UnixListener::bind(session.file("runtime/pipewire-0")).unwrap();
        let complaint = "deinklang: das Audiosystem hat nicht rechtzeitig geantwortet\n";
        assert_eq!(
            run(session.deinklang().env("LANG", GERMAN).arg("devices")),
            outcome(1, "", complaint)
        );
    });
}
